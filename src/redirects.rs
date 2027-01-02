//! Hostnames that send visitors to a site's domain, such as `acme.com` to
//! `www.acme.com`, or a domain the client used before.
//!
//! They're served by a Worker of their own with nothing but a `_redirects`
//! rule, so they work the same for static and Next.js sites, never touch the
//! zone's own rules, and cost nothing: Cloudflare doesn't bill or limit
//! requests for static assets. On a domain this server answers for itself,
//! Caddy sends the visitors on.

use std::collections::HashMap;

use laravel::db::{self, FromRow, col, values};
use laravel::time::Timestamp;

use crate::hosting::{self, Host, Kind};
use crate::models::{CloudAccount, Project, Site, Team, Zone};
use crate::runtime::{self, RuntimeDriver};
use crate::static_host::{self, StaticHost};
use crate::support::exclusive;

#[derive(Clone, Debug, serde::Serialize, FromRow)]
pub struct Redirect {
    #[serde(skip)]
    pub id: i64,
    pub hostname: String,
    /// The domain it sends visitors to by now.
    pub target: Option<String>,
    pub error: Option<String>,
}

/// The Worker that answers for a site's redirected hostnames.
pub fn worker_name(site_id: i64) -> String {
    format!("sn-{site_id}-redirects")
}

pub async fn of(site_id: i64) -> laravel::Result<Vec<Redirect>> {
    db::table("site_redirects")
        .select(["id", "hostname", "target", "error"])
        .filter(col("site_id").eq(site_id))
        .order_by(col("hostname").asc())
        .get()
        .await
}

/// Why `hostname` can't redirect to the site, or `None` when it can.
pub async fn refusal(team: &Team, site: &Site, hostname: &str) -> laravel::Result<Option<String>> {
    if site.hosted_elsewhere {
        return Ok(Some(
            "This site is hosted elsewhere, so its redirects are set there.".into(),
        ));
    }
    let Some(domain) = &site.domain else {
        return Ok(Some("Give the site a domain first.".into()));
    };
    if domain == hostname {
        return Ok(Some("That's the site's own domain.".into()));
    }
    if Site::query()
        .filter(Site::domain.eq(hostname))
        .exists()
        .await?
    {
        return Ok(Some("Another site is served there.".into()));
    }
    if db::table("site_redirects")
        .filter(col("hostname").eq(hostname))
        .exists()
        .await?
    {
        return Ok(Some("That hostname already redirects to a site.".into()));
    }
    let zones = Zone::for_team(team).await?;
    let Some(zone) = Zone::best_match(&zones, hostname) else {
        return Ok(Some(
            "None of the team's domains covers that hostname.".into(),
        ));
    };
    if runtime::dashboard_host(&laravel::config().app.url).as_deref() == Some(hostname)
        && CloudAccount::find_or_fail(zone.account_id)
            .await?
            .provider
            .is_served_here()
    {
        return Ok(Some("That's Supernova's own address.".into()));
    }
    Ok(None)
}

pub async fn add(site_id: i64, hostname: &str) -> laravel::Result<()> {
    let now = laravel::now().timestamp();
    db::table("site_redirects")
        .insert(values! { site_id: site_id, hostname: hostname, created_at: now, updated_at: now })
        .await?;
    Ok(())
}

/// Returns whether the site had it. `sync` then takes it offline.
pub async fn remove(site_id: i64, hostname: &str) -> laravel::Result<bool> {
    Ok(db::table("site_redirects")
        .filter(col("site_id").eq(site_id))
        .filter(col("hostname").eq(hostname))
        .delete()
        .await?
        > 0)
}

/// Forgets where the site's hostnames point, so the next `sync` sets them up
/// again. For a site whose domain was removed.
pub async fn reset(site_id: i64) -> laravel::Result<()> {
    db::table("site_redirects")
        .filter(col("site_id").eq(site_id))
        .update(values! { target: None::<String> })
        .await?;
    Ok(())
}

/// Makes Cloudflare match the site's list: new hostnames start redirecting,
/// all of them follow the site's domain, and removed ones go. Before the
/// site's first deploy there's nothing to send visitors to, so it waits.
/// A hostname Cloudflare refuses keeps the reason, for the site's page.
pub async fn sync(site_id: i64) -> laravel::Result<()> {
    exclusive(&hosting::site_lock(site_id), Box::pin(sync_locked(site_id))).await?;
    hosting::sweep_soon().await;
    Ok(())
}

