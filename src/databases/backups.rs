//! Backups of project databases: production's data every night, and whenever
//! someone asks. They go to the build bucket, or without one, to this
//! server's own disk, where they're lost with the server.

use std::path::{Path, PathBuf};

use laravel::db::{self, FromRow, col, values};
use laravel::model::update;
use laravel::prelude::*;
use laravel::time::Timestamp;

use super::DatabaseHost;
use crate::alerts::Firing;
use crate::models::{DatabaseKind, DatabaseStatus, ProjectDatabase};
use crate::storage::Bucket;
use crate::support::exclusive;

const TABLE: &str = "project_database_backups";

/// How many good backups stay. Files change less than data, and each backup
/// has all of them.
pub const fn keep(kind: DatabaseKind) -> usize {
    match kind {
        DatabaseKind::Postgres => 7,
        DatabaseKind::Files => 3,
    }
}

#[derive(Debug, Clone, serde::Serialize, FromRow)]
pub struct Backup {
    pub id: i64,
    pub project_database_id: i64,
    #[serde(skip)]
    pub key: String,
    /// The bucket's address, or nothing for this server's disk.
    pub stored_in: Option<String>,
    pub status: String,
    pub bytes: Option<i64>,
    pub error: Option<String>,
    pub started_at: Timestamp,
    pub finished_at: Option<Timestamp>,
}

/// Where a backup without a bucket is. The `runtime` and `builder` containers
/// share the folder.
fn on_disk(key: &str) -> PathBuf {
    laravel::config().app.storage_path(format!("app/{key}"))
}

/// A file of its own for each dump on its way in or out.
fn scratch(id: i64) -> PathBuf {
    std::env::temp_dir().join(format!(
        "supernova-database-{id}-{}.dump",
        &super::new_password()[..8]
    ))
}

/// The databases' backups, newest first.
pub async fn of(database_ids: Vec<i64>) -> laravel::Result<Vec<Backup>> {
    db::table(TABLE)
        .filter(col("project_database_id").is_in(database_ids))
        .order_by(col("started_at").desc())
        .order_by(col("id").desc())
        .get()
        .await
}

/// Backs the database up now.
pub async fn run(id: i64) -> laravel::Result<()> {
    exclusive(&super::lock(id), make(id, None)).await
}

/// Backs up what a restore is about to replace, and keeps the backup it's
/// about to use.
pub async fn before_restore(id: i64, backup_id: i64) -> laravel::Result<()> {
    exclusive(&super::lock(id), make(id, Some(backup_id))).await
}

async fn make(id: i64, spare: Option<i64>) -> laravel::Result<()> {
    let Some(database) = ProjectDatabase::find(id).await? else {
        return Ok(());
    };
    if database.ready_at.is_none() || database.status == DatabaseStatus::Removing {
        return Ok(());
    }
    let bucket = crate::integrations::get::<Bucket>().await?;
    let now = laravel::now();
    // Two backups can start in the same second, and mustn't share a file.
    let key = format!(
        "{}databases/{id}/{}-{}.dump",
        crate::backups::PREFIX,
        now.format("%Y-%m-%d-%H%M%S"),
        &super::new_password()[..8]
    );
    let started = now.timestamp();
    let backup: i64 = db::table(TABLE)
        .insert_get_id(
            values! {
                project_database_id: id, key: key.clone(), stored_in: bucket.as_ref().map(Bucket::place),
                status: "running", started_at: started, created_at: started, updated_at: started,
            },
            "id",
        )
        .await?;

    let path = scratch(id);
    let outcome = write(&database, bucket.as_ref(), &key, &path).await;
    let _ = tokio::fs::remove_file(&path).await;
    let finished = laravel::now().timestamp();
    let row = db::table(TABLE).filter(col("id").eq(backup));
    match outcome {
        Ok(bytes) => {
            row.update(values! { status: "done", bytes: bytes, finished_at: finished, updated_at: finished })
                .await?;
            prune(&database, bucket.as_ref(), spare).await
        }
        Err(error) => {
            row.update(values! { status: "failed", error: error.to_string(), finished_at: finished, updated_at: finished })
                .await?;
            Err(error)
        }
    }
}

async fn write(
    database: &ProjectDatabase,
    bucket: Option<&Bucket>,
    key: &str,
    path: &Path,
) -> laravel::Result<i64> {
    let host = laravel::resolve::<dyn DatabaseHost>().await?;
    host.dump(&database.spec(), path).await?;
    let bytes = tokio::fs::metadata(path).await?.len() as i64;
    match bucket {
        Some(bucket) => bucket.upload(key, path).await?,
        None => {
            let target = on_disk(key);
            if let Some(folder) = target.parent() {
                tokio::fs::create_dir_all(folder).await?;
            }
            tokio::fs::copy(path, target).await?;
        }
    }
    if let Some(mut database) = ProjectDatabase::find(database.id).await? {
        let size = host.size(&database.spec()).await?;
        update!(database {
            size_bytes: Some(size)
        })
        .await?;
    }
    Ok(bytes)
}

