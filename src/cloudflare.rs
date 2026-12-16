//! A small client for the Cloudflare v4 API: token checks, zones and DNS
//! records. Each connected Cloudflare account stores its own API token.

use laravel::http::client::{self, PendingRequest};
use laravel::prelude::*;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const API: &str = "https://api.cloudflare.com/client/v4";

/// Why a Cloudflare call failed, in words we can show in the dashboard.
#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// Cloudflare answered with an error status or `success: false`.
    Api { status: u16, message: String },
    /// No usable answer: a network failure, a timeout or an unreadable body.
    Unreachable(String),
}

impl Error {
    /// True when the token lacks the permission the call needs.
    pub fn is_forbidden(&self) -> bool {
        matches!(
            self,
            Error::Api {
                status: 401 | 403,
                ..
            }
        )
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Api { message, .. } => write!(f, "Cloudflare said: {message}"),
            Error::Unreachable(reason) => write!(f, "Couldn't reach Cloudflare ({reason})."),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Deserialize)]
struct Envelope<T> {
    result: T,
    result_info: Option<ResultInfo>,
}

#[derive(Deserialize)]
struct ResultInfo {
    total_pages: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ZoneInfo {
    pub id: String,
    pub name: String,
    pub status: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DnsRecord {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub content: String,
    /// Seconds; 1 means "automatic".
    pub ttl: u32,
    #[serde(default)]
    pub proxied: bool,
    #[serde(default)]
    pub proxiable: bool,
    pub priority: Option<u16>,
    pub comment: Option<String>,
}

/// The fields Supernova sets on a DNS record.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct RecordInput {
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub content: String,
    pub ttl: u32,
    pub proxied: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<u16>,
    pub comment: Option<String>,
}

/// One line of a connected account's permission check.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Check {
    /// The token permission, as Cloudflare's token editor names it.
    pub permission: String,
    /// What Supernova uses it for.
    pub used_for: String,
    pub ok: bool,
    pub detail: Option<String>,
}

pub struct Cloudflare {
    token: String,
}

impl Cloudflare {
    pub fn new(token: impl Into<String>) -> Self {
        Self {
            token: token.into(),
        }
    }

    fn request(&self) -> PendingRequest {
        client::base_url(API)
            .token(&self.token)
            .accept_json()
            .timeout(20.seconds())
    }

    /// Checks that the token is active. Account API tokens (`cfat_...`) are
    /// verified against their account, user tokens against the user.
    pub async fn verify(&self, account_id: &str) -> Result<()> {
        let request = if self.token.starts_with("cfat_") {
            self.request()
                .get("/accounts/{account}/tokens/verify")
                .url_parameters([("account", account_id)])
        } else {
            self.request().get("/user/tokens/verify")
        };

        let result: Value = send::<Value>(request).await?.result;

        match result["status"].as_str() {
            Some("active") => Ok(()),
            Some(status) => Err(Error::Api {
                status: 401,
                message: format!("this token is {status}"),
            }),
            None => Err(Error::Unreachable("unexpected answer".into())),
        }
    }

    /// Every zone in the account.
    pub async fn zones(&self, account_id: &str) -> Result<Vec<ZoneInfo>> {
        let mut zones = Vec::new();
        let mut page = 1;

        loop {
            let envelope = send::<Vec<ZoneInfo>>(self.request().get("/zones").query(json!({
                "account.id": account_id,
                "per_page": 50,
                "page": page,
            })))
            .await?;

            zones.extend(envelope.result);

            if page >= total_pages(&envelope.result_info) {
                return Ok(zones);
            }
            page += 1;
        }
    }

    /// Every DNS record in the zone, sorted by type and name.
    pub async fn dns_records(&self, zone_id: &str) -> Result<Vec<DnsRecord>> {
        let mut records = Vec::new();
        let mut page = 1;

        loop {
            let envelope = send::<Vec<DnsRecord>>(
                self.request()
                    .get("/zones/{zone}/dns_records")
                    .url_parameters([("zone", zone_id)])
                    .query(json!({ "per_page": 500, "page": page, "order": "type" })),
            )
            .await?;

            records.extend(envelope.result);

            if page >= total_pages(&envelope.result_info) {
                return Ok(records);
            }
            page += 1;
        }
    }

    pub async fn dns_record(&self, zone_id: &str, record_id: &str) -> Result<DnsRecord> {
        let request = self
            .request()
            .get("/zones/{zone}/dns_records/{record}")
            .url_parameters([("zone", zone_id), ("record", record_id)]);

        Ok(send(request).await?.result)
    }

    pub async fn create_dns_record(&self, zone_id: &str, input: &RecordInput) -> Result<DnsRecord> {
        let request = self
            .request()
            .post("/zones/{zone}/dns_records")
            .url_parameters([("zone", zone_id)])
            .json(input);

        Ok(send(request).await?.result)
    }

    pub async fn update_dns_record(
        &self,
        zone_id: &str,
        record_id: &str,
        input: &RecordInput,
    ) -> Result<DnsRecord> {
        let request = self
            .request()
            .patch("/zones/{zone}/dns_records/{record}")
            .url_parameters([("zone", zone_id), ("record", record_id)])
            .json(input);

        Ok(send(request).await?.result)
    }

