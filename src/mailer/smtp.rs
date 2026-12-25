//! Any mail server that speaks SMTP.

use std::time::Duration;

use laravel::mail::{Address, Email, SentMessage};
use lettre::message::header::{HeaderName, HeaderValue};
use lettre::message::{Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use serde::{Deserialize, Serialize};

/// How long one step of the conversation with the server may take.
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Smtp {
    pub host: String,
    pub port: u16,
    pub security: Security,
    /// Some relays on a private network take mail without signing in.
    #[serde(default)]
    pub login: Option<Login>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Login {
    pub username: String,
    pub password: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// Encrypted from the start, usually on port 465.
    Tls,
    /// Encrypted before signing in, usually on port 587. A server that
    /// doesn't offer it is refused, never used without encryption.
    StartTls,
    /// Not encrypted. Only for a mail server on the same private network.
    None,
}

impl Smtp {
    fn connect(
        &self,
    ) -> Result<AsyncSmtpTransport<Tokio1Executor>, lettre::transport::smtp::Error> {
        let tls = match self.security {
            Security::Tls => Tls::Wrapper(TlsParameters::new(self.host.clone())?),
            Security::StartTls => Tls::Required(TlsParameters::new(self.host.clone())?),
            Security::None => Tls::None,
        };
        let mut server = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&self.host)
            .port(self.port)
            .tls(tls)
            .timeout(Some(TIMEOUT));
        if let Some(login) = &self.login {
            server = server.credentials(Credentials::new(
                login.username.clone(),
                login.password.clone(),
            ));
        }
        Ok(server.build())
    }

    /// Connects and signs in, without sending anything.
    pub(super) async fn verify(&self) -> Result<(), String> {
        let connected = match self.connect() {
            Ok(server) => server.test_connection().await,
            Err(error) => Err(error),
        };
        match connected {
            Ok(true) => Ok(()),
            Ok(false) => Err(format!("{} closed the connection.", self.host)),
            Err(error) => Err(self.explain(&error)),
        }
    }

    fn explain(&self, error: &lettre::transport::smtp::Error) -> String {
        let Self { host, port, .. } = self;
        if error.is_timeout() {
            format!(
                "{host} didn't answer on port {port}. Some hosts, such as DigitalOcean, block ports 25, 465 and 587."
            )
        } else if error.is_tls() {
            format!("Couldn't start an encrypted connection with {host}: {error}")
        } else if error.status().is_some() {
            // The server's own words, such as "535 Authentication failed".
            format!("{host} refused: {error}")
        } else {
            format!("Couldn't connect to {host} on port {port}: {error}")
        }
    }

    pub(super) async fn send(&self, from: &Address, email: &Email) -> laravel::Result<SentMessage> {
        let id = format!("<{}@{}>", email.id(), domain(from));
        let message = message(&id, from, email)?;
        self.connect()?.send(message).await?;
        Ok(SentMessage::new(id))
    }
}

/// The part of the address after the @, which the message's ID ends with.
fn domain(address: &Address) -> &str {
    address
        .email()
        .rsplit_once('@')
        .map_or("localhost", |(_, domain)| domain)
}

fn mailbox(address: &Address) -> laravel::Result<Mailbox> {
    Ok(Mailbox::new(
        address.name().map(str::to_string),
        address.email().parse()?,
    ))
}

fn message(id: &str, from: &Address, email: &Email) -> laravel::Result<Message> {
    let mut message = Message::builder()
        .message_id(Some(id.to_string()))
        .from(mailbox(from)?)
        .subject(email.subject());
    for address in email.to() {
        message = message.to(mailbox(address)?);
    }
    for address in email.cc() {
        message = message.cc(mailbox(address)?);
    }
    // Used for delivery only; the message itself doesn't name them.
    for address in email.bcc() {
        message = message.bcc(mailbox(address)?);
    }
    for address in email.reply_to() {
        message = message.reply_to(mailbox(address)?);
    }
    for (name, value) in email.headers() {
        message = message.raw_header(HeaderValue::new(
            HeaderName::new_from_ascii(name.clone())?,
            value.clone(),
        ));
    }
    let message = match (email.text(), email.html()) {
        (Some(text), Some(html)) => message.multipart(MultiPart::alternative_plain_html(
            text.to_string(),
            html.to_string(),
        )),
        (_, Some(html)) => message.singlepart(SinglePart::html(html.to_string())),
        (text, None) => message.singlepart(SinglePart::plain(text.unwrap_or("").to_string())),
    };
    Ok(message?)
}
