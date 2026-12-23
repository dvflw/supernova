mod support;

use app::models::{Membership, PersonalAccessToken, Role, Team, User};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use laravel::http::client::{self, Request};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;

const CLIENT: &str = "https://claude.ai/oauth/mcp-oauth-client-metadata";
const CALLBACK: &str = "https://claude.ai/api/mcp/auth_callback";
const VERIFIER: &str = "a-verifier-that-is-at-least-forty-three-characters-long";

fn fake_client() -> client::HttpFake {
    client::fake()
        .with(CLIENT, |_: &Request| {
            client::response().json(json!({
                "client_id": CLIENT,
                "client_name": "Claude",
                "redirect_uris": [CALLBACK],
            }))
        })
        .with("https://claude.ai/code", |_: &Request| {
            client::response().json(json!({
                "client_id": "https://claude.ai/code",
                "client_name": "Claude Code",
                "redirect_uris": ["http://localhost/callback", "http://127.0.0.1/callback"],
            }))
        })
        .with("https://claude.ai/liar", |_: &Request| {
            client::response().json(json!({
                "client_id": CLIENT,
                "client_name": "Claude",
                "redirect_uris": [CALLBACK],
            }))
        })
}

fn asked() -> Value {
    json!({
        "client_id": CLIENT,
        "redirect_uri": CALLBACK,
        "response_type": "code",
        "code_challenge": URL_SAFE_NO_PAD.encode(Sha256::digest(VERIFIER)),
        "code_challenge_method": "S256",
        "state": "a state&more",
        "resource": app::oauth::resource(),
    })
}

fn with(mut value: Value, changes: Value) -> Value {
    for (key, change) in changes.as_object().unwrap() {
        value[key] = change.clone();
    }
    value
}

fn authorize_url(asked: &Value) -> String {
    let mut url = Url::parse("http://x/oauth/authorize").unwrap();
    for (key, value) in asked.as_object().unwrap() {
        url.query_pairs_mut()
            .append_pair(key, value.as_str().unwrap());
    }
    format!("/oauth/authorize?{}", url.query().unwrap())
}

/// What the app's callback is sent.
fn answer(response: &TestResponse, name: &str) -> Option<String> {
    let location = response.header("location")?;
    let url = Url::parse(location).ok()?;
    assert!(location.starts_with(CALLBACK), "went to {location}");
    url.query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
}

async fn approve(app: &Application, user: &User, team: &Team, access: &str) -> TestResponse {
    app.post("/oauth/authorize")
        .acting_as(user)
        .json(with(
            asked(),
            json!({ "approve": true, "team_id": team.id, "access": access }),
        ))
        .await
}

async fn redeem(app: &Application, code: &str, verifier: &str) -> TestResponse {
    app.post("/oauth/token")
        .form([
            ("grant_type", "authorization_code"),
            ("client_id", CLIENT),
            ("code", code),
            ("redirect_uri", CALLBACK),
            ("code_verifier", verifier),
        ])
        .await
}

async fn refresh(app: &Application, token: &str) -> TestResponse {
    app.post("/oauth/token")
        .form([
            ("grant_type", "refresh_token"),
            ("client_id", CLIENT),
            ("refresh_token", token),
        ])
        .await
}

