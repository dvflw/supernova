mod support;

use std::sync::Arc;

use app::cloud::Check;
use app::integrations;
use app::machines::local::{BuildHost, FakeBuilds};
use app::machines::{self, Choice};
use app::mailer::{self, Provider};
use app::models::{CloudAccount, Role, Team, User};
use app::setup::{self, Kind, Preset, Setup, Status};
use laravel::http::client;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::json;

/// A new server's first account, halfway through setup.
async fn new_admin() -> laravel::Result<(Team, User)> {
    let (team, mut user) = support::member(Role::Owner).await?;
    update!(user {
        is_admin: true,
        current_team_id: Some(team.id),
    })
    .await?;
    setup::begin(&user).await?;
    Ok((team, user))
}

async fn state() -> laravel::Result<Setup> {
    Ok(integrations::get::<Setup>().await?.expect("setup began"))
}

fn statuses(setup: &Setup) -> Vec<(Kind, Status)> {
    setup
        .parts
        .iter()
        .map(|part| (part.kind, part.status))
        .collect()
}

#[laravel::test]
async fn the_first_account_goes_through_setup(app: Application) -> laravel::Result<()> {
    app.post("/register")
        .form([
            ("name", "Michael Example"),
            ("email", "michael@example.com"),
            ("password", "a-long-password"),
            ("password_confirmation", "a-long-password"),
        ])
        .await
        .assert_redirect_to("/");
    let user = User::first_where(User::email.eq("michael@example.com"))
        .await?
        .expect("user was created");
    let team = Team::find_or_fail(user.current_team_id.expect("current team")).await?;

    app.get("/")
        .acting_as(&user)
        .await
        .assert_redirect_to("/setup");
    app.get("/setup")
        .acting_as(&user)
        .await
        .assert_inertia()
        .component("setup/Index")
        .equals("setup.preset", json!(null))
        .equals("machine.choice", json!(null));

    // Skipping it is final.
    app.post("/setup/finish")
        .acting_as(&user)
        .await
        .assert_redirect_to(format!("/teams/{}/github", team.slug));
    app.get("/setup")
        .acting_as(&user)
        .await
        .assert_redirect_to("/");
    app.get("/")
        .acting_as(&user)
        .await
        .assert_redirect_to(format!("/teams/{}/projects", team.slug));
    Ok(())
}

#[laravel::test]
async fn servers_from_before_setup_skip_it(app: Application) -> laravel::Result<()> {
    let (team, mut user) = support::member(Role::Owner).await?;
    update!(user {
        is_admin: true,
        current_team_id: Some(team.id),
    })
    .await?;

    app.get("/")
        .acting_as(&user)
        .await
        .assert_redirect_to(format!("/teams/{}/projects", team.slug));
    app.get("/setup")
        .acting_as(&user)
        .await
        .assert_redirect_to("/");
    // Nothing to launch either.
    app.post("/setup/launch").acting_as(&user).await;
    assert!(integrations::get::<Setup>().await?.is_none());
    Ok(())
}

#[laravel::test]
async fn only_the_admin_sets_the_server_up(app: Application) -> laravel::Result<()> {
    let (team, _) = new_admin().await?;
    let mut other = User::factory().create().await?;
    support::join(&team, &other, Role::Owner).await?;
    update!(other {
        current_team_id: Some(team.id)
    })
    .await?;

    app.get("/")
        .acting_as(&other)
        .await
        .assert_redirect_to(format!("/teams/{}/projects", team.slug));
    app.get("/setup").acting_as(&other).await.assert_forbidden();
    for path in ["/setup", "/setup/launch", "/setup/finish"] {
        app.post(path)
            .acting_as(&other)
            .json(json!({ "preset": "custom" }))
            .await
            .assert_forbidden();
    }
    assert_eq!(state().await?, Setup::default());
    Ok(())
}

#[laravel::test]
async fn a_server_on_its_own_downloads_the_build_tools(app: Application) -> laravel::Result<()> {
    let (_, user) = new_admin().await?;
    let builds = Arc::new(FakeBuilds::default());
    app.swap_as(Arc::clone(&builds) as Arc<dyn BuildHost>);

    app.post("/setup")
        .acting_as(&user)
        .json(json!({ "preset": "server" }))
        .await
        .assert_redirect_to("/setup?step=connect");
    // Building here comes with this starting point.
    assert_eq!(machines::current().await?, Some(Choice::Local));

    app.post("/setup/launch")
        .acting_as(&user)
        .await
        .assert_redirect_to("/setup?step=launch");
    let setup = state().await?;
    assert_eq!(
        statuses(&setup),
        [(Kind::Worker, Status::Done), (Kind::Builds, Status::Done)]
    );
    assert_eq!(*builds.calls.lock().unwrap(), ["prepare"]);

    // Another launch doesn't repeat what worked.
    app.post("/setup/launch").acting_as(&user).await;
    assert_eq!(*builds.calls.lock().unwrap(), ["prepare"]);
    Ok(())
}

