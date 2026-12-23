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

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TunnelInfo {
    pub id: String,
    pub name: String,
    /// inactive, degraded, healthy or down.
    #[serde(default)]
    pub status: String,
    /// "cloudflare" when its routes are managed through the API.
    #[serde(default)]
    pub config_src: Option<String>,
    #[serde(default)]
    pub connections: Vec<Value>,
}

/// `ingress` with `hostname` routed to `service`, replacing any rule for the
/// same hostname, ahead of the catch-all rule (which it adds if missing).
///
/// An existing rule keeps its other settings (`path`, `originRequest`), and
/// only its service changes. A hostname with several rules, such as
/// path-specific ones, is refused rather than collapsed into one.
pub fn with_route(ingress: Vec<Value>, hostname: &str, service: &str) -> Result<Vec<Value>> {
    let matching = ingress
        .iter()
        .filter(|rule| rule["hostname"].as_str() == Some(hostname))
        .count();

    match matching {
        0 => {
            let mut rules = without_route(ingress, hostname);
            let catch_all = rules
                .iter()
                .position(|rule| rule.get("hostname").is_none())
                .unwrap_or(rules.len());
            rules.insert(
                catch_all,
                json!({ "hostname": hostname, "service": service }),
            );
            Ok(rules)
        }
        1 => Ok(ingress
            .into_iter()
            .map(|mut rule| {
                if rule["hostname"].as_str() == Some(hostname) {
                    rule["service"] = json!(service);
                }
                rule
            })
            .collect()),
        _ => Err(Error::Api {
            status: 409,
            message: format!(
                "{hostname} has {matching} tunnel rules (for different paths). Change them in the Cloudflare dashboard."
            ),
        }),
    }
}

/// `ingress` without the rule for `hostname`, ending in a catch-all rule.
pub fn without_route(ingress: Vec<Value>, hostname: &str) -> Vec<Value> {
    let mut rules: Vec<Value> = ingress
        .into_iter()
        .filter(|rule| rule["hostname"].as_str() != Some(hostname))
        .collect();
    if !rules.iter().any(|rule| rule.get("hostname").is_none()) {
        rules.push(json!({ "service": "http_status:404" }));
    }
    rules
}

/// A permission Supernova asks for on an account's API token.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Permission {
    /// As Cloudflare's token editor names it.
    pub permission: &'static str,
    /// What Supernova uses it for.
    pub used_for: &'static str,
    /// Only needed by features that are off until someone turns them on.
    pub optional: bool,
}

const fn needed(permission: &'static str, used_for: &'static str) -> Permission {
    Permission {
        permission,
        used_for,
        optional: false,
    }
}

const fn optional(permission: &'static str, used_for: &'static str) -> Permission {
    Permission {
        permission,
        used_for,
        optional: true,
    }
}

const ZONE_READ: Permission = needed("Zone: Read", "listing the account's zones");
const DNS: Permission = needed("DNS: Edit", "managing DNS records");
const TUNNEL: Permission = needed(
    "Cloudflare Tunnel: Edit",
    "routing Next.js sites to the droplet",
);
const WORKERS: Permission = needed("Workers Scripts: Edit", "hosting static and Astro sites");
const CACHE_PURGE: Permission = needed(
    "Cache Purge: Purge",
    "clearing a site's cache after each deploy",
);
const ANALYTICS: Permission = needed("Analytics: Read", "site analytics and traffic alerts");
const ZONE_WAF: Permission = optional("Zone WAF: Edit", "blocking scanners and rate limiting");
const CACHE_RULES: Permission = optional("Cache Rules: Edit", "caching Next.js pages");
const ZONE_SETTINGS: Permission = optional("Zone Settings: Edit", "Under Attack mode");
const BOT_MANAGEMENT: Permission = optional("Bot Management: Edit", "Bot Fight Mode");

/// Everything a token should have. A new call to Cloudflare that needs
/// another permission belongs here and in `Cloudflare::check_permissions`.
pub const PERMISSIONS: [Permission; 10] = [
    ZONE_READ,
    DNS,
    TUNNEL,
    WORKERS,
    CACHE_PURGE,
    ANALYTICS,
    ZONE_WAF,
    CACHE_RULES,
    ZONE_SETTINGS,
    BOT_MANAGEMENT,
];

/// One line of a connected account's permission check.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Check {
    pub permission: String,
    pub used_for: String,
    pub ok: bool,
    /// Why it isn't OK.
    pub detail: Option<String>,
    #[serde(default)]
    pub optional: bool,
    /// Cloudflare gave no clear answer, so the token may well be fine.
    #[serde(default)]
    pub unsure: bool,
}

/// The needed permissions a check found missing, by name.
pub fn missing(checks: &[Check]) -> Vec<&str> {
    checks
        .iter()
        .filter(|check| !check.ok && !check.optional && !check.unsure)
        .map(|check| check.permission.as_str())
        .collect()
}

