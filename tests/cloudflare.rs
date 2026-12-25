mod support;

use app::cloud;
use app::cloudflare::{self, PERMISSIONS};
use app::models::{AuditLog, CloudAccount, Project, Role, Site, Team, User, Zone};
use laravel::db::{self, col};
use laravel::http::Method;
use laravel::http::client::{self, HttpFake, Request};
use laravel::model::create;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

const ACCOUNT: &str = "0123456789abcdef0123456789abcdef";
const ZONE: &str = "fedcba9876543210fedcba9876543210";
const TUNNEL: &str = "11111111-2222-3333-4444-555555555555";

/// A Cloudflare API that accepts `good-token`, has one zone (example.com) and
/// lets the token do everything except manage tunnels.
fn fake_cloudflare() -> HttpFake {
    client::fake()
        .with("api.cloudflare.com/*", |request: &Request| {
            let url = request.url();
            let method = request.method();

            if !request.has_header("authorization", "Bearer good-token") {
                return client::response().status(401).json(json!({
                    "success": false,
                    "errors": [{ "code": 1000, "message": "Invalid API Token" }],
                }));
            }

            let body = if url.contains("/user/tokens/verify") {
                json!({ "id": "t1", "status": "active" })
            } else if url.contains("/configurations") && method == Method::PUT {
                request.data()["config"].clone()
            } else if url.contains("/configurations") {
                json!({ "config": {
                    "ingress": [
                        { "hostname": "supernova.dvflw.co", "service": "http://app:8000" },
                        { "service": "http_status:404" },
                    ],
                    "warp-routing": { "enabled": false },
                }})
            } else if url.contains(&format!("/cfd_tunnel/{TUNNEL}")) {
                json!({ "id": TUNNEL, "name": "dashboard", "status": "healthy", "config_src": "cloudflare", "connections": [{}, {}] })
            } else if url.contains("/cfd_tunnel") && method == Method::POST && request.data().get("name").is_none() {
                // The permission probe: this token can't manage tunnels.
                return client::response().status(403).json(json!({
                    "success": false,
                    "errors": [{ "code": 10000, "message": "Authentication error" }],
                }));
            } else if url.contains("/cfd_tunnel") && method == Method::POST {
                json!({ "id": "99999999-9999-9999-9999-999999999999", "name": request.data()["name"], "status": "inactive" })
            } else if url.contains("/cfd_tunnel") {
                json!([{ "id": TUNNEL, "name": "dashboard", "status": "healthy" }])
            } else if url.contains("/dns_records?name=") {
                json!([])
            } else if url.contains("/dns_records") && method == Method::POST {
                let data = request.data();
                if data.get("type").is_none() {
                    // The permission probe: an empty record is a 400.
                    return client::response().status(400).json(json!({
                        "success": false,
                        "errors": [{ "code": 9000, "message": "DNS record type is invalid" }],
                    }));
                }
                let mut record = data.clone();
                record["id"] = json!("new-record");
                record["proxiable"] = json!(true);
                record
            } else if url.contains("/dns_records/rec1") {
                json!({
                    "id": "rec1", "type": "A", "name": "www.example.com",
                    "content": "192.0.2.1", "ttl": 1, "proxied": true, "proxiable": true,
                })
            } else if url.contains("/dns_records") {
                json!([{
                    "id": "rec1", "type": "A", "name": "www.example.com",
                    "content": "192.0.2.1", "ttl": 1, "proxied": true, "proxiable": true,
                }])
            } else if url.contains("/zones") {
                json!([{ "id": ZONE, "name": "example.com", "status": "active" }])
            } else if url.contains("/graphql") {
                return client::response()
                    .json(json!({ "data": { "viewer": { "zones": [] } }, "errors": null }));
            } else {
                json!([])
            };

            client::response().json(json!({
                "success": true,
                "errors": [],
                "result": body,
                "result_info": { "page": 1, "total_pages": 1 },
            }))
        })
        .prevent_stray_requests()
}

