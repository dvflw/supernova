//! Logging in, registering the first account, and logging out.

use laravel::auth::Auth;
use laravel::hash::Password;
use laravel::inertia::{self, Inertia, Page, props};
use laravel::model::create;
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::validation::{ValidRequest, invalid};

use crate::http::handlers::{dashboard, teams, two_factor_challenge};
use crate::installer::SetupCode;
use crate::models::User;

#[laravel::input]
#[validate(anyone)]
pub struct Login {
    #[transform(lowercase)]
    #[validate(required, email)]
    email: String,
    #[validate(required)]
    password: Password,
    #[serde(default)]
    remember: bool,
}

#[laravel::auth::page(login)]
pub async fn show_login() -> laravel::Result<Page> {
    let can_register = !User::query().exists().await?;

    Ok(inertia::render(
        "auth/Login",
        props! { "canRegister" => can_register },
    ))
}

pub async fn login(
    auth: Auth<User>,
    session: Session,
    login: ValidRequest<Login>,
) -> laravel::Result<Redirect> {
    let limit = Limit::per_minute(5);
    let key = format!("login:{}|{}", login.email, login.request().ip());

    rate_limit::check(&key, limit).await??;

    let Some(user) = auth.validate(&login.email, &login.password).await? else {
        rate_limit::hit(&key, limit).await?;
        invalid!(email => "These credentials do not match our records.");
    };

    rate_limit::clear(&key).await?;

    // With 2FA on, the password only gets them to the code prompt. The
    // session remembers who passed it, for a few minutes.
    if user.has_two_factor() {
        two_factor_challenge::start(&session, &user, login.remember);
        return Ok(redirect!(two_factor_challenge::show));
    }

    auth.login(&user).remember(login.remember).await?;

    Ok(Redirect::intended(dashboard::index, ()))
}

#[laravel::input]
#[validate(anyone)]
pub struct Register {
    #[validate(required, max_length(255))]
    name: String,
    #[transform(lowercase)]
    // No `unique` rule: it would tell a caller whether an address has an
    // account. Registration only runs while there are no accounts at all.
    #[validate(required, email, max_length(255))]
    email: String,
    #[validate(required, password, confirmed)]
    password: Password,
    /// The installer's one-time code, on servers that have one.
    #[validate(max_length(40))]
    code: Option<String>,
}

/// Supernova is self-hosted, so open sign-up would let anyone on the internet
/// in. Only the first account registers here; everyone else joins through a
/// team invitation.
async fn registration_open() -> laravel::Result<bool> {
    Ok(!User::query().exists().await?)
}

pub async fn show_register() -> laravel::Result<Response> {
    if !registration_open().await? {
        inertia::flash("toast", "Ask a team admin to invite you.")?;
        return Ok(redirect!(show_login).into_response());
    }

    let needs_code = laravel::config().section::<SetupCode>().0.is_some();
    Ok(inertia::render("auth/Register", props! { "needsCode" => needs_code }).into_response())
}

pub async fn register(auth: Auth<User>, form: ValidRequest<Register>) -> laravel::Result<Redirect> {
    laravel::abort_unless(registration_open().await?, 403)?;

    // Only someone who saw the server's terminal gets to claim it.
    let limit = Limit::per_minute(10);
    let key = format!("register:{}", form.request().ip());
    rate_limit::check(&key, limit).await??;
    let code = form.code.as_deref().unwrap_or_default();
    if !laravel::config().section::<SetupCode>().accepts(code) {
        rate_limit::hit(&key, limit).await?;
        invalid!(code => "That isn't the setup code. It's SETUP_CODE in /opt/supernova/.env on the server.");
    }

    let user = laravel::db::transaction(async |tx| {
        // Two sign-ups racing for the first account would both pass the
        // check above, so take a lock and check again before creating it.
        laravel::db::query!(tx, "SELECT pg_advisory_xact_lock(7300160001)")
            .statement()
            .await?;
        laravel::abort_unless(registration_open().await?, 403)?;

        // Only the first account registers here, and it runs the server.
        let user = create!(User {
            name: &form.name,
            email: &form.email,
            password: &form.password,
            is_admin: true,
        })
        .await?;

        teams::create_for(&user, &format!("{}'s team", first_name(&user.name))).await?;
        crate::setup::begin(&user).await?;

        Ok(user)
    })
    .await?;

    auth.login(&user).await?;

    Ok(redirect!(dashboard::index))
}

pub async fn logout(auth: Auth<User>, inertia: Inertia) -> laravel::Result<Redirect> {
    auth.logout().await?;

    inertia.clear_history();

    Ok(redirect!(show_login))
}

pub(crate) fn first_name(name: &str) -> &str {
    name.split_whitespace().next().unwrap_or(name)
}
