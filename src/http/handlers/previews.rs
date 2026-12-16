//! Where a sleeping Next.js preview's visitors land. Caddy's snippet for a
//! preview that was put to sleep (see `runtime::sleeping_snippet`) rewrites
//! every request to this route, so the first visit starts it again.

use laravel::cache;
use laravel::prelude::*;
use laravel::view::Html;

use crate::models::{Deployment, DeploymentStatus};
use crate::workflows::WakePreview;

const WAKING: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="robots" content="noindex">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta http-equiv="refresh" content="10">
<title>Waking this preview</title>
<style>body{font:16px/1.5 system-ui,sans-serif;max-width:32rem;margin:20vh auto;padding:0 1rem;color:#222}p{color:#555}</style>
</head>
<body>
<h1>Waking this preview</h1>
<p>It was asleep to save memory. This page reloads by itself and shows the preview in a few seconds.</p>
</body>
</html>
"#;

pub async fn wake(
    Params((site_id, pull_request)): Params<(i64, i32)>,
) -> laravel::Result<Response> {
    let previews = Deployment::query()
        .filter(Deployment::site_id.eq(site_id))
        .filter(Deployment::pull_request.eq(pull_request))
        .filter(Deployment::cancelled_at.is_null())
        .order_by(Deployment::id.desc())
        .limit(20)
        .get()
        .await?;

    // A new commit building, or this preview already waking (which puts it
    // back to deploying), brings it up by itself: keep reloading.
    let starting = previews.first().is_some_and(|latest| {
        matches!(
            latest.status,
            DeploymentStatus::Queued | DeploymentStatus::Building | DeploymentStatus::Deploying
        )
    });
    if !starting {
        let ready = previews
            .iter()
            .find(|preview| preview.status == DeploymentStatus::Ready && preview.image.is_some());
        let Some(preview) = ready else {
            return Ok("There's no preview here."
                .with_status(StatusCode::NOT_FOUND)
                .with_headers([("cache-control", "no-store"), ("x-robots-tag", "noindex")]));
        };
        // One wake per preview at a time, however many visitors reload.
        let lock = cache::lock(
            &format!("preview-wake:{site_id}:{pull_request}"),
            2.minutes(),
        )?;
        if lock.acquire().await? {
            WakePreview {
                deployment_id: preview.id,
            }
            .start()
            .await?;
        }
    }

    Ok(Html::raw(WAKING)
        .with_status(StatusCode::SERVICE_UNAVAILABLE)
        .with_headers([
            ("cache-control", "no-store"),
            ("retry-after", "10"),
            ("x-robots-tag", "noindex"),
        ]))
}
