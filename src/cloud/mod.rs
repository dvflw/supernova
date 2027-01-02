//! What Supernova asks of a cloud, whichever provider it is.
//!
//! A [`Cloud`] is one connected account. It hands out the parts Supernova
//! uses: [`Dns`] for a zone's records, [`Edge`] for the firewall, cache and
//! traffic numbers, [`StaticHost`] for static sites, and [`OriginLink`] for
//! getting visitors to containers on our own server. Each is an enum with a
//! variant per provider, so adding one means the compiler lists every place
//! that has to handle it. `ThisServer` is the one that needs no cloud.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cloudflare::workers::Workers;
use crate::cloudflare::{self, Cloudflare};
use crate::digitalocean::DigitalOcean;
use crate::edge_policy::{EdgeState, Hosts, Part};
use crate::models::{CloudProvider, Zone};
use crate::runtime::RuntimeDriver;
pub use crate::static_host::StaticHost;

/// Why a provider's API call failed, in words we can show in the dashboard.
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// The provider answered with an error.
    Refused {
        provider: CloudProvider,
        status: u16,
        message: String,
    },
    /// No usable answer: a network failure, a timeout or an unreadable body.
    Unreachable {
        provider: CloudProvider,
        reason: String,
    },
    /// The provider can't do this at all, and what to do instead.
    Unsupported(&'static str),
}

impl Error {
    /// True when the account's key lacks the permission the call needs.
    pub fn is_forbidden(&self) -> bool {
        matches!(
            self,
            Error::Refused {
                status: 401 | 403,
                ..
            }
        )
    }

