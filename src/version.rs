//! Which build of Supernova is running, and whether main has moved past it.
//! The image workflow bakes the commit and build time in as environment
//! variables; local builds have neither.

use laravel::cache;
use laravel::http::client;
use laravel::prelude::*;
use serde_json::{Value, json};

const REPOSITORY: &str = "dvflw/supernova";

/// `SUPERNOVA_COMMIT` and `SUPERNOVA_BUILT_AT`, read at boot.
#[derive(Clone, Debug, Default)]
pub struct Build {
    pub commit: Option<String>,
    pub built_at: Option<String>,
}

/// The running build and the newest commit on main, for the sidebar footer.
pub async fn summary() -> Value {
    let build = laravel::config().section::<Build>().clone();
    let Build { commit, built_at } = build;
    let latest = match &commit {
        Some(_) => latest_main().await,
        None => None,
    };

    json!({
        "commit": commit,
        "built_at": built_at,
        "latest": latest,
        "repository": REPOSITORY,
    })
}

/// The SHA at the tip of main, cached for a few minutes so page loads stay
/// fast and well inside GitHub's anonymous rate limit. `None` when GitHub
/// can't be reached.
async fn latest_main() -> Option<String> {
    let lookup = cache::flexible(
        "supernova:latest-main",
        2.minutes(),
        10.minutes(),
        async || {
            let response = client::get(format!(
                "https://api.github.com/repos/{REPOSITORY}/commits/main"
            ))
            .header("accept", "application/vnd.github.sha")
            .header("user-agent", "supernova")
            .timeout(3.seconds())
            .await;

            Ok(match response {
                Ok(response) if response.successful() => {
                    let sha = response.text().trim().to_owned();
                    (sha.len() == 40).then_some(sha)
                }
                _ => None,
            })
        },
    );

    lookup.await.ok().flatten()
}
