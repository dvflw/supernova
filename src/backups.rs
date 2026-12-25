//! Nightly database backups to the build bucket.
//!
//! The scheduler runs `pg_dump` in custom format (compressed), checks the
//! file reads back with `pg_restore --list`, uploads it to the build bucket
//! set up under Settings → Integrations (under `backups/`), and keeps the newest
//! `KEEP` of them. `supernova backup:restore <key> --force` puts one back.
//!
//! Telemetry that refills itself (container logs, usage samples, uptime
//! checks) is dumped as schema only, which keeps the file small.
//!
//! Connection details reach `pg_dump` through `PG*` environment variables,
//! never its command line, so a failure message can't carry the password.

use std::path::{Path, PathBuf};

use laravel::db::{self, FromRow, col, values};
use laravel::prelude::*;
use laravel::process::Process;
use laravel::time::Timestamp;

use crate::alerts::Firing;
use crate::storage::Bucket;

/// Where backups live in the bucket. Builds use other prefixes, and delete
/// their own objects.
pub const PREFIX: &str = "backups/";
/// Nightly backups kept: two weeks.
pub const KEEP: usize = 14;
/// An alert opens when the newest good backup is older than this.
pub const STALE_HOURS: i64 = 26;
/// Tables whose rows aren't worth restoring.
pub const SCHEMA_ONLY: [&str; 4] = [
    "site_logs",
    "container_metrics",
    "host_metrics",
    "uptime_checks",
];

#[derive(Debug, Clone, serde::Serialize, FromRow)]
pub struct Backup {
    pub id: i64,
    pub key: String,
    pub status: String,
    pub bytes: Option<i64>,
    pub error: Option<String>,
    pub started_at: Timestamp,
    pub finished_at: Option<Timestamp>,
    /// Where the backup is, when that's not the bucket in use now.
    pub stored_in: Option<String>,
}

/// The `PG*` variables for `DATABASE_URL`.
pub fn connection_env(url: &str) -> Result<Vec<(String, String)>, String> {
    let parsed = url::Url::parse(url).map_err(|_| "DATABASE_URL isn't a valid URL.".to_string())?;
    if !matches!(parsed.scheme(), "postgres" | "postgresql") {
        return Err("Backups need a Postgres database.".into());
    }
    let mut env = vec![
        (
            "PGHOST".to_string(),
            parsed.host_str().unwrap_or("127.0.0.1").to_string(),
        ),
        (
            "PGPORT".to_string(),
            parsed.port().unwrap_or(5432).to_string(),
        ),
        (
            "PGDATABASE".to_string(),
            decode(parsed.path().trim_start_matches('/')),
        ),
    ];
    if !parsed.username().is_empty() {
        env.push(("PGUSER".into(), decode(parsed.username())));
    }
    if let Some(password) = parsed.password() {
        env.push(("PGPASSWORD".into(), decode(password)));
    }
    for (name, value) in parsed.query_pairs() {
        if name == "sslmode" {
            env.push(("PGSSLMODE".into(), value.into_owned()));
        }
    }
    Ok(env)
}

fn decode(text: &str) -> String {
    percent_encoding::percent_decode_str(text)
        .decode_utf8_lossy()
        .into_owned()
}

fn database_name(url: &str) -> Result<String, String> {
    Ok(connection_env(url)?
        .into_iter()
        .find(|(name, _)| name == "PGDATABASE")
        .map(|(_, value)| value)
        .unwrap_or_default())
}

/// The connection string the app itself uses.
#[derive(Clone, laravel::config::Section)]
pub struct DatabaseUrl {
    #[env("DATABASE_URL")]
    pub url: Option<String>,
}

pub fn database_url() -> Result<String, String> {
    laravel::config()
        .section::<DatabaseUrl>()
        .url
        .clone()
        .filter(|url| !url.is_empty())
        .ok_or_else(|| "DATABASE_URL isn't set.".to_string())
}

/// A temporary file of its own, so two backups (the nightly one and "Back up
/// now") never share one.
fn scratch_file(name: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("supernova-{}-{n}-{name}", std::process::id()))
}

/// Dumps the database at `url` into `path`.
pub async fn dump(url: &str, path: &Path) -> Result<(), String> {
    let mut args = vec![
        "pg_dump".to_string(),
        "--format=custom".into(),
        "--no-owner".into(),
        "--no-privileges".into(),
        format!("--file={}", path.display()),
    ];
    args.extend(
        SCHEMA_ONLY
            .iter()
            .map(|table| format!("--exclude-table-data={table}")),
    );
    run(Process::new(args), url, "pg_dump").await?;
    // A file that doesn't list back isn't a backup.
    run(
        Process::new([
            "pg_restore".to_string(),
            "--list".into(),
            path.display().to_string(),
        ]),
        url,
        "pg_restore --list",
    )
    .await
}

