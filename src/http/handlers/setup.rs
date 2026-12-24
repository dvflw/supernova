//! `/setup`: what a new server's first account sees before the dashboard
//! (`crate::setup`). Its forms are the ones under Settings → Integrations
//! and on the team's Domains page, which send the browser back here.

use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::validation::{Valid, invalid};
use serde_json::json;

use crate::http::handlers::{dashboard, integrations, teams};
use crate::models::{CloudAccount, CloudProvider, Team, User, Zone};
use crate::setup::{self, Preset};
use crate::this_server;

/// The team that owns what gets connected: the admin's own first one.
async fn team(user: &User) -> laravel::Result<Option<Team>> {
    match user.current_team_id {
        Some(id) => Team::find(id).await,
        None => Ok(None),
    }
}

/// Where a form that setup shares goes once it's saved: back to setup while
/// that isn't finished, or else to `page`.
pub async fn or(page: Redirect, user: &User) -> laravel::Result<Redirect> {
    if user.is_admin && setup::pending().await?.is_some() {
        return Ok(Redirect::back());
    }
    Ok(page)
}

pub async fn show(Authenticated(user): Authenticated<User>) -> laravel::Result<Response> {
    laravel::abort_unless(user.is_admin, 403)?;
    let (Some(state), Some(team)) = (setup::pending().await?, team(&user).await?) else {
        return Ok(redirect!(dashboard::index).into_response());
    };

    let zones = Zone::for_team(&team).await?;
    let own = this_server::account(&team).await?.map(|account| account.id);
    let domains: Vec<&Zone> = zones
        .iter()
        .filter(|zone| Some(zone.account_id) == own)
        .collect();
    let server = json!({ "address": this_server::address(), "domains": domains });
    let accounts: Vec<String> = team
        .cloud_accounts()
        .query()
        .filter(CloudAccount::provider.ne(CloudProvider::ThisServer))
        .order_by(CloudAccount::name.asc())
        .pluck(CloudAccount::name)
        .await?;
    let services = integrations::saved().await?;
    let memory = setup::memory().await?;

    let page: Page = inertia::render(
        "setup/Index",
        props! {
            team,
            "setup" => state,
            memory,
            server,
            accounts,
            "email" => services.email,
            "digitalocean" => services.digitalocean,
            "aws" => services.aws,
            "machine" => services.machine,
            "storage" => services.storage,
        },
    );
    Ok(page.into_response())
}

#[laravel::input]
#[validate(authenticated)]
pub struct Start {
    preset: Preset,
}

pub async fn choose(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<Start>,
) -> laravel::Result<Redirect> {
    laravel::abort_unless(user.is_admin, 403)?;
    if setup::pending().await?.is_some()
        && let Err(why) = setup::choose(form.preset, &user).await?
    {
        invalid!(preset => why);
    }
    Ok(Redirect::to("/setup?step=connect"))
}

pub async fn launch(Authenticated(user): Authenticated<User>) -> laravel::Result<Redirect> {
    laravel::abort_unless(user.is_admin, 403)?;
    setup::launch().await?;
    Ok(Redirect::to("/setup?step=launch"))
}

/// Ends setup, done or skipped. Sites come from GitHub, so that's next.
pub async fn finish(Authenticated(user): Authenticated<User>) -> laravel::Result<Redirect> {
    laravel::abort_unless(user.is_admin, 403)?;
    setup::finish().await?;
    Ok(match team(&user).await? {
        Some(team) => redirect!(teams::github::index, &team),
        None => redirect!(dashboard::index),
    })
}