    /// True when asking again won't help, such as when a DNS record is in the
    /// way. Being told to slow down (429) passes.
    pub fn is_final(&self) -> bool {
        match self {
            Error::Refused { status, .. } => (400..500).contains(status) && *status != 429,
            Error::Unsupported(_) => true,
            Error::Unreachable { .. } => false,
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Refused {
                provider, message, ..
            } => write!(f, "{} said: {message}", provider.label()),
            Error::Unreachable { provider, reason } => {
                write!(f, "Couldn't reach {} ({reason}).", provider.label())
            }
            Error::Unsupported(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Error {}

impl From<cloudflare::Error> for Error {
    fn from(error: cloudflare::Error) -> Self {
        let provider = CloudProvider::Cloudflare;
        match error {
            cloudflare::Error::Api { status, message } => Error::Refused {
                provider,
                status,
                message,
            },
            cloudflare::Error::Unreachable(reason) => Error::Unreachable { provider, reason },
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

const DNS_ELSEWHERE: Error = Error::Unsupported(
    "This domain's DNS isn't managed here. Change its records at the company that runs its DNS.",
);
const NO_ACCOUNT: Error = Error::Unsupported("This server has no cloud account behind it.");
const NO_TUNNEL: Error =
    Error::Unsupported("Visitors come straight to this server, without a tunnel.");
const NO_ADDRESS: Error = Error::Unsupported(
    "This server doesn't answer the internet directly. Set PUBLIC_IP in its .env first.",
);
const NO_TRAFFIC: Error =
    Error::Unsupported("Traffic isn't counted for sites this server answers for itself yet.");
const NO_POLICY: &str =
    "This server has no switches for this. It always blocks the paths scanners look for.";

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
    /// Whether visitors go through the provider's edge instead of straight to
    /// `content`.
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
    /// The permission, as the provider's own settings name it.
    pub permission: String,
    /// What Supernova uses it for.
    pub used_for: String,
    pub ok: bool,
    /// Why it isn't OK.
    pub detail: Option<String>,
    /// Only needed by features that are off until someone turns them on.
    #[serde(default)]
    pub optional: bool,
    /// The provider gave no clear answer, so the key may well be fine.
    #[serde(default)]
    pub unsure: bool,
}

impl Check {
    /// Whether the key surely lacks it and something needs it.
    pub fn is_missing(&self) -> bool {
        !self.ok && !self.optional && !self.unsure
    }
}

/// The needed permissions a check found missing, by name.
pub fn missing(checks: &[Check]) -> Vec<&str> {
    checks
        .iter()
        .filter(|check| check.is_missing())
        .map(|check| check.permission.as_str())
        .collect()
}

/// The zone to test a key on: an active one if there is one.
pub fn zone_to_test(zones: &[ZoneInfo]) -> Option<&ZoneInfo> {
    zones
        .iter()
        .find(|zone| zone.status == "active")
        .or(zones.first())
}

/// One host's traffic in one hour, as the
/// provider counts it. Cloudflare samples, so its numbers are estimates.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct HourlyTraffic {
    pub host: String,
    /// The start of the hour, as RFC 3339 in UTC.
    pub hour: String,
    pub requests: i64,
    pub visits: i64,
    pub bytes: i64,
    /// Requests answered from the provider's cache.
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

/// The Core Web Vitals: what 75% of page views did at least as well as.
/// `None` where too few browsers reported one.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Vitals {
    /// How many page views reported something. Estimated, like all counts.
    pub samples: i64,
    /// Largest Contentful Paint: when the main content showed.
    pub lcp_ms: Option<i32>,
    /// Interaction to Next Paint: how long a click or key press took to show.
    pub inp_ms: Option<i32>,
    /// Cumulative Layout Shift: how much the page jumped around.
    pub cls: Option<f64>,
}

/// One host's visitors on one day, as their browsers reported them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DailyVisitors {
    pub host: String,
    /// Such as 2026-12-16, in UTC.
    pub day: String,
    pub views: i64,
    pub visits: i64,
    pub vitals: Vitals,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PageVitals {
    pub path: String,
    pub vitals: Vitals,
}

/// A host's visitors over a period. The vitals are of the whole period:
/// averaging days' percentiles would be wrong.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VisitorReport {
    pub views: i64,
    pub visits: i64,
    pub vitals: Vitals,
    pub pages: Vec<PageVitals>,
}

/// Whether visitors' browsers are asked to report on a zone's pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisitorSwitch {
    On,
    Off,
    /// The key may not look.
    Unknown,
}

/// One connected account, by the provider's ID for it.
pub enum Cloud {
    Cloudflare {
        client: Cloudflare,
        account_id: String,
    },
    /// DigitalOcean keeps the DNS, and this server answers the visitors.
    DigitalOcean {
        client: DigitalOcean,
        account_id: String,
    },
    /// Nobody else's: this server, with domains whose DNS is kept elsewhere.
    ThisServer,
}

impl Cloud {
    pub fn new(provider: CloudProvider, account_id: &str, token: &str) -> Self {
        match provider {
            CloudProvider::Cloudflare => Cloud::Cloudflare {
                client: Cloudflare::new(token),
                account_id: account_id.to_owned(),
            },
            CloudProvider::DigitalOcean => Cloud::DigitalOcean {
                client: DigitalOcean::new(token),
                account_id: account_id.to_owned(),
            },
            CloudProvider::ThisServer => Cloud::ThisServer,
        }
    }

    /// Checks that the key works and is this account's.
    pub async fn verify(&self) -> Result<()> {
        match self {
            Cloud::Cloudflare { client, account_id } => Ok(client.verify(account_id).await?),
            Cloud::DigitalOcean { client, account_id } => client.verify(account_id).await,
            Cloud::ThisServer => Err(NO_ACCOUNT),
        }
    }

    /// Every zone in the account.
    pub async fn zones(&self) -> Result<Vec<ZoneInfo>> {
        match self {
            Cloud::Cloudflare { client, account_id } => Ok(client.zones(account_id).await?),
            Cloud::DigitalOcean { client, .. } => client.zones().await,
            Cloud::ThisServer => Err(NO_ACCOUNT),
        }
    }

    /// Checks each permission Supernova needs, without changing anything.
    /// Permissions on zones are tried on `zone`.
    pub async fn check_permissions(&self, zone: Option<&ZoneInfo>) -> Vec<Check> {
        match self {
            Cloud::Cloudflare { client, account_id } => {
                client.check_permissions(account_id, zone).await
            }
            Cloud::DigitalOcean { client, .. } => {
                client
                    .check_permissions(zone.map(|zone| zone.name.as_str()))
                    .await
            }
            Cloud::ThisServer => Vec::new(),
        }
    }

    pub fn dns(&self) -> Dns {
        match self {
            Cloud::Cloudflare { client, .. } => Dns::Cloudflare(client.clone()),
            Cloud::DigitalOcean { client, .. } => Dns::DigitalOcean(client.clone()),
            Cloud::ThisServer => Dns::Elsewhere,
        }
    }

    pub fn edge(&self) -> Edge {
        match self {
            Cloud::Cloudflare { client, .. } => Edge::Cloudflare(client.clone()),
            Cloud::DigitalOcean { .. } | Cloud::ThisServer => Edge::ThisServer,
        }
    }

    /// What visitors' browsers report. `None` on this server, which doesn't
    /// add anything to a site's pages.
    pub fn visitors(&self) -> Option<Visitors> {
        match self {
            Cloud::Cloudflare { client, account_id } => Some(Visitors::CloudflareWebAnalytics {
                client: client.clone(),
                account_id: account_id.clone(),
            }),
            Cloud::DigitalOcean { .. } | Cloud::ThisServer => None,
        }
    }

    /// Where static sites are uploaded to. `None` on this server, where the
    /// `RuntimeDriver` puts them on disk for Caddy.
    pub fn static_host(&self) -> Option<StaticHost> {
        match self {
            Cloud::Cloudflare { client, account_id } => Some(StaticHost::Cloudflare(Workers::new(
                client.clone(),
                account_id,
            ))),
            Cloud::DigitalOcean { .. } | Cloud::ThisServer => None,
        }
    }

    pub fn origin_link(&self) -> OriginLink {
        match self {
            Cloud::Cloudflare { client, account_id } => OriginLink::CloudflareTunnel {
                client: client.clone(),
                account_id: account_id.clone(),
            },
            Cloud::DigitalOcean { client, .. } => OriginLink::DirectWithDns(client.clone()),
            Cloud::ThisServer => OriginLink::Direct,
        }
    }
}

/// The DNS records of an account's zones.
pub enum Dns {
    Cloudflare(Cloudflare),
    DigitalOcean(DigitalOcean),
    /// At a company Supernova isn't connected to.
    Elsewhere,
}

impl Dns {
    /// Whether Supernova can read and change the records.
    pub fn is_managed(&self) -> bool {
        !matches!(self, Dns::Elsewhere)
    }

    /// Every record in the zone, sorted by type and name.
    pub async fn records(&self, zone_id: &str) -> Result<Vec<DnsRecord>> {
        match self {
            Dns::Cloudflare(client) => Ok(client.dns_records(zone_id).await?),
            Dns::DigitalOcean(client) => client.records(zone_id).await,
            Dns::Elsewhere => Err(DNS_ELSEWHERE),
        }
    }

    pub async fn record(&self, zone_id: &str, record_id: &str) -> Result<DnsRecord> {
        match self {
            Dns::Cloudflare(client) => Ok(client.dns_record(zone_id, record_id).await?),
            Dns::DigitalOcean(client) => client.record(zone_id, record_id).await,
            Dns::Elsewhere => Err(DNS_ELSEWHERE),
        }
    }

    /// The records for one name, given in full.
    pub async fn records_named(&self, zone_id: &str, name: &str) -> Result<Vec<DnsRecord>> {
        match self {
            Dns::Cloudflare(client) => Ok(client.records_named(zone_id, name).await?),
            Dns::DigitalOcean(client) => client.records_named(zone_id, name).await,
            Dns::Elsewhere => Err(DNS_ELSEWHERE),
        }
    }

    pub async fn create(&self, zone_id: &str, input: &RecordInput) -> Result<DnsRecord> {
        match self {
            Dns::Cloudflare(client) => Ok(client.create_dns_record(zone_id, input).await?),
            Dns::DigitalOcean(client) => client.create(zone_id, input).await,
            Dns::Elsewhere => Err(DNS_ELSEWHERE),
        }
    }

    pub async fn update(
        &self,
        zone_id: &str,
        record_id: &str,
        input: &RecordInput,
    ) -> Result<DnsRecord> {
        match self {
            Dns::Cloudflare(client) => {
                Ok(client.update_dns_record(zone_id, record_id, input).await?)
            }
            Dns::DigitalOcean(client) => client.update(zone_id, record_id, input).await,
            Dns::Elsewhere => Err(DNS_ELSEWHERE),
        }
    }

    pub async fn delete(&self, zone_id: &str, record_id: &str) -> Result<()> {
        match self {
            Dns::Cloudflare(client) => Ok(client.delete_dns_record(zone_id, record_id).await?),
            Dns::DigitalOcean(client) => client.delete(zone_id, record_id).await,
            Dns::Elsewhere => Err(DNS_ELSEWHERE),
        }
    }
}

/// What stands between visitors and a zone's sites: firewall, rate limit,
/// cache, and the count of who came by. Changes to the policy fail with words
/// for the person who asked, naming the permission when it's missing.
pub enum Edge {
    Cloudflare(Cloudflare),
    /// Caddy on this server. It always blocks scanners' paths
    /// (`deploy/caddy/Caddyfile`), and caches and counts nothing.
    ThisServer,
}

impl Edge {
    /// Whether it keeps copies of pages, which a deploy has to clear.
    pub fn caches(&self) -> bool {
        !matches!(self, Edge::ThisServer)
    }

    /// Whether it can say how much traffic a hostname had.
    pub fn counts_traffic(&self) -> bool {
        !matches!(self, Edge::ThisServer)
    }

    /// How the zone compares with Supernova's policy for `hosts`.
    pub async fn policy(&self, zone: &Zone, hosts: Hosts) -> EdgeState {
        match self {
            Edge::Cloudflare(client) => cloudflare::edge::state(client, zone, hosts).await,
            Edge::ThisServer => EdgeState::unavailable(hosts, NO_POLICY),
        }
    }

    /// Writes Supernova's rules for `part` (or removes them), keeping the
    /// zone's other rules. Returns how many of ours there are now.
    pub async fn set_part(
        &self,
        zone: &Zone,
        hosts: &Hosts,
        part: Part,
        on: bool,
    ) -> std::result::Result<usize, String> {
        match self {
            Edge::Cloudflare(client) => {
                cloudflare::edge::write(client, zone, hosts, part, on).await
            }
            Edge::ThisServer => Err(NO_POLICY.into()),
        }
    }

    /// Turns the challenge for every visitor on, or back to how it was.
    pub async fn set_under_attack(
        &self,
        zone: &mut Zone,
        on: bool,
    ) -> std::result::Result<(), String> {
        match self {
            Edge::Cloudflare(client) => cloudflare::edge::set_under_attack(client, zone, on).await,
            Edge::ThisServer => Err(NO_POLICY.into()),
        }
    }

    pub async fn set_bot_fight_mode(
        &self,
        zone: &Zone,
        on: bool,
    ) -> std::result::Result<(), String> {
        match self {
            Edge::Cloudflare(client) => {
                cloudflare::edge::set_bot_fight_mode(client, zone, on).await
            }
            Edge::ThisServer => Err(NO_POLICY.into()),
        }
    }

    /// Clears everything cached for `hostname`.
    pub async fn purge(&self, zone_id: &str, hostname: &str) -> Result<()> {
        match self {
            Edge::Cloudflare(client) => Ok(client.purge_hostname(zone_id, hostname).await?),
            Edge::ThisServer => Ok(()),
        }
    }

    /// Traffic to `hosts` by the hour, from `start` (inclusive) to `end`, both
    /// RFC 3339.
    pub async fn hourly_traffic(
        &self,
        zone_id: &str,
        hosts: &[String],
        start: &str,
        end: &str,
    ) -> Result<Vec<HourlyTraffic>> {
        match self {
            Edge::Cloudflare(client) => {
                Ok(client.hourly_traffic(zone_id, hosts, start, end).await?)
            }
            Edge::ThisServer => Err(NO_TRAFFIC),
        }
    }

    /// The top paths, countries and referrers of `host` over the same kind of
    /// range.
    pub async fn top_traffic(
        &self,
        zone_id: &str,
        host: &str,
        start: &str,
        end: &str,
    ) -> Result<TopTraffic> {
        match self {
            Edge::Cloudflare(client) => Ok(client.top_traffic(zone_id, host, start, end).await?),
            Edge::ThisServer => Err(NO_TRAFFIC),
        }
    }
}

/// What visitors' own browsers report: page views and the Core Web Vitals.
pub enum Visitors {
    CloudflareWebAnalytics {
        client: Cloudflare,
        account_id: String,
    },
}

impl Visitors {
    /// `hosts`' visitors by the day, from `start` (inclusive) to `end`, both
    /// RFC 3339.
    pub async fn daily(
        &self,
        hosts: &[String],
        start: &str,
        end: &str,
    ) -> Result<Vec<DailyVisitors>> {
        let Visitors::CloudflareWebAnalytics { client, account_id } = self;
        Ok(client.daily_visitors(account_id, hosts, start, end).await?)
    }

    /// One host's visitors over the same kind of range.
    pub async fn report(&self, host: &str, start: &str, end: &str) -> Result<VisitorReport> {
        let Visitors::CloudflareWebAnalytics { client, account_id } = self;
        Ok(client.visitor_report(account_id, host, start, end).await?)
    }

    /// Whether the zone's pages report at all.
    pub async fn switch(&self, zone_id: &str) -> VisitorSwitch {
        let Visitors::CloudflareWebAnalytics { client, account_id } = self;
        client
            .web_analytics(account_id, zone_id)
            .await
            .unwrap_or(VisitorSwitch::Unknown)
    }

    /// Turns that on or off for the whole zone.
    pub async fn set_switch(&self, zone_id: &str, on: bool) -> Result<()> {
        let Visitors::CloudflareWebAnalytics { client, account_id } = self;
        Ok(client.set_web_analytics(account_id, zone_id, on).await?)
    }
}

/// A way in to our own server, such as a tunnel.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkInfo {
    pub id: String,
    pub name: String,
    /// inactive, degraded, healthy or down.
    pub status: String,
    pub connections: usize,
    /// Whether its routes are changed through the API, as Supernova does.
    pub managed: bool,
}

/// A hostname and where on the server its visitors go.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LinkRoute {
    pub hostname: String,
    pub service: String,
}

/// How visitors reach containers on our own server.
pub enum OriginLink {
    /// `cloudflared` on the server holds a connection open to Cloudflare, so
    /// the server needs no open ports.
    CloudflareTunnel {
        client: Cloudflare,
        account_id: String,
    },
    /// Visitors come straight to Caddy, which gets a certificate for each
    /// hostname. The domain's owner points its DNS here.
    Direct,
    /// The same, with the DNS records made and removed at DigitalOcean.
    DirectWithDns(DigitalOcean),
}

impl OriginLink {
    /// The links the account already has.
    pub async fn available(&self) -> Result<Vec<LinkInfo>> {
        match self {
            OriginLink::CloudflareTunnel { client, account_id } => {
                let tunnels = client.tunnels(account_id).await?;
                Ok(tunnels.into_iter().map(LinkInfo::from).collect())
            }
            OriginLink::Direct | OriginLink::DirectWithDns(_) => Ok(Vec::new()),
        }
    }