/// Replaces the database at `url` with the dump at `path`, in one
/// transaction: a restore that fails changes nothing.
pub async fn restore_file(url: &str, path: &Path) -> Result<(), String> {
    let args = [
        "pg_restore".to_string(),
        "--clean".into(),
        "--if-exists".into(),
        "--no-owner".into(),
        "--no-privileges".into(),
        "--single-transaction".into(),
        "--exit-on-error".into(),
        // The name only; the rest comes from the PG* variables.
        format!("--dbname={}", database_name(url)?),
        path.display().to_string(),
    ];
    run(Process::new(args), url, "pg_restore").await
}

async fn run(process: Process, url: &str, what: &str) -> Result<(), String> {
    let result = process
        .envs(connection_env(url)?)
        .timeout(30.minutes())
        .run()
        .await
        .map_err(|error| format!("Couldn't run {what}: {error}"))?;
    if result.successful() {
        return Ok(());
    }
    let error = result.error_output();
    let tail: Vec<&str> = error.lines().rev().take(5).collect();
    let tail: Vec<&str> = tail.into_iter().rev().collect();
    Err(format!("{what} failed: {}", tail.join(" ").trim()))
}

/// Held while a backup picks its bucket and while the bucket changes, so
/// every backup's row says where it really went.
const BUCKET_LOCK: &str = "backup-bucket";

/// Backs the database up now, if there's a bucket. Returns the backup's row, or
/// `None` without a bucket.
pub async fn run_now() -> laravel::Result<Option<Backup>> {
    let begun = crate::support::exclusive(BUCKET_LOCK, begin()).await?;
    let Some((bucket, id, key)) = begun else {
        return Ok(None);
    };

    let path = scratch_file("backup.dump");
    let outcome = back_up(&bucket, &key, &path).await;
    let _ = std::fs::remove_file(&path);
    let finished = laravel::now().timestamp();
    match outcome {
        Ok(bytes) => {
            db::table("backups")
                .filter(col("id").eq(id))
                .update(values! { status: "done", bytes: bytes, finished_at: finished, updated_at: finished })
                .await?;
            prune(&bucket).await?;
        }
        Err(error) => {
            tracing::warn!(%error, "database backup failed");
            db::table("backups")
                .filter(col("id").eq(id))
                .update(values! { status: "failed", error: error, finished_at: finished, updated_at: finished })
                .await?;
        }
    }
    find(id).await
}

/// Picks the bucket for a backup and notes that it's running. Returns the
/// bucket, the row's ID and the key.
async fn begin() -> laravel::Result<Option<(Bucket, i64, String)>> {
    let Some(bucket) = crate::integrations::get::<Bucket>().await? else {
        return Ok(None);
    };
    let now = laravel::now();
    let key = format!("{PREFIX}supernova-{}.dump", now.format("%Y-%m-%d-%H%M%S"));
    let id: i64 = db::table("backups")
        .insert_get_id(
            values! {
                key: key.clone(), status: "running", started_at: now.timestamp(),
                created_at: now.timestamp(), updated_at: now.timestamp(),
            },
            "id",
        )
        .await?;
    Ok(Some((bucket, id, key)))
}

async fn back_up(bucket: &Bucket, key: &str, path: &Path) -> Result<i64, String> {
    dump(&database_url()?, path).await?;
    let bytes = std::fs::metadata(path)
        .map(|meta| meta.len() as i64)
        .unwrap_or(0);
    bucket
        .upload(key, path)
        .await
        .map_err(|error| format!("Couldn't upload the backup: {error}"))?;
    Ok(bytes)
}

async fn find(id: i64) -> laravel::Result<Option<Backup>> {
    db::table("backups").filter(col("id").eq(id)).first().await
}

/// The newest backups, newest first.
pub async fn latest(limit: u64) -> laravel::Result<Vec<Backup>> {
    db::table("backups")
        .order_by(col("started_at").desc())
        .order_by(col("id").desc())
        .limit(limit)
        .get()
        .await
}

