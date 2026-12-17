mod support;

use app::models::{Membership, Role, Team, User};
use laravel::auth::ResetPasswordEmail;
use laravel::mail;
use laravel::model::create;
use laravel::testing::prelude::*;

#[laravel::test]
async fn guests_are_sent_to_log_in(app: Application) {
    app.get("/").await.assert_redirect_to("/login");
}

#[laravel::test]
async fn the_first_account_registers_and_owns_a_team(app: Application) -> laravel::Result<()> {
    app.get("/login")
        .await
        .assert_inertia()
        .component("auth/Login")
        .equals("canRegister", true);

    app.post("/register")
        .form([
            ("name", "Michael Example"),
            ("email", "Michael@Example.com"),
            ("password", "a-long-password"),
            ("password_confirmation", "a-long-password"),
        ])
        .await
        .assert_redirect_to("/");

    let user = User::first_where(User::email.eq("michael@example.com"))
        .await?
        .expect("user was created");
    let team = Team::find_or_fail(user.current_team_id.expect("current team")).await?;

    assert_eq!(team.name, "Michael's team");
    assert_eq!(
        Membership::role_of(user.id, team.id).await?,
        Some(Role::Owner)
    );

    Ok(())
}

#[laravel::test]
async fn registration_closes_after_the_first_account(app: Application) -> laravel::Result<()> {
    User::factory().create().await?;

    app.get("/register").await.assert_redirect_to("/login");

    app.post("/register")
        .form([
            ("name", "Intruder"),
            ("email", "intruder@example.com"),
            ("password", "a-long-password"),
            ("password_confirmation", "a-long-password"),
        ])
        .await
        .assert_forbidden();

    app.assert_database_missing("users", json!({ "email": "intruder@example.com" }))
        .await;

    Ok(())
}

#[laravel::test]
async fn users_log_in_and_land_on_their_team(app: Application) -> laravel::Result<()> {
    let (team, user) = support::member(Role::Member).await?;

    app.post("/login")
        .form([("email", user.email.as_str()), ("password", "password")])
        .await
        .assert_redirect_to("/")
        .assert_authenticated_as(&user);

    app.get("/")
        .acting_as(&user)
        .await
        .assert_redirect_to(format!("/teams/{}/projects", team.slug));

    Ok(())
}

#[laravel::test]
async fn wrong_passwords_are_rejected_and_throttled(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    for _ in 0..5 {
        app.post("/login")
            .form([("email", user.email.as_str()), ("password", "nope")])
            .await
            .assert_invalid(&["email"])
            .assert_guest();
    }

    app.post("/login")
        .form([("email", user.email.as_str()), ("password", "password")])
        .await
        .assert_guest();

    Ok(())
}

#[laravel::test]
async fn users_without_a_team_are_asked_to_create_one(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.get("/")
        .acting_as(&user)
        .await
        .assert_redirect_to("/teams/create");

    app.post("/teams")
        .acting_as(&user)
        .form([("name", "Create")])
        .await
        .assert_redirect_to("/teams/create-team/projects");

    Ok(())
}

#[laravel::test]
async fn users_can_reset_their_password(app: Application) -> laravel::Result<()> {
    let mail = mail::fake();
    let user = create!(User::factory() { email: "reset@example.com" }).await?;

    app.post("/forgot-password")
        .form([("email", "reset@example.com")])
        .await
        .assert_redirect();

    let emails = mail.queued::<ResetPasswordEmail>();
    let token = emails[0].mailable().token.clone();

    app.post("/reset-password")
        .form([
            ("token", token.as_str()),
            ("email", "reset@example.com"),
            ("password", "a-new-password"),
            ("password_confirmation", "a-new-password"),
        ])
        .await
        .assert_redirect_to("/login");

    app.post("/login")
        .form([
            ("email", user.email.as_str()),
            ("password", "a-new-password"),
        ])
        .await
        .assert_authenticated_as(&user);

    Ok(())
}

#[laravel::test]
async fn reset_emails_to_one_address_are_limited(app: Application) -> laravel::Result<()> {
    let mail = mail::fake();
    create!(User::factory() { email: "flood@example.com" }).await?;
    let limit = app::http::handlers::passwords::RESETS_PER_EMAIL as usize;

    for _ in 0..limit {
        app.post("/forgot-password")
            .form([("email", "flood@example.com")])
            .await
            .assert_redirect();
    }
    app.post("/forgot-password")
        .form([("email", "flood@example.com")])
        .await
        .assert_invalid(&["email"]);
    // The framework itself sends one link a minute per account at most.
    assert_eq!(mail.queued::<ResetPasswordEmail>().len(), 1);

    // An address with no account is limited the same way.
    for _ in 0..limit {
        app.post("/forgot-password")
            .form([("email", "nobody@example.com")])
            .await
            .assert_redirect();
    }
    app.post("/forgot-password")
        .form([("email", "nobody@example.com")])
        .await
        .assert_invalid(&["email"]);

    Ok(())
}

#[laravel::test]
async fn a_blocked_ip_doesnt_use_up_an_addresss_resets(app: Application) -> laravel::Result<()> {
    let _mail = mail::fake();
    let per_ip = app::http::handlers::passwords::RESETS_PER_IP as usize;
    for n in 0..per_ip {
        app.post("/forgot-password")
            .form([("email", format!("someone{n}@example.com").as_str())])
            .await
            .assert_redirect();
    }
    // This IP is blocked now; its tries mustn't count against the victim.
    for _ in 0..5 {
        app.post("/forgot-password")
            .form([("email", "victim@example.com")])
            .await
            .assert_invalid(&["email"]);
    }
    // The address still has its whole allowance for other IPs.
    let limit =
        laravel::rate_limit::Limit::per_hour(app::http::handlers::passwords::RESETS_PER_EMAIL);
    for _ in 0..app::http::handlers::passwords::RESETS_PER_EMAIL {
        assert!(
            laravel::rate_limit::attempt("password-reset:victim@example.com", limit)
                .await?
                .is_ok()
        );
    }

    Ok(())
}
