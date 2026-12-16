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
