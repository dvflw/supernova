//! GitHub App plumbing: the manifest flow that creates the app, app JWTs,
//! short-lived installation tokens, and webhook signatures.

use std::collections::BTreeMap;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use hmac::{Hmac, KeyInit, Mac};
use laravel::cache;
use laravel::http::client::{self, PendingRequest};
use laravel::prelude::*;
use ring::rand::SystemRandom;
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;

use crate::models::GithubApp;

pub const API: &str = "https://api.github.com";

/// The app's settings for GitHub's manifest flow. GitHub creates the app from
/// it, then sends the browser back to `redirect_url` with a code.
pub fn manifest(app_url: &str, name: &str) -> Value {
    let app_url = app_url.trim_end_matches('/');

    json!({
        "name": name,
        "url": app_url,
        "hook_attributes": { "url": format!("{app_url}/webhooks/github"), "active": true },
        "redirect_url": format!("{app_url}/github/manifest"),
        "setup_url": format!("{app_url}/github/setup"),
        "setup_on_update": true,
        // GitHub then asks the installer to authorize the app and sends a
        // code with the installation ID, so Supernova can check that they
        // can really see that installation before linking it.
        "request_oauth_on_install": true,
        "callback_urls": [format!("{app_url}/github/setup")],
        // Private apps can only be installed on the account that owns them,
        // and client repositories often live in other organizations. Anyone
        // could install a public app, but an installation only reaches a team
        // through the signed-in, state-checked setup flow.
        "public": true,
        "default_permissions": {
            "contents": "read",
            "metadata": "read",
            "deployments": "write",
            "statuses": "write",
            "pull_requests": "write",
            "checks": "write",
        },
        "default_events": ["push", "pull_request"],
    })
}

