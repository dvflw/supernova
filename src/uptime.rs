//! Uptime checks. Every minute the scheduler asks each live site's production
//! domain for its home page through Cloudflare, like a visitor would (the
//! `edge` check). Next.js sites are also asked straight from the droplet,
//! through Caddy to their container (the `origin` check), so an edge problem
//! can be told apart from an origin one. Two failures in a row open an
//! incident, and the next good check closes it. Each open incident is an
//! alert (`crate::alerts`), which tells the team by email and on its
//! channels, shows on the Alerts page and can be muted.

use std::sync::Arc;
use std::time::Instant;

use futures_util::future::join_all;
use laravel::db::{self, FromRow, col, values};
use laravel::http::client;
use laravel::model::update;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::Serialize;

use crate::alerts::{self, Firing};
use crate::models::{DeploymentStatus, Framework, Site};
use crate::{page_text, public_web};

/// Where the origin check reaches Caddy, which routes by `Host` to the
/// site's container.
pub const ORIGIN: &str = "http://app:8000";

/// A check that takes longer than this counts as down.
const TIMEOUT_SECONDS: i64 = 10;

/// How long raw checks are kept. Incidents are kept for good.
pub const KEEP_DAYS: i64 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Edge,
    Origin,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Edge => "edge",
            Kind::Origin => "origin",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Kind::Edge => "through Cloudflare",
            Kind::Origin => "on the droplet",
        }
    }
}

/// What one check found.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Up {
        status: u16,
        ms: i32,
    },
    Down {
        status: Option<u16>,
        ms: Option<i32>,
        reason: String,
    },
    /// Cloudflare answered with a bot challenge (Bot Fight Mode or Under
    /// Attack mode), so the check says nothing about the site.
    Challenged,
}

/// Checks every live site once. One site's failure doesn't stop the others.
pub async fn check_all() -> laravel::Result<()> {
    let released = released().await?;
    let sites = watched(&released).await?;
    let checks = sites.iter().flat_map(|site| {
        let mut kinds = vec![(site, Kind::Edge)];
        // A site that's moving here has no container before its first deploy.
        if site.framework == Framework::Nextjs && released.contains(&site.id) {
            kinds.push((site, Kind::Origin));
        }
        kinds
    });

    let results = join_all(checks.map(|(site, kind)| async move {
        let outcome = check(kind, site).await;
        (site, kind, outcome)
    }))
    .await;

    for (site, kind, outcome) in results {
        if let Err(error) = record(site, kind, &outcome).await {
            tracing::warn!(site = site.id, kind = kind.as_str(), %error, "couldn't record an uptime check");
        }
    }

    close_unwatched(&sites).await?;
    let firing = firing(&sites).await?;
    alerts::reconcile(&firing, alerts::is_uptime).await?;
    alerts::send_pending().await
}

/// Sites with a domain that's being served: by a production release that went
/// live, or by another host.
pub(crate) async fn live_sites() -> laravel::Result<Vec<Site>> {
    watched(&released().await?).await
}

/// The sites with a production release that went live.
async fn released() -> laravel::Result<Vec<i64>> {
    // Only the IDs: this runs every minute, and a deployment's row holds its
    // whole log.
    db::table("deployments")
        .filter(col("status").eq(DeploymentStatus::Ready))
        .filter(col("pull_request").is_null())
        .distinct()
        .pluck("site_id")
        .await
}

async fn watched(released: &[i64]) -> laravel::Result<Vec<Site>> {
    let mut sites = Site::query()
        .filter(Site::domain.is_not_null())
        .filter(db::any([
            Site::hosted_elsewhere.eq(true),
            Site::moving_here.eq(true),
            Site::id.is_in(released),
        ]))
        .get()
        .await?;
    for site in &mut sites {
        if site.moving_here && released.contains(&site.id) {
            // It has arrived.
            update!(site { moving_here: false }).await?;
        }
    }
    Ok(sites)
}

