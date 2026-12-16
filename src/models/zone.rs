use laravel::db::Json;
use laravel::model::{BelongsTo, Faker, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

use crate::cloudflare::DnsRecord;
use crate::models::{CloudflareAccount, Team};

/// A Cloudflare zone (domain) in a connected account, synced from the API.
#[model(route_key = "cloudflare_id")]
pub struct Zone {
    pub id: i64,
    pub cloudflare_account_id: i64,
    pub cloudflare_id: String,
    pub name: String,
    pub status: String,
    /// The records as of the last drift check or Supernova change.
    #[serde(skip)]
    pub dns_snapshot: Option<Json<Vec<DnsRecord>>>,
    pub dns_checked_at: Option<Timestamp>,
    /// The security level to restore when Under Attack mode is turned off.
    pub previous_security_level: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub cloudflare_account: BelongsTo<CloudflareAccount>,
}

impl Zone {
    /// The zones in every Cloudflare account linked to the team.
    pub async fn for_team(team: &Team) -> laravel::Result<Vec<Zone>> {
        let accounts: Vec<i64> = team
            .cloudflare_accounts()
            .get()
            .await?
            .iter()
            .map(|account| account.id)
            .collect();

        Zone::query()
            .filter(Zone::cloudflare_account_id.is_in(&accounts))
            .order_by(Zone::name.asc())
            .get()
            .await
    }

    /// Whether the team uses the account this zone belongs to.
    pub async fn belongs_to_team(&self, team: &Team) -> laravel::Result<bool> {
        team.cloudflare_accounts()
            .query()
            .filter(CloudflareAccount::id.eq(self.cloudflare_account_id))
            .exists()
            .await
    }

    /// The zone that serves `domain`: the zone with the longest name that is
    /// the domain itself or one of its parents.
    pub fn best_match<'a>(zones: &'a [Zone], domain: &str) -> Option<&'a Zone> {
        longest_parent(zones, |zone| &zone.name, domain)
    }
}

/// Of `items`, the one whose name is `domain` or its longest parent domain.
pub fn longest_parent<'a, T>(
    items: &'a [T],
    name: impl Fn(&T) -> &str,
    domain: &str,
) -> Option<&'a T> {
    let domain = domain.trim_end_matches('.').to_ascii_lowercase();

    items
        .iter()
        .filter(|item| {
            let zone = name(item).to_ascii_lowercase();
            domain == zone || domain.ends_with(&format!(".{zone}"))
        })
        .max_by_key(|item| name(item).len())
}

#[cfg(test)]
mod tests {
    use super::longest_parent;

    #[test]
    fn the_longest_matching_zone_wins() {
        let zones = ["example.com", "shop.example.com", "ample.com"];
        let best = |domain| longest_parent(&zones, |zone| zone, domain).copied();

        assert_eq!(best("example.com"), Some("example.com"));
        assert_eq!(best("www.example.com"), Some("example.com"));
        assert_eq!(best("eu.shop.example.com"), Some("shop.example.com"));
        assert_eq!(best("WWW.Example.COM."), Some("example.com"));
        assert_eq!(best("notexample.com"), None);
    }
}

#[factory(Zone)]
pub struct ZoneFactory;

impl ZoneFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Zone> {
        create!(Zone {
            cloudflare_account: CloudflareAccount::factory(),
            cloudflare_id: fake.uuid().to_string().replace('-', ""),
            name: format!("{}.test", fake.unique().slug()),
            status: "active",
        })
    }
}
