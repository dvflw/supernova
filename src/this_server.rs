//! This server as its own edge: Caddy answers the internet directly, with a
//! certificate for each hostname, and no cloud account is needed. It's on
//! when `.env` sets `PUBLIC_IP` to the server's address, which also makes
//! `deploy.sh` open ports 80 and 443.
//!
//! A team's domains hang off an account with the provider `ThisServer`, so
//! everything that finds a site's zone and account works the same. The DNS
//! records live wherever the domain's owner keeps them: Supernova says what
//! to add and checks it.

use std::net::IpAddr;

use futures_util::future::join_all;
use laravel::db::Json;
use laravel::model::create;
use ring::rand::{SecureRandom, SystemRandom};
use serde::Serialize;

use crate::dns_lookup::{self, Status, Unanswered};
use crate::models::{CloudAccount, CloudProvider, Site, Team, Zone};

/// The one way in, where a Cloudflare account has a tunnel's ID.
pub const LINK: &str = "this-server";

/// Read at boot from `PUBLIC_IP`.
#[derive(Clone, Copy, Debug, Default)]
pub struct PublicAddress(pub Option<IpAddr>);

/// The address visitors reach this server at, or `None` when it only takes
/// them through a cloud.
pub fn address() -> Option<IpAddr> {
    laravel::config().section::<PublicAddress>().0
}

/// The kind of DNS record that points a name at `address`.
pub fn record_type(address: IpAddr) -> &'static str {
    match address {
        IpAddr::V4(_) => "A",
        IpAddr::V6(_) => "AAAA",
    }
}

fn external_id(team: &Team) -> String {
    format!("server-{}", team.id)
}

/// The account that holds the team's own domains, once it has any.
pub async fn account(team: &Team) -> laravel::Result<Option<CloudAccount>> {
    CloudAccount::first_where(CloudAccount::external_id.eq(external_id(team))).await
}

/// Whether the site's domain is answered by this server, so its releases are
/// here too, whatever its framework.
pub async fn serves(site: &Site) -> laravel::Result<bool> {
    let Some(zone) = site.zone_id else {
        return Ok(false);
    };
    let Some(zone) = Zone::find(zone).await? else {
        return Ok(false);
    };
    Ok(CloudAccount::find(zone.account_id)
        .await?
        .is_some_and(|account| account.provider == CloudProvider::ThisServer))
}

/// An ID as long as the column holds, for a domain no provider gave one.
fn new_id() -> laravel::Result<String> {
    let mut bytes = [0u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| laravel::Error::msg("Couldn't make an ID."))?;
    Ok(hex::encode(bytes))
}

/// Adds a domain to the team, or says why it can't have it.
pub async fn add_domain(team: &Team, name: &str) -> laravel::Result<Result<Zone, String>> {
    crate::support::exclusive("server-domains", add_locked(team, name)).await
}

async fn add_locked(team: &Team, name: &str) -> laravel::Result<Result<Zone, String>> {
    let ours: Vec<i64> = Zone::for_team(team).await?.iter().map(|z| z.id).collect();
    for zone in Zone::all().await? {
        if zone.name == name {
            return Ok(Err(if ours.contains(&zone.id) {
                "The team already has this domain.".into()
            } else {
                "Another team already uses this domain.".into()
            }));
        }
        // One team's subdomain must not end up with another team.
        let related =
            zone.name.ends_with(&format!(".{name}")) || name.ends_with(&format!(".{}", zone.name));
        if related && !ours.contains(&zone.id) {
            return Ok(Err(format!(
                "Another team already uses {}, which overlaps with this domain.",
                zone.name
            )));
        }
    }

    let account = match account(team).await? {
        Some(account) => account,
        None => {
            let checks = Json(Vec::new());
            let account = create!(CloudAccount {
                name: "This server",
                provider: CloudProvider::ThisServer,
                external_id: external_id(team),
                api_token: "",
                token_hint: "",
                checks,
                tunnel_id: LINK,
                tunnel_name: "This server",
            })
            .await?;
            account.teams().attach(team).await?;
            account
        }
    };
    let zone = create!(Zone {
        account_id: account.id,
        external_id: new_id()?,
        name,
        status: "active",
    })
    .await?;
    Site::match_zones(team).await?;
    Ok(Ok(zone))
}

/// Frees the domains of a team that's being deleted, for other teams to use.
/// The account stays: `hosting` still takes the team's sites down through it.
pub async fn release_domains(team: &Team) -> laravel::Result<()> {
    if let Some(account) = account(team).await? {
        Zone::query()
            .filter(Zone::account_id.eq(account.id))
            .delete()
            .await?;
    }
    Ok(())
}

/// A record the domain's owner has to add, and what's there now.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Record {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub name: String,
    pub content: String,
    pub status: Status,
    pub detail: String,
}

/// Looks up each hostname as the rest of the internet sees it.
pub async fn check(hostnames: &[String], address: IpAddr) -> Vec<Record> {
    join_all(hostnames.iter().map(|hostname| async move {
        let (status, detail) = judge(dns_lookup::addresses(hostname).await, address);
        Record {
            kind: record_type(address),
            name: hostname.clone(),
            content: address.to_string(),
            status,
            detail,
        }
    }))
    .await
}

fn judge(found: Result<Vec<IpAddr>, Unanswered>, address: IpAddr) -> (Status, String) {
    let Ok(found) = found else {
        return (
            Status::Unknown,
            "Couldn't look it up. Try again in a minute.".into(),
        );
    };
    let others: Vec<String> = found
        .iter()
        .filter(|ip| **ip != address)
        .map(ToString::to_string)
        .collect();
    match (found.contains(&address), others.is_empty()) {
        (true, true) => (Status::Ok, "It points here.".into()),
        (true, false) => (
            Status::Warning,
            format!(
                "It points here, but also to {}. Remove those records, or some visitors and the certificate check end up there.",
                others.join(", ")
            ),
        ),
        (false, false) => (
            Status::Warning,
            format!(
                "It points to {} instead. If a CDN or proxy is in front of it, turn that off.",
                others.join(", ")
            ),
        ),
        (false, true) => (
            Status::Missing,
            "Add this record. The site gets its certificate once it's there.".into(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_has_to_point_here_and_nowhere_else() {
        let here: IpAddr = "203.0.113.5".parse().unwrap();
        let there: IpAddr = "198.51.100.7".parse().unwrap();

        assert_eq!(judge(Ok(vec![here]), here).0, Status::Ok);
        assert_eq!(judge(Ok(vec![]), here).0, Status::Missing);
        assert_eq!(judge(Err(Unanswered), here).0, Status::Unknown);
        for found in [vec![there], vec![here, there]] {
            let (status, detail) = judge(Ok(found), here);
            assert_eq!(status, Status::Warning);
            assert!(detail.contains("198.51.100.7") && !detail.contains("203.0.113.5"));
        }
    }
}