/// The zone to test a token on: an active one if there is one.
pub fn zone_to_test(zones: &[ZoneInfo]) -> Option<&ZoneInfo> {
    zones
        .iter()
        .find(|zone| zone.status == "active")
        .or(zones.first())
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

    /// Clears everything Cloudflare caches for `hostname` (purge by
    /// hostname, on every plan since 2025).
    pub async fn purge_hostname(&self, zone_id: &str, hostname: &str) -> Result<()> {
        let request = self
            .request()
            .post("/zones/{zone}/purge_cache")
            .url_parameters([("zone", zone_id)])
            .json(json!({ "hosts": [hostname] }));

        send::<Value>(request).await.map(|_| ())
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

    /// The rules of a zone's entry point ruleset for `phase`, such as
    /// `http_request_firewall_custom`. A phase with no ruleset yet has none.
    pub async fn phase_rules(&self, zone_id: &str, phase: &str) -> Result<Vec<Value>> {
        let request = self
            .request()
            .get("/zones/{zone}/rulesets/phases/{phase}/entrypoint")
            .url_parameters([("zone", zone_id), ("phase", phase)]);

        match send::<Value>(request).await {
            Ok(envelope) => Ok(envelope.result["rules"]
                .as_array()
                .cloned()
                .unwrap_or_default()),
            Err(Error::Api { status: 404, .. }) => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    /// Replaces every rule in the zone's entry point ruleset for `phase`,
    /// creating the ruleset if needed. Rules not in `rules` are deleted, so
    /// callers pass the zone's other rules back unchanged.
    pub async fn set_phase_rules(
        &self,
        zone_id: &str,
        phase: &str,
        rules: Vec<Value>,
    ) -> Result<()> {
        let request = self
            .request()
            .put("/zones/{zone}/rulesets/phases/{phase}/entrypoint")
            .url_parameters([("zone", zone_id), ("phase", phase)])
            .json(json!({ "rules": rules }));

        send::<Value>(request).await.map(|_| ())
    }

    /// The zone's security level, such as `medium` or `under_attack`.
    pub async fn security_level(&self, zone_id: &str) -> Result<String> {
        let request = self
            .request()
            .get("/zones/{zone}/settings/security_level")
            .url_parameters([("zone", zone_id)]);
        let result: Value = send(request).await?.result;

        result["value"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| Error::Unreachable("unexpected answer".into()))
    }

    pub async fn set_security_level(&self, zone_id: &str, level: &str) -> Result<()> {
        let request = self
            .request()
            .patch("/zones/{zone}/settings/security_level")
            .url_parameters([("zone", zone_id)])
            .json(json!({ "value": level }));

        send::<Value>(request).await.map(|_| ())
    }

    /// Whether Bot Fight Mode is on for the zone.
    pub async fn bot_fight_mode(&self, zone_id: &str) -> Result<bool> {
        let request = self
            .request()
            .get("/zones/{zone}/bot_management")
            .url_parameters([("zone", zone_id)]);
        let result: Value = send(request).await?.result;

        Ok(result["fight_mode"].as_bool().unwrap_or(false))
    }

    pub async fn set_bot_fight_mode(&self, zone_id: &str, on: bool) -> Result<()> {
        let request = self
            .request()
            .put("/zones/{zone}/bot_management")
            .url_parameters([("zone", zone_id)])
            .json(json!({ "fight_mode": on }));

        send::<Value>(request).await.map(|_| ())
    }

    /// The account's tunnels that haven't been deleted.
    pub async fn tunnels(&self, account_id: &str) -> Result<Vec<TunnelInfo>> {
        let request = self
            .request()
            .get("/accounts/{account}/cfd_tunnel")
            .url_parameters([("account", account_id)])
            .query(json!({ "is_deleted": false, "per_page": 100 }));

        Ok(send(request).await?.result)
    }

    pub async fn tunnel(&self, account_id: &str, tunnel_id: &str) -> Result<TunnelInfo> {
        let request = self
            .request()
            .get("/accounts/{account}/cfd_tunnel/{tunnel}")
            .url_parameters([("account", account_id), ("tunnel", tunnel_id)]);

        Ok(send(request).await?.result)
    }

    /// Creates a tunnel whose routes are managed through the API.
    pub async fn create_tunnel(&self, account_id: &str, name: &str) -> Result<TunnelInfo> {
        let request = self
            .request()
            .post("/accounts/{account}/cfd_tunnel")
            .url_parameters([("account", account_id)])
            .json(json!({ "name": name, "config_src": "cloudflare" }));

        Ok(send(request).await?.result)
    }

    /// The token a `cloudflared` connector runs the tunnel with.
    pub async fn tunnel_token(&self, account_id: &str, tunnel_id: &str) -> Result<String> {
        let request = self
            .request()
            .get("/accounts/{account}/cfd_tunnel/{tunnel}/token")
            .url_parameters([("account", account_id), ("tunnel", tunnel_id)]);

        Ok(send(request).await?.result)
    }

    /// The tunnel's ingress rules, in order. Rules are kept as raw JSON so
    /// settings Supernova doesn't know about survive a rewrite.
    pub async fn ingress(&self, account_id: &str, tunnel_id: &str) -> Result<Vec<Value>> {
        let request = self
            .request()
            .get("/accounts/{account}/cfd_tunnel/{tunnel}/configurations")
            .url_parameters([("account", account_id), ("tunnel", tunnel_id)]);

        let result: Value = send(request).await?.result;

        Ok(result["config"]["ingress"]
            .as_array()
            .cloned()
            .unwrap_or_default())
    }

    async fn put_ingress(
        &self,
        account_id: &str,
        tunnel_id: &str,
        ingress: Vec<Value>,
    ) -> Result<()> {
        // Keep the other top-level settings, such as warp-routing.
        let request = self
            .request()
            .get("/accounts/{account}/cfd_tunnel/{tunnel}/configurations")
            .url_parameters([("account", account_id), ("tunnel", tunnel_id)]);
        let current: Value = send(request).await?.result;
        let mut config = match current["config"].clone() {
            Value::Object(config) => Value::Object(config),
            _ => json!({}),
        };
        config["ingress"] = Value::Array(ingress);

        let request = self
            .request()
            .put("/accounts/{account}/cfd_tunnel/{tunnel}/configurations")
            .url_parameters([("account", account_id), ("tunnel", tunnel_id)])
            .json(json!({ "config": config }));

        send::<Value>(request).await.map(|_| ())
    }

    /// Sends `hostname` through the tunnel to `service` (such as
    /// `http://app:8000`): an ingress rule plus a proxied CNAME to the tunnel.
    pub async fn add_route(
        &self,
        account_id: &str,
        tunnel_id: &str,
        zone_id: &str,
        hostname: &str,
        service: &str,
    ) -> Result<()> {
        let ingress = self.ingress(account_id, tunnel_id).await?;
        let ingress = with_route(ingress, hostname, service)?;

        // Point DNS at the tunnel first, refusing to replace a record that
        // points somewhere else, so a typo can't take a live site down.
        let target = format!("{tunnel_id}.cfargotunnel.com");
        let existing = self.records_named(zone_id, hostname).await?;
        let input = RecordInput {
            kind: "CNAME".into(),
            name: hostname.into(),
            content: target.clone(),
            ttl: 1,
            proxied: true,
            priority: None,
            comment: Some("Managed by Supernova".into()),
        };
        match existing.as_slice() {
            [] => {
                self.create_dns_record(zone_id, &input).await?;
            }
            [record] if record.kind == "CNAME" && record.content == target => {}
            [record] => {
                return Err(Error::Api {
                    status: 409,
                    message: format!(
                        "{hostname} already has a {} record pointing to {}. Remove it first.",
                        record.kind, record.content
                    ),
                });
            }
            _ => {
                return Err(Error::Api {
                    status: 409,
                    message: format!(
                        "{hostname} already has several DNS records. Remove them first."
                    ),
                });
            }
        }

        self.put_ingress(account_id, tunnel_id, ingress).await
    }

    /// Stops sending `hostname` through the tunnel, and deletes the CNAME if
    /// it still points at the tunnel.
    pub async fn remove_route(
        &self,
        account_id: &str,
        tunnel_id: &str,
        zone_id: &str,
        hostname: &str,
    ) -> Result<()> {
        let ingress = self.ingress(account_id, tunnel_id).await?;
        let ingress = without_route(ingress, hostname);
        self.put_ingress(account_id, tunnel_id, ingress).await?;

        let target = format!("{tunnel_id}.cfargotunnel.com");
        for record in self.records_named(zone_id, hostname).await? {
            if record.kind == "CNAME" && record.content == target {
                self.delete_dns_record(zone_id, &record.id).await?;
            }
        }

        Ok(())
    }

    pub async fn records_named(&self, zone_id: &str, name: &str) -> Result<Vec<DnsRecord>> {
        let request = self
            .request()
            .get("/zones/{zone}/dns_records")
            .url_parameters([("zone", zone_id)])
            .query(json!({ "name": name }));

        Ok(send(request).await?.result)
    }

    /// Checks each of `PERMISSIONS`, all at once and without changing
    /// anything. Zone permissions are tested on `zone`.
    ///
    /// Edit permissions are probed with requests Cloudflare can't carry out:
    /// a 403 means the token may not edit, and a complaint about the request
    /// itself means it may.
    pub async fn check_permissions(&self, account_id: &str, zone: Option<&ZoneInfo>) -> Vec<Check> {
        let on_account = |request: PendingRequest| {
            request.url_parameters([
                ("account", account_id),
                ("script", "supernova-permission-check"),
            ])
        };
        let zones = async {
            send::<Value>(
                self.request()
                    .get("/zones")
                    .query(json!({ "account.id": account_id, "per_page": 1 })),
            )
            .await
            .map(|_| ())
        };
        let tunnel = probe(
            on_account(self.request().post("/accounts/{account}/cfd_tunnel")).json(json!({})),
        );
        // The first step of an upload, without the list of files it needs.
        let workers = probe(
            on_account(
                self.request()
                    .post("/accounts/{account}/workers/scripts/{script}/assets-upload-session"),
            )
            .json(json!({ "manifest": "permission-check" })),
        );
        let (zones, tunnel, workers, in_zone) =
            futures_util::join!(zones, tunnel, workers, async {
                match zone {
                    Some(zone) => self.check_zone_permissions(zone).await,
                    None => ZONE_PERMISSIONS
                        .iter()
                        .map(|permission| Check {
                            unsure: true,
                            detail: Some("The account has no zones to test with.".into()),
                            ..check(permission, Ok(()))
                        })
                        .map(|check| Check { ok: false, ..check })
                        .collect(),
                }
            });

        let mut checks = vec![
            check(&ZONE_READ, zones),
            check(&TUNNEL, tunnel),
            check(&WORKERS, workers),
        ];
        checks.extend(in_zone);
        checks.sort_by_key(|check| {
            PERMISSIONS
                .iter()
                .position(|permission| permission.permission == check.permission)
        });
        checks
    }

    async fn check_zone_permissions(&self, zone: &ZoneInfo) -> Vec<Check> {
        let on_zone = |request: PendingRequest, body: Value| {
            request
                .url_parameters([("zone", zone.id.as_str())])
                .json(body)
        };
        // Purging a hostname nothing is served on is a real purge with no
        // effect, so this one asks exactly what a deploy asks.
        let unused = format!("supernova-permission-check.{}", zone.name);

        // The others each send a body Cloudflare can't accept (a rule list
        // that isn't a list, an unknown level), so nothing changes.
        let (dns, purge, analytics, waf, cache_rules, settings, bots) = futures_util::join!(
            probe(on_zone(
                self.request().post("/zones/{zone}/dns_records"),
                json!({}),
            )),
            probe(on_zone(
                self.request().post("/zones/{zone}/purge_cache"),
                json!({ "hosts": [unused] }),
            )),
            self.analytics_probe(zone),
            probe(on_zone(
                self.request()
                    .put("/zones/{zone}/rulesets/phases/http_request_firewall_custom/entrypoint"),
                json!({ "rules": "permission-check" }),
            )),
            probe(on_zone(
                self.request()
                    .put("/zones/{zone}/rulesets/phases/http_request_cache_settings/entrypoint"),
                json!({ "rules": "permission-check" }),
            )),
            probe(on_zone(
                self.request()
                    .patch("/zones/{zone}/settings/security_level"),
                json!({ "value": "permission-check" }),
            )),
            probe(on_zone(
                self.request().put("/zones/{zone}/bot_management"),
                json!({ "fight_mode": "permission-check" }),
            )),
        );

        ZONE_PERMISSIONS
            .iter()
            .zip([dns, purge, analytics, waf, cache_rules, settings, bots])
            .map(|(permission, outcome)| check(permission, outcome))
            .collect()
    }

    /// Asks for the zone's last hour of traffic, as the analytics sync does.
    async fn analytics_probe(&self, zone: &ZoneInfo) -> Result<()> {
        let now = laravel::time::Timestamp::now().as_second();
        let time = |second: i64| {
            laravel::time::Timestamp::from_second(second)
                .map(|at| at.to_string())
                .map_err(|error| Error::Unreachable(error.to_string()))
        };
        let filter = traffic_filter(
            std::slice::from_ref(&zone.name),
            &time(now - 3600)?,
            &time(now)?,
            "",
        );
        self.zone_graphql(
            &zone.id,
            &format!("httpRequestsAdaptiveGroups(limit: 1, filter: {filter}) {{ count }}"),
        )
        .await
        .map(|_| ())
    }
}

/// The permissions tested on a zone, in the order
/// `Cloudflare::check_zone_permissions` tests them.
const ZONE_PERMISSIONS: [Permission; 7] = [
    DNS,
    CACHE_PURGE,
    ANALYTICS,
    ZONE_WAF,
    CACHE_RULES,
    ZONE_SETTINGS,
    BOT_MANAGEMENT,
];

/// One host's traffic in one hour, from the GraphQL Analytics API. The
/// numbers come from sampled data, so they're estimates.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct HourlyTraffic {
    pub host: String,
    /// The start of the hour, as RFC 3339 in UTC.
    pub hour: String,
    pub requests: i64,
    pub visits: i64,
    pub bytes: i64,
    /// Requests answered from Cloudflare's cache.
    pub cached: i64,
    pub errors_4xx: i64,
    pub errors_5xx: i64,
}

/// One row of a top list: a path, country or referrer and its requests.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TopEntry {
    pub name: String,
    pub requests: i64,
}

/// What a site's visitors asked for and where they came from.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TopTraffic {
    pub paths: Vec<TopEntry>,
    pub countries: Vec<TopEntry>,
    pub referrers: Vec<TopEntry>,
}

