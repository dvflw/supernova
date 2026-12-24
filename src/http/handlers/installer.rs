//! The installer's pages (`crate::installer`). They're the only ones while
//! a server isn't set up.

use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::validation::{Valid, ValidRequest, invalid};
use serde_json::json;

use crate::dns_lookup;
use crate::installer::{self, Answers, Installer};

/// Set in the session once the code was right.
const UNLOCKED: &str = "installer_unlocked";

fn installer() -> laravel::Result<Installer> {
    Installer::current().ok_or_else(|| laravel::abort(404))
}

fn unlocked(session: &Session) -> bool {
    session.get::<bool>(UNLOCKED).unwrap_or(false)
}

pub async fn show(session: Session) -> laravel::Result<Page> {
    let installer = installer()?;
    if !unlocked(&session) {
        return Ok(inertia::render("install/Unlock", props! {}));
    }
    Ok(inertia::render(
        "install/Index",
        props! {
            "server" => installer.server().await,
            "address" => installer.address().await,
            "asked" => installer.asked().await,
            "steps" => installer.steps().await,
            "error" => installer.error().await,
            "memory" => crate::metrics::read_host().await?.memory_total,
        },
    ))
}

#[laravel::input]
#[validate(anyone)]
pub struct Unlock {
    #[validate(required, max_length(40))]
    code: String,
}

pub async fn unlock(session: Session, form: ValidRequest<Unlock>) -> laravel::Result<Redirect> {
    let limit = Limit::per_minute(10);
    let key = format!("installer:{}", form.request().ip());
    rate_limit::check(&key, limit).await??;
    if !installer()?.accepts(&form.code).await {
        rate_limit::hit(&key, limit).await?;
        invalid!(code => "That isn't the code. Run bootstrap.sh again on the server to see it.");
    }
    session.regenerate()?;
    session.put(UNLOCKED, true);
    Ok(redirect!(show))
}

#[laravel::input]
#[validate(anyone)]
pub struct AddressForm {
    #[transform(lowercase)]
    #[validate(required, max_length(253), regex(r"\A([a-z0-9]([a-z0-9-]*[a-z0-9])?\.)+[a-z]([a-z0-9-]*[a-z0-9])?\z").message("Enter a name like supernova.example.com."))]
    host: String,
}

pub async fn address(
    session: Session,
    Valid(form): Valid<AddressForm>,
) -> laravel::Result<Redirect> {
    laravel::abort_unless(unlocked(&session), 403)?;
    let installer = installer()?;
    // Asking for a certificate too early counts against Let's Encrypt's
    // limits, so the name has to lead here first.
    if let (Some(server), false) = (installer.server().await, form.host.ends_with(".localhost"))
        && let Ok(found) = dns_lookup::addresses(&form.host).await
        && !found.contains(&server)
    {
        let kind = crate::this_server::record_type(server);
        invalid!(host => if found.is_empty() {
            format!("{} doesn't lead anywhere yet. Add an {kind} record for it with {server}, then try again.", form.host)
        } else {
            format!("{} leads to {}, not to this server. Point its {kind} record at {server}, with no proxy in between.", form.host, found[0])
        });
    }
    installer.use_address(&form.host).await?;
    Ok(redirect!(show))
}

#[laravel::input]
#[validate(anyone)]
pub struct Data {
    #[validate(required, one_of("local", "external"))]
    database: String,
    #[validate(max_length(1000))]
    url: Option<String>,
    #[validate(required, one_of("database", "redis"))]
    queue: String,
}

pub async fn launch(session: Session, Valid(form): Valid<Data>) -> laravel::Result<Redirect> {
    laravel::abort_unless(unlocked(&session), 403)?;
    let installer = installer()?;
    // Passwords only travel over HTTPS.
    laravel::abort_unless(
        installer
            .address()
            .await
            .is_some_and(|address| address.state == "ready"),
        409,
    )?;
    let database = if form.database == "external" {
        let url = form.url.unwrap_or_default().trim().to_string();
        let began = installer.began_with(&url).await;
        if let Err(why) = installer::check_database(&url, began).await? {
            invalid!(url => why);
        }
        Some(url)
    } else {
        None
    };
    installer
        .launch(&Answers {
            database,
            redis: form.queue == "redis",
        })
        .await?;
    Ok(redirect!(show))
}

/// Polled during the launch, right up to when this program is stopped.
pub async fn progress(session: Session) -> laravel::Result<Json<serde_json::Value>> {
    laravel::abort_unless(unlocked(&session), 403)?;
    let installer = installer()?;
    Ok(Json(json!({
        "steps": installer.steps().await,
        "error": installer.error().await,
        "asked": installer.asked().await,
    })))
}
