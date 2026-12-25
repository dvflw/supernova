//! The MCP server at `/mcp`: Model Context Protocol over Streamable HTTP, so
//! Claude and other agents can see and (later) change what Supernova runs.
//!
//! It's stateless: every POST carries one JSON-RPC message (or a batch) and
//! gets a JSON answer, with no session id and no server-sent events, which
//! the protocol allows. Each request is authenticated with a personal
//! access token (`Authorization: Bearer snp_…`) that acts as its owner
//! within one team, through the same policies as the dashboard, and each
//! tool call goes in that team's audit log.

mod databases;
pub mod tools;

/// Requests (a batch counts once) each token may make a minute.
pub const CALLS_PER_MINUTE: u32 = 120;

use laravel::model::create;
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use serde_json::{Value, json};

use crate::models::{AuditLog, Membership, PersonalAccessToken, Role, Team, User};

/// The newest protocol version we speak; older ones a client asks for are
/// accepted as they are (tools work the same in each).
pub const PROTOCOL_VERSION: &str = "2025-06-18";
const SUPPORTED: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "Supernova hosts a team's websites: projects hold sites, each served from Cloudflare (static sites on Workers, Next.js sites in containers on the team's droplet). Sites are named by slug or domain; pass the project's slug too when two projects share a site slug. Start with list_sites.";

/// Who is calling: the token's owner, in the token's team.
pub struct Caller {
    pub user: User,
    pub team: Team,
    pub role: Role,
    pub token: PersonalAccessToken,
    pub ip: Option<std::net::IpAddr>,
}

impl Caller {
    /// Whether their role lets them deploy and change sites (members up).
    pub fn edits_content(&self) -> bool {
        self.role.edits_content()
    }

    /// Whether their role lets them change DNS and alerts (admins, owners).
    pub fn manages_team(&self) -> bool {
        self.role.manages_team()
    }

    /// Writes a change to the team's audit log, as the dashboard would.
    pub async fn audit(&self, action: &str, description: impl Into<String>) -> laravel::Result<()> {
        let description: String = description.into();
        create!(AuditLog {
            team_id: self.team.id,
            user_id: self.user.id,
            action,
            description: &description,
            ip: self.ip,
        })
        .await?;
        Ok(())
    }
}

/// A JSON-RPC error.
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

pub async fn handle(request: Request) -> laravel::Result<Response> {
    // Browsers send Origin; agents don't. A page on another site must not
    // be able to use a token it somehow holds.
    if let Some(origin) = request.header("origin") {
        let ours = laravel::config().app.url.trim_end_matches('/').to_string();
        if origin.trim_end_matches('/') != ours {
            return Ok(rpc_failure(
                Value::Null,
                -32000,
                "Requests from web pages aren't allowed.",
            )
            .with_status(403));
        }
    }

    let caller = match authenticate(&request).await? {
        Ok(caller) => caller,
        Err(message) => {
            return Ok(rpc_failure(Value::Null, -32001, message)
                .with_status(401)
                .with_header("www-authenticate", crate::oauth::challenge()));
        }
    };

    // Per token: plenty for an agent at work, not enough to hammer the
    // droplet or Cloudflare's API with a leaked one.
    if let Err(limited) = rate_limit::attempt(
        &format!("mcp:{}", caller.token.id),
        Limit::per_minute(CALLS_PER_MINUTE),
    )
    .await?
    {
        let seconds = limited.retry_after().as_secs().max(1);
        return Ok(rpc_failure(
            Value::Null,
            -32000,
            &format!("Too many requests with this token. Try again in {seconds} seconds."),
        )
        .with_status(429)
        .with_header("retry-after", seconds.to_string()));
    }

    let Ok(body) = request.json::<Value>() else {
        return Ok(rpc_failure(Value::Null, -32700, "The body isn't JSON.").with_status(400));
    };

    let answers = match body {
        Value::Array(messages) if !messages.is_empty() => {
            let mut answers = Vec::new();
            for message in messages {
                if let Some(answer) = answer(&caller, &request, message).await? {
                    answers.push(answer);
                }
            }
            (!answers.is_empty()).then_some(Value::Array(answers))
        }
        Value::Object(_) => answer(&caller, &request, body).await?,
        _ => {
            return Ok(
                rpc_failure(Value::Null, -32600, "Send a JSON-RPC message.").with_status(400)
            );
        }
    };

    Ok(match answers {
        Some(answers) => Json(answers).into_response(),
        // Only notifications and responses: nothing to say back.
        None => ().with_status(202),
    })
}