/// Cache statuses that mean Cloudflare answered without the origin.
const CACHED: &[&str] = &["hit", "stale", "updating", "revalidated"];

/// A GraphQL filter for visitor requests to `hosts` from `start` (inclusive)
/// to `end`, plus `extra` conditions. Values are JSON strings, which are
/// valid GraphQL strings.
fn traffic_filter(hosts: &[String], start: &str, end: &str, extra: &str) -> String {
    let quoted = |value: &str| Value::from(value).to_string();
    let hosts: Vec<String> = hosts.iter().map(|host| quoted(host)).collect();
    format!(
        "{{ datetime_geq: {}, datetime_lt: {}, requestSource: \"eyeball\", clientRequestHTTPHost_in: [{}]{extra} }}",
        quoted(start),
        quoted(end),
        hosts.join(", "),
    )
}

impl Cloudflare {
    /// Runs a GraphQL query against one zone and returns its `zones[0]`.
    async fn zone_graphql(&self, zone_id: &str, body: &str) -> Result<Value> {
        let query = format!(
            "query($zone: string!) {{ viewer {{ zones(filter: {{ zoneTag: $zone }}) {{ {body} }} }} }}"
        );
        let response = self
            .request()
            .post("/graphql")
            .json(json!({ "query": query, "variables": { "zone": zone_id } }))
            .await
            .map_err(|error| Error::Unreachable(error.to_string()))?;
        let body: Value = response.json().unwrap_or(Value::Null);

        if let Some(errors) = body["errors"]
            .as_array()
            .filter(|errors| !errors.is_empty())
        {
            let message = messages(errors);
            let denied =
                message.contains("not authorized") || message.contains("does not have access");
            return Err(Error::Api {
                status: if denied { 403 } else { 400 },
                message,
            });
        }
        if !response.successful() {
            return Err(Error::Api {
                status: response.status().as_u16(),
                message: format!("HTTP {}", response.status().as_u16()),
            });
        }

        Ok(body["data"]["viewer"]["zones"][0].clone())
    }

