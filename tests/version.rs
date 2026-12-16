mod support;

use app::models::Role;
use laravel::http::client;
use laravel::testing::prelude::*;

const RUNNING: &str = "1111111111111111111111111111111111111111";
const NEWER: &str = "2222222222222222222222222222222222222222";

fn deployed_app() -> Application {
    app::testing::configure()
        .with_envs([
            ("SUPERNOVA_COMMIT", RUNNING),
            ("SUPERNOVA_BUILT_AT", "2026-12-16T02:50:00Z"),
        ])
        .create()
}

#[laravel::test(app = deployed_app)]
async fn the_sidebar_shows_the_running_build_and_a_pending_update(
    app: Application,
) -> laravel::Result<()> {
    let http = client::fake()
        .with("api.github.com/repos/dvflw/supernova/commits/main", NEWER)
        .prevent_stray_requests();
    let (team, user) = support::member(Role::Viewer).await?;

    app.get(format!("/teams/{}/projects", team.slug))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("version.commit", RUNNING)
        .equals("version.built_at", "2026-12-16T02:50:00Z")
        .equals("version.latest", NEWER)
        .etc();

    http.assert_sent_count(1);

    Ok(())
}

#[laravel::test]
async fn local_builds_skip_the_github_lookup(app: Application) -> laravel::Result<()> {
    let http = client::fake().prevent_stray_requests();
    let (team, user) = support::member(Role::Viewer).await?;

    app.get(format!("/teams/{}/projects", team.slug))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("version.commit", serde_json::Value::Null)
        .etc();

    http.assert_nothing_sent();

    Ok(())
}
