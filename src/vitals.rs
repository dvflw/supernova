//! What visitors' own browsers report: page views and the Core Web Vitals
//! (how fast a page shows, answers and settles), from Cloudflare Web
//! Analytics. The scheduler copies each day's numbers into `site_vitals`
//! every hour, because Cloudflare doesn't keep them for good. Percentiles
//! can't be averaged, so a period's own numbers are asked live.

use std::collections::{BTreeMap, HashMap};

use laravel::cache;
use laravel::db::{self, FromRow, col, values};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::Serialize;

use crate::cloud::{DailyVisitors, VisitorReport, VisitorSwitch, Visitors};
use crate::models::{CloudAccount, Site, Zone};
use crate::traffic::{self, BACKFILL_DAYS, DAY, Deploy, HOUR, KEEP_DAYS, Range, at, rfc3339};

/// Each sync fetches these days again, as late reports still come in.
const RESYNC_DAYS: i64 = 2;

/// Keeps a month of days per host well under the 10,000 rows Cloudflare
/// answers with at most.
const HOSTS_PER_QUERY: usize = 100;

/// The chart goes back at least this far: a day is its smallest step.
const CHART_DAYS: i64 = 7;

/// Copies the newest days of every site with a domain on a provider that
/// hears from browsers. One account's failure doesn't stop the others.
pub async fn sync_all() -> laravel::Result<()> {
    let sites = Site::query()
        .filter(Site::zone_id.is_not_null())
        .filter(Site::domain.is_not_null())
        .get()
        .await?;
    let accounts: HashMap<i64, i64> = Zone::query()
        .get()
        .await?
        .into_iter()
        .map(|zone| (zone.id, zone.account_id))
        .collect();
    let mut by_account: BTreeMap<i64, Vec<Site>> = BTreeMap::new();
    for site in sites {
        if let Some(account) = site.zone_id.and_then(|zone| accounts.get(&zone)) {
            by_account.entry(*account).or_default().push(site);
        }
    }

    for (account_id, sites) in by_account {
        let Some(account) = CloudAccount::find(account_id).await? else {
            continue;
        };
        let Some(visitors) = account.visitors() else {
            continue;
        };
        if let Err(error) = sync_sites(&visitors, &sites).await {
            tracing::warn!(account = %account.name, %error, "couldn't sync Web Vitals");
        }
    }
    Ok(())
}

async fn sync_sites(visitors: &Visitors, sites: &[Site]) -> laravel::Result<()> {
    let ids: Vec<i64> = sites.iter().map(|site| site.id).collect();
    let synced: HashMap<i64, Option<Timestamp>> = db::table("sites")
        .select(["id", "vitals_synced_at"])
        .filter(col("id").is_in(&ids))
        .get::<Synced>()
        .await?
        .into_iter()
        .map(|row| (row.id, row.vitals_synced_at))
        .collect();
    let now = laravel::now().timestamp();
    let today = floor_day(now.as_second());
    let oldest = today - BACKFILL_DAYS * DAY;

    // Two sites may share a domain; each gets the domain's numbers. A long
    // query gives coarser estimates, so each host is only asked about the
    // days it still needs.
    let mut hosts: HashMap<String, Vec<i64>> = HashMap::new();
    let mut needs: HashMap<String, i64> = HashMap::new();
    for site in sites {
        let host = site
            .domain
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let from = match synced.get(&site.id).copied().flatten() {
            Some(synced) => {
                (floor_day(synced.as_second()) - RESYNC_DAYS * DAY).clamp(oldest, today)
            }
            None => oldest,
        };
        let need = needs.entry(host.clone()).or_insert(from);
        *need = from.min(*need);
        hosts.entry(host).or_default().push(site.id);
    }
    let mut queries: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    for (host, from) in needs {
        queries.entry(from).or_default().push(host);
    }

    let mut batches: Vec<(i64, Vec<String>)> = Vec::new();
    for (from, names) in queries {
        for names in names.chunks(HOSTS_PER_QUERY) {
            batches.push((from, names.to_vec()));
        }
    }
    for (from, names) in batches {
        let rows = visitors
            .daily(&names, &rfc3339(from)?, &rfc3339(now.as_second())?)
            .await
            .map_err(|error| laravel::Error::msg(error.to_string()))?;
        store(&hosts, &rows).await?;
        let done: Vec<i64> = names
            .iter()
            .flat_map(|name| &hosts[name])
            .copied()
            .collect();
        db::table("sites")
            .filter(col("id").is_in(&done))
            .update(values! { vitals_synced_at: now })
            .await?;
    }
    Ok(())
}

