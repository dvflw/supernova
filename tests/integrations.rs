mod support;

use app::integrations;
use app::mailer::{self, Provider};
use app::models::{Integration, Role, User};
use app::storage::Bucket;
use laravel::http::Method;
use laravel::http::client::{self, Request};
use laravel::mail;
use laravel::model::update;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

async fn admin() -> laravel::Result<User> {
    let (team, mut user) = support::member(Role::Owner).await?;
    update!(user {
        is_admin: true,
        current_team_id: Some(team.id),
    })
    .await?;
    Ok(user)
}

fn sendgrid(key: &str) -> Provider {
    Provider::SendGrid {
        api_key: key.into(),
    }
}

fn sendgrid_form(key: &str) -> Value {
    json!({
        "provider": "sendgrid",
        "api_key": key,
        "from_address": "supernova@dvflw.co",
        "from_name": "Supernova",
    })
}

#[laravel::test]
async fn only_admins_manage_integrations(app: Application) -> laravel::Result<()> {
    let (team, mut user) = support::member(Role::Owner).await?;
    update!(user {
        current_team_id: Some(team.id),
    })
    .await?;

    app.get("/settings/integrations")
        .acting_as(&user)
        .await
        .assert_status(403);
    app.put("/settings/integrations/email")
        .acting_as(&user)
        .json(sendgrid_form("SG.secret-key"))
        .await
        .assert_status(403);
    assert!(Integration::query().get().await?.is_empty());

    Ok(())
}

#[laravel::test]
async fn admins_save_a_checked_key_that_is_never_shown_again(
    app: Application,
) -> laravel::Result<()> {
    let user = admin().await?;
    let http = client::fake().with(
        "api.sendgrid.com/v3/scopes",
        json!({ "scopes": ["mail.send", "user.profile.read"] }),
    );

    app.put("/settings/integrations/email")
        .acting_as(&user)
        .json(sendgrid_form("SG.secret-key-5678"))
        .await
        .assert_redirect();

    http.assert_sent(|request| request.has_header("authorization", "Bearer SG.secret-key-5678"));
    let saved = integrations::get::<mailer::Settings>()
        .await?
        .expect("saved");
    assert_eq!(saved.provider, sendgrid("SG.secret-key-5678"));
    assert_eq!(saved.from_address, "supernova@dvflw.co");
    // Stored encrypted, not as plain JSON.
    let raw = laravel::db::query!("SELECT settings FROM integrations")
        .scalar::<String>()
        .await?
        .unwrap_or_default();
    assert!(!raw.is_empty() && !raw.contains("secret-key"));

    app.get("/settings/integrations")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_see("••••5678")
        .assert_dont_see("SG.secret-key-5678");

    // Saving again with the key left blank keeps it.
    app.put("/settings/integrations/email")
        .acting_as(&user)
        .json(json!({ "provider": "sendgrid", "api_key": "", "from_address": "hello@dvflw.co", "from_name": "Supernova" }))
        .await
        .assert_redirect();
    let saved = integrations::get::<mailer::Settings>()
        .await?
        .expect("saved");
    assert_eq!(saved.provider, sendgrid("SG.secret-key-5678"));
    assert_eq!(saved.from_address, "hello@dvflw.co");

    Ok(())
}

#[laravel::test]
async fn a_key_that_cannot_send_mail_is_refused(app: Application) -> laravel::Result<()> {
    let user = admin().await?;
    let _http = client::fake().with(
        "api.sendgrid.com/v3/scopes",
        json!({ "scopes": ["user.profile.read"] }),
    );

    app.put("/settings/integrations/email")
        .acting_as(&user)
        .json(sendgrid_form("SG.read-only"))
        .await
        .assert_invalid(&["api_key"]);
    assert!(integrations::get::<mailer::Settings>().await?.is_none());

    Ok(())
}

