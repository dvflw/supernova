//! Tells GitHub how each deployment goes, so the commit, its pull request
//! and the repository's Environments page show "Deploying", "Active" (with
//! a link to the site) or "Failed", each linking to the log in Supernova.
//!
//! This is a courtesy: if GitHub is down or the app lacks the permission,
//! the deploy carries on and the problem is only logged.

use laravel::model::update;

use crate::models::{
    Deployment, DeploymentStatus, GithubApp, GithubInstallation, Project, Site, Team,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    InProgress,
    Success,
    Failure,
    /// The deployment no longer serves anything, such as a closed pull
    /// request's preview.
    Inactive,
}

impl State {
    fn as_str(self) -> &'static str {
        match self {
            State::InProgress => "in_progress",
            State::Success => "success",
            State::Failure => "failure",
            State::Inactive => "inactive",
        }
    }
}

/// Reports `state` for the deployment, creating its GitHub deployment the
/// first time, and how it ended to the team's connected apps. Never fails.
pub async fn report(deployment_id: i64, state: State, description: &str) {
    if matches!(state, State::Success | State::Failure) {
        crate::connections::tell_deployed(deployment_id, state == State::Success).await;
    }
    if let Err(error) = try_report(deployment_id, state, description).await {
        tracing::warn!(deployment_id, %error, "couldn't report the deployment to GitHub");
    }
}

async fn try_report(deployment_id: i64, state: State, description: &str) -> laravel::Result<()> {
    let Some(mut deployment) = Deployment::find(deployment_id).await? else {
        return Ok(());
    };
    if deployment.cancelled_at.is_some() && state != State::Inactive {
        // A closed pull request's preview never comes back to life.
        return Ok(());
    }
    if state == State::Inactive && deployment.github_deployment_id.is_none() {
        // Nothing on GitHub to retire.
        return Ok(());
    }
    let site = Site::find_or_fail(deployment.site_id).await?;
    let Some(repository) = site.repository.clone() else {
        return Ok(());
    };
    let installation = match deployment.github_installation_id {
        Some(id) => GithubInstallation::find(id).await?,
        None => None,
    };
    let (Some(installation), Some(app)) = (installation, GithubApp::current().await?) else {
        return Ok(());
    };
    if !installation.serves(&site).await? {
        return Ok(());
    }
    let token = crate::github::installation_token(&app, installation.installation_id).await?;

    if let Some(number) = deployment.pull_request
        && state != State::Inactive
        && let Err(error) =
            crate::pr_comments::refresh(&token, &repository, number, installation.id).await
    {
        // Apps made before previews had comments may lack the permission.
        tracing::warn!(deployment_id, %error, "couldn't comment on the pull request");
    }

    let github_id = match deployment.github_deployment_id {
        Some(id) => id,
        None => {
            let id = crate::github::create_deployment(
                &token,
                &repository,
                &deployment.commit_sha,
                &environment(&deployment),
                &format!("Supernova: {}", site.name),
            )
            .await?;
            update!(deployment {
                github_deployment_id: Some(id)
            })
            .await?;
            id
        }
    };

    let log_url = log_url(&site, deployment.id).await?;
    let live = match deployment.pull_request {
        Some(_) => deployment.preview_url.clone(),
        None => site
            .domain
            .as_ref()
            .map(|domain| format!("https://{domain}")),
    };
    let environment_url = (state == State::Success)
        .then_some(live.as_deref())
        .flatten();

    crate::github::deployment_status(
        &token,
        &repository,
        github_id,
        state.as_str(),
        &log_url,
        environment_url,
        description,
    )
    .await?;

    // GitHub's auto_inactive skips production deployments, so retire the
    // release this one replaced. Earlier ones were retired in their turn.
    // Previews have an environment per pull request, which auto_inactive
    // handles.
    if state == State::Success && deployment.pull_request.is_none() {
        let previous = Deployment::query()
            .filter(Deployment::site_id.eq(site.id))
            .filter(Deployment::id.ne(deployment.id))
            .filter(Deployment::status.eq(DeploymentStatus::Ready))
            .filter(Deployment::pull_request.is_null())
            .filter(Deployment::github_deployment_id.is_not_null())
            .order_by(Deployment::finished_at.desc())
            .order_by(Deployment::id.desc())
            .first()
            .await?;
        if let Some(previous) = previous
            && let Some(previous_id) = previous.github_deployment_id
            && previous_id != github_id
        {
            crate::github::deployment_status(
                &token,
                &repository,
                previous_id,
                "inactive",
                &log_url,
                None,
                "Replaced by a newer deployment",
            )
            .await?;
        }
    }

    Ok(())
}

/// The deployment's page in Supernova.
pub async fn log_url(site: &Site, deployment_id: i64) -> laravel::Result<String> {
    Ok(format!(
        "{}/deployments/{deployment_id}",
        site_url(site).await?
    ))
}

/// The site's page in Supernova.
pub async fn site_url(site: &Site) -> laravel::Result<String> {
    let project = Project::find_or_fail(site.project_id).await?;
    let team = Team::find_or_fail(project.team_id).await?;
    Ok(format!(
        "{}/teams/{}/projects/{}/sites/{}",
        laravel::config().app.url.trim_end_matches('/'),
        team.slug,
        project.slug,
        site.slug,
    ))
}

/// GitHub's environment for a deployment: `production`, or one per pull
/// request and site for previews, so two sites built from one repository
/// don't retire each other's previews.
fn environment(deployment: &Deployment) -> String {
    match deployment.pull_request {
        Some(number) => format!("preview-pr-{number}-site-{}", deployment.site_id),
        None => "production".into(),
    }
}