#[derive(FromRow)]
struct Synced {
    id: i64,
    vitals_synced_at: Option<Timestamp>,
}

async fn store(hosts: &HashMap<String, Vec<i64>>, rows: &[DailyVisitors]) -> laravel::Result<()> {
    let mut batch = Vec::new();
    for row in rows {
        let (Some(site_ids), Ok(day)) = (
            hosts.get(&row.host),
            format!("{}T00:00:00Z", row.day).parse::<Timestamp>(),
        ) else {
            continue;
        };
        for site_id in site_ids {
            batch.push(values! {
                site_id: *site_id,
                host: row.host.as_str(),
                day: day,
                views: row.views,
                visits: row.visits,
                samples: row.vitals.samples,
                lcp_ms: row.vitals.lcp_ms,
                inp_ms: row.vitals.inp_ms,
                cls: row.vitals.cls,
            });
        }
    }
    if batch.is_empty() {
        return Ok(());
    }
    db::table("site_vitals")
        .upsert(
            batch,
            ["site_id", "host", "day"],
            ["views", "visits", "samples", "lcp_ms", "inp_ms", "cls"],
        )
        .await?;
    Ok(())
}

/// Deletes days older than 13 months.
pub async fn prune() -> laravel::Result<u64> {
    let cutoff = laravel::now().minus(KEEP_DAYS.days()).timestamp();
    db::table("site_vitals")
        .filter(col("day").lt(cutoff))
        .delete()
        .await
}

/// One day of the chart. Days nobody reported on are left out.
#[derive(Clone, Debug, PartialEq, Serialize, FromRow)]
pub struct Day {
    pub day: Timestamp,
    pub samples: i64,
    pub lcp_ms: Option<i32>,
    pub inp_ms: Option<i32>,
    pub cls: Option<f64>,
}

/// What the site page shows for a period.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Summary {
    pub range: Range,
    /// The whole period, at most 30 days of it. `None` when the provider
    /// didn't answer.
    pub report: Option<VisitorReport>,
    /// Whether browsers are asked to report at all.
    pub switch: VisitorSwitch,
    /// From `from` up to today, oldest first.
    pub days: Vec<Day>,
    pub from: Timestamp,
    /// Production releases that went live meanwhile, oldest first.
    pub deploys: Vec<Deploy>,
}

/// The site's Web Vitals over `range`. `None` when its domain isn't with a
/// provider that hears from browsers.
pub async fn summary(site: &Site, range: Range) -> laravel::Result<Option<Summary>> {
    let Some(domain) = site.domain.as_deref().map(str::to_ascii_lowercase) else {
        return Ok(None);
    };
    let Some((zone, visitors)) = provider(site).await? else {
        return Ok(None);
    };

    let now = laravel::now().timestamp().as_second();
    let days = (range.hours() / 24).max(CHART_DAYS);
    let from = at(floor_day(now) - (days - 1) * DAY)?;
    let stored = db::table("site_vitals")
        .select(["day", "samples", "lcp_ms", "inp_ms", "cls"])
        .filter(col("site_id").eq(site.id))
        .filter(col("host").eq(domain.as_str()))
        .filter(col("day").ge(from))
        .filter(col("samples").gt(0_i64))
        .order_by(col("day").asc())
        .get();

    let (report, switch, stored, deploys) = futures_util::join!(
        report(&visitors, site.id, &domain, range, now),
        switch(&visitors, &zone),
        stored,
        traffic::deploys(site.id, from),
    );
    let report = report
        .inspect_err(|error| tracing::warn!(site = site.id, %error, "couldn't load Web Vitals"))
        .ok();
    Ok(Some(Summary {
        range,
        report,
        switch: switch?,
        days: stored?,
        from,
        deploys: deploys?,
    }))
}