    /// Visitor traffic to `hosts` per host and hour, from `start` to `end`
    /// (RFC 3339, at most 30 days apart and within the last 31 days).
    pub async fn hourly_traffic(
        &self,
        zone_id: &str,
        hosts: &[String],
        start: &str,
        end: &str,
    ) -> Result<Vec<HourlyTraffic>> {
        if hosts.is_empty() {
            return Ok(Vec::new());
        }
        let cached: Vec<String> = CACHED.iter().map(|s| Value::from(*s).to_string()).collect();
        let cached = format!(", cacheStatus_in: [{}]", cached.join(", "));
        let groups = |alias: &str, extra: &str, fields: &str| {
            format!(
                "{alias}: httpRequestsAdaptiveGroups(limit: 10000, filter: {}) {{ count {fields} dimensions {{ datetimeHour clientRequestHTTPHost }} }}",
                traffic_filter(hosts, start, end, extra)
            )
        };
        let body = [
            groups("total", "", "sum { visits edgeResponseBytes }"),
            groups("cached", &cached, ""),
            groups(
                "e4",
                ", edgeResponseStatus_geq: 400, edgeResponseStatus_lt: 500",
                "",
            ),
            groups("e5", ", edgeResponseStatus_geq: 500", ""),
        ]
        .join(" ");
        let zone = self.zone_graphql(zone_id, &body).await?;

        let mut rows: std::collections::BTreeMap<(String, String), HourlyTraffic> =
            Default::default();
        for alias in ["total", "cached", "e4", "e5"] {
            for group in zone[alias].as_array().into_iter().flatten() {
                let host = group["dimensions"]["clientRequestHTTPHost"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                let hour = group["dimensions"]["datetimeHour"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                if host.is_empty() || hour.is_empty() {
                    continue;
                }
                let row =
                    rows.entry((host.clone(), hour.clone()))
                        .or_insert_with(|| HourlyTraffic {
                            host,
                            hour,
                            ..Default::default()
                        });
                let count = group["count"].as_i64().unwrap_or(0);
                match alias {
                    "total" => {
                        row.requests = count;
                        row.visits = group["sum"]["visits"].as_i64().unwrap_or(0);
                        row.bytes = group["sum"]["edgeResponseBytes"].as_i64().unwrap_or(0);
                    }
                    "cached" => row.cached = count,
                    "e4" => row.errors_4xx = count,
                    _ => row.errors_5xx = count,
                }
            }
        }

        Ok(rows.into_values().collect())
    }

    /// The top paths, countries and referrers of visitors to `host` from
    /// `start` to `end`. Referrers are left empty when the plan doesn't
    /// offer them, and the site's own pages don't count as referrers.
    pub async fn top_traffic(
        &self,
        zone_id: &str,
        host: &str,
        start: &str,
        end: &str,
    ) -> Result<TopTraffic> {
        let hosts = [host.to_string()];
        let filter = traffic_filter(&hosts, start, end, "");
        let top = |alias: &str, dimension: &str, limit: u32| {
            format!(
                "{alias}: httpRequestsAdaptiveGroups(limit: {limit}, orderBy: [count_DESC], filter: {filter}) {{ count dimensions {{ value: {dimension} }} }}"
            )
        };
        let entries =
            |groups: &Value, skip: &dyn Fn(&str) -> bool, limit: usize| -> Vec<TopEntry> {
                groups
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|group| {
                        let name = group["dimensions"]["value"].as_str()?;
                        (!skip(name)).then(|| TopEntry {
                            name: name.to_string(),
                            requests: group["count"].as_i64().unwrap_or(0),
                        })
                    })
                    .take(limit)
                    .collect()
            };

        let body = format!(
            "{} {}",
            top("paths", "clientRequestPath", 10),
            top("countries", "clientCountryName", 10)
        );
        let zone = self.zone_graphql(zone_id, &body).await?;
        let none = |_: &str| false;
        let mut result = TopTraffic {
            paths: entries(&zone["paths"], &none, 10),
            countries: entries(&zone["countries"], &none, 10),
            referrers: Vec::new(),
        };

        // Asked separately: if the plan refuses referrers, the rest still shows.
        if let Ok(zone) = self
            .zone_graphql(zone_id, &top("referrers", "clientRefererHost", 20))
            .await
        {
            let own = |name: &str| name.is_empty() || name.eq_ignore_ascii_case(host);
            result.referrers = entries(&zone["referrers"], &own, 10);
        }

        Ok(result)
    }
}

/// One file of a static site, as the Workers assets manifest lists it.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct AssetEntry {
    pub hash: String,
    pub size: u64,
}

