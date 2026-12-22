//! `RemovePreview`: takes a closed pull request's Next.js preview down. It
//! runs on the `runtime` queue because only the builder and runtime containers can reach
//! Docker.

use laravel::queue::Queueable;
use laravel::workflow::Run;

use crate::models::Site;

#[derive(Queueable)]
pub struct RemovePreview {
    pub site_id: i64,
    pub pull_request: i32,
}

#[laravel::workflow::workflow(name = "deployments.remove_preview", queue = "runtime")]
impl RemovePreview {
    async fn handle(self, run: &Run) -> laravel::Result<()> {
        run.step("remove", self.remove()).await
    }
}

impl RemovePreview {
    async fn remove(&self) -> laravel::Result<()> {
        // A deleted site took its previews with it.
        let Some(site) = Site::find(self.site_id).await? else {
            return Ok(());
        };
        super::deploy_site::remove_preview(&site, self.pull_request).await
    }
}