fn connect_form(token: &str) -> Value {
    json!({ "name": "McNees Media", "cloudflare_id": ACCOUNT, "api_token": token })
}

/// A team that already has the example.com zone connected.
async fn connected_team(role: Role) -> laravel::Result<(Team, User, Zone)> {
    let (team, user) = support::member(role).await?;
    let account = create!(CloudAccount::factory() {
        external_id: ACCOUNT,
        api_token: "good-token",
    })
    .await?;
    account.teams().attach(&team).await?;
    let zone = create!(Zone::factory() {
        account_id: account.id,
        external_id: ZONE,
        name: "example.com",
    })
    .await?;
    Ok((team, user, zone))
}

#[laravel::test]
async fn admins_connect_an_account_and_sites_pick_up_its_zone(
    app: Application,
) -> laravel::Result<()> {
    let http = fake_cloudflare();
    let (team, admin) = support::member(Role::Admin).await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let site =
        create!(Site::factory() { project_id: project.id, domain: "www.example.com" }).await?;

    app.post(format!("/teams/{}/cloud-accounts", team.slug))
        .acting_as(&admin)
        .json(connect_form("good-token"))
        .await
        .assert_redirect_to(format!("/teams/{}/cloud-accounts", team.slug));

    let account = CloudAccount::first_where(CloudAccount::external_id.eq(ACCOUNT))
        .await?
        .expect("account");
    assert_eq!(account.api_token.as_str(), "good-token");
    assert_eq!(account.token_hint, "oken");

    // The token is encrypted at rest.
    let stored: Option<String> = db::table("cloudflare_accounts")
        .filter(col("id").eq(account.id))
        .value("api_token")
        .await?;
    assert!(!stored.expect("stored token").contains("good-token"));

    // Every permission is checked, and all pass except the tunnel, which the
    // fake forbids.
    let checked: Vec<_> = account
        .checks
        .iter()
        .map(|c| c.permission.as_str())
        .collect();
    let wanted: Vec<_> = PERMISSIONS.iter().map(|p| p.permission).collect();
    assert_eq!(checked, wanted);
    let failed: Vec<_> = account
        .checks
        .iter()
        .filter(|c| !c.ok)
        .map(|c| c.permission.as_str())
        .collect();
    assert_eq!(failed, ["Cloudflare Tunnel: Edit"]);

    let zone = Zone::first_where(Zone::external_id.eq(ZONE))
        .await?
        .expect("zone");
    assert_eq!(zone.account_id, account.id);
    let site = Site::find(site.id).await?.expect("site");
    assert_eq!(site.zone_id, Some(zone.id));

    http.assert_sent(|request| request.url().contains("/user/tokens/verify"));

    let actions = AuditLog::query()
        .filter(AuditLog::team_id.eq(team.id))
        .pluck(AuditLog::action)
        .await?;
    assert_eq!(actions, ["cloudflare.connected"]);

    app.get(format!("/teams/{}/cloud-accounts", team.slug))
        .acting_as(&admin)
        .await
        .assert_ok()
        .assert_inertia()
        .component("cloudflare/Index")
        .has_count("accounts", 1)
        .equals("accounts.0.zones.0.name", "example.com")
        .missing("accounts.0.account.api_token")
        .etc();

    // These pages link the domains their text mentions.
    for page in ["audit-logs", "alerts"] {
        app.get(format!("/teams/{}/{page}", team.slug))
            .acting_as(&admin)
            .await
            .assert_ok()
            .assert_inertia()
            .equals("zones.0", "example.com")
            .etc();
    }

    Ok(())
}