/// Deletes all but the newest `KEEP` good backups, from the bucket and here, and
/// failed attempts older than the oldest kept.
async fn prune(bucket: &Bucket) -> laravel::Result<()> {
    let done: Vec<Backup> = db::table("backups")
        .filter(col("status").eq("done"))
        .order_by(col("started_at").desc())
        .order_by(col("id").desc())
        .get()
        .await?;
    for old in done.iter().skip(KEEP) {
        // One in a bucket Supernova no longer uses is only forgotten here.
        // Keep the row until the provider confirms, so the next run tries again.
        if old.stored_in.is_none()
            && let Err(error) = bucket.delete_confirmed(&old.key).await
        {
            tracing::warn!(key = %old.key, %error, "couldn't delete an old backup");
            continue;
        }
        db::table("backups")
            .filter(col("id").eq(old.id))
            .delete()
            .await?;
    }
    if let Some(oldest) = done.iter().take(KEEP).next_back() {
        db::table("backups")
            .filter(col("status").eq("failed"))
            .filter(col("started_at").lt(oldest.started_at))
            .delete()
            .await?;
    }
    Ok(())
}

/// Switches to the bucket `to`, or to none. Returns the bucket used before.
pub async fn switch_bucket(
    to: Option<&Bucket>,
    by: Option<&crate::models::User>,
) -> laravel::Result<Option<Bucket>> {
    crate::support::exclusive(BUCKET_LOCK, async {
        let from = crate::integrations::get::<Bucket>().await?;
        match to {
            Some(to) => crate::integrations::save(to, by).await?,
            None => crate::integrations::remove::<Bucket>(by).await?,
        }
        bucket_changed(from.as_ref(), to).await?;
        Ok(from)
    })
    .await
}

/// Notes that Supernova now uses the bucket `to` (or none) instead of
/// `from`, so the backups left in `from` say where they are. Ones already in
/// `to`, from an earlier switch, are in reach again.
async fn bucket_changed(from: Option<&Bucket>, to: Option<&Bucket>) -> laravel::Result<()> {
    let (from, to) = (from.map(Bucket::place), to.map(Bucket::place));
    if from == to {
        return Ok(());
    }
    db::query!(
        "update backups set stored_in = case
             when stored_in is null then {from}::text
             when stored_in = {to}::text then null
             else stored_in end"
    )
    .update()
    .await?;
    Ok(())
}

/// Downloads `key` and restores it over the database.
pub async fn restore(key: &str) -> laravel::Result<Result<(), String>> {
    let Some(bucket) = crate::integrations::get::<Bucket>().await? else {
        return Ok(Err(
            "There's no build bucket under Settings → Integrations.".into(),
        ));
    };
    if !key.starts_with(PREFIX) || key.contains("..") {
        return Ok(Err(format!("Backups are under {PREFIX}.")));
    }
    let backup: Option<Backup> = db::table("backups")
        .filter(col("key").eq(key))
        .first()
        .await?;
    if let Some(place) = backup.and_then(|backup| backup.stored_in) {
        return Ok(Err(format!(
            "That backup is in {place}. Switch to that bucket under Settings → Integrations first."
        )));
    }
    let path = scratch_file("restore.dump");
    let outcome = match bucket.download(key, &path).await {
        Ok(()) => match database_url() {
            Ok(url) => restore_file(&url, &path).await,
            Err(error) => Err(error),
        },
        Err(error) => Err(format!("Couldn't download {key}: {error}")),
    };
    let _ = std::fs::remove_file(&path);
    Ok(outcome)
}

/// The backup alert, when there's a bucket: the last attempt failed, or there's
/// been no good backup for `STALE_HOURS`. Nothing fires before the first
/// attempt, so a fresh install stays quiet until the first night.
pub async fn firing() -> laravel::Result<Option<Firing>> {
    if crate::integrations::get::<Bucket>().await?.is_none() {
        return Ok(None);
    }
    let latest = latest(1).await?;
    let Some(last) = latest.first() else {
        return Ok(None);
    };
    let good: Option<Backup> = db::table("backups")
        .filter(col("status").eq("done"))
        .order_by(col("started_at").desc())
        .first()
        .await?;
    let stale_since = laravel::now().minus(STALE_HOURS.hours()).timestamp();
    let summary = if last.status == "failed" {
        format!(
            "The last database backup failed: {}",
            last.error.as_deref().unwrap_or("no reason given.")
        )
    } else if good
        .as_ref()
        .is_none_or(|good| good.started_at < stale_since)
    {
        format!("There's been no good database backup for over {STALE_HOURS} hours.")
    } else {
        return Ok(None);
    };
    Ok(Some(Firing {
        key: "host:backup".into(),
        site_id: None,
        kind: "backup",
        title: "Database backup failing".into(),
        summary: format!("{summary} Settings → Server lists recent backups."),
        value: 1.0,
    }))
}
