mod support;

use std::sync::{Arc, Mutex};

use app::models::{AuditLog, CloudflareAccount, Framework, Project, Role, Site, Team, User, Zone};
use laravel::http::Method;
use laravel::http::client::{self, HttpFake, Request};
use laravel::model::create;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

const ACCOUNT: &str = "0123456789abcdef0123456789abcdef";
const ZONE: &str = "fedcba9876543210fedcba9876543210";

/// What the fake Cloudflare zone holds.
#[derive(Default)]
struct ZoneState {
    firewall: Vec<Value>,
    rate_limit: Vec<Value>,
    cache: Vec<Value>,
    security_level: String,
    fight_mode: bool,
}

fn ok(result: Value) -> client::FakeResponse {
    client::response().json(json!({ "success": true, "errors": [], "result": result }))
}

/// A Cloudflare zone that remembers its rulesets and settings.
fn fake_zone(state: Arc<Mutex<ZoneState>>) -> HttpFake {
    client::fake()
        .with("api.cloudflare.com/*", move |request: &Request| {
            let url = request.url();
            let put = request.method() == Method::PUT;
            let mut zone = state.lock().unwrap();

            let phase = [
                ("http_request_firewall_custom", 0),
                ("http_ratelimit", 1),
                ("http_request_cache_settings", 2),
            ]
            .into_iter()
            .find(|(name, _)| url.contains(&format!("/phases/{name}/")));

            if let Some((_, index)) = phase {
                let rules = match index {
                    0 => &mut zone.firewall,
                    1 => &mut zone.rate_limit,
                    _ => &mut zone.cache,
                };
                if put {
                    *rules = request.data()["rules"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                } else if rules.is_empty() {
                    return client::response().status(404).json(json!({
                        "success": false,
                        "errors": [{ "code": 10003, "message": "not found" }],
                    }));
                }
                let stored: Vec<Value> = rules
                    .iter()
                    .map(|rule| {
                        let mut rule = rule.clone();
                        rule["version"] = json!("1");
                        rule
                    })
                    .collect();
                return ok(json!({ "rules": stored }));
            }

            if url.contains("/settings/security_level") {
                if request.method() == Method::PATCH {
                    zone.security_level = request.data()["value"].as_str().unwrap().to_owned();
                }
                return ok(json!({ "id": "security_level", "value": zone.security_level }));
            }

            if url.contains("/bot_management") {
                if put {
                    zone.fight_mode = request.data()["fight_mode"].as_bool().unwrap();
                }
                return ok(json!({ "fight_mode": zone.fight_mode }));
            }

            ok(json!([]))
        })
        .prevent_stray_requests()
}

/// A team with example.com connected and a Next.js site on shop.example.com.
async fn zone_with_site(role: Role) -> laravel::Result<(Team, User, Zone)> {
    let (team, user) = support::member(role).await?;
    let account = create!(CloudflareAccount::factory() {
        cloudflare_id: ACCOUNT,
        api_token: "good-token",
    })
    .await?;
    account.teams().attach(&team).await?;
    let zone = create!(Zone::factory() {
        cloudflare_account_id: account.id,
        cloudflare_id: ZONE,
        name: "example.com",
    })
    .await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    create!(Site::factory() {
        project_id: project.id,
        domain: "shop.example.com",
        framework: Framework::Nextjs,
        zone_id: zone.id,
    })
    .await?;
    Ok((team, user, zone))
}

fn page(team: &Team, zone: &Zone) -> String {
    format!("/teams/{}/zones/{}", team.slug, zone.cloudflare_id)
}

#[laravel::test]
async fn admins_see_the_exact_rules_and_apply_them_keeping_the_zones_own(
    app: Application,
) -> laravel::Result<()> {
    let state = Arc::new(Mutex::new(ZoneState {
        security_level: "medium".into(),
        firewall: vec![json!({
            "id": "theirs", "ref": "theirs", "expression": "ip.src eq 192.0.2.1",
            "action": "skip", "action_parameters": { "ruleset": "current" },
        })],
        ..Default::default()
    }));
    let http = fake_zone(state.clone());
    let (team, admin, zone) = zone_with_site(Role::Admin).await?;
    let page = page(&team, &zone);

    app.get(&page)
        .acting_as(&admin)
        .await
        .assert_ok()
        .assert_inertia()
        .load_deferred_props()
        .await
        .equals("edge.hosts.0", "shop.example.com")
        .equals("edge.parts.0.key", "firewall")
        .equals("edge.parts.0.status", "off")
        .equals("edge.parts.0.other_rules", 1)
        .equals("edge.parts.0.rules.0.ref", "supernova_block_scanners")
        .equals("edge.parts.2.status", "off")
        .has_count("edge.parts.2.rules", 2)
        .equals("edge.under_attack.on", false)
        .equals("edge.bot_fight_mode.on", false);

    // Looking changes nothing.
    http.assert_not_sent(|request| request.method() != Method::GET);

    app.put(format!("{page}/edge/rules/firewall"))
        .acting_as(&admin)
        .from(&page)
        .json(json!({ "on": true }))
        .await
        .assert_redirect_back_without_errors();

    {
        let zone = state.lock().unwrap();
        assert_eq!(zone.firewall.len(), 2);
        // The zone's own rule runs first, and keeps its settings.
        assert_eq!(zone.firewall[0]["id"], "theirs");
        assert_eq!(zone.firewall[0]["action_parameters"]["ruleset"], "current");
        assert_eq!(zone.firewall[1]["ref"], "supernova_block_scanners");
        assert!(
            zone.firewall[1]["expression"]
                .as_str()
                .unwrap()
                .contains(r#"http.host in {"shop.example.com"}"#)
        );
    }

    app.put(format!("{page}/edge/rules/cache"))
        .acting_as(&admin)
        .from(&page)
        .json(json!({ "on": true }))
        .await
        .assert_redirect_back_without_errors();

    app.get(&page)
        .acting_as(&admin)
        .await
        .assert_inertia()
        .load_deferred_props()
        .await
        .equals("edge.parts.0.status", "applied")
        .equals("edge.parts.1.status", "off")
        .equals("edge.parts.2.status", "applied");

    // Removing takes only Supernova's rules away.
    app.put(format!("{page}/edge/rules/firewall"))
        .acting_as(&admin)
        .from(&page)
        .json(json!({ "on": false }))
        .await
        .assert_redirect_back_without_errors();
    assert_eq!(state.lock().unwrap().firewall.len(), 1);

    let log = AuditLog::query()
        .filter(AuditLog::team_id.eq(team.id))
        .order_by(AuditLog::id.asc())
        .pluck(AuditLog::description)
        .await?;
    assert_eq!(
        log,
        [
            "Applied the Block scanners edge rules to example.com",
            "Applied the Cache Next.js pages edge rules to example.com",
            "Removed the Block scanners edge rules from example.com",
        ]
    );

    Ok(())
}

#[laravel::test]
async fn a_zones_own_rate_limit_rule_is_never_replaced(app: Application) -> laravel::Result<()> {
    let state = Arc::new(Mutex::new(ZoneState {
        security_level: "medium".into(),
        rate_limit: vec![
            json!({ "id": "theirs", "ref": "theirs", "expression": "true", "action": "block" }),
        ],
        ..Default::default()
    }));
    let http = fake_zone(state.clone());
    let (team, admin, zone) = zone_with_site(Role::Owner).await?;
    let page = page(&team, &zone);

    app.put(format!("{page}/edge/rules/rate_limit"))
        .acting_as(&admin)
        .from(&page)
        .json(json!({ "on": true }))
        .await
        .assert_redirect_back();

    http.assert_not_sent(|request| request.method() == Method::PUT);
    assert_eq!(state.lock().unwrap().rate_limit[0]["id"], "theirs");
    assert_eq!(AuditLog::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn under_attack_mode_restores_the_previous_level(app: Application) -> laravel::Result<()> {
    let state = Arc::new(Mutex::new(ZoneState {
        security_level: "high".into(),
        ..Default::default()
    }));
    let _http = fake_zone(state.clone());
    let (team, admin, zone) = zone_with_site(Role::Admin).await?;
    let page = page(&team, &zone);

    app.put(format!("{page}/edge/under-attack"))
        .acting_as(&admin)
        .from(&page)
        .json(json!({ "on": true }))
        .await
        .assert_redirect_back_without_errors();
    assert_eq!(state.lock().unwrap().security_level, "under_attack");
    let stored = Zone::find(zone.id).await?.expect("zone");
    assert_eq!(stored.previous_security_level.as_deref(), Some("high"));

    app.put(format!("{page}/edge/under-attack"))
        .acting_as(&admin)
        .from(&page)
        .json(json!({ "on": false }))
        .await
        .assert_redirect_back_without_errors();
    assert_eq!(state.lock().unwrap().security_level, "high");
    let stored = Zone::find(zone.id).await?.expect("zone");
    assert_eq!(stored.previous_security_level, None);

    app.put(format!("{page}/edge/bot-fight-mode"))
        .acting_as(&admin)
        .from(&page)
        .json(json!({ "on": true }))
        .await
        .assert_redirect_back_without_errors();
    assert!(state.lock().unwrap().fight_mode);

    Ok(())
}

#[laravel::test]
async fn members_see_the_policy_but_cannot_change_it(app: Application) -> laravel::Result<()> {
    let state = Arc::new(Mutex::new(ZoneState {
        security_level: "medium".into(),
        ..Default::default()
    }));
    let http = fake_zone(state);
    let (team, member, zone) = zone_with_site(Role::Member).await?;
    let page = page(&team, &zone);

    app.get(&page)
        .acting_as(&member)
        .await
        .assert_ok()
        .assert_inertia()
        .load_deferred_props()
        .await
        .has_count("edge.parts", 3);

    for path in [
        "edge/rules/firewall",
        "edge/under-attack",
        "edge/bot-fight-mode",
    ] {
        app.put(format!("{page}/{path}"))
            .acting_as(&member)
            .json(json!({ "on": true }))
            .await
            .assert_forbidden();
    }

    // Another team can't reach the zone at all.
    let (other, outsider) = support::member(Role::Owner).await?;
    app.put(format!(
        "/teams/{}/zones/{ZONE}/edge/rules/firewall",
        other.slug
    ))
    .acting_as(&outsider)
    .json(json!({ "on": true }))
    .await
    .assert_not_found();

    http.assert_not_sent(|request| request.method() != Method::GET);

    Ok(())
}
