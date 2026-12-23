mod support;

use app::integrations::{self, SendGrid};
use app::microvm::Settings;
use app::models::{Integration, Role, User};
use app::r2::Bucket;
use laravel::http::Method;
use laravel::http::client;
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

fn sendgrid_form(key: &str) -> Value {
    json!({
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
    app.put("/settings/integrations/sendgrid")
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

    app.put("/settings/integrations/sendgrid")
        .acting_as(&user)
        .json(sendgrid_form("SG.secret-key-5678"))
        .await
        .assert_redirect();

    http.assert_sent(|request| request.has_header("authorization", "Bearer SG.secret-key-5678"));
    let saved = integrations::get::<SendGrid>().await?.expect("saved");
    assert_eq!(saved.api_key, "SG.secret-key-5678");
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
    app.put("/settings/integrations/sendgrid")
        .acting_as(&user)
        .json(json!({ "api_key": "", "from_address": "hello@dvflw.co", "from_name": "Supernova" }))
        .await
        .assert_redirect();
    let saved = integrations::get::<SendGrid>().await?.expect("saved");
    assert_eq!(saved.api_key, "SG.secret-key-5678");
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

    app.put("/settings/integrations/sendgrid")
        .acting_as(&user)
        .json(sendgrid_form("SG.read-only"))
        .await
        .assert_invalid(&["api_key"]);
    assert!(integrations::get::<SendGrid>().await?.is_none());

    Ok(())
}

#[laravel::test]
async fn email_uses_the_saved_sendgrid_settings(_app: Application) -> laravel::Result<()> {
    integrations::save(
        &SendGrid {
            api_key: "SG.from-db".into(),
            from_address: "hello@dvflw.co".into(),
            from_name: "Supernova".into(),
        },
        None,
    )
    .await?;
    let http = client::fake().with(
        "api.sendgrid.com/*",
        client::response().status(202).header("x-message-id", "m1"),
    );

    mail::mailer("sendgrid")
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

#[laravel::test]
async fn a_digitalocean_token_missing_scopes_is_refused_by_name(
    app: Application,
) -> laravel::Result<()> {
    let user = admin().await?;
    let form = json!({ "token": "dop_v1_test", "region": "mkc1" });
    let digitalocean = |allowed: bool| {
        client::fake()
            .with(
                "api.digitalocean.com/*",
                move |request: &client::Request| {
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
                },
            )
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
    assert!(integrations::get::<Settings>().await?.is_none());
    // The create it tries has nothing to create.
    http.assert_sent(|request| request.url().ends_with("/microvms") && request.data() == json!({}));

    let _http = digitalocean(true);
    app.put("/settings/integrations/digitalocean")
        .acting_as(&user)
        .json(form)
        .await
        .assert_redirect();
    assert!(integrations::get::<Settings>().await?.is_some());

    Ok(())
}

#[laravel::test]
async fn r2_keys_must_write_read_and_delete(app: Application) -> laravel::Result<()> {
    let user = admin().await?;
    let form = json!({
        "account_id": "0123456789abcdef0123456789abcdef",
        "bucket": "supernova-builds",
        "access_key_id": "0123456789abcdef0123456789abcdef",
        "secret_access_key": "secret",
    });

    for (denied, saved) in [
        (Some(Method::PUT), false),
        (Some(Method::GET), false),
        (Some(Method::DELETE), false),
        (None, true),
    ] {
        let _http = client::fake()
            .with(
                "*.r2.cloudflarestorage.com/*",
                move |request: &client::Request| {
                    let refused = denied
                        .as_ref()
                        .is_some_and(|denied| request.method() == *denied);
                    client::response().status(if refused { 403 } else { 200 })
                },
            )
            .prevent_stray_requests();
        let response = app
            .put("/settings/integrations/r2")
            .acting_as(&user)
            .json(form.clone())
            .await;
        if saved {
            response.assert_redirect();
        } else {
            response.assert_invalid(&["secret_access_key"]);
        }
        assert_eq!(integrations::get::<Bucket>().await?.is_some(), saved);
    }

    Ok(())
}
