//! A site's deployments: the build log, redeploying a commit and rolling
//! back to an earlier release.

use laravel::db::any;
use laravel::inertia::{self, Page, props};
use laravel::model::create;
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::validation::ValidRequest;
use serde_json::json;

use crate::models::{
    AuditLog, Deployment, DeploymentStatus, Framework, GithubInstallation, Project, Site, Team,
    TeamPolicy, User,
};
use crate::stopping::SKIPPED;
use crate::this_server;
use crate::workflows::deploy_site::{Target, worker_name};
use crate::workflows::{DeploySite, RunRelease};

/// How many earlier releases a site can roll back to.
pub const ROLLBACK_DEPTH: usize = 5;

/// The site's releases, most recently put live first: the current one, then
/// up to five it can roll back to. Ordered by when each went live, not when
/// it was queued, so a build that finishes after a rollback counts as live.
pub async fn releases(site: &Site) -> laravel::Result<Vec<Deployment>> {
    let here = this_server::serves(site).await?;
    Deployment::query()
        .filter(Deployment::site_id.eq(site.id))
        .filter(Deployment::status.eq(DeploymentStatus::Ready))
        // Previews never count as a site's release.
        .filter(Deployment::pull_request.is_null())
        // A site that changed framework, or moved between Cloudflare and
        // this server, can't go back to a release of the old kind: that
        // Worker, container or folder is gone.
        .filter(match (site.framework, here) {
            (Framework::Nextjs, _) => Deployment::image.like("supernova/%"),
            (_, true) => Deployment::image.like("static/%"),
            (_, false) => Deployment::worker_version_id.is_not_null(),
        })
        .filter(Deployment::finished_at.is_not_null())
        .order_by(Deployment::finished_at.desc())
        .order_by(Deployment::id.desc())
        .limit(ROLLBACK_DEPTH as u64 + 1)
        .get()
        .await
}

/// How many deployments the site's page lists at first, and at most.
pub const LISTED: usize = 10;
const MOST_LISTED: usize = 200;

/// The site's newest `count` deployments and all of `releases`, newest first,
/// without the ones that were skipped. Also whether there are older ones.
pub async fn recent(
    site: &Site,
    releases: &[Deployment],
    count: usize,
) -> laravel::Result<(Vec<Deployment>, bool)> {
    let count = count.clamp(LISTED, MOST_LISTED);
    let mut recent = Deployment::query()
        .filter(Deployment::site_id.eq(site.id))
        .filter(any([
            Deployment::error.is_null(),
            !Deployment::error.starts_with(SKIPPED),
        ]))
        .order_by(Deployment::id.desc())
        .limit(count as u64 + 1)
        .get()
        .await?;
    let older = recent.len() > count && count < MOST_LISTED;
    recent.truncate(count);
    for release in releases {
        if recent.iter().all(|deployment| deployment.id != release.id) {
            recent.push(release.clone());
        }
    }
    recent.sort_by_key(|deployment| std::cmp::Reverse(deployment.id));
    Ok((recent, older))
}

/// The newest commits that changed nothing the site watches.
pub async fn skipped(site: &Site) -> laravel::Result<Vec<Deployment>> {
    Deployment::query()
        .filter(Deployment::site_id.eq(site.id))
        .filter(Deployment::error.starts_with(SKIPPED))
        .order_by(Deployment::id.desc())
        .limit(LISTED as u64)
        .get()
        .await
}

pub async fn show(
    user: Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
    deployment: Deployment,
) -> laravel::Result<Page> {
    user.authorize(TeamPolicy::view, &team).await?;

    let progress = progress(&deployment, 0).await?;
    let can = json!({ "deploy": user.can(TeamPolicy::edit_content, &team).await? });
    let scan = crate::image_scans::for_deployment(deployment.id).await?;

    Ok(inertia::render(
        "deployments/Show",
        props! { team, project, site, deployment, progress, can, scan },
    ))
}

#[laravel::query]
pub struct ProgressQuery {
    /// How much of the log the page has.
    #[default]
    pub after: i64,
}

/// `GET …/progress?after=<n>`: how the deployment is going, with only the
/// log written since the page last asked. Pages of running deployments ask
/// every second, so it stays small.
pub async fn poll(
    user: Authenticated<User>,
    team: Team,
    _project: Project,
    _site: Site,
    deployment: Deployment,
    Query(query): Query<ProgressQuery>,
) -> laravel::Result<Json<serde_json::Value>> {
    user.authorize(TeamPolicy::view, &team).await?;
    Ok(Json(progress(&deployment, query.after).await?))
}

