//! Apps connected to a team. Connecting is a sign-in of its own, because a
//! self-hosted app can be at any address: the app sends an admin to
//! `/connect`, which shows that address, and gets a code to swap for its
//! token (authorization code with PKCE, as in OAuth).
//!
//! Events wait in `connection_events` until they arrive, in order, and are
//! tried for three days. They're signed like alert webhooks (see
//! `crate::alert_channels`).

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use laravel::cache;
use laravel::db::{self, FromRow, col, values};
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;

use crate::alert_channels;
use crate::models::personal_access_token::{hash, random_secret};
use crate::models::{ChannelKind, Connection, Deployment, Project, Site};

pub const PREFIX: &str = "snc_";

/// How long an app has to swap its code.
const CODE_SECONDS: i64 = 60;
/// Events sent to one app in a run.
const PER_RUN: u64 = 50;
/// How long an event is tried before it's dropped.
const TRIED_DAYS: i64 = 3;
/// The longest wait between two tries.
const MAX_WAIT: i64 = 3600;

/// What an app asks for.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Asked {
    pub name: String,
    pub redirect_uri: String,
    pub code_challenge: String,
    pub webhook_url: Option<String>,
}

fn origin(url: &Url) -> String {
    url.origin().ascii_serialization()
}

impl Asked {
    /// Where the app is, as the approval page shows it, or why it can't
    /// connect.
    pub fn check(&self) -> Result<String, &'static str> {
        let uri = Url::parse(&self.redirect_uri).map_err(|_| "The app sent no return address.")?;
        let local = uri.scheme() == "http"
            && matches!(uri.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        if !(uri.scheme() == "https" || local)
            || !uri.username().is_empty()
            || uri.password().is_some()
            || uri.fragment().is_some()
        {
            return Err("The app has to be at an https:// address.");
        }
        if self.code_challenge.len() != 43 {
            return Err("The app sent no S256 code_challenge.");
        }
        if let Some(webhook) = &self.webhook_url {
            alert_channels::check_url(ChannelKind::Webhook, webhook)
                .map_err(|_| "Events can only go to a public https:// address.")?;
            // The page names one address, so events can't go to another.
            if Url::parse(webhook).is_ok_and(|webhook| origin(&webhook) != origin(&uri)) {
                return Err("The app wants its events at another address than its own.");
            }
        }
        let host = uri.host_str().unwrap_or_default();
        Ok(match uri.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        })
    }
}

#[derive(Serialize, Deserialize)]
struct Grant {
    team_id: i64,
    host: String,
    asked: Asked,
}

fn code_key(code: &str) -> String {
    format!("connect:code:{}", hash(code))
}

/// Makes the code an approved app swaps for its token. It works once.
pub async fn issue_code(team_id: i64, host: String, asked: Asked) -> laravel::Result<String> {
    let code = random_secret()?;
    let grant = Grant {
        team_id,
        host,
        asked,
    };
    cache::put(&code_key(&code), grant, CODE_SECONDS.seconds()).await?;
    Ok(code)
}

/// A new connection, with the token and the secret that are only said once.
pub struct Connected {
    pub connection: Connection,
    pub token: String,
    pub secret: String,
}

/// Swaps a code for a connection; `None` when the code or its verifier is
/// wrong. An app that connects again replaces its earlier connection.
pub async fn redeem(
    code: &str,
    redirect_uri: &str,
    verifier: &str,
) -> laravel::Result<Option<Connected>> {
    let key = code_key(code);
    if !cache::add(&format!("{key}:used"), true, (CODE_SECONDS * 2).seconds()).await? {
        return Ok(None);
    }
    let Some(grant) = cache::pull::<Grant>(&key).await? else {
        return Ok(None);
    };
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    if grant.asked.code_challenge != challenge || grant.asked.redirect_uri != redirect_uri {
        return Ok(None);
    }

    let token = format!("{PREFIX}{}", random_secret()?);
    let secret = random_secret()?;
    let connection = db::transaction(async |_| {
        Connection::query()
            .filter(Connection::team_id.eq(grant.team_id))
            .filter(Connection::host.eq(grant.host.as_str()))
            .delete()
            .await?;
        create!(Connection {
            team_id: grant.team_id,
            name: grant.asked.name,
            host: grant.host,
            token_hash: hash(&token),
            webhook_url: grant.asked.webhook_url.as_deref(),
            secret: secret.clone(),
        })
        .await
    })
    .await?;
    Ok(Some(Connected {
        connection,
        token,
        secret,
    }))
}

/// The connection a token belongs to, noting that it was used.
pub async fn authenticate(token: &str) -> laravel::Result<Option<Connection>> {
    if !token.starts_with(PREFIX) {
        return Ok(None);
    }
    let Some(mut connection) = Connection::query()
        .filter(Connection::token_hash.eq(hash(token)))
        .first()
        .await?
    else {
        return Ok(None);
    };
    let now = laravel::now().timestamp();
    // At most once a minute, so a busy app doesn't write on every call.
    if connection
        .last_used_at
        .is_none_or(|used| now.as_second() - used.as_second() >= 60)
    {
        update!(connection {
            last_used_at: Some(now)
        })
        .await?;
    }
    Ok(Some(connection))
}

/// Tells the team's apps that something happened to a site. Never fails:
/// what happened doesn't wait for it.
pub async fn tell(site: &Site, event: &str, data: Value) {
    if let Err(error) = queue(site, event, data).await {
        tracing::warn!(site = site.id, event, %error, "couldn't queue an event");
    }
}

