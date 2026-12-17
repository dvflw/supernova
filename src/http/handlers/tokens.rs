//! Settings → Access tokens: each person's tokens for MCP clients. A token
//! acts as its owner within one team, so it can never do more than they
//! can there. The token itself is shown once, right after it's made.

use std::collections::HashMap;

use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::validation::{ValidRequest, invalid};
use serde::Deserialize;
use serde_json::json;

use crate::http::handlers::dashboard;
use crate::models::{AuditLog, Membership, PersonalAccessToken, Scope, Team, User};

/// More than this is a sign tokens aren't being cleaned up.
pub const MAX_TOKENS: usize = 20;

pub async fn index(Authenticated(user): Authenticated<User>) -> laravel::Result<Response> {
    // The page sits in the team shell, so it needs a team to show around it.
    let team = match user.current_team_id {
        Some(id) if Membership::role_of(user.id, id).await?.is_some() => Team::find(id).await?,
        _ => None,
    };
    let Some(team) = team else {
        return Ok(redirect!(dashboard::index).into_response());
    };

    let team_ids: Vec<i64> = Membership::query()
        .filter(Membership::user_id.eq(user.id))
        .pluck(Membership::team_id)
        .await?;
    let teams: Vec<Team> = Team::query()
        .filter(Team::id.is_in(&team_ids))
        .order_by(Team::name.asc())
        .get()
        .await?;
    let names: HashMap<i64, String> = teams
        .iter()
        .map(|team| (team.id, team.name.clone()))
        .collect();
    let tokens: Vec<serde_json::Value> = PersonalAccessToken::query()
        .filter(PersonalAccessToken::user_id.eq(user.id))
        .order_by(PersonalAccessToken::id.desc())
        .get()
        .await?
        .iter()
        .map(|token| {
            json!({
                "id": token.id,
                "name": token.name,
                "team": names.get(&token.team_id),
                "scopes": token.scopes,
                "last_used_at": token.last_used_at,
                "expires_at": token.expires_at,
                "created_at": token.created_at,
            })
        })
        .collect();
    let teams: Vec<serde_json::Value> = teams
        .iter()
        .map(|team| json!({ "id": team.id, "name": team.name }))
        .collect();
    let mcp_url = format!("{}/mcp", laravel::config().app.url.trim_end_matches('/'));

    let page: Page = inertia::render(
        "settings/Tokens",
        props! { team, tokens, teams, "mcpUrl" => mcp_url },
    );
    Ok(page.into_response())
}

#[laravel::input]
#[validate(authenticated)]
pub struct TokenForm {
    #[validate(required, max_length(64))]
    pub name: String,
    pub team_id: i64,
    /// "read" (the default), "write" or "destructive".
    #[validate(max_length(16))]
    pub access: Option<String>,
    /// Days until it stops working; 0 never.
    #[validate(min_value(0), max_value(365))]
    pub days: i64,
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    input: ValidRequest<TokenForm>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();
    let Some(team) = Team::find(form.team_id).await? else {
        invalid!(team_id => "Pick one of your teams.");
    };
    if Membership::role_of(user.id, team.id).await?.is_none() {
        invalid!(team_id => "Pick one of your teams.");
    }
    let count = PersonalAccessToken::query()
        .filter(PersonalAccessToken::user_id.eq(user.id))
        .count()
        .await?;
    if count as usize >= MAX_TOKENS {
        invalid!(name => format!("You can have up to {MAX_TOKENS} tokens. Revoke one first."));
    }

    if ![0, 30, 90, 365].contains(&form.days) {
        invalid!(days => "Pick how long the token lasts.");
    }
    let (scopes, said) = match form.access.as_deref().unwrap_or("read") {
        "read" => (vec![Scope::Read], "read-only"),
        "write" => (vec![Scope::Read, Scope::Write], "read and write"),
        "destructive" => (
            vec![Scope::Read, Scope::Write, Scope::WriteDestructive],
            "read, write and destructive",
        ),
        _ => invalid!(access => "Pick what the token may do."),
    };
    let expires = (form.days > 0).then(|| laravel::now().plus(form.days.days()).timestamp());
    let (token, plaintext) =
        PersonalAccessToken::issue(&user, &team, form.name.trim(), &scopes, expires).await?;
    AuditLog::record(
        &request,
        team.id,
        &user,
        "token.created",
        format!("Created the {said} access token {}", token.name),
    )
    .await?;
    // Shown once; only its hash is kept.
    inertia::flash("token", json!({ "name": token.name, "value": plaintext }))?;
    Ok(redirect!(index))
}

#[derive(Deserialize)]
pub struct TokenParams {
    pub token: i64,
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    Params(params): Params<TokenParams>,
    request: Request,
) -> laravel::Result<Redirect> {
    let token = match PersonalAccessToken::find(params.token).await? {
        Some(token) if token.user_id == user.id => token,
        _ => return Err(laravel::abort(404)),
    };
    let (name, team_id) = (token.name.clone(), token.team_id);
    token.delete().await?;
    AuditLog::record(
        &request,
        team_id,
        &user,
        "token.revoked",
        format!("Revoked the access token {name}"),
    )
    .await?;
    inertia::flash("toast", format!("Revoked {name}. It stops working now."))?;
    Ok(redirect!(index))
}
