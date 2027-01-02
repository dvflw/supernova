//! Site traffic: hourly roll-ups copied from Cloudflare's GraphQL Analytics
//! API into `site_traffic`, because Cloudflare keeps only 31 days. The
//! scheduler syncs every hour and prunes rows older than 13 months daily.

use std::collections::{BTreeMap, HashMap};

use laravel::cache;
use laravel::db::{self, FromRow, col, values};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::cloud::{HourlyTraffic, TopTraffic};
use crate::models::{CloudAccount, Site, Zone};

pub(crate) const HOUR: i64 = 3600;
pub(crate) const DAY: i64 = 24 * HOUR;

/// How far back a site's first sync reaches. Cloudflare keeps 31 days and
/// answers at most 30 per query; a day's margin keeps clear of both edges.
pub const BACKFILL_DAYS: i64 = 29;

/// Each sync fetches again the hours before the last one, because
/// Cloudflare's numbers for an hour keep growing for a while after it ends.
const RESYNC_HOURS: i64 = 3;

/// How long the roll-ups are kept.
pub const KEEP_DAYS: i64 = 395;

/// Syncs every zone that serves a site's production domain. One zone's
/// failure doesn't stop the others.
pub async fn sync_all() -> laravel::Result<()> {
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

    for (zone_id, sites) in by_zone {
        let Some(zone) = Zone::find(zone_id).await? else {
            continue;
        };
        if let Err(error) = sync_zone(&zone, &sites).await {
            tracing::warn!(zone = %zone.name, %error, "couldn't sync site traffic");
        }
    }

    Ok(())
}

/// Copies the zone's traffic for `sites` (which it serves) into
/// `site_traffic`, from the earliest hour any of them still needs up to now.
/// Returns the rows written.
pub async fn sync_zone(zone: &Zone, sites: &[Site]) -> laravel::Result<usize> {
    let Some(account) = CloudAccount::find(zone.account_id).await? else {
        return Ok(0);
    };
    if !account.edge().counts_traffic() {
        return Ok(0);
    }

    // Two sites may share a domain; each gets the domain's traffic.
    let mut hosts: HashMap<String, Vec<i64>> = HashMap::new();
    let now = laravel::now().timestamp().as_second();
    let oldest = floor_hour(now - BACKFILL_DAYS * DAY);
    let mut start = floor_hour(now);
    for site in sites {
        let Some(domain) = &site.domain else { continue };
        hosts
            .entry(domain.to_ascii_lowercase())
            .or_default()
            .push(site.id);
        let from = match synced_at(site.id).await? {
            Some(synced) => floor_hour(synced.as_second()) - RESYNC_HOURS * HOUR,
            None => oldest,
        };
        start = start.min(from.max(oldest));
    }
    if hosts.is_empty() {
        return Ok(0);
    }

    let names: Vec<String> = hosts.keys().cloned().collect();
    let edge = account.edge();
    let mut written = 0;

    // A day per query keeps each answer well under the 10,000-row limit.
    let mut from = start;
    while from < now {
        let to = (from + DAY).min(now);
        let rows = edge
            .hourly_traffic(&zone.external_id, &names, &rfc3339(from)?, &rfc3339(to)?)
            .await
            .map_err(|error| laravel::Error::msg(error.to_string()))?;
        written += store(&hosts, &rows).await?;
        from = to;
    }

    let synced = at(now)?;
    let ids: Vec<i64> = hosts.values().flatten().copied().collect();
    db::table("sites")
        .filter(col("id").is_in(&ids))
        .update(values! { traffic_synced_at: synced })
        .await?;

    Ok(written)
}

/// Forgets how far a site's traffic and Web Vitals were synced, so the next sync fetches the
/// last 30 days for its new domain. The old domain's rows stay, but the page
/// only shows the current domain's.
pub async fn reset(site_id: i64) -> laravel::Result<()> {
    db::table("sites")
        .filter(col("id").eq(site_id))
        .update(values! {
            traffic_synced_at: Option::<Timestamp>::None,
            vitals_synced_at: Option::<Timestamp>::None,
        })
        .await?;
    Ok(())
}

/// Deletes roll-ups older than 13 months.
pub async fn prune() -> laravel::Result<u64> {
    let cutoff = laravel::now().minus(KEEP_DAYS.days()).timestamp();
    db::table("site_traffic")
        .filter(col("hour").lt(cutoff))
        .delete()
        .await
}

async fn synced_at(site_id: i64) -> laravel::Result<Option<Timestamp>> {
    let value: Option<Option<Timestamp>> = db::table("sites")
        .filter(col("id").eq(site_id))
        .value("traffic_synced_at")
        .await?;
    Ok(value.flatten())
}