#[laravel::test]
async fn email_uses_the_saved_sendgrid_settings(_app: Application) -> laravel::Result<()> {
    integrations::save(
        &mailer::Settings {
            provider: sendgrid("SG.from-db"),
            from_address: "hello@dvflw.co".into(),
            from_name: "Supernova".into(),
            dkim_selector: None,
        },
        None,
    )
    .await?;
    let http = client::fake().with(
        "api.sendgrid.com/*",
        client::response().status(202).header("x-message-id", "m1"),
    );

    mail::mailer(mailer::MAILER)
        .to("new@example.com")
        .send(app::mail::TeamInvitation {
            team_name: "Acme".into(),
            inviter_name: "Michael".into(),
            role: "member".into(),
            url: "https://supernova.test/invitations/1".into(),
            days: 7,
        })
        .await?;

    http.assert_sent(|request| {
        let body: Value = request.json().expect("JSON body");
        request.has_header("authorization", "Bearer SG.from-db")
            && body["from"]["email"] == "hello@dvflw.co"
            && body["from"]["name"] == "Supernova"
    });

    Ok(())
}

fn s3_form(bucket: &str) -> Value {
    json!({
        "provider": "s3",
        "region": "eu-west-1",
        "bucket": bucket,
        "create": false,
        "access_key_id": "AKIAEXAMPLE",
        "secret_access_key": "s3-secret-9876",
    })
}

#[laravel::test]
async fn a_bucket_can_be_at_any_s3_service(app: Application) -> laravel::Result<()> {
    let user = admin().await?;
    let http = client::fake()
        .with(
            "builds.s3.eu-west-1.amazonaws.com/*",
            client::response().status(204),
        )
        .with("minio.example.com*", client::response().status(200))
        .prevent_stray_requests();

    app.put("/settings/integrations/storage")
        .acting_as(&user)
        .json(s3_form("builds"))
        .await
        .assert_redirect();
    let saved = integrations::get::<Bucket>().await?.expect("saved");
    assert_eq!(saved.place(), "builds.s3.eu-west-1.amazonaws.com");
    app.get("/settings/integrations")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_see("••••9876")
        .assert_dont_see("s3-secret-9876");

    // A blank secret keeps the saved one, but only for the same key.
    let mut form = s3_form("builds");
    form["secret_access_key"] = json!("");
    app.put("/settings/integrations/storage")
        .acting_as(&user)
        .json(form.clone())
        .await
        .assert_redirect();
    form["access_key_id"] = json!("AKIAOTHER");
    app.put("/settings/integrations/storage")
        .acting_as(&user)
        .json(form)
        .await
        .assert_invalid(&["secret_access_key"]);

    app.put("/settings/integrations/storage")
        .acting_as(&user)
        .json(json!({
            "provider": "other",
            "endpoint": "https://minio.example.com:9000/",
            "bucket": "builds",
            "create": false,
            "access_key_id": "minio",
            "secret_access_key": "minio-secret",
        }))
        .await
        .assert_redirect();
    let saved = integrations::get::<Bucket>().await?.expect("saved");
    assert_eq!(saved.place(), "minio.example.com:9000/builds");
    http.assert_sent(|request| {
        request
            .url()
            .starts_with("https://minio.example.com:9000/builds/")
    });

    // Each provider asks for what it needs.
    for (provider, field) in [
        ("r2", "account_id"),
        ("spaces", "region"),
        ("s3", "region"),
        ("other", "endpoint"),
    ] {
        app.put("/settings/integrations/storage")
            .acting_as(&user)
            .json(json!({
                "provider": provider, "bucket": "builds", "create": false,
                "access_key_id": "key", "secret_access_key": "secret",
            }))
            .await
            .assert_invalid(&[field]);
    }

    Ok(())
}

#[laravel::test]
async fn keys_that_cannot_read_or_delete_are_refused(app: Application) -> laravel::Result<()> {
    let user = admin().await?;
    for refused in [Method::GET, Method::DELETE] {
        let _http = client::fake().with(
            "builds.s3.eu-west-1.amazonaws.com/*",
            move |request: &Request| {
                client::response().status(if request.method() == refused {
                    403
                } else {
                    200
                })
            },
        );
        app.put("/settings/integrations/storage")
            .acting_as(&user)
            .json(s3_form("builds"))
            .await
            .assert_invalid(&["secret_access_key"]);
        assert!(integrations::get::<Bucket>().await?.is_none());
    }

    Ok(())
}

