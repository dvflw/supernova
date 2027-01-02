//! Connecting an app to a team (see `crate::connections`): the page where a
//! team's admin approves it, and disconnecting.

use laravel::inertia::{self, props};
use laravel::prelude::*;
use laravel::validation::{ValidRequest, invalid};
use serde::Deserialize;
use serde_json::json;
use url::Url;

use crate::connections::{self, Asked};
use crate::models::{AuditLog, Connection, Membership, Role, Team, TeamPolicy, User};

#[laravel::query]
pub struct Ask {
    name: Option<String>,
    redirect_uri: Option<String>,
    code_challenge: Option<String>,
    webhook_url: Option<String>,
    state: Option<String>,
}

fn asked(
    name: Option<String>,
    redirect_uri: Option<String>,
    code_challenge: Option<String>,
    webhook_url: Option<String>,
) -> Asked {
    let name: String = name.unwrap_or_default().trim().chars().take(64).collect();
    Asked {
        name: if name.is_empty() { "App".into() } else { name },
        redirect_uri: redirect_uri.unwrap_or_default(),
        code_challenge: code_challenge.unwrap_or_default(),
        webhook_url: webhook_url.filter(|url| !url.is_empty()),
    }
}

/// The teams someone may connect an app to.
async fn managed(user: &User) -> laravel::Result<Vec<Team>> {
    let ids: Vec<i64> = Membership::query()
        .filter(Membership::user_id.eq(user.id))
        .filter(Membership::role.is_in([Role::Owner, Role::Admin]))
        .pluck(Membership::team_id)
        .await?;
    Team::query()
        .filter(Team::id.is_in(&ids))
        .order_by(Team::name.asc())
        .get()
        .await
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Query(ask): Query<Ask>,
) -> laravel::Result<Response> {
    let asked = asked(
        ask.name,
        ask.redirect_uri,
        ask.code_challenge,
        ask.webhook_url,
    );
    let host = match asked.check() {
        Ok(host) => host,
        Err(problem) => {
            return Ok(
                inertia::render("connect/Show", props! { "problem" => problem }).into_response(),
            );
        }
    };
    let teams = managed(&user).await?;
    let current = user
        .current_team_id
        .filter(|id| teams.iter().any(|team| team.id == *id));
    let teams: Vec<_> = teams
        .iter()
        .map(|team| json!({ "id": team.id, "name": team.name }))
        .collect();
    Ok(inertia::render(
        "connect/Show",
        props! {
            "app" => json!({ "name": asked.name, "host": host }),
            "teams" => teams,
            "teamId" => current,
            "request" => json!({
                "name": asked.name,
                "redirect_uri": asked.redirect_uri,
                "code_challenge": asked.code_challenge,
                "webhook_url": asked.webhook_url,
                "state": ask.state,
            }),
        },
    )
    .into_response())
}

#[laravel::input]
#[validate(authenticated)]
pub struct Decision {
    approve: bool,
    team_id: Option<i64>,
    name: Option<String>,
    redirect_uri: Option<String>,
    code_challenge: Option<String>,
    webhook_url: Option<String>,
    state: Option<String>,
}

pub async fn decide(
    Authenticated(user): Authenticated<User>,
    input: ValidRequest<Decision>,
) -> laravel::Result<Response> {
    let (form, request) = input.into_parts();
    let asked = asked(
        form.name,
        form.redirect_uri,
        form.code_challenge,
        form.webhook_url,
    );
    // The form came through the browser, so it's checked again.
    let host = match asked.check() {
        Ok(host) => host,
        Err(problem) => invalid!(team_id => problem),
    };
    let mut back =
        Url::parse(&asked.redirect_uri).map_err(|error| laravel::Error::msg(error.to_string()))?;
    if let Some(state) = &form.state {
        back.query_pairs_mut().append_pair("state", state);
    }
    if !form.approve {
        back.query_pairs_mut().append_pair("error", "access_denied");
        return Ok(inertia::location(back.as_str())?.into_response());
    }
    let teams = managed(&user).await?;
    let Some(team) = teams.iter().find(|team| Some(team.id) == form.team_id) else {
        invalid!(team_id => "Pick a team you manage.");
    };
    let description = format!("Connected {} at {host}", asked.name);
    let code = connections::issue_code(team.id, host, asked).await?;
    AuditLog::record(&request, team.id, &user, "connection.approved", description).await?;
    back.query_pairs_mut().append_pair("code", &code);
    Ok(inertia::location(back.as_str())?.into_response())
}

#[derive(Deserialize)]
pub struct ConnectionParams {
    connection: i64,
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    team: Team,
    Params(params): Params<ConnectionParams>,
    request: Request,
) -> laravel::Result<Redirect> {
    user.authorize(TeamPolicy::manage, &team).await?;
    let connection = match Connection::find(params.connection).await? {
        Some(connection) if connection.team_id == team.id => connection,
        _ => return Err(laravel::abort(404)),
    };
    let (name, host) = (connection.name.clone(), connection.host.clone());
    connection.delete().await?;
    AuditLog::record(
        &request,
        team.id,
        &user,
        "connection.removed",
        format!("Disconnected {name} at {host}"),
    )
    .await?;
    inertia::flash(
        "toast",
        format!("Disconnected {name}. It stops working now."),
    )?;
    Ok(redirect!(super::teams::edit, &team))
}
