//! The daily DNS drift check: notices records changed outside Supernova, such
//! as in the Cloudflare dashboard, and writes them to the audit log of every
//! team that uses the zone.

use laravel::db::Json;
use laravel::model::update;
use laravel::time::Timestamp;

use crate::cloudflare::DnsRecord;
use crate::models::{AuditLog, CloudflareAccount, Zone};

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
    let Some(account) = CloudflareAccount::find(zone.cloudflare_account_id).await? else {
        return Ok(Vec::new());
    };
    let records = account
        .client()
        .dns_records(&zone.cloudflare_id)
        .await
        .map_err(|error| laravel::Error::msg(error.to_string()))?;

    let changes = match &zone.dns_snapshot {
        Some(before) => describe(&before.0, &records),
        None => Vec::new(),
    };

    log(zone, &account, &changes).await?;

    store(zone, records).await?;

    Ok(changes)
}

/// Takes a fresh snapshot after Supernova changes the zone itself, so its own
/// change never shows up as drift. Records Supernova didn't touch (`changed`
/// holds the IDs or names of those it did) are compared with the old snapshot first, so an
/// outside change made since the last check is still logged. Failures are
/// logged, not returned: the change already happened.
pub async fn refresh(zone: &Zone, account: &CloudflareAccount, changed: &[&str]) {
    if let Err(error) = reconcile(zone, account, changed).await {
        tracing::warn!(zone = %zone.name, %error, "couldn't refresh the DNS snapshot");
    }
}

async fn reconcile(
    zone: &Zone,
    account: &CloudflareAccount,
    changed: &[&str],
) -> laravel::Result<()> {
    // The handler's zone may be stale; read the snapshot as it is now.
    let Some(zone) = Zone::find(zone.id).await? else {
        return Ok(());
    };
    let records = account
        .client()
        .dns_records(&zone.cloudflare_id)
        .await
        .map_err(|error| laravel::Error::msg(error.to_string()))?;

    if let Some(before) = &zone.dns_snapshot {
        let ours = |record: &DnsRecord| {
            changed.contains(&record.id.as_str()) || changed.contains(&record.name.as_str())
        };
        let before: Vec<DnsRecord> = before.0.iter().filter(|r| !ours(r)).cloned().collect();
        let after: Vec<DnsRecord> = records.iter().filter(|r| !ours(r)).cloned().collect();
        log(&zone, account, &describe(&before, &after)).await?;
    }

    store(&zone, records).await
}

async fn log(zone: &Zone, account: &CloudflareAccount, changes: &[String]) -> laravel::Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    for team in account.teams().get().await? {
        for change in changes {
            AuditLog::record_external(
                team.id,
                "dns.drift",
                format!("Outside Supernova: {change} in {}", zone.name),
            )
            .await?;
        }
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

/// One sentence per added, removed or changed record.
pub fn describe(before: &[DnsRecord], after: &[DnsRecord]) -> Vec<String> {
    let mut changes = Vec::new();

    for old in before {
        match after.iter().find(|new| new.id == old.id) {
            None => changes.push(format!(
                "deleted the {} record {} → {}",
                old.kind, old.name, old.content
            )),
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
                    changes.push(format!(
                        "changed the {} record {} ({})",
                        old.kind,
                        old.name,
                        what.join(", ")
                    ));
                }
            }
        }
    }

    for new in after {
        if !before.iter().any(|old| old.id == new.id) {
            changes.push(format!(
                "added the {} record {} → {}",
                new.kind, new.name, new.content
            ));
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
    use super::describe;
    use crate::cloudflare::DnsRecord;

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