/// Asks for the site's home page, or the page chosen for it, and judges the
/// answer. Anything below 500 is up: a 404 home page is the site's own
/// business, not an outage. A page someone chose has to be there, and has to
/// contain the text they gave.
pub async fn check(kind: Kind, site: &Site) -> Outcome {
    let domain = site.domain.as_deref().unwrap_or_default();
    let path = site.uptime_path.as_deref().unwrap_or("/");
    let started = Instant::now();
    let request = match kind {
        Kind::Edge => client::get(format!("https://{domain}{path}")),
        Kind::Origin => client::get(format!("{ORIGIN}{path}")).header("host", domain),
    };
    let request = match site.answered_elsewhere() {
        true => request.configure_transport(|transport| {
            transport
                .dns_resolver(Arc::new(public_web::PublicOnly))
                .redirect(public_web::redirects())
        }),
        false => request,
    };
    let response = request
        .header("user-agent", "Supernova uptime check")
        .timeout(TIMEOUT_SECONDS.seconds())
        .await;
    let ms = i32::try_from(started.elapsed().as_millis()).unwrap_or(i32::MAX);

    let response = match response {
        Ok(response) => response,
        Err(error) => {
            return Outcome::Down {
                status: None,
                ms: None,
                reason: short(&error.to_string()),
            };
        }
    };
    let status = response.status().as_u16();

    if kind == Kind::Edge && response.header("cf-mitigated") == Some("challenge") {
        return Outcome::Challenged;
    }
    let down = |reason: String| Outcome::Down {
        status: Some(status),
        ms: Some(ms),
        reason: short(&reason),
    };
    let broken = if site.uptime_path.is_some() { 400 } else { 500 };
    if status >= broken {
        return down(format!("HTTP {status}"));
    }
    match &site.uptime_text {
        Some(text) if !page_text::contains(&response.text(), text) => {
            down(format!("{path} answered, but without \"{text}\""))
        }
        _ => Outcome::Up { status, ms },
    }
}

fn short(reason: &str) -> String {
    reason.chars().take(250).collect()
}

/// Stores the check, then opens or closes the site's incident. Checks and
/// incidents belong to the domain that was checked, so a new domain starts
/// afresh.
pub async fn record(site: &Site, kind: Kind, outcome: &Outcome) -> laravel::Result<()> {
    let (up, status, ms, error) = match outcome {
        Outcome::Challenged => return Ok(()),
        Outcome::Up { status, ms } => (true, Some(i32::from(*status)), Some(*ms), None),
        Outcome::Down { status, ms, reason } => {
            (false, status.map(i32::from), *ms, Some(reason.clone()))
        }
    };
    let host = site.domain.clone().unwrap_or_default().to_ascii_lowercase();
    let now = laravel::now().timestamp();

    // The check before this one, to see whether this is a second failure.
    let previous: Option<bool> = db::table("uptime_checks")
        .filter(col("site_id").eq(site.id))
        .filter(col("kind").eq(kind.as_str()))
        .filter(col("host").eq(host.as_str()))
        .order_by(col("checked_at").desc())
        .value("up")
        .await?;

    db::table("uptime_checks")
        .insert(values! {
            site_id: site.id,
            kind: kind.as_str(),
            host: host.as_str(),
            checked_at: now,
            up: up,
            status_code: status,
            response_ms: ms,
            error: error.clone(),
        })
        .await?;

    let open: Option<i64> = db::table("uptime_incidents")
        .filter(col("site_id").eq(site.id))
        .filter(col("kind").eq(kind.as_str()))
        .filter(col("host").eq(host.as_str()))
        .filter(col("ended_at").is_null())
        .value("id")
        .await?;

    // Apps hear about the site as visitors see it.
    let public = kind == Kind::Edge;
    match (up, open) {
        (false, None) if previous == Some(false) => {
            let reason = error.unwrap_or_default();
            db::table("uptime_incidents")
                .insert(values! {
                    site_id: site.id,
                    kind: kind.as_str(),
                    host: host.as_str(),
                    started_at: now,
                    reason: reason.as_str(),
                    // The alert keeps track of who was told.
                    down_notified: true,
                    up_notified: true,
                })
                .await?;
            if public {
                let data = serde_json::json!({ "started_at": now, "reason": reason });
                crate::connections::tell(site, "site.down", data).await;
            }
        }
        (true, Some(id)) => {
            db::table("uptime_incidents")
                .filter(col("id").eq(id))
                .update(values! { ended_at: now })
                .await?;
            if public {
                let data = serde_json::json!({ "ended_at": now });
                crate::connections::tell(site, "site.up", data).await;
            }
        }
        _ => {}
    }

    Ok(())
}

#[derive(FromRow)]
struct OpenIncident {
    id: i64,
    site_id: i64,
    kind: String,
    host: String,
    reason: String,
}

async fn open_incidents() -> laravel::Result<Vec<OpenIncident>> {
    db::table("uptime_incidents")
        .select(["id", "site_id", "kind", "host", "reason"])
        .filter(col("ended_at").is_null())
        .order_by(col("id").asc())
        .get()
        .await
}

/// Whether `site` still gets the check that opened `incident`.
fn watches(site: &Site, incident: &OpenIncident) -> bool {
    let checked = incident.kind == Kind::Edge.as_str() || site.framework == Framework::Nextjs;
    let host = site.domain.as_deref().unwrap_or_default();
    site.id == incident.site_id && checked && host.eq_ignore_ascii_case(&incident.host)
}

