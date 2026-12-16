//! Uptime checks. Every minute the scheduler asks each live site's production
//! domain for its home page through Cloudflare, like a visitor would (the
//! `edge` check). Next.js sites are also asked straight from the droplet,
//! through Caddy to their container (the `origin` check), so an edge problem
//! can be told apart from an origin one. Two failures in a row open an
//! incident and email the team's owners and admins; the next good check
//! closes it.

use std::time::Instant;

use futures_util::future::join_all;
use laravel::db::{self, FromRow, col, values};
use laravel::http::client;
use laravel::mail;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::Serialize;

use crate::mail::{SiteDown, SiteRecovered};
use crate::models::{
    Deployment, DeploymentStatus, Framework, Membership, Project, Role, Site, Team, User,
};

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
    let sites = live_sites().await?;
    let checks = sites.iter().flat_map(|site| {
        let domain = site.domain.clone().unwrap_or_default();
        let mut kinds = vec![(site, Kind::Edge, domain.clone())];
        if site.framework == Framework::Nextjs {
            kinds.push((site, Kind::Origin, domain));
        }
        kinds
    });

    let results = join_all(checks.map(|(site, kind, domain)| async move {
        let outcome = check(kind, &domain).await;
        (site, kind, outcome)
    }))
    .await;

    for (site, kind, outcome) in results {
        if let Err(error) = record(site, kind, &outcome).await {
            tracing::warn!(site = site.id, kind = kind.as_str(), %error, "couldn't record an uptime check");
        }
    }

    Ok(())
}

/// Sites with a domain and a production release that went live.
async fn live_sites() -> laravel::Result<Vec<Site>> {
    let released: Vec<i64> = Deployment::query()
        .filter(Deployment::status.eq(DeploymentStatus::Ready))
        .filter(Deployment::pull_request.is_null())
        .get()
        .await?
        .into_iter()
        .map(|deployment| deployment.site_id)
        .collect();

    Site::query()
        .filter(Site::domain.is_not_null())
        .filter(Site::id.is_in(&released))
        .get()
        .await
}

/// Asks for the domain's home page and judges the answer. Anything below
/// 500 is up: a 404 home page is the site's own business, not an outage.
pub async fn check(kind: Kind, domain: &str) -> Outcome {
    let started = Instant::now();
    let request = match kind {
        Kind::Edge => client::get(format!("https://{domain}/")),
        Kind::Origin => client::get(format!("{ORIGIN}/")).header("host", domain),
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
    if status < 500 {
        Outcome::Up { status, ms }
    } else {
        Outcome::Down {
            status: Some(status),
            ms: Some(ms),
            reason: format!("HTTP {status}"),
        }
    }
}

fn short(reason: &str) -> String {
    reason.chars().take(250).collect()
}

/// Stores the check, then opens or closes the site's incident and sends any
/// email that hasn't gone out yet. Checks and incidents belong to the domain
/// that was checked, so a new domain starts afresh.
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

    // An incident for a domain the site no longer uses can't be watched any
    // more: close it quietly.
    db::table("uptime_incidents")
        .filter(col("site_id").eq(site.id))
        .filter(col("kind").eq(kind.as_str()))
        .filter(col("ended_at").is_null())
        .filter(col("host").ne(host.as_str()))
        .update(values! { ended_at: now, up_notified: true })
        .await?;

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

    match (up, open) {
        (false, None) if previous == Some(false) => {
            db::table("uptime_incidents")
                .insert(values! {
                    site_id: site.id,
                    kind: kind.as_str(),
                    host: host.as_str(),
                    started_at: now,
                    reason: error.unwrap_or_default(),
                    down_notified: false,
                    up_notified: false,
                })
                .await?;
        }
        (true, Some(id)) => {
            db::table("uptime_incidents")
                .filter(col("id").eq(id))
                .update(values! { ended_at: now })
                .await?;
        }
        _ => {}
    }

    send_pending(site, kind, &host).await
}

#[derive(FromRow)]
struct Pending {
    id: i64,
    reason: String,
    ended_at: Option<Timestamp>,
    down_notified: bool,
}

/// Sends the emails the domain's incidents still owe, and marks each one
/// sent only once every recipient's email is queued, so a queue outage
/// delays an alert instead of losing it. A recovery whose outage email
/// never went out is dropped rather than sent on its own.
async fn send_pending(site: &Site, kind: Kind, host: &str) -> laravel::Result<()> {
    let pending: Vec<Pending> = db::table("uptime_incidents")
        .select(["id", "reason", "ended_at", "down_notified"])
        .filter(col("site_id").eq(site.id))
        .filter(col("kind").eq(kind.as_str()))
        .filter(col("host").eq(host))
        .filter(
            (col("ended_at").is_null() & col("down_notified").eq(false))
                | (col("ended_at").is_not_null() & col("up_notified").eq(false)),
        )
        .get()
        .await?;

    for incident in pending {
        let incidents = db::table("uptime_incidents").filter(col("id").eq(incident.id));
        match (incident.ended_at, incident.down_notified) {
            (None, _) => {
                if notify(site, kind, Some(&incident.reason)).await? {
                    incidents.update(values! { down_notified: true }).await?;
                }
            }
            (Some(_), false) => {
                incidents
                    .update(values! { down_notified: true, up_notified: true })
                    .await?;
            }
            (Some(_), true) => {
                if notify(site, kind, None).await? {
                    incidents.update(values! { up_notified: true }).await?;
                }
            }
        }
    }

    Ok(())
}

