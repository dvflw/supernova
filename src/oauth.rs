//! Signing in to the MCP server with OAuth, so Claude can connect with a
//! click instead of a pasted token: authorization code with PKCE and
//! rotating refresh tokens, as the MCP authorization spec asks.
//!
//! Apps identify themselves with a client ID metadata document (a URL that
//! serves their name and redirect URIs), so nothing registers here. Only the
//! hosts in [`CLIENT_HOSTS`] are fetched. A sign-in becomes a
//! [`PersonalAccessToken`], which `/mcp` checks like any other.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use laravel::cache;
use laravel::crypt;
use laravel::http::client::{self, reqwest};
use laravel::model::{create, update};
use laravel::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;

use crate::models::personal_access_token::{hash, random_secret};
use crate::models::{Membership, PersonalAccessToken, Scope};

/// Whose apps may sign in. A list, rather than any URL, so a request can't
/// make the server fetch an address of the caller's choosing.
pub const CLIENT_HOSTS: [&str; 1] = ["claude.ai"];

/// How long an access token works before the app has to refresh it.
pub const ACCESS_SECONDS: i64 = 3600;
/// How long an app that isn't used stays connected.
const REFRESH_DAYS: i64 = 90;
/// How long an app has to swap its code for tokens.
const CODE_SECONDS: i64 = 60;
/// How long a used refresh token still gets the same answer, for an app
/// that refreshed twice at once or lost the first response.
const REPLAY_SECONDS: i64 = 60;

/// This server's address, which is also the OAuth issuer.
pub fn issuer() -> String {
    laravel::config().app.url.trim_end_matches('/').to_string()
}

/// The MCP endpoint, which tokens are for.
pub fn resource() -> String {
    format!("{}/mcp", issuer())
}

/// What `/mcp` sends with a 401, pointing apps at the sign-in.
pub fn challenge() -> String {
    format!(
        "Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource/mcp\"",
        issuer()
    )
}

fn scopes_supported() -> Vec<&'static str> {
    Scope::ALL.iter().map(|scope| scope.as_str()).collect()
}

pub fn resource_metadata() -> Value {
    json!({
        "resource": resource(),
        "resource_name": "Supernova",
        "authorization_servers": [issuer()],
        "scopes_supported": scopes_supported(),
        "bearer_methods_supported": ["header"],
    })
}

pub fn server_metadata() -> Value {
    let issuer = issuer();
    json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/oauth/authorize"),
        "token_endpoint": format!("{issuer}/oauth/token"),
        "scopes_supported": scopes_supported(),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "token_endpoint_auth_methods_supported": ["none"],
        "code_challenge_methods_supported": ["S256"],
        "client_id_metadata_document_supported": true,
    })
}

/// An app, from its client ID metadata document.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Client {
    pub client_id: String,
    pub client_name: String,
    pub redirect_uris: Vec<String>,
}

impl Client {
    /// The app with this ID, or `None` when it isn't one we let in.
    pub async fn find(client_id: &str) -> laravel::Result<Option<Client>> {
        let Ok(url) = Url::parse(client_id) else {
            return Ok(None);
        };
        let known = url.scheme() == "https"
            && url
                .host_str()
                .is_some_and(|host| CLIENT_HOSTS.contains(&host))
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none();
        if !known {
            return Ok(None);
        }

        let key = format!("oauth:client:{}", hash(client_id));
        if let Some(client) = cache::get::<Client>(&key).await? {
            return Ok(Some(client));
        }
        let response = client::get(client_id)
            .timeout(5.seconds())
            .configure_transport(|transport| transport.redirect(reqwest::redirect::Policy::none()))
            .await;
        let client = match response {
            Ok(response) if response.status().as_u16() == 200 => response.json::<Client>().ok(),
            _ => None,
        };
        let Some(client) = client.filter(|client| client.client_id == client_id) else {
            tracing::warn!(client_id, "couldn't read an OAuth client's metadata");
            return Ok(None);
        };
        cache::put(&key, client.clone(), 5.minutes()).await?;
        Ok(Some(client))
    }

    /// Whether the app may be sent back to `uri`. Apps on someone's own
    /// computer listen on any free port, so there the port isn't compared.
    pub fn redirects_to(&self, uri: &str) -> bool {
        self.redirect_uris
            .iter()
            .any(|allowed| allowed == uri || same_loopback(allowed, uri))
    }
}

fn same_loopback(allowed: &str, asked: &str) -> bool {
    let (Ok(allowed), Ok(mut asked)) = (Url::parse(allowed), Url::parse(asked)) else {
        return false;
    };
    let loopback = allowed.scheme() == "http"
        && matches!(
            allowed.host_str(),
            Some("localhost" | "127.0.0.1" | "[::1]")
        );
    loopback && asked.set_port(allowed.port()).is_ok() && asked == allowed
}

/// What an approved sign-in's code stands for.
#[derive(Debug, Serialize, Deserialize)]
pub struct Grant {
    pub user_id: i64,
    pub team_id: i64,
    pub client_id: String,
    pub client_name: String,
    pub redirect_uri: String,
    pub code_challenge: String,
    /// As stored on the token: comma-separated.
    pub scopes: String,
}

