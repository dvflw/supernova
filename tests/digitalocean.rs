//! Domains whose DNS is at DigitalOcean, with sites on this server.

mod support;

use std::sync::{Arc, Mutex};

use app::models::{
    CloudAccount, CloudProvider, Deployment, DeploymentStatus, Framework, GithubInstallation,
    Project, Role, Site, Zone,
};
use app::runtime::{FakeDriver, RuntimeDriver};
use app::workflows::RunRelease;
use app::{hosting, redirects, this_server};
use laravel::Application;
use laravel::http::Method;
use laravel::http::client::{self, HttpFake, Request};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::{Value, json};

const HERE: &str = "203.0.113.5";

fn answering() -> Application {
    app::testing::configure()
        .with_env("PUBLIC_IP", HERE)
        .create()
}

/// The records of acme.test at the fake DigitalOcean.
type Records = Arc<Mutex<Vec<Value>>>;

fn refused(status: u16, message: &str) -> client::FakeResponse {
    client::response()
        .status(status)
        .json(json!({ "id": "error", "message": message }))
}

/// A DigitalOcean that has acme.test, and beta.test which its registrar
/// doesn't send there. `denied` is a method the token has no scope for.
fn fake(records: &Records, denied: Option<Method>) -> HttpFake {
    let records = Arc::clone(records);
    client::fake()
        .with("api.digitalocean.com/*", move |request: &Request| {
            if !request.has_header("authorization", "Bearer good-token") {
                return refused(401, "Unable to authenticate you");
            }
            let (url, method) = (request.url(), request.method());
            let path = url.split('?').next().unwrap_or_default();
            let mut records = records.lock().unwrap();
            if path.ends_with("/account") {
                return client::response().json(
                    json!({ "account": { "uuid": "me", "team": { "uuid": "5df3e300-4a17" } } }),
                );
            }
            if denied.as_ref() == Some(method) {
                return refused(403, "You are missing a scope");
            }
            if path.ends_with("/domains") {
                return client::response().json(
                    json!({ "domains": [{ "name": "acme.test" }, { "name": "beta.test" }] }),
                );
            }
            let id = path.rsplit('/').next().unwrap().parse::<u64>().ok();
            let at = records
                .iter()
                .position(|record| Some(record["id"].as_u64()) == Some(id));
            match (method.clone(), at) {
                (Method::GET, None) if id.is_none() => {
                    let named = url
                        .split_once("name=")
                        .map(|(_, rest)| rest.split('&').next().unwrap().to_string());
                    let found: Vec<&Value> = records
                        .iter()
                        .filter(|record| match named.as_deref() {
                            Some("acme.test") => record["name"] == "@",
                            Some(name) => {
                                name == format!("{}.acme.test", record["name"].as_str().unwrap())
                            }
                            None => true,
                        })
                        .collect();
                    client::response().json(json!({ "domain_records": found }))
                }
                (Method::POST, _) => {
                    let mut record = request.data().clone();
                    if record.get("type").is_none() {
                        return refused(422, "Type can't be blank");
                    }
                    record["id"] = json!(records.len() + 100);
                    let data = record["data"]
                        .as_str()
                        .unwrap()
                        .trim_end_matches('.')
                        .to_string();
                    record["data"] = json!(data);
                    records.push(record.clone());
                    client::response()
                        .status(201)
                        .json(json!({ "domain_record": record }))
                }
                (Method::DELETE, Some(at)) => {
                    records.remove(at);
                    client::response().status(204)
                }
                (_, Some(at)) => client::response().json(json!({ "domain_record": records[at] })),
                _ => refused(404, "The resource you requested could not be found."),
            }
        })
        .with("cloudflare-dns.com/*", |request: &Request| {
            let server = match request.url().contains("acme.test") {
                true => "ns1.digitalocean.com.",
                false => "ns.registrar.test.",
            };
            client::response()
                .json(json!({ "Status": 0, "Answer": [{ "type": 2, "data": server }] }))
        })
        .prevent_stray_requests()
}

