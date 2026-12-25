//! Stopping deployments before they go live: by hand, or because a newer
//! commit replaces them.

use laravel::db::{self, any, col, values};

use crate::models::{Deployment, DeploymentStatus};

/// What `error` starts with on a deployment that wasn't built because its
/// commit changed nothing the site watches. Lists keep those apart.
pub const SKIPPED: &str = "Skipped: ";

/// Stops the deployments of the same site (and pull request) that `newer`
/// replaces. A production build that already started finishes, so a busy
/// branch still ships; a preview's stops, since only its last commit
/// matters.
pub async fn replace_older(newer: &Deployment) -> laravel::Result<()> {
    let older = Deployment::query()
        .filter(Deployment::site_id.eq(newer.site_id))
        .filter(Deployment::id.lt(newer.id))
        .filter(Deployment::cancelled_at.is_null())
        // A rollback is someone's choice and takes seconds.
        .filter(Deployment::trigger.is_in(["push", "preview", "redeploy", "first"]));
    let older = match newer.pull_request {
        Some(number) => older
            .filter(Deployment::pull_request.eq(number))
            .filter(any([
                Deployment::status.eq(DeploymentStatus::Queued),
                Deployment::status.eq(DeploymentStatus::Building),
            ])),
        None => older
            .filter(Deployment::pull_request.is_null())
            .filter(Deployment::status.eq(DeploymentStatus::Queued)),
    };
    let short: String = newer.commit_sha.chars().take(7).collect();
    let ids: Vec<i64> = older.pluck(Deployment::id).await?;
    for id in ids {
        stop(id, &format!("Replaced by a newer commit, {short}.")).await?;
    }
    Ok(())
}

/// Stops a deployment that's still queued or building, keeping `why` for
/// its page. Returns whether it was. The worker notices within a few seconds
/// and deletes the build machine.
pub async fn stop(deployment_id: i64, why: &str) -> laravel::Result<bool> {
    let now = laravel::now().timestamp();
    // In one statement, so a build that goes live meanwhile isn't touched.
    let stopped = db::table("deployments")
        .filter(col("id").eq(deployment_id))
        .filter(col("cancelled_at").is_null())
        .filter(col("status").is_in([DeploymentStatus::Queued, DeploymentStatus::Building]))
        .update(values! {
            status: DeploymentStatus::Cancelled,
            cancelled_at: now,
            finished_at: now,
            error: why,
        })
        .await?;
    Ok(stopped > 0)
}

/// Whether the deployment was stopped, or its pull request closed.
pub async fn stopped(deployment_id: i64) -> laravel::Result<bool> {
    db::table("deployments")
        .filter(col("id").eq(deployment_id))
        .filter(col("cancelled_at").is_not_null())
        .exists()
        .await
}

/// Whether a newer commit of the site is already live, which this
/// deployment must not replace. Builds run two at a time, so an older one
/// can finish last. Rolling back doesn't count: a build that finishes after
/// it still goes live.
pub async fn overtaken(deployment: &Deployment) -> laravel::Result<bool> {
    if deployment.pull_request.is_some() || deployment.trigger == "rollback" {
        return Ok(false);
    }
    Deployment::query()
        .filter(Deployment::site_id.eq(deployment.site_id))
        .filter(Deployment::id.gt(deployment.id))
        .filter(Deployment::pull_request.is_null())
        .filter(Deployment::status.eq(DeploymentStatus::Ready))
        .filter(Deployment::trigger.is_in(["push", "redeploy", "first"]))
        .exists()
        .await
}