async fn store(
    hosts: &HashMap<String, Vec<i64>>,
    rows: &[HourlyTraffic],
) -> laravel::Result<usize> {
    let mut batch = Vec::new();
    for row in rows {
        let host = row.host.to_ascii_lowercase();
        let Some(site_ids) = hosts.get(&host) else {
            continue;
        };
        let Ok(hour) = row.hour.parse::<Timestamp>() else {
            continue;
        };
        for site_id in site_ids {
            batch.push(values! {
                site_id: *site_id,
                host: host.clone(),
                hour: hour,
            requests: row.requests,
            visits: row.visits,
            bytes: row.bytes,
            cached: row.cached,
            errors_4xx: row.errors_4xx,
                errors_5xx: row.errors_5xx,
            });
        }
    }
    if batch.is_empty() {
        return Ok(0);
    }

    let count = batch.len();
    db::table("site_traffic")
        .upsert(
            batch,
            ["site_id", "host", "hour"],
            [
                "requests",
                "visits",
                "bytes",
                "cached",
                "errors_4xx",
                "errors_5xx",
            ],
        )
        .await?;
    Ok(count)
}

/// The period the site page shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum)]
pub enum Range {
    #[default]
    #[serde(rename = "24h")]
    Day,
    #[serde(rename = "7d")]
    Week,
    #[serde(rename = "30d")]
    Month,
    #[serde(rename = "90d")]
    Quarter,
    #[serde(rename = "1y")]
    Year,
}

impl Range {
    pub(crate) fn hours(self) -> i64 {
        match self {
            Range::Day => 24,
            Range::Week => 7 * 24,
            Range::Month => 30 * 24,
            Range::Quarter => 90 * 24,
            // 52 whole weeks.
            Range::Year => 364 * 24,
        }
    }

    /// The length of one point on the chart.
    fn bucket(self) -> i64 {
        match self {
            Range::Day | Range::Week => HOUR,
            Range::Month | Range::Quarter => DAY,
            Range::Year => 7 * DAY,
        }
    }
}

#[derive(FromRow)]
struct Row {
    hour: Timestamp,
    requests: i64,
    visits: i64,
    bytes: i64,
    cached: i64,
    errors_4xx: i64,
    errors_5xx: i64,
}

/// One point of the traffic chart.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Point {
    /// The start of the period, RFC 3339 in UTC.
    pub at: String,
    pub requests: i64,
    pub visits: i64,
    pub bytes: i64,
    pub cached: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, FromRow)]
pub struct Totals {
    pub requests: i64,
    pub visits: i64,
    pub bytes: i64,
    pub cached: i64,
    pub errors_4xx: i64,
    pub errors_5xx: i64,
}

/// A release, to line changes in traffic up with.
#[derive(Clone, Debug, PartialEq, Serialize, FromRow)]
pub struct Deploy {
    pub id: i64,
    pub at: Timestamp,
    /// The first line of its commit message.
    pub message: Option<String>,
}

/// What the site page shows for a period.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Summary {
    pub range: Range,
    pub points: Vec<Point>,
    pub totals: Totals,
    /// The same length of time just before, up to the same moment. `None`
    /// when the records don't go back that far.
    pub previous: Option<Totals>,
    /// Production releases that went live meanwhile, oldest first.
    pub deploys: Vec<Deploy>,
    /// When the numbers were last copied from Cloudflare.
    pub synced_at: Option<Timestamp>,
}

/// The traffic of the site's current domain over `range`, ending with the
/// current hour (or day), with empty periods filled in as zeros.
pub async fn summary(site_id: i64, domain: &str, range: Range) -> laravel::Result<Summary> {
    let now = laravel::now().timestamp().as_second();
    let bucket = range.bucket();
    let last = now - now.rem_euclid(bucket);
    let first = last - (range.hours() * HOUR / bucket - 1) * bucket;

    let rows: Vec<Row> = db::table("site_traffic")
        .select([
            "hour",
            "requests",
            "visits",
            "bytes",
            "cached",
            "errors_4xx",
            "errors_5xx",
        ])
        .filter(col("site_id").eq(site_id))
        .filter(col("host").eq(domain.to_ascii_lowercase()))
        .filter(col("hour").ge(at(first)?))
        .order_by(col("hour").asc())
        .get()
        .await?;

    let mut points: BTreeMap<i64, Point> = BTreeMap::new();
    let mut at = first;
    while at <= last {
        points.insert(
            at,
            Point {
                at: rfc3339(at)?,
                ..Default::default()
            },
        );
        at += bucket;
    }

    let mut totals = Totals::default();
    for row in rows {
        let second = row.hour.as_second();
        if let Some(point) = points.get_mut(&(second - second.rem_euclid(bucket))) {
            point.requests += row.requests;
            point.visits += row.visits;
            point.bytes += row.bytes;
            point.cached += row.cached;
        }
        totals.requests += row.requests;
        totals.visits += row.visits;
        totals.bytes += row.bytes;
        totals.cached += row.cached;
        totals.errors_4xx += row.errors_4xx;
        totals.errors_5xx += row.errors_5xx;
    }

    let previous = previous(site_id, domain, first, now).await?;
    let deploys = deploys(site_id, self::at(first)?).await?;

    Ok(Summary {
        range,
        previous,
        deploys,
        points: points.into_values().collect(),
        totals,
        synced_at: synced_at(site_id).await?,
    })
}

