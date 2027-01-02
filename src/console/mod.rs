//! Console commands and the schedule. The droplet's `scheduler` container
//! runs `schedule:work`.

use laravel::console::{Console, command};
use laravel::schedule::{self, Schedule};

use crate::models::ProjectDatabase;
use crate::workflows::BackUpProjectDatabase;

#[schedule::tasks]
fn schedule(schedule: &mut Schedule) {
    // 09:00 UTC is early morning in the US, before anyone is editing DNS.
    schedule
        .call(check_dns_drift)
        .name("dns-drift")
        .daily_at("09:00")
        .without_overlapping();

    // Before the DNS check, so it sees zones added since yesterday.
    schedule
        .call(refresh_cloud_accounts)
        .name("cloud-accounts")
        .daily_at("08:45")
        .without_overlapping();

    // Ten past, so Cloudflare has counted most of the hour that just ended.
    schedule
        .call(sync_site_traffic)
        .name("site-traffic")
        .hourly_at(10)
        .without_overlapping();

    schedule
        .call(sync_site_vitals)
        .name("site-vitals")
        .hourly_at(15)
        .without_overlapping();

    schedule
        .call(check_certificates)
        .name("certificates")
        .hourly_at(25)
        .without_overlapping();

    schedule
        .call(prune_site_traffic)
        .name("site-traffic-prune")
        .daily_at("04:30")
        .without_overlapping();

    schedule
        .call(check_uptime)
        .name("uptime")
        .every_minute()
        .without_overlapping();

    schedule
        .call(crate::connections::deliver_due)
        .name("connection-events")
        .every_minute()
        .without_overlapping();

    schedule
        .call(sweep_hosting)
        .name("hosting")
        .every_five_minutes()
        .without_overlapping();

    schedule
        .call(prune_uptime_checks)
        .name("uptime-prune")
        .daily_at("04:40")
        .without_overlapping();

    schedule
        .call(prune_metrics)
        .name("metrics-prune")
        .daily_at("04:50")
        .without_overlapping();

    schedule
        .call(prune_site_logs)
        .name("site-logs-prune")
        .hourly_at(20)
        .without_overlapping();

    schedule
        .call(check_alerts)
        .name("alerts")
        .every_five_minutes()
        .without_overlapping();

    schedule
        .call(prune_alerts)
        .name("alerts-prune")
        .daily_at("05:00")
        .without_overlapping();

    // After the 04:30 to 05:00 prunes, so the dump skips what they removed.
    schedule
        .call(back_up_database)
        .name("backup")
        .daily_at("05:15")
        .without_overlapping();

    schedule
        .call(back_up_project_databases)
        .name("database-backups")
        .daily_at("05:30")
        .without_overlapping();

    schedule
        .call(prune_build_caches)
        .name("build-caches")
        .daily_at("04:20")
        .without_overlapping();

    schedule
        .call(clean_up_build_files)
        .name("build-files")
        .daily_at("04:15")
        .without_overlapping();

    schedule
        .call(clean_up_build_machines)
        .name("build-machines")
        .every_ten_minutes()
        .without_overlapping();

    schedule
        .call(crate::oauth::prune)
        .name("oauth-prune")
        .daily_at("04:25")
        .without_overlapping();
}

/// Builds stop after 15 minutes, so a build machine older than 40 minutes
/// belongs to a worker that died before it could delete it.
pub async fn clean_up_build_machines() -> laravel::Result<()> {
    let deleted = crate::machines::delete_stale(40).await?;
    if deleted > 0 {
        tracing::warn!(deleted, "deleted leftover build machines");
    }
    Ok(())
}

/// Deletes files in the build bucket that a build couldn't delete itself.
pub async fn clean_up_build_files() -> laravel::Result<()> {
    crate::build::delete_leftovers().await?;
    Ok(())
}

/// Deletes build caches whose site is gone or that went unused too long.
pub async fn prune_build_caches() -> laravel::Result<()> {
    crate::build_cache::prune().await?;
    Ok(())
}

pub async fn back_up_database() -> laravel::Result<()> {
    crate::backups::run_now().await?;
    Ok(())
}

/// Asks for a backup of every project's database. One at a time, so they
/// don't all load the disk at once.
pub async fn back_up_project_databases() -> laravel::Result<()> {
    let databases = ProjectDatabase::query()
        .filter(ProjectDatabase::ready_at.is_not_null())
        .get()
        .await?;
    for database in databases {
        BackUpProjectDatabase {
            database_id: database.id,
            nightly: true,
        }
        .start()
        .await?;
    }
    Ok(())
}

/// Back the database up now.
#[command("backup:run")]
pub async fn backup_run(console: &mut Console) -> laravel::Result<()> {
    match crate::backups::run_now().await? {
        None => console
            .error("There's no build bucket. An admin can add one under Settings → Integrations."),
        Some(backup) if backup.status == "done" => console.success(format!(
            "Backed up to {} ({} KB).",
            backup.key,
            backup.bytes.unwrap_or(0) / 1024
        )),
        Some(backup) => console.error(backup.error.unwrap_or_default()),
    }
    Ok(())
}

