use laravel::crypt::Encrypted;
use laravel::model::model;
use laravel::time::Timestamp;

/// One environment variable of a site, given to its builds and, for a
/// Next.js site, to its container. The value is stored encrypted.
#[model]
pub struct SiteEnvVar {
    pub id: i64,
    pub site_id: i64,
    pub key: String,
    #[serde(skip)]
    pub value: Encrypted<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl SiteEnvVar {
    /// The site's variables as key/value pairs, sorted by key.
    pub async fn pairs(site_id: i64) -> laravel::Result<Vec<(String, String)>> {
        Ok(SiteEnvVar::query()
            .filter(SiteEnvVar::site_id.eq(site_id))
            .order_by(SiteEnvVar::key.asc())
            .get()
            .await?
            .into_iter()
            .map(|var| (var.key, var.value.into_inner()))
            .collect())
    }
}