    pub async fn find(&self, link_id: &str) -> Result<LinkInfo> {
        match self {
            OriginLink::CloudflareTunnel { client, account_id } => {
                Ok(client.tunnel(account_id, link_id).await?.into())
            }
            OriginLink::Direct | OriginLink::DirectWithDns(_) => Err(NO_TUNNEL),
        }
    }

    pub async fn create(&self, name: &str) -> Result<LinkInfo> {
        match self {
            OriginLink::CloudflareTunnel { client, account_id } => {
                Ok(client.create_tunnel(account_id, name).await?.into())
            }
            OriginLink::Direct | OriginLink::DirectWithDns(_) => Err(NO_TUNNEL),
        }
    }

    pub async fn routes(&self, link_id: &str) -> Result<Vec<LinkRoute>> {
        match self {
            OriginLink::CloudflareTunnel { client, account_id } => {
                let ingress = client.ingress(account_id, link_id).await?;
                Ok(ingress.iter().filter_map(route).collect())
            }
            OriginLink::Direct | OriginLink::DirectWithDns(_) => Ok(Vec::new()),
        }
    }

    /// Makes sure the server's end is running. `owner` is the ID of the
    /// `CloudAccount` the link belongs to.
    pub async fn connect(
        &self,
        driver: &dyn RuntimeDriver,
        owner: i64,
        link_id: &str,
    ) -> laravel::Result<()> {
        match self {
            OriginLink::CloudflareTunnel { client, account_id } => {
                let token = client
                    .tunnel_token(account_id, link_id)
                    .await
                    .map_err(|error| laravel::Error::msg(error.to_string()))?;
                driver.ensure_connector(owner, &token).await
            }
            OriginLink::Direct | OriginLink::DirectWithDns(_) => Ok(()),
        }
    }