fn form(token: &str) -> Value {
    json!({ "provider": "digital_ocean", "name": "Clients", "api_token": token })
}

#[laravel::test(app = answering)]
async fn an_admin_connects_digitalocean(app: Application) -> laravel::Result<()> {
    let (team, owner) = support::member(Role::Owner).await?;
    let records = Records::default();
    let _http = fake(&records, None);
    let url = format!("/teams/{}/cloud-accounts", team.slug);

    app.post(&url)
        .acting_as(&owner)
        .form(form("bad-token"))
        .await
        .assert_invalid(&["api_token"]);
    app.post(&url)
        .acting_as(&owner)
        .form(form("good-token"))
        .await
        .assert_redirect();

    let account = CloudAccount::query().first().await?.expect("it's saved");
    assert_eq!(account.provider, CloudProvider::DigitalOcean);
    assert_eq!(account.external_id, "5df3e3004a17");
    assert!(account.checks.0.iter().all(|check| check.ok));
    assert!(
        records.lock().unwrap().is_empty(),
        "the check changes nothing"
    );
    let zones = Zone::for_team(&team).await?;
    let found: Vec<_> = zones
        .iter()
        .map(|zone| (zone.name.as_str(), zone.status.as_str()))
        .collect();
    assert_eq!(found, [("acme.test", "active"), ("beta.test", "pending")]);

    // There's no tunnel to pick.
    app.post(format!("{url}/{}/tunnel", account.id))
        .acting_as(&owner)
        .form(json!({}))
        .await
        .assert_not_found();
    // The same account can't be connected twice.
    app.post(&url)
        .acting_as(&owner)
        .form(form("good-token"))
        .await
        .assert_invalid(&["api_token"]);

    Ok(())
}

#[laravel::test(app = answering)]
async fn a_missing_scope_is_named(app: Application) -> laravel::Result<()> {
    let (team, owner) = support::member(Role::Owner).await?;
    let _http = fake(&Records::default(), Some(Method::DELETE));
    app.post(format!("/teams/{}/cloud-accounts", team.slug))
        .acting_as(&owner)
        .form(form("good-token"))
        .await
        .assert_redirect();
    let account = CloudAccount::query().first().await?.unwrap();
    assert_eq!(app::cloud::missing(&account.checks.0), ["domain:delete"]);
    Ok(())
}

#[laravel::test(app = answering)]
async fn another_teams_domain_is_left_out(app: Application) -> laravel::Result<()> {
    let (other, _) = support::member(Role::Owner).await?;
    this_server::add_domain(&other, "shop.acme.test")
        .await?
        .expect("the domain is free");
    let (team, owner) = support::member(Role::Owner).await?;
    let _http = fake(&Records::default(), None);

    app.post(format!("/teams/{}/cloud-accounts", team.slug))
        .acting_as(&owner)
        .form(form("good-token"))
        .await
        .assert_redirect();
    let names = Zone::names_for_team(&team).await?;
    assert_eq!(names, ["beta.test"]);
    Ok(())
}

#[laravel::test]
async fn it_needs_a_server_that_answers_visitors(app: Application) -> laravel::Result<()> {
    let (team, owner) = support::member(Role::Owner).await?;
    let _http = client::fake().prevent_stray_requests();
    app.post(format!("/teams/{}/cloud-accounts", team.slug))
        .acting_as(&owner)
        .form(form("good-token"))
        .await
        .assert_invalid(&["api_token"]);
    Ok(())
}

