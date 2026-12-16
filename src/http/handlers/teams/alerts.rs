//! A team's alerts: what's open now on its sites, and the last 30 days.

use std::collections::HashMap;

use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use serde_json::json;

use crate::models::{Project, Site, Team, TeamPolicy, User};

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

    let alerts: Vec<serde_json::Value> = crate::alerts::listed(Some(&site_ids))
        .await?
        .into_iter()
        .map(|alert| {
            let site = alert.site_id.and_then(|id| sites.get(&id));
            let href = site.and_then(|site| {
                projects.get(&site.project_id).map(|project| {
                    format!(
                        "/teams/{}/projects/{}/sites/{}",
                        team.slug, project.slug, site.slug
                    )
                })
            });
            json!({
                "id": alert.id,
                "kind": alert.kind,
                "title": alert.title,
                "summary": alert.summary,
                "opened_at": alert.opened_at,
                "resolved_at": alert.resolved_at,
                "site": site.map(|site| site.name.clone()),
                "href": href,
            })
        })
        .collect();

    Ok(inertia::render("teams/Alerts", props! { team, alerts }))
}
