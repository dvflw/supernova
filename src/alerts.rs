//! Spike alerts. Every 5 minutes the scheduler looks at each site's traffic
//! (asked live from Cloudflare for the last 15 minutes), its Next.js
//! container's CPU, memory and restarts, and the droplet's disk, memory and
//! load. Anything past its threshold opens an alert and emails the people
//! who look after it; the alert resolves, with another email, once it
//! clears.

use std::collections::{BTreeMap, HashMap, HashSet};

use laravel::db::{self, FromRow, col, values};
use laravel::mail;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::Serialize;

use crate::alert_channels::{self, Batch, Notice};
use crate::mail::{AlertDigest, AlertOpened, AlertResolved, DigestItem};
use crate::models::{CloudAccount, Deployment, Membership, Project, Role, Site, Team, User, Zone};

/// Traffic is compared over this many minutes.
pub const TRAFFIC_MINUTES: i64 = 15;
/// Container and droplet usage is averaged over this many minutes.
pub const USAGE_MINUTES: i64 = 10;
/// A traffic spike is this many times the usual for the hour...
pub const SPIKE_MULTIPLE: f64 = 5.0;
/// ...and at least this many requests in the window, so a quiet site going
/// from 10 to 60 requests isn't a spike.
pub const SPIKE_MIN_REQUESTS: i64 = 500;
/// Without a week of history, a spike is anything above this.
pub const SPIKE_WITHOUT_BASELINE: i64 = 3_000;
/// The share of requests failing with a 5xx error that opens an alert...
pub const ERROR_RATE: f64 = 0.05;
/// ...once there are at least this many requests in the window.
pub const ERROR_MIN_REQUESTS: i64 = 50;
/// A container using this share of its plan's CPU or memory.
pub const CONTAINER_SHARE: f64 = 0.9;
pub const DISK_SHARE: f64 = 0.8;
pub const HOST_MEMORY_SHARE: f64 = 0.9;
/// Load per core, averaged over `USAGE_MINUTES`.
pub const LOAD_PER_CORE: f64 = 2.0;
/// Resolved alerts are kept this long.
pub const KEEP_DAYS: i64 = 90;

/// Something past its threshold right now.
#[derive(Clone, Debug, PartialEq)]
pub struct Firing {
    /// What fired for what, such as `site:12:traffic` or `host:disk`.
    pub key: String,
    pub site_id: Option<i64>,
    pub kind: &'static str,
    pub title: String,
    pub summary: String,
    /// In the alert's own unit (requests, a share, a count).
    pub value: f64,
}

/// The parts of a site an alert names.
#[derive(Clone, Debug, PartialEq)]
pub struct Subject {
    pub id: i64,
    pub name: String,
    pub domain: String,
    /// The site's own limits, in place of the usual ones.
    pub max_requests: Option<i64>,
    pub max_error_rate: Option<f64>,
}

impl From<&Site> for Subject {
    fn from(site: &Site) -> Self {
        Self {
            id: site.id,
            name: site.name.clone(),
            domain: site.domain.clone().unwrap_or_default(),
            max_requests: site.alert_requests.map(i64::from),
            max_error_rate: site
                .alert_error_percent
                .map(|percent| f64::from(percent) / 100.0),
        }
    }
}

/// A site's visitor traffic over the last `TRAFFIC_MINUTES`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RecentTraffic {
    pub requests: i64,
    pub cached: i64,
    pub errors_5xx: i64,
}

/// Traffic and error alerts for one site. `baseline` is the site's usual
/// requests per window at this hour, when there is a week of history.
pub fn traffic_alerts(
    site: &Subject,
    traffic: &RecentTraffic,
    baseline: Option<f64>,
) -> Vec<Firing> {
    let domain = &site.domain;
    let requests = traffic.requests;
    let mut firing = Vec::new();

    let spike = match (site.max_requests, baseline) {
        (Some(limit), _) => requests >= limit,
        (None, Some(usual)) => {
            requests >= SPIKE_MIN_REQUESTS && requests as f64 >= usual.max(1.0) * SPIKE_MULTIPLE
        }
        (None, None) => requests >= SPIKE_WITHOUT_BASELINE,
    };
    if spike {
        let uncached = requests - traffic.cached;
        let compared = match baseline {
            Some(usual) => format!(
                ", {:.0}× the usual {} for this hour",
                requests as f64 / usual.max(1.0),
                usual.round() as i64
            ),
            None => String::new(),
        };
        firing.push(Firing {
            key: format!("site:{}:traffic", site.id),
            site_id: Some(site.id),
            kind: "traffic",
            title: format!("{}: traffic spike", site.name),
            summary: format!(
                "{domain} had {requests} requests in the last {TRAFFIC_MINUTES} minutes{compared}. \
                 {uncached} of them weren't served from Cloudflare's cache."
            ),
            value: requests as f64,
        });
    }

    if requests >= ERROR_MIN_REQUESTS {
        let rate = traffic.errors_5xx as f64 / requests as f64;
        if rate >= site.max_error_rate.unwrap_or(ERROR_RATE) {
            firing.push(Firing {
                key: format!("site:{}:errors", site.id),
                site_id: Some(site.id),
                kind: "errors",
                title: format!("{}: {:.0}% server errors", site.name, rate * 100.0),
                summary: format!(
                    "{} of {requests} requests to {domain} in the last {TRAFFIC_MINUTES} minutes \
                     failed with a 5xx error.",
                    traffic.errors_5xx
                ),
                value: rate,
            });
        }
    }

    firing
}

