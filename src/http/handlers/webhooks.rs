//! GitHub webhooks. Requests come straight from GitHub, so they skip the
//! session and CSRF middleware and are trusted only with a valid signature.

use laravel::http::StatusCode;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde_json::Value;

use crate::github;
use crate::models::{
    Deployment, DeploymentStatus, Framework, GithubApp, GithubInstallation, Project, Site,
};
use crate::workflows::{DeploySite, RemovePreview};

pub async fn github(request: Request) -> laravel::Result<(StatusCode, &'static str)> {
    let Some(app) = GithubApp::current().await? else {
        return Ok((StatusCode::NOT_FOUND, "No GitHub App is set up."));
    };
    let body = request.content().cloned().unwrap_or_default();
    let signature = request.header("x-hub-signature-256").unwrap_or_default();
    if !github::verify_signature(app.webhook_secret.as_str(), body.as_ref(), signature) {
        return Ok((StatusCode::UNAUTHORIZED, "Bad signature."));
    }

    let payload: Value = serde_json::from_slice(body.as_ref()).map_err(|_| laravel::abort(400))?;
    let event = request.header("x-github-event").unwrap_or_default();

    match event {
        "installation" => installation(&payload).await?,
        "push" => push(&payload).await?,
        "pull_request" => pull_request(&payload).await?,
        _ => {}
    }

    Ok((StatusCode::ACCEPTED, "OK"))
}

/// Keeps installations in step with GitHub: removed, suspended or resumed.
async fn installation(payload: &Value) -> laravel::Result<()> {
    let Some(id) = payload["installation"]["id"].as_i64() else {
        return Ok(());
    };
    let Some(mut installation) =
        GithubInstallation::first_where(GithubInstallation::installation_id.eq(id)).await?
    else {
        return Ok(());
    };

    match payload["action"].as_str() {
        Some("deleted") => installation.delete().await?,
        Some("suspend") => {
            update!(installation {
                suspended_at: Timestamp::now()
            })
            .await?;
        }
        Some("unsuspend") => {
            update!(installation {
                suspended_at: None::<Timestamp>
            })
            .await?;
        }
        _ => {}
    }

    Ok(())
}

/// Queues a deployment for every site whose repository and production branch
/// match the push, in teams that linked the installation it came from.
async fn push(payload: &Value) -> laravel::Result<()> {
    let (Some(installation_id), Some(repository), Some(reference), Some(sha)) = (
        payload["installation"]["id"].as_i64(),
        payload["repository"]["full_name"].as_str(),
        payload["ref"].as_str(),
        payload["after"].as_str(),
    ) else {
        return Ok(());
    };
    // Branch deletions and tags don't deploy.
    let Some(branch) = reference.strip_prefix("refs/heads/") else {
        return Ok(());
    };
    if payload["deleted"] == true || sha.chars().all(|c| c == '0') {
        return Ok(());
    }

    let Some((installation, sites)) = linked_sites(installation_id).await? else {
        return Ok(());
    };
    let sites: Vec<Site> = sites
        .into_iter()
        .filter(|site| site.production_branch == branch)
        .collect();

    let message = payload["head_commit"]["message"]
        .as_str()
        .map(|message| message.chars().take(2000).collect::<String>());
    let author = payload["head_commit"]["author"]["username"]
        .as_str()
        .or(payload["sender"]["login"].as_str());

    for site in sites {
        let matches = site
            .repository
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case(repository));
        if !matches {
            continue;
        }
        let deployment = create!(Deployment {
            site_id: site.id,
            status: DeploymentStatus::Queued,
            trigger: "push",
            branch,
            commit_sha: sha,
            commit_message: message.clone(),
            author,
            github_installation_id: installation.id,
        })
        .await?;
        crate::stopping::replace_older(&deployment).await?;
        DeploySite::queue(&deployment).await?;
    }

    Ok(())
}

/// The installation with GitHub ID `installation_id`, unless it's unknown
/// or suspended, and the sites in the teams that linked it.
async fn linked_sites(
    installation_id: i64,
) -> laravel::Result<Option<(GithubInstallation, Vec<Site>)>> {
    let Some(installation) =
        GithubInstallation::first_where(GithubInstallation::installation_id.eq(installation_id))
            .await?
    else {
        return Ok(None);
    };
    if installation.suspended_at.is_some() {
        return Ok(None);
    }
    let teams: Vec<i64> = installation
        .teams()
        .get()
        .await?
        .iter()
        .map(|t| t.id)
        .collect();
    let projects: Vec<i64> = Project::query()
        .filter(Project::team_id.is_in(&teams))
        .pluck(Project::id)
        .await?;
    let sites = Site::query()
        .filter(Site::project_id.is_in(&projects))
        .get()
        .await?;

    Ok(Some((installation, sites)))
}

