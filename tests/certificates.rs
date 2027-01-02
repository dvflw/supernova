mod support;

use app::certificates::{self, Certificate};
use app::mail::{AlertOpened, AlertResolved};
use app::models::{Project, Role, Site};
use laravel::db::{self, col};
use laravel::mail;
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;

const NOW: &str = "2026-12-16T12:00:00Z";

async fn site() -> laravel::Result<Site> {
    let (team, _) = support::member(Role::Owner).await?;
    let project = create!(Project::factory() { team_id: team.id }).await?;
    create!(Site::factory() {
        project_id: project.id,
        name: "Shop",
        domain: "www.example.com",
    })
    .await
}

fn certificate(starts_at: &str, expires_at: &str) -> laravel::Result<Certificate> {
    Ok(Certificate {
        starts_at: starts_at.parse::<Timestamp>()?,
        expires_at: expires_at.parse::<Timestamp>()?,
        issuer: Some("Let's Encrypt".into()),
        problem: None,
    })
}

async fn open() -> laravel::Result<Vec<String>> {
    db::table("alerts")
        .filter(col("resolved_at").is_null())
        .pluck("title")
        .await
}

#[laravel::test]
async fn reminders_follow_each_other_and_a_renewal_closes_the_last(
    app: Application,
) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let mail = mail::fake();
    let site = site().await?;
    let sites = [site.clone()];

    let old = certificate("2026-10-01T00:00:00Z", "2026-12-31T00:00:00Z")?;
    certificates::record(&site, &old).await?;
    certificates::alert(&sites).await?;
    // 14 and a half days is still fine.
    assert!(open().await?.is_empty());
    assert_eq!(
        certificates::status(&site)
            .await?
            .expect("status")
            .days_left,
        14
    );

    app.travel(1.days());
    certificates::alert(&sites).await?;
    certificates::alert(&sites).await?;
    assert_eq!(open().await?, ["Shop: certificate expires on 2026-12-31"]);
    mail.assert_queued_times::<AlertOpened>(1);

    // The five-minute check leaves it alone.
    app::alerts::check_all().await?;
    assert_eq!(open().await?.len(), 1);

    app.travel(7.days());
    certificates::alert(&sites).await?;
    assert_eq!(open().await?, ["Shop: certificate expires on 2026-12-31"]);
    mail.assert_queued_times::<AlertOpened>(2);

    app.travel(6.days());
    certificates::alert(&sites).await?;
    assert_eq!(open().await?, ["Shop: certificate expires on 2026-12-31"]);
    mail.assert_queued_times::<AlertOpened>(3);

    app.travel(1.days());
    certificates::alert(&sites).await?;
    certificates::alert(&sites).await?;
    assert_eq!(open().await?, ["Shop: certificate expired on 2026-12-31"]);
    mail.assert_queued_times::<AlertOpened>(4);
    // A newer reminder isn't good news.
    mail.assert_queued_times::<AlertResolved>(0);

    let new = certificate("2026-12-30T00:00:00Z", "2027-03-30T00:00:00Z")?;
    certificates::record(&site, &new).await?;
    certificates::alert(&sites).await?;
    assert!(open().await?.is_empty());
    mail.assert_queued_times::<AlertResolved>(1);
    Ok(())
}

#[laravel::test]
async fn short_lived_certificates_only_warn_on_their_last_day(
    app: Application,
) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let _mail = mail::fake();
    let site = site().await?;
    let sites = [site.clone()];
    let week = certificate("2026-12-14T00:00:00Z", "2026-12-20T16:00:00Z")?;
    certificates::record(&site, &week).await?;
    certificates::alert(&sites).await?;
    assert!(open().await?.is_empty());

    app.travel(4.days());
    certificates::alert(&sites).await?;
    assert_eq!(open().await?.len(), 1);
    Ok(())
}

#[laravel::test]
async fn a_site_that_isnt_watched_any_more_closes_quietly(app: Application) -> laravel::Result<()> {
    app.travel_to(NOW.parse::<Timestamp>()?);
    let mail = mail::fake();
    let mut site = site().await?;
    let old = certificate("2026-10-01T00:00:00Z", "2026-12-18T00:00:00Z")?;
    certificates::record(&site, &old).await?;
    certificates::alert(&[site.clone()]).await?;
    assert_eq!(open().await?.len(), 1);

    certificates::alert(&[]).await?;
    assert!(open().await?.is_empty());
    mail.assert_queued_times::<AlertResolved>(0);

    // The old domain's certificate isn't shown as the new domain's.
    site.domain = Some("shop.example.com".into());
    assert_eq!(certificates::status(&site).await?, None);
    Ok(())
}

/// Serves one handshake with a self-signed certificate for www.example.com
/// that's valid between the two years, and returns where.
async fn server(from: i32, until: i32) -> std::io::Result<String> {
    let mut params = rcgen::CertificateParams::new(vec!["www.example.com".to_string()])
        .map_err(std::io::Error::other)?;
    params.not_before = rcgen::date_time_ymd(from, 1, 1);
    params.not_after = rcgen::date_time_ymd(until, 1, 1);
    params
        .distinguished_name
        .push(rcgen::DnType::OrganizationName, "Testing Ltd");
    let key = rcgen::KeyPair::generate().map_err(std::io::Error::other)?;
    let certificate = params.self_signed(&key).map_err(std::io::Error::other)?;
    #[expect(deprecated, reason = "a test server")]
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(std::io::Error::other)?
        .with_no_client_auth()
        .with_single_cert(
            vec![certificate.der().clone()],
            rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into()),
        )
        .map_err(std::io::Error::other)?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?.to_string();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await?;
        tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config))
            .accept(stream)
            .await
            .map(|_| ())
    });
    Ok(address)
}

#[laravel::test]
async fn a_certificate_browsers_refuse_is_still_read(_app: Application) -> laravel::Result<()> {
    let address = server(2020, 2021).await?;
    let read = certificates::read("www.example.com", &address)
        .await
        .map_err(laravel::Error::msg)?;
    assert_eq!(read.starts_at, "2020-01-01T00:00:00Z".parse()?);
    assert_eq!(read.expires_at, "2021-01-01T00:00:00Z".parse()?);
    assert_eq!(read.issuer.as_deref(), Some("Testing Ltd"));
    assert!(read.problem.is_some());

    let address = server(2020, 2120).await?;
    let read = certificates::read("www.example.com", &address)
        .await
        .map_err(laravel::Error::msg)?;
    assert_eq!(
        read.problem.as_deref(),
        Some("Browsers don't trust who issued it.")
    );

    // Nobody there.
    assert!(
        certificates::read("www.example.com", "127.0.0.1:1")
            .await
            .is_err()
    );
    Ok(())
}
