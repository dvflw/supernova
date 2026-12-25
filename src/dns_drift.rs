//! The daily DNS drift check: notices records changed outside Supernova, such
//! as in the Cloudflare dashboard, and writes them to the audit log of every
//! team that uses the zone.

use std::collections::BTreeMap;

use laravel::db::{self, FromRow, Json};
use laravel::model::update;
use laravel::time::Timestamp;

use crate::alerts;
use crate::cloud::DnsRecord;
use crate::models::{AuditLog, CloudAccount, Zone};

/// Checks every zone. One zone's failure doesn't stop the others.
pub async fn check_all() -> laravel::Result<()> {
    for zone in Zone::all().await? {
        if let Err(error) = check_zone(&zone).await {
            tracing::warn!(zone = %zone.name, %error, "DNS drift check failed");
        }
    }

    Ok(())
}

/// Compares the zone's records with its snapshot, logs the differences and
/// stores a new snapshot. The first check only takes the snapshot. Returns
/// the changes it found.
pub async fn check_zone(zone: &Zone) -> laravel::Result<Vec<String>> {
    let Some(account) = CloudAccount::find(zone.account_id).await? else {
        return Ok(Vec::new());
    };
    if !account.dns().is_managed() {
        return Ok(Vec::new());
    }
    let records = account
        .dns()
        .records(&zone.external_id)
        .await
        .map_err(|error| laravel::Error::msg(error.to_string()))?;

    let changes = match &zone.dns_snapshot {
        Some(before) => changes(&before.0, &records),
        None => Vec::new(),
    };

    log(zone, &account, &changes).await?;
    // Yesterday's news: only what changed since is still worth an alert.
    // A site has one alert for all its hostnames, so one change keeps it.
    let mut touched: BTreeMap<i64, bool> = BTreeMap::new();
    for site in sites_in(zone).await? {
        *touched.entry(site.site_id).or_default() |=
            changes.iter().any(|change| change.touches(&site.hostname));
    }
    let settled: Vec<String> = touched
        .into_iter()
        .filter(|(_, touched)| !touched)
        .map(|(site_id, _)| alerts::dns_key(site_id))
        .collect();
    alerts::drop_quietly(&settled).await?;

    store(zone, records).await?;

    Ok(changes.into_iter().map(|change| change.what).collect())
}

/// Takes a fresh snapshot after Supernova changes the zone itself, so its own
/// change never shows up as drift. Records Supernova didn't touch (`changed`
/// holds the IDs or names of those it did) are compared with the old snapshot first, so an
/// outside change made since the last check is still logged. Failures are
/// logged, not returned: the change already happened.
pub async fn refresh(zone: &Zone, account: &CloudAccount, changed: &[&str]) {
    if let Err(error) = reconcile(zone, account, changed).await {
        tracing::warn!(zone = %zone.name, %error, "couldn't refresh the DNS snapshot");
    }
}

async fn reconcile(zone: &Zone, account: &CloudAccount, changed: &[&str]) -> laravel::Result<()> {
    if !account.dns().is_managed() {
        return Ok(());
    }
    // The handler's zone may be stale; read the snapshot as it is now.
    let Some(zone) = Zone::find(zone.id).await? else {
        return Ok(());
    };
    let records = account
        .dns()
        .records(&zone.external_id)
        .await
        .map_err(|error| laravel::Error::msg(error.to_string()))?;

    if let Some(before) = &zone.dns_snapshot {
        let ours = |record: &DnsRecord| {
            changed.contains(&record.id.as_str()) || changed.contains(&record.name.as_str())
        };
        let before: Vec<DnsRecord> = before.0.iter().filter(|r| !ours(r)).cloned().collect();
        let after: Vec<DnsRecord> = records.iter().filter(|r| !ours(r)).cloned().collect();
        log(&zone, account, &changes(&before, &after)).await?;
    }

    store(&zone, records).await
}

/// A hostname in the zone that Supernova serves.
#[derive(FromRow)]
struct Served {
    site_id: i64,
    name: String,
    hostname: String,
}

async fn sites_in(zone: &Zone) -> laravel::Result<Vec<Served>> {
    db::query!(
        "select h.site_id, s.name, h.hostname
           from site_hosts h join sites s on s.id = h.site_id
          where h.zone_id = {zone.external_id} and h.retired_at is null
            and h.pull_request is null
          order by h.site_id, h.id"
    )
    .select_as()
    .await
}

