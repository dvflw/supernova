//! `RunRelease`: puts an image that's already on the droplet live again, for
//! rolling a Next.js site back. It runs on the `runtime` queue because only
//! the builder and runtime containers can reach Docker.

use laravel::model::update;
use laravel::queue::Queueable;
use laravel::time::Timestamp;
use laravel::workflow::Run;

use crate::http::handlers::teams::projects::deployments::releases;
use crate::models::{Deployment, DeploymentStatus, Site};

#[derive(Queueable)]
pub struct RunRelease {
    /// The rollback's own deployment, which carries the earlier image.
    pub deployment_id: i64,
}

#[laravel::workflow::workflow(name = "deployments.run_release", queue = "runtime")]
impl RunRelease {
    async fn handle(self, run: &Run) -> laravel::Result<()> {
        run.step("go live", Box::pin(self.go_live())).await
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
            error: Some(error.clone()),
            finished_at: Some(Timestamp::now()),
        })
        .await?;
        crate::deploy_status::report(deployment.id, crate::deploy_status::State::Failure, &error)
            .await;
        crate::alerts::deploy_failed(&deployment, &error).await;

        Ok(())
    }
}

impl RunRelease {
    async fn go_live(&self) -> laravel::Result<()> {
        let mut deployment = Deployment::find_or_fail(self.deployment_id).await?;
        // A restart keeps whatever is live now, which may be a newer release
        // than when it was asked for.
        if deployment.trigger == "variables" {
            let live = releases(&Site::find_or_fail(deployment.site_id).await?)
                .await?
                .into_iter()
                .next();
            if let Some(live) = live.filter(|live| live.image != deployment.image) {
                update!(deployment {
                    image: live.image,
                    branch: live.branch,
                    commit_sha: live.commit_sha,
                    commit_message: live.commit_message,
                })
                .await?;
            }
        }
        let image = deployment
            .image
            .clone()
            .ok_or_else(|| laravel::Error::msg("This release has no image."))?;
        crate::deploy_status::report(
            deployment.id,
            crate::deploy_status::State::InProgress,
            match deployment.trigger.as_str() {
                "rollback" => "Rolling back",
                _ => "Restarting with new variables",
            },
        )
        .await;
        Box::pin(super::deploy_site::run_release(deployment.id, image)).await
    }
}
