//! Each site's build cache in the build bucket: its package manager's downloads and its
//! framework's own cache. The build machine restores it before installing and
//! saves it after building, through signed links (`deploy/builder/sn-build`).
//! Builds on this server keep it in a Docker volume instead.
//!
//! Previews keep a cache of their own and only read production's, so code
//! from a pull request can't change what production builds with.

use laravel::db::{self, FromRow, col, values};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::integrations::{FromEnv, Service};
use crate::models::Deployment;
use crate::storage::Bucket;

/// How long caches stay, picked by an admin under Settings → Integrations.
/// It covers the bucket's caches and the ones on this server.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Settings {
    /// Days a cache stays after the last build that used it.
    pub keep_days: i64,
}

/// What an admin can pick for `keep_days`.
pub const KEEP_DAYS: [i64; 4] = [7, 14, 30, 90];

impl Default for Settings {
    fn default() -> Self {
        Self { keep_days: 30 }
    }
}

impl Service for Settings {
    const NAME: &'static str = "build-caches";

    fn from_env(_: &FromEnv) -> Option<Self> {
        None
    }
}

/// The saved settings, or the defaults.
pub async fn settings() -> laravel::Result<Settings> {
    Ok(crate::integrations::get().await?.unwrap_or_default())
}

/// Caches last used before this are deleted.
async fn cutoff() -> laravel::Result<Timestamp> {
    let days = settings().await?.keep_days;
    Ok(laravel::now().minus(days.days()).timestamp())
}

/// Where a build reads and writes its cache.
pub struct Cache {
    /// Keys to read from, the first that exists.
    pub read: Vec<String>,
    pub write: String,
}

fn key(site_id: i64, kind: &str) -> String {
    format!("build-caches/{site_id}/{kind}.tar.zst")
}

/// The deployment's cache. One that asked for a fresh build reads nothing
/// and starts the cache over.
pub async fn of(deployment: &Deployment) -> laravel::Result<Cache> {
    let site = deployment.site_id;
    let (own, fallback) = match deployment.pull_request {
        Some(_) => (key(site, "preview"), Some(key(site, "production"))),
        None => (key(site, "production"), None),
    };
    let now = laravel::now().timestamp();
    db::table("build_caches")
        .upsert(
            values! { site_id: site, key: own.as_str(), used_at: now },
            ["key"],
            ["used_at"],
        )
        .await?;
    let read = if deployment.no_cache {
        Vec::new()
    } else {
        std::iter::once(own.clone()).chain(fallback).collect()
    };
    Ok(Cache { read, write: own })
}

/// The keys of the caches worth keeping.
pub async fn in_use() -> laravel::Result<Vec<String>> {
    #[derive(FromRow)]
    struct Row {
        key: String,
    }
    let cutoff = cutoff().await?;
    let rows: Vec<Row> = db::query!(
        "select c.key from build_caches c join sites s on s.id = c.site_id
          where c.used_at >= {cutoff}"
    )
    .select_as()
    .await?;
    Ok(rows.into_iter().map(|row| row.key).collect())
}

/// Deletes the caches of deleted sites and those no build has used
/// for the days an admin picked. Returns how many went.
pub async fn prune() -> laravel::Result<usize> {
    #[derive(FromRow)]
    struct Row {
        id: i64,
        key: String,
    }
    let Some(bucket) = crate::integrations::get::<Bucket>().await? else {
        return Ok(0);
    };
    let cutoff = cutoff().await?;
    let rows: Vec<Row> = db::query!(
        "select c.id, c.key from build_caches c left join sites s on s.id = c.site_id
          where s.id is null or c.used_at < {cutoff}"
    )
    .select_as()
    .await?;
    let mut deleted = 0;
    for row in rows {
        match bucket.delete_confirmed(&row.key).await {
            Ok(()) => {
                db::table("build_caches")
                    .filter(col("id").eq(row.id))
                    .delete()
                    .await?;
                deleted += 1;
            }
            Err(error) => tracing::warn!(key = row.key, %error, "couldn't delete a build cache"),
        }
    }
    Ok(deleted)
}
