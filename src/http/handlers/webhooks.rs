//! GitHub webhooks. Requests come straight from GitHub, so they skip the
//! session and CSRF middleware and are trusted only with a valid signature.

use laravel::http::StatusCode;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde_json::Value;

use crate::github;
use crate::models::{Deployment, DeploymentStatus, GithubApp, GithubInstallation, Project, Site};
use crate::workflows::DeploySite;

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

    let Some(installation) =
        GithubInstallation::first_where(GithubInstallation::installation_id.eq(installation_id))
            .await?
    else {
        return Ok(());
    };
    if installation.suspended_at.is_some() {
        return Ok(());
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
        .filter(Site::production_branch.eq(branch))
        .get()
        .await?;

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
        DeploySite {
            deployment_id: deployment.id,
        }
        .start()
        .await?;
    }

    Ok(())
}
