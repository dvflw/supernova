//! Where each site is served from, and taking it down when it moves or goes.
//!
//! Every deploy records its Worker and domain, or its container and tunnel
//! route, in `site_hosts` before it creates them. A row whose site was
//! deleted, or that a later deploy replaced (a new domain, another
//! framework), is swept: its route goes, then the Worker or container when
//! nothing else uses it. Rows stay until that worked, so a failure is tried
//! again every five minutes and raises an alert after a few tries.

use std::collections::HashSet;

use laravel::db::{self, FromRow, col, values};
use laravel::time::Timestamp;

use crate::alerts::Firing;
use crate::models::{CloudAccount, Site, Zone};
use crate::runtime::RuntimeDriver;
use crate::support::exclusive;
use crate::workflows::SweepHosting;

/// Failed tries before the droplet's admins hear about it.
const ALERT_AFTER: i32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A static site's Worker, through a custom domain.
    Worker,
    /// A Next.js container, through the account's `OriginLink`: a
    /// Cloudflare Tunnel, or straight to this server. Static sites on this
    /// server too, which Caddy serves in a container's place.
    Tunnel,
    /// A hostname this server answers only to send visitors to the site's
    /// domain. (On Cloudflare that's a `Worker`.)
    Redirect,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Worker => "worker",
            Kind::Tunnel => "tunnel",
            Kind::Redirect => "redirect",
        }
    }
}

/// One place a site is served from.
pub struct Host<'a> {
    pub site_id: i64,
    pub kind: Kind,
    /// The Worker's name, or the link's ID.
    pub target: &'a str,
    pub hostname: &'a str,
    pub pull_request: Option<i32>,
    pub account_id: i64,
    /// The provider's ID for the zone.
    pub zone_id: &'a str,
}

#[derive(Clone, Debug, FromRow)]
struct Row {
    id: i64,
    site_id: i64,
    kind: String,
    target: String,
    hostname: String,
    pull_request: Option<i32>,
    cloudflare_account_id: i64,
    zone_id: String,
    retired_at: Option<Timestamp>,
}

/// The lock on a site's containers and routes: deploys, rollbacks and sweeps
/// run in different processes and must not change them at the same time.
pub fn site_lock(site_id: i64) -> String {
    format!("site-hosting:{site_id}")
}

/// The lock on a tunnel's routes, which Cloudflare only lets us replace as a
/// whole list.
pub fn tunnel_lock(tunnel_id: &str) -> String {
    format!("tunnel-routes:{tunnel_id}")
}

/// Notes a place before it's created, so it's never left behind unknown.
pub async fn record(host: &Host<'_>) -> laravel::Result<()> {
    db::table("site_hosts")
        .upsert(
            values! {
                site_id: host.site_id,
                kind: host.kind.as_str(),
                target: host.target,
                hostname: host.hostname.to_ascii_lowercase(),
                pull_request: host.pull_request,
                cloudflare_account_id: host.account_id,
                zone_id: host.zone_id,
                retired_at: None::<Timestamp>,
                attempts: 0,
                last_error: None::<String>,
            },
            ["site_id", "kind", "target", "hostname"],
            [
                "pull_request",
                "cloudflare_account_id",
                "zone_id",
                "retired_at",
                "attempts",
                "last_error",
            ],
        )
        .await?;
    Ok(())
}

/// Takes the site's own route off `host`'s hostname when it's served another
/// way (a site that changed framework): Cloudflare refuses the new route
/// while the old one is there. The old Worker or container stays until the
/// new release is live. Call it with the site's lock held.
pub async fn make_way(host: &Host<'_>) -> laravel::Result<()> {
    let rows: Vec<Row> = rows()
        .filter(col("site_id").eq(host.site_id))
        .filter(col("hostname").eq(host.hostname.to_ascii_lowercase()))
        .get()
        .await?;
    for row in rows {
        if row.kind != host.kind.as_str() || row.target != host.target {
            remove_route(&row).await?;
        }
    }
    Ok(())
}

/// Marks the site's other production places as replaced, now that `live`
/// serves it. Previews keep theirs.
pub async fn retire_others(live: &Host<'_>) -> laravel::Result<()> {
    db::table("site_hosts")
        .filter(col("site_id").eq(live.site_id))
        .filter(col("pull_request").is_null())
        .filter(col("retired_at").is_null())
        // Hostnames that redirect to the site have a list of their own.
        .filter(col("target").ne(crate::redirects::worker_name(live.site_id)))
        .filter(
            col("kind").ne(live.kind.as_str())
                | col("target").ne(live.target)
                | col("hostname").ne(live.hostname.to_ascii_lowercase()),
        )
        .update(values! { retired_at: laravel::now().timestamp() })
        .await?;
    Ok(())
}