async fn progress(deployment: &Deployment, after: i64) -> laravel::Result<serde_json::Value> {
    let log = deployment.log.as_deref().unwrap_or_default();
    let kept = log.chars().count() as i64;
    // Deployments from before the length was counted have 0.
    let length = deployment.log_length.max(kept);
    let skip = (after - (length - kept)).clamp(0, kept);
    let text: String = log.chars().skip(skip as usize).collect();
    Ok(json!({
        "status": deployment.status,
        "error": deployment.error,
        "finished_at": deployment.finished_at,
        "steps": crate::deploy_steps::of(deployment).await?,
        "elapsed": crate::deploy_steps::elapsed(deployment),
        "log": text,
        "length": length,
    }))
}

/// Stops a deployment that's still queued or building.
pub async fn cancel(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
    deployment: Deployment,
    request: Request,
) -> laravel::Result<Redirect> {
    user.authorize(TeamPolicy::edit_content, &team).await?;

    let stopped =
        crate::stopping::stop(deployment.id, &format!("Stopped by {}.", user.name)).await?;
    if stopped {
        AuditLog::record(
            &request,
            team.id,
            &user,
            "deployment.stopped",
            format!("Stopped {} at {}", site.name, short(&deployment.commit_sha)),
        )
        .await?;
    }
    inertia::flash(
        "toast",
        if stopped {
            "Deployment stopped."
        } else {
            "It's too late to stop this one."
        },
    )?;
    Ok(redirect!(show, &team, &project, &site, &deployment))
}

/// Builds `deployment`'s commit again (as the same pull request's preview,
/// for a preview), or says why it can't. `no_cache` leaves the site's saved
/// cache out of it.
pub async fn redeploy_commit(
    user: &User,
    site: &Site,
    deployment: &Deployment,
    no_cache: bool,
) -> laravel::Result<Result<Deployment, String>> {
    let installation = match deployment.github_installation_id {
        Some(id) => GithubInstallation::find(id).await?,
        None => None,
    };
    let Some(installation) = installation else {
        return Ok(Err(
            "This commit came from a GitHub App that's no longer installed.".into(),
        ));
    };
    if !installation.serves(site).await? {
        return Ok(Err(
            "That GitHub installation isn't linked to this team anymore.".into(),
        ));
    }

    let again = create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Queued,
        trigger: "redeploy",
        // A preview redeploys as the same pull request's preview, never to
        // production.
        pull_request: deployment.pull_request,
        branch: deployment.branch.clone(),
        commit_sha: deployment.commit_sha.clone(),
        commit_message: deployment.commit_message.clone(),
        author: user.name.clone(),
        github_installation_id: deployment.github_installation_id,
        no_cache,
    })
    .await?;
    DeploySite::queue(&again).await?;
    Ok(Ok(again))
}

#[laravel::input]
#[validate(authorize(TeamPolicy::edit_content, route("team")))]
pub struct RedeployForm {
    /// Leave the site's saved cache out of the build.
    pub no_cache: Option<bool>,
}

pub async fn redeploy(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
    deployment: Deployment,
    input: ValidRequest<RedeployForm>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();
    let no_cache = form.no_cache.unwrap_or(false);

    let again = match redeploy_commit(&user, &site, &deployment, no_cache).await? {
        Ok(again) => again,
        Err(message) => {
            inertia::flash("toast", message)?;
            return Ok(redirect!(super::sites::show, &team, &project, &site));
        }
    };

    AuditLog::record(
        &request,
        team.id,
        &user,
        "deployment.redeployed",
        format!("Redeployed {} at {}", site.name, short(&again.commit_sha)),
    )
    .await?;

    Ok(redirect!(show, &team, &project, &site, &again))
}

/// How a rollback went: started on the server (a Next.js image, or a static
/// site's files), or done (a version on Cloudflare promoted).
pub enum RolledBack {
    Started(Deployment),
    Done(Deployment),
}

