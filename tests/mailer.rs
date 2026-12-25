mod support;

use app::dns_lookup::Status;
use app::integrations;
use app::mail::TeamInvitation;
use app::mailer::records;
use app::mailer::smtp::{Login, Security, Smtp};
use app::mailer::{self, Provider};
use app::models::{Role, User};
use laravel::http::Method;
use laravel::http::client::{self, Request};
use laravel::mail;
use laravel::model::update;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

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
    let saved = integrations::get::<mailer::Settings>()
        .await?
        .expect("imported from .env");
    assert_eq!(
        saved.provider,
        Provider::SendGrid {
            api_key: "SG.test-key".into()
        }
    );
    assert_eq!(
        app::models::Integration::query().count().await?,
        1,
        "stored as an integration"
    );

    http.assert_sent(|request| {
        let body: Value = request.json().expect("JSON body");

        request.method() == Method::POST
            && request.url() == mailer::sendgrid::ENDPOINT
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
    assert!(
        integrations::get::<mailer::Settings>().await?.is_some(),
        "imported"
    );
    integrations::remove::<mailer::Settings>(None).await?;
    assert!(
        integrations::get::<mailer::Settings>().await?.is_none(),
        "stays removed although .env still has the key"
    );

    Ok(())
}

async fn admin() -> laravel::Result<User> {
    let (team, mut user) = support::member(Role::Owner).await?;
    update!(user {
        is_admin: true,
        current_team_id: Some(team.id),
    })
    .await?;
    Ok(user)
}

async fn use_provider(provider: Provider) -> laravel::Result<()> {
    integrations::save(
        &mailer::Settings {
            provider,
            from_address: "hello@example.com".into(),
            from_name: "Supernova".into(),
            dkim_selector: None,
        },
        None,
    )
    .await
}

/// A mail server on this machine that takes `me` / `secret` and reports every
/// line it's sent.
async fn mail_server() -> (u16, UnboundedReceiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let port = listener.local_addr().expect("an address").port();
    let (lines, received) = unbounded_channel();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read, mut write) = stream.into_split();
            let mut read = BufReader::new(read).lines();
            write.write_all(b"220 test\r\n").await.ok();
            let mut in_message = false;
            while let Ok(Some(line)) = read.next_line().await {
                lines.send(line.clone()).ok();
                let answer = if in_message {
                    if line != "." {
                        continue;
                    }
                    in_message = false;
                    "250 queued"
                } else if line.starts_with("EHLO") {
                    "250-test\r\n250 AUTH PLAIN"
                } else if line.starts_with("AUTH") {
                    // "\0me\0secret"
                    if line == "AUTH PLAIN AG1lAHNlY3JldA==" {
                        "235 welcome"
                    } else {
                        "535 wrong password"
                    }
                } else if line == "DATA" {
                    in_message = true;
                    "354 go on"
                } else {
                    "250 ok"
                };
                write
                    .write_all(format!("{answer}\r\n").as_bytes())
                    .await
                    .ok();
            }
        }
    });
    (port, received)
}

fn smtp_form(port: u16, password: &str) -> Value {
    json!({
        "provider": "smtp",
        "host": "127.0.0.1",
        "port": port,
        "security": "none",
        "username": "me",
        "password": password,
        "from_address": "hello@example.com",
        "from_name": "Supernova",
    })
}

#[laravel::test]
async fn any_smtp_server_can_send_email(app: Application) -> laravel::Result<()> {
    let user = admin().await?;
    let (port, mut received) = mail_server().await;

    app.put("/settings/integrations/email")
        .acting_as(&user)
        .json(smtp_form(port, "wrong"))
        .await
        .assert_invalid(&["host"]);
    assert!(integrations::get::<mailer::Settings>().await?.is_none());

    app.put("/settings/integrations/email")
        .acting_as(&user)
        .json(smtp_form(port, "secret"))
        .await
        .assert_redirect();
    app.get("/settings/integrations")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_see("127.0.0.1")
        .assert_dont_see("secret");

    while received.try_recv().is_ok() {}
    mail::mailer(mailer::MAILER)
        .to("new@example.com")
        .send(invitation())
        .await?;
    let mut lines = Vec::new();
    while let Ok(line) = received.try_recv() {
        lines.push(line);
    }
    let sent = lines.join("\n");
    for expected in [
        "MAIL FROM:<hello@example.com>",
        "RCPT TO:<new@example.com>",
        "From: Supernova <hello@example.com>",
        "Subject: Michael invited you to Acme on Supernova",
        "Content-Type: text/plain",
        "Content-Type: text/html",
    ] {
        assert!(sent.contains(expected), "no {expected:?} in:\n{sent}");
    }

    Ok(())
}

