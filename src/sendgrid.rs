//! Sends email through SendGrid's v3 Web API. Laravel for Rust 0.3 ships Resend
//! and SES transports but no SMTP, so this is a small custom transport.
//!
//! The API key and sender come from Settings → Integrations, read on every
//! send, so a new key takes effect without a restart. Until SendGrid is set
//! up, email isn't sent: a warning in the log names its recipients and subject
//! (not its body, which can hold sign-in links).

use laravel::http::client;
use laravel::mail::{Address, Email, SentMessage, Transport};
use serde_json::{Map, Value, json};

use crate::integrations::{self, SendGrid};

pub const ENDPOINT: &str = "https://api.sendgrid.com/v3/mail/send";

pub struct SendGridTransport;

impl Transport for SendGridTransport {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        let Some(settings) = integrations::get::<SendGrid>().await? else {
            tracing::warn!(
                to = ?email.to().iter().map(|a| a.email().to_string()).collect::<Vec<_>>(),
                subject = email.subject(),
                "email isn't set up (Settings → Integrations), so this email wasn't sent"
            );
            return Ok(SentMessage::new(email.id()));
        };

        let mut body = payload(email)?;
        if !settings.from_address.is_empty() {
            let mut from = Address::new(&settings.from_address);
            if !settings.from_name.is_empty() {
                from = from.with_name(&settings.from_name);
            }
            body["from"] = address(&from);
        }

        let response = client::post(ENDPOINT)
            .token(&settings.api_key)
            .json(body)
            .ensure_successful()
            .await?;

        // SendGrid answers 202 with no body; the message ID is a header.
        let id = response.header("x-message-id").unwrap_or(email.id());

        Ok(SentMessage::new(id))
    }
}

/// Checks a key against SendGrid: it must be able to send mail.
pub async fn verify(api_key: &str) -> Result<(), String> {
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
pub fn payload(email: &Email) -> laravel::Result<Value> {
    if !email.attachments().is_empty() {
        return Err(laravel::Error::msg(
            "the sendgrid mailer doesn't send attachments yet",
        ));
    }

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
        "from": address(email.from()),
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

    Ok(body)
}
