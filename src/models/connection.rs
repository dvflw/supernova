use laravel::crypt::Encrypted;
use laravel::model::model;
use laravel::time::Timestamp;

/// An app a team connected, such as Tradehall. It reads the team's sites
/// through `/api/v1` and hears about them through signed webhooks. It belongs
/// to the team, not to whoever connected it, and can't change anything.
#[model]
pub struct Connection {
    pub id: i64,
    pub team_id: i64,
    pub name: String,
    pub host: String,
    #[serde(skip)]
    pub token_hash: String,
    #[serde(skip)]
    pub webhook_url: Option<Encrypted<String>>,
    #[serde(skip)]
    pub secret: Encrypted<String>,
    pub last_used_at: Option<Timestamp>,
    pub last_sent_at: Option<Timestamp>,
    pub last_error: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