/// A Next.js production container's usage over the last `USAGE_MINUTES`.
#[derive(Clone, Debug, PartialEq, FromRow)]
pub struct ContainerUsage {
    pub site_id: i64,
    pub container: String,
    pub samples: i64,
    pub cpu: f64,
    pub cpu_limit: Option<f64>,
    pub memory: i64,
    pub memory_limit: Option<i64>,
    pub restarts: i64,
}

pub fn container_alerts(site: &Subject, usage: &ContainerUsage) -> Vec<Firing> {
    let mut firing = Vec::new();
    // One sample can be a blip; wait for a few.
    if usage.samples < 3 {
        return firing;
    }

    if let Some(limit) = usage.cpu_limit.filter(|limit| *limit > 0.0) {
        let share = usage.cpu / limit;
        if share >= CONTAINER_SHARE {
            firing.push(Firing {
                key: format!("site:{}:cpu", site.id),
                site_id: Some(site.id),
                kind: "cpu",
                title: format!("{}: CPU at {:.0}% of its plan", site.name, share * 100.0),
                summary: format!(
                    "{}'s container averaged {:.0}% of its {limit} CPU over the last \
                     {USAGE_MINUTES} minutes. Pages may be slow; a bigger plan gives it more.",
                    site.name,
                    share * 100.0
                ),
                value: share,
            });
        }
    }

    if let Some(limit) = usage.memory_limit.filter(|limit| *limit > 0) {
        let share = usage.memory as f64 / limit as f64;
        if share >= CONTAINER_SHARE {
            firing.push(Firing {
                key: format!("site:{}:memory", site.id),
                site_id: Some(site.id),
                kind: "memory",
                title: format!("{}: memory at {:.0}% of its plan", site.name, share * 100.0),
                summary: format!(
                    "{}'s container used {} MB of its {} MB plan on average over the last \
                     {USAGE_MINUTES} minutes. At the limit it's restarted.",
                    site.name,
                    usage.memory >> 20,
                    limit >> 20
                ),
                value: share,
            });
        }
    }

    if usage.restarts > 0 {
        firing.push(Firing {
            key: format!("site:{}:restarts", site.id),
            site_id: Some(site.id),
            kind: "restarts",
            title: format!("{}: container restarting", site.name),
            summary: format!(
                "{}'s container restarted {} time{} in the last {USAGE_MINUTES} minutes. \
                 Its logs show why.",
                site.name,
                usage.restarts,
                if usage.restarts == 1 { "" } else { "s" }
            ),
            value: usage.restarts as f64,
        });
    }

    firing
}

/// The droplet over the last `USAGE_MINUTES`.
#[derive(Clone, Debug, PartialEq, FromRow)]
pub struct HostUsage {
    pub cores: i32,
    pub memory_used: f64,
    pub memory_total: i64,
    pub disk_used: i64,
    pub disk_total: i64,
    pub load1: f64,
}

pub fn host_alerts(host: &HostUsage) -> Vec<Firing> {
    let mut firing = Vec::new();
    let gb = |bytes: i64| bytes as f64 / (1u64 << 30) as f64;

    if host.disk_total > 0 {
        let share = host.disk_used as f64 / host.disk_total as f64;
        if share >= DISK_SHARE {
            firing.push(Firing {
                key: "host:disk".into(),
                site_id: None,
                kind: "disk",
                title: format!("Droplet disk {:.0}% full", share * 100.0),
                summary: format!(
                    "The droplet's disk is {:.0}% full ({:.1} of {:.1} GB). Old images and \
                     logs are pruned on their own; past 95% deploys start failing.",
                    share * 100.0,
                    gb(host.disk_used),
                    gb(host.disk_total)
                ),
                value: share,
            });
        }
    }

    if host.memory_total > 0 {
        let share = host.memory_used / host.memory_total as f64;
        if share >= HOST_MEMORY_SHARE {
            firing.push(Firing {
                key: "host:memory".into(),
                site_id: None,
                kind: "host_memory",
                title: format!("Droplet memory {:.0}% used", share * 100.0),
                summary: format!(
                    "The droplet used {:.0}% of its {:.1} GB of memory on average over the last \
                     {USAGE_MINUTES} minutes. Settings → Server shows what's using it.",
                    share * 100.0,
                    gb(host.memory_total)
                ),
                value: share,
            });
        }
    }

    let cores = f64::from(host.cores.max(1));
    if host.load1 >= cores * LOAD_PER_CORE {
        firing.push(Firing {
            key: "host:load".into(),
            site_id: None,
            kind: "load",
            title: format!("Droplet load {:.1}", host.load1),
            summary: format!(
                "The droplet's load averaged {:.1} over the last {USAGE_MINUTES} minutes, on {} \
                 core{}. Work is waiting for the CPU.",
                host.load1,
                host.cores,
                if host.cores == 1 { "" } else { "s" }
            ),
            value: host.load1,
        });
    }

    firing
}

