//! The second login step for users with two-factor authentication: a code
//! from their authenticator app, or one of their recovery codes.

use laravel::auth::Auth;
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::validation::invalid;
use serde::{Deserialize, Serialize};

use crate::http::handlers::{auth, dashboard};
use crate::models::User;
use crate::two_factor;

const KEY: &str = "two_factor_login";

/// How long the code prompt waits after the password was right.
const WINDOW_SECONDS: i64 = 300;

#[derive(Serialize, Deserialize)]
struct Pending {
    user_id: i64,
    remember: bool,
    started_at: i64,
}

pub(crate) fn start(session: &Session, user: &User, remember: bool) {
    session.put(
        KEY,
        Pending {
            user_id: user.id,
            remember,
            started_at: laravel::now().timestamp().as_second(),
        },
    );
}

fn pending(session: &Session) -> Option<Pending> {
    let pending: Pending = session.get(KEY)?;
    let age = laravel::now().timestamp().as_second() - pending.started_at;

    (0..=WINDOW_SECONDS).contains(&age).then_some(pending)
}

pub async fn show(session: Session) -> laravel::Result<Response> {
    if pending(&session).is_none() {
        session.forget(KEY);
        return Ok(redirect!(auth::show_login).into_response());
    }

    let page: Page = inertia::render("auth/TwoFactorChallenge", props! {});
    Ok(page.into_response())
}

#[laravel::input]
#[validate(anyone)]
pub struct Challenge {
    #[serde(default)]
    #[validate(max_length(16))]
    code: Option<String>,
    #[serde(default)]
    #[validate(max_length(32))]
    recovery_code: Option<String>,
}

pub async fn verify(
    auth: Auth<User>,
    session: Session,
    Valid(form): Valid<Challenge>,
) -> laravel::Result<Redirect> {
    let Some(pending) = pending(&session) else {
        session.forget(KEY);
        return Ok(redirect!(auth::show_login));
    };

    // Five wrong codes a minute per account, wherever they come from.
    let limit = Limit::per_minute(5);
    let key = format!("two-factor:{}", pending.user_id);
    rate_limit::check(&key, limit).await??;

    let mut user = User::find_or_fail(pending.user_id).await?;

    let passed = match (form.code.as_deref(), form.recovery_code.as_deref()) {
        (Some(code), _) if !code.trim().is_empty() => {
            two_factor::verify_code(&mut user, code).await?
        }
        (_, Some(code)) if !code.trim().is_empty() => {
            two_factor::use_recovery_code(&mut user, code).await?
        }
        _ => false,
    };

    if !passed {
        rate_limit::hit(&key, limit).await?;

        if form.recovery_code.is_some_and(|c| !c.trim().is_empty()) {
            invalid!(recovery_code => "That recovery code isn't valid.");
        }
        invalid!(code => "That code isn't valid. Check your authenticator app and try again.");
    }

    rate_limit::clear(&key).await?;
    session.forget(KEY);

    auth.login(&user).remember(pending.remember).await?;

    Ok(Redirect::intended(dashboard::index, ()))
}