/// The answer to an assets upload session: the hashes Cloudflare doesn't
/// have yet, grouped into upload batches, and the token for uploading them.
#[derive(Clone, Debug, Deserialize)]
pub struct UploadSession {
    pub jwt: String,
    #[serde(default)]
    pub buckets: Vec<Vec<String>>,
}

/// A file to upload: its hash, its bytes and the content type to serve.
pub struct AssetUpload {
    pub hash: String,
    pub content: Vec<u8>,
    pub mime: String,
}

/// The Worker in front of a static site's assets. Requests that match a file
/// never reach it, and `not_found_handling` answers the rest, so it only
/// runs when Cloudflare can't serve a request from the assets.
const ASSETS_WORKER: &str =
    "export default { fetch(request, env) { return env.ASSETS.fetch(request); } };\n";

/// Runs before a preview's assets: asks for the preview password when the
/// version has one, and keeps search engines out either way.
const PREVIEW_WORKER: &str = include_str!("preview_worker.js");

/// A static site's `_redirects` and `_headers` files, as text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AssetRules {
    pub redirects: Option<String>,
    pub headers: Option<String>,
}

/// What a preview version adds to an upload.
pub struct Preview<'a> {
    /// Serves the version at `<alias>-<script>.<subdomain>.workers.dev`.
    pub alias: &'a str,
    /// Visitors must give it (any username) to see the preview.
    pub password: Option<&'a str>,
}

