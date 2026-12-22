//! Hostnames that redirect to a site's domain, against a fake Cloudflare.

mod support;

use std::sync::{Arc, Mutex};

use app::models::{CloudflareAccount, Framework, Project, Role, Site, Team, User, Zone};
use laravel::db::{self, col, values};
use laravel::http::Method;
use laravel::http::client::{self, Request};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::json;

async fn site(role: Role) -> laravel::Result<(Team, User, Project, Site)> {
    let (team, user) = support::member(role).await?;
    let account = CloudflareAccount::factory().create().await?;
    account.teams().attach(&team).await?;
    let zone =
        create!(Zone::factory() { cloudflare_account_id: account.id, name: "acme.test" }).await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let site = create!(Site::factory() {
        project_id: project.id,
        framework: Framework::Nextjs,
        domain: "www.acme.test",
        zone_id: zone.id,
    })
    .await?;
    db::table("site_hosts")
        .insert(values! {
            site_id: site.id,
            kind: "tunnel",
            target: "tunnel-1",
            hostname: "www.acme.test",
            cloudflare_account_id: account.id,
            zone_id: zone.cloudflare_id.as_str(),
        })
        .await?;
    Ok((team, user, project, site))
}

type Calls = Arc<Mutex<Vec<String>>>;

fn cloudflare() -> (client::HttpFake, Calls) {
    let calls: Calls = Arc::default();
    let seen = calls.clone();
    let fake = client::fake()
        .with("api.cloudflare.com/*", move |request: &Request| {
            let url = request.url().to_string();
            let path = url.split('?').next().unwrap_or_default();
            let method = request.method();
            let ok = |result: serde_json::Value| {
                client::response().json(json!({ "success": true, "errors": [], "result": result }))
            };
            if path.ends_with("/assets-upload-session") {
                return ok(json!({ "jwt": "done", "buckets": [] }));
            }
            if path.ends_with("/versions") {
                let metadata: serde_json::Value = request
                    .files()
                    .iter()
                    .find(|file| file.name() == "metadata")
                    .and_then(|file| serde_json::from_slice(file.contents()).ok())
                    .unwrap();
                let rule = metadata["assets"]["config"]["_redirects"]
                    .as_str()
                    .unwrap()
                    .trim();
                seen.lock().unwrap().push(format!("{rule}"));
                return ok(json!({ "id": "v1" }));
            }
            if path.ends_with("/deployments") {
                return ok(json!({}));
            }
            if path.ends_with("/workers/domains") && method == Method::PUT {
                let data = request.data();
                let hostname = data["hostname"].as_str().unwrap().to_string();
                if hostname.starts_with("taken.") {
                    return client::response()
                        .status(409)
                        .json(json!({ "success": false,
                        "errors": [{ "message": "Hostname already has DNS records" }] }));
                }
                seen.lock().unwrap().push(format!(
                    "attach {hostname} to {}",
                    data["service"].as_str().unwrap()
                ));
                return ok(json!({ "id": "d1" }));
            }
            if path.ends_with("/workers/domains") {
                return ok(json!([{ "id": "d1", "hostname": "acme.test",
                    "service": url.split("service=").nth(1).unwrap_or_default() }]));
            }
            if method == Method::DELETE {
                let what = path.rsplit('/').next().unwrap();
                seen.lock().unwrap().push(format!("delete {what}"));
                return client::response().status(200).body("");
            }
            if path.contains("/dns_records") {
                return ok(json!([]));
            }
            panic!("unexpected Cloudflare call: {method} {url}");
        })
        .prevent_stray_requests();
    (fake, calls)
}

#[laravel::test]
async fn a_hostname_redirects_to_the_domain_and_follows_it(
    app: Application,
) -> laravel::Result<()> {
    let (team, admin, project, mut site) = site(Role::Admin).await?;
    let (_http, calls) = cloudflare();
    let worker = format!("sn-{}-redirects", site.id);
    let url = format!(
        "/teams/{}/projects/{}/sites/{}/redirects",
        team.slug, project.slug, site.slug
    );

    for hostname in ["Acme.test", "taken.acme.test"] {
        app.post(&url)
            .acting_as(&admin)
            .json(json!({ "hostname": hostname }))
            .await
            .assert_redirect();
    }
    assert_eq!(
        *calls.lock().unwrap(),
        [
            "/* https://www.acme.test/:splat 301".to_string(),
            format!("attach acme.test to {worker}"),
            "/* https://www.acme.test/:splat 301".to_string(),
        ]
    );
    let list = app::redirects::of(site.id).await?;
    assert_eq!(list[0].target.as_deref(), Some("www.acme.test"));
    assert_eq!(list[1].target, None);
    assert!(list[1].error.as_deref().unwrap().contains("DNS records"));

    // A deploy that finds nothing to change asks Cloudflare nothing more
    // about the hostname that works.
    app::redirects::remove(site.id, "taken.acme.test").await?;
    calls.lock().unwrap().clear();
    app::redirects::sync(site.id).await?;
    assert!(
        !calls
            .lock()
            .unwrap()
            .iter()
            .any(|call| call.starts_with("attach")),
    );

    // The site moves: nothing changes until it's served there.
    calls.lock().unwrap().clear();
    update!(site {
        domain: "shop.acme.test".to_string()
    })
    .await?;
    app::redirects::sync(site.id).await?;
    assert!(calls.lock().unwrap().is_empty());
    db::table("site_hosts")
        .filter(col("kind").eq("tunnel"))
        .update(values! { hostname: "shop.acme.test" })
        .await?;
    app::redirects::sync(site.id).await?;
    assert_eq!(
        calls.lock().unwrap()[0],
        "/* https://shop.acme.test/:splat 301"
    );

    // Removing it takes the hostname and the Worker down.
    calls.lock().unwrap().clear();
    app.delete(&url)
        .acting_as(&admin)
        .json(json!({ "hostname": "acme.test" }))
        .await
        .assert_redirect();
    assert_eq!(
        *calls.lock().unwrap(),
        ["delete d1".to_string(), format!("delete {worker}")]
    );
    Ok(())
}

#[laravel::test]
async fn redirects_need_an_admin_and_a_free_hostname_of_the_teams(
    app: Application,
) -> laravel::Result<()> {
    let (team, admin, project, site) = site(Role::Admin).await?;
    create!(Site::factory() { project_id: project.id, domain: "blog.acme.test" }).await?;
    let _http = client::fake().prevent_stray_requests();
    let url = format!(
        "/teams/{}/projects/{}/sites/{}/redirects",
        team.slug, project.slug, site.slug
    );
    let member = User::factory().create().await?;
    support::join(&team, &member, Role::Member).await?;
    app.post(&url)
        .acting_as(&member)
        .json(json!({ "hostname": "acme.test" }))
        .await
        .assert_forbidden();
    for hostname in ["www.acme.test", "blog.acme.test", "other.test", "nonsense"] {
        app.post(&url)
            .acting_as(&admin)
            .json(json!({ "hostname": hostname }))
            .await
            .assert_unprocessable();
    }
    assert!(app::redirects::of(site.id).await?.is_empty());
    Ok(())
}