#[laravel::test]
async fn going_back_to_a_cloud_moves_builds_off_the_server(
    app: Application,
) -> laravel::Result<()> {
    let (_, user) = new_admin().await?;
    for preset in ["server", "cloud"] {
        app.post("/setup")
            .acting_as(&user)
            .json(json!({ "preset": preset }))
            .await
            .assert_redirect_to("/setup?step=connect");
    }
    assert_eq!(state().await?.preset, Some(Preset::Cloud));
    assert_eq!(machines::current().await?, Some(Choice::MicroVm));
    Ok(())
}

#[laravel::test]
async fn a_failed_part_says_why_and_can_be_tried_again(app: Application) -> laravel::Result<()> {
    let (_, user) = new_admin().await?;
    setup::choose(Preset::Custom, &user).await?.unwrap();
    let email = |key: &str| mailer::Settings {
        provider: Provider::SendGrid {
            api_key: key.into(),
        },
        from_address: "hello@example.com".into(),
        from_name: "Supernova".into(),
        dkim_selector: None,
    };
    integrations::save(&email("SG.good"), None).await?;
    let _http = client::fake().with(
        "api.sendgrid.com/*",
        client::response().json(json!({ "scopes": ["mail.send"] })),
    );

    app.post("/setup/launch").acting_as(&user).await;
    let setup = state().await?;
    assert_eq!(
        statuses(&setup),
        [
            (Kind::Worker, Status::Done),
            (Kind::Builds, Status::Failed),
            (Kind::Bucket, Status::Failed),
            (Kind::Email, Status::Done),
        ]
    );
    let why = setup.parts[1].error.as_deref().unwrap_or_default();
    assert!(why.contains("connect a build machine"), "{why}");

    // Fixed, then tried again.
    let builds = Arc::new(FakeBuilds::default());
    app.swap_as(Arc::clone(&builds) as Arc<dyn BuildHost>);
    integrations::save(&Choice::Local, None).await?;
    app.post("/setup/launch").acting_as(&user).await;
    let setup = state().await?;
    assert!(
        setup.parts.iter().all(|part| part.status == Status::Done),
        "{:?}",
        setup.parts
    );
    Ok(())
}

#[laravel::test]
async fn an_older_launch_leaves_a_newer_one_alone(_app: Application) -> laravel::Result<()> {
    let (_, _user) = new_admin().await?;
    let mut newer = state().await?;
    newer.launch = Some(2);
    integrations::save(&newer, None).await?;
    setup::run(1).await?;
    assert_eq!(state().await?, newer);
    Ok(())
}

#[laravel::test]
async fn setup_goes_on_without_the_team_it_began_with(app: Application) -> laravel::Result<()> {
    let (team, user) = new_admin().await?;
    team.delete().await?;
    let user = User::find_or_fail(user.id).await?;

    app.get("/setup")
        .acting_as(&user)
        .await
        .assert_redirect_to("/");
    app.get("/")
        .acting_as(&user)
        .await
        .assert_redirect_to("/teams/create");

    app.post("/teams")
        .acting_as(&user)
        .form([("name", "Second try")])
        .await;
    let user = User::find_or_fail(user.id).await?;
    app.get("/")
        .acting_as(&user)
        .await
        .assert_redirect_to("/setup");
    app.get("/setup")
        .acting_as(&user)
        .await
        .assert_inertia()
        .component("setup/Index");
    Ok(())
}

#[laravel::test]
async fn setup_names_what_a_connected_token_is_missing(app: Application) -> laravel::Result<()> {
    let (team, user) = new_admin().await?;
    let check = |permission: &str, optional: bool| Check {
        permission: permission.into(),
        used_for: "testing".into(),
        ok: false,
        detail: None,
        optional,
        unsure: false,
    };
    let checks = laravel::db::Json(vec![
        check("Cache Purge: Purge", false),
        check("Bot Management: Edit", true),
    ]);
    let account = create!(CloudAccount::factory() { checks }).await?;
    account.teams().attach(&team).await?;

    app.get("/setup")
        .acting_as(&user)
        .await
        .assert_inertia()
        .has_count("missing.cloudflare", 1)
        .equals("missing.cloudflare.0.permission", "Cache Purge: Purge")
        .etc();

    Ok(())
}
