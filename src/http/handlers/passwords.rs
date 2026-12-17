//! Forgotten password emails and the reset form.

use laravel::auth::Passwords;
use laravel::hash::Password;
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::validation::{ValidRequest, invalid};

use crate::http::handlers::auth;
use crate::models::User;

#[laravel::input]
#[validate(anyone)]
pub struct ForgotPassword {
    #[transform(lowercase)]
    #[validate(required, email)]
    email: String,
}

pub async fn show_forgot_password() -> Page {
    inertia::render("auth/ForgotPassword", props! {})
}

/// Reset emails one address can be sent per hour, and one IP can ask for.
/// The same limits apply whether or not the address has an account, so
/// they say nothing about who does.
pub const RESETS_PER_EMAIL: u32 = 3;
pub const RESETS_PER_IP: u32 = 10;

pub async fn send_reset_link(
    passwords: Passwords<User>,
    form: ValidRequest<ForgotPassword>,
) -> laravel::Result<Redirect> {
    let (form, request) = form.into_parts();
    let by_email = format!("password-reset:{}", form.email);
    let by_ip = format!("password-reset-ip:{}", request.ip());
    // The IP first, so a blocked IP can't keep using up an address's quota.
    let too_many = rate_limit::attempt(&by_ip, Limit::per_hour(RESETS_PER_IP))
        .await?
        .is_err()
        || rate_limit::attempt(&by_email, Limit::per_hour(RESETS_PER_EMAIL))
            .await?
            .is_err();
    if too_many {
        invalid!(email => "Too many reset emails asked for. Try again in an hour, or use the last one we sent.");
    }

    passwords.send_reset_link(&form.email).await?;

    inertia::flash(
        "toast",
        "If that email has an account, we've sent it a reset link.",
    )?;

    Ok(Redirect::back())
}

#[laravel::input]
#[validate(anyone)]
pub struct ResetPassword {
    #[validate(required)]
    token: String,
    #[transform(lowercase)]
    #[validate(required, email)]
    email: String,
    #[validate(required, password, confirmed)]
    password: Password,
}

#[laravel::query]
pub struct ResetLink {
    #[default]
    email: String,
}

#[laravel::auth::page(reset_password)]
pub async fn show_reset_password(
    Params(token): Params<String>,
    Query(ResetLink { email }): Query<ResetLink>,
) -> Page {
    inertia::render(
        "auth/ResetPassword",
        props! { "token" => token, "email" => email },
    )
}

pub async fn reset_password(
    passwords: Passwords<User>,
    Valid(form): Valid<ResetPassword>,
) -> laravel::Result<Redirect> {
    passwords
        .reset(&form.email, &form.token, &form.password)
        .await?;

    inertia::flash("toast", "Your password has been reset. Log in with it now.")?;

    Ok(redirect!(auth::show_login))
}
