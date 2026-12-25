//! Sends Supernova's email through the service chosen under Settings →
//! Integrations: SendGrid, Resend or any SMTP server. The framework's own
//! transports read `.env`, so these are small custom ones.
//!
//! The settings are read on every send, so a change takes effect without a
//! restart. Until email is set up, nothing is sent: a warning in the log names
//! each email's recipients and subject (not its body, which can hold sign-in
//! links).

use laravel::mail::{Address, Email, SentMessage, Transport};
use serde::{Deserialize, Serialize};

use crate::integrations::{self, FromEnv, Service};

pub mod records;
pub mod resend;
pub mod sendgrid;
pub mod smtp;

pub use smtp::Smtp;

/// The mailer that sends through whatever service is set up.
pub const MAILER: &str = "integration";

/// The mailer's name when SendGrid was the only choice. Emails queued by the
/// previous release and older `.env` files still ask for it.
pub const OLD_MAILER: &str = "sendgrid";

/// Who delivers the email, and what it takes to sign in there.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "provider", rename_all = "lowercase")]
pub enum Provider {
    SendGrid {
        /// A restricted key with only the Mail Send permission.
        api_key: String,
    },
    Resend {
        /// A key with Sending access.
        api_key: String,
    },
    Smtp(Smtp),
}

impl Provider {
    /// The provider's name, for people.
    pub fn label(&self) -> &str {
        match self {
            Self::SendGrid { .. } => "SendGrid",
            Self::Resend { .. } => "Resend",
            Self::Smtp(smtp) => &smtp.host,
        }
    }

    /// Checks with the provider that these settings can send email.
    pub async fn verify(&self) -> Result<(), String> {
        match self {
            Self::SendGrid { api_key } => sendgrid::verify(api_key).await,
            Self::Resend { api_key } => resend::verify(api_key).await,
            Self::Smtp(smtp) => smtp.verify().await,
        }
    }
}

/// How Supernova sends email (invitations, password resets, alerts).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(from = "Stored")]
pub struct Settings {
    #[serde(flatten)]
    pub provider: Provider,
    pub from_address: String,
    pub from_name: String,
    /// The name of the domain's DKIM key, when it isn't one that
    /// `records::check` tries on its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dkim_selector: Option<String>,
}

/// The settings as they're stored. Ones saved when SendGrid was the only
/// choice don't name a provider.
#[derive(Deserialize)]
struct Stored {
    #[serde(flatten)]
    provider: StoredProvider,
    from_address: String,
    from_name: String,
    #[serde(default)]
    dkim_selector: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StoredProvider {
    Named(Provider),
    SendGrid { api_key: String },
}

impl From<Stored> for Settings {
    fn from(stored: Stored) -> Self {
        Self {
            provider: match stored.provider {
                StoredProvider::Named(provider) => provider,
                StoredProvider::SendGrid { api_key } => Provider::SendGrid { api_key },
            },
            from_address: stored.from_address,
            from_name: stored.from_name,
            dkim_selector: stored.dkim_selector,
        }
    }
}

impl Service for Settings {
    // The name it got when SendGrid was the only choice.
    const NAME: &'static str = "sendgrid";

    fn from_env(env: &FromEnv) -> Option<Self> {
        env.email.clone()
    }
}

/// Hands each email to the provider that's set up.
pub struct IntegrationTransport;

impl Transport for IntegrationTransport {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        let Some(settings) = integrations::get::<Settings>().await? else {
            tracing::warn!(
                to = ?email.to().iter().map(|a| a.email().to_string()).collect::<Vec<_>>(),
                subject = email.subject(),
                "email isn't set up (Settings → Integrations), so this email wasn't sent"
            );
            return Ok(SentMessage::new(email.id()));
        };
        if !email.attachments().is_empty() {
            return Err(laravel::Error::msg(
                "Supernova's mailer doesn't send attachments yet",
            ));
        }

        let from = settings.sender(email);
        match &settings.provider {
            Provider::SendGrid { api_key } => sendgrid::send(api_key, &from, email).await,
            Provider::Resend { api_key } => resend::send(api_key, &from, email).await,
            Provider::Smtp(smtp) => smtp.send(&from, email).await,
        }
    }
}

impl Settings {
    /// The saved sender, or the email's own on servers whose `.env` had none.
    fn sender(&self, email: &Email) -> Address {
        if self.from_address.is_empty() {
            return email.from().clone();
        }
        let from = Address::new(&self.from_address);
        if self.from_name.is_empty() {
            from
        } else {
            from.with_name(&self.from_name)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn settings_from_before_there_was_a_choice_are_sendgrid() {
        let old = json!({ "api_key": "SG.old", "from_address": "a@b.co", "from_name": "S" });
        let settings: Settings = serde_json::from_value(old).unwrap();
        assert_eq!(
            settings.provider,
            Provider::SendGrid {
                api_key: "SG.old".into()
            }
        );

        // The previous release reads these fields during a deploy.
        let stored = serde_json::to_value(&settings).unwrap();
        assert_eq!(stored["api_key"], "SG.old");
        assert_eq!(stored["from_address"], "a@b.co");
        assert_eq!(
            serde_json::from_value::<Settings>(stored).unwrap(),
            settings
        );
    }

    #[test]
    fn every_provider_survives_storage() {
        for provider in [
            Provider::Resend {
                api_key: "re_1".into(),
            },
            Provider::Smtp(Smtp {
                host: "smtp.example.com".into(),
                port: 587,
                security: smtp::Security::StartTls,
                login: Some(smtp::Login {
                    username: "me".into(),
                    password: "secret".into(),
                }),
            }),
        ] {
            let settings = Settings {
                provider,
                from_address: "a@b.co".into(),
                from_name: "S".into(),
                dkim_selector: Some("mail2026".into()),
            };
            let stored = serde_json::to_value(&settings).unwrap();
            assert_eq!(
                serde_json::from_value::<Settings>(stored).unwrap(),
                settings
            );
        }
    }
}
