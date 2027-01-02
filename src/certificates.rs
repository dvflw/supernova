//! Certificate checks. Every hour the scheduler connects to each live site's
//! domain and reads the certificate it answers with, whether or not a
//! browser would accept it. Cloudflare and Caddy renew them weeks ahead, so
//! one that's about to run out means something is stuck: an alert opens 14
//! days before, and another 7 days and 1 day before. A certificate browsers
//! already refuse fails the uptime check too, which has its own alert.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::join_all;
use laravel::db::{self, FromRow, col, values};
use laravel::time::Timestamp;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, SignatureScheme};
use serde::Serialize;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use x509_cert::der::Decode;

use crate::alerts::{self, Firing};
use crate::models::Site;

const TIMEOUT: Duration = Duration::from_secs(10);
const DAY: i64 = 24 * 3600;

/// Days before the end that open an alert, the most urgent first.
const WARN_DAYS: [i64; 3] = [1, 7, 14];

/// Certificates made for less than this many days are renewed in their last
/// few, so only the last day is a worry.
const SHORT_LIVED_DAYS: i64 = 30;

/// A certificate a site answered with.
#[derive(Clone, Debug, PartialEq)]
pub struct Certificate {
    pub starts_at: Timestamp,
    pub expires_at: Timestamp,
    /// The company that issued it, such as Let's Encrypt.
    pub issuer: Option<String>,
    /// Why a browser would refuse it.
    pub problem: Option<String>,
}

/// Checks every live site once. One site's failure doesn't stop the others.
pub async fn check_all() -> laravel::Result<()> {
    let sites = crate::uptime::live_sites().await?;
    let found = join_all(sites.iter().map(|site| async move {
        let host = site.domain.as_deref().unwrap_or_default();
        let certificate = match address(site, host).await {
            Ok(address) => read(host, &address).await,
            Err(why) => Err(why),
        };
        (site, certificate)
    }))
    .await;

    for (site, certificate) in found {
        match certificate {
            Ok(certificate) => record(site, &certificate).await?,
            // The uptime check tells of a site that doesn't answer.
            Err(error) => {
                tracing::info!(site = site.id, %error, "couldn't read a certificate");
            }
        }
    }
    alert(&sites).await
}

/// Where to ask for the certificate. Another host's site can be any domain
/// someone typed, so it has to be at a public address.
async fn address(site: &Site, host: &str) -> Result<String, String> {
    if !site.answered_elsewhere() {
        return Ok(format!("{host}:443"));
    }
    let found = crate::public_web::addresses(host, 443).await?;
    // IPv4 first: not every server has a way out over IPv6.
    let address = found.iter().find(|a| a.is_ipv4()).or(found.first());
    address
        .map(ToString::to_string)
        .ok_or_else(|| "no address".into())
}

/// Remembers the certificate the site's domain has now.
pub async fn record(site: &Site, certificate: &Certificate) -> laravel::Result<()> {
    let host = site.domain.as_deref().unwrap_or_default();
    db::table("site_certificates")
        .upsert(
            [values! {
                site_id: site.id,
                host: host.to_ascii_lowercase(),
                starts_at: certificate.starts_at,
                expires_at: certificate.expires_at,
                issuer: certificate.issuer.clone(),
                problem: certificate.problem.clone(),
                checked_at: laravel::now().timestamp(),
            }],
            ["site_id"],
            [
                "host",
                "starts_at",
                "expires_at",
                "issuer",
                "problem",
                "checked_at",
            ],
        )
        .await?;
    Ok(())
}

#[derive(FromRow)]
struct Row {
    site_id: i64,
    host: String,
    starts_at: Timestamp,
    expires_at: Timestamp,
    issuer: Option<String>,
    problem: Option<String>,
    checked_at: Timestamp,
}

const COLUMNS: [&str; 7] = [
    "site_id",
    "host",
    "starts_at",
    "expires_at",
    "issuer",
    "problem",
    "checked_at",
];

/// Whole days left, rounded down; negative once it has run out.
fn days_left(expires_at: Timestamp) -> i64 {
    (expires_at.as_second() - laravel::now().timestamp().as_second()).div_euclid(DAY)
}