/// The compatibility date for Supernova's Workers.
const COMPATIBILITY_DATE: &str = "2026-12-01";

impl Cloudflare {
    /// Starts an assets upload for `script` with the site's full manifest,
    /// keyed by path (`/index.html`).
    pub async fn assets_upload_session(
        &self,
        account_id: &str,
        script: &str,
        manifest: &std::collections::BTreeMap<String, AssetEntry>,
    ) -> Result<UploadSession> {
        let request = self
            .request()
            .post("/accounts/{account}/workers/scripts/{script}/assets-upload-session")
            .url_parameters([("account", account_id), ("script", script)])
            .timeout(60.seconds())
            .json(json!({ "manifest": manifest }));

        Ok(send(request).await?.result)
    }

    /// Uploads one batch of files with the session token. Returns the
    /// completion token once Cloudflare has every file.
    pub async fn upload_assets(
        &self,
        account_id: &str,
        jwt: &str,
        files: Vec<AssetUpload>,
    ) -> Result<Option<String>> {
        let mut request = client::base_url(API)
            .token(jwt)
            .accept_json()
            .timeout(120.seconds())
            .post("/accounts/{account}/workers/assets/upload")
            .url_parameters([("account", account_id)])
            .query([("base64", "true")]);
        for file in files {
            let encoded =
                base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &file.content);
            let attachment = client::Attachment::from_data(encoded.into_bytes(), file.hash.clone())
                .mime(file.mime);
            request = request.attach(&file.hash, attachment);
        }