#[laravel::test(app = answering)]
async fn records_are_edited_at_digitalocean(app: Application) -> laravel::Result<()> {
    let (team, owner) = support::member(Role::Owner).await?;
    let records = Records::default();
    let _http = fake(&records, None);
    app.post(format!("/teams/{}/cloud-accounts", team.slug))
        .acting_as(&owner)
        .form(form("good-token"))
        .await
        .assert_redirect();

    let page = format!("/teams/{}/zones/acme.test", team.slug);
    app.post(format!("{page}/records"))
        .acting_as(&owner)
        .form(json!({ "kind": "CNAME", "name": "blog", "content": "pages.example.com", "ttl": 1, "proxied": true }))
        .await
        .assert_redirect();
    assert_eq!(records.lock().unwrap()[0]["name"], "blog");
    app.get(&page)
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_inertia()
        .component("zones/Show")
        .equals("account.provider", "digital_ocean")
        .load_deferred_props()
        .await
        .equals("dns.records.0.name", "blog.acme.test")
        .equals("dns.records.0.content", "pages.example.com")
        .equals("dns.records.0.proxied", false);

    app.delete(format!("{page}/records/100"))
        .acting_as(&owner)
        .await
        .assert_redirect();
    assert!(records.lock().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app = answering)]
async fn a_site_gets_and_loses_its_record(app: Application) -> laravel::Result<()> {
    let (team, owner) = support::member(Role::Owner).await?;
    let records = Records::default();
    let _http = fake(&records, None);
    app.post(format!("/teams/{}/cloud-accounts", team.slug))
        .acting_as(&owner)
        .form(form("good-token"))
        .await
        .assert_redirect();
    let driver = Arc::new(FakeDriver::default());
    app.swap_as(Arc::clone(&driver) as Arc<dyn RuntimeDriver>);

    let project = create!(Project::factory() { team_id: team.id }).await?;
    let mut site = create!(Site::factory() {
        project_id: project.id,
        framework: Framework::Nextjs,
        repository: "dvflw/acme-www",
        domain: "www.acme.test",
    })
    .await?;
    Site::match_zones(&team).await?;
    let installation = create!(GithubInstallation::factory() { installation_id: 42 }).await?;
    let mut deployment = create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Queued,
        trigger: "rollback",
        branch: "main",
        commit_sha: "abc123",
        commit_message: "Fix the footer",
        github_installation_id: installation.id,
        image: Some("supernova/site-1:7".to_string()),
    })
    .await?;
    let release = || RunRelease {
        deployment_id: deployment.id,
    };

    // Someone's own record isn't taken over.
    records
        .lock()
        .unwrap()
        .push(json!({ "id": 1, "type": "A", "name": "www", "data": "198.51.100.7", "ttl": 1800 }));
    app.workflow(release()).await.assert_failed();
    assert!(
        !driver
            .calls()
            .contains(&"https on www.acme.test".to_string())
    );
    let error = Deployment::find_or_fail(deployment.id).await?.error;
    assert!(
        error
            .unwrap()
            .contains("already has a DNS record (A 198.51.100.7)")
    );

    records.lock().unwrap().clear();
    update!(deployment {
        status: DeploymentStatus::Queued
    })
    .await?;
    app.workflow(RunRelease {
        deployment_id: deployment.id,
    })
    .await
    .assert_completed();
    assert!(
        driver
            .calls()
            .contains(&"https on www.acme.test".to_string())
    );
    {
        let records = records.lock().unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["name"], "www");
        assert_eq!(records[0]["data"], HERE);
    }

    // So does a hostname that redirects to it, unless it's in use.
    records
        .lock()
        .unwrap()
        .push(json!({ "id": 1, "type": "A", "name": "@", "data": "198.51.100.7", "ttl": 1800 }));
    redirects::add(site.id, "acme.test").await?;
    redirects::sync(site.id).await?;
    let error = redirects::of(site.id).await?.remove(0).error;
    assert!(error.unwrap().contains("already has a DNS record"));
    records.lock().unwrap().pop();
    redirects::sync(site.id).await?;
    let redirect = redirects::of(site.id).await?.remove(0);
    assert_eq!(redirect.target.as_deref(), Some("www.acme.test"));
    {
        let records = records.lock().unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[1]["name"], "@");
        assert_eq!(records[1]["data"], HERE);
    }

    update!(site {
        domain: None::<String>
    })
    .await?;
    hosting::retire_all(site.id).await?;
    hosting::sweep().await?;
    assert!(records.lock().unwrap().is_empty());
    assert!(
        driver
            .calls()
            .contains(&"https off www.acme.test".to_string())
    );
    Ok(())
}
