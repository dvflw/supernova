//! Resend's email API.

use laravel::http::client;
use laravel::mail::{Address, Email, SentMessage};
use serde_json::{Map, Value, json};

pub const ENDPOINT: &str = "https://api.resend.com/emails";

pub(super) async fn send(
    api_key: &str,
    from: &Address,
    email: &Email,
) -> laravel::Result<SentMessage> {
    let accepted: Value = client::post(ENDPOINT)
        .token(api_key)
        // A retry of the same email isn't delivered twice.
        .header("Idempotency-Key", email.id())
        .json(payload(from, email))
        .ensure_successful()
        .await?
        .json()?;

    Ok(SentMessage::new(
        accepted["id"].as_str().unwrap_or(email.id()),
    ))
}

/// Checks a key against Resend. A key with only Sending access can't read
/// anything, but Resend's refusal says that's what it is.
pub(super) async fn verify(api_key: &str) -> Result<(), String> {
    let response = client::get("https://api.resend.com/domains?limit=1")
        .token(api_key)
        .accept_json()
        .await
        .map_err(|error| format!("Couldn't reach Resend: {error}"))?;
    if response.successful() {
        return Ok(());
    }
    let status = response.status().as_u16();
    let body: Value = response.json().unwrap_or_default();
    match (status, body["name"].as_str()) {
        (401, Some("restricted_api_key")) => Ok(()),
        (400 | 401 | 403, _) => Err("Resend didn't accept that API key.".into()),
        _ => Err(format!("Resend answered with HTTP {status}. Try again.")),
    }
}

fn payload(from: &Address, email: &Email) -> Value {
    let addresses = |list: &[Address]| -> Value { list.iter().map(ToString::to_string).collect() };

    let mut body = Map::new();
    body.insert("from".into(), from.to_string().into());
    body.insert("subject".into(), email.subject().into());
    for (field, list) in [
        ("to", email.to()),
        ("cc", email.cc()),
        ("bcc", email.bcc()),
        ("reply_to", email.reply_to()),
    ] {
        if !list.is_empty() {
            body.insert(field.into(), addresses(list));
        }
    }
    if let Some(text) = email.text() {
        body.insert("text".into(), text.into());
    }
    if let Some(html) = email.html() {
        body.insert("html".into(), html.into());
    }
    if !email.headers().is_empty() {
        let headers: Map<String, Value> = email
            .headers()
            .iter()
            .map(|(name, value)| (name.clone(), value.clone().into()))
            .collect();
        body.insert("headers".into(), headers.into());
    }
    if !email.tags().is_empty() {
        let tags = email
            .tags()
            .iter()
            .map(|(name, value)| json!({ "name": name, "value": value }))
            .collect();
        body.insert("tags".into(), tags);
    }
    body.into()
}