        let envelope = send::<Value>(request).await?;
        Ok(envelope.result["jwt"].as_str().map(str::to_string))
    }

    /// Uploads a new version of the site's Worker with the uploaded assets,
    /// without deploying it. Returns the version ID. A Worker that doesn't
    /// exist yet is created (and deployed) by the first upload.
    pub async fn upload_static_version(
        &self,
        account_id: &str,
        script: &str,
        assets_jwt: &str,
        tag: &str,
        rules: &AssetRules,
        preview: Option<&Preview<'_>>,
    ) -> Result<String> {
        let mut metadata = json!({
            "main_module": "worker.js",
            "compatibility_date": COMPATIBILITY_DATE,
            "bindings": [{ "name": "ASSETS", "type": "assets" }],
            "assets": {
                "jwt": assets_jwt,
                "config": {
                    "html_handling": "auto-trailing-slash",
                    "not_found_handling": "404-page",
                },
            },
            "annotations": { "workers/tag": tag },
        });
        // The files' text as it is, which is what Wrangler sends too.
        for (name, text) in [
            ("_redirects", &rules.redirects),
            ("_headers", &rules.headers),
        ] {
            if let Some(text) = text {
                metadata["assets"]["config"][name] = json!(text);
            }
        }
        let mut code = ASSETS_WORKER;
        if let Some(preview) = preview {
            // Reachable at <alias>-<script>.<subdomain>.workers.dev, through
            // the preview Worker. Production versions never run it.
            metadata["annotations"]["workers/alias"] = json!(preview.alias);
            metadata["assets"]["config"]["run_worker_first"] = json!(true);
            if let Some(password) = preview.password {
                metadata["bindings"]
                    .as_array_mut()
                    .expect("bindings is a list")
                    .push(json!({
                        "name": "PREVIEW_PASSWORD",
                        "type": "secret_text",
                        "text": password,
                    }));
            }
            code = PREVIEW_WORKER;
        }
        let alias = preview.map(|preview| preview.alias);
        let form = |request: PendingRequest| {
            request
                .timeout(60.seconds())
                .attach(
                    "metadata",
                    client::Attachment::from_data(
                        metadata.to_string().into_bytes(),
                        "metadata.json",
                    )
                    .mime("application/json"),
                )
                .attach(
                    "worker.js",
                    client::Attachment::from_data(code.as_bytes().to_vec(), "worker.js")
                        .mime("application/javascript+module"),
                )
        };

        let upload = form(
            self.request()
                .post("/accounts/{account}/workers/scripts/{script}/versions")
                .url_parameters([("account", account_id), ("script", script)]),
        );
        match send::<Value>(upload).await {
            Ok(envelope) => envelope.result["id"]
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| Error::Unreachable("no version ID in the answer".into())),
            // Creating the Worker deploys it, which a preview must not do.
            Err(Error::Api { status: 404, .. }) if alias.is_some() => Err(Error::Api {
                status: 404,
                message: "Deploy the production branch once before previews.".into(),
            }),
            Err(Error::Api { status: 404, .. }) => {
                let create = form(
                    self.request()
                        .put("/accounts/{account}/workers/scripts/{script}")
                        .url_parameters([("account", account_id), ("script", script)]),
                );
                send::<Value>(create).await?;
                self.latest_version(account_id, script).await
            }
            Err(error) => Err(error),
        }
    }

    /// The account's workers.dev subdomain, such as `acme` in
    /// `acme.workers.dev`, where version (preview) URLs live.
    pub async fn workers_subdomain(&self, account_id: &str) -> Result<String> {
        let request = self
            .request()
            .get("/accounts/{account}/workers/subdomain")
            .url_parameters([("account", account_id)]);
        let envelope = send::<Value>(request).await?;

        envelope.result["subdomain"]
            .as_str()
            .filter(|subdomain| !subdomain.is_empty())
            .map(str::to_string)
            .ok_or_else(|| Error::Api {
                status: 404,
                message: "The account has no workers.dev subdomain yet. Pick one under Workers & Pages in Cloudflare.".into(),
            })
    }

    /// Turns on version URLs for `script`, which previews need, and leaves
    /// its workers.dev route as it was.
    pub async fn enable_version_urls(&self, account_id: &str, script: &str) -> Result<()> {
        let current = send::<Value>(
            self.request()
                .get("/accounts/{account}/workers/scripts/{script}/subdomain")
                .url_parameters([("account", account_id), ("script", script)]),
        )
        .await?;
        if current.result["previews_enabled"] == true {
            return Ok(());
        }
        let enabled = current.result["enabled"].as_bool().unwrap_or(false);
        let request = self
            .request()
            .post("/accounts/{account}/workers/scripts/{script}/subdomain")
            .url_parameters([("account", account_id), ("script", script)])
            .json(json!({ "enabled": enabled, "previews_enabled": true }));

        send::<Value>(request).await.map(|_| ())
    }

    async fn latest_version(&self, account_id: &str, script: &str) -> Result<String> {
        let request = self
            .request()
            .get("/accounts/{account}/workers/scripts/{script}/versions")
            .url_parameters([("account", account_id), ("script", script)]);
        let envelope = send::<Value>(request).await?;

        envelope.result["items"][0]["id"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| Error::Unreachable("the Worker has no versions".into()))
    }

    /// Sends all traffic to `version_id`. Rolling back is deploying an
    /// earlier version again.
    pub async fn deploy_version(
        &self,
        account_id: &str,
        script: &str,
        version_id: &str,
    ) -> Result<()> {
        let request = self
            .request()
            .post("/accounts/{account}/workers/scripts/{script}/deployments")
            .url_parameters([("account", account_id), ("script", script)])
            .json(json!({
                "strategy": "percentage",
                "versions": [{ "version_id": version_id, "percentage": 100 }],
            }));

        send::<Value>(request).await.map(|_| ())
    }

    /// Serves `hostname` from the Worker. Cloudflare creates the DNS record
    /// and certificate. Attaching a hostname that's already attached to the
    /// same Worker changes nothing.
    pub async fn attach_domain(
        &self,
        account_id: &str,
        script: &str,
        zone_id: &str,
        hostname: &str,
    ) -> Result<()> {
        let request = self
            .request()
            .put("/accounts/{account}/workers/domains")
            .url_parameters([("account", account_id)])
            .json(json!({
                "environment": "production",
                "hostname": hostname,
                "service": script,
                "zone_id": zone_id,
            }));

        send::<Value>(request).await.map(|_| ())
    }

    /// Stops serving `hostname` from the Worker. A hostname that isn't
    /// attached, or that another Worker serves, is left alone.
    pub async fn detach_domain(
        &self,
        account_id: &str,
        script: &str,
        hostname: &str,
    ) -> Result<()> {
        let request = self
            .request()
            .get("/accounts/{account}/workers/domains")
            .url_parameters([("account", account_id)])
            .query(json!({ "hostname": hostname, "service": script }));
        let domains: Value = send(request).await?.result;

        for domain in domains.as_array().into_iter().flatten() {
            // Checked again here, so a filter Cloudflare ignores can't
            // detach another site.
            let ours = domain["service"] == script && domain["hostname"] == hostname;
            let Some(id) = domain["id"].as_str().filter(|_| ours) else {
                continue;
            };
            let request = self
                .request()
                .delete("/accounts/{account}/workers/domains/{domain}")
                .url_parameters([("account", account_id), ("domain", id)]);
            send_delete(request).await?;
        }
        Ok(())
    }

    /// Deletes a Worker with all its versions. One that's already gone is
    /// fine.
    pub async fn delete_worker(&self, account_id: &str, script: &str) -> Result<()> {
        let request = self
            .request()
            .delete("/accounts/{account}/workers/scripts/{script}")
            .url_parameters([("account", account_id), ("script", script)]);
        send_delete(request).await
    }
}

