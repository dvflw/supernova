mod support;

use std::sync::{Arc, Mutex};

use app::hosting;
use app::models::{
    CloudflareAccount, Deployment, DeploymentStatus, Framework, GithubInstallation, Project, Role,
    Site, Team, User, Zone,
};
use app::runtime::{FakeDriver, RuntimeDriver};
use app::workflows::RunRelease;
use laravel::db::{self, col, values};
use laravel::http::Method;
use laravel::http::client::{self, HttpFake, Request};
use laravel::model::create;
use laravel::testing::prelude::*;
use serde_json::json;

/// A site at www.acme.test in a connected zone with a tunnel.
async fn site(framework: Framework) -> laravel::Result<(Team, User, Project, Site)> {
    let (team, owner) = support::member(Role::Owner).await?;
    let account = create!(CloudflareAccount::factory() {
        cloudflare_id: "acct1",
        api_token: "good-token",
        tunnel_id: "tunnel-1",
    })
    .await?;
    account.teams().attach(&team).await?;
    let zone = create!(Zone::factory() {
        cloudflare_account_id: account.id,
        cloudflare_id: "zone1",
        name: "acme.test",
    })
    .await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let site = create!(Site::factory() {
        project_id: project.id,
        slug: "acme-www",
        framework,
        production_branch: "main",
        domain: "www.acme.test",
        zone_id: zone.id,
    })
    .await?;
    Ok((team, owner, project, site))
}

async fn host(
    site: &Site,
    kind: &str,
    target: &str,
    hostname: &str,
    pull_request: Option<i32>,
) -> laravel::Result<()> {
    let account = CloudflareAccount::query().first().await?.unwrap();
    db::table("site_hosts")
        .insert(values! {
            site_id: site.id,
            kind: kind,
            target: target,
            hostname: hostname,
            pull_request: pull_request,
            cloudflare_account_id: account.id,
            zone_id: "zone1",
        })
        .await?;
    Ok(())
}

async fn hosts() -> laravel::Result<Vec<String>> {
    db::table("site_hosts")
        .order_by(col("id").asc())
        .pluck("hostname")
        .await
}

fn driver(app: &Application) -> Arc<FakeDriver> {
    let driver = Arc::new(FakeDriver::default());
    app.swap_as(Arc::clone(&driver) as Arc<dyn RuntimeDriver>);
    driver
}

type Calls = Arc<Mutex<Vec<String>>>;