/// Makes the code the app swaps for tokens. It works once.
pub async fn issue_code(grant: Grant) -> laravel::Result<String> {
    let code = random_secret()?;
    cache::put(&code_key(&code), grant, CODE_SECONDS.seconds()).await?;
    Ok(code)
}

fn code_key(code: &str) -> String {
    format!("oauth:code:{}", hash(code))
}

/// What the app gets from the token endpoint.
#[derive(Debug, Serialize, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    pub token_type: String,
    pub expires_in: i64,
    pub refresh_token: String,
    pub scope: String,
}

impl Tokens {
    fn new(scopes: &str) -> laravel::Result<Tokens> {
        Ok(Tokens {
            access_token: PersonalAccessToken::plaintext()?,
            token_type: "Bearer".into(),
            expires_in: ACCESS_SECONDS,
            refresh_token: format!("snr_{}", random_secret()?),
            scope: scopes.replace(',', " "),
        })
    }
}

/// Swaps a code for tokens; `None` when the code, the app or its PKCE
/// verifier is wrong.
pub async fn redeem_code(
    code: &str,
    client_id: &str,
    redirect_uri: &str,
    verifier: &str,
) -> laravel::Result<Option<Tokens>> {
    let key = code_key(code);
    // One caller at most gets past this, however many race with the code.
    if !cache::add(&format!("{key}:used"), true, (CODE_SECONDS * 2).seconds()).await? {
        return Ok(None);
    }
    let Some(grant) = cache::pull::<Grant>(&key).await? else {
        return Ok(None);
    };
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    if grant.client_id != client_id
        || grant.redirect_uri != redirect_uri
        || grant.code_challenge != challenge
        || Membership::role_of(grant.user_id, grant.team_id)
            .await?
            .is_none()
    {
        return Ok(None);
    }

    let tokens = Tokens::new(&grant.scopes)?;
    let now = laravel::now();
    create!(PersonalAccessToken {
        user_id: grant.user_id,
        team_id: grant.team_id,
        name: grant.client_name,
        token_hash: hash(&tokens.access_token),
        scopes: grant.scopes,
        expires_at: Some(now.plus(ACCESS_SECONDS.seconds()).timestamp()),
        client_id: Some(grant.client_id),
        refresh_token_hash: Some(hash(&tokens.refresh_token)),
        refresh_expires_at: Some(now.plus(REFRESH_DAYS.days()).timestamp()),
    })
    .await?;
    Ok(Some(tokens))
}

/// Swaps a refresh token for new tokens. Each works once: using an old one
/// again, after a moment's grace, disconnects the app, since either it or
/// whoever has the newer one stole it.
pub async fn refresh(refresh_token: &str, client_id: &str) -> laravel::Result<Option<Tokens>> {
    let hashed = hash(refresh_token);
    let replay = format!("oauth:rotated:{hashed}");

    let rotated = laravel::db::transaction(async |_| {
        // Two refreshes at once: the second waits here, then finds nothing.
        let Some(mut token) = PersonalAccessToken::query()
            .filter(PersonalAccessToken::refresh_token_hash.eq(&hashed))
            .filter(PersonalAccessToken::client_id.eq(client_id))
            .lock_for_update()
            .first()
            .await?
        else {
            return Ok(None);
        };
        let now = laravel::now();
        if token
            .refresh_expires_at
            .is_none_or(|expires| expires <= now.timestamp())
            || Membership::role_of(token.user_id, token.team_id)
                .await?
                .is_none()
        {
            return Ok(None);
        }
        let tokens = Tokens::new(&token.scopes)?;
        // Encrypted, and gone in a minute; the database keeps only hashes.
        cache::put(
            &replay,
            crypt::encrypt_string(&serde_json::to_string(&tokens)?)?,
            REPLAY_SECONDS.seconds(),
        )
        .await?;
        update!(token {
            token_hash: hash(&tokens.access_token),
            expires_at: Some(now.plus(ACCESS_SECONDS.seconds()).timestamp()),
            refresh_token_hash: Some(hash(&tokens.refresh_token)),
            previous_refresh_hash: Some(hashed.clone()),
            refresh_expires_at: Some(now.plus(REFRESH_DAYS.days()).timestamp()),
        })
        .await?;
        Ok(Some(tokens))
    })
    .await?;
    if rotated.is_some() {
        return Ok(rotated);
    }

    let Some(token) = PersonalAccessToken::query()
        .filter(PersonalAccessToken::previous_refresh_hash.eq(&hashed))
        .filter(PersonalAccessToken::client_id.eq(client_id))
        .first()
        .await?
    else {
        return Ok(None);
    };
    if let Some(again) = cache::get::<String>(&replay).await? {
        return Ok(Some(serde_json::from_str(&crypt::decrypt_string(&again)?)?));
    }
    tracing::warn!(
        token = token.id,
        "a used refresh token came back; disconnecting the app"
    );
    token.delete().await?;
    Ok(None)
}

/// Deletes sign-ins nobody used for so long that they can't be renewed.
pub async fn prune() -> laravel::Result<()> {
    PersonalAccessToken::query()
        .filter(PersonalAccessToken::refresh_expires_at.lt(laravel::now().timestamp()))
        .delete()
        .await?;
    Ok(())
}
