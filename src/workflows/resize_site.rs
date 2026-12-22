//! `ResizeSite`: applies a Next.js site's plan to its running production
//! container in place, without a restart. It runs on the `runtime` queue
//! because only the builder and runtime containers can reach Docker.

use laravel::queue::Queueable;
use laravel::workflow::Run;

use crate::hosting::site_lock;
use crate::models::{Framework, Site};
use crate::runtime::RuntimeDriver;
use crate::support::exclusive;

#[derive(Queueable)]
pub struct ResizeSite {
    pub site_id: i64,
}

#[laravel::workflow::workflow(name = "sites.resize", queue = "runtime")]
impl ResizeSite {
    async fn handle(self, run: &Run) -> laravel::Result<()> {
        run.step("resize", self.resize()).await
    }

    async fn failed(self, error: &laravel::Error) -> laravel::Result<()> {
        // The next deploy starts the container on the new plan anyway.
        tracing::warn!(site = self.site_id, %error, "couldn't resize the site's container");
        Ok(())
    }
}

impl ResizeSite {
    /// Holds the site's lock, so a deploy that already read the old plan
    /// starts its container before this resizes it, never after.
    async fn resize(&self) -> laravel::Result<()> {
        exclusive(&site_lock(self.site_id), self.apply_plan()).await
    }

    async fn apply_plan(&self) -> laravel::Result<()> {
        // The plan as it is now, so quick changes in a row end on the last.
        let Some(site) = Site::find(self.site_id).await? else {
            return Ok(());
        };
        if site.framework != Framework::Nextjs {
            return Ok(());
        }
        let driver = laravel::resolve::<dyn RuntimeDriver>().await?;
        driver.resize(site.id, &site.plan.resources()).await?;
        Ok(())
    }
}
