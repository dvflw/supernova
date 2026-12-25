//! SendGrid's v3 Web API.

use laravel::http::client;
use laravel::mail::{Address, Email, SentMessage};
use serde_json::{Map, Value, json};

pub const ENDPOINT: &str = "https://api.sendgrid.com/v3/mail/send";

pub(super) async fn send(
    api_key: &str,
    from: &Address,
    email: &Email,
) -> laravel::Result<SentMessage> {
    let response = client::post(ENDPOINT)
        .token(api_key)
        .json(payload(from, email))
        .ensure_successful()
        .await?;

    // SendGrid answers 202 with no body; the message ID is a header.
    let id = response.header("x-message-id").unwrap_or(email.id());

    Ok(SentMessage::new(id))
}

/// Checks a key against SendGrid: it must be able to send mail.
pub(super) async fn verify(api_key: &str) -> Result<(), String> {
    let response = client::get("https://api.sendgrid.com/v3/scopes")
        .token(api_key)
        .accept_json()
        .await
        .map_err(|error| format!("Couldn't reach SendGrid: {error}"))?;
    if response.status().as_u16() == 401 {
        return Err("SendGrid didn't accept that API key.".into());
    }
    let body: Value = response
        .json()
        .map_err(|_| "SendGrid sent an unexpected answer.".to_string())?;
    let scopes = body["scopes"].as_array().cloned().unwrap_or_default();
    if !scopes.iter().any(|scope| scope == "mail.send") {
        return Err("That key can't send mail. Give it the Mail Send permission.".into());
    }
    Ok(())
}

fn address(address: &Address) -> Value {
    match address.name() {
        Some(name) => json!({ "email": address.email(), "name": name }),
        None => json!({ "email": address.email() }),
    }
}

fn addresses(list: &[Address]) -> Value {
    list.iter().map(address).collect()
}

/// The `/v3/mail/send` request body for an email.
fn payload(from: &Address, email: &Email) -> Value {
    let mut personalization = Map::new();
    personalization.insert("to".into(), addresses(email.to()));
    if !email.cc().is_empty() {
        personalization.insert("cc".into(), addresses(email.cc()));
    }
    if !email.bcc().is_empty() {
        personalization.insert("bcc".into(), addresses(email.bcc()));
    }

    // SendGrid wants text/plain before text/html.
    let mut content = Vec::new();
    if let Some(text) = email.text() {
        content.push(json!({ "type": "text/plain", "value": text }));
    }
    if let Some(html) = email.html() {
        content.push(json!({ "type": "text/html", "value": html }));
    }

    let mut body = json!({
        "personalizations": [personalization],
        "from": address(from),
        "subject": email.subject(),
        "content": content,
    });
    let fields = body.as_object_mut().expect("the payload is an object");

    if !email.reply_to().is_empty() {
        fields.insert("reply_to_list".into(), addresses(email.reply_to()));
    }
    if !email.headers().is_empty() {
        let headers: Map<String, Value> = email
            .headers()
            .iter()
            .map(|(name, value)| (name.clone(), value.clone().into()))
            .collect();
        fields.insert("headers".into(), headers.into());
    }
    if !email.tags().is_empty() {
        let args: Map<String, Value> = email
            .tags()
            .iter()
            .map(|(name, value)| (name.clone(), value.clone().into()))
            .collect();
        fields.insert("custom_args".into(), args.into());
    }

    body
}
