mod support;

use app::integrations::{self, SendGrid};
use app::models::{Integration, Role, User};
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
