//! A site's deployments: the build log, redeploying a commit and rolling
//! back to an earlier release.

use laravel::inertia::{self, Page, props};
use laravel::model::create;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde_json::json;

use crate::models::{
    AuditLog, Deployment, DeploymentStatus, GithubInstallation, Project, Site, Team, TeamPolicy,
    User,
};
use crate::workflows::deploy_site::{Target, worker_name};
use crate::workflows::{DeploySite, RunRelease};

/// How many earlier releases a site can roll back to.
pub const ROLLBACK_DEPTH: usize = 5;

/// The site's releases, most recently put live first: the current one, then
/// up to five it can roll back to. Ordered by when each went live, not when
/// it was queued, so a build that finishes after a rollback counts as live.
pub async fn releases(site: &Site) -> laravel::Result<Vec<Deployment>> {
    Deployment::query()
        .filter(Deployment::site_id.eq(site.id))
        .filter(Deployment::status.eq(DeploymentStatus::Ready))
        // Previews never count as a site's release.
        .filter(Deployment::pull_request.is_null())
        .filter(laravel::db::any([
            Deployment::worker_version_id.is_not_null(),
            Deployment::image.is_not_null(),
        ]))
        .filter(Deployment::finished_at.is_not_null())
        .order_by(Deployment::finished_at.desc())
        .order_by(Deployment::id.desc())
        .limit(ROLLBACK_DEPTH as u64 + 1)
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

    let log = deployment.log.clone().unwrap_or_default();
    let can = json!({ "deploy": user.can(TeamPolicy::edit_content, &team).await? });

    Ok(inertia::render(
        "deployments/Show",
        props! { team, project, site, deployment, log, can },
    ))
}

/// Builds and deploys the same commit again.
/// Builds `deployment`'s commit again (as the same pull request's preview,
/// for a preview), or says why it can't.
pub async fn redeploy_commit(
    user: &User,
    site: &Site,
    deployment: &Deployment,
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
    })
    .await?;
    DeploySite {
        deployment_id: again.id,
    }
    .start()
    .await?;
    Ok(Ok(again))
}

pub async fn redeploy(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
    deployment: Deployment,
    request: Request,
) -> laravel::Result<Redirect> {
    user.authorize(TeamPolicy::edit_content, &team).await?;

    let again = match redeploy_commit(&user, &site, &deployment).await? {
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

/// Sends the site's traffic back to an earlier release. Nothing is built:
/// Cloudflare still has a static site's version, and the droplet keeps a
/// Next.js site's recent images.
pub async fn rollback(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    site: Site,
    deployment: Deployment,
    request: Request,
) -> laravel::Result<Redirect> {
    user.authorize(TeamPolicy::edit_content, &team).await?;

    let releases = releases(&site).await?;
    let earlier = releases
        .iter()
        .skip(1)
        .any(|release| release.id == deployment.id);
    if !earlier {
        inertia::flash(
            "toast",
            format!(
                "You can roll back to the last {ROLLBACK_DEPTH} releases before the current one."
            ),
        )?;
        return Ok(redirect!(super::sites::show, &team, &project, &site));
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
        record_rollback(&request, &team, &user, &site, &deployment).await?;
        inertia::flash("toast", "Rolling back.")?;
        return Ok(redirect!(show, &team, &project, &site, &rollback));
    }

    let Some(version) = deployment.worker_version_id.clone() else {
        return Ok(redirect!(super::sites::show, &team, &project, &site));
    };
    let target = match Target::of(&site).await {
        Ok(target) => target,
        Err(error) => {
            inertia::flash("toast", error.to_string())?;
            return Ok(redirect!(super::sites::show, &team, &project, &site));
        }
    };
    if let Err(error) = target.host().promote(&worker_name(&site), &version).await {
        inertia::flash("toast", error.to_string())?;
        return Ok(redirect!(super::sites::show, &team, &project, &site));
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

    record_rollback(&request, &team, &user, &site, &deployment).await?;
    inertia::flash("toast", "Rolled back.")?;

    Ok(redirect!(super::sites::show, &team, &project, &site))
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
