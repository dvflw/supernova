//! Sends email through SendGrid's v3 Web API. Laravel for Rust 0.3 ships Resend
//! and SES transports but no SMTP, so this is a small custom transport.
//!
//! ```ini
//! MAIL_MAILER=sendgrid
//! SENDGRID_API_KEY=SG.xxx   # a restricted key with only "Mail Send"
//! MAIL_FROM_ADDRESS=supernova@dvflw.co
//! ```

use laravel::http::client;
use laravel::mail::{Address, Email, SentMessage, Transport};
use serde_json::{Map, Value, json};

pub const ENDPOINT: &str = "https://api.sendgrid.com/v3/mail/send";

/// The `sendgrid` mailer's settings, read from the environment.
pub struct SendGridConfig {
    pub key: String,
}

pub struct SendGridTransport {
    pub key: String,
}

impl Transport for SendGridTransport {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        if self.key.is_empty() {
            return Err(laravel::Error::msg(
                "the sendgrid mailer has no API key; set SENDGRID_API_KEY",
            ));
        }

        let response = client::post(ENDPOINT)
            .token(&self.key)
            .json(payload(email)?)
            .ensure_successful()
            .await?;

        // SendGrid answers 202 with no body; the message ID is a header.
        let id = response.header("x-message-id").unwrap_or(email.id());

        Ok(SentMessage::new(id))
    }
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