/// Deletes a backup's file. False when it's in a bucket out of reach, or the
/// provider didn't confirm.
async fn delete_file(backup: &Backup, bucket: Option<&Bucket>) -> laravel::Result<bool> {
    let Some(place) = &backup.stored_in else {
        return match tokio::fs::remove_file(on_disk(&backup.key)).await {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
            Err(error) => Err(error.into()),
        };
    };
    match bucket.filter(|bucket| bucket.place() == *place) {
        Some(bucket) => match bucket.delete_confirmed(&backup.key).await {
            Ok(()) => Ok(true),
            Err(error) => {
                tracing::warn!(key = %backup.key, %error, "couldn't delete a database backup");
                Ok(false)
            }
        },
        None => Ok(false),
    }
}

/// Deletes all but the newest few good backups, and failed attempts from
/// before those. One in a bucket Supernova no longer uses is only forgotten.
async fn prune(
    database: &ProjectDatabase,
    bucket: Option<&Bucket>,
    spare: Option<i64>,
) -> laravel::Result<()> {
    let all = of(vec![database.id]).await?;
    let mut good = 0;
    for backup in all {
        if good < keep(database.kind) {
            good += usize::from(backup.status == "done");
            continue;
        }
        if spare == Some(backup.id) {
            continue;
        }
        let elsewhere = backup
            .stored_in
            .as_ref()
            .is_some_and(|place| bucket.is_none_or(|bucket| bucket.place() != *place));
        if backup.status != "done" || elsewhere || delete_file(&backup, bucket).await? {
            db::table(TABLE)
                .filter(col("id").eq(backup.id))
                .delete()
                .await?;
        }
    }
    Ok(())
}

/// Deletes the files of every backup of a database that's going away.
pub(super) async fn forget(id: i64) -> laravel::Result<()> {
    let bucket = crate::integrations::get::<Bucket>().await?;
    for backup in of(vec![id]).await? {
        if backup.status == "done" && !delete_file(&backup, bucket.as_ref()).await? {
            tracing::warn!(
                key = %backup.key,
                stored_in = backup.stored_in.as_deref().unwrap_or_default(),
                "a deleted database's backup is still there"
            );
        }
    }
    Ok(())
}

/// Puts a backup back in place of production's data.
pub async fn restore(id: i64, backup_id: i64) -> laravel::Result<()> {
    exclusive(&super::lock(id), async {
        let Some(mut database) = ProjectDatabase::find(id).await? else {
            return Ok(());
        };
        let backup: Option<Backup> = db::table(TABLE)
            .filter(col("id").eq(backup_id))
            .filter(col("project_database_id").eq(id))
            .filter(col("status").eq("done"))
            .first()
            .await?;
        let Some(backup) = backup else {
            return Err(laravel::Error::msg("That backup isn't there anymore."));
        };
        let path = scratch(id);
        let host = laravel::resolve::<dyn DatabaseHost>().await?;
        let outcome = match fetch(&backup, &path).await {
            Ok(()) => host.restore(&database.spec(), &path).await,
            Err(error) => Err(error),
        };
        let _ = tokio::fs::remove_file(&path).await;
        outcome?;
        update!(database {
            status: DatabaseStatus::Ready,
            error: None,
        })
        .await?;
        Ok(())
    })
    .await
}

async fn fetch(backup: &Backup, path: &Path) -> laravel::Result<()> {
    let Some(place) = &backup.stored_in else {
        tokio::fs::copy(on_disk(&backup.key), path)
            .await
            .map_err(|_| laravel::Error::msg("That backup's file isn't on this server anymore."))?;
        return Ok(());
    };
    match crate::integrations::get::<Bucket>().await? {
        Some(bucket) if bucket.place() == *place => bucket.download(&backup.key, path).await,
        _ => Err(laravel::Error::msg(format!(
            "That backup is in {place}. Switch to that bucket under Settings → Integrations first."
        ))),
    }
}

/// An alert for each database whose last backup failed, or that went without
/// a good one for too long. A new database may still wait for its first.
pub async fn firing() -> laravel::Result<Vec<Firing>> {
    let since = laravel::now()
        .minus(crate::backups::STALE_HOURS.hours())
        .timestamp();
    let databases = ProjectDatabase::query()
        .filter(ProjectDatabase::ready_at.is_not_null())
        .filter(ProjectDatabase::status.ne(DatabaseStatus::Removing))
        .get()
        .await?;
    let backups = of(databases.iter().map(|database| database.id).collect()).await?;
    let mut firing = Vec::new();
    for database in databases {
        let mut own = backups
            .iter()
            .filter(|backup| backup.project_database_id == database.id);
        let last = own.clone().find(|backup| backup.status != "running");
        let fresh = own.any(|backup| backup.status == "done" && backup.started_at >= since);
        let why = match last {
            Some(last) if last.status == "failed" => {
                last.error.clone().unwrap_or("no reason given.".into())
            }
            _ if fresh || database.ready_at.is_some_and(|ready| ready >= since) => continue,
            _ => format!("none for over {} hours.", crate::backups::STALE_HOURS),
        };
        let project = crate::models::Project::find(database.project_id).await?;
        let project = project.map(|project| project.name).unwrap_or_default();
        firing.push(Firing {
            key: format!("host:database-backup:{}", database.id),
            site_id: None,
            kind: "backup",
            title: format!(
                "Backups of {project}'s {} are failing",
                database.kind.noun()
            ),
            summary: format!(
                "The last backup of {project}'s {}: {why}",
                database.kind.noun()
            ),
            value: 1.0,
        });
    }
    Ok(firing)
}
