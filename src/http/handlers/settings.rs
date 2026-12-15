//! The account security page: password and two-factor authentication.

use laravel::auth::Auth;
use laravel::hash::Password;
use laravel::inertia::{self, Page, props};
use laravel::model::update;
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::validation::invalid;
use serde_json::json;

use crate::http::handlers::dashboard;
use crate::models::{Membership, Team, User};
use crate::two_factor;

pub async fn security(Authenticated(user): Authenticated<User>) -> laravel::Result<Response> {
    // The page sits in the team shell, so it needs a team to show around it.
    let team = match user.current_team_id {
        Some(id) if Membership::role_of(user.id, id).await?.is_some() => Team::find(id).await?,
        _ => None,
    };
    let Some(team) = team else {
        return Ok(redirect!(dashboard::index).into_response());
    };

    let pending = user.two_factor_secret.is_some() && !user.has_two_factor();

    let setup = match (&user.two_factor_secret, pending) {
        (Some(secret), true) => json!({
            "qr": two_factor::qr_data_url(secret, &user.email)?,
            "secret": secret.as_str(),
        }),
        _ => serde_json::Value::Null,
    };

    let two_factor = json!({
        "enabled": user.has_two_factor(),
        "setup": setup,
        "recoveryCodesLeft": user.two_factor_recovery_codes.as_ref().map(|codes| codes.len()),
    });

    let page: Page = inertia::render(
        "settings/Security",
        props! { team, "twoFactor" => two_factor },
    );
    Ok(page.into_response())
}

#[laravel::input]
#[validate(authenticated)]
pub struct UpdatePassword {
    #[validate(required, current_password)]
    current_password: Password,
    #[validate(required, password, confirmed)]
    password: Password,
}

pub async fn update_password(
    auth: Auth<User>,
    Valid(form): Valid<UpdatePassword>,
) -> laravel::Result<Redirect> {
    auth.update_password(&form.password).await?;

    inertia::flash(
        "toast",
        "Password changed. Your other devices are logged out.",
    )?;

    Ok(Redirect::back())
}

#[laravel::input]
#[validate(authenticated)]
pub struct ConfirmPassword {
    #[validate(required, current_password)]
    password: Password,
}

/// Starts setup: stores a new, unconfirmed secret and shows its QR code.
pub async fn enable_two_factor(
    Authenticated(mut user): Authenticated<User>,
    Valid(_): Valid<ConfirmPassword>,
) -> laravel::Result<Redirect> {
    if !user.has_two_factor() {
        update!(user {
            two_factor_secret: two_factor::new_secret(),
            two_factor_recovery_codes: None::<Vec<String>>,
            two_factor_last_step: None::<i64>,
        })
        .await?;
    }

    Ok(Redirect::back())
}

#[laravel::input]
#[validate(authenticated)]
pub struct ConfirmCode {
    #[validate(required, max_length(16))]
    code: String,
}

/// Finishes setup once the app produces a matching code, and shows the
/// recovery codes once.
pub async fn confirm_two_factor(
    Authenticated(mut user): Authenticated<User>,
    Valid(form): Valid<ConfirmCode>,
) -> laravel::Result<Redirect> {
    if user.has_two_factor() || user.two_factor_secret.is_none() {
        return Ok(Redirect::back());
    }

    if !two_factor::verify_code(&mut user, &form.code).await? {
        invalid!(code => "That code doesn't match. Check the time on your phone and try the newest code.");
    }

    let codes = two_factor::new_recovery_codes();
    let now: Timestamp = laravel::now().into();
    update!(user {
        two_factor_confirmed_at: now,
        two_factor_recovery_codes: codes.clone()
    })
    .await?;

    inertia::flash("recoveryCodes", codes)?;
    inertia::flash("toast", "Two-factor authentication is on.")?;

    Ok(Redirect::back())
}

pub async fn regenerate_recovery_codes(
    Authenticated(mut user): Authenticated<User>,
    Valid(_): Valid<ConfirmPassword>,
) -> laravel::Result<Redirect> {
    laravel::abort_unless(user.has_two_factor(), 404)?;

    let codes = two_factor::new_recovery_codes();
    update!(user {
        two_factor_recovery_codes: codes.clone()
    })
    .await?;

    inertia::flash("recoveryCodes", codes)?;

    Ok(Redirect::back())
}

pub async fn disable_two_factor(
    Authenticated(mut user): Authenticated<User>,
    Valid(_): Valid<ConfirmPassword>,
) -> laravel::Result<Redirect> {
    update!(user {
        two_factor_secret: None::<String>,
        two_factor_recovery_codes: None::<Vec<String>>,
        two_factor_confirmed_at: None::<Timestamp>,
        two_factor_last_step: None::<i64>,
    })
    .await?;

    inertia::flash("toast", "Two-factor authentication is off.")?;

    Ok(Redirect::back())
}