/// Runs every check, then opens, updates and resolves alerts and sends the
/// emails they owe.
pub async fn check_all() -> laravel::Result<()> {
    let (traffic, traffic_checked) = traffic_firing().await?;
    let mut firing = traffic;
    let usage = usage_firing().await?;
    firing.extend(usage.firing);
    firing.extend(crate::backups::firing().await?);
    firing.extend(crate::databases::backups::firing().await?);
    firing.extend(crate::hosting::firing().await?);

    // An alert only resolves when its check had something to go on: a zone
    // Cloudflare didn't answer for, or samples the monitor didn't take,
    // leave alerts as they are.
    let checked = |key: &str| {
        if key.ends_with(":traffic") || key.ends_with(":errors") {
            return traffic_checked.contains(key);
        }
        if key == "host:backup" || key == "host:hosting" {
            return true;
        }
        // The uptime and certificate checks, deploys and the DNS check open
        // and resolve their own.
        if is_uptime(key)
            || is_certificate(key)
            || key.ends_with(":deploy")
            || key.ends_with(":dns")
        {
            return false;
        }
        if key.starts_with("host:") {
            return usage.host_sampled;
        }
        // A site's container: sampled, or gone while the monitor kept
        // sampling the droplet (so nothing of it is left to strain).
        let site = key.split(':').nth(1).and_then(|id| id.parse::<i64>().ok());
        site.is_some_and(|id| usage.sampled_sites.contains(&id)) || usage.host_sampled
    };
    reconcile(&firing, checked).await?;
    send_pending().await
}

/// Whether an alert is about a site being down (`crate::uptime`).
pub fn is_uptime(key: &str) -> bool {
    key.ends_with(":down") || key.ends_with(":origin_down")
}

/// Whether an alert is about a certificate running out
/// (`crate::certificates`).
pub fn is_certificate(key: &str) -> bool {
    key.contains(":certificate_")
}

fn deploy_key(site_id: i64) -> String {
    format!("site:{site_id}:deploy")
}

/// Opens an alert for a production deploy that failed. It stays open until
/// one works, so a run of failures is one alert. Never fails its caller.
pub async fn deploy_failed(deployment: &Deployment, error: &str) {
    if deployment.pull_request.is_some() {
        return;
    }
    let opened = async {
        let Some(site) = Site::find(deployment.site_id).await? else {
            return Ok(());
        };
        let commit: String = deployment.commit_sha.chars().take(7).collect();
        let what: String = error.chars().take(300).collect();
        let firing = Firing {
            key: deploy_key(site.id),
            site_id: Some(site.id),
            kind: "deploy",
            title: format!("{}: deploy failed", site.name),
            summary: format!(
                "{commit} on {} didn't go live. {what} {}",
                deployment.branch,
                crate::deploy_status::log_url(&site, deployment.id).await?
            ),
            value: 1.0,
        };
        reconcile(&[firing], |_| false).await?;
        send_pending().await
    };
    if let Err(error) = opened.await {
        tracing::warn!(deployment = deployment.id, %error, "couldn't alert about a failed deploy");
    }
}

/// Resolves the site's failed deploy alert, if there is one.
pub async fn deploy_worked(site_id: i64) {
    let key = deploy_key(site_id);
    let resolved = async {
        reconcile(&[], |open| open == key).await?;
        send_pending().await
    };
    if let Err(error) = resolved.await {
        tracing::warn!(site = site_id, %error, "couldn't resolve a failed deploy alert");
    }
}

/// Opens an alert for DNS records of a site that changed outside Supernova.
/// The next daily check that finds nothing new closes it.
pub fn dns_changed(site_id: i64, name: &str, changes: &[String]) -> Firing {
    let mut what: Vec<String> = changes.iter().take(5).cloned().collect();
    if changes.len() > what.len() {
        what.push(format!("and {} more", changes.len() - what.len()));
    }
    Firing {
        key: dns_key(site_id),
        site_id: Some(site_id),
        kind: "dns",
        title: format!("{name}: DNS changed outside Supernova"),
        summary: format!("Someone {}.", what.join("; ")),
        value: changes.len() as f64,
    }
}

pub fn dns_key(site_id: i64) -> String {
    format!("site:{site_id}:dns")
}

/// The keys of the open alerts of one kind, each with its site.
pub async fn open_keys(kind: &str) -> laravel::Result<Vec<(String, Option<i64>)>> {
    #[derive(FromRow)]
    struct Open {
        key: String,
        site_id: Option<i64>,
    }
    let open: Vec<Open> = db::table("alerts")
        .select(["key", "site_id"])
        .filter(col("kind").eq(kind))
        .filter(col("resolved_at").is_null())
        .get()
        .await?;
    Ok(open
        .into_iter()
        .map(|alert| (alert.key, alert.site_id))
        .collect())
}