#[laravel::test]
async fn the_digitalocean_token_can_make_a_spaces_bucket(app: Application) -> laravel::Result<()> {
    let user = admin().await?;
    let form = json!({
        "provider": "spaces", "region": "mkc1", "bucket": "supernova-builds", "create": true,
    });
    app.put("/settings/integrations/storage")
        .acting_as(&user)
        .json(form.clone())
        .await
        .assert_invalid(&["create"]);

    integrations::save(&app::microvm::Settings::with_token("do-token"), None).await?;
    let http = client::fake()
        .with(
            "api.digitalocean.com/v2/spaces/keys*",
            |request: &Request| {
                if request.method() == Method::DELETE {
                    return client::response().status(204);
                }
                let body: Value = request.json().expect("JSON body");
                let grant = &body["grants"][0];
                let key = match grant["permission"].as_str() {
                    Some("fullaccess") => "SETUPKEY",
                    _ => {
                        assert_eq!(
                            grant,
                            &json!({ "bucket": "supernova-builds", "permission": "readwrite" })
                        );
                        "BUCKETKEY"
                    }
                };
                client::response().status(201).json(json!({
                    "key": { "access_key": key, "secret_key": "made-secret" },
                }))
            },
        )
        .with(
            "supernova-builds.mkc1.digitaloceanspaces.com/*",
            client::response().status(200),
        )
        .prevent_stray_requests();

    app.put("/settings/integrations/storage")
        .acting_as(&user)
        .json(form)
        .await
        .assert_redirect();

    let saved = integrations::get::<Bucket>().await?.expect("saved");
    assert_eq!(saved.access_key_id, "BUCKETKEY");
    assert_eq!(
        saved.place(),
        "supernova-builds.mkc1.digitaloceanspaces.com"
    );
    // The bucket was made with the key to everything, which is gone again.
    http.assert_sent(|request| {
        request.method() == Method::PUT
            && request
                .url()
                .starts_with("https://supernova-builds.mkc1.digitaloceanspaces.com/?")
            && request.url().contains("SETUPKEY")
    });
    http.assert_sent(|request| {
        request.method() == Method::DELETE && request.url().ends_with("/spaces/keys/SETUPKEY")
    });

    Ok(())
}

#[laravel::test]
async fn a_digitalocean_token_missing_scopes_is_refused_by_name(
    app: Application,
) -> laravel::Result<()> {
    let user = admin().await?;
    let form = json!({ "token": "dop_v1_test", "region": "mkc1" });
    let digitalocean = |allowed: bool| {
        client::fake()
            .with("api.digitalocean.com/*", move |request: &Request| {
                let status = match *request.method() {
                    Method::GET => 200,
                    Method::DELETE if allowed => 204,
                    Method::DELETE => 403,
                    // A command needs only the update scope.
                    _ if request.url().ends_with("/exec") => 404,
                    _ if allowed => 400,
                    _ => 403,
                };
                client::response()
                    .status(status)
                    .json(json!({ "features": [] }))
            })
            .prevent_stray_requests()
    };

    let http = digitalocean(false);
    let response = app
        .put("/settings/integrations/digitalocean")
        .acting_as(&user)
        .json(form.clone())
        .await;
    response.assert_invalid(&["token"]);
    response.assert_see("missing microvm:create, microvm:delete.");
    assert!(
        integrations::get::<app::microvm::Settings>()
            .await?
            .is_none()
    );
    // The create it tries has nothing to create.
    http.assert_sent(|request| request.url().ends_with("/microvms") && request.data() == json!({}));

    let _http = digitalocean(true);
    app.put("/settings/integrations/digitalocean")
        .acting_as(&user)
        .json(form)
        .await
        .assert_redirect();
    assert!(
        integrations::get::<app::microvm::Settings>()
            .await?
            .is_some()
    );

    Ok(())
}