async fn sync_locked(site_id: i64) -> laravel::Result<()> {
    let Some(site) = Site::find(site_id).await? else {
        return Ok(());
    };
    let script = worker_name(site_id);
    let redirects = of(site_id).await?;
    let live = match &site.domain {
        Some(domain) => hosting::serves(site_id, domain).await?,
        None => false,
    };
    let mut keep: Vec<&str> = redirects.iter().map(|r| r.hostname.as_str()).collect();
    if !live {
        // A redirect that became the site's domain keeps answering until the
        // next deploy takes it over.
        keep.extend(site.domain.as_deref());
    }
    hosting::retire_redirects(site_id, &script, &keep).await?;

    let Some(domain) = site.domain.clone() else {
        return Ok(());
    };
    let due: Vec<Redirect> = redirects
        .iter()
        .filter(|r| r.target.as_deref() != Some(&domain))
        .cloned()
        .collect();
    if due.is_empty() || !live {
        return Ok(());
    }

    let project = Project::find_or_fail(site.project_id).await?;
    let team = Team::find_or_fail(project.team_id).await?;
    let zones = Zone::for_team(&team).await?;
    // A Worker answers only for zones in its own account.
    let mut by_account: HashMap<i64, Vec<(Redirect, Zone)>> = HashMap::new();
    for redirect in due {
        match Zone::best_match(&zones, &redirect.hostname) {
            Some(zone) => by_account
                .entry(zone.account_id)
                .or_default()
                .push((redirect, zone.clone())),
            None => {
                note(
                    redirect.id,
                    None,
                    Some("None of the team's domains covers it any more."),
                )
                .await?;
            }
        }
    }

    for (account_id, redirects) in by_account {
        let account = CloudAccount::find_or_fail(account_id).await?;
        let Some(host) = account.static_host() else {
            for (redirect, zone) in &redirects {
                match answer_here(site_id, redirect, &account, zone, &domain).await {
                    Ok(()) => note(redirect.id, Some(&domain), None).await?,
                    Err(error) => note(redirect.id, None, Some(&error.to_string())).await?,
                }
            }
            continue;
        };
        // On the ledger before it exists, so it's never left behind.
        for (redirect, zone) in &redirects {
            hosting::record(&place(&script, site_id, redirect, &account, zone)).await?;
        }
        if let Err(error) = publish(&host, &script, &domain).await {
            let error = error.to_string();
            for (redirect, _) in &redirects {
                note(redirect.id, None, Some(&error)).await?;
            }
            continue;
        }
        for (redirect, zone) in &redirects {
            let place = place(&script, site_id, redirect, &account, zone);
            // It may have been the site's own domain until now.
            hosting::make_way(&place).await?;
            match host
                .attach_domain(&script, &zone.external_id, &redirect.hostname)
                .await
            {
                Ok(()) => {
                    note(redirect.id, Some(&domain), None).await?;
                    crate::dns_drift::refresh(zone, &account, &[&redirect.hostname]).await;
                }
                Err(error) => note(redirect.id, None, Some(&error.to_string())).await?,
            }
        }
    }
    Ok(())
}

/// Has Caddy answer for the hostname and send its visitors on.
async fn answer_here(
    site_id: i64,
    redirect: &Redirect,
    account: &CloudAccount,
    zone: &Zone,
    domain: &str,
) -> laravel::Result<()> {
    let script = worker_name(site_id);
    let place = Host {
        kind: Kind::Redirect,
        ..place(&script, site_id, redirect, account, zone)
    };
    hosting::record(&place).await?;
    // It may have been the site's own domain until now.
    hosting::make_way(&place).await?;
    let driver = laravel::resolve::<dyn RuntimeDriver>().await?;
    driver.redirect(&redirect.hostname, Some(domain)).await?;
    // Its DNS record too, when the account keeps the domain's DNS.
    account
        .origin_link()
        .add_route(&script, &zone.external_id, &redirect.hostname, "")
        .await
        .map_err(|error| laravel::Error::msg(error.to_string()))?;
    crate::dns_drift::refresh(zone, account, &[&redirect.hostname]).await;
    Ok(())
}

fn place<'a>(
    script: &'a str,
    site_id: i64,
    redirect: &'a Redirect,
    account: &CloudAccount,
    zone: &'a Zone,
) -> Host<'a> {
    Host {
        site_id,
        kind: Kind::Worker,
        target: script,
        hostname: &redirect.hostname,
        pull_request: None,
        account_id: account.id,
        zone_id: &zone.external_id,
    }
}

/// Puts the rule live: every path, with its query, to the same path at
/// `domain`.
async fn publish(host: &StaticHost, script: &str, domain: &str) -> Result<(), static_host::Error> {
    let dir = std::env::temp_dir().join(format!(
        "{script}-{}-{}",
        std::process::id(),
        laravel::now().timestamp().as_nanosecond()
    ));
    let written = std::fs::create_dir_all(&dir)
        .and_then(|()| {
            std::fs::write(
                dir.join("_redirects"),
                format!("/* https://{domain}/:splat 301\n"),
            )
        })
        // A Worker needs at least one asset. Nobody sees it.
        .and_then(|()| std::fs::write(dir.join("index.html"), "Moved.\n"));
    let published = match written {
        Ok(()) => match host.upload(script, &dir, "redirects").await {
            Ok(version) => host.promote(script, &version).await,
            Err(error) => Err(error),
        },
        Err(error) => Err(static_host::Error::Site(error.to_string())),
    };
    let _ = std::fs::remove_dir_all(&dir);
    published
}

async fn note(id: i64, target: Option<&str>, error: Option<&str>) -> laravel::Result<()> {
    let now: Timestamp = laravel::now().timestamp();
    db::table("site_redirects")
        .filter(col("id").eq(id))
        .update(values! { target: target, error: error, updated_at: now })
        .await?;
    Ok(())
}
