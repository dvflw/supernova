mod support;

use app::models::{Project, Role, Site, User};
use app::storage::{Bucket, Provider};
use app::{build, build_cache, integrations};
use laravel::db::{self, col, values};
use laravel::http::Method;
use laravel::http::client::{self, Request};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::json;

fn bucket() -> Bucket {
    Bucket {
        provider: Provider::R2 {
            account_id: "acct".into(),
        },
        name: "supernova".into(),
        access_key_id: "key".into(),
        secret_access_key: "secret".into(),
    }
}

async fn keep(keep_days: i64) -> laravel::Result<()> {
    integrations::save(&build_cache::Settings { keep_days }, None).await
}

async fn cache_used(site_id: i64, days_ago: i64) -> laravel::Result<()> {
    db::table("build_caches")
        .insert(values! {
            site_id: site_id,
            key: format!("build-caches/{site_id}/{days_ago}.tar.zst"),
            used_at: laravel::now().minus((days_ago * 24).hours()).timestamp(),
        })
        .await?;
    Ok(())
}

async fn cache_kept(days_ago: i64) -> laravel::Result<bool> {
    Ok(db::table("build_caches")
        .filter(col("key").like(format!("%/{days_ago}.tar.zst")))
        .count()
        .await?
        == 1)
}

#[laravel::test]
async fn unused_caches_go_after_the_days_an_admin_picked(_app: Application) -> laravel::Result<()> {
    let _http = client::fake()
        .with("*.r2.cloudflarestorage.com/*", |_: &Request| {
            client::response().status(204)
        })
        .prevent_stray_requests();
    let (team, _) = support::member(Role::Owner).await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let site = create!(Site::factory() { project_id: project.id })
        .await?
        .id;
    cache_used(site, 5).await?;
    cache_used(site, 10).await?;
    cache_used(site, 40).await?;

    integrations::save(&bucket(), None).await?;
    keep(90).await?;
    assert_eq!(build_cache::prune().await?, 0);

    keep(30).await?;
    assert_eq!(build_cache::in_use().await?.len(), 2);
    assert_eq!(build_cache::prune().await?, 1);
    assert!(cache_kept(10).await? && !cache_kept(40).await?);

    keep(7).await?;
    assert_eq!(build_cache::prune().await?, 1);
    assert!(cache_kept(5).await? && !cache_kept(10).await?);

    Ok(())
}

#[laravel::test]
async fn admins_pick_how_long_caches_stay(app: Application) -> laravel::Result<()> {
    let (team, mut user) = support::member(Role::Owner).await?;
    update!(user {
        current_team_id: Some(team.id)
    })
    .await?;
    app.put("/settings/integrations/build-caches")
        .acting_as(&user)
        .json(json!({ "keep_days": 14 }))
        .await
        .assert_forbidden();
    // Until someone picks, it's 30 days.
    assert_eq!(build_cache::settings().await?.keep_days, 30);

    update!(user { is_admin: true }).await?;
    let user: User = user;
    app.put("/settings/integrations/build-caches")
        .acting_as(&user)
        .json(json!({ "keep_days": 14 }))
        .await
        .assert_redirect();
    app.put("/settings/integrations/build-caches")
        .acting_as(&user)
        .json(json!({ "keep_days": 0 }))
        .await
        .assert_invalid(&["keep_days"]);
    assert_eq!(build_cache::settings().await?.keep_days, 14);
    app.get("/settings/integrations")
        .acting_as(&user)
        .await
        .assert_inertia()
        .equals("cache_days", 14)
        .etc();

    Ok(())
}

#[laravel::test]
async fn leftover_build_files_are_deleted_after_a_day(_app: Application) -> laravel::Result<()> {
    integrations::save(&bucket(), None).await?;
    let entry = |key: &str, hours: i64| {
        let at = laravel::now().minus(hours.hours()).timestamp();
        format!("<Contents><Key>{key}</Key><LastModified>{at}</LastModified></Contents>")
    };
    let first = format!(
        "<ListBucketResult>{}{}{}</ListBucketResult>",
        entry("backups/supernova-1.dump", 100),
        entry("deployments/1/a/bundle.tar.gz", 48),
        entry("deployments/2/b/bundle.tar.gz", 1),
    );
    let second = format!(
        "<ListBucketResult>{}</ListBucketResult>",
        entry("deployments/3/c/output.tar.gz", 30),
    );
    let http = client::fake()
        .with("*.r2.cloudflarestorage.com/*", move |request: &Request| {
            let url = request.url();
            if request.method() == Method::DELETE {
                // R2 refuses one; the rest still go.
                let refused = url.contains("/deployments/1/");
                return client::response().status(if refused { 503 } else { 204 });
            }
            assert!(url.contains("prefix=deployments%2F"));
            let body = if !url.contains("start-after=") {
                first.clone()
            } else if url.contains("start-after=deployments%2F2%2F") {
                second.clone()
            } else {
                "<ListBucketResult></ListBucketResult>".to_string()
            };
            client::response().status(200).body(body)
        })
        .prevent_stray_requests();

    assert_eq!(build::delete_leftovers().await?, 1);

    let deletes = |part: &'static str| {
        move |request: &Request| request.method() == Method::DELETE && request.url().contains(part)
    };
    http.assert_sent(deletes("/deployments/1/a/bundle.tar.gz"));
    http.assert_sent(deletes("/deployments/3/c/output.tar.gz"));
    http.assert_not_sent(deletes("/deployments/2/"));
    http.assert_not_sent(deletes("/backups/"));

    Ok(())
}