#[laravel::test]
async fn a_saved_password_only_goes_to_its_own_server(app: Application) -> laravel::Result<()> {
    let user = admin().await?;
    let (port, _received) = mail_server().await;
    let (other, mut stolen) = mail_server().await;
    app.put("/settings/integrations/email")
        .acting_as(&user)
        .json(smtp_form(port, "secret"))
        .await
        .assert_redirect();

    // Blank keeps the password for the same server.
    app.put("/settings/integrations/email")
        .acting_as(&user)
        .json(smtp_form(port, ""))
        .await
        .assert_redirect();
    app.put("/settings/integrations/email")
        .acting_as(&user)
        .json(smtp_form(other, ""))
        .await
        .assert_invalid(&["password"]);
    assert!(stolen.try_recv().is_err(), "the other server heard nothing");

    Ok(())
}

#[laravel::test]
async fn starttls_never_falls_back_to_plain_text(_app: Application) -> laravel::Result<()> {
    // This server doesn't offer STARTTLS.
    let (port, mut received) = mail_server().await;
    use_provider(Provider::Smtp(Smtp {
        host: "127.0.0.1".into(),
        port,
        security: Security::StartTls,
        login: Some(Login {
            username: "me".into(),
            password: "secret".into(),
        }),
    }))
    .await?;

    let sent = mail::mailer(mailer::MAILER)
        .to("new@example.com")
        .send(invitation())
        .await;
    assert!(sent.is_err());
    while let Ok(line) = received.try_recv() {
        assert!(!line.starts_with("AUTH"), "signed in without encryption");
    }

    Ok(())
}

#[laravel::test]
async fn resend_can_send_email(app: Application) -> laravel::Result<()> {
    let user = admin().await?;
    let http = client::fake()
        // How Resend answers a key that can only send.
        .with(
            "api.resend.com/domains*",
            client::response()
                .status(401)
                .json(json!({ "statusCode": 401, "name": "restricted_api_key", "message": "This API key is restricted to only send emails" })),
        )
        .with("api.resend.com/emails", json!({ "id": "re_email" }))
        .prevent_stray_requests();

    app.put("/settings/integrations/email")
        .acting_as(&user)
        .json(json!({
            "provider": "resend",
            "api_key": "re_secret_1234",
            "from_address": "hello@example.com",
            "from_name": "Supernova",
        }))
        .await
        .assert_redirect();
    app.get("/settings/integrations")
        .acting_as(&user)
        .await
        .assert_see("••••1234")
        .assert_dont_see("re_secret_1234");

    mail::mailer(mailer::MAILER)
        .to("new@example.com")
        .send(invitation())
        .await?;
    http.assert_sent(|request| {
        request.url() == mailer::resend::ENDPOINT
            && request.has_header("authorization", "Bearer re_secret_1234")
            && request.json::<Value>().is_ok_and(|body| {
                body["to"][0] == "new@example.com"
                    && body["from"]
                        .as_str()
                        .is_some_and(|from| from.contains("hello@example.com"))
                    && body["html"].is_string()
                    && body["text"].is_string()
            })
    });

    // A Resend key isn't kept for SendGrid.
    app.put("/settings/integrations/email")
        .acting_as(&user)
        .json(json!({
            "provider": "sendgrid",
            "api_key": "",
            "from_address": "hello@example.com",
            "from_name": "Supernova",
        }))
        .await
        .assert_invalid(&["api_key"]);

    Ok(())
}

#[laravel::test]
async fn a_key_resend_does_not_know_is_refused(app: Application) -> laravel::Result<()> {
    let user = admin().await?;
    let _http = client::fake().with(
        "api.resend.com/*",
        client::response()
            .status(400)
            .json(json!({ "name": "validation_error", "message": "API key is invalid" })),
    );

    app.put("/settings/integrations/email")
        .acting_as(&user)
        .json(json!({
            "provider": "resend",
            "api_key": "re_wrong",
            "from_address": "hello@example.com",
            "from_name": "Supernova",
        }))
        .await
        .assert_invalid(&["api_key"]);
    assert!(integrations::get::<mailer::Settings>().await?.is_none());

    Ok(())
}