/// Opens an alert for each of `sites` (the live ones) whose certificate is
/// running out, and closes those of certificates that were renewed.
pub async fn alert(sites: &[Site]) -> laravel::Result<()> {
    let ids: Vec<i64> = sites.iter().map(|site| site.id).collect();
    let rows: Vec<Row> = db::table("site_certificates")
        .select(COLUMNS)
        .filter(col("site_id").is_in(&ids))
        .get()
        .await?;

    let mut firing = Vec::new();
    for site in sites {
        let host = site.domain.as_deref().unwrap_or_default();
        let row = rows
            .iter()
            .find(|row| row.site_id == site.id && row.host.eq_ignore_ascii_case(host));
        let Some(row) = row else { continue };
        let days = days_left(row.expires_at);
        let lifetime = (row.expires_at.as_second() - row.starts_at.as_second()) / DAY;
        let Some(threshold) = WARN_DAYS
            .into_iter()
            .find(|threshold| days < *threshold)
            .filter(|threshold| lifetime >= SHORT_LIVED_DAYS || *threshold == WARN_DAYS[0])
        else {
            continue;
        };
        // An open alert keeps its first words, so they name the date: a count
        // of days would be wrong by tomorrow.
        let until = row.expires_at.to_string();
        let until = until.split('T').next().unwrap_or_default();
        // Running out is news of its own, after the last reminder.
        let (stage, title, when) = if days < 0 {
            ("expired".to_string(), "certificate expired", "ran out")
        } else {
            (threshold.to_string(), "certificate expires", "runs out")
        };
        firing.push(Firing {
            key: format!("site:{}:certificate_{stage}", site.id),
            site_id: Some(site.id),
            kind: "certificate",
            title: format!("{}: {title} on {until}", site.name),
            summary: format!(
                "{host}'s certificate{} {when} on {until}. It should have been renewed by now. Without a \
                 new one, browsers stop opening the site.",
                row.issuer
                    .as_ref()
                    .map(|issuer| format!(" from {issuer}"))
                    .unwrap_or_default(),
            ),
            value: -(days as f64),
        });
    }

    // A reminder takes the place of the one before it, and a site that isn't
    // watched any more has nothing to report. Neither is good news.
    let keys: HashSet<&str> = firing.iter().map(|alert| alert.key.as_str()).collect();
    let quiet: Vec<String> = alerts::open_keys("certificate")
        .await?
        .into_iter()
        .filter(|(key, site_id)| {
            !keys.contains(key.as_str())
                && (site_id.is_none_or(|id| !ids.contains(&id))
                    || firing.iter().any(|alert| alert.site_id == *site_id))
        })
        .map(|(key, _)| key)
        .collect();
    alerts::drop_quietly(&quiet).await?;
    alerts::reconcile(&firing, alerts::is_certificate).await?;
    alerts::send_pending().await
}

/// Tells connected apps about a certificate alert that went out.
pub async fn tell(notice: &crate::alert_channels::Notice) -> laravel::Result<()> {
    let id = notice
        .key
        .strip_prefix("site:")
        .and_then(|rest| rest.split(':').next())
        .and_then(|id| id.parse::<i64>().ok());
    let (true, Some(id)) = (notice.kind == "certificate", id) else {
        return Ok(());
    };
    if let Some(site) = Site::find(id).await?
        && let Some(status) = status(&site).await?
    {
        let data = serde_json::json!({
            "expires_at": status.expires_at,
            "days_left": status.days_left,
        });
        crate::connections::tell(&site, "certificate.expiring", data).await;
    }
    Ok(())
}

/// What the site page shows.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Status {
    pub expires_at: Timestamp,
    pub days_left: i64,
    pub issuer: Option<String>,
    pub problem: Option<String>,
    pub checked_at: Timestamp,
}

