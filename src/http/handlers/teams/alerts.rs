//! A team's alerts: what's open now on its sites, and the last 30 days;
//! where they're sent besides email; and muting one for a while.

use std::collections::HashMap;

use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::validation::ValidRequest;
use serde_json::json;

use crate::alert_channels;
use crate::http::handlers::alert_settings::{
    self, AlertParams, ChannelForm, ChannelParams, MuteForm,
};
use crate::models::{AuditLog, Project, Site, Team, TeamPolicy, User, Zone};

pub async fn index(user: Authenticated<User>, team: Team) -> laravel::Result<Page> {
    user.authorize(TeamPolicy::view, &team).await?;

    let projects: HashMap<i64, Project> = team
        .projects()
        .get()
        .await?
        .into_iter()
        .map(|project| (project.id, project))
        .collect();
    let ids: Vec<i64> = projects.keys().copied().collect();
    let sites: HashMap<i64, Site> = Site::query()
        .filter(Site::project_id.is_in(&ids))
        .get()
        .await?
        .into_iter()
        .map(|site| (site.id, site))
        .collect();
    let site_ids: Vec<i64> = sites.keys().copied().collect();

    let listed = crate::alerts::listed(Some(&site_ids)).await?;
    let alerts = alert_settings::with_mutes(listed, |alert| {
        let site = alert.site_id.and_then(|id| sites.get(&id));
        let href = site.and_then(|site| {
            projects.get(&site.project_id).map(|project| {
                format!(
                    "/teams/{}/projects/{}/sites/{}",
                    team.slug, project.slug, site.slug
                )
            })
        });
        json!({ "site": site.map(|site| site.name.clone()), "href": href })
    })
    .await?;
    let channels = alert_settings::channels_json(Some(team.id)).await?;
    let zones = Zone::names_for_team(&team).await?;
    let can = json!({ "manage": user.can(TeamPolicy::manage, &team).await? });

    Ok(inertia::render(
        "teams/Alerts",
        props! { team, alerts, channels, zones, can },
    ))
}

pub async fn store_channel(
    Authenticated(user): Authenticated<User>,
    team: Team,
    input: ValidRequest<ChannelForm>,
) -> laravel::Result<Redirect> {
    user.authorize(TeamPolicy::manage, &team).await?;
    let (form, request) = input.into_parts();
    let mut channel = alert_settings::add_channel(Some(team.id), form).await?;
    // The URL never goes in the audit log: for Slack and
    // Discord it's the credential.
    AuditLog::record(
        &request,
        team.id,
        &user,
        "alerts.channel_added",
        format!(
            "Added the {} alert channel {}",
            kind_name(&channel),
            channel.name
        ),
    )
    .await?;
    let toast = match alert_channels::send_test(&mut channel).await? {
        Ok(()) => format!("Added {}. It got a test message.", channel.name),
        Err(error) => format!(
            "Added {}, but its test message failed: {error}",
            channel.name
        ),
    };
    inertia::flash("toast", toast)?;
    Ok(Redirect::back())
}

pub async fn test_channel(
    Authenticated(user): Authenticated<User>,
    team: Team,
    Params(params): Params<ChannelParams>,
) -> laravel::Result<Redirect> {
    user.authorize(TeamPolicy::manage, &team).await?;
    let mut channel = alert_settings::find_channel(Some(team.id), params.channel).await?;
    inertia::flash("toast", test_toast(&mut channel).await?)?;
    Ok(Redirect::back())
}

pub async fn destroy_channel(
    Authenticated(user): Authenticated<User>,
    team: Team,
    Params(params): Params<ChannelParams>,
    request: Request,
) -> laravel::Result<Redirect> {
    user.authorize(TeamPolicy::manage, &team).await?;
    let channel = alert_settings::find_channel(Some(team.id), params.channel).await?;
    let name = channel.name.clone();
    let kind = kind_name(&channel);
    channel.delete().await?;
    AuditLog::record(
        &request,
        team.id,
        &user,
        "alerts.channel_removed",
        format!("Removed the {kind} alert channel {name}"),
    )
    .await?;
    inertia::flash("toast", format!("Removed {name}."))?;
    Ok(Redirect::back())
}

pub async fn mute(
    Authenticated(user): Authenticated<User>,
    team: Team,
    Params(params): Params<AlertParams>,
    input: ValidRequest<MuteForm>,
) -> laravel::Result<Redirect> {
    user.authorize(TeamPolicy::manage, &team).await?;
    let (form, request) = input.into_parts();
    let alert = alert_settings::find_alert(params.alert).await?;
    // Only the team's own sites' alerts.
    let site = match alert.site_id {
        Some(id) => Site::find(id).await?,
        None => None,
    };
    let project = match site {
        Some(site) => Project::find(site.project_id).await?,
        None => None,
    };
    if project.is_none_or(|project| project.team_id != team.id) {
        return Err(laravel::abort(404));
    }

    crate::alerts::mute(&alert.key, alert_settings::mute_end(form.hours), user.id).await?;
    let said = match form.hours {
        0 => format!("Unmuted {}", alert.title),
        hours => format!(
            "Muted {} {}",
            alert.title,
            alert_settings::mute_label(hours)
        ),
    };
    AuditLog::record(&request, team.id, &user, "alerts.muted", said.clone()).await?;
    inertia::flash("toast", format!("{said}."))?;
    Ok(Redirect::back())
}

pub(crate) async fn test_toast(
    channel: &mut crate::models::AlertChannel,
) -> laravel::Result<String> {
    Ok(match alert_channels::send_test(channel).await? {
        Ok(()) => format!("Sent {} a test message.", channel.name),
        Err(error) => format!("{} didn't take the test message: {error}", channel.name),
    })
}

pub(crate) fn kind_name(channel: &crate::models::AlertChannel) -> &'static str {
    match channel.kind {
        crate::models::ChannelKind::Slack => "Slack",
        crate::models::ChannelKind::Discord => "Discord",
        crate::models::ChannelKind::Webhook => "webhook",
    }
}