/// Answers DNS lookups from `(name, record)` pairs, as Cloudflare's resolver
/// does.
fn dns(records: &'static [(&'static str, &'static str)]) -> client::HttpFake {
    client::fake()
        .with("cloudflare-dns.com/*", move |request: &Request| {
            let url = request.url().to_string();
            let answer: Vec<Value> = records
                .iter()
                .filter(|(name, _)| url.contains(&format!("name={name}&")))
                .map(|(name, data)| json!({ "name": name, "type": 16, "data": data }))
                .collect();
            json!({ "Status": 0, "Answer": answer })
        })
        .prevent_stray_requests()
}

fn settings(provider: Provider) -> mailer::Settings {
    mailer::Settings {
        provider,
        from_address: "hello@mail.example.com".into(),
        from_name: "Supernova".into(),
        dkim_selector: None,
    }
}

fn smtp_provider() -> Provider {
    Provider::Smtp(Smtp {
        host: "smtp.example.com".into(),
        port: 2525,
        security: Security::StartTls,
        login: None,
    })
}

async fn statuses(settings: &mailer::Settings) -> Vec<Status> {
    let domain = records::domain(settings).expect("a domain");
    records::check(settings, &domain)
        .await
        .iter()
        .map(|check| check.status)
        .collect()
}

#[laravel::test]
async fn a_domain_with_every_record_passes(_app: Application) {
    let _dns = dns(&[
        ("mail.example.com", "\"v=spf1 include:mail.test ~all\""),
        // The parent's key and policy cover the subdomain.
        ("k1._domainkey.example.com", "\"v=DKIM1; p=MII\" \"abc\""),
        ("_dmarc.example.com", "\"v=DMARC1; p=none; sp=reject\""),
    ]);
    let settings = settings(smtp_provider());
    let checks = records::check(&settings, "mail.example.com").await;
    assert!(checks.iter().all(|c| c.status == Status::Ok), "{checks:#?}");
    assert_eq!(checks[1].found.as_deref(), Some("v=DKIM1; p=MIIabc"));
    assert!(checks[2].detail.contains("refused"), "uses sp=");
}

#[laravel::test]
async fn missing_and_broken_records_are_named(_app: Application) {
    {
        let _dns = dns(&[]);
        use Status::{Missing, Warning};
        assert_eq!(
            statuses(&settings(smtp_provider())).await,
            [Missing, Warning, Missing]
        );
        let key = || "key".to_string();
        assert_eq!(
            statuses(&settings(Provider::Resend { api_key: key() })).await,
            [Missing, Missing, Missing]
        );
        assert_eq!(
            statuses(&settings(Provider::SendGrid { api_key: key() })).await,
            [Missing, Missing, Missing]
        );
    }

    let _dns = dns(&[
        ("mail.example.com", "\"v=spf1 a ~all\""),
        ("mail.example.com", "\"v=spf1 mx ~all\""),
        ("mine._domainkey.mail.example.com", "\"v=DKIM1; p=\""),
        ("_dmarc.mail.example.com", "\"v=DMARC1\""),
    ]);
    let settings = mailer::Settings {
        dkim_selector: Some("mine".into()),
        ..settings(smtp_provider())
    };
    assert_eq!(statuses(&settings).await, [Status::Warning; 3]);
}

#[laravel::test]
async fn sendgrid_and_resend_records_are_found_where_they_put_them(_app: Application) {
    let _dns = dns(&[
        ("s1._domainkey.mail.example.com", "\"k=rsa; p=MII\""),
        (
            "send.mail.example.com",
            "\"v=spf1 include:amazonses.com ~all\"",
        ),
        ("resend._domainkey.mail.example.com", "\"p=MII\""),
        ("_dmarc.mail.example.com", "\"v=DMARC1; p=quarantine\""),
    ]);
    for provider in [
        Provider::SendGrid {
            api_key: "key".into(),
        },
        Provider::Resend {
            api_key: "key".into(),
        },
    ] {
        assert_eq!(statuses(&settings(provider)).await, [Status::Ok; 3]);
    }
}

#[laravel::test]
async fn an_unreachable_resolver_is_not_a_missing_record(_app: Application) {
    let _http = client::fake()
        .with("cloudflare-dns.com/*", client::failed_connection())
        .with("dns.google/*", 503);
    assert_eq!(
        statuses(&settings(smtp_provider())).await,
        [Status::Unknown; 3]
    );
}