#[laravel::test]
async fn a_bad_token_is_rejected_and_nothing_is_saved(app: Application) -> laravel::Result<()> {
    let _http = fake_cloudflare();
    let (team, admin) = support::member(Role::Owner).await?;

    app.post(format!("/teams/{}/cloud-accounts", team.slug))
        .acting_as(&admin)
        .json(connect_form("wrong-token"))
        .await
        .assert_invalid(&["api_token"]);

    assert_eq!(CloudAccount::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn members_cannot_connect_accounts_or_change_dns(app: Application) -> laravel::Result<()> {
    let http = fake_cloudflare();
    let (team, member, zone) = connected_team(Role::Member).await?;

    app.post(format!("/teams/{}/cloud-accounts", team.slug))
        .acting_as(&member)
        .json(connect_form("good-token"))
        .await
        .assert_forbidden();

    // Members can read the zone's records.
    app.get(format!("/teams/{}/zones/{}", team.slug, zone.external_id))
        .acting_as(&member)
        .await
        .assert_ok()
        .assert_inertia()
        .component("zones/Show")
        .equals("can.edit", false)
        .load_deferred_props()
        .await
        .has_count("dns.records", 1)
        .etc();

    app.post(format!(
        "/teams/{}/zones/{}/records",
        team.slug, zone.external_id
    ))
    .acting_as(&member)
    .json(json!({ "kind": "A", "name": "api", "content": "192.0.2.9", "ttl": 1, "proxied": true }))
    .await
    .assert_forbidden();

    app.delete(format!(
        "/teams/{}/zones/{}/records/rec1",
        team.slug, zone.external_id
    ))
    .acting_as(&member)
    .await
    .assert_forbidden();

    http.assert_not_sent(|request| request.method() != Method::GET);

    Ok(())
}

#[laravel::test]
async fn the_last_known_records_come_with_the_page(app: Application) -> laravel::Result<()> {
    let _http = fake_cloudflare();
    let (team, member, zone) = connected_team(Role::Member).await?;
    let page = format!("/teams/{}/zones/{}", team.slug, zone.external_id);

    // Before the first check there is nothing to show yet.
    app.get(page.clone())
        .acting_as(&member)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("snapshot", json!(null))
        .etc();

    app::console::check_dns_drift().await?;

    app.get(page)
        .acting_as(&member)
        .await
        .assert_ok()
        .assert_inertia()
        .has_count("snapshot", 1)
        .equals("snapshot.0.name", "www.example.com")
        .missing("dns")
        .etc();

    Ok(())
}

#[laravel::test]
async fn another_teams_zone_is_a_404(app: Application) -> laravel::Result<()> {
    let _http = fake_cloudflare();
    let (_, _, zone) = connected_team(Role::Owner).await?;
    let (other, outsider) = support::member(Role::Owner).await?;

    app.get(format!("/teams/{}/zones/{}", other.slug, zone.external_id))
        .acting_as(&outsider)
        .await
        .assert_not_found();

    app.post(format!(
        "/teams/{}/zones/{}/records",
        other.slug, zone.external_id
    ))
    .acting_as(&outsider)
    .json(
        json!({ "kind": "A", "name": "evil", "content": "192.0.2.66", "ttl": 1, "proxied": false }),
    )
    .await
    .assert_not_found();

    Ok(())
}

#[laravel::test]
async fn admins_add_and_delete_dns_records(app: Application) -> laravel::Result<()> {
    let http = fake_cloudflare();
    let (team, admin, zone) = connected_team(Role::Admin).await?;
    let page = format!("/teams/{}/zones/{}", team.slug, zone.external_id);

    app.post(format!("{page}/records"))
        .acting_as(&admin)
        .from(&page)
        .json(json!({
            "kind": "cname", "name": "WWW", "content": "example.pages.dev",
            "ttl": 300, "proxied": true, "comment": "",
        }))
        .await
        .assert_redirect_back_without_errors();

    http.assert_sent(|request| {
        let body = request.data();
        request.method() == Method::POST
            && request.url().ends_with(&format!("/zones/{ZONE}/dns_records"))
            && body["type"] == "CNAME"
            && body["name"] == "www.example.com"
            && body["content"] == "example.pages.dev"
            // Proxied records always use automatic TTL.
            && body["ttl"] == 1
            && body["proxied"] == true
            && body["comment"].is_null()
    });

    app.post(format!("{page}/records"))
        .acting_as(&admin)
        .from(&page)
        .json(json!({ "kind": "MX", "name": "@", "content": "mx.example.net", "ttl": 3600, "proxied": true }))
        .await
        .assert_invalid(&["priority"]);

    app.delete(format!("{page}/records/rec1"))
        .acting_as(&admin)
        .from(&page)
        .await
        .assert_redirect_back();

    http.assert_sent(|request| {
        request.method() == Method::DELETE
            && request
                .url()
                .ends_with(&format!("/zones/{ZONE}/dns_records/rec1"))
    });

    let log = AuditLog::query()
        .filter(AuditLog::team_id.eq(team.id))
        .order_by(AuditLog::id.asc())
        .pluck(AuditLog::description)
        .await?;
    assert_eq!(
        log,
        [
            "Added the CNAME record www.example.com → example.pages.dev",
            "Deleted the A record www.example.com → 192.0.2.1",
        ]
    );

    Ok(())
}

#[laravel::test]
async fn accounts_are_shared_between_teams_and_forgotten_by_the_last_one(
    app: Application,
) -> laravel::Result<()> {
    let _http = fake_cloudflare();
    let (first, owner, zone) = connected_team(Role::Owner).await?;
    let second = Team::factory().create().await?;
    support::join(&second, &owner, Role::Admin).await?;
    let account = CloudAccount::find(zone.account_id).await?.expect("account");

    // Connecting the same account again points people at linking instead.
    app.post(format!("/teams/{}/cloud-accounts", second.slug))
        .acting_as(&owner)
        .json(connect_form("good-token"))
        .await
        .assert_invalid(&["cloudflare_id"]);

    app.post(format!("/teams/{}/cloud-accounts/link", second.slug))
        .acting_as(&owner)
        .json(json!({ "account_id": account.id }))
        .await
        .assert_redirect_to(format!("/teams/{}/cloud-accounts", second.slug));
    assert_eq!(account.teams().count().await?, 2);

    // A site in the second team now matches the shared zone.
    let project = create!(Project::factory() { team_id: second.id }).await?;
    app.post(format!(
        "/teams/{}/projects/{}/sites",
        second.slug, project.slug
    ))
    .acting_as(&owner)
    .form([
        ("name", "Shop"),
        ("framework", "astro"),
        ("production_branch", "main"),
        ("domain", "shop.example.com"),
    ])
    .await
    .assert_redirect();
    let site = Site::first_where(Site::project_id.eq(project.id))
        .await?
        .expect("site");
    assert_eq!(site.zone_id, Some(zone.id));

    // Each team's zone page lists only its own sites.
    let first_project = create!(Project::factory() { team_id: first.id }).await?;
    create!(Site::factory() { project_id: first_project.id, domain: "www.example.com", zone_id: zone.id }).await?;
    app.get(format!("/teams/{}/zones/{}", second.slug, zone.external_id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_inertia()
        .has_count("sites", 1)
        .equals("sites.0.domain", "shop.example.com")
        .etc();

    // Someone who doesn't manage a team with the account can't link it.
    let (third, stranger) = support::member(Role::Owner).await?;
    app.post(format!("/teams/{}/cloud-accounts/link", third.slug))
        .acting_as(&stranger)
        .json(json!({ "account_id": account.id }))
        .await
        .assert_invalid(&["account_id"]);

    app.delete(format!(
        "/teams/{}/cloud-accounts/{}",
        first.slug, account.id
    ))
    .acting_as(&owner)
    .await
    .assert_redirect();
    app.assert_model_exists(&account).await;

    app.delete(format!(
        "/teams/{}/cloud-accounts/{}",
        second.slug, account.id
    ))
    .acting_as(&owner)
    .await
    .assert_redirect();
    app.assert_model_missing(&account).await;
    app.assert_model_missing(&zone).await;

    let site = Site::find(site.id).await?.expect("site");
    assert_eq!(site.zone_id, None);

    Ok(())
}

#[laravel::test]
async fn admins_pick_a_tunnel_and_route_a_hostname_through_it(
    app: Application,
) -> laravel::Result<()> {
    let http = fake_cloudflare();
    let (team, admin, zone) = connected_team(Role::Admin).await?;
    let account = CloudAccount::find(zone.account_id).await?.expect("account");
    let base = format!("/teams/{}/cloud-accounts/{}", team.slug, account.id);

    // Without a tunnel, admins see the account's tunnels to pick from.
    app.get(format!("/teams/{}/cloud-accounts", team.slug))
        .acting_as(&admin)
        .await
        .assert_inertia()
        .load_deferred_props()
        .await
        .equals(
            &format!("tunnels.{}.available.0.name", account.id),
            "dashboard",
        )
        .etc();

    app.post(format!("{base}/tunnel"))
        .acting_as(&admin)
        .json(json!({ "tunnel_id": TUNNEL }))
        .await
        .assert_redirect();
    let account = CloudAccount::find(account.id).await?.expect("account");
    assert_eq!(account.tunnel_id.as_deref(), Some(TUNNEL));
    assert_eq!(account.tunnel_name.as_deref(), Some("dashboard"));

    // A hostname outside the account's zones is refused.
    app.post(format!("{base}/tunnel/routes"))
        .acting_as(&admin)
        .json(json!({ "hostname": "app.elsewhere.net", "service": "http://app:8000" }))
        .await
        .assert_invalid(&["hostname"]);

    app.post(format!("{base}/tunnel/routes"))
        .acting_as(&admin)
        .json(json!({ "hostname": "Shop.Example.com", "service": "http://site-shop:3000" }))
        .await
        .assert_redirect();

    // The new rule goes ahead of the catch-all, and other settings survive.
    http.assert_sent(|request| {
        let config = &request.data()["config"];
        request.method() == Method::PUT
            && config["ingress"]
                == json!([
                    { "hostname": "supernova.dvflw.co", "service": "http://app:8000" },
                    { "hostname": "shop.example.com", "service": "http://site-shop:3000" },
                    { "service": "http_status:404" },
                ])
            && config["warp-routing"]["enabled"] == false
    });
    http.assert_sent(|request| {
        let body = request.data();
        request.method() == Method::POST
            && body["type"] == "CNAME"
            && body["name"] == "shop.example.com"
            && body["content"] == format!("{TUNNEL}.cfargotunnel.com")
            && body["proxied"] == true
    });

    app.get(format!("/teams/{}/cloud-accounts", team.slug))
        .acting_as(&admin)
        .await
        .assert_inertia()
        .load_deferred_props()
        .await
        .equals(&format!("tunnels.{}.status", account.id), "healthy")
        .equals(&format!("tunnels.{}.connections", account.id), 2)
        .equals(
            &format!("tunnels.{}.routes.0.hostname", account.id),
            "supernova.dvflw.co",
        )
        .etc();

    Ok(())
}

#[laravel::test]
async fn a_new_tunnel_gets_a_name_cloudflare_accepts(app: Application) -> laravel::Result<()> {
    let _http = client::fake().with("api.cloudflare.com/*", |request: &Request| {
        let name = request.data()["name"].clone();
        if request.method() != Method::POST {
            return client::response().json(json!({
                "success": true,
                "result": [{ "id": TUNNEL, "name": "supernova", "status": "healthy" }],
            }));
        }
        if name == "supernova" {
            return client::response().status(409).json(json!({
                "success": false,
                "errors": [{ "code": 1013, "message": "You already have a tunnel with this name" }],
            }));
        }
        client::response().json(json!({
            "success": true,
            "result": { "id": "99999999-9999-9999-9999-999999999999", "name": name, "status": "inactive" },
        }))
    });
    let (team, admin, zone) = connected_team(Role::Admin).await?;

    // What the form sends for "Create a new tunnel".
    app.post(format!(
        "/teams/{}/cloud-accounts/{}/tunnel",
        team.slug, zone.account_id
    ))
    .acting_as(&admin)
    .json(json!({ "tunnel_id": "" }))
    .await
    .assert_redirect();

    let account = CloudAccount::find(zone.account_id).await?.expect("account");
    assert_eq!(account.tunnel_name.as_deref(), Some("supernova-2"));
    Ok(())
}

#[laravel::test]
async fn the_drift_check_logs_changes_made_outside_supernova(
    _app: Application,
) -> laravel::Result<()> {
    let _http = fake_cloudflare();
    let (team, _admin, zone) = connected_team(Role::Admin).await?;

    // The first check only takes a snapshot.
    app::console::check_dns_drift().await?;
    assert_eq!(AuditLog::query().count().await?, 0);

    // Someone points www somewhere else in the Cloudflare dashboard.
    let zone = Zone::find(zone.id).await?.expect("zone");
    let mut snapshot = zone.dns_snapshot.clone().expect("snapshot").0;
    snapshot[0].content = "192.0.2.200".into();
    let mut zone = zone;
    let dns_snapshot = laravel::db::Json(snapshot);
    laravel::model::update!(zone { dns_snapshot }).await?;

    // It's where a site is served, so its team hears about it.
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let site = create!(Site::factory() { project_id: project.id, name: "Shop" }).await?;
    laravel::db::table("site_hosts")
        .insert(laravel::db::values! {
            site_id: site.id, kind: "worker", target: "sn-1", hostname: "www.example.com",
            cloudflare_account_id: zone.account_id,
            zone_id: zone.external_id.as_str(),
        })
        .await?;
    // Nothing happened to its other hostname, which mustn't close the alert.
    laravel::db::table("site_hosts")
        .insert(laravel::db::values! {
            site_id: site.id, kind: "worker", target: "sn-1-redirects", hostname: "old.example.com",
            cloudflare_account_id: zone.account_id,
            zone_id: zone.external_id.as_str(),
        })
        .await?;
    let alerts = || async { app::alerts::listed(Some(&[site.id])).await };

    app::console::check_dns_drift().await?;
    let open = alerts().await?;
    assert_eq!(open[0].title, "Shop: DNS changed outside Supernova");
    assert!(open[0].summary.contains("www.example.com"));
    assert!(open[0].resolved_at.is_none());

    let entries = AuditLog::query()
        .filter(AuditLog::team_id.eq(team.id))
        .pluck(AuditLog::description)
        .await?;
    assert_eq!(
        entries,
        [
            "Outside Supernova: changed the A record www.example.com (pointed it at 192.0.2.1) in example.com"
        ]
    );

    // Nothing changed since, so the next check is quiet.
    app::console::check_dns_drift().await?;
    assert_eq!(AuditLog::query().count().await?, 1);
    assert!(alerts().await?[0].resolved_at.is_some());

    Ok(())
}

#[laravel::test]
async fn a_supernova_edit_does_not_swallow_an_earlier_outside_change(
    app: Application,
) -> laravel::Result<()> {
    let _http = fake_cloudflare();
    let (team, admin, zone) = connected_team(Role::Admin).await?;
    app::console::check_dns_drift().await?;

    // www changed in Cloudflare after the daily check...
    let mut zone = Zone::find(zone.id).await?.expect("zone");
    let mut snapshot = zone.dns_snapshot.clone().expect("snapshot").0;
    snapshot[0].content = "192.0.2.200".into();
    let dns_snapshot = laravel::db::Json(snapshot);
    laravel::model::update!(zone { dns_snapshot }).await?;

    // ...then an admin adds an unrelated record through Supernova.
    let page = format!("/teams/{}/zones/{}", team.slug, zone.external_id);
    app.post(format!("{page}/records"))
        .acting_as(&admin)
        .from(&page)
        .json(json!({ "kind": "TXT", "name": "@", "content": "hello", "ttl": 1, "proxied": false }))
        .await
        .assert_redirect_back_without_errors();

    let actions = AuditLog::query()
        .filter(AuditLog::team_id.eq(team.id))
        .order_by(AuditLog::id.asc())
        .pluck(AuditLog::action)
        .await?;
    assert_eq!(actions, ["dns.drift", "dns.created"]);

    Ok(())
}

/// A token that may do everything on example.com except `denied`, a piece of
/// a URL. `answer` is what Cloudflare says to that call.
fn fake_token_without(denied: &'static str, status: u16, code: i64) -> HttpFake {
    client::fake()
        .with("api.cloudflare.com/*", move |request: &Request| {
            let url = request.url();
            if url.contains(denied) {
                return client::response().status(status).json(json!({
                    "success": false,
                    "errors": [{ "code": code, "message": "Authentication error" }],
                }));
            }
            let result = if url.contains("/zones?") {
                json!([{ "id": ZONE, "name": "example.com", "status": "active" }])
            } else {
                json!({ "status": "active" })
            };
            client::response().json(json!({
                "success": true, "errors": [], "result": result,
                "result_info": { "page": 1, "total_pages": 1 },
            }))
        })
        .prevent_stray_requests()
}

#[laravel::test]
async fn connecting_an_account_names_a_missing_permission(app: Application) -> laravel::Result<()> {
    // Cloudflare's own code for it counts, even with a 400.
    let http = fake_token_without("/purge_cache", 400, 10000);
    let (team, admin) = support::member(Role::Admin).await?;

    app.post(format!("/teams/{}/cloud-accounts", team.slug))
        .acting_as(&admin)
        .json(connect_form("good-token"))
        .await
        .assert_redirect();

    let account = CloudAccount::first_where(CloudAccount::external_id.eq(ACCOUNT))
        .await?
        .expect("account");
    assert_eq!(cloud::missing(&account.checks), ["Cache Purge: Purge"]);

    // The purge names a hostname nothing is served on, never a real one.
    http.assert_sent(|request| {
        request
            .url()
            .ends_with(&format!("/zones/{ZONE}/purge_cache"))
            && request.data()["hosts"] == json!(["supernova-permission-check.example.com"])
    });

    // The page says which one, without anyone asking again.
    app.get(format!("/teams/{}/cloud-accounts", team.slug))
        .acting_as(&admin)
        .await
        .assert_inertia()
        .has_count("permissions.cloudflare", PERMISSIONS.len())
        .equals(
            "accounts.0.account.checks.4.permission",
            "Cache Purge: Purge",
        )
        .equals("accounts.0.account.checks.4.ok", false)
        .etc();

    Ok(())
}

#[laravel::test]
async fn optional_and_unanswered_permissions_do_not_count_as_missing(
    _app: Application,
) -> laravel::Result<()> {
    let zone = cloud::ZoneInfo {
        id: ZONE.into(),
        name: "example.com".into(),
        status: "active".into(),
    };
    let client = cloudflare::Cloudflare::new("good-token");

    let _http = fake_token_without("/bot_management", 403, 10000);
    let checks = client.check_permissions(ACCOUNT, Some(&zone)).await;
    let failed: Vec<_> = checks.iter().filter(|c| !c.ok).collect();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].permission, "Bot Management: Edit");
    assert!(cloud::missing(&checks).is_empty());

    // Cloudflare having a bad day isn't a missing permission.
    let _http = fake_token_without("/purge_cache", 503, 0);
    let checks = client.check_permissions(ACCOUNT, Some(&zone)).await;
    assert!(checks.iter().any(|c| c.unsure && !c.ok));
    assert!(cloud::missing(&checks).is_empty());

    Ok(())
}

#[laravel::test]
async fn accounts_are_checked_again_every_day(_app: Application) -> laravel::Result<()> {
    let _http = fake_token_without("/purge_cache", 403, 10000);
    let (_, _, zone) = connected_team(Role::Admin).await?;

    app::console::refresh_cloud_accounts().await?;

    let account = CloudAccount::find(zone.account_id).await?.expect("account");
    assert_eq!(cloud::missing(&account.checks), ["Cache Purge: Purge"]);
    assert!(account.checked_at.is_some());

    Ok(())
}
