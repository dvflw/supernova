use laravel::crypt::Encrypted;
use laravel::db::Json;
use laravel::model::{BelongsToMany, Faker, HasMany, IntoCreate, create, factory, model};
use laravel::prelude::Enum;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::cloud::{Check, Cloud, Dns, Edge, OriginLink, StaticHost, Visitors};
use crate::models::{Team, Zone};

/// Whose cloud an account is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum CloudProvider {
    Cloudflare,
    /// DigitalOcean's DNS, with this server answering the visitors.
    DigitalOcean,
    /// No cloud: this server answers visitors itself.
    ThisServer,
}

impl CloudProvider {
    /// The provider's name, for people.
    pub fn label(self) -> &'static str {
        match self {
            CloudProvider::Cloudflare => "Cloudflare",
            CloudProvider::DigitalOcean => "DigitalOcean",
            CloudProvider::ThisServer => "This server",
        }
    }

    /// Whether this server answers the visitors of its domains, so static
    /// sites are here too.
    pub fn is_served_here(self) -> bool {
        match self {
            CloudProvider::Cloudflare => false,
            CloudProvider::DigitalOcean | CloudProvider::ThisServer => true,
        }
    }
}

/// An account Supernova can act in at a cloud provider, with the key it uses.
/// Teams link to accounts many-to-many: one account can serve several teams,
/// and a team can use several accounts.
///
/// The table and some columns keep the names they got when Cloudflare was the
/// only provider, so the previous release can read them during a deploy.
#[model(table = "cloudflare_accounts")]
pub struct CloudAccount {
    pub id: i64,
    pub provider: CloudProvider,
    /// A label for the account, such as "McNees Media".
    pub name: String,
    /// The provider's ID for the account.
    #[column("cloudflare_id")]
    pub external_id: String,
    #[serde(skip)]
    pub api_token: Encrypted<String>,
    pub token_hint: String,
    /// The latest permission check.
    pub checks: Json<Vec<Check>>,
    pub checked_at: Option<Timestamp>,
    /// The tunnel that carries this account's droplet-hosted sites.
    pub tunnel_id: Option<String>,
    pub tunnel_name: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to_many(
        table = "cloudflare_account_team",
        foreign_join_key = "cloudflare_account_id"
    )]
    pub teams: BelongsToMany<Team>,
    #[has_many(foreign_key = "account_id")]
    pub zones: HasMany<Zone>,
}

impl CloudAccount {
    /// The provider's API, as this account.
    pub fn cloud(&self) -> Cloud {
        Cloud::new(self.provider, &self.external_id, self.api_token.as_str())
    }

    pub fn dns(&self) -> Dns {
        self.cloud().dns()
    }

    pub fn edge(&self) -> Edge {
        self.cloud().edge()
    }

    pub fn visitors(&self) -> Option<Visitors> {
        self.cloud().visitors()
    }

    pub fn static_host(&self) -> Option<StaticHost> {
        self.cloud().static_host()
    }

    pub fn origin_link(&self) -> OriginLink {
        self.cloud().origin_link()
    }

    /// The last four characters of a token, for telling tokens apart.
    pub fn hint(token: &str) -> String {
        let tail: String = token.chars().rev().take(4).collect();
        tail.chars().rev().collect()
    }
}

#[factory(CloudAccount)]
pub struct CloudAccountFactory;

impl CloudAccountFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<CloudAccount> {
        let checks: Json<Vec<Check>> = Json(Vec::new());
        create!(CloudAccount {
            provider: CloudProvider::Cloudflare,
            name: fake.company(),
            external_id: fake.uuid().to_string().replace('-', ""),
            api_token: "test-token",
            token_hint: "oken",
            checks,
        })
    }
}
