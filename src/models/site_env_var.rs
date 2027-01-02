use laravel::crypt::Encrypted;
use laravel::model::model;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::models::{ProjectDatabase, ProjectEnvVar, Site};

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
    /// environment wins over the same key set for all, and the site's own
    /// variables win over those its project shares. `DATABASE_URL` and
    /// `S3_*` are there for a site with a database or file storage here, and
    /// `SENTRY_DSN` for one linked to Bugsink, unless someone set others.
    pub async fn pairs(site: &Site, preview: bool) -> laravel::Result<Vec<(String, String)>> {
        let wanted = if preview {
            EnvScope::Preview
        } else {
            EnvScope::Production
        };
        let mut pairs: std::collections::BTreeMap<String, String> = Default::default();
        pairs.extend(crate::bugsink::env(site, preview).await?);
        for database in ProjectDatabase::for_site(site).await? {
            pairs.extend(database.env(preview));
        }
        let shared: Vec<_> = ProjectEnvVar::all_for(site.project_id)
            .await?
            .into_iter()
            .map(|var| (var.key, var.environment, var.value))
            .collect();
        let own: Vec<_> = Self::all_for(site.id)
            .await?
            .into_iter()
            .map(|var| (var.key, var.environment, var.value))
            .collect();
        for vars in [shared, own] {
            for scope in [EnvScope::All, wanted] {
                for (key, _, value) in vars.iter().filter(|(_, own, _)| *own == scope) {
                    pairs.insert(key.clone(), value.as_str().to_string());
                }
            }
        }
        Ok(pairs.into_iter().collect())
    }
}
