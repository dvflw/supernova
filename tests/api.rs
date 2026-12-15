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

#[laravel::test]
async fn unknown_pages_render_the_inertia_error_page(app: Application) {
    app.get("/does-not-exist")
        .await
        .assert_not_found()
        .assert_see_html(r#""component":"Error""#)
        .assert_see_html(r#""error":{"status":404"#);
}
