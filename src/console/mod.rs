//! Console commands and the schedule. The droplet's `scheduler` container
//! runs `schedule:work`.

use laravel::console::{Console, command};
use laravel::schedule::{self, Schedule};

#[schedule::tasks]
fn schedule(schedule: &mut Schedule) {
    // 09:00 UTC is early morning in the US, before anyone is editing DNS.
    schedule
        .call(check_dns_drift)
        .name("dns-drift")
        .daily_at("09:00")
        .without_overlapping();

    // Ten past, so Cloudflare has counted most of the hour that just ended.
    schedule
        .call(sync_site_traffic)
        .name("site-traffic")
        .hourly_at(10)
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
        .call(prune_uptime_checks)
        .name("uptime-prune")
        .daily_at("04:40")
        .without_overlapping();

    schedule
        .call(prune_site_logs)
        .name("site-logs-prune")
        .hourly_at(20)
        .without_overlapping();

    schedule
        .call(clean_up_build_machines)
        .name("build-machines")
        .every_ten_minutes()
        .without_overlapping();
}

/// Builds stop after 15 minutes, so a build machine older than 40 minutes
/// belongs to a worker that died before it could delete it.
pub async fn clean_up_build_machines() -> laravel::Result<()> {
    let Some(settings) = crate::integrations::get::<crate::microvm::Settings>().await? else {
        return Ok(());
    };
    let vms = crate::microvm::MicroVms::new(settings);
    let deleted = crate::microvm::delete_stale(&vms, 40).await?;
    if deleted > 0 {
        tracing::warn!(deleted, "deleted leftover build MicroVMs");
    }
    Ok(())
}

pub async fn sync_site_traffic() -> laravel::Result<()> {
    crate::traffic::sync_all().await
}

pub async fn prune_site_traffic() -> laravel::Result<()> {
    let deleted = crate::traffic::prune().await?;
    if deleted > 0 {
        tracing::info!(deleted, "pruned site traffic older than 13 months");
    }
    Ok(())
}

/// Copy the latest site traffic from Cloudflare now instead of at ten past.
#[command("traffic:sync")]
pub async fn sync_traffic(console: &mut Console) -> laravel::Result<()> {
    crate::traffic::sync_all().await?;
    console.success("Copied the latest traffic for every site with a domain.");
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

/// Copy Next.js site containers' logs into Postgres every few seconds, for
/// the dashboard's search and live tail. Runs as the `logs` service.
#[command("logs:collect")]
pub async fn collect_logs(console: &mut Console) -> laravel::Result<()> {
    let source = crate::runtime::docker::DockerLogs::connect()?;
    let mut collector = crate::logs::Collector::new(source);
    console.info("Copying site container logs every 3 seconds.");
    loop {
        if let Err(error) = collector.collect().await {
            tracing::warn!(%error, "couldn't copy container logs");
        }
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    }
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