/// Sends the site's traffic back to `deployment`, one of its last
/// `ROLLBACK_DEPTH` releases before the current one, or says why it can't.
/// Nothing is built: Cloudflare still has a static site's version, and the
/// droplet keeps a Next.js site's recent images.
pub async fn roll_back(
    user: &User,
    site: &Site,
    deployment: &Deployment,
) -> laravel::Result<Result<RolledBack, String>> {
    let releases = releases(site).await?;
    let earlier = releases
        .iter()
        .skip(1)
        .any(|release| release.id == deployment.id);
    if !earlier {
        return Ok(Err(format!(
            "You can roll back to the last {ROLLBACK_DEPTH} releases before the current one."
        )));
    }

    if let Some(image) = deployment.image.clone() {
        // Only the builder can reach Docker, so the rollback runs there.
        let rollback = create!(Deployment {
            site_id: site.id,
            status: DeploymentStatus::Queued,
            trigger: "rollback",
            branch: deployment.branch.clone(),
            commit_sha: deployment.commit_sha.clone(),
            commit_message: deployment.commit_message.clone(),
            author: user.name.clone(),
            github_installation_id: deployment.github_installation_id,
            image: image,
            started_at: Timestamp::now(),
        })
        .await?;
        RunRelease {
            deployment_id: rollback.id,
        }
        .start()
        .await?;
        return Ok(Ok(RolledBack::Started(rollback)));
    }

    let Some(version) = deployment.worker_version_id.clone() else {
        return Ok(Err("That release has nothing to roll back to.".into()));
    };
    let target = match Target::of(site).await {
        Ok(target) => target,
        Err(error) => return Ok(Err(error.to_string())),
    };
    let Some(host) = target.host() else {
        return Ok(Err(
            "That release is on Cloudflare, and the site isn't anymore.".into(),
        ));
    };
    if let Err(error) = host.promote(&worker_name(site), &version).await {
        return Ok(Err(error.to_string()));
    }

    let now = Timestamp::now();
    let rollback = create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Ready,
        trigger: "rollback",
        branch: deployment.branch.clone(),
        commit_sha: deployment.commit_sha.clone(),
        commit_message: deployment.commit_message.clone(),
        author: user.name.clone(),
        github_installation_id: deployment.github_installation_id,
        worker_version_id: version,
        started_at: now,
        finished_at: now,
    })
    .await?;
    let mut log = crate::build::BuildLog::new(rollback.id);
    crate::workflows::deploy_site::purge(&target, &mut log).await?;
    crate::deploy_status::report(
        rollback.id,
        crate::deploy_status::State::Success,
        "Rolled back",
    )
    .await;
    Ok(Ok(RolledBack::Done(rollback)))
}

/// Restarts a Next.js site's live release with the variables it has now, as a
/// release of its own, or says why it can't. The image stays the same, so
/// anything the build read (such as `NEXT_PUBLIC_…`) does too.
pub async fn restart(user: &User, site: &Site) -> laravel::Result<Result<Deployment, String>> {
    if site.framework != Framework::Nextjs {
        return Ok(Err(
            "A static site reads its variables while building. Redeploy it instead.".into(),
        ));
    }
    let Some(live) = releases(site).await?.into_iter().next() else {
        return Ok(Err("The site isn't live yet. Deploy it first.".into()));
    };
    let restart = create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Queued,
        trigger: "variables",
        branch: live.branch,
        commit_sha: live.commit_sha,
        commit_message: live.commit_message,
        author: user.name.clone(),
        github_installation_id: live.github_installation_id,
        image: live.image,
        started_at: Timestamp::now(),
    })
    .await?;
    RunRelease {
        deployment_id: restart.id,
    }
    .start()
    .await?;
    Ok(Ok(restart))
}

pub async fn rollback(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
    deployment: Deployment,
    request: Request,
) -> laravel::Result<Redirect> {
    user.authorize(TeamPolicy::edit_content, &team).await?;

    match roll_back(&user, &site, &deployment).await? {
        Err(message) => {
            inertia::flash("toast", message)?;
            Ok(redirect!(super::sites::show, &team, &project, &site))
        }
        Ok(RolledBack::Started(rollback)) => {
            record_rollback(&request, &team, &user, &site, &deployment).await?;
            inertia::flash("toast", "Rolling back.")?;
            Ok(redirect!(show, &team, &project, &site, &rollback))
        }
        Ok(RolledBack::Done(_)) => {
            record_rollback(&request, &team, &user, &site, &deployment).await?;
            inertia::flash("toast", "Rolled back.")?;
            Ok(redirect!(super::sites::show, &team, &project, &site))
        }
    }
}

async fn record_rollback(
    request: &Request,
    team: &Team,
    user: &User,
    site: &Site,
    deployment: &Deployment,
) -> laravel::Result<()> {
    AuditLog::record(
        request,
        team.id,
        user,
        "deployment.rolled_back",
        format!(
            "Rolled {} back to {}",
            site.name,
            short(&deployment.commit_sha)
        ),
    )
    .await
}

fn short(sha: &str) -> String {
    sha.chars().take(7).collect()
}