/// Resolves the open alerts with these keys without telling anyone, for
/// something that can't be watched any more.
pub async fn drop_quietly(keys: &[String]) -> laravel::Result<()> {
    if keys.is_empty() {
        return Ok(());
    }
    db::table("alerts")
        .filter(col("key").is_in(keys))
        .filter(col("resolved_at").is_null())
        .update(values! {
            resolved_at: laravel::now().timestamp(),
            open_notified: true,
            resolve_notified: true,
        })
        .await?;
    Ok(())
}

async fn traffic_firing() -> laravel::Result<(Vec<Firing>, HashSet<String>)> {
    let sites = Site::query()
        .filter(Site::zone_id.is_not_null())
        .filter(Site::domain.is_not_null())
        .get()
        .await?;
    let mut by_zone: BTreeMap<i64, Vec<Site>> = BTreeMap::new();
    for site in sites {
        if let Some(zone_id) = site.zone_id {
            by_zone.entry(zone_id).or_default().push(site);
        }
    }

    // Whole seconds, as Cloudflare expects.
    let now = laravel::now().timestamp().as_second();
    let whole = |second: i64| {
        Timestamp::from_second(second)
            .map(|at| at.to_string())
            .map_err(|error| laravel::Error::msg(error.to_string()))
    };
    let (start, now) = (whole(now - TRAFFIC_MINUTES * 60)?, whole(now)?);
    let mut firing = Vec::new();
    let mut checked = HashSet::new();

    for (zone_id, sites) in by_zone {
        let Some(zone) = Zone::find(zone_id).await? else {
            continue;
        };
        let Some(account) = CloudAccount::find(zone.account_id).await? else {
            continue;
        };
        if !account.edge().counts_traffic() {
            continue;
        }
        let hosts: Vec<String> = sites
            .iter()
            .filter_map(|site| site.domain.as_ref().map(|d| d.to_ascii_lowercase()))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let rows = match account
            .edge()
            .hourly_traffic(&zone.external_id, &hosts, &start, &now)
            .await
        {
            Ok(rows) => rows,
            Err(error) => {
                tracing::warn!(zone = %zone.name, %error, "couldn't read recent traffic for alerts");
                continue;
            }
        };

        // The window can straddle two hours; add them up per host.
        let mut by_host: HashMap<String, RecentTraffic> = HashMap::new();
        for row in rows {
            let entry = by_host.entry(row.host.to_ascii_lowercase()).or_default();
            entry.requests += row.requests;
            entry.cached += row.cached;
            entry.errors_5xx += row.errors_5xx;
        }

        for site in &sites {
            let domain = site.domain.clone().unwrap_or_default().to_ascii_lowercase();
            let traffic = by_host.get(&domain).cloned().unwrap_or_default();
            let usual = baseline(site.id, &domain).await?;
            firing.extend(traffic_alerts(&site.into(), &traffic, usual));
            checked.insert(format!("site:{}:traffic", site.id));
            checked.insert(format!("site:{}:errors", site.id));
        }
    }

    Ok((firing, checked))
}

/// The site's usual requests per `TRAFFIC_MINUTES` at this hour, from the
/// hourly roll-ups: the same hour on this day of each of the last 4 weeks, so
/// a busy Monday morning isn't compared with Sunday. With fewer than 3 of
/// those on record, the same hour on each of the last 7 days; with fewer
/// than 3 of those, None.
pub async fn baseline(site_id: i64, host: &str) -> laravel::Result<Option<f64>> {
    match usual(site_id, host, &[7, 14, 21, 28]).await? {
        Some(usual) => Ok(Some(usual)),
        None => usual(site_id, host, &[1, 2, 3, 4, 5, 6, 7]).await,
    }
}

async fn usual(site_id: i64, host: &str, days_ago: &[i64]) -> laravel::Result<Option<f64>> {
    let now = laravel::now();
    let hours: Vec<Timestamp> = days_ago
        .iter()
        .map(|days| {
            let at = now.minus((*days).days()).timestamp().as_second();
            Timestamp::from_second(at - at.rem_euclid(3600))
        })
        .collect::<Result<_, _>>()
        .map_err(|error| laravel::Error::msg(error.to_string()))?;

    let requests: Vec<i64> = db::table("site_traffic")
        .filter(col("site_id").eq(site_id))
        .filter(col("host").eq(host))
        .filter(col("hour").is_in(&hours))
        .pluck("requests")
        .await?;
    if requests.len() < 3 {
        return Ok(None);
    }
    let per_hour = requests.iter().sum::<i64>() as f64 / requests.len() as f64;
    Ok(Some(per_hour * TRAFFIC_MINUTES as f64 / 60.0))
}

/// Container and droplet alerts, and what had enough samples to judge.
struct UsageCheck {
    firing: Vec<Firing>,
    /// Sites with a production container sampled at least 3 times.
    sampled_sites: HashSet<i64>,
    /// Whether the droplet was sampled at least 3 times.
    host_sampled: bool,
}

