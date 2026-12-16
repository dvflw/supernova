use laravel::crypt::Encrypted;
use laravel::db::Json;
use laravel::model::{BelongsToMany, Faker, HasMany, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

use crate::cloudflare::Check;
use crate::models::{Team, Zone};

/// A Cloudflare account Supernova can act in, with the API token it uses.
/// Teams link to accounts many-to-many: one account can serve several teams,
/// and a team can use several accounts.
#[model]
pub struct CloudflareAccount {
    pub id: i64,
    /// A label for the account, such as "McNees Media".
    pub name: String,
    pub cloudflare_id: String,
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

    #[belongs_to_many]
    pub teams: BelongsToMany<Team>,
    #[has_many]
    pub zones: HasMany<Zone>,
}

impl CloudflareAccount {
    pub fn client(&self) -> crate::cloudflare::Cloudflare {
        crate::cloudflare::Cloudflare::new(self.api_token.as_str())
    }

    /// The last four characters of a token, for telling tokens apart.
    pub fn hint(token: &str) -> String {
        let tail: String = token.chars().rev().take(4).collect();
        tail.chars().rev().collect()
    }
}

#[factory(CloudflareAccount)]
pub struct CloudflareAccountFactory;

impl CloudflareAccountFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<CloudflareAccount> {
        let checks: Json<Vec<Check>> = Json(Vec::new());
        create!(CloudflareAccount {
            name: fake.company(),
            cloudflare_id: fake.uuid().to_string().replace('-', ""),
            api_token: "test-token",
            token_hint: "oken",
            checks,
        })
    }
}