/// The site's traffic between two times, in seconds. `None` when nothing was
/// counted.
pub async fn between(site: &Site, from: i64, to: i64) -> laravel::Result<Option<Totals>> {
    let Some(host) = site.domain.as_deref().map(str::to_ascii_lowercase) else {
        return Ok(None);
    };
    let (from, to) = (at(from)?, at(to)?);
    db::query!(
        "select sum(requests)::bigint as requests, sum(visits)::bigint as visits,
                sum(bytes)::bigint as bytes, sum(cached)::bigint as cached,
                sum(errors_4xx)::bigint as errors_4xx, sum(errors_5xx)::bigint as errors_5xx
           from site_traffic
          where site_id = {site.id} and host = {host} and hour >= {from} and hour < {to}
         having count(*) > 0"
    )
    .select_as()
    .await
    .map(|rows: Vec<Totals>| rows.into_iter().next())
}

/// The production releases that went live since `from`, oldest first.
pub(crate) async fn deploys(site_id: i64, from: Timestamp) -> laravel::Result<Vec<Deploy>> {
    db::query!(
        "select id, finished_at as at, split_part(commit_message, chr(10), 1) as message
           from deployments
          where site_id = {site_id} and pull_request is null and status = 'ready'
            and finished_at >= {from}
          order by finished_at"
    )
    .select_as()
    .await
}

/// The totals of the period as long as `first..now` that ends at `first`.
async fn previous(
    site_id: i64,
    domain: &str,
    first: i64,
    now: i64,
) -> laravel::Result<Option<Totals>> {
    let host = domain.to_ascii_lowercase();
    let from = floor_hour(first - (now - first));
    let oldest: Option<Timestamp> = db::table("site_traffic")
        .filter(col("site_id").eq(site_id))
        .filter(col("host").eq(host.as_str()))
        .min("hour")
        .await?;
    // A quiet first day is fine; months without records aren't zero.
    if oldest.is_none_or(|oldest| oldest.as_second() > from + DAY) {
        return Ok(None);
    }
    let (from, until) = (at(from)?, at(first)?);
    let rows: Vec<Totals> = db::query!(
        "select coalesce(sum(requests), 0)::bigint as requests,
                coalesce(sum(visits), 0)::bigint as visits,
                coalesce(sum(bytes), 0)::bigint as bytes,
                coalesce(sum(cached), 0)::bigint as cached,
                coalesce(sum(errors_4xx), 0)::bigint as errors_4xx,
                coalesce(sum(errors_5xx), 0)::bigint as errors_5xx
           from site_traffic
          where site_id = {site_id} and host = {host} and hour >= {from} and hour < {until}"
    )
    .select_as()
    .await?;
    Ok(rows.into_iter().next())
}

/// The site's top paths, countries and referrers over `range`, asked of
/// Cloudflare live and cached for ten minutes. `None` when the site has no
/// domain on a connected zone. Cloudflare looks back 30 days at most, so a
/// longer range gets those.
pub async fn top(site: &Site, range: Range) -> laravel::Result<Option<TopTraffic>> {
    let (Some(domain), Some(zone_id)) = (site.domain.clone(), site.zone_id) else {
        return Ok(None);
    };
    let Some(zone) = Zone::find(zone_id).await? else {
        return Ok(None);
    };
    let Some(account) = CloudAccount::find(zone.account_id).await? else {
        return Ok(None);
    };
    if !account.edge().counts_traffic() {
        return Ok(None);
    }

    let key = format!("traffic:top:{}:{domain}:{range:?}", site.id);
    let top = cache::remember(&key, 10.minutes(), async move || {
        let now = laravel::now().timestamp().as_second();
        // A minute short of 30 days stays inside Cloudflare's query limit.
        let span = (range.hours() * HOUR).min(30 * DAY - 60);
        account
            .edge()
            .top_traffic(
                &zone.external_id,
                &domain,
                &rfc3339(now - span)?,
                &rfc3339(now)?,
            )
            .await
            .map_err(|error| laravel::Error::msg(error.to_string()))
    })
    .await?;

    Ok(Some(top))
}

fn floor_hour(second: i64) -> i64 {
    second - second.rem_euclid(HOUR)
}

pub(crate) fn at(second: i64) -> laravel::Result<Timestamp> {
    Timestamp::from_second(second).map_err(|error| laravel::Error::msg(error.to_string()))
}

pub(crate) fn rfc3339(second: i64) -> laravel::Result<String> {
    Ok(at(second)?.to_string())
}
