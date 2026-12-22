//! How a site is watched: the page the uptime check asks for, what it has to
//! contain, and when traffic or errors are worth an alert.

use laravel::inertia;
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::ValidRequest;

use crate::models::{AuditLog, Project, Site, Team, TeamPolicy, User};

#[laravel::input]
#[validate(authorize(TeamPolicy::edit_content, route("team")))]
pub struct MonitoringForm {
    #[validate(max_length(200), regex(r"\A/[^\s#]*\z").message("Enter a path like /health."))]
    pub uptime_path: Option<String>,
    #[validate(max_length(200))]
    pub uptime_text: Option<String>,
    #[validate(between(1, 100_000_000))]
    pub alert_requests: Option<i32>,
    #[validate(between(1, 100))]
    pub alert_error_percent: Option<i32>,
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    team: Team,
    project: Project,
    mut site: Site,
    input: ValidRequest<MonitoringForm>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();
    update!(site {
        uptime_path: form.uptime_path,
        uptime_text: form.uptime_text,
        alert_requests: form.alert_requests,
        alert_error_percent: form.alert_error_percent,
    })
    .await?;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "site.monitoring_changed",
        format!("Changed how {} is watched", site.name),
    )
    .await?;
    inertia::flash("toast", "Saved. It counts from the next check.")?;
    Ok(redirect!(super::sites::show, &team, &project, &site))
}