async fn queue(site: &Site, event: &str, data: Value) -> laravel::Result<()> {
    let Some(project) = Project::find(site.project_id).await? else {
        return Ok(());
    };
    let ids: Vec<i64> = Connection::query()
        .filter(Connection::team_id.eq(project.team_id))
        .filter(Connection::webhook_url.is_not_null())
        .pluck(Connection::id)
        .await?;
    let now = laravel::now().timestamp();
    for connection_id in ids {
        let body = json!({
            // The same on every try, so the app can skip one it has.
            "id": random_secret()?,
            "event": event,
            "created_at": now,
            "site": {
                "id": site.id,
                "slug": site.slug,
                "name": site.name,
                "domain": site.domain,
                "project": project.slug,
            },
            "data": data,
        });
        db::table("connection_events")
            .insert(values! {
                connection_id: connection_id,
                body: body.to_string(),
                next_attempt_at: now,
                created_at: now,
            })
            .await?;
    }
    Ok(())
}

/// Tells the team's apps how a deployment ended.
pub async fn tell_deployed(deployment_id: i64, worked: bool) {
    let told = async {
        let Some(deployment) = Deployment::find(deployment_id).await? else {
            return Ok(());
        };
        // A closed pull request's preview is on its way out.
        if deployment.cancelled_at.is_some() {
            return Ok(());
        }
        let Some(site) = Site::find(deployment.site_id).await? else {
            return Ok(());
        };
        let event = match (worked, deployment.pull_request) {
            (true, None) => "deployment.live",
            (true, Some(_)) => "preview.ready",
            (false, _) => "deployment.failed",
        };
        let page = crate::deploy_status::site_url(&site).await?;
        queue(&site, event, deployment_json(&site, &page, &deployment)).await
    };
    if let Err(error) = told.await as laravel::Result<()> {
        tracing::warn!(deployment_id, %error, "couldn't queue a deployment's event");
    }
}

/// A deployment as apps see it, `page` being its site's. Its error stays out:
/// a build's output can hold anything.
pub fn deployment_json(site: &Site, page: &str, deployment: &Deployment) -> Value {
    json!({
        "id": deployment.id,
        "status": deployment.status,
        "trigger": deployment.trigger,
        "repository": site.repository,
        "branch": deployment.branch,
        "commit": deployment.commit_sha,
        "message": deployment.commit_message.as_deref().and_then(|text| text.lines().next()),
        "pull_request": deployment.pull_request,
        "url": match deployment.pull_request {
            Some(_) => deployment.preview_url.clone(),
            None => site.domain.as_ref().map(|domain| format!("https://{domain}")),
        },
        "started_at": deployment.started_at,
        "finished_at": deployment.finished_at,
        "dashboard_url": format!("{page}/deployments/{}", deployment.id),
    })
}

#[derive(FromRow)]
struct Waiting {
    id: i64,
    body: String,
    attempts: i32,
    next_attempt_at: Timestamp,
}

/// Sends the events that are due, each app's in order.
pub async fn deliver_due() -> laravel::Result<()> {
    crate::support::exclusive("connection-events", async {
        let now = laravel::now();
        db::table("connection_events")
            .filter(col("created_at").lt(now.minus(TRIED_DAYS.days()).timestamp()))
            .delete()
            .await?;
        let ids: Vec<i64> = db::table("connection_events")
            .filter(col("next_attempt_at").le(now.timestamp()))
            .distinct()
            .pluck("connection_id")
            .await?;
        let connections = Connection::query()
            .filter(Connection::id.is_in(&ids))
            .get()
            .await?;
        // One slow app doesn't hold up another.
        let sent = connections.into_iter().map(deliver);
        for result in futures_util::future::join_all(sent).await {
            result?;
        }
        Ok(())
    })
    .await
}

async fn deliver(mut connection: Connection) -> laravel::Result<()> {
    let Some(url) = connection.webhook_url.clone() else {
        return Ok(());
    };
    let waiting: Vec<Waiting> = db::table("connection_events")
        .select(["id", "body", "attempts", "next_attempt_at"])
        .filter(col("connection_id").eq(connection.id))
        .order_by(col("id").asc())
        .limit(PER_RUN)
        .get()
        .await?;
    let now = laravel::now().timestamp();
    // The oldest goes first, so while it waits for its next try, so do the rest.
    if waiting
        .first()
        .is_none_or(|first| first.next_attempt_at > now)
    {
        return Ok(());
    }
    for event in waiting {
        let row = db::table("connection_events").filter(col("id").eq(event.id));
        let secret = connection.secret.as_str();
        match alert_channels::post_signed(url.as_str(), secret, event.body).await {
            Ok(()) => {
                row.delete().await?;
                update!(connection {
                    last_sent_at: Some(now),
                    last_error: None::<String>
                })
                .await?;
            }
            Err(error) => {
                let wait = (60 << event.attempts.min(6)).min(MAX_WAIT);
                row.update(values! {
                    attempts: event.attempts + 1,
                    next_attempt_at: laravel::now().plus(wait.seconds()).timestamp(),
                })
                .await?;
                tracing::warn!(connection = connection.id, %error, "an app didn't take an event");
                update!(connection {
                    last_error: Some(error)
                })
                .await?;
                break;
            }
        }
    }
    Ok(())
}