async fn usage_firing() -> laravel::Result<UsageCheck> {
    let since = laravel::now().minus(USAGE_MINUTES.minutes()).timestamp();
    let mut firing = Vec::new();

    // Each production container on its own: a redeploy starts a new one,
    // whose restart count starts again at 0.
    let containers: Vec<ContainerUsage> = db::query!(
        "select site_id, container, count(*) as samples, avg(cpu) as cpu,
                max(cpu_limit) as cpu_limit, avg(memory)::bigint as memory,
                max(memory_limit) as memory_limit,
                (max(restarts) - min(restarts))::bigint as restarts
           from container_metrics
          where site_id is not null and pull_request is null and sampled_at >= {since}
          group by site_id, container"
    )
    .select_as()
    .await?;
    let sampled_sites: HashSet<i64> = containers
        .iter()
        .filter(|usage| usage.samples >= 3)
        .map(|usage| usage.site_id)
        .collect();
    if !containers.is_empty() {
        let ids: Vec<i64> = containers.iter().map(|c| c.site_id).collect();
        let sites: HashMap<i64, Site> = Site::query()
            .filter(Site::id.is_in(&ids))
            .get()
            .await?
            .into_iter()
            .map(|site| (site.id, site))
            .collect();
        let mut seen = HashSet::new();
        for usage in &containers {
            let Some(site) = sites.get(&usage.site_id) else {
                continue;
            };
            // During a deploy two containers overlap; one alert per kind.
            for alert in container_alerts(&site.into(), usage) {
                if seen.insert(alert.key.clone()) {
                    firing.push(alert);
                }
            }
        }
    }

    let host: Option<HostUsage> = db::query!(
        "select max(cores) as cores, avg(memory_used)::float8 as memory_used,
                max(memory_total) as memory_total,
                (array_agg(disk_used order by sampled_at desc))[1] as disk_used,
                (array_agg(disk_total order by sampled_at desc))[1] as disk_total,
                avg(load1) as load1
           from host_metrics where sampled_at >= {since}
         having count(*) >= 3"
    )
    .select_as()
    .await?
    .into_iter()
    .next();
    let host_sampled = host.is_some();
    if let Some(host) = host {
        firing.extend(host_alerts(&host));
    }

    Ok(UsageCheck {
        firing,
        sampled_sites,
        host_sampled,
    })
}

#[derive(FromRow)]
struct OpenAlert {
    id: i64,
    key: String,
    peak: f64,
}

/// Opens alerts that started firing, raises the peak of those still firing,
/// and resolves those that stopped (where `checked` says they were looked
/// at this time).
pub async fn reconcile(firing: &[Firing], checked: impl Fn(&str) -> bool) -> laravel::Result<()> {
    let now = laravel::now().timestamp();
    let open: Vec<OpenAlert> = db::table("alerts")
        .select(["id", "key", "peak"])
        .filter(col("resolved_at").is_null())
        .get()
        .await?;
    let open: HashMap<String, OpenAlert> = open
        .into_iter()
        .map(|alert| (alert.key.clone(), alert))
        .collect();

    for alert in firing {
        match open.get(&alert.key) {
            Some(current) => {
                if alert.value > current.peak {
                    db::table("alerts")
                        .filter(col("id").eq(current.id))
                        .update(values! { peak: alert.value })
                        .await?;
                }
            }
            None => {
                db::table("alerts")
                    .insert(values! {
                        site_id: alert.site_id,
                        key: alert.key.as_str(),
                        kind: alert.kind,
                        title: alert.title.as_str(),
                        summary: alert.summary.as_str(),
                        opened_at: now,
                        peak: alert.value,
                        open_notified: false,
                        resolve_notified: false,
                    })
                    .await?;
            }
        }
    }

    let still: HashSet<&str> = firing.iter().map(|alert| alert.key.as_str()).collect();
    let resolved: Vec<i64> = open
        .values()
        .filter(|alert| !still.contains(alert.key.as_str()) && checked(&alert.key))
        .map(|alert| alert.id)
        .collect();
    if !resolved.is_empty() {
        db::table("alerts")
            .filter(col("id").is_in(&resolved))
            .update(values! { resolved_at: now })
            .await?;
    }

    Ok(())
}

#[derive(FromRow)]
struct Pending {
    id: i64,
    key: String,
    kind: String,
    site_id: Option<i64>,
    title: String,
    summary: String,
    opened_at: Timestamp,
    resolved_at: Option<Timestamp>,
    open_notified: bool,
}

/// Who hears about a group of alerts: a team's owners and admins, or with
/// no team Supernova's admins.
struct Audience {
    team: Option<Team>,
    /// Each alert's id, whether it's opening (not clearing), and its notice.
    notices: Vec<(i64, bool, Notice)>,
}