async fn ping(app: &Application, token: &str) -> TestResponse {
    app.post("/mcp")
        .token(token)
        .json(json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
        .await
}

fn field(response: &TestResponse, name: &str) -> String {
    let body: Value = serde_json::from_str(&response.text()).unwrap();
    body[name].as_str().unwrap().to_string()
}

/// Signs in and returns the access and refresh tokens.
async fn connect(app: &Application, user: &User, team: &Team) -> (String, String) {
    let code = answer(&approve(app, user, team, "write").await, "code").unwrap();
    let tokens = redeem(app, &code, VERIFIER).await;
    tokens.assert_ok();
    (
        field(&tokens, "access_token"),
        field(&tokens, "refresh_token"),
    )
}

#[laravel::test]
async fn apps_find_the_sign_in_from_a_401(app: Application) -> laravel::Result<()> {
    let base = app::oauth::issuer();
    let refused = app.post("/mcp").json(json!({})).await;
    refused.assert_status(401);
    assert_eq!(
        refused.header("www-authenticate"),
        Some(
            format!("Bearer resource_metadata=\"{base}/.well-known/oauth-protected-resource/mcp\"")
                .as_str()
        )
    );
    for path in ["", "/mcp"] {
        app.get(format!("/.well-known/oauth-protected-resource{path}"))
            .await
            .assert_ok()
            .assert_json_path("resource", format!("{base}/mcp"))
            .assert_json_path("authorization_servers.0", base.clone());
    }
    app.get("/.well-known/oauth-authorization-server")
        .await
        .assert_ok()
        .assert_json_path("issuer", base.clone())
        .assert_json_path("client_id_metadata_document_supported", true)
        .assert_json_path("token_endpoint_auth_methods_supported.0", "none")
        .assert_json_path("code_challenge_methods_supported.0", "S256");
    Ok(())
}

#[laravel::test]
async fn a_person_connects_claude_and_disconnects_it(app: Application) -> laravel::Result<()> {
    let _http = fake_client();
    let (team, user) = support::member(Role::Member).await?;

    // Guests log in first.
    app.get(authorize_url(&asked())).await.assert_redirect();
    app.get(authorize_url(&asked()))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_inertia()
        .component("oauth/Authorize")
        .has_count("teams", 1)
        .has_count("accesses", 3)
        .etc();

    let approved = approve(&app, &user, &team, "write").await;
    assert_eq!(answer(&approved, "state").as_deref(), Some("a state&more"));
    let code = answer(&approved, "code").unwrap();
    let tokens = redeem(&app, &code, VERIFIER).await;
    tokens
        .assert_ok()
        .assert_json_path("token_type", "Bearer")
        .assert_json_path("expires_in", 3600)
        .assert_json_path("scope", "read write");
    assert_eq!(tokens.header("cache-control"), Some("no-store"));
    let access = field(&tokens, "access_token");
    ping(&app, &access).await.assert_ok();

    // The code worked once.
    redeem(&app, &code, VERIFIER)
        .await
        .assert_status(400)
        .assert_json_path("error", "invalid_grant");

    let stored = PersonalAccessToken::query().first().await?.unwrap();
    assert_eq!(stored.name, "Claude");
    assert_eq!(stored.team_id, team.id);
    assert_eq!(stored.client_id.as_deref(), Some(CLIENT));

    app.delete(format!("/settings/tokens/{}", stored.id))
        .acting_as(&user)
        .await
        .assert_redirect();
    ping(&app, &access).await.assert_status(401);
    refresh(&app, &field(&tokens, "refresh_token"))
        .await
        .assert_status(400);
    Ok(())
}

#[laravel::test]
async fn codes_need_the_verifier_and_a_minute(app: Application) -> laravel::Result<()> {
    let _http = fake_client();
    let (team, user) = support::member(Role::Member).await?;

    let code = answer(&approve(&app, &user, &team, "read").await, "code").unwrap();
    redeem(&app, &code, "someone-elses-verifier")
        .await
        .assert_status(400);
    // A wrong try spends it.
    redeem(&app, &code, VERIFIER).await.assert_status(400);

    let code = answer(&approve(&app, &user, &team, "read").await, "code").unwrap();
    app.travel(61.seconds());
    redeem(&app, &code, VERIFIER).await.assert_status(400);
    assert_eq!(PersonalAccessToken::query().count().await?, 0);
    Ok(())
}

#[laravel::test]
async fn refresh_tokens_rotate(app: Application) -> laravel::Result<()> {
    let _http = fake_client();
    let (team, user) = support::member(Role::Member).await?;
    let (access, first) = connect(&app, &user, &team).await;

    app.travel(61.minutes());
    ping(&app, &access).await.assert_status(401);
    let renewed = refresh(&app, &first).await;
    renewed.assert_ok();
    let second = field(&renewed, "refresh_token");
    assert_ne!(first, second);
    ping(&app, &field(&renewed, "access_token"))
        .await
        .assert_ok();

    // Asking twice at once gets the same answer.
    let again = refresh(&app, &first).await;
    again.assert_ok();
    assert_eq!(field(&again, "refresh_token"), second);

    // Later, a used one means it leaked: everything stops.
    app.travel(2.minutes());
    refresh(&app, &first)
        .await
        .assert_status(400)
        .assert_json_path("error", "invalid_grant");
    refresh(&app, &second).await.assert_status(400);
    ping(&app, &field(&renewed, "access_token"))
        .await
        .assert_status(401);
    Ok(())
}

#[laravel::test]
async fn sign_ins_end_when_unused_or_when_the_person_leaves(
    app: Application,
) -> laravel::Result<()> {
    let _http = fake_client();
    let (team, user) = support::member(Role::Member).await?;

    let (_, token) = connect(&app, &user, &team).await;
    app::oauth::prune().await?;
    assert_eq!(PersonalAccessToken::query().count().await?, 1);
    app.travel(91.days());
    refresh(&app, &token).await.assert_status(400);
    // Tokens people made themselves have no refresh date and stay.
    PersonalAccessToken::issue(&user, &team, "Mine", &[], None).await?;
    app::oauth::prune().await?;
    assert_eq!(PersonalAccessToken::query().count().await?, 1);

    let (_, token) = connect(&app, &user, &team).await;
    Membership::query()
        .filter(Membership::user_id.eq(user.id))
        .delete()
        .await?;
    refresh(&app, &token).await.assert_status(400);
    Ok(())
}

#[laravel::test]
async fn unknown_apps_and_addresses_are_never_redirected_to(
    app: Application,
) -> laravel::Result<()> {
    let http = fake_client();
    let (_, user) = support::member(Role::Member).await?;

    for changes in [
        json!({ "client_id": "https://evil.example/client" }),
        json!({ "client_id": "https://claude.ai.evil.example/client" }),
        json!({ "client_id": "https://claude.ai:8443/client" }),
        json!({ "client_id": "http://claude.ai/client" }),
        json!({ "client_id": "https://claude.ai/liar" }),
        json!({ "redirect_uri": "https://evil.example/callback" }),
        json!({ "redirect_uri": format!("{CALLBACK}/more") }),
        json!({ "client_id": "https://claude.ai/code", "redirect_uri": "http://localhost/other" }),
        json!({ "client_id": "https://claude.ai/code", "redirect_uri": "http://evil.example:80/callback" }),
        json!({ "client_id": "https://claude.ai/code", "redirect_uri": "http://x@localhost/callback" }),
    ] {
        let page = app
            .get(authorize_url(&with(asked(), changes.clone())))
            .acting_as(&user)
            .await;
        assert_eq!(page.header("location"), None, "{changes}");
        page.assert_ok()
            .assert_inertia()
            .component("oauth/Authorize")
            .has("problem")
            .etc();
    }
    http.assert_not_sent(|request: &Request| !request.url().starts_with("https://claude.ai/"));

    // Claude Code listens on whatever port is free.
    app.get(authorize_url(&with(
        asked(),
        json!({ "client_id": "https://claude.ai/code", "redirect_uri": "http://localhost:3118/callback" }),
    )))
    .acting_as(&user)
    .await
    .assert_ok()
    .assert_inertia()
    .has("app")
    .etc();
    Ok(())
}

#[laravel::test]
async fn bad_requests_and_refusals_go_back_to_the_app(app: Application) -> laravel::Result<()> {
    let _http = fake_client();
    let (team, user) = support::member(Role::Member).await?;

    for (changes, error) in [
        (
            json!({ "response_type": "token" }),
            "unsupported_response_type",
        ),
        (
            json!({ "code_challenge_method": "plain" }),
            "invalid_request",
        ),
        (
            json!({ "resource": "https://other.example/mcp" }),
            "invalid_target",
        ),
        (json!({ "scope": "everything" }), "invalid_scope"),
    ] {
        let response = app
            .get(authorize_url(&with(asked(), changes)))
            .acting_as(&user)
            .await;
        assert_eq!(answer(&response, "error").as_deref(), Some(error));
        assert_eq!(answer(&response, "state").as_deref(), Some("a state&more"));
    }

    let refused = app
        .post("/oauth/authorize")
        .acting_as(&user)
        .json(with(asked(), json!({ "approve": false })))
        .await;
    assert_eq!(answer(&refused, "error").as_deref(), Some("access_denied"));

    // Not another team, nor more than the app asked for.
    let (other, _) = support::member(Role::Owner).await?;
    approve(&app, &user, &other, "read")
        .await
        .assert_invalid(&["team_id"]);
    app.post("/oauth/authorize")
        .acting_as(&user)
        .json(with(
            asked(),
            json!({ "approve": true, "team_id": team.id, "access": "write", "scope": "read" }),
        ))
        .await
        .assert_invalid(&["access"]);
    Ok(())
}
