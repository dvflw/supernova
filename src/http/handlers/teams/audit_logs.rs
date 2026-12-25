use laravel::db::any;
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use serde_json::json;

use crate::models::{AuditLog, Membership, Team, TeamPolicy, User, Zone};

/// What the filter offers: a name, and the actions it covers by the first
/// part of theirs.
const AREAS: [(&str, &[&str]); 8] = [
    ("Deploys", &["deployment"]),
    ("Sites and variables", &["site"]),
    ("Projects", &["project"]),
    ("DNS and edge settings", &["dns", "edge"]),
    ("Alerts", &["alerts"]),
    ("Connected accounts", &["cloudflare", "github"]),
    (
        "Team and access",
        &["team", "member", "invitation", "token"],
    ),
    ("Agents", &["mcp"]),
];

#[laravel::query]
pub struct AuditQuery {
    /// Text in the description.
    #[default]
    pub q: Option<String>,
    /// Only what this member did.
    #[default]
    pub user: Option<i64>,
    /// One of `AREAS`.
    #[default]
    pub area: Option<String>,
}

pub async fn index(
    user: Authenticated<User>,
    team: Team,
    Query(query): Query<AuditQuery>,
) -> laravel::Result<Page> {
    user.authorize(TeamPolicy::manage, &team).await?;

    let mut entries = AuditLog::query().filter(AuditLog::team_id.eq(team.id));
    if let Some(text) = query.q.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
        entries = entries.filter(AuditLog::description.contains(text));
    }
    if let Some(user_id) = query.user {
        entries = entries.filter(AuditLog::user_id.eq(user_id));
    }
    if let Some((_, actions)) = AREAS
        .iter()
        .find(|(name, _)| query.area.as_deref() == Some(name))
    {
        entries = entries.filter(any(actions
            .iter()
            .map(|action| AuditLog::action.starts_with(format!("{action}.")))));
    }
    let entries = entries
        .with(AuditLog::user)
        .order_by(AuditLog::id.desc())
        .simple_paginate(50)
        .await?
        .with_query_string();
    let members: Vec<_> = Membership::query()
        .filter(Membership::team_id.eq(team.id))
        .with(Membership::user)
        .get()
        .await?
        .into_iter()
        .map(|member| json!({ "id": member.user.id, "name": member.user.name }))
        .collect();
    let zones = Zone::names_for_team(&team).await?;
    let filters = json!({
        "q": query.q.unwrap_or_default(),
        "user": query.user,
        "area": query.area,
    });
    let areas = AREAS.map(|(name, _)| name);

    Ok(inertia::render(
        "teams/AuditLog",
        props! { team, entries, members, areas, zones, filters },
    ))
}