    pub async fn delete_dns_record(&self, zone_id: &str, record_id: &str) -> Result<()> {
        let request = self
            .request()
            .delete("/zones/{zone}/dns_records/{record}")
            .url_parameters([("zone", zone_id), ("record", record_id)]);

        send::<Value>(request).await.map(|_| ())
    }

    /// Checks each permission Supernova needs, without changing anything.
    ///
    /// Edit permissions are probed with requests Cloudflare rejects as
    /// incomplete (a 400) when the token may edit, and as forbidden (a 403)
    /// when it may not, so nothing is ever created.
    pub async fn check_permissions(&self, account_id: &str, zone_id: Option<&str>) -> Vec<Check> {
        let mut checks = Vec::new();

        let zones = send::<Value>(
            self.request()
                .get("/zones")
                .query(json!({ "account.id": account_id, "per_page": 1 })),
        )
        .await
        .map(|_| ());
        checks.push(check("Zone: Read", "Listing the account's zones", zones));

        let dns = match zone_id {
            Some(zone) => probe(
                self.request()
                    .post("/zones/{zone}/dns_records")
                    .url_parameters([("zone", zone)])
                    .json(json!({})),
            )
            .await
            .map(Some),
            None => Ok(None),
        };
        checks.push(match dns {
            Ok(None) => Check {
                permission: "DNS: Edit".into(),
                used_for: "Managing DNS records".into(),
                ok: false,
                detail: Some("The account has no zones to test with.".into()),
            },
            other => check("DNS: Edit", "Managing DNS records", other.map(|_| ())),
        });

        let tunnel = probe(
            self.request()
                .post("/accounts/{account}/cfd_tunnel")
                .url_parameters([("account", account_id)])
                .json(json!({})),
        )
        .await;
        checks.push(check(
            "Cloudflare Tunnel: Edit",
            "Routing Next.js sites to the droplet",
            tunnel,
        ));

        let workers = send::<Value>(
            self.request()
                .get("/accounts/{account}/workers/scripts")
                .url_parameters([("account", account_id)]),
        )
        .await
        .map(|_| ());
        checks.push(check(
            "Workers Scripts: Edit",
            "Hosting static and Astro sites (only read access is checked)",
            workers,
        ));

        if let Some(zone) = zone_id {
            let analytics = self.analytics_probe(zone).await;
            checks.push(check("Analytics: Read", "Site analytics", analytics));
        }

        checks
    }

    async fn analytics_probe(&self, zone_id: &str) -> Result<()> {
        let query =
            "query($zone: string!) { viewer { zones(filter: { zoneTag: $zone }) { zoneTag } } }";
        let request = self.request().post("/graphql").json(json!({
            "query": query,
            "variables": { "zone": zone_id },
        }));

        let response = request
            .await
            .map_err(|error| Error::Unreachable(error.to_string()))?;
        let body: Value = response.json().unwrap_or(Value::Null);

        match body["errors"].as_array() {
            Some(errors) if !errors.is_empty() => Err(Error::Api {
                status: 403,
                message: messages(errors),
            }),
            _ if !response.successful() => Err(Error::Api {
                status: response.status().as_u16(),
                message: "request failed".into(),
            }),
            _ => Ok(()),
        }
    }
}

fn total_pages(info: &Option<ResultInfo>) -> u32 {
    info.as_ref().and_then(|info| info.total_pages).unwrap_or(1)
}

fn check(permission: &str, used_for: &str, outcome: Result<()>) -> Check {
    let (ok, detail) = match outcome {
        Ok(()) => (true, None),
        Err(error) if error.is_forbidden() => (
            false,
            Some("The token doesn't have this permission.".into()),
        ),
        Err(error) => (false, Some(error.to_string())),
    };

    Check {
        permission: permission.into(),
        used_for: used_for.into(),
        ok,
        detail,
    }
}

/// Sends a deliberately incomplete write. A 400 means the token may write.
async fn probe(request: PendingRequest) -> Result<()> {
    match send::<Value>(request).await {
        Ok(_) | Err(Error::Api { status: 400, .. }) => Ok(()),
        Err(error) => Err(error),
    }
}

async fn send<T: DeserializeOwned>(request: PendingRequest) -> Result<Envelope<T>> {
    let response = request
        .await
        .map_err(|error| Error::Unreachable(error.to_string()))?;
    let body: Value = response.json().unwrap_or(Value::Null);

    if !response.successful() || body["success"] == false {
        let message = body["errors"]
            .as_array()
            .map(|errors| messages(errors))
            .filter(|message| !message.is_empty())
            .unwrap_or_else(|| format!("HTTP {}", response.status().as_u16()));

        return Err(Error::Api {
            status: response.status().as_u16(),
            message,
        });
    }

    serde_json::from_value(body)
        .map_err(|error| Error::Unreachable(format!("unexpected answer: {error}")))
}

fn messages(errors: &[Value]) -> String {
    errors
        .iter()
        .filter_map(|error| error["message"].as_str())
        .collect::<Vec<_>>()
        .join("; ")
}
