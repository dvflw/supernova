mod support;

use app::models::{Role, User};
use app::two_factor;
use laravel::model::update;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use serde_json::json;

/// A team member with two-factor authentication already on.
async fn user_with_two_factor() -> laravel::Result<(User, String, Vec<String>)> {
    let (team, mut user) = support::member(Role::Owner).await?;
    let secret = two_factor::new_secret();
    let codes = two_factor::new_recovery_codes();
    let now: Timestamp = laravel::now().into();

    update!(user {
        current_team_id: team.id,
        two_factor_secret: secret.clone(),
        two_factor_recovery_codes: codes.clone(),
        two_factor_confirmed_at: now,
    })
    .await?;

    Ok((user, secret, codes))
}

fn current_code(secret: &str, email: &str) -> laravel::Result<String> {
    Ok(two_factor::totp(secret, email)?
        .generate_current()
        .to_string())
}

#[laravel::test]
async fn users_turn_on_two_factor_with_a_code_from_their_app(
    app: Application,
) -> laravel::Result<()> {
    let (team, mut user) = support::member(Role::Member).await?;
    update!(user {
        current_team_id: team.id
    })
    .await?;

    app.post("/settings/two-factor")
        .acting_as(&user)
        .form([("password", "wrong")])
        .await
        .assert_invalid(&["password"]);

    app.post("/settings/two-factor")
        .acting_as(&user)
        .form([("password", "password")])
        .await
        .assert_redirect();

    let user = User::find_or_fail(user.id).await?;
    let secret = user
        .two_factor_secret
        .as_deref()
        .expect("secret stored")
        .to_owned();
    assert!(!user.has_two_factor(), "not on until a code is confirmed");

    app.get("/settings/security")
        .acting_as(&user)
        .await
        .assert_inertia()
        .component("settings/Security")
        .equals("twoFactor.enabled", false)
        .equals("twoFactor.setup.secret", secret.as_str());

    app.post("/settings/two-factor/confirm")
        .acting_as(&user)
        .form([("code", "000000")])
        .await
        .assert_invalid(&["code"]);

    let code = current_code(&secret, &user.email)?;
    app.post("/settings/two-factor/confirm")
        .acting_as(&user)
        .form([("code", code.as_str())])
        .await
        .assert_redirect();

    let user = User::find_or_fail(user.id).await?;
    assert!(user.has_two_factor());
    assert_eq!(
        user.two_factor_recovery_codes.as_deref().map(Vec::len),
        Some(two_factor::RECOVERY_CODES)
    );

    Ok(())
}

#[laravel::test]
async fn login_asks_for_a_code_and_refuses_a_reused_one(app: Application) -> laravel::Result<()> {
    let (user, secret, _) = user_with_two_factor().await?;
    let code = current_code(&secret, &user.email)?;

    let login = app
        .post("/login")
        .form([("email", user.email.as_str()), ("password", "password")])
        .await;
    login
        .assert_redirect_to("/two-factor-challenge")
        .assert_guest();

    app.post("/two-factor-challenge")
        .with_cookies_from(&login)
        .form([("code", "000000")])
        .await
        .assert_invalid(&["code"])
        .assert_guest();

    app.post("/two-factor-challenge")
        .with_cookies_from(&login)
        .form([("code", code.as_str())])
        .await
        .assert_redirect_to("/")
        .assert_authenticated_as(&user);

    // Someone who saw that code can't use it again, even with the password.
    let again = app
        .post("/login")
        .form([("email", user.email.as_str()), ("password", "password")])
        .await;

    app.post("/two-factor-challenge")
        .with_cookies_from(&again)
        .form([("code", code.as_str())])
        .await
        .assert_invalid(&["code"])
        .assert_guest();

    Ok(())
}

#[laravel::test]
async fn recovery_codes_work_once(app: Application) -> laravel::Result<()> {
    let (user, _, codes) = user_with_two_factor().await?;

    for expected_ok in [true, false] {
        let login = app
            .post("/login")
            .form([("email", user.email.as_str()), ("password", "password")])
            .await;

        let response = app
            .post("/two-factor-challenge")
            .with_cookies_from(&login)
            .form([("recovery_code", codes[0].to_uppercase().as_str())])
            .await;

        if expected_ok {
            response.assert_authenticated_as(&user);
        } else {
            response.assert_invalid(&["recovery_code"]).assert_guest();
        }
    }

    let user = User::find_or_fail(user.id).await?;
    assert_eq!(
        user.two_factor_recovery_codes.as_deref().map(Vec::len),
        Some(two_factor::RECOVERY_CODES - 1)
    );

    Ok(())
}

#[laravel::test]
async fn wrong_codes_are_throttled(app: Application) -> laravel::Result<()> {
    let (user, secret, _) = user_with_two_factor().await?;

    let login = app
        .post("/login")
        .form([("email", user.email.as_str()), ("password", "password")])
        .await;

    for _ in 0..5 {
        app.post("/two-factor-challenge")
            .with_cookies_from(&login)
            .form([("code", "000000")])
            .await
            .assert_invalid(&["code"]);
    }

    let code = current_code(&secret, &user.email)?;
    app.post("/two-factor-challenge")
        .with_cookies_from(&login)
        .form([("code", code.as_str())])
        .await
        .assert_guest();

    Ok(())
}

#[laravel::test]
async fn the_challenge_needs_a_recent_password(app: Application) -> laravel::Result<()> {
    let (user, secret, _) = user_with_two_factor().await?;
    let code = current_code(&secret, &user.email)?;

    app.get("/two-factor-challenge")
        .await
        .assert_redirect_to("/login");

    let stale = laravel::now().timestamp().as_second() - 600;
    app.post("/two-factor-challenge")
        .with_session(json!({
            "two_factor_login": { "user_id": user.id, "remember": false, "started_at": stale }
        }))
        .form([("code", code.as_str())])
        .await
        .assert_redirect_to("/login")
        .assert_guest();

    Ok(())
}

#[laravel::test]
async fn turning_two_factor_off_needs_the_password(app: Application) -> laravel::Result<()> {
    let (user, _, _) = user_with_two_factor().await?;

    app.delete("/settings/two-factor")
        .acting_as(&user)
        .form([("password", "wrong")])
        .await
        .assert_invalid(&["password"]);

    assert!(User::find_or_fail(user.id).await?.has_two_factor());

    app.delete("/settings/two-factor")
        .acting_as(&user)
        .form([("password", "password")])
        .await
        .assert_redirect();

    let user = User::find_or_fail(user.id).await?;
    assert!(!user.has_two_factor());
    assert!(user.two_factor_secret.is_none());
    assert!(user.two_factor_recovery_codes.is_none());

    app.post("/login")
        .form([("email", user.email.as_str()), ("password", "password")])
        .await
        .assert_redirect_to("/")
        .assert_authenticated_as(&user);

    Ok(())
}

#[laravel::test]
async fn a_code_for_a_cancelled_setup_does_not_turn_two_factor_on(
    app: Application,
) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    two_factor::start_setup(user.id).await?;
    let user = User::find_or_fail(user.id).await?;
    let code = current_code(
        user.two_factor_secret.as_deref().expect("secret"),
        &user.email,
    )?;

    two_factor::disable(user.id).await?;

    app.post("/settings/two-factor/confirm")
        .acting_as(&user)
        .form([("code", code.as_str())])
        .await
        .assert_redirect();

    let user = User::find_or_fail(user.id).await?;
    assert!(!user.has_two_factor());
    assert!(user.two_factor_secret.is_none());

    Ok(())
}
