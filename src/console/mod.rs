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

    schedule
        .call(clean_up_build_machines)
        .name("build-machines")
        .every_ten_minutes()
        .without_overlapping();
}

/// Builds stop after 15 minutes, so a build machine older than 40 minutes
/// belongs to a worker that died before it could delete it.
pub async fn clean_up_build_machines() -> laravel::Result<()> {
    let Some(settings) = laravel::config()
        .section::<crate::build::BuildConfig>()
        .microvm
        .clone()
    else {
        return Ok(());
    };
    let vms = crate::microvm::MicroVms::new(settings);
    let deleted = crate::microvm::delete_stale(&vms, 40).await?;
    if deleted > 0 {
        tracing::warn!(deleted, "deleted leftover build MicroVMs");
    }
    Ok(())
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
