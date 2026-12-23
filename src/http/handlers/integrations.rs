//! Settings → Integrations: the server's third-party services. Only admins
//! see or change them. Keys are checked with the service before they're
//! saved, stored encrypted, and never sent back to the browser (the page
//! shows only their last four characters).

use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::validation::{Valid, invalid};
use serde_json::{Value, json};

use crate::http::handlers::dashboard;
use crate::integrations::{self, SendGrid, hint};
use crate::microvm::{self, MicroVms};
use crate::models::{Membership, Team, User};
use crate::r2::{self, Bucket};

fn admin_only(user: &User) -> laravel::Result<()> {
    laravel::abort_unless(user.is_admin, 403)
}

pub async fn index(Authenticated(user): Authenticated<User>) -> laravel::Result<Response> {
    admin_only(&user)?;
    // The page sits in the team shell, so it needs a team to show around it.
    let team = match user.current_team_id {
        Some(id) if Membership::role_of(user.id, id).await?.is_some() => Team::find(id).await?,
        _ => None,
    };
    let Some(team) = team else {
        return Ok(redirect!(dashboard::index).into_response());
    };

    let sendgrid = integrations::get::<SendGrid>().await?.map(|sendgrid| {
        json!({
            "keyHint": hint(&sendgrid.api_key),
            "fromAddress": sendgrid.from_address,
            "fromName": sendgrid.from_name,
        })
    });
    let digitalocean = integrations::get::<microvm::Settings>()
        .await?
        .map(|settings| {
            json!({
                "tokenHint": hint(&settings.token),
                "region": settings.region,
            })
        });
    let r2 = integrations::get::<Bucket>().await?.map(|bucket| {
        json!({
            "accountId": bucket.account_id,
            "bucket": bucket.name,
            "accessKeyId": bucket.access_key_id,
            "secretHint": hint(&bucket.secret_access_key),
            "cacheDays": bucket.cache_days,
        })
    });

    let page: Page = inertia::render(
        "settings/Integrations",
        props! {
            team,
            "sendgrid" => sendgrid.unwrap_or(Value::Null),
            "digitalocean" => digitalocean.unwrap_or(Value::Null),
            "r2" => r2.unwrap_or(Value::Null),
        },
    );
    Ok(page.into_response())
}

#[laravel::input]
#[validate(authenticated)]
pub struct SendGridForm {
    /// Blank keeps the saved key.
    #[validate(max_length(200))]
    api_key: Option<String>,
    #[validate(required, email, max_length(254))]
    from_address: String,
    #[validate(required, max_length(80))]
    from_name: String,
}

pub async fn save_sendgrid(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<SendGridForm>,
) -> laravel::Result<Redirect> {
    admin_only(&user)?;
    let saved = integrations::get::<SendGrid>().await?;
    let api_key = match (form.api_key.as_deref().map(str::trim), &saved) {
        (Some(key), _) if !key.is_empty() => key.to_string(),
        (_, Some(saved)) => saved.api_key.clone(),
        _ => invalid!(api_key => "Paste a SendGrid API key."),
    };
    if let Err(message) = crate::sendgrid::verify(&api_key).await {
        invalid!(api_key => message);
    }

    integrations::save(
        &SendGrid {
            api_key,
            from_address: form.from_address.trim().to_string(),
            from_name: form.from_name.trim().to_string(),
        },
        Some(&user),
    )
    .await?;
    inertia::flash(
        "toast",
        "SendGrid is set up. Supernova sends email through it.",
    )?;
    Ok(redirect!(index))
}

#[laravel::input]
#[validate(authenticated)]
pub struct DigitalOceanForm {
    /// Blank keeps the saved token.
    #[validate(max_length(200))]
    token: Option<String>,
    #[transform(lowercase)]
    #[validate(required, regex(r"\A[a-z]{3}[0-9]\z").message("Enter a region slug like mkc1."))]
    region: String,
}

pub async fn save_digitalocean(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<DigitalOceanForm>,
) -> laravel::Result<Redirect> {
    admin_only(&user)?;
    let saved = integrations::get::<microvm::Settings>().await?;
    let mut settings = match (form.token.as_deref().map(str::trim), saved) {
        (Some(token), saved) if !token.is_empty() => microvm::Settings {
            token: token.to_string(),
            ..saved.unwrap_or_else(|| microvm::Settings::with_token(""))
        },
        (_, Some(saved)) => saved,
        _ => invalid!(token => "Paste a DigitalOcean API token."),
    };
    settings.region = form.region;
    if let Err(message) = MicroVms::new(settings.clone()).verify().await {
        invalid!(token => message);
    }

    integrations::save(&settings, Some(&user)).await?;
    inertia::flash("toast", "DigitalOcean is set up for builds.")?;
    Ok(redirect!(index))
}

#[laravel::input]
#[validate(authenticated)]
pub struct R2Form {
    #[transform(lowercase)]
    #[validate(required, regex(r"\A[0-9a-f]{32}\z").message("Paste the 32-character account ID from the Cloudflare dashboard."))]
    account_id: String,
    #[transform(lowercase)]
    #[validate(required, regex(r"\A[a-z0-9][a-z0-9-]{1,61}[a-z0-9]\z").message("Enter the bucket's name."))]
    bucket: String,
    #[validate(required, regex(r"\A[0-9a-fA-F]{32}\z").message("R2 access key IDs are 32 characters."))]
    access_key_id: String,
    /// Blank keeps the saved secret.
    #[validate(max_length(200))]
    secret_access_key: Option<String>,
    /// Days to keep a build cache nothing uses. Left out, it stays as it was.
    cache_days: Option<i64>,
}

pub async fn save_r2(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<R2Form>,
) -> laravel::Result<Redirect> {
    admin_only(&user)?;
    let saved = integrations::get::<Bucket>().await?;
    let secret_access_key = match (form.secret_access_key.as_deref().map(str::trim), &saved) {
        (Some(secret), _) if !secret.is_empty() => secret.to_string(),
        (_, Some(saved)) => saved.secret_access_key.clone(),
        _ => invalid!(secret_access_key => "Paste the R2 secret access key."),
    };
    let cache_days = match (form.cache_days, &saved) {
        (Some(days), _) if r2::CACHE_DAYS.contains(&days) => days,
        (Some(_), _) => invalid!(cache_days => "Pick how long to keep unused build caches."),
        (None, Some(saved)) => saved.cache_days,
        (None, None) => r2::default_cache_days(),
    };
    let bucket = Bucket {
        account_id: form.account_id,
        name: form.bucket,
        access_key_id: form.access_key_id,
        secret_access_key,
        cache_days,
    };
    if let Err(message) = bucket.verify().await {
        invalid!(secret_access_key => message);
    }

    integrations::save(&bucket, Some(&user)).await?;
    inertia::flash("toast", "The R2 bucket is set up for builds.")?;
    Ok(redirect!(index))
}

pub async fn remove(
    Authenticated(user): Authenticated<User>,
    Params(service): Params<String>,
) -> laravel::Result<Redirect> {
    admin_only(&user)?;
    match service.as_str() {
        "sendgrid" => integrations::remove::<SendGrid>(Some(&user)).await?,
        "digitalocean" => integrations::remove::<microvm::Settings>(Some(&user)).await?,
        "r2" => integrations::remove::<Bucket>(Some(&user)).await?,
        _ => return Err(laravel::abort(404)),
    }
    inertia::flash("toast", "Removed.")?;
    Ok(redirect!(index))
}
