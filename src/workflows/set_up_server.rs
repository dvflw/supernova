//! `SetUpServer`: starts what a new server's admin picked (`crate::setup`).
//! It runs on the `runtime` queue, which can reach Docker and never waits
//! for a build.

use laravel::prelude::*;
use laravel::queue::Queueable;
use laravel::workflow::Run;

#[derive(Queueable)]
pub struct SetUpServer {
    pub launch: i64,
}

#[laravel::workflow::workflow(name = "server.set_up", queue = "runtime")]
impl SetUpServer {
    async fn handle(self, run: &Run) -> laravel::Result<()> {
        // Each part has a limit of its own; this one covers them all.
        run.step("start", crate::setup::run(self.launch))
            .timeout(45.minutes())
            .await
    }
}