/// Sends a delete, whose answer may have no body. A 404 means it's done.
async fn send_delete(request: PendingRequest) -> Result<()> {
    let response = request
        .await
        .map_err(|error| Error::Unreachable(error.to_string()))?;
    let status = response.status().as_u16();
    if response.successful() || status == 404 {
        return Ok(());
    }
    let body: Value = response.json().unwrap_or(Value::Null);
    let message = body["errors"]
        .as_array()
        .map(|errors| messages(errors))
        .filter(|message| !message.is_empty())
        .unwrap_or_else(|| format!("HTTP {status}"));
    Err(Error::Api { status, message })
}

fn total_pages(info: &Option<ResultInfo>) -> u32 {
    info.as_ref().and_then(|info| info.total_pages).unwrap_or(1)
}

fn check(permission: &Permission, outcome: Result<()>) -> Check {
    let (ok, unsure, detail) = match outcome {
        Ok(()) => (true, false, None),
        Err(error) if error.is_forbidden() => (
            false,
            false,
            Some("The token doesn't have this permission.".into()),
        ),
        Err(error) => (
            false,
            true,
            Some(format!("Couldn't check this one. {error}")),
        ),
    };

    Check {
        permission: permission.permission.into(),
        used_for: permission.used_for.into(),
        ok,
        detail,
        optional: permission.optional,
        unsure,
    }
}

/// Sends a write Cloudflare can't carry out. Any complaint about the request
/// itself, rather than the token, means the token may write.
async fn probe(request: PendingRequest) -> Result<()> {
    match send::<Value>(request).await {
        Ok(_)
        | Err(Error::Api {
            status: 400 | 404 | 409 | 415 | 422,
            ..
        }) => Ok(()),
        Err(error) => Err(error),
    }
}

/// Cloudflare's "Authentication error": the token lacks a permission.
const AUTHENTICATION_ERROR: i64 = 10000;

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

        // It usually comes with a 403, but not from every endpoint.
        let denied = body["errors"]
            .as_array()
            .is_some_and(|errors| errors.iter().any(|e| e["code"] == AUTHENTICATION_ERROR));
        let status = match response.status().as_u16() {
            400 if denied => 403,
            status => status,
        };

        return Err(Error::Api { status, message });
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

#[cfg(test)]
mod tests {
    use super::{with_route, without_route};
    use serde_json::json;

    #[test]
    fn routes_go_ahead_of_the_catch_all_and_replace_their_old_rule() {
        let ingress = vec![
            json!({ "hostname": "a.example.com", "service": "http://a:80" }),
            json!({ "service": "http_status:404" }),
        ];

        let added = with_route(ingress.clone(), "b.example.com", "http://b:80").unwrap();
        assert_eq!(added[1]["hostname"], "b.example.com");
        assert_eq!(added[2]["service"], "http_status:404");

        // Changing a route keeps its place and its other settings.
        let tuned = vec![
            json!({ "hostname": "a.example.com", "service": "http://a:80", "originRequest": { "noTLSVerify": true } }),
            json!({ "service": "http_status:404" }),
        ];
        let replaced = with_route(tuned, "a.example.com", "http://a2:80").unwrap();
        assert_eq!(replaced.len(), 2);
        assert_eq!(replaced[0]["service"], "http://a2:80");
        assert_eq!(replaced[0]["originRequest"]["noTLSVerify"], true);

        // Path-specific rules for one hostname aren't collapsed.
        let paths = vec![
            json!({ "hostname": "a.example.com", "path": "/api", "service": "http://api:80" }),
            json!({ "hostname": "a.example.com", "service": "http://a:80" }),
        ];
        assert!(with_route(paths, "a.example.com", "http://x:80").is_err());

        // A config without a catch-all gets one.
        assert_eq!(
            without_route(vec![], "x.example.com"),
            [json!({ "service": "http_status:404" })]
        );
        assert_eq!(without_route(ingress, "a.example.com").len(), 1);
    }
}