/// Sends what alerts still owe, one message per team (and one for the
/// droplet) however many alerts opened or cleared: an email to each person
/// and a post to each of the team's channels. Each alert is marked sent once
/// every email is queued; channels get one try. A resolve whose opening was
/// never sent is dropped rather than sent on its own, and muted alerts are
/// marked sent without sending.
pub async fn send_pending() -> laravel::Result<()> {
    // The uptime check and the alert check both send; one at a time, so
    // nothing goes out twice.
    crate::support::exclusive("alerts-send", send_all_pending()).await
}

async fn send_all_pending() -> laravel::Result<()> {
    let pending: Vec<Pending> = db::table("alerts")
        .select([
            "id",
            "key",
            "kind",
            "site_id",
            "title",
            "summary",
            "opened_at",
            "resolved_at",
            "open_notified",
        ])
        .filter(
            (col("resolved_at").is_null() & col("open_notified").eq(false))
                | (col("resolved_at").is_not_null() & col("resolve_notified").eq(false)),
        )
        .order_by(col("id").asc())
        .get()
        .await?;
    if pending.is_empty() {
        return Ok(());
    }

    let keys: Vec<&str> = pending.iter().map(|alert| alert.key.as_str()).collect();
    let muted = muted_keys(&keys).await?;
    let base = laravel::config().app.url.trim_end_matches('/').to_string();
    let mut places: HashMap<i64, Option<(Team, String)>> = HashMap::new();
    let mut audiences: BTreeMap<Option<i64>, Audience> = BTreeMap::new();

    for alert in pending {
        let rows = db::table("alerts").filter(col("id").eq(alert.id));
        if alert.resolved_at.is_some() && !alert.open_notified {
            rows.update(values! { open_notified: true, resolve_notified: true })
                .await?;
            continue;
        }
        if muted.contains(&alert.key) {
            // Muted when it opened: it never clears out loud either.
            rows.update(values! { open_notified: true, resolve_notified: true })
                .await?;
            continue;
        }

        let (team, url) = match alert.site_id {
            None => (None, format!("{base}/settings/server")),
            Some(site_id) => {
                if let std::collections::hash_map::Entry::Vacant(entry) = places.entry(site_id) {
                    entry.insert(place(site_id, &base).await?);
                }
                match &places[&site_id] {
                    Some((team, url)) => (Some(team.clone()), url.clone()),
                    // The site is gone; nobody needs to hear about it.
                    None => {
                        rows.update(values! { open_notified: true, resolve_notified: true })
                            .await?;
                        continue;
                    }
                }
            }
        };

        let opened = alert.resolved_at.is_none();
        let lasted_for = alert.resolved_at.map(|resolved| {
            lasted((resolved.as_second() - alert.opened_at.as_second()).max(0) / 60)
        });
        let notice = Notice {
            id: alert.id,
            key: alert.key,
            kind: alert.kind,
            title: alert.title,
            summary: alert.summary,
            url,
            opened_at: alert.opened_at,
            resolved_at: alert.resolved_at,
            lasted: lasted_for,
        };
        audiences
            .entry(team.as_ref().map(|team| team.id))
            .or_insert_with(|| Audience {
                team,
                notices: Vec::new(),
            })
            .notices
            .push((alert.id, opened, notice));
    }

    for (team_id, audience) in audiences {
        let notices: Vec<Notice> = audience
            .notices
            .iter()
            .map(|(_, _, notice)| notice.clone())
            .collect();
        let (users, link, scope) = match &audience.team {
            Some(team) => (
                team_managers(team.id).await?,
                format!("{base}/teams/{}/alerts", team.slug),
                team.name.clone(),
            ),
            None => (
                User::query().filter(User::is_admin.eq(true)).get().await?,
                format!("{base}/settings/server"),
                "Droplet".to_string(),
            ),
        };
        let heading = heading(&scope, &notices);

        if !email(&users, &heading, &notices, &link).await? {
            // Tried again on the next check, channels included.
            continue;
        }
        alert_channels::deliver(
            team_id,
            &Batch {
                heading: &heading,
                notices: &notices,
                link: &link,
            },
        )
        .await?;

        for (_, _, notice) in audience.notices.iter().filter(|(_, opened, _)| *opened) {
            crate::certificates::tell(notice).await?;
        }

        let (opened, resolved): (Vec<_>, Vec<_>) =
            audience.notices.iter().partition(|(_, opened, _)| *opened);
        let opened: Vec<i64> = opened.iter().map(|(id, ..)| *id).collect();
        let resolved: Vec<i64> = resolved.iter().map(|(id, ..)| *id).collect();
        if !opened.is_empty() {
            db::table("alerts")
                .filter(col("id").is_in(&opened))
                .update(values! { open_notified: true })
                .await?;
        }
        if !resolved.is_empty() {
            db::table("alerts")
                .filter(col("id").is_in(&resolved))
                .update(values! { resolve_notified: true })
                .await?;
        }
    }

    Ok(())
}