/// Builds a preview of a pull request's head for each static or Astro site
/// on its repository, when it's opened, reopened or pushed to. Pull
/// requests from forks get none: their code would build with the site's
/// environment variables.
async fn pull_request(payload: &Value) -> laravel::Result<()> {
    let action = payload["action"].as_str().unwrap_or_default();
    if !matches!(action, "opened" | "reopened" | "synchronize" | "closed") {
        return Ok(());
    }
    let pr = &payload["pull_request"];
    let (Some(installation_id), Some(repository), Some(number), Some(sha), Some(branch)) = (
        payload["installation"]["id"].as_i64(),
        payload["repository"]["full_name"].as_str(),
        pr["number"].as_i64(),
        pr["head"]["sha"].as_str(),
        pr["head"]["ref"].as_str(),
    ) else {
        return Ok(());
    };
    let from_fork = pr["head"]["repo"]["full_name"]
        .as_str()
        .is_none_or(|head| !head.eq_ignore_ascii_case(repository));
    if from_fork {
        return Ok(());
    }

    let Some((installation, sites)) = linked_sites(installation_id).await? else {
        return Ok(());
    };
    let title = pr["title"]
        .as_str()
        .map(|title| title.chars().take(2000).collect::<String>());
    let author = pr["user"]["login"]
        .as_str()
        .or(payload["sender"]["login"].as_str());

    for site in sites {
        let matches = site
            .repository
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case(repository));
        if !matches {
            continue;
        }
        if action == "closed" {
            // Previews still queued or building stop, and never report
            // success afterwards.
            let in_flight = Deployment::query()
                .filter(Deployment::site_id.eq(site.id))
                .filter(Deployment::pull_request.eq(number as i32))
                .filter(Deployment::cancelled_at.is_null())
                .filter(laravel::db::any([
                    Deployment::status.eq(DeploymentStatus::Queued),
                    Deployment::status.eq(DeploymentStatus::Building),
                    Deployment::status.eq(DeploymentStatus::Deploying),
                ]))
                .get()
                .await?;
            for mut deployment in in_flight {
                update!(deployment {
                    status: DeploymentStatus::Cancelled,
                    cancelled_at: Some(Timestamp::now()),
                    finished_at: Some(Timestamp::now()),
                })
                .await?;
            }
            // Previews that finished are retired too, so nothing lists or
            // wakes them as if they were still up. Their status stays.
            laravel::db::table("deployments")
                .filter(laravel::db::col("site_id").eq(site.id))
                .filter(laravel::db::col("pull_request").eq(number as i32))
                .filter(laravel::db::col("cancelled_at").is_null())
                .update(laravel::db::values! { cancelled_at: Timestamp::now() })
                .await?;
            // What a preview has on this server goes; a static preview's
            // version stays in Cloudflare (it costs nothing).
            if site.framework == Framework::Nextjs || crate::this_server::serves(&site).await? {
                RemovePreview {
                    site_id: site.id,
                    pull_request: number as i32,
                }
                .start()
                .await?;
            }
            // Either way, GitHub stops offering its link.
            let latest = Deployment::query()
                .filter(Deployment::site_id.eq(site.id))
                .filter(Deployment::pull_request.eq(number as i32))
                .order_by(Deployment::id.desc())
                .first()
                .await?;
            if let Some(latest) = latest {
                crate::deploy_status::report(
                    latest.id,
                    crate::deploy_status::State::Inactive,
                    "Pull request closed",
                )
                .await;
            }
            continue;
        }
        let deployment = create!(Deployment {
            site_id: site.id,
            status: DeploymentStatus::Queued,
            trigger: "preview",
            pull_request: number as i32,
            branch,
            commit_sha: sha,
            commit_message: title.clone(),
            author,
            github_installation_id: installation.id,
        })
        .await?;
        crate::stopping::replace_older(&deployment).await?;
        DeploySite::queue(&deployment).await?;
    }

    Ok(())
}
