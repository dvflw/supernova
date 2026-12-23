mod support;

use app::models::{Project, Role, Site, User};
use app::r2::Bucket;
use app::{build, build_cache, integrations};
use laravel::db::{self, col, values};
use laravel::http::Method;
use laravel::http::client::{self, Request};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::{Value, json};

fn bucket(cache_days: i64) -> Bucket {
    Bucket {
        account_id: "0123456789abcdef0123456789abcdef".into(),
        name: "supernova".into(),
        access_key_id: "0123456789abcdef0123456789abcdef".into(),
        secret_access_key: "secret".into(),
        cache_days,
    }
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

    integrations::save(&bucket(90), None).await?;
    assert_eq!(build_cache::prune().await?, 0);

    integrations::save(&bucket(30), None).await?;
    assert_eq!(build_cache::prune().await?, 1);
    assert!(cache_kept(10).await? && !cache_kept(40).await?);

    integrations::save(&bucket(7), None).await?;
    assert_eq!(build_cache::prune().await?, 1);
    assert!(cache_kept(5).await? && !cache_kept(10).await?);

    Ok(())
}

#[laravel::test]
async fn admins_pick_how_long_caches_stay(app: Application) -> laravel::Result<()> {
    let (team, mut user) = support::member(Role::Owner).await?;
    update!(user {
        is_admin: true,
        current_team_id: Some(team.id)
    })
    .await?;
    let user: User = user;
    let _http = client::fake().with("*.r2.cloudflarestorage.com/*", |_: &Request| {
        client::response().status(200)
    });
    // A bucket saved before the setting existed keeps caches for 30 days.
    let mut old = serde_json::to_value(bucket(7))?;
    old.as_object_mut().unwrap().remove("cache_days");
    assert_eq!(serde_json::from_value::<Bucket>(old)?.cache_days, 30);

    let form = |days: Value| {
        let mut form = json!({
            "account_id": bucket(30).account_id,
            "bucket": "supernova",
            "access_key_id": bucket(30).access_key_id,
            "secret_access_key": "secret",
        });
        if !days.is_null() {
            form["cache_days"] = days;
        }
        form
    };
    // Picked, then left out (kept), then a number that isn't offered.
    for (days, ok) in [(json!(14), true), (Value::Null, true), (json!(0), false)] {
        let response = app
            .put("/settings/integrations/r2")
            .acting_as(&user)
            .json(form(days))
            .await;
        if ok {
            response.assert_redirect();
        } else {
            response.assert_invalid(&["cache_days"]);
        }
        let saved = integrations::get::<Bucket>().await?.expect("saved");
        assert_eq!(saved.cache_days, 14);
    }
    app.get("/settings/integrations")
        .acting_as(&user)
        .await
        .assert_inertia()
        .equals("r2.cacheDays", 14)
        .etc();

    Ok(())
}

#[laravel::test]
async fn leftover_build_files_are_deleted_after_a_day(_app: Application) -> laravel::Result<()> {
    integrations::save(&bucket(30), None).await?;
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