/// A site's team and page, or `None` when the site (or its team) is gone.
async fn place(site_id: i64, base: &str) -> laravel::Result<Option<(Team, String)>> {
    let Some(site) = Site::find(site_id).await? else {
        return Ok(None);
    };
    let Some(project) = Project::find(site.project_id).await? else {
        return Ok(None);
    };
    let Some(team) = Team::find(project.team_id).await? else {
        return Ok(None);
    };
    let url = format!(
        "{base}/teams/{}/projects/{}/sites/{}",
        team.slug, project.slug, site.slug
    );
    Ok(Some((team, url)))
}

async fn team_managers(team_id: i64) -> laravel::Result<Vec<User>> {
    let managers: Vec<i64> = Membership::query()
        .filter(Membership::team_id.eq(team_id))
        .filter(Membership::role.is_in([Role::Owner, Role::Admin]))
        .pluck(Membership::user_id)
        .await?;
    User::query().filter(User::id.is_in(&managers)).get().await
}

/// A message's subject: the alert's own title when there's one, otherwise
/// a count, such as "Acme: 2 alerts opened and 1 cleared".
pub fn heading(scope: &str, notices: &[Notice]) -> String {
    if let [notice] = notices {
        return match notice.opened() {
            true => notice.title.clone(),
            false => format!("Cleared: {}", notice.title),
        };
    }
    let opened = notices.iter().filter(|notice| notice.opened()).count();
    let cleared = notices.len() - opened;
    let alerts = |count: usize| match count {
        1 => "1 alert".to_string(),
        _ => format!("{count} alerts"),
    };
    match (opened, cleared) {
        (_, 0) => format!("{scope}: {} opened", alerts(opened)),
        (0, _) => format!("{scope}: {} cleared", alerts(cleared)),
        _ => format!("{scope}: {} opened and {cleared} cleared", alerts(opened)),
    }
}

/// False when an email couldn't be queued, so the next check tries again.
async fn email(
    users: &[User],
    heading: &str,
    notices: &[Notice],
    link: &str,
) -> laravel::Result<bool> {
    let mut all_queued = true;
    for user in users {
        let to = mail::to(user.email.as_str());
        let sent = match notices {
            [notice] if notice.opened() => {
                to.queue(AlertOpened {
                    subject_line: notice.title.clone(),
                    summary: notice.summary.clone(),
                    url: notice.url.clone(),
                })
                .await
            }
            [notice] => {
                to.queue(AlertResolved {
                    subject_line: notice.title.clone(),
                    summary: String::new(),
                    opened: notice.lasted.clone().unwrap_or_default(),
                    url: notice.url.clone(),
                })
                .await
            }
            _ => {
                to.queue(AlertDigest {
                    subject_line: heading.to_string(),
                    alerts: notices.iter().map(DigestItem::from).collect(),
                    url: link.to_string(),
                })
                .await
            }
        };
        if let Err(error) = sent {
            tracing::warn!(%error, "couldn't queue an alert email");
            all_queued = false;
        }
    }
    Ok(all_queued)
}

fn lasted(minutes: i64) -> String {
    match minutes {
        0..=1 => "a minute".into(),
        2..=89 => format!("{minutes} minutes"),
        _ => format!("{} hours", (minutes + 30) / 60),
    }
}

/// Mutes alerts with this key (and any that fire again with it) until
/// `until`, or unmutes them with `None`.
pub async fn mute(key: &str, until: Option<Timestamp>, by: i64) -> laravel::Result<()> {
    db::table("alert_mutes")
        .filter(col("key").eq(key))
        .delete()
        .await?;
    if let Some(until) = until {
        let now = laravel::now().timestamp();
        db::table("alert_mutes")
            .insert(values! {
                key: key, muted_until: until, muted_by: by,
                created_at: now, updated_at: now,
            })
            .await?;
    }
    Ok(())
}

/// When each of these keys stops being muted, for those muted now.
pub async fn muted_until(keys: &[&str]) -> laravel::Result<HashMap<String, Timestamp>> {
    #[derive(FromRow)]
    struct Mute {
        key: String,
        muted_until: Timestamp,
    }
    if keys.is_empty() {
        return Ok(HashMap::new());
    }
    let mutes: Vec<Mute> = db::table("alert_mutes")
        .select(["key", "muted_until"])
        .filter(col("key").is_in(keys))
        .filter(col("muted_until").gt(laravel::now().timestamp()))
        .get()
        .await?;
    Ok(mutes
        .into_iter()
        .map(|mute| (mute.key, mute.muted_until))
        .collect())
}

async fn muted_keys(keys: &[&str]) -> laravel::Result<HashSet<String>> {
    Ok(muted_until(keys).await?.into_keys().collect())
}

/// One alert as the dashboard shows it.
#[derive(Clone, Debug, PartialEq, Serialize, FromRow)]
pub struct Listed {
    pub id: i64,
    pub key: String,
    pub site_id: Option<i64>,
    pub kind: String,
    pub title: String,
    pub summary: String,
    pub opened_at: Timestamp,
    pub resolved_at: Option<Timestamp>,
}

