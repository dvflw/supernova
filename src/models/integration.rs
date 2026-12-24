use laravel::crypt::Encrypted;
use laravel::model::model;
use laravel::time::Timestamp;

/// A third-party service the whole server uses, such as the one that sends email.
/// Its settings, keys included, are stored encrypted. See
/// `crate::integrations` for the typed view of each one.
#[model]
pub struct Integration {
    pub id: i64,
    pub name: String,
    #[serde(skip)]
    pub settings: Encrypted<serde_json::Value>,
    pub updated_by: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
