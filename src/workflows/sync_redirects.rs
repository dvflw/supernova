//! `SyncRedirects`: makes the hostnames that redirect to a site match its
//! list, after someone changes it or the site's domain moves.

use laravel::queue::Queueable;
use laravel::workflow::Run;

#[derive(Queueable)]
pub struct SyncRedirects {
    pub site_id: i64,
}

#[laravel::workflow::workflow(name = "sites.sync_redirects", queue = "runtime")]
impl SyncRedirects {
    async fn handle(self, run: &Run) -> laravel::Result<()> {
        run.step("sync", crate::redirects::sync(self.site_id)).await
    }
}