/// Marks the hostnames of the site's redirect Worker as gone, except `keep`.
pub async fn retire_redirects(site_id: i64, script: &str, keep: &[&str]) -> laravel::Result<()> {
    db::table("site_hosts")
        .filter(col("site_id").eq(site_id))
        .filter(col("target").eq(script))
        .filter(col("retired_at").is_null())
        .filter(col("hostname").is_not_in(keep))
        .update(values! { retired_at: laravel::now().timestamp() })
        .await?;
    Ok(())
}

/// Whether the site itself (not a redirect) is served at `hostname`.
pub async fn serves(site_id: i64, hostname: &str) -> laravel::Result<bool> {
    db::table("site_hosts")
        .filter(col("site_id").eq(site_id))
        .filter(col("hostname").eq(hostname.to_ascii_lowercase()))
        .filter(col("pull_request").is_null())
        .filter(col("retired_at").is_null())
        .filter(col("target").ne(crate::redirects::worker_name(site_id)))
        .exists()
        .await
}

/// Marks everything that serves the site's production as gone, for a site
/// whose domain was removed.
pub async fn retire_all(site_id: i64) -> laravel::Result<()> {
    db::table("site_hosts")
        .filter(col("site_id").eq(site_id))
        .filter(col("pull_request").is_null())
        .filter(col("retired_at").is_null())
        .update(values! { retired_at: laravel::now().timestamp() })
        .await?;
    Ok(())
}

/// Forgets a preview that was taken down.
pub async fn forget_preview(site_id: i64, pull_request: i32) -> laravel::Result<()> {
    db::table("site_hosts")
        .filter(col("site_id").eq(site_id))
        .filter(col("pull_request").eq(pull_request))
        .delete()
        .await?;
    Ok(())
}

/// Starts a sweep if there's anything to take down. It runs in the background
/// because only the containers with the Docker socket can remove a release.
///
/// It never fails its caller, whose own work (a deploy, a delete) is done by
/// now: the schedule tries again within five minutes.
pub async fn sweep_soon() {
    let started = async {
        if !pending().await?.is_empty() {
            SweepHosting {}.start().await?;
        }
        Ok::<_, laravel::Error>(())
    };
    if let Err(error) = started.await {
        tracing::warn!(%error, "couldn't start taking old sites down");
    }
}

/// Takes down everything that's pending. One failure doesn't stop the rest.
pub async fn sweep() -> laravel::Result<()> {
    exclusive("hosting-sweep", async {
        for row in pending().await? {
            let done = exclusive(&site_lock(row.site_id), take_down(row.id)).await;
            if let Err(error) = done {
                tracing::warn!(hostname = %row.hostname, %error, "couldn't take a site down");
                db::table("site_hosts")
                    .filter(col("id").eq(row.id))
                    .update(values! {
                        attempts: col("attempts") + 1,
                        last_error: error.to_string(),
                    })
                    .await?;
            }
        }
        Ok(())
    })
    .await
}

fn rows() -> db::Builder {
    db::table("site_hosts").select([
        "id",
        "site_id",
        "kind",
        "target",
        "hostname",
        "pull_request",
        "cloudflare_account_id",
        "zone_id",
        "retired_at",
    ])
}

async fn pending() -> laravel::Result<Vec<Row>> {
    db::query!(
        "select h.id, h.site_id, h.kind, h.target, h.hostname, h.pull_request,
                h.cloudflare_account_id, h.zone_id, h.retired_at
           from site_hosts h left join sites s on s.id = h.site_id
          where s.id is null or h.retired_at is not null
          order by h.id"
    )
    .select_as()
    .await
}

async fn take_down(id: i64) -> laravel::Result<()> {
    // As it is now: a deploy may have put this place back in use meanwhile.
    let Some(row): Option<Row> = rows().filter(col("id").eq(id)).first().await? else {
        return Ok(());
    };
    let site = Site::find(row.site_id).await?;
    if site.is_some() && row.retired_at.is_none() {
        return Ok(());
    }

    remove_route(&row).await?;

    // What else the site still uses. A deleted site uses nothing.
    let in_use: Vec<Row> = match &site {
        Some(site) => {
            rows()
                .filter(col("site_id").eq(site.id))
                .filter(col("retired_at").is_null())
                .get()
                .await?
        }
        None => Vec::new(),
    };
    let still = |target: Option<&str>| {
        in_use.iter().any(|other| {
            other.kind == row.kind
                && other.pull_request.is_none()
                && target.is_none_or(|target| other.target == target)
        })
    };
    if row.kind == Kind::Tunnel.as_str() {
        let driver = laravel::resolve::<dyn RuntimeDriver>().await?;
        match row.pull_request {
            Some(number) => driver.remove_preview(row.site_id, number).await?,
            None if !still(None) => driver.remove_releases(row.site_id).await?,
            None => {}
        }
    } else if row.kind == Kind::Worker.as_str()
        && !still(Some(&row.target))
        && let Some(account) = CloudAccount::find(row.cloudflare_account_id).await?
        && let Some(host) = account.static_host()
    {
        host.remove(&row.target).await.map_err(failed)?;
    }

    db::table("site_hosts")
        .filter(col("id").eq(row.id))
        .delete()
        .await?;
    tracing::info!(site = row.site_id, hostname = %row.hostname, "took a site down");
    Ok(())
}