/// What GitHub returns when it converts a manifest code into an app.
#[derive(Clone, Debug, Deserialize)]
pub struct CreatedApp {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub owner: Owner,
    pub html_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub webhook_secret: String,
    pub pem: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Owner {
    pub login: String,
    #[serde(rename = "type", default)]
    pub kind: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Installation {
    pub id: i64,
    pub account: Owner,
    pub suspended_at: Option<String>,
    /// Its settings page on GitHub, where new permissions are accepted.
    #[serde(default)]
    pub html_url: String,
    /// What the account granted, such as `contents: read`.
    #[serde(default)]
    pub permissions: Option<BTreeMap<String, String>>,
    /// The webhooks it sends.
    #[serde(default)]
    pub events: Option<Vec<String>>,
}

/// What Supernova does with each permission: its name in the API and on
/// GitHub's settings page, whether it needs write access, and why.
const PERMISSIONS: [(&str, &str, bool, &str); 3] = [
    ("contents", "Contents", false, "downloading code to build"),
    (
        "deployments",
        "Deployments",
        true,
        "showing deploys on GitHub",
    ),
    (
        "pull_requests",
        "Pull requests",
        true,
        "previews and their comments",
    ),
];

const EVENTS: [(&str, &str, &str); 2] = [
    ("push", "Push event", "deploying on push"),
    ("pull_request", "Pull request event", "starting previews"),
];

/// Something the installation should have been granted and wasn't.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Missing {
    pub permission: String,
    pub used_for: &'static str,
}

impl Installation {
    /// The permissions and events Supernova needs and this account hasn't
    /// granted, for example because the app asked for them after it was
    /// installed and nobody accepted.
    pub fn missing(&self) -> Vec<Missing> {
        let mut missing = Vec::new();
        if let Some(granted) = &self.permissions {
            for (key, name, write, used_for) in PERMISSIONS {
                let level = granted.get(key).map(String::as_str);
                let ok = match level {
                    Some("write" | "admin") => true,
                    Some("read") => !write,
                    _ => false,
                };
                if !ok {
                    let access = if write { "Read and write" } else { "Read-only" };
                    missing.push(Missing {
                        permission: format!("{name}: {access}"),
                        used_for,
                    });
                }
            }
        }
        if let Some(events) = &self.events {
            for (key, name, used_for) in EVENTS {
                if !events.iter().any(|event| event == key) {
                    missing.push(Missing {
                        permission: name.into(),
                        used_for,
                    });
                }
            }
        }
        missing
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Repository {
    pub full_name: String,
    pub default_branch: String,
    pub private: bool,
    pub html_url: String,
}

fn request() -> PendingRequest {
    client::base_url(API)
        .header("accept", "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
        .header("user-agent", "supernova")
        .timeout(20.seconds())
        .ensure_successful()
}

/// Turns the code from the manifest flow into the new app's credentials.
/// The code works once, within an hour.
pub async fn convert_manifest(code: &str) -> laravel::Result<CreatedApp> {
    Ok(request()
        .post("/app-manifests/{code}/conversions")
        .url_parameters([("code", code)])
        .await?
        .json()?)
}

pub async fn installation(app: &GithubApp, installation_id: i64) -> laravel::Result<Installation> {
    Ok(request()
        .get("/app/installations/{id}")
        .url_parameters([("id", installation_id.to_string())])
        .token(jwt(app)?)
        .await?
        .json()?)
}

/// A token that acts as the installation, cached until shortly before it
/// expires (GitHub issues them for an hour).
pub async fn installation_token(app: &GithubApp, installation_id: i64) -> laravel::Result<String> {
    let key = format!("github:installation-token:{}:{installation_id}", app.app_id);
    let app = app.clone();

    cache::remember(&key, 50.minutes(), async move || {
        let response: Value = request()
            .post("/app/installations/{id}/access_tokens")
            .url_parameters([("id", installation_id.to_string())])
            .token(jwt(&app)?)
            .await?
            .json()?;

        response["token"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| laravel::Error::msg("GitHub returned no installation token"))
    })
    .await
}

/// The repositories an installation can read.
pub async fn repositories(
    app: &GithubApp,
    installation_id: i64,
) -> laravel::Result<Vec<Repository>> {
    let token = installation_token(app, installation_id).await?;
    let mut repositories = Vec::new();

    for page in 1..=10 {
        let response: Value = request()
            .get("/installation/repositories")
            .query(json!({ "per_page": 100, "page": page }))
            .token(&token)
            .await?
            .json()?;
        let batch: Vec<Repository> = serde_json::from_value(response["repositories"].clone())?;
        let done = batch.len() < 100;
        repositories.extend(batch);
        if done {
            break;
        }
    }

    repositories.sort_by(|a, b| a.full_name.cmp(&b.full_name));
    Ok(repositories)
}

/// The installation IDs the person behind an OAuth `code` can access,
/// asked as that person rather than as the app.
pub async fn user_installations(app: &GithubApp, code: &str) -> laravel::Result<Vec<i64>> {
    let response: Value = client::base_url("https://github.com")
        .accept_json()
        .timeout(20.seconds())
        .ensure_successful()
        .post("/login/oauth/access_token")
        .json(json!({
            "client_id": app.client_id,
            "client_secret": app.client_secret.as_str(),
            "code": code,
        }))
        .await?
        .json()?;
    let token = response["access_token"]
        .as_str()
        .ok_or_else(|| laravel::Error::msg("GitHub didn't confirm who installed the app"))?
        .to_string();

    let mut ids = Vec::new();
    for page in 1..=10 {
        let response: Value = request()
            .get("/user/installations")
            .query(json!({ "per_page": 100, "page": page }))
            .token(&token)
            .await?
            .json()?;
        let batch: Vec<i64> = response["installations"]
            .as_array()
            .map(|list| list.iter().filter_map(|i| i["id"].as_i64()).collect())
            .unwrap_or_default();
        let done = batch.len() < 100;
        ids.extend(batch);
        if done {
            break;
        }
    }

    Ok(ids)
}

/// The repository at `sha` as a gzipped tarball. `repository` is
/// `owner/name`; the archive holds one top-level folder.
pub async fn tarball(token: &str, repository: &str, sha: &str) -> laravel::Result<Vec<u8>> {
    let (owner, name) = repository
        .split_once('/')
        .ok_or_else(|| laravel::Error::msg("the repository should be owner/name"))?;

    Ok(request()
        .get("/repos/{owner}/{name}/tarball/{sha}")
        .url_parameters([("owner", owner), ("name", name), ("sha", sha)])
        .token(token)
        .timeout(5.minutes())
        .await?
        .bytes()
        .to_vec())
}

/// The newest commit of a branch.
#[derive(Clone, Debug, PartialEq)]
pub struct Head {
    pub sha: String,
    pub message: Option<String>,
    pub author: Option<String>,
}

/// The newest commit of `branch`, or `None` when the repository or branch
/// isn't there (or the installation can't see it).
pub async fn branch_head(
    token: &str,
    repository: &str,
    branch: &str,
) -> laravel::Result<Option<Head>> {
    let (owner, name) = split(repository)?;
    let response = client::base_url(API)
        .header("accept", "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
        .header("user-agent", "supernova")
        .timeout(20.seconds())
        .get("/repos/{owner}/{name}/commits/{head}")
        .url_parameters([
            ("owner", owner.to_string()),
            ("name", name.to_string()),
            // Spelled out, so a tag with the same name isn't used.
            ("head", format!("heads/{branch}")),
        ])
        .token(token)
        .await?;
    match response.status().as_u16() {
        200..=299 => {}
        // 409 is an empty repository, 422 an unknown branch.
        404 | 409 | 422 => return Ok(None),
        status => {
            return Err(laravel::Error::msg(format!(
                "GitHub couldn't find the branch's newest commit (HTTP {status})"
            )));
        }
    }
    let body: Value = response.json()?;
    let sha = body["sha"]
        .as_str()
        .ok_or_else(|| laravel::Error::msg("GitHub returned no commit"))?;
    Ok(Some(Head {
        sha: sha.to_string(),
        message: body["commit"]["message"]
            .as_str()
            .map(|message| message.chars().take(2000).collect()),
        author: body["author"]["login"].as_str().map(str::to_string),
    }))
}

/// Records a deployment of `sha` to `environment` on GitHub, so the commit
/// and pull request show it. Returns GitHub's deployment ID.
pub async fn create_deployment(
    token: &str,
    repository: &str,
    sha: &str,
    environment: &str,
    description: &str,
) -> laravel::Result<i64> {
    let (owner, name) = split(repository)?;
    let response: Value = request()
        .post("/repos/{owner}/{name}/deployments")
        .url_parameters([("owner", owner), ("name", name)])
        .token(token)
        .json(serde_json::json!({
            "ref": sha,
            "environment": environment,
            "description": description,
            // Supernova deploys the commit it was given; GitHub shouldn't
            // merge the default branch in or wait for checks.
            "auto_merge": false,
            "required_contexts": [],
            "production_environment": environment == "production",
        }))
        .await?
        .json()?;

    response["id"]
        .as_i64()
        .ok_or_else(|| laravel::Error::msg("GitHub returned no deployment ID"))
}

/// One state of a GitHub deployment: `in_progress`, `success`, `failure`
/// or `error`. `log_url` points at the deployment's page in Supernova;
/// `environment_url` at the live site.
pub async fn deployment_status(
    token: &str,
    repository: &str,
    deployment_id: i64,
    state: &str,
    log_url: &str,
    environment_url: Option<&str>,
    description: &str,
) -> laravel::Result<()> {
    let (owner, name) = split(repository)?;
    let mut body = serde_json::json!({
        "state": state,
        "log_url": log_url,
        "description": description.chars().take(140).collect::<String>(),
        // Only retires non-production deployments; Supernova retires the
        // replaced production one itself (deploy_status).
        "auto_inactive": true,
    });
    if let Some(url) = environment_url {
        body["environment_url"] = Value::String(url.to_string());
    }
    request()
        .post("/repos/{owner}/{name}/deployments/{id}/statuses")
        .url_parameters([
            ("owner", owner),
            ("name", name),
            ("id", &deployment_id.to_string()),
        ])
        .token(token)
        .json(body)
        .await?;

    Ok(())
}

/// The files that differ between `base` and `head`, or `None` when GitHub
/// can't say (it lists at most 300) and the caller should assume the worst.
pub async fn changed_files(
    token: &str,
    repository: &str,
    base: &str,
    head: &str,
) -> laravel::Result<Option<Vec<String>>> {
    let (owner, name) = split(repository)?;
    let response = client::base_url(API)
        .header("accept", "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
        .header("user-agent", "supernova")
        .timeout(20.seconds())
        .get("/repos/{owner}/{name}/compare/{range}")
        .url_parameters([
            ("owner", owner.to_string()),
            ("name", name.to_string()),
            ("range", format!("{base}...{head}")),
        ])
        .token(token)
        .await?;
    // A force push can leave `base` unknown.
    if !response.successful() {
        return Ok(None);
    }
    let body: Value = response.json()?;
    // After a force push the two have diverged, and this comparison leaves
    // out what `base` had.
    if !matches!(body["status"].as_str(), Some("ahead" | "identical")) {
        return Ok(None);
    }
    Ok(file_names(&body["files"], 300))
}

/// The files a pull request changes, or `None` when GitHub can't say or
/// there are too many for one page.
pub async fn pull_request_files(
    token: &str,
    repository: &str,
    number: i32,
) -> laravel::Result<Option<Vec<String>>> {
    let (owner, name) = split(repository)?;
    let response = client::base_url(API)
        .header("accept", "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
        .header("user-agent", "supernova")
        .timeout(20.seconds())
        .get("/repos/{owner}/{name}/pulls/{number}/files?per_page=100")
        .url_parameters([
            ("owner", owner.to_string()),
            ("name", name.to_string()),
            ("number", number.to_string()),
        ])
        .token(token)
        .await?;
    if !response.successful() {
        return Ok(None);
    }
    Ok(file_names(&response.json()?, 100))
}

/// The names, old and new, in one of GitHub's lists of changed files, or
/// `None` if the list is as long as it can get, so some may be missing.
fn file_names(files: &Value, limit: usize) -> Option<Vec<String>> {
    let files = files.as_array().filter(|files| files.len() < limit)?;
    Some(
        files
            .iter()
            .flat_map(|file| [&file["filename"], &file["previous_filename"]])
            .filter_map(|name| name.as_str().map(str::to_string))
            .collect(),
    )
}

/// Posts a comment on a pull request and returns its ID.
pub async fn create_comment(
    token: &str,
    repository: &str,
    pull_request: i32,
    body: &str,
) -> laravel::Result<i64> {
    let (owner, name) = split(repository)?;
    let response: Value = request()
        .post("/repos/{owner}/{name}/issues/{number}/comments")
        .url_parameters([
            ("owner", owner.to_string()),
            ("name", name.to_string()),
            ("number", pull_request.to_string()),
        ])
        .token(token)
        .json(json!({ "body": body }))
        .await?
        .json()?;
    response["id"]
        .as_i64()
        .ok_or_else(|| laravel::Error::msg("GitHub returned no comment ID"))
}

/// Replaces a comment's text. Returns false when the comment is gone.
pub async fn edit_comment(
    token: &str,
    repository: &str,
    comment_id: i64,
    body: &str,
) -> laravel::Result<bool> {
    let (owner, name) = split(repository)?;
    let response = client::base_url(API)
        .header("accept", "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
        .header("user-agent", "supernova")
        .timeout(20.seconds())
        .patch("/repos/{owner}/{name}/issues/comments/{id}")
        .url_parameters([
            ("owner", owner.to_string()),
            ("name", name.to_string()),
            ("id", comment_id.to_string()),
        ])
        .token(token)
        .json(json!({ "body": body }))
        .await?;
    match response.status().as_u16() {
        200..=299 => Ok(true),
        404 | 410 => Ok(false),
        status => Err(laravel::Error::msg(format!(
            "GitHub couldn't edit the comment (HTTP {status})"
        ))),
    }
}

fn split(repository: &str) -> laravel::Result<(&str, &str)> {
    repository
        .split_once('/')
        .ok_or_else(|| laravel::Error::msg("the repository should be owner/name"))
}

/// A JSON Web Token that authenticates as the app itself, valid for nine
/// minutes (GitHub allows ten) and backdated a minute for clock drift.
pub fn jwt(app: &GithubApp) -> laravel::Result<String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| laravel::Error::msg(error.to_string()))?
        .as_secs() as i64;

    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
    let claims = URL_SAFE_NO_PAD.encode(
        json!({ "iat": now - 60, "exp": now + 540, "iss": app.app_id.to_string() }).to_string(),
    );
    let message = format!("{header}.{claims}");

    let key = key_pair(app.private_key.as_str())?;
    let mut signature = vec![0; key.public().modulus_len()];
    key.sign(
        &RSA_PKCS1_SHA256,
        &SystemRandom::new(),
        message.as_bytes(),
        &mut signature,
    )
    .map_err(|_| laravel::Error::msg("couldn't sign the GitHub App JWT"))?;

    Ok(format!("{message}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

/// Reads a PEM private key: PKCS#1 (what GitHub issues) or PKCS#8.
fn key_pair(pem: &str) -> laravel::Result<RsaKeyPair> {
    let pkcs8 = pem.contains("BEGIN PRIVATE KEY");
    let body: String = pem
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .collect::<Vec<_>>()
        .concat();
    let der = STANDARD
        .decode(body.trim())
        .map_err(|_| laravel::Error::msg("the GitHub App private key isn't valid PEM"))?;

    let key = if pkcs8 {
        RsaKeyPair::from_pkcs8(&der)
    } else {
        RsaKeyPair::from_der(&der)
    };
    key.map_err(|_| laravel::Error::msg("the GitHub App private key isn't an RSA key"))
}

/// Checks `X-Hub-Signature-256` against the raw body, in constant time.
pub fn verify_signature(secret: &str, body: &[u8], header: &str) -> bool {
    let Some(hex_signature) = header.strip_prefix("sha256=") else {
        return false;
    };
    let Ok(signature) = hex::decode(hex_signature) else {
        return false;
    };
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(body);
    mac.verify_slice(&signature).is_ok()
}

/// The header GitHub would send for `body`, for tests and tools.
pub fn sign(secret: &str, body: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("any key length works");
    mac.update(body);
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

#[cfg(test)]
mod tests {
    use super::{sign, verify_signature};

    #[test]
    fn signatures_must_match_the_secret_and_the_body() {
        let header = sign("s3cret", b"{\"zen\":\"hi\"}");

        assert!(verify_signature("s3cret", b"{\"zen\":\"hi\"}", &header));
        assert!(!verify_signature("other", b"{\"zen\":\"hi\"}", &header));
        assert!(!verify_signature("s3cret", b"{\"zen\":\"bye\"}", &header));
        assert!(!verify_signature("s3cret", b"{}", "sha1=abc"));
        assert!(!verify_signature("s3cret", b"{}", "sha256=zz"));
    }
}
