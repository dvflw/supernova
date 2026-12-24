use laravel::crypt::Encrypted;
use laravel::model::model;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::databases::{DatabaseSpec, Part, url};
use crate::models::{Framework, Plan, Site};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum DatabaseStatus {
    /// Being started, for the first time or on another plan.
    #[default]
    Creating,
    Ready,
    Restoring,
    Removing,
    /// The last thing asked of it didn't work. It may well still run.
    Failed,
}

/// A Postgres database on this server, for one Next.js site or for all of
/// its project's (src/databases).
#[model]
pub struct ProjectDatabase {
    pub id: i64,
    pub project_id: i64,
    pub site_id: Option<i64>,
    #[default]
    pub plan: Plan,
    #[default]
    pub status: DatabaseStatus,
    pub error: Option<String>,
    #[serde(skip)]
    pub password: Encrypted<String>,
    #[serde(skip)]
    pub preview_password: Encrypted<String>,
    pub size_bytes: Option<i64>,
    pub ready_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl ProjectDatabase {
    pub fn spec(&self) -> DatabaseSpec {
        DatabaseSpec {
            id: self.id,
            plan: self.plan.resources(),
            password: self.password.as_str().to_string(),
            preview_password: self.preview_password.as_str().to_string(),
        }
    }

    /// The database a deploy of the site uses: its own, or else the one its
    /// project shares. Static sites run nothing that could use one.
    pub async fn for_site(site: &Site) -> laravel::Result<Option<ProjectDatabase>> {
        if site.framework != Framework::Nextjs {
            return Ok(None);
        }
        let databases = ProjectDatabase::query()
            .filter(ProjectDatabase::project_id.eq(site.project_id))
            .filter(ProjectDatabase::ready_at.is_not_null())
            .filter(ProjectDatabase::status.ne(DatabaseStatus::Removing))
            .get()
            .await?;
        let of = |id: Option<i64>| databases.iter().find(|database| database.site_id == id);
        Ok(of(Some(site.id)).or_else(|| of(None)).cloned())
    }

    /// The address for `DATABASE_URL`. Previews have a database of their own,
    /// so a pull request never touches production's data.
    pub fn url(&self, preview: bool) -> String {
        if preview {
            url(self.id, Part::Preview, self.preview_password.as_str())
        } else {
            url(self.id, Part::App, self.password.as_str())
        }
    }
}
