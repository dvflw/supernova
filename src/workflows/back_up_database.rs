//! `BackUpDatabase`: the Settings → Server "Back up now" button. The nightly
//! backup runs from the scheduler instead.

use laravel::queue::Queueable;
use laravel::workflow::Run;

#[derive(Queueable)]
pub struct BackUpDatabase {
    /// Who asked, for the log.
    pub user_id: i64,
}

#[laravel::workflow::workflow(name = "backups.run")]
impl BackUpDatabase {
    async fn handle(self, run: &Run) -> laravel::Result<()> {
        run.step("back-up", async {
            tracing::info!(user_id = self.user_id, "database backup asked for");
            crate::backups::run_now().await?;
            Ok(())
        })
        .await
    }
}