/// List the newest database backups.
#[command("backup:list")]
pub async fn backup_list(console: &mut Console) -> laravel::Result<()> {
    for backup in crate::backups::latest(crate::backups::KEEP as u64 * 2).await? {
        console.line(format!(
            "{}  {}  {} KB",
            backup.key,
            backup.status,
            backup.bytes.unwrap_or(0) / 1024
        ));
    }
    Ok(())
}

/// Replace the database with a backup from the build bucket (its key from backup:list).
/// Stop the app, worker and scheduler first.
#[command("backup:restore")]
pub async fn backup_restore(
    console: &mut Console,
    /// The backup's key, such as backups/supernova-2026-12-17-051500.dump.
    key: String,
    /// Confirm that everything in the database now is replaced.
    #[arg(long)]
    force: bool,
) -> laravel::Result<()> {
    if !force {
        console.error("This replaces everything in the database. Run it again with --force.");
        return Ok(());
    }
    match crate::backups::restore(&key).await? {
        Ok(()) => console.success(format!(
            "Restored {key}. Run migrate next if it's older than this release."
        )),
        Err(error) => console.error(error),
    }
    Ok(())
}

pub async fn check_alerts() -> laravel::Result<()> {
    crate::alerts::check_all().await
}

pub async fn prune_alerts() -> laravel::Result<()> {
    crate::alerts::prune().await?;
    Ok(())
}

pub async fn sync_site_traffic() -> laravel::Result<()> {
    crate::traffic::sync_all().await
}

pub async fn sync_site_vitals() -> laravel::Result<()> {
    crate::vitals::sync_all().await
}

pub async fn check_certificates() -> laravel::Result<()> {
    crate::certificates::check_all().await
}

pub async fn prune_site_traffic() -> laravel::Result<()> {
    let deleted = crate::traffic::prune().await?;
    if deleted > 0 {
        tracing::info!(deleted, "pruned site traffic older than 13 months");
    }
    crate::vitals::prune().await?;
    Ok(())
}

/// Copy the latest site traffic from Cloudflare now instead of at ten past.
#[command("traffic:sync")]
pub async fn sync_traffic(console: &mut Console) -> laravel::Result<()> {
    crate::traffic::sync_all().await?;
    crate::vitals::sync_all().await?;
    console.success("Copied the latest traffic and Web Vitals for every site with a domain.");
    Ok(())
}

/// Tries again to take down what a deleted or moved site left online.
pub async fn sweep_hosting() -> laravel::Result<()> {
    crate::hosting::sweep_soon().await;
    Ok(())
}

pub async fn check_uptime() -> laravel::Result<()> {
    crate::uptime::check_all().await
}

pub async fn prune_uptime_checks() -> laravel::Result<()> {
    crate::uptime::prune().await?;
    Ok(())
}

pub async fn prune_site_logs() -> laravel::Result<()> {
    crate::logs::prune().await?;
    Ok(())
}

pub async fn prune_metrics() -> laravel::Result<()> {
    crate::metrics::prune().await?;
    Ok(())
}

/// Runs as the `monitor` service: copies site containers' logs into
/// Postgres every 3 seconds (for the logs page's search and live tail), and
/// samples the droplet's and every container's CPU and memory each minute.
#[command("monitor")]
pub async fn monitor(console: &mut Console) -> laravel::Result<()> {
    use crate::runtime::docker::{DockerLogs, DockerMetrics};
    use std::time::Duration;

    let mut collector = crate::logs::Collector::new(DockerLogs::connect()?);
    let mut sampler = crate::metrics::Sampler::new(DockerMetrics::connect()?);
    console.info("Copying site logs every 3 seconds and sampling usage every minute.");

    let logs = async {
        loop {
            if let Err(error) = collector.collect().await {
                tracing::warn!(%error, "couldn't copy container logs");
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    };
    let metrics = async {
        let mut every = tokio::time::interval(Duration::from_secs(60));
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            if let Err(error) = sampler.sample().await {
                tracing::warn!(%error, "couldn't sample usage");
            }
        }
    };
    tokio::join!(logs, metrics);
    Ok(())
}

/// Syncs each cloud account's zones and re-checks its token.
pub async fn refresh_cloud_accounts() -> laravel::Result<()> {
    crate::http::handlers::teams::cloud_accounts::refresh_all().await
}

pub async fn check_dns_drift() -> laravel::Result<()> {
    crate::dns_drift::check_all().await
}

/// Check every zone for DNS changes made outside Supernova.
#[command("dns:check-drift")]
pub async fn check_drift(console: &mut Console) -> laravel::Result<()> {
    crate::dns_drift::check_all().await?;
    console.success("Checked every zone. Changes are in each team's audit log.");
    Ok(())
}
