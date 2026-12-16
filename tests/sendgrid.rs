use app::mail::TeamInvitation;
use laravel::http::Method;
use laravel::http::client;
use laravel::mail;
use laravel::testing::prelude::*;
use serde_json::Value;

fn app_with_sendgrid() -> Application {
    app::testing::configure()
        .with_envs([
            ("MAIL_MAILER", "sendgrid"),
            ("SENDGRID_API_KEY", "SG.test-key"),
            ("MAIL_FROM_ADDRESS", "supernova@dvflw.co"),
        ])
        .create()
}

fn invitation() -> TeamInvitation {
    TeamInvitation {
        team_name: "Acme".into(),
        inviter_name: "Michael".into(),
        role: "member".into(),
        url: "https://supernova.test/invitations/1".into(),
        days: 7,
    }
}

#[laravel::test(app = app_with_sendgrid)]
async fn invitations_go_out_through_sendgrid(_app: Application) -> laravel::Result<()> {
    let http = client::fake().with(
        "api.sendgrid.com/*",
        client::response()
            .status(202)
            .header("x-message-id", "abc123"),
    );

    mail::to("new@example.com").send(invitation()).await?;

    // The .env settings moved into the database on first use.
    let saved = app::integrations::get::<app::integrations::SendGrid>()
        .await?
        .expect("imported from .env");
    assert_eq!(saved.api_key, "SG.test-key");
    assert_eq!(
        app::models::Integration::query().count().await?,
        1,
        "stored as an integration"
    );

    http.assert_sent(|request| {
        let body: Value = request.json().expect("JSON body");

        request.method() == Method::POST
            && request.url() == app::sendgrid::ENDPOINT
            && request.has_header("authorization", "Bearer SG.test-key")
            && body["personalizations"][0]["to"][0]["email"] == "new@example.com"
            && body["from"]["email"] == "supernova@dvflw.co"
            && body["subject"] == "Michael invited you to Acme on Supernova"
            && body["content"][0]["type"] == "text/plain"
            && body["content"][1]["type"] == "text/html"
            && body["content"][1]["value"]
                .as_str()
                .is_some_and(|html| html.contains("https://supernova.test/invitations/1"))
    });

    Ok(())
}

#[laravel::test(app = app_with_sendgrid)]
async fn a_rejected_email_is_an_error(_app: Application) {
    let _http = client::fake().with("api.sendgrid.com/*", client::response().status(403));

    assert!(
        mail::to("new@example.com")
            .send(invitation())
            .await
            .is_err()
    );
}

#[laravel::test(app = app_with_sendgrid)]
async fn a_removed_integration_is_not_imported_again(_app: Application) -> laravel::Result<()> {
    use app::integrations::{self, SendGrid};

    assert!(integrations::get::<SendGrid>().await?.is_some(), "imported");
    integrations::remove::<SendGrid>(None).await?;
    assert!(
        integrations::get::<SendGrid>().await?.is_none(),
        "stays removed although .env still has the key"
    );

    Ok(())
}
