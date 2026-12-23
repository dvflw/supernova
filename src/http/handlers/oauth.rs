//! OAuth for the MCP server (see `crate::oauth`). The consent page is part
//! of the dashboard; the metadata and token endpoints are for the app alone,
//! with no session, so Cloudflare Access must let them through.

use laravel::inertia::{self, props};
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::validation::invalid;
use serde_json::json;
use url::Url;

use crate::models::{AuditLog, Membership, Scope, Team, User};
use crate::oauth::{self, Client, Grant};

pub async fn resource_metadata() -> Json<serde_json::Value> {
    Json(oauth::resource_metadata())
}

pub async fn server_metadata() -> Json<serde_json::Value> {
    Json(oauth::server_metadata())
}

/// What the app asks for, in the query and again with the answer.
#[laravel::query]
pub struct Authorization {
    client_id: Option<String>,
    redirect_uri: Option<String>,
    response_type: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    state: Option<String>,
    scope: Option<String>,
    resource: Option<String>,
}

/// An authorization request that holds up.
struct Checked {
    client: Client,
    redirect_uri: String,
    code_challenge: String,
    scopes: Vec<Scope>,
}

enum Problem {
    /// The app or its address is wrong, so it can't be told; the person is.
    Show(&'static str),
    /// Goes back to the app.
    Return(&'static str, &'static str),
}

async fn check(asked: &Authorization) -> laravel::Result<Result<Checked, Problem>> {
    let client = match &asked.client_id {
        Some(id) => Client::find(id).await?,
        None => None,
    };
    let Some(client) = client else {
        return Ok(Err(Problem::Show(
            "Supernova doesn't know this app, or couldn't read its details. Use an access token instead.",
        )));
    };
    let redirect_uri = match &asked.redirect_uri {
        Some(uri) if client.redirects_to(uri) => uri.clone(),
        _ => {
            return Ok(Err(Problem::Show(
                "This sign-in would go back to an address the app doesn't list.",
            )));
        }
    };
    if asked.response_type.as_deref() != Some("code") {
        return Ok(Err(Problem::Return(
            "unsupported_response_type",
            "Ask for a code.",
        )));
    }
    let code_challenge = match (&asked.code_challenge, &asked.code_challenge_method) {
        (Some(challenge), Some(method)) if method == "S256" && challenge.len() == 43 => {
            challenge.clone()
        }
        _ => {
            return Ok(Err(Problem::Return(
                "invalid_request",
                "Send an S256 code_challenge.",
            )));
        }
    };
    if asked
        .resource
        .as_ref()
        .is_some_and(|resource| resource.trim_end_matches('/') != oauth::resource())
    {
        return Ok(Err(Problem::Return(
            "invalid_target",
            "That isn't this server's MCP address.",
        )));
    }
    let scopes: Vec<Scope> = match &asked.scope {
        Some(scope) => scope.split_whitespace().filter_map(Scope::parse).collect(),
        None => Scope::ALL.to_vec(),
    };
    if scopes.is_empty() {
        return Ok(Err(Problem::Return(
            "invalid_scope",
            "Ask for read, write or write:destructive.",
        )));
    }
    Ok(Ok(Checked {
        client,
        redirect_uri,
        code_challenge,
        scopes,
    }))
}

/// Sends the browser back to the app with `answer`.
fn back(
    redirect_uri: &str,
    state: Option<&str>,
    answer: &[(&str, &str)],
) -> laravel::Result<Response> {
    let mut url =
        Url::parse(redirect_uri).map_err(|error| laravel::Error::msg(error.to_string()))?;
    url.query_pairs_mut().extend_pairs(answer);
    if let Some(state) = state {
        url.query_pairs_mut().append_pair("state", state);
    }
    Ok(inertia::location(url.as_str())?.into_response())
}

fn refuse(asked: &Authorization, problem: Problem) -> laravel::Result<Response> {
    match problem {
        Problem::Show(message) => {
            Ok(inertia::render("oauth/Authorize", props! { "problem" => message }).into_response())
        }
        Problem::Return(error, description) => back(
            asked.redirect_uri.as_deref().unwrap_or_default(),
            asked.state.as_deref(),
            &[("error", error), ("error_description", description)],
        ),
    }
}

/// The accesses a person may pick: those within what the app asked for.
fn accesses(asked: &[Scope]) -> Vec<&'static str> {
    ["read", "write", "destructive"]
        .into_iter()
        .filter(|access| {
            Scope::for_access(access).is_some_and(|(scopes, _)| {
                *access == "read"
                    || scopes
                        .iter()
                        .all(|s| *s == Scope::Read || asked.contains(s))
            })
        })
        .collect()
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Query(asked): Query<Authorization>,
) -> laravel::Result<Response> {
    let checked = match check(&asked).await? {
        Ok(checked) => checked,
        Err(problem) => return refuse(&asked, problem),
    };
    let team_ids: Vec<i64> = Membership::query()
        .filter(Membership::user_id.eq(user.id))
        .pluck(Membership::team_id)
        .await?;
    let teams: Vec<serde_json::Value> = Team::query()
        .filter(Team::id.is_in(&team_ids))
        .order_by(Team::name.asc())
        .get()
        .await?
        .iter()
        .map(|team| json!({ "id": team.id, "name": team.name }))
        .collect();
    let host = |url: &str| {
        Url::parse(url)
            .ok()
            .and_then(|url| url.host_str().map(str::to_string))
    };

    Ok(inertia::render(
        "oauth/Authorize",
        props! {
            "app" => json!({
                "name": checked.client.client_name,
                "host": host(&checked.client.client_id),
                "returns_to": host(&checked.redirect_uri),
            }),
            "email" => user.email,
            "teams" => teams,
            "teamId" => user.current_team_id.filter(|id| team_ids.contains(id)),
            "accesses" => accesses(&checked.scopes),
            "request" => json!({
                "client_id": asked.client_id,
                "redirect_uri": asked.redirect_uri,
                "response_type": asked.response_type,
                "code_challenge": asked.code_challenge,
                "code_challenge_method": asked.code_challenge_method,
                "state": asked.state,
                "scope": asked.scope,
                "resource": asked.resource,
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
    #[validate(max_length(16))]
    access: Option<String>,
    client_id: Option<String>,
    redirect_uri: Option<String>,
    response_type: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    state: Option<String>,
    scope: Option<String>,
    resource: Option<String>,
}

pub async fn decide(
    Authenticated(user): Authenticated<User>,
    input: laravel::validation::ValidRequest<Decision>,
) -> laravel::Result<Response> {
    let (form, request) = input.into_parts();
    let asked = Authorization {
        client_id: form.client_id,
        redirect_uri: form.redirect_uri,
        response_type: form.response_type,
        code_challenge: form.code_challenge,
        code_challenge_method: form.code_challenge_method,
        state: form.state,
        scope: form.scope,
        resource: form.resource,
    };
    // The form came through the browser, so nothing in it is taken on trust.
    let checked = match check(&asked).await? {
        Ok(checked) => checked,
        Err(problem) => return refuse(&asked, problem),
    };
    if !form.approve {
        return refuse(&asked, Problem::Return("access_denied", "They said no."));
    }

    let team_id = form.team_id.unwrap_or_default();
    if Membership::role_of(user.id, team_id).await?.is_none() {
        invalid!(team_id => "Pick one of your teams.");
    }
    let access = form.access.unwrap_or_default();
    let granted =
        Scope::for_access(&access).filter(|_| accesses(&checked.scopes).contains(&access.as_str()));
    let Some((scopes, said)) = granted else {
        invalid!(access => "Pick what the app may do.");
    };

    let name: String = checked.client.client_name.chars().take(64).collect();
    let code = oauth::issue_code(Grant {
        user_id: user.id,
        team_id,
        client_id: checked.client.client_id,
        client_name: name.clone(),
        redirect_uri: checked.redirect_uri.clone(),
        code_challenge: checked.code_challenge,
        scopes: Scope::join(&scopes),
    })
    .await?;
    AuditLog::record(
        &request,
        team_id,
        &user,
        "token.connected",
        format!("Let {name} connect with {said} access"),
    )
    .await?;
    back(
        &checked.redirect_uri,
        asked.state.as_deref(),
        &[("code", &code)],
    )
}

#[laravel::input]
#[validate(anyone)]
pub struct TokenRequest {
    grant_type: Option<String>,
    client_id: Option<String>,
    code: Option<String>,
    redirect_uri: Option<String>,
    code_verifier: Option<String>,
    refresh_token: Option<String>,
}

pub async fn token(request: Request) -> laravel::Result<Response> {
    // Codes and tokens are far too long to guess; this only spares the
    // droplet a flood.
    if let Err(limited) = rate_limit::attempt(
        &format!("oauth-token:{}", request.ip()),
        Limit::per_minute(60),
    )
    .await?
    {
        let seconds = limited.retry_after().as_secs().max(1);
        return Ok(token_error(429, "temporarily_unavailable")
            .with_header("retry-after", seconds.to_string()));
    }
    let Ok(form) = request.parse::<TokenRequest>() else {
        return Ok(token_error(400, "invalid_request"));
    };
    let Some(client_id) = form.client_id else {
        return Ok(token_error(400, "invalid_request"));
    };

    let tokens = match form.grant_type.as_deref() {
        Some("authorization_code") => {
            let (Some(code), Some(redirect_uri), Some(verifier)) =
                (form.code, form.redirect_uri, form.code_verifier)
            else {
                return Ok(token_error(400, "invalid_request"));
            };
            oauth::redeem_code(&code, &client_id, &redirect_uri, &verifier).await?
        }
        Some("refresh_token") => {
            let Some(refresh_token) = form.refresh_token else {
                return Ok(token_error(400, "invalid_request"));
            };
            oauth::refresh(&refresh_token, &client_id).await?
        }
        _ => return Ok(token_error(400, "unsupported_grant_type")),
    };
    Ok(match tokens {
        Some(tokens) => Json(tokens)
            .into_response()
            .with_header("cache-control", "no-store"),
        None => token_error(400, "invalid_grant"),
    })
}

fn token_error(status: u16, error: &str) -> Response {
    Json(json!({ "error": error }))
        .into_response()
        .with_status(status)
        .with_header("cache-control", "no-store")
}
