//! The edge policy Supernova keeps on a zone: blocking vulnerability
//! scanners, a rate limit, and caching for Next.js hosts. This is what the
//! policy covers and how the zone page shows it. Each provider writes it in
//! its own rules (`cloudflare::edge`), reached through `cloud::Edge`.

use serde::Serialize;
use serde_json::Value;

use crate::cloud::Edge;
use crate::models::{Framework, Site, Zone};

/// A part of the policy, applied and removed on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Firewall,
    RateLimit,
    Cache,
}

impl Part {
    pub const ALL: [Part; 3] = [Part::Firewall, Part::RateLimit, Part::Cache];

    pub fn from_key(key: &str) -> Option<Part> {
        match key {
            "firewall" => Some(Part::Firewall),
            "rate_limit" => Some(Part::RateLimit),
            "cache" => Some(Part::Cache),
            _ => None,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Part::Firewall => "firewall",
            Part::RateLimit => "rate_limit",
            Part::Cache => "cache",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Part::Firewall => "Block scanners",
            Part::RateLimit => "Rate limit",
            Part::Cache => "Cache Next.js pages",
        }
    }
}

/// The hosts the policy covers.
#[derive(Clone, Debug, Default)]
pub struct Hosts {
    /// Every Supernova site's domain in the zone.
    pub sites: Vec<String>,
    /// The Next.js sites' domains, served from the droplet.
    pub nextjs: Vec<String>,
}

/// How a part of the policy compares with what the zone has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Every rule is in place as Supernova would write it.
    Applied,
    /// Some of Supernova's rules are there but differ, such as after a site
    /// was added to the zone.
    Outdated,
    /// None of Supernova's rules are there.
    Off,
    /// The part has nothing to cover in this zone.
    NotNeeded,
}

impl EdgeState {
    /// For an edge that has none of this, saying `why`.
    pub fn unavailable(hosts: Hosts, why: &str) -> Self {
        let toggle = || Toggle {
            on: None,
            error: Some(why.into()),
        };
        EdgeState {
            parts: Vec::new(),
            under_attack: toggle(),
            bot_fight_mode: toggle(),
            hosts: hosts.sites,
            nextjs_hosts: hosts.nextjs,
        }
    }
}

/// The hosts of every site Supernova serves in the zone, whichever team owns
/// it: the rules are the zone's, so they cover all of them. They'd break some
/// sites on other hosts (WordPress needs the paths scanners ask for), so
/// those are left alone.
pub async fn hosts_for(zone: &Zone) -> laravel::Result<Hosts> {
    let sites = Site::query()
        .filter(Site::zone_id.eq(zone.id))
        .filter(Site::domain.is_not_null())
        .filter(Site::hosted_elsewhere.eq(false))
        .filter(Site::moving_here.eq(false))
        .get()
        .await?;

    let mut hosts = Hosts::default();
    for site in sites {
        let Some(domain) = site.domain.filter(|domain| !domain.trim().is_empty()) else {
            continue;
        };
        if site.framework == Framework::Nextjs {
            hosts.nextjs.push(domain.clone());
        }
        hosts.sites.push(domain);
    }
    hosts.sites.sort();
    hosts.nextjs.sort();
    Ok(hosts)
}

/// One part of the policy as the zone page shows it.
#[derive(Debug, Serialize)]
pub struct PartState {
    pub key: Part,
    pub label: &'static str,
    pub permission: &'static str,
    /// Exactly what Applying sends to the provider.
    pub rules: Vec<Value>,
    /// None when the provider couldn't be asked.
    pub status: Option<Status>,
    /// The zone's own rules in the same place, which Supernova keeps.
    pub other_rules: usize,
    pub error: Option<String>,
}

/// A zone setting Supernova can switch on and off.
#[derive(Debug, Serialize)]
pub struct Toggle {
    pub on: Option<bool>,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct EdgeState {
    pub parts: Vec<PartState>,
    pub under_attack: Toggle,
    pub bot_fight_mode: Toggle,
    pub hosts: Vec<String>,
    pub nextjs_hosts: Vec<String>,
}

/// How the zone compares with the policy, as its provider has it now.
pub async fn state(edge: &Edge, zone: &Zone) -> laravel::Result<EdgeState> {
    Ok(edge.policy(zone, hosts_for(zone).await?).await)
}

/// Applies or removes one part of the policy, for the sites the zone has now.
/// Returns how many of Supernova's rules it has afterwards.
pub async fn write(edge: &Edge, zone: &Zone, part: Part, on: bool) -> Result<usize, String> {
    let hosts = hosts_for(zone).await.map_err(|error| error.to_string())?;
    edge.set_part(zone, &hosts, part, on).await
}
