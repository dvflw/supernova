//! `WakePreview`: starts a Next.js preview that was put to sleep, from the
//! image it already has. It runs on the `builds` queue because only the
//! builder container can reach Docker.

use laravel::model::update;
use laravel::queue::Queueable;
use laravel::time::Timestamp;
use laravel::workflow::Run;

use crate::models::{Deployment, DeploymentStatus};

#[derive(Queueable)]
pub struct WakePreview {
    pub deployment_id: i64,
}

#[laravel::workflow::workflow(name = "deployments.wake_preview", queue = "builds")]
impl WakePreview {
    async fn handle(self, run: &Run) -> laravel::Result<()> {
        run.step("wake", self.wake()).await
    }

    async fn failed(self, error: &laravel::Error) -> laravel::Result<()> {
        let Some(mut deployment) = Deployment::find(self.deployment_id).await? else {
            return Ok(());
        };
        let error = deployment
            .error
            .clone()
            .unwrap_or_else(|| super::deploy_site::reason(error));
        update!(deployment {
            status: DeploymentStatus::Failed,
            error: Some(error),
            finished_at: Some(Timestamp::now()),
        })
        .await?;
        crate::deploy_status::report(
            deployment.id,
            crate::deploy_status::State::Failure,
            "The preview couldn't wake up",
        )
        .await;

        Ok(())
    }
}

impl WakePreview {
    async fn wake(&self) -> laravel::Result<()> {
        let deployment = Deployment::find_or_fail(self.deployment_id).await?;
        let (Some(image), Some(_)) = (deployment.image.clone(), deployment.pull_request) else {
            return Ok(());
        };
        if deployment.cancelled_at.is_some() {
            return Ok(());
        }
        // The same start as the preview's first one: its container, its
        // Caddy route (putting the oldest other preview to sleep), and its
        // tunnel route, which is already there.
        super::deploy_site::run_release(deployment.id, image).await
    }
}