/// Emails the team's owners and admins that the site went down (with a
/// reason) or came back (without one). False when an email couldn't be
/// queued, so the caller tries again on the next check.
async fn notify(site: &Site, kind: Kind, down: Option<&str>) -> laravel::Result<bool> {
    let Some(project) = Project::find(site.project_id).await? else {
        return Ok(true);
    };
    let Some(team) = Team::find(project.team_id).await? else {
        return Ok(true);
    };
    let managers: Vec<i64> = Membership::query()
        .filter(Membership::team_id.eq(team.id))
        .filter(Membership::role.is_in([Role::Owner, Role::Admin]))
        .get()
        .await?
        .into_iter()
        .map(|membership| membership.user_id)
        .collect();
    let users = User::query()
        .filter(User::id.is_in(&managers))
        .get()
        .await?;

    let domain = site.domain.clone().unwrap_or_default();
    let url = format!(
        "{}/teams/{}/projects/{}/sites/{}",
        laravel::config().app.url.trim_end_matches('/'),
        team.slug,
        project.slug,
        site.slug
    );

    let mut all_queued = true;
    for user in users {
        let to = mail::to(user.email.as_str());
        let sent = match down {
            Some(reason) => {
                to.queue(SiteDown {
                    site_name: site.name.clone(),
                    domain: domain.clone(),
                    checked: kind.label().to_string(),
                    reason: reason.to_string(),
                    url: url.clone(),
                })
                .await
            }
            None => {
                to.queue(SiteRecovered {
                    site_name: site.name.clone(),
                    domain: domain.clone(),
                    checked: kind.label().to_string(),
                    url: url.clone(),
                })
                .await
            }
        };
        if let Err(error) = sent {
            tracing::warn!(site = site.id, %error, "couldn't queue an uptime email");
            all_queued = false;
        }
    }

    Ok(all_queued)
}

/// Deletes checks older than 30 days.
pub async fn prune() -> laravel::Result<u64> {
    let cutoff = laravel::now().minus(KEEP_DAYS.days()).timestamp();
    db::table("uptime_checks")
        .filter(col("checked_at").lt(cutoff))
        .delete()
        .await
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
    pub incidents: Vec<Incident>,
}

#[derive(FromRow)]
struct Check {
    checked_at: Timestamp,
    up: bool,
    response_ms: Option<i32>,
}

/// The site's uptime for the page: each kind's latest state, uptime over
/// 24 hours, 7 days and 30 days, and the last 5 incidents.
pub async fn summary(site: &Site) -> laravel::Result<Summary> {
    let mut kinds = vec![Kind::Edge];
    if site.framework == Framework::Nextjs {
        kinds.push(Kind::Origin);
    }

    let host = site.domain.clone().unwrap_or_default().to_ascii_lowercase();
    let now = laravel::now().timestamp();
    let month_ago = laravel::now().minus(KEEP_DAYS.days()).timestamp();
    let mut checks = Vec::new();
    for kind in kinds {
        let rows: Vec<Check> = db::table("uptime_checks")
            .select(["checked_at", "up", "response_ms"])
            .filter(col("site_id").eq(site.id))
            .filter(col("kind").eq(kind.as_str()))
            .filter(col("host").eq(host.as_str()))
            .filter(col("checked_at").ge(month_ago))
            .order_by(col("checked_at").asc())
            .get()
            .await?;

        let since = |days: i64| now.as_second() - days * 24 * 3600;
        let share = |days: i64| {
            let from = since(days);
            let window: Vec<&Check> = rows
                .iter()
                .filter(|row| row.checked_at.as_second() >= from)
                .collect();
            (!window.is_empty()).then(|| {
                let up = window.iter().filter(|row| row.up).count();
                (up as f64 * 1000.0 / window.len() as f64).round() / 10.0
            })
        };
        let day: Vec<i64> = rows
            .iter()
            .filter(|row| row.checked_at.as_second() >= since(1))
            .filter_map(|row| row.response_ms.map(i64::from))
            .collect();
        let last = rows.last();

        checks.push(KindSummary {
            kind,
            up: last.map(|row| row.up),
            checked_at: last.map(|row| row.checked_at),
            day: share(1),
            week: share(7),
            month: share(KEEP_DAYS),
            response_ms: (!day.is_empty()).then(|| day.iter().sum::<i64>() / day.len() as i64),
        });
    }

    let incidents = db::table("uptime_incidents")
        .select(["kind", "started_at", "ended_at", "reason"])
        .filter(col("site_id").eq(site.id))
        .order_by(col("started_at").desc())
        .limit(5)
        .get()
        .await?;

    Ok(Summary { checks, incidents })
}