/// Closes incidents nothing checks any more (the site has a new domain, or
/// none), and their alerts, without telling anyone the site is back.
async fn close_unwatched(sites: &[Site]) -> laravel::Result<()> {
    let unwatched: Vec<OpenIncident> = open_incidents()
        .await?
        .into_iter()
        .filter(|incident| !sites.iter().any(|site| watches(site, incident)))
        .collect();
    if unwatched.is_empty() {
        return Ok(());
    }
    let ids: Vec<i64> = unwatched.iter().map(|incident| incident.id).collect();
    db::table("uptime_incidents")
        .filter(col("id").is_in(&ids))
        .update(values! { ended_at: laravel::now().timestamp(), up_notified: true })
        .await?;
    let keys: Vec<String> = unwatched
        .iter()
        .map(|incident| alert_key(incident.site_id, &incident.kind))
        .collect();
    alerts::drop_quietly(&keys).await
}

fn alert_key(site_id: i64, kind: &str) -> String {
    if kind == Kind::Origin.as_str() {
        format!("site:{site_id}:origin_down")
    } else {
        format!("site:{site_id}:down")
    }
}

/// An alert for each open incident.
async fn firing(sites: &[Site]) -> laravel::Result<Vec<Firing>> {
    Ok(open_incidents()
        .await?
        .into_iter()
        .filter_map(|incident| {
            let site = sites.iter().find(|site| watches(site, &incident))?;
            let kind = if incident.kind == Kind::Origin.as_str() {
                Kind::Origin
            } else {
                Kind::Edge
            };
            Some(Firing {
                key: alert_key(site.id, &incident.kind),
                site_id: Some(site.id),
                kind: match kind {
                    Kind::Edge => "down",
                    Kind::Origin => "origin_down",
                },
                title: match kind {
                    Kind::Edge => format!("{} is down", site.name),
                    Kind::Origin => format!("{} is down on the droplet", site.name),
                },
                summary: match site.answered_elsewhere() {
                    true => format!(
                        "{} failed two checks in a row: {}",
                        incident.host, incident.reason
                    ),
                    false => format!(
                        "{} failed two checks in a row {}: {}",
                        incident.host,
                        kind.label(),
                        incident.reason
                    ),
                },
                value: 1.0,
            })
        })
        .collect())
}

/// Deletes checks older than 30 days, once it's noted when they began and ended.
pub async fn prune() -> laravel::Result<u64> {
    db::query!(
        "insert into uptime_spans (site_id, host, first_at, last_at)
         select site_id, host, min(at), max(at) from (
             select site_id, host, checked_at as at from uptime_checks where kind = 'edge'
             union all
             select site_id, host, started_at from uptime_incidents where kind = 'edge'
         ) seen
         group by site_id, host
         on conflict (site_id, host) do update
         set last_at = greatest(uptime_spans.last_at, excluded.last_at)"
    )
    .update()
    .await?;
    let cutoff = laravel::now().minus(KEEP_DAYS.days()).timestamp();
    db::table("uptime_checks")
        .filter(col("checked_at").lt(cutoff))
        .delete()
        .await
}

#[derive(Clone, Debug, PartialEq, Serialize, FromRow)]
pub struct Outage {
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
    pub reason: String,
}

/// The first and last check of an address, kept after the checks are deleted.
#[derive(FromRow)]
struct Span {
    first_at: Timestamp,
    last_at: Timestamp,
}

/// How a period went for the site's visitors.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Period {
    pub percent: f64,
    /// When the checks began, if that was during the period.
    pub since: Timestamp,
    pub outages: Vec<Outage>,
}

/// The site's uptime between two times, in seconds, from its outages, which
/// are kept for good. Counts from the first check to the last one, and is
/// `None` when it wasn't checked then.
pub async fn between(site: &Site, from: i64, to: i64) -> laravel::Result<Option<Period>> {
    let Some(host) = site.domain.as_deref().map(str::to_ascii_lowercase) else {
        return Ok(None);
    };
    let kept = || {
        db::table("uptime_checks")
            .filter(col("site_id").eq(site.id))
            .filter(col("host").eq(host.as_str()))
            .filter(col("kind").eq(Kind::Edge.as_str()))
    };
    let first: Option<Timestamp> = kept()
        .order_by(col("checked_at").asc())
        .value("checked_at")
        .await?;
    let last: Option<Timestamp> = kept()
        .order_by(col("checked_at").desc())
        .value("checked_at")
        .await?;
    let noted: Option<Span> = db::table("uptime_spans")
        .select(["first_at", "last_at"])
        .filter(col("site_id").eq(site.id))
        .filter(col("host").eq(host.as_str()))
        .first()
        .await?;
    let noted = noted.map(|span| (span.first_at, span.last_at)).unzip();
    let since = noted.0.into_iter().chain(first).min();
    let until = noted.1.into_iter().chain(last).max();
    let (Some(since), Some(until)) = (since, until) else {
        return Ok(None);
    };
    let (from, to) = (from.max(since.as_second()), to.min(until.as_second()));
    if from >= to {
        return Ok(None);
    }
    let (start, end) = (Timestamp::from_second(from)?, Timestamp::from_second(to)?);
    let outages: Vec<Outage> = db::table("uptime_incidents")
        .select(["started_at", "ended_at", "reason"])
        .filter(col("site_id").eq(site.id))
        .filter(col("host").eq(host))
        .filter(col("kind").eq(Kind::Edge.as_str()))
        .filter(col("started_at").lt(end))
        .filter(col("ended_at").is_null() | col("ended_at").gt(start))
        .order_by(col("started_at").asc())
        .get()
        .await?;
    let down: i64 = outages
        .iter()
        .map(|outage| {
            let ended = outage.ended_at.map_or(to, |ended| ended.as_second());
            ended.min(to) - outage.started_at.as_second().max(from)
        })
        .sum();
    let share = 100.0 * (1.0 - down as f64 / (to - from) as f64);
    Ok(Some(Period {
        // Rounded down, so a minute of downtime never reads as 100.
        percent: (share * 1000.0).floor() / 1000.0,
        since: start,
        outages,
    }))
}