    /// Sends `hostname` to `service` (such as `http://app:8000`), DNS
    /// included when Supernova manages it. Refuses when a record for it points
    /// somewhere else.
    pub async fn add_route(
        &self,
        link_id: &str,
        zone_id: &str,
        hostname: &str,
        service: &str,
    ) -> Result<()> {
        match self {
            OriginLink::CloudflareTunnel { client, account_id } => Ok(client
                .add_route(account_id, link_id, zone_id, hostname, service)
                .await?),
            // Caddy already knows where the hostname goes.
            OriginLink::Direct => serve_https(hostname, true).await,
            // The record first: Caddy asks for the certificate right away.
            OriginLink::DirectWithDns(client) => {
                let address = own_address()?;
                client.point_here(zone_id, hostname, &address).await?;
                serve_https(hostname, true).await
            }
        }
    }

    /// Stops sending `hostname` to the server, DNS included when Supernova
    /// manages it.
    pub async fn remove_route(&self, link_id: &str, zone_id: &str, hostname: &str) -> Result<()> {
        match self {
            OriginLink::CloudflareTunnel { client, account_id } => Ok(client
                .remove_route(account_id, link_id, zone_id, hostname)
                .await?),
            OriginLink::Direct => serve_https(hostname, false).await,
            OriginLink::DirectWithDns(client) => {
                // Without an address there's no telling which records are ours.
                if let Ok(address) = own_address() {
                    client
                        .stop_pointing_here(zone_id, hostname, &address)
                        .await?;
                }
                serve_https(hostname, false).await
            }
        }
    }
}

/// Where visitors reach this server.
fn own_address() -> Result<String> {
    crate::this_server::address()
        .map(|address| address.to_string())
        .ok_or(NO_ADDRESS)
}

async fn serve_https(hostname: &str, on: bool) -> Result<()> {
    let failed = |error: laravel::Error| Error::Unreachable {
        provider: CloudProvider::ThisServer,
        reason: error.to_string(),
    };
    let driver = laravel::resolve::<dyn RuntimeDriver>()
        .await
        .map_err(failed)?;
    driver.serve_https(hostname, on).await.map_err(failed)
}

impl From<cloudflare::TunnelInfo> for LinkInfo {
    fn from(tunnel: cloudflare::TunnelInfo) -> Self {
        LinkInfo {
            managed: tunnel.config_src.as_deref() == Some("cloudflare"),
            connections: tunnel.connections.len(),
            id: tunnel.id,
            name: tunnel.name,
            status: tunnel.status,
        }
    }
}

/// A tunnel's ingress rule as a route. The catch-all rule has no hostname.
fn route(rule: &Value) -> Option<LinkRoute> {
    Some(LinkRoute {
        hostname: rule["hostname"].as_str()?.to_owned(),
        service: rule["service"].as_str().unwrap_or_default().to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(status: u16) -> Error {
        cloudflare::Error::Api {
            status,
            message: "no".into(),
        }
        .into()
    }

    #[test]
    fn errors_name_the_provider_and_say_whether_to_retry() {
        assert_eq!(refused(409).to_string(), "Cloudflare said: no");
        assert!(refused(409).is_final());
        assert!(!refused(429).is_final());
        assert!(!refused(502).is_final());
        assert!(refused(403).is_forbidden() && !refused(404).is_forbidden());

        let lost: Error = cloudflare::Error::Unreachable("timed out".into()).into();
        assert_eq!(lost.to_string(), "Couldn't reach Cloudflare (timed out).");
        assert!(!lost.is_final());
    }

    #[test]
    fn a_tunnels_catch_all_rule_is_not_a_route() {
        let rule = serde_json::json!({ "service": "http_status:404" });
        assert_eq!(route(&rule), None);
    }
}
