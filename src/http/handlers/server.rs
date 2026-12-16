//! Settings → Server: the droplet's CPU, memory and disk over the last day,
//! and what each running container uses now. Admins only, since it shows
//! every team's sites.

use std::collections::HashMap;

use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use serde_json::json;

use crate::http::handlers::dashboard;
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
    let alerts = crate::alerts::listed(None).await?;

    let page: Page = inertia::render("settings/Server", props! { team, server, alerts });
    Ok(page.into_response())
}