/// The site's visitors and Web Vitals between two times, in seconds, kept for
/// ten minutes. A percentile covers at most 30 days, so of a longer period
/// it's the last 30. `None` when nobody counts them, or nobody answers.
pub async fn between(site: &Site, from: i64, to: i64) -> laravel::Result<Option<VisitorReport>> {
    let Some(domain) = site.domain.as_deref().map(str::to_ascii_lowercase) else {
        return Ok(None);
    };
    let Some((_, visitors)) = provider(site).await? else {
        return Ok(None);
    };
    let to = to.min(laravel::now().timestamp().as_second() / 600 * 600);
    let from = from.max(to - 30 * DAY + 60);
    if from >= to {
        return Ok(None);
    }
    let key = format!("vitals:between:{}:{domain}:{from}:{to}", site.id);
    let report = cache::remember(&key, 10.minutes(), async || {
        visitors
            .report(&domain, &rfc3339(from)?, &rfc3339(to)?)
            .await
            .map_err(|error| laravel::Error::msg(error.to_string()))
    })
    .await;
    Ok(report
        .inspect_err(|error| tracing::warn!(site = site.id, %error, "couldn't load Web Vitals"))
        .ok()
        .filter(|report| report.views > 0))
}

async fn report(
    visitors: &Visitors,
    site_id: i64,
    domain: &str,
    range: Range,
    now: i64,
) -> laravel::Result<VisitorReport> {
    let key = format!("vitals:report:{site_id}:{domain}:{range:?}");
    cache::remember(&key, 10.minutes(), async move || {
        // As for the top pages: a minute short of 30 days.
        let span = (range.hours() * HOUR).min(30 * DAY - 60);
        visitors
            .report(domain, &rfc3339(now - span)?, &rfc3339(now)?)
            .await
            .map_err(|error| laravel::Error::msg(error.to_string()))
    })
    .await
}

fn switch_key(zone: &Zone) -> String {
    format!("vitals:switch:{}", zone.id)
}

async fn switch(visitors: &Visitors, zone: &Zone) -> laravel::Result<VisitorSwitch> {
    let key = switch_key(zone);
    if let Some(known) = cache::get::<VisitorSwitch>(&key).await? {
        return Ok(known);
    }
    let found = visitors.switch(&zone.external_id).await;
    // Not worth remembering that a token couldn't look: it may be replaced.
    if found != VisitorSwitch::Unknown {
        cache::put(&key, &found, 10.minutes()).await?;
    }
    Ok(found)
}

/// Turns reporting on or off for every site on the site's zone. Fails with
/// words for the person who asked.
pub async fn set_switch(site: &Site, on: bool) -> laravel::Result<Result<Zone, String>> {
    let Some((zone, visitors)) = provider(site).await? else {
        return Ok(Err(
            "Web Vitals need the site's domain on a connected Cloudflare zone.".into(),
        ));
    };
    if let Err(error) = visitors.set_switch(&zone.external_id, on).await {
        return Ok(Err(if error.is_forbidden() {
            "The Cloudflare token needs Account Settings: Edit. Add it in Cloudflare, then try again."
                .into()
        } else {
            error.to_string()
        }));
    }
    cache::forget(&switch_key(&zone)).await?;
    Ok(Ok(zone))
}

async fn provider(site: &Site) -> laravel::Result<Option<(Zone, Visitors)>> {
    let Some(zone_id) = site.zone_id else {
        return Ok(None);
    };
    let Some(zone) = Zone::find(zone_id).await? else {
        return Ok(None);
    };
    let Some(account) = CloudAccount::find(zone.account_id).await? else {
        return Ok(None);
    };
    Ok(account.visitors().map(|visitors| (zone, visitors)))
}

fn floor_day(second: i64) -> i64 {
    second - second.rem_euclid(DAY)
}