/// GET and DELETE: there's no event stream or session to open or end.
pub async fn not_allowed() -> Response {
    ().with_status(405).with_header("allow", "POST")
}

async fn authenticate(request: &Request) -> laravel::Result<Result<Caller, &'static str>> {
    let Some(bearer) = request.bearer_token() else {
        return Ok(Err("Send a Supernova access token as a Bearer token."));
    };
    let Some(token) = PersonalAccessToken::authenticate(bearer).await? else {
        return Ok(Err(
            "That access token isn't valid, or it expired or was revoked.",
        ));
    };
    // Someone who left the team keeps nothing through an old token.
    let Some(role) = Membership::role_of(token.user_id, token.team_id).await? else {
        return Ok(Err("That token's owner is no longer on its team."));
    };
    let (Some(user), Some(team)) = (
        User::find(token.user_id).await?,
        Team::find(token.team_id).await?,
    ) else {
        return Ok(Err("That access token isn't valid."));
    };
    Ok(Ok(Caller {
        user,
        team,
        role,
        token,
        ip: Some(request.ip()),
    }))
}

/// The response to one message, or `None` for a notification.
async fn answer(
    caller: &Caller,
    request: &Request,
    message: Value,
) -> laravel::Result<Option<Value>> {
    let id = message.get("id").cloned();
    let method = message.get("method").and_then(Value::as_str);
    let (Some(id), Some(method)) = (id, method) else {
        // A notification (no id), or a client's response to us: nothing to send.
        return Ok(None);
    };
    let params = message.get("params").cloned().unwrap_or(Value::Null);

    let result = match method {
        "initialize" => Ok(initialize(&params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools::list(caller) })),
        "tools/call" => call(caller, request, &params).await?,
        _ => Err(RpcError::new(
            -32601,
            format!("Supernova doesn't support {method}."),
        )),
    };

    Ok(Some(match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(error) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": error.code, "message": error.message },
        }),
    }))
}

fn initialize(params: &Value) -> Value {
    let asked = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or(PROTOCOL_VERSION);
    let version = if SUPPORTED.contains(&asked) {
        asked
    } else {
        PROTOCOL_VERSION
    };
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": {
            "name": "supernova",
            "title": "Supernova",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "instructions": INSTRUCTIONS,
    })
}

async fn call(
    caller: &Caller,
    request: &Request,
    params: &Value,
) -> laravel::Result<Result<Value, RpcError>> {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return Ok(Err(RpcError::new(-32602, "Name the tool to call.")));
    };
    let Some(tool) = tools::find(name) else {
        return Ok(Err(RpcError::new(
            -32602,
            format!("There's no tool named {name}."),
        )));
    };
    if !caller.token.allows(tool.scope) {
        return Ok(Err(RpcError::new(
            -32602,
            format!(
                "This token can't call {name}; it needs the {} scope.",
                tool.scope.as_str()
            ),
        )));
    }
    let arguments = params.get("arguments").cloned().unwrap_or(json!({}));

    let outcome = tools::run(tool.name, caller, arguments).await;
    // Every call is audited, whatever came of it.
    create!(AuditLog {
        team_id: caller.team.id,
        user_id: caller.user.id,
        action: format!("mcp.{name}"),
        description: format!(
            "Called {name} through MCP with the token {}",
            caller.token.name
        ),
        ip: request.ip(),
    })
    .await?;

    Ok(Ok(match outcome {
        Ok(Ok(value)) => json!({
            "content": [{ "type": "text", "text": serde_json::to_string_pretty(&value)? }],
            "structuredContent": value,
            "isError": false,
        }),
        // Something the agent can fix, such as a site name that matches nothing.
        Ok(Err(message)) => json!({
            "content": [{ "type": "text", "text": message }],
            "isError": true,
        }),
        Err(error) => {
            tracing::warn!(tool = name, %error, "an MCP tool failed");
            json!({
                "content": [{ "type": "text", "text": "Supernova hit an error running that tool. Try again shortly." }],
                "isError": true,
            })
        }
    }))
}

fn rpc_failure(id: Value, code: i64, message: &str) -> Response {
    Json(json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    }))
    .into_response()
}
