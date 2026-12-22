//! `SweepHosting`: takes down what deleted sites, old domains and old
//! frameworks left online (`crate::hosting`).

use laravel::queue::Queueable;
use laravel::workflow::Run;

#[derive(Queueable)]
pub struct SweepHosting {}

#[laravel::workflow::workflow(name = "sites.sweep_hosting", queue = "runtime")]
impl SweepHosting {
    async fn handle(self, run: &Run) -> laravel::Result<()> {
        // A failure is kept on its row and tried again on the schedule.
        run.step("sweep", crate::hosting::sweep()).await
    }
}
