//! Settings → Server: the droplet's CPU, memory and disk over the last day,
//! and what each running container uses now. Admins only, since it shows
//! every team's sites.

use std::collections::HashMap;

use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::validation::Valid;
use serde_json::json;

use crate::http::handlers::alert_settings::{
    self, AlertParams, ChannelForm, ChannelParams, MuteForm,
};
use crate::http::handlers::dashboard;
use crate::http::handlers::teams::alerts::test_toast;
use crate::models::{Membership, Site, Team, User};

pub async fn show(Authenticated(user): Authenticated<User>) -> laravel::Result<Response> {
    laravel::abort_unless(user.is_admin, 403)?;
    // The page sits in the team shell, so it needs a team to show around it.
    let team = match user.current_team_id {
        Some(id) if Membership::role_of(user.id, id).await?.is_some() => Team::find(id).await?,
        _ => None,
    };
    let Some(team) = team else {
        return Ok(redirect!(dashboard::index).into_response());
    };

    let server = crate::metrics::server().await?;
    // Name each site's containers by the site.
    let ids: Vec<i64> = server.containers.iter().filter_map(|c| c.site_id).collect();
    let names: HashMap<i64, String> = if ids.is_empty() {
        HashMap::new()
    } else {
        Site::query()
            .filter(Site::id.is_in(ids))
            .get()
            .await?
            .into_iter()
            .map(|site| (site.id, site.name))
            .collect()
    };
    let containers: Vec<serde_json::Value> = server
        .containers
        .iter()
        .map(|c| {
            json!({
                "container": c.container,
                "site": c.site_id.and_then(|id| names.get(&id)),
                "pull_request": c.pull_request,
                "cpu": c.cpu,
                "cpu_limit": c.cpu_limit,
                "memory": c.memory,
                "memory_limit": c.memory_limit,
            })
        })
        .collect();
    let server = json!({
        "points": server.points,
        "latest": server.latest,
        "containers": containers,
    });

    // The droplet's own alerts; sites' alerts are on each team's page.
    let alerts =
        alert_settings::with_mutes(crate::alerts::listed(None).await?, |_| json!({})).await?;
    let channels = alert_settings::channels_json(None).await?;

    let backups = crate::backups::latest(7).await?;
    let backups_ready = crate::integrations::get::<crate::storage::Bucket>()
        .await?
        .is_some();

    let page: Page = inertia::render(
        "settings/Server",
        props! { team, server, alerts, channels, backups, backups_ready },
    );
    Ok(page.into_response())
}

/// Backs the database up now, on the queue.
pub async fn back_up(Authenticated(user): Authenticated<User>) -> laravel::Result<Redirect> {
    laravel::abort_unless(user.is_admin, 403)?;
    if crate::integrations::get::<crate::storage::Bucket>()
        .await?
        .is_none()
    {
        inertia::flash("toast", "Set up a build bucket under Integrations first.")?;
        return Ok(Redirect::back());
    }
    crate::workflows::BackUpDatabase { user_id: user.id }
        .start()
        .await?;
    inertia::flash("toast", "Backing up. It shows here when it's done.")?;
    Ok(Redirect::back())
}

/// The droplet's alert channels, for Supernova's admins.
pub async fn store_channel(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<ChannelForm>,
) -> laravel::Result<Redirect> {
    laravel::abort_unless(user.is_admin, 403)?;
    let mut channel = alert_settings::add_channel(None, form).await?;
    let toast = match crate::alert_channels::send_test(&mut channel).await? {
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
    Params(params): Params<ChannelParams>,
) -> laravel::Result<Redirect> {
    laravel::abort_unless(user.is_admin, 403)?;
    let mut channel = alert_settings::find_channel(None, params.channel).await?;
    inertia::flash("toast", test_toast(&mut channel).await?)?;
    Ok(Redirect::back())
}

pub async fn destroy_channel(
    Authenticated(user): Authenticated<User>,
    Params(params): Params<ChannelParams>,
) -> laravel::Result<Redirect> {
    laravel::abort_unless(user.is_admin, 403)?;
    let channel = alert_settings::find_channel(None, params.channel).await?;
    let name = channel.name.clone();
    channel.delete().await?;
    inertia::flash("toast", format!("Removed {name}."))?;
    Ok(Redirect::back())
}

pub async fn mute(
    Authenticated(user): Authenticated<User>,
    Params(params): Params<AlertParams>,
    Valid(form): Valid<MuteForm>,
) -> laravel::Result<Redirect> {
    laravel::abort_unless(user.is_admin, 403)?;
    let alert = alert_settings::find_alert(params.alert).await?;
    // Sites' alerts are muted from their team's page.
    if alert.site_id.is_some() {
        return Err(laravel::abort(404));
    }
    crate::alerts::mute(&alert.key, alert_settings::mute_end(form.hours), user.id).await?;
    let said = match form.hours {
        0 => format!("Unmuted {}.", alert.title),
        hours => format!(
            "Muted {} {}.",
            alert.title,
            alert_settings::mute_label(hours)
        ),
    };
    inertia::flash("toast", said)?;
    Ok(Redirect::back())
}
