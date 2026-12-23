//! Each site's build cache in the build bucket: its package manager's downloads and its
//! framework's own cache. The build machine restores it before installing and
//! saves it after building, through signed links (`deploy/builder/sn-build`).
//!
//! Previews keep a cache of their own and only read production's, so code
//! from a pull request can't change what production builds with.

use laravel::db::{self, FromRow, col, values};
use laravel::prelude::*;

use crate::models::Deployment;
use crate::storage::Bucket;

/// A cache nothing has built with for this long is deleted.
const KEEP_DAYS: i64 = 30;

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

/// Deletes the caches of deleted sites and those nothing used for a month.
/// Returns how many went.
pub async fn prune() -> laravel::Result<usize> {
    #[derive(FromRow)]
    struct Row {
        id: i64,
        key: String,
    }
    let Some(bucket) = crate::integrations::get::<Bucket>().await? else {
        return Ok(0);
    };
    let cutoff = laravel::now().minus(KEEP_DAYS.days()).timestamp();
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
