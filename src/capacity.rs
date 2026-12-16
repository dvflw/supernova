//! How much of the droplet's memory Next.js sites have claimed through
//! their plans, so a plan the droplet can't hold is refused up front.

use laravel::db::{self, col};
use serde::Serialize;

use crate::models::{Deployment, DeploymentStatus, Framework, Plan, Site};
use crate::runtime::MAX_PREVIEWS;

/// Memory kept for everything that isn't a site: Postgres, both Supernova
/// slots during a deploy, the worker, scheduler, builder and monitor,
/// Caddy, `cloudflared` and Docker itself (docs/architecture.md).
pub const PLATFORM_RESERVE_MB: i64 = 1024;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Capacity {
    /// The droplet's memory, from the latest host sample (none before the
    /// monitor has run).
    pub total_mb: Option<i64>,
    /// What's left for production containers after the platform and the
    /// previews (each on the small plan).
    pub available_mb: Option<i64>,
    /// The plans of every Next.js site that's live, across all teams.
    pub committed_mb: i64,
    pub sites: Vec<Claim>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Claim {
    pub site_id: i64,
    pub name: String,
    pub plan: Plan,
    pub memory_mb: i64,
}

pub async fn capacity() -> laravel::Result<Capacity> {
    let total: Option<i64> = db::table("host_metrics")
        .order_by(col("sampled_at").desc())
        .value("memory_total")
        .await?;
    let total_mb = total.map(|bytes| bytes / (1024 * 1024));

    let live: Vec<i64> = Deployment::query()
        .filter(Deployment::pull_request.is_null())
        .filter(Deployment::status.eq(DeploymentStatus::Ready))
        .pluck(Deployment::site_id)
        .await?;
    let sites = Site::query()
        .filter(Site::framework.eq(Framework::Nextjs))
        .filter(Site::id.is_in(&live))
        .order_by(Site::name.asc())
        .get()
        .await?;

    let sites: Vec<Claim> = sites
        .into_iter()
        .map(|site| Claim {
            site_id: site.id,
            name: site.name,
            plan: site.plan,
            memory_mb: site.plan.resources().memory_mb,
        })
        .collect();
    let previews_mb = MAX_PREVIEWS as i64 * Plan::Small.resources().memory_mb;

    Ok(Capacity {
        total_mb,
        available_mb: total_mb.map(|total| (total - PLATFORM_RESERVE_MB - previews_mb).max(0)),
        committed_mb: sites.iter().map(|claim| claim.memory_mb).sum(),
        sites,
    })
}

impl Capacity {
    /// Whether moving `site_id` to `plan` still fits. Shrinking always
    /// fits, and so does anything before the droplet's size is known.
    pub fn fits(&self, site_id: i64, current: Plan, plan: Plan) -> bool {
        let wanted = plan.resources().memory_mb;
        let now = current.resources().memory_mb;
        let Some(available) = self.available_mb else {
            return true;
        };
        if wanted <= now {
            return true;
        }
        let others: i64 = self
            .sites
            .iter()
            .filter(|claim| claim.site_id != site_id)
            .map(|claim| claim.memory_mb)
            .sum();
        others + wanted <= available
    }
}
