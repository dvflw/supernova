mod support;

use std::sync::{Arc, Mutex};

use app::models::{
    CloudflareAccount, Deployment, DeploymentStatus, Framework, PersonalAccessToken, Project, Role,
    Scope, Site, Team, User, Zone,
};
use app::workflows::RunRelease;
use laravel::http::Method;
use laravel::http::client::{self, Request};
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use laravel::workflow;
use serde_json::{Value, json};

const RECORD: &str = "rec-1";

/// A team with someone in `role` and a zone example.com holding one site
/// with two Next.js releases. Returns the earlier release's id.
async fn setup(role: Role) -> laravel::Result<(Team, User, Zone, i64)> {
    let (team, user) = support::member(role).await?;
    let account = create!(CloudflareAccount::factory() { api_token: "good-token" }).await?;
    account.teams().attach(&team).await?;
    let zone = create!(Zone::factory() {
        cloudflare_account_id: account.id,
        cloudflare_id: "cf-zone",
        name: "example.com",
    })
    .await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    let site = create!(Site::factory() {
        project_id: project.id,
        slug: "shop",
        framework: Framework::Nextjs,
        domain: "shop.example.com",
        zone_id: zone.id,
    })
    .await?;
    let earlier = create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Ready,
        trigger: "push",
        branch: "main",
        commit_sha: "0123456789abcdef",
        image: "supernova/site-1:1",
        finished_at: Timestamp::now(),
    })
    .await?;
    create!(Deployment {
        site_id: site.id,
        status: DeploymentStatus::Ready,
        trigger: "push",
        branch: "main",
        commit_sha: "fedcba9876543210",
        image: "supernova/site-1:2",
        finished_at: Timestamp::now(),
    })
    .await?;
    Ok((team, user, zone, earlier.id))
}

async fn token(user: &User, team: &Team, scopes: &[Scope]) -> laravel::Result<String> {
    Ok(
        PersonalAccessToken::issue(user, team, "Claude", scopes, None)
            .await?
            .1,
    )
}

fn call(tool: &str, arguments: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": arguments } })
}

#[derive(Default)]
struct ZoneState {
    deleted: bool,
    security_level: String,
}

fn ok(result: Value) -> client::FakeResponse {
    client::response().json(json!({ "success": true, "errors": [], "result": result }))
}

/// A Cloudflare zone with one TXT record and a security level.
fn fake_zone(state: Arc<Mutex<ZoneState>>) -> client::HttpFake {
    client::fake()
        .with("api.cloudflare.com/*", move |request: &Request| {
            let url = request.url();
            let mut zone = state.lock().unwrap();
            if url.contains("/settings/security_level") {
                if request.method() == Method::PATCH {
                    zone.security_level = request.data()["value"].as_str().unwrap().to_owned();
                }
                return ok(json!({ "id": "security_level", "value": zone.security_level }));
            }
            let record = json!({
                "id": RECORD, "type": "TXT", "name": "_verify.example.com",
                "content": "abc", "ttl": 1, "proxied": false,
            });
            if url.contains(&format!("/dns_records/{RECORD}")) {
                if request.method() == Method::DELETE {
                    zone.deleted = true;
                    return ok(json!({ "id": RECORD }));
                }
                return ok(record);
            }
            client::response().json(json!({
                "success": true,
                "result": if zone.deleted { json!([]) } else { json!([record]) },
                "result_info": { "page": 1, "total_pages": 1 },
            }))
        })
        .prevent_stray_requests()
}

#[laravel::test]
async fn destructive_tools_need_a_destructive_token(app: Application) -> laravel::Result<()> {
    let state = Arc::new(Mutex::new(ZoneState::default()));
    let http = fake_zone(state);
    let (team, owner, _, earlier) = setup(Role::Owner).await?;
    let write = token(&owner, &team, &[Scope::Write]).await?;
    let all = token(&owner, &team, &[Scope::Write, Scope::WriteDestructive]).await?;
    let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });

    app.post("/mcp")
        .token(&write)
        .json(list.clone())
        .await
        .assert_json_count_at("result.tools", 15);
    let listed = app.post("/mcp").token(&all).json(list).await;
    listed.assert_json_count_at("result.tools", 18);
    let tools = listed.json()["result"]["tools"].as_array().unwrap().clone();
    let delete = tools
        .iter()
        .find(|tool| tool["name"] == "delete_dns_record")
        .unwrap();
    assert_eq!(delete["annotations"]["destructiveHint"], true);

    for (tool, arguments) in [
        (
            "rollback_site",
            json!({ "site": "shop", "deployment": earlier }),
        ),
        (
            "delete_dns_record",
            json!({ "zone": "example.com", "record": RECORD }),
        ),
        (
            "set_under_attack_mode",
            json!({ "zone": "example.com", "on": true }),
        ),
    ] {
        app.post("/mcp")
            .token(&write)
            .json(call(tool, arguments))
            .await
            .assert_json_path("error.code", -32602);
    }
    http.assert_not_sent(|request| request.method() != Method::GET);

    Ok(())
}

