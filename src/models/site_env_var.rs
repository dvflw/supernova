use laravel::crypt::Encrypted;
use laravel::model::model;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

/// Which deploys see a variable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum EnvScope {
    /// Production deploys and pull request previews.
    All,
    Production,
    Preview,
}

/// One environment variable of a site, given to its builds and, for a
/// Next.js site, to its container. The value is stored encrypted.
#[model]
pub struct SiteEnvVar {
    pub id: i64,
    pub site_id: i64,
    pub key: String,
    #[serde(skip)]
    pub value: Encrypted<String>,
    #[default]
    pub environment: EnvScope,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl SiteEnvVar {
    /// Every variable of the site, sorted by key, then scope.
    pub async fn all_for(site_id: i64) -> laravel::Result<Vec<SiteEnvVar>> {
        SiteEnvVar::query()
            .filter(SiteEnvVar::site_id.eq(site_id))
            .order_by(SiteEnvVar::key.asc())
            .order_by(SiteEnvVar::environment.asc())
            .get()
            .await
    }

    /// The variables a production deploy (or, with `preview`, a pull request
    /// preview) gets, as sorted key/value pairs. A key set for that
    /// environment wins over the same key set for all.
    pub async fn pairs(site_id: i64, preview: bool) -> laravel::Result<Vec<(String, String)>> {
        let wanted = if preview {
            EnvScope::Preview
        } else {
            EnvScope::Production
        };
        let mut pairs: std::collections::BTreeMap<String, String> = Default::default();
        let vars = Self::all_for(site_id).await?;
        for var in vars.iter().filter(|var| var.environment == EnvScope::All) {
            pairs.insert(var.key.clone(), var.value.as_str().to_string());
        }
        for var in vars.into_iter().filter(|var| var.environment == wanted) {
            pairs.insert(var.key, var.value.into_inner());
        }
        Ok(pairs.into_iter().collect())
    }
}
