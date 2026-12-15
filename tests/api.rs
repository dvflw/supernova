use laravel::testing::prelude::*;

#[laravel::test]
async fn the_health_route_responds(app: Application) {
    app.get("/up").await.assert_ok();
}

#[laravel::test]
async fn the_version_route_reports_the_package_version(app: Application) {
    app.get("/api/version")
        .await
        .assert_ok()
        .assert_json(json!({ "name": "supernova", "version": env!("CARGO_PKG_VERSION") }));
}