/// Stops the hostname from reaching the row's Worker or container, unless
/// another place took the hostname over.
async fn remove_route(row: &Row) -> laravel::Result<()> {
    let Some(account) = CloudAccount::find(row.cloudflare_account_id).await? else {
        // Disconnected: there's no token left to change anything with.
        tracing::warn!(
            hostname = %row.hostname,
            "its Cloudflare account was disconnected, so its route stays"
        );
        return Ok(());
    };
    if row.kind == Kind::Worker.as_str() {
        if let Some(host) = account.static_host() {
            host.detach_domain(&row.target, &row.hostname)
                .await
                .map_err(failed)?;
        }
    } else if account.provider.is_served_here() {
        // What else answers for the hostname by now: a redirect can become a
        // site's own domain, and the other way around.
        #[derive(FromRow)]
        struct Other {
            kind: String,
        }
        let others: Vec<Other> = db::query!(
            "select h.kind from site_hosts h join sites s on s.id = h.site_id
               join cloudflare_accounts a on a.id = h.cloudflare_account_id
              where a.provider in ('this_server', 'digital_ocean')
                and h.hostname = {row.hostname} and h.retired_at is null
                and h.id <> {row.id}"
        )
        .select_as()
        .await?;
        let redirect = Kind::Redirect.as_str();
        if row.kind == redirect && !others.iter().any(|other| other.kind == redirect) {
            let driver = laravel::resolve::<dyn RuntimeDriver>().await?;
            driver.redirect(&row.hostname, None).await?;
        }
        if others.is_empty() {
            account
                .origin_link()
                .remove_route(&row.target, &row.zone_id, &row.hostname)
                .await
                .map_err(failed)?;
        }
    } else {
        // Another site on the same tunnel may serve this hostname by now.
        let taken = db::query!(
            "select h.id from site_hosts h join sites s on s.id = h.site_id
              where h.kind = 'tunnel' and h.target = {row.target}
                and h.hostname = {row.hostname} and h.retired_at is null
                and h.id <> {row.id}"
        )
        .select()
        .await?;
        if !taken.is_empty() {
            return Ok(());
        }
        exclusive(&tunnel_lock(&row.target), async {
            account
                .origin_link()
                .remove_route(&row.target, &row.zone_id, &row.hostname)
                .await
                .map_err(failed)
        })
        .await?;
    }
    if let Some(zone) = Zone::query()
        .filter(Zone::external_id.eq(&row.zone_id))
        .first()
        .await?
    {
        crate::dns_drift::refresh(&zone, &account, &[&row.hostname]).await;
    }
    Ok(())
}

fn failed(error: impl std::fmt::Display) -> laravel::Error {
    laravel::Error::msg(error.to_string())
}

/// An alert for the droplet's admins when something that should be offline
/// isn't.
pub async fn firing() -> laravel::Result<Option<Firing>> {
    #[derive(FromRow)]
    struct Stuck {
        hostname: String,
        last_error: Option<String>,
    }
    let stuck: Vec<Stuck> = db::table("site_hosts")
        .select(["hostname", "last_error"])
        .filter(col("attempts").ge(ALERT_AFTER))
        .order_by(col("id").asc())
        .get()
        .await?;
    let Some(first) = stuck.first() else {
        return Ok(None);
    };
    let names: Vec<&str> = stuck
        .iter()
        .map(|stuck| stuck.hostname.as_str())
        .collect::<HashSet<_>>()
        .into_iter()
        .take(5)
        .collect();
    Ok(Some(Firing {
        key: "host:hosting".into(),
        site_id: None,
        kind: "hosting",
        title: "A removed site may still be online".into(),
        summary: format!(
            "Supernova couldn't take {} down and keeps trying. {}",
            names.join(", "),
            first.last_error.as_deref().unwrap_or_default()
        ),
        value: stuck.len() as f64,
    }))
}