/// Open alerts first, then the last 30 days', for the given sites (or, with
/// `None`, the droplet's own).
pub async fn listed(site_ids: Option<&[i64]>) -> laravel::Result<Vec<Listed>> {
    let since = laravel::now().minus(30.days()).timestamp();
    let query = || {
        let query = db::table("alerts").select([
            "id",
            "key",
            "site_id",
            "kind",
            "title",
            "summary",
            "opened_at",
            "resolved_at",
        ]);
        match site_ids {
            Some(ids) => query.filter(col("site_id").is_in(ids)),
            None => query.filter(col("site_id").is_null()),
        }
    };
    // Every open alert, however old, then the most recent resolved ones.
    let mut alerts: Vec<Listed> = query()
        .filter(col("resolved_at").is_null())
        .order_by(col("opened_at").desc())
        .get()
        .await?;
    let resolved: Vec<Listed> = query()
        .filter(col("resolved_at").is_not_null())
        .filter(col("opened_at").ge(since))
        .order_by(col("opened_at").desc())
        .limit(100)
        .get()
        .await?;
    alerts.extend(resolved);
    Ok(alerts)
}

/// Deletes resolved alerts older than `KEEP_DAYS`.
pub async fn prune() -> laravel::Result<u64> {
    let cutoff = laravel::now().minus(KEEP_DAYS.days()).timestamp();
    db::table("alerts")
        .filter(col("resolved_at").lt(cutoff))
        .delete()
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site() -> Subject {
        Subject {
            id: 7,
            name: "Shop".into(),
            domain: "shop.example.com".into(),
            max_requests: None,
            max_error_rate: None,
        }
    }

    fn traffic(requests: i64, errors_5xx: i64) -> RecentTraffic {
        RecentTraffic {
            requests,
            cached: requests / 2,
            errors_5xx,
        }
    }

    #[test]
    fn a_spike_is_a_multiple_of_the_usual_and_not_a_trickle() {
        let site = site();
        // 5× a busy hour fires.
        let firing = traffic_alerts(&site, &traffic(2_500, 0), Some(400.0));
        assert_eq!(firing.len(), 1);
        assert_eq!(firing[0].key, "site:7:traffic");
        assert!(firing[0].summary.contains("6× the usual 400"));
        // Below 5× doesn't.
        assert!(traffic_alerts(&site, &traffic(1_900, 0), Some(400.0)).is_empty());
        // A quiet site going from 2 to 300 isn't a spike.
        assert!(traffic_alerts(&site, &traffic(300, 0), Some(2.0)).is_empty());
        // Without history, only a big number counts.
        assert!(traffic_alerts(&site, &traffic(2_000, 0), None).is_empty());
        assert_eq!(traffic_alerts(&site, &traffic(3_000, 0), None).len(), 1);
    }

    #[test]
    fn errors_fire_on_a_share_of_enough_requests() {
        let site = site();
        let firing = traffic_alerts(&site, &traffic(200, 20), Some(180.0));
        assert_eq!(firing.len(), 1);
        assert_eq!(firing[0].key, "site:7:errors");
        assert_eq!(firing[0].title, "Shop: 10% server errors");
        assert!(traffic_alerts(&site, &traffic(200, 9), Some(180.0)).is_empty());
        // 5 of 10 is too few requests to say much.
        assert!(traffic_alerts(&site, &traffic(10, 5), Some(10.0)).is_empty());
    }

    #[test]
    fn containers_alert_near_their_plan() {
        let site = site();
        let usage = ContainerUsage {
            site_id: 7,
            container: "sn-site-7-3".into(),
            samples: 10,
            cpu: 0.47,
            cpu_limit: Some(0.5),
            memory: 240 << 20,
            memory_limit: Some(256 << 20),
            restarts: 2,
        };
        let kinds: Vec<&str> = container_alerts(&site, &usage)
            .iter()
            .map(|a| a.kind)
            .collect();
        assert_eq!(kinds, ["cpu", "memory", "restarts"]);

        let calm = ContainerUsage {
            cpu: 0.1,
            memory: 100 << 20,
            restarts: 0,
            ..usage.clone()
        };
        assert!(container_alerts(&site, &calm).is_empty());
        // Two samples aren't enough to go on.
        assert!(
            container_alerts(
                &site,
                &ContainerUsage {
                    samples: 2,
                    ..usage
                }
            )
            .is_empty()
        );
    }

    #[test]
    fn the_droplet_alerts_on_disk_memory_and_load() {
        let host = HostUsage {
            cores: 1,
            memory_used: (1900u64 << 20) as f64,
            memory_total: 2048 << 20,
            disk_used: 42 << 30,
            disk_total: 50 << 30,
            load1: 2.5,
        };
        let kinds: Vec<&str> = host_alerts(&host).iter().map(|a| a.kind).collect();
        assert_eq!(kinds, ["disk", "host_memory", "load"]);

        let fine = HostUsage {
            memory_used: (900u64 << 20) as f64,
            disk_used: 20 << 30,
            load1: 0.4,
            ..host
        };
        assert!(host_alerts(&fine).is_empty());
    }
}