#[laravel::test]
async fn members_roll_back_but_cant_touch_the_zone(app: Application) -> laravel::Result<()> {
    let workflows = workflow::fake();
    let state = Arc::new(Mutex::new(ZoneState {
        security_level: "medium".into(),
        ..Default::default()
    }));
    let http = fake_zone(state);
    let (team, member, _, earlier) = setup(Role::Member).await?;
    let all = token(&member, &team, &[Scope::Write, Scope::WriteDestructive]).await?;

    let rolled = app
        .post("/mcp")
        .token(&all)
        .json(call(
            "rollback_site",
            json!({ "site": "shop", "deployment": earlier }),
        ))
        .await;
    rolled
        .assert_json_path("result.isError", false)
        .assert_json_path("result.structuredContent.rollback", "started");
    let rollback = Deployment::query()
        .order_by(Deployment::id.desc())
        .first()
        .await?
        .unwrap();
    assert_eq!(rollback.trigger, "rollback");
    assert_eq!(rollback.image.as_deref(), Some("supernova/site-1:1"));
    workflows.assert_started_where::<RunRelease>(|run| run.deployment_id == rollback.id);

    // The live release isn't something to roll back to.
    let live = Deployment::query()
        .filter(Deployment::commit_sha.eq("fedcba9876543210"))
        .first()
        .await?
        .unwrap();
    app.post("/mcp")
        .token(&all)
        .json(call(
            "rollback_site",
            json!({ "site": "shop", "deployment": live.id }),
        ))
        .await
        .assert_json_path("result.isError", true);

    for (tool, arguments) in [
        (
            "delete_dns_record",
            json!({ "zone": "example.com", "record": RECORD }),
        ),
        (
            "set_under_attack_mode",
            json!({ "zone": "example.com", "on": true }),
        ),
    ] {
        app.post("/mcp")
            .token(&all)
            .json(call(tool, arguments))
            .await
            .assert_json_path("result.isError", true);
    }
    http.assert_not_sent(|request| request.method() != Method::GET);

    Ok(())
}

#[laravel::test]
async fn admins_delete_records_and_switch_under_attack_mode(
    app: Application,
) -> laravel::Result<()> {
    let state = Arc::new(Mutex::new(ZoneState {
        security_level: "high".into(),
        ..Default::default()
    }));
    let _http = fake_zone(state.clone());
    let (team, admin, zone, _) = setup(Role::Admin).await?;
    let all = token(&admin, &team, &[Scope::Write, Scope::WriteDestructive]).await?;

    app.post("/mcp")
        .token(&all)
        .json(call(
            "delete_dns_record",
            json!({ "zone": "example.com", "record": RECORD }),
        ))
        .await
        .assert_json_path("result.isError", false);
    assert!(state.lock().unwrap().deleted);

    app.post("/mcp")
        .token(&all)
        .json(call(
            "set_under_attack_mode",
            json!({ "zone": "example.com", "on": true }),
        ))
        .await
        .assert_json_path("result.isError", false);
    assert_eq!(state.lock().unwrap().security_level, "under_attack");
    let stored = Zone::find(zone.id).await?.expect("zone");
    assert_eq!(stored.previous_security_level.as_deref(), Some("high"));

    app.post("/mcp")
        .token(&all)
        .json(call(
            "set_under_attack_mode",
            json!({ "zone": "example.com", "on": false }),
        ))
        .await
        .assert_json_path("result.isError", false);
    assert_eq!(state.lock().unwrap().security_level, "high");

    let actions: Vec<String> = app::models::AuditLog::query()
        .filter(app::models::AuditLog::team_id.eq(team.id))
        .pluck(app::models::AuditLog::action)
        .await?;
    assert!(
        actions
            .iter()
            .any(|action| action == "mcp.delete_dns_record")
    );
    assert!(
        actions
            .iter()
            .any(|action| action == "mcp.set_under_attack_mode")
    );

    Ok(())
}