/// Writes the changes to the audit log, and alerts about those to a hostname
/// a site is served at: they can take it down.
async fn log(zone: &Zone, account: &CloudAccount, changes: &[Change]) -> laravel::Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    for team in account.teams().get().await? {
        for change in changes {
            AuditLog::record_external(
                team.id,
                "dns.drift",
                format!("Outside Supernova: {} in {}", change.what, zone.name),
            )
            .await?;
        }
    }

    let mut by_site: BTreeMap<i64, (String, Vec<String>)> = BTreeMap::new();
    for site in sites_in(zone).await? {
        let entry = by_site
            .entry(site.site_id)
            .or_insert_with(|| (site.name.clone(), Vec::new()));
        for change in changes.iter().filter(|c| c.touches(&site.hostname)) {
            entry.1.push(change.what.clone());
        }
    }
    let firing: Vec<_> = by_site
        .into_iter()
        .filter(|(_, (_, changes))| !changes.is_empty())
        .map(|(id, (name, changes))| alerts::dns_changed(id, &name, &changes))
        .collect();
    if !firing.is_empty() {
        alerts::reconcile(&firing, |_| false).await?;
        alerts::send_pending().await?;
    }
    Ok(())
}

async fn store(zone: &Zone, records: Vec<DnsRecord>) -> laravel::Result<()> {
    let mut zone = zone.clone();
    let dns_snapshot = Json(records);
    update!(zone {
        dns_snapshot,
        dns_checked_at: Timestamp::now(),
    })
    .await?;
    Ok(())
}

/// A record that was added, removed or changed.
struct Change {
    /// The names it had before and has now.
    names: Vec<String>,
    /// The change in a few words.
    what: String,
}

impl Change {
    fn touches(&self, hostname: &str) -> bool {
        self.names
            .iter()
            .any(|name| name.eq_ignore_ascii_case(hostname))
    }
}

fn changes(before: &[DnsRecord], after: &[DnsRecord]) -> Vec<Change> {
    let mut changes = Vec::new();

    for old in before {
        match after.iter().find(|new| new.id == old.id) {
            None => changes.push(Change {
                names: vec![old.name.clone()],
                what: format!(
                    "deleted the {} record {} → {}",
                    old.kind, old.name, old.content
                ),
            }),
            Some(new) => {
                let mut what = Vec::new();
                if new.name != old.name {
                    what.push(format!("renamed it to {}", new.name));
                }
                if new.content != old.content || new.priority != old.priority {
                    what.push(format!("pointed it at {}", new.content));
                }
                if new.proxied != old.proxied {
                    what.push(
                        if new.proxied {
                            "turned the proxy on"
                        } else {
                            "turned the proxy off"
                        }
                        .to_owned(),
                    );
                }
                if new.ttl != old.ttl {
                    what.push(format!("set the TTL to {}", ttl(new.ttl)));
                }
                if !what.is_empty() {
                    changes.push(Change {
                        names: vec![old.name.clone(), new.name.clone()],
                        what: format!(
                            "changed the {} record {} ({})",
                            old.kind,
                            old.name,
                            what.join(", ")
                        ),
                    });
                }
            }
        }
    }

    for new in after {
        if !before.iter().any(|old| old.id == new.id) {
            changes.push(Change {
                names: vec![new.name.clone()],
                what: format!(
                    "added the {} record {} → {}",
                    new.kind, new.name, new.content
                ),
            });
        }
    }

    changes
}

fn ttl(seconds: u32) -> String {
    if seconds == 1 {
        "auto".into()
    } else {
        format!("{seconds}s")
    }
}

#[cfg(test)]
mod tests {
    use super::changes;
    use crate::cloud::DnsRecord;

    fn record(id: &str, name: &str, content: &str, proxied: bool) -> DnsRecord {
        DnsRecord {
            id: id.into(),
            kind: "A".into(),
            name: name.into(),
            content: content.into(),
            ttl: 1,
            proxied,
            proxiable: true,
            priority: None,
            comment: None,
        }
    }

    #[test]
    fn changes_read_as_sentences() {
        let before = [
            record("1", "example.com", "192.0.2.1", true),
            record("2", "old.example.com", "192.0.2.2", false),
        ];
        let after = [
            record("1", "example.com", "192.0.2.9", false),
            record("3", "new.example.com", "192.0.2.3", false),
        ];

        let describe = |before: &[DnsRecord], after: &[DnsRecord]| -> Vec<String> {
            changes(before, after).into_iter().map(|c| c.what).collect()
        };
        assert_eq!(
            describe(&before, &after),
            [
                "changed the A record example.com (pointed it at 192.0.2.9, turned the proxy off)",
                "deleted the A record old.example.com → 192.0.2.2",
                "added the A record new.example.com → 192.0.2.3",
            ]
        );
        assert!(describe(&after, &after).is_empty());
    }
}