/// Cloudflare with one Worker domain per hostname, and a tunnel that routes
/// `routed`. Every write is noted; with `refuse`, Worker writes are refused.
fn cloudflare(routed: &'static [&'static str], refuse: bool) -> (HttpFake, Calls) {
    let calls: Calls = Arc::default();
    let seen = calls.clone();
    let fake = client::fake()
        .with("api.cloudflare.com/*", move |request: &Request| {
            let url = request.url().to_string();
            let method = request.method();
            let ok = |result: serde_json::Value| {
                client::response().json(json!({ "success": true, "errors": [], "result": result }))
            };
            let note = |call: String| seen.lock().unwrap().push(call);
            let path = url.split('?').next().unwrap_or_default();
            if path.ends_with("/workers/domains") && method == Method::GET {
                // Another Worker's domain comes back too, to be left alone.
                return ok(json!([
                    { "id": "d-other", "hostname": "www.acme.test", "service": "sn-999-other" },
                    { "id": "d-www", "hostname": "www.acme.test", "service": "sn-1-acme-www" },
                    { "id": "d-old", "hostname": "old.acme.test", "service": "sn-1-acme-www" },
                ]));
            }
            if path.ends_with("/workers/domains") {
                note(format!("attach {}", request.data()["hostname"].as_str().unwrap()));
                return ok(json!({ "id": "d-new" }));
            }
            if method == Method::DELETE && path.contains("/workers/") {
                if refuse {
                    return client::response().status(403).json(
                        json!({ "success": false, "errors": [{ "message": "no access" }] }),
                    );
                }
                note(format!("delete {}", path.rsplit('/').next().unwrap()));
                // Cloudflare answers these without a body.
                return client::response().status(200).body("");
            }
            if path.ends_with("/token") {
                return ok(json!("tunnel-secret"));
            }
            if path.ends_with("/configurations") {
                if method == Method::PUT {
                    let left: Vec<String> = request.data()["config"]["ingress"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter_map(|rule| rule["hostname"].as_str().map(String::from))
                        .collect();
                    note(format!("routes {}", left.join(",")));
                    return ok(json!({}));
                }
                let rules: Vec<_> = routed
                    .iter()
                    .map(|host| json!({ "hostname": host, "service": "http://app:8000" }))
                    .collect();
                return ok(json!({ "config": { "ingress": rules } }));
            }
            if path.contains("/dns_records") {
                if method == Method::DELETE {
                    note("delete dns".into());
                    return ok(json!({}));
                }
                if method == Method::POST {
                    note("create dns".into());
                    return ok(json!({ "id": "r2", "type": "CNAME", "name": "x", "content": "y", "ttl": 1 }));
                }
                if url.contains("name=") && !routed.is_empty() {
                    return ok(json!([{ "id": "r1", "type": "CNAME", "name": "www.acme.test",
                        "content": "tunnel-1.cfargotunnel.com", "proxied": true, "ttl": 1 }]));
                }
                return ok(json!([]));
            }
            if path.ends_with("/purge_cache") {
                return ok(json!({}));
            }
            panic!("unexpected Cloudflare call: {method} {url}");
        })
        .prevent_stray_requests();
    (fake, calls)
}

#[laravel::test]
async fn deleting_a_static_site_takes_its_domain_and_worker_down(
    app: Application,
) -> laravel::Result<()> {
    let (team, owner, project, site) = site(Framework::Astro).await?;
    host(&site, "worker", "sn-1-acme-www", "www.acme.test", None).await?;
    let (_http, calls) = cloudflare(&[], false);

    app.delete(format!(
        "/teams/{}/projects/{}/sites/{}",
        team.slug, project.slug, site.slug
    ))
    .acting_as(&owner)
    .await
    .assert_redirect();

    assert_eq!(
        *calls.lock().unwrap(),
        ["delete d-www", "delete sn-1-acme-www"]
    );
    assert!(hosts().await?.is_empty());
    Ok(())
}

#[laravel::test]
async fn deleting_a_project_takes_its_containers_previews_and_routes_down(
    app: Application,
) -> laravel::Result<()> {
    let (team, owner, project, site) = site(Framework::Nextjs).await?;
    host(&site, "tunnel", "tunnel-1", "www.acme.test", None).await?;
    host(
        &site,
        "tunnel",
        "tunnel-1",
        "pr-7-acme-www.acme.test",
        Some(7),
    )
    .await?;
    let driver = driver(&app);
    let (_http, calls) = cloudflare(&["www.acme.test", "shop.acme.test"], false);

    app.delete(format!("/teams/{}/projects/{}", team.slug, project.slug))
        .acting_as(&owner)
        .await
        .assert_redirect();

    assert_eq!(
        driver.calls(),
        [
            format!("remove releases {}", site.id),
            format!("remove preview {} 7", site.id),
        ]
    );
    // The other site's route stays.
    assert_eq!(
        calls.lock().unwrap()[..2],
        ["routes shop.acme.test", "delete dns"]
    );
    assert!(hosts().await?.is_empty());
    Ok(())
}

#[laravel::test]
async fn a_deleted_sites_hostname_stays_when_another_site_took_it(
    app: Application,
) -> laravel::Result<()> {
    let (_, _, project, old) = site(Framework::Nextjs).await?;
    let new = create!(Site::factory() {
        project_id: project.id,
        framework: Framework::Nextjs,
        domain: "www.acme.test",
    })
    .await?;
    host(&old, "tunnel", "tunnel-1", "www.acme.test", None).await?;
    host(&new, "tunnel", "tunnel-1", "www.acme.test", None).await?;
    let driver = driver(&app);
    let (_http, calls) = cloudflare(&["www.acme.test"], false);
    let old_id = old.id;
    old.delete().await?;

    hosting::sweep_soon().await;

    assert_eq!(driver.calls(), [format!("remove releases {old_id}")]);
    assert!(calls.lock().unwrap().is_empty());
    assert_eq!(hosts().await?.len(), 1);
    Ok(())
}

#[laravel::test]
async fn a_new_domain_replaces_the_old_one_once_its_deploy_is_live(
    app: Application,
) -> laravel::Result<()> {
    let (_, _, _, site) = site(Framework::Nextjs).await?;
    host(&site, "tunnel", "tunnel-1", "old.acme.test", None).await?;
    let driver = driver(&app);
    let (_http, calls) = cloudflare(&["old.acme.test", "www.acme.test"], false);
    let installation = GithubInstallation::factory().create().await?;
    let deployment = create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Queued,
        trigger: "rollback",
        branch: "main",
        commit_sha: "fedcba9876543210fedcba9876543210fedcba98",
        github_installation_id: installation.id,
        image: "supernova/site-1:3",
    })
    .await?;

    // Saving a new domain changes nothing yet: the old one still serves.
    hosting::sweep_soon().await;
    assert!(calls.lock().unwrap().is_empty());

    app.workflow(RunRelease {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();

    let calls = calls.lock().unwrap().clone();
    assert!(
        calls.contains(&"routes www.acme.test".to_string()),
        "{calls:?}"
    );
    // The container serves the new domain, so it stays.
    assert!(
        !driver.calls().iter().any(|call| call.starts_with("remove")),
        "{:?}",
        driver.calls()
    );
    // Someone chose to roll back, so the home page isn't a condition.
    assert_eq!(*driver.page_checks.lock().unwrap(), [false]);
    assert_eq!(hosts().await?, ["www.acme.test"]);
    Ok(())
}

#[laravel::test]
async fn a_site_that_moves_to_nextjs_leaves_its_worker(app: Application) -> laravel::Result<()> {
    let (_, _, _, site) = site(Framework::Nextjs).await?;
    host(&site, "worker", "sn-1-acme-www", "www.acme.test", None).await?;
    let driver = driver(&app);
    let (_http, calls) = cloudflare(&[], false);
    let installation = GithubInstallation::factory().create().await?;
    let deployment = create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Queued,
        trigger: "push",
        branch: "main",
        commit_sha: "fedcba9876543210fedcba9876543210fedcba98",
        github_installation_id: installation.id,
        image: "supernova/site-1:3",
    })
    .await?;

    app.workflow(RunRelease {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();

    // A fresh build has to serve its home page first.
    assert_eq!(*driver.page_checks.lock().unwrap(), [true]);
    // Its domain makes way before the tunnel's record, and the Worker goes
    // only once the container is live.
    let calls = calls.lock().unwrap().clone();
    let at = |call: &str| calls.iter().position(|c| c == call).expect(call);
    assert!(at("delete d-www") < at("create dns"), "{calls:?}");
    assert!(at("create dns") < at("delete sn-1-acme-www"), "{calls:?}");
    Ok(())
}

#[laravel::test]
async fn removing_a_sites_domain_takes_it_offline(app: Application) -> laravel::Result<()> {
    let (team, owner, project, site) = site(Framework::Astro).await?;
    host(&site, "worker", "sn-1-acme-www", "www.acme.test", None).await?;
    let (_http, calls) = cloudflare(&[], false);

    app.put(format!(
        "/teams/{}/projects/{}/sites/{}",
        team.slug, project.slug, site.slug
    ))
    .json(json!({ "name": "Acme", "framework": "astro", "production_branch": "main", "domain": null }))
    .acting_as(&owner)
    .await
    .assert_redirect();

    assert_eq!(
        *calls.lock().unwrap(),
        ["delete d-www", "delete sn-1-acme-www"]
    );
    Ok(())
}

#[laravel::test]
async fn a_takedown_cloudflare_refuses_is_kept_and_raises_an_alert(
    _app: Application,
) -> laravel::Result<()> {
    let (_, _, _, site) = site(Framework::Astro).await?;
    host(&site, "worker", "sn-1-acme-www", "www.acme.test", None).await?;
    site.delete().await?;
    let (_http, _) = cloudflare(&[], true);

    for _ in 0..3 {
        assert!(hosting::firing().await?.is_none());
        hosting::sweep_soon().await;
    }

    let alert = hosting::firing().await?.expect("an alert");
    assert!(alert.summary.contains("www.acme.test"), "{}", alert.summary);
    assert!(alert.summary.contains("no access"), "{}", alert.summary);
    assert_eq!(hosts().await?, ["www.acme.test"]);
    Ok(())
}