/// One kind of check as the site page shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct KindSummary {
    pub kind: Kind,
    /// Whether the latest check passed, or `None` before the first check.
    pub up: Option<bool>,
    pub checked_at: Option<Timestamp>,
    /// Share of checks that passed, as a percentage, or `None` without checks.
    pub day: Option<f64>,
    pub week: Option<f64>,
    pub month: Option<f64>,
    /// Average response time over the last 24 hours, in milliseconds.
    pub response_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, FromRow)]
pub struct Incident {
    pub kind: String,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Summary {
    pub checks: Vec<KindSummary>,
    /// `None` before the first check, which comes within the hour.
    pub certificate: Option<crate::certificates::Status>,
    pub incidents: Vec<Incident>,
}

#[derive(FromRow)]
struct Shares {
    day: Option<f64>,
    week: Option<f64>,
    month: Option<f64>,
    response_ms: Option<i64>,
}

#[derive(FromRow)]
struct Latest {
    checked_at: Timestamp,
    up: bool,
}

/// The site's uptime for the page: each kind's latest state, uptime over
/// 24 hours, 7 days and 30 days, and the last 5 incidents.
pub async fn summary(site: &Site) -> laravel::Result<Summary> {
    let mut kinds = vec![Kind::Edge];
    if site.framework == Framework::Nextjs {
        kinds.push(Kind::Origin);
    }

    let host = site.domain.clone().unwrap_or_default().to_ascii_lowercase();
    let ago = |days: i64| laravel::now().minus(days.days()).timestamp();
    let (day, week, month) = (ago(1), ago(7), ago(KEEP_DAYS));
    let mut checks = Vec::new();
    for kind in kinds {
        let name = kind.as_str();
        // A month is 43,200 checks, so Postgres does the counting.
        let shares: Vec<Shares> = db::query!(
            "select
                (count(*) filter (where up and checked_at >= {day}) * 100.0
                    / nullif(count(*) filter (where checked_at >= {day}), 0))::float8 as day,
                (count(*) filter (where up and checked_at >= {week}) * 100.0
                    / nullif(count(*) filter (where checked_at >= {week}), 0))::float8 as week,
                (count(*) filter (where up) * 100.0 / nullif(count(*), 0))::float8 as month,
                (avg(response_ms) filter (where checked_at >= {day}))::bigint as response_ms
               from uptime_checks
              where site_id = {site.id} and kind = {name} and host = {host}
                and checked_at >= {month}"
        )
        .select_as()
        .await?;
        let last: Option<Latest> = db::table("uptime_checks")
            .select(["checked_at", "up"])
            .filter(col("site_id").eq(site.id))
            .filter(col("kind").eq(name))
            .filter(col("host").eq(host.as_str()))
            .order_by(col("checked_at").desc())
            .first()
            .await?;
        let Some(shares) = shares.into_iter().next() else {
            continue;
        };
        // One decimal, rounded down so 99.98 never reads as 100.
        let share = |value: Option<f64>| value.map(|value| (value * 10.0).floor() / 10.0);

        checks.push(KindSummary {
            kind,
            up: last.as_ref().map(|check| check.up),
            checked_at: last.as_ref().map(|check| check.checked_at),
            day: share(shares.day),
            week: share(shares.week),
            month: share(shares.month),
            response_ms: shares.response_ms,
        });
    }

    let incidents = db::table("uptime_incidents")
        .select(["kind", "started_at", "ended_at", "reason"])
        .filter(col("site_id").eq(site.id))
        .order_by(col("started_at").desc())
        .limit(5)
        .get()
        .await?;

    Ok(Summary {
        checks,
        certificate: crate::certificates::status(site).await?,
        incidents,
    })
}