/// The certificate the site's domain last answered with, or `None` before
/// the first check.
pub async fn status(site: &Site) -> laravel::Result<Option<Status>> {
    let host = site.domain.clone().unwrap_or_default().to_ascii_lowercase();
    let row: Option<Row> = db::table("site_certificates")
        .select(COLUMNS)
        .filter(col("site_id").eq(site.id))
        .filter(col("host").eq(host))
        .first()
        .await?;
    Ok(row.map(|row| Status {
        expires_at: row.expires_at,
        days_left: days_left(row.expires_at),
        issuer: row.issuer,
        problem: row.problem,
        checked_at: row.checked_at,
    }))
}

/// Connects to `address` (a host and port) and reads the certificate it has
/// for `host`. Nothing is sent over the connection.
pub async fn read(host: &str, address: &str) -> Result<Certificate, String> {
    #[expect(
        deprecated,
        reason = "it lacks post-quantum key exchange, and nothing here is secret"
    )]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = rustls_platform_verifier::Verifier::new(provider.clone())
        .map_err(|error| error.to_string())?;
    let witness = Arc::new(Witness {
        verifier,
        seen: Mutex::new(None),
    });
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| error.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(witness.clone())
        .with_no_client_auth();
    let name = ServerName::try_from(host.to_owned()).map_err(|error| error.to_string())?;

    let handshake = async {
        let stream = TcpStream::connect(address).await?;
        TlsConnector::from(Arc::new(config))
            .connect(name, stream)
            .await
    };
    let outcome = tokio::time::timeout(TIMEOUT, handshake)
        .await
        .map_err(|_| "it took longer than 10 seconds".to_string())?
        .map(|_| ())
        .map_err(|error| error.to_string());

    // The certificate comes before anything that can still go wrong.
    let seen = witness.seen.lock().ok().and_then(|mut seen| seen.take());
    let Some((der, problem)) = seen else {
        return Err(outcome.err().unwrap_or_else(|| "no certificate".into()));
    };
    parse(&der, problem)
}

fn parse(der: &[u8], problem: Option<String>) -> Result<Certificate, String> {
    let parsed = x509_cert::Certificate::from_der(der).map_err(|error| error.to_string())?;
    let certificate = parsed.tbs_certificate;
    let at = |time: x509_cert::time::Time| {
        i64::try_from(time.to_unix_duration().as_secs())
            .ok()
            .and_then(|second| Timestamp::from_second(second).ok())
            .ok_or("its dates make no sense")
    };
    // 2.5.4.10 is the organization's name.
    let issuer = certificate
        .issuer
        .0
        .iter()
        .flat_map(|part| part.0.iter())
        .find(|attribute| attribute.oid.to_string() == "2.5.4.10")
        .and_then(|attribute| std::str::from_utf8(attribute.value.value()).ok())
        .map(|name| name.chars().take(200).collect());
    Ok(Certificate {
        starts_at: at(certificate.validity.not_before)?,
        expires_at: at(certificate.validity.not_after)?,
        issuer,
        problem,
    })
}

/// Takes down the certificate and what a browser would think of it, then lets
/// the connection go ahead: it's closed again without using it.
#[derive(Debug)]
struct Witness {
    verifier: rustls_platform_verifier::Verifier,
    seen: Mutex<Option<(Vec<u8>, Option<String>)>>,
}

impl ServerCertVerifier for Witness {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let problem = self
            .verifier
            .verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
            .err()
            .map(|error| explain(&error));
        if let Ok(mut seen) = self.seen.lock() {
            *seen = Some((end_entity.to_vec(), problem));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.verifier.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.verifier.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.verifier.supported_verify_schemes()
    }
}

fn explain(error: &rustls::Error) -> String {
    let rustls::Error::InvalidCertificate(why) = error else {
        return format!("It didn't check out: {error}.");
    };
    match why {
        CertificateError::Expired | CertificateError::ExpiredContext { .. } => {
            "It has expired.".into()
        }
        CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. } => {
            "It isn't valid yet.".into()
        }
        CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => {
            "It's for another domain.".into()
        }
        CertificateError::UnknownIssuer => "Browsers don't trust who issued it.".into(),
        CertificateError::Revoked => "It was revoked.".into(),
        other => format!("It didn't check out: {other}.")
            .chars()
            .take(250)
            .collect(),
    }
}
