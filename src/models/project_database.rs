use laravel::crypt::Encrypted;
use laravel::model::model;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::databases::{DatabaseSpec, Part, files_env, room_mb, url};
use crate::models::{Framework, Plan, Site};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum DatabaseKind {
    #[default]
    Postgres,
    /// File storage with the S3 API.
    Files,
}

impl DatabaseKind {
    pub const ALL: [DatabaseKind; 2] = [DatabaseKind::Postgres, DatabaseKind::Files];

    pub fn noun(self) -> &'static str {
        match self {
            Self::Postgres => "database",
            Self::Files => "file storage",
        }
    }

    pub fn a(self) -> &'static str {
        match self {
            Self::Postgres => "a database",
            Self::Files => "file storage",
        }
    }
}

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

/// A database or file storage on this server, for one Next.js site or for all of
/// its project's (src/databases).
#[model]
pub struct ProjectDatabase {
    pub id: i64,
    pub project_id: i64,
    pub site_id: Option<i64>,
    #[default]
    pub kind: DatabaseKind,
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
            kind: self.kind,
            plan: self.plan.resources(),
            files_mb: room_mb(self.plan),
            password: self.password.as_str().to_string(),
            preview_password: self.preview_password.as_str().to_string(),
        }
    }

    /// What a deploy of the site uses: of each kind its own, or else the one
    /// its project shares. Static sites run nothing that could use one.
    pub async fn for_site(site: &Site) -> laravel::Result<Vec<ProjectDatabase>> {
        if site.framework != Framework::Nextjs {
            return Ok(Vec::new());
        }
        let databases = ProjectDatabase::query()
            .filter(ProjectDatabase::project_id.eq(site.project_id))
            .filter(ProjectDatabase::ready_at.is_not_null())
            .filter(ProjectDatabase::status.ne(DatabaseStatus::Removing))
            .get()
            .await?;
        let of = |kind: DatabaseKind, id: Option<i64>| {
            databases
                .iter()
                .find(|database| database.kind == kind && database.site_id == id)
        };
        Ok(DatabaseKind::ALL
            .into_iter()
            .filter_map(|kind| of(kind, Some(site.id)).or_else(|| of(kind, None)))
            .cloned()
            .collect())
    }

    /// The variables that tell a site how to reach it. Previews have a
    /// database or bucket of their own, so a pull request never touches
    /// production's data.
    pub fn env(&self, preview: bool) -> Vec<(String, String)> {
        let (part, password) = if preview {
            (Part::Preview, &self.preview_password)
        } else {
            (Part::App, &self.password)
        };
        match self.kind {
            DatabaseKind::Postgres => {
                vec![("DATABASE_URL".into(), url(self.id, part, password.as_str()))]
            }
            DatabaseKind::Files => files_env(self.id, part, password.as_str())
                .into_iter()
                .map(|(key, value)| (key.into(), value))
                .collect(),
        }
    }
}
