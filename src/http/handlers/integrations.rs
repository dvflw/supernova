//! Settings → Integrations: the server's third-party services. Only admins
//! see or change them. Keys are checked with the service before they're
//! saved, stored encrypted, and never sent back to the browser (the page
//! shows only their last four characters).

use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::validation::{Valid, invalid};
use serde_json::{Value, json};

use crate::bugsink;
use crate::build_cache;
use crate::http::handlers::{dashboard, setup};
use crate::integrations::{self, hint};
use crate::machines::ec2::{Aws, Ec2};
use crate::machines::ssh::{KeyPair, Server};
use crate::machines::{self, Choice};
use crate::mailer::{self, records, smtp};
use crate::microvm::{self, MicroVms};
use crate::models::{Membership, Team, User, Zone};
use crate::storage::{Bucket, Provider};
use crate::umami;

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

    let services = saved().await?;
    let sending = integrations::get::<mailer::Settings>().await?;
    // Where the records can be changed, if this team has the domain here.
    let sending_domain = sending.as_ref().and_then(records::domain);
    let dns_page = match &sending_domain {
        Some(domain) => Zone::best_match(&Zone::for_team(&team).await?, domain)
            .map(|zone| format!("/teams/{}/zones/{}", team.slug, zone.external_id)),
        None => None,
    };
    // Looked up after the page has rendered.
    let email_records = inertia::defer(async move || {
        Ok::<_, laravel::Error>(match (&sending, &sending_domain) {
            (Some(settings), Some(domain)) => json!({
                "domain": domain,
                "dns_page": dns_page,
                "checks": records::check(settings, domain).await,
            }),
            _ => Value::Null,
        })
    });
    let page: Page = inertia::render(
        "settings/Integrations",
        props! {
            team,
            "email" => services.email,
            email_records => email_records,
            "digitalocean" => services.digitalocean,
            "aws" => services.aws,
            "machine" => services.machine,
            "storage" => services.storage,
            "umami" => services.umami,
            "bugsink" => services.bugsink,
            "cache_days" => build_cache::settings().await?.keep_days,
        },
    );
    Ok(page.into_response())
}

/// What's saved for each service, as its form shows it: `null` when it
/// isn't set up, and never a whole secret.
pub struct Saved {
    pub email: Value,
    pub digitalocean: Value,
    pub aws: Value,
    pub machine: Value,
    pub storage: Value,
    pub umami: Value,
    pub bugsink: Value,
}

pub async fn saved() -> laravel::Result<Saved> {
    let sending = integrations::get::<mailer::Settings>().await?;
    let email = sending.as_ref().map(|settings| {
        let mut saved = match &settings.provider {
            mailer::Provider::SendGrid { api_key } => {
                json!({ "provider": "sendgrid", "key_hint": hint(api_key) })
            }
            mailer::Provider::Resend { api_key } => {
                json!({ "provider": "resend", "key_hint": hint(api_key) })
            }
            mailer::Provider::Smtp(server) => json!({
                "provider": "smtp",
                "host": server.host,
                "port": server.port,
                "security": server.security,
                "username": server.login.as_ref().map(|login| &login.username),
                // Not even its end: passwords are often short.
                "has_password": server.login.is_some(),
            }),
        };
        saved["from_address"] = json!(settings.from_address);
        saved["from_name"] = json!(settings.from_name);
        saved["dkim_selector"] = json!(settings.dkim_selector);
        saved
    });
    let digitalocean = integrations::get::<microvm::Settings>()
        .await?
        .map(|settings| {
            json!({
                "tokenHint": hint(&settings.token),
                "region": settings.region,
            })
        });
    let storage = integrations::get::<Bucket>().await?.map(|bucket| {
        // The provider, with its account, region or endpoint.
        let mut saved = json!(bucket.provider);
        saved["bucket"] = json!(bucket.name);
        saved["access_key_id"] = json!(bucket.access_key_id);
        saved["secret_hint"] = json!(hint(&bucket.secret_access_key));
        saved
    });

    let aws = integrations::get::<Aws>().await?.map(|aws| {
        json!({
            "access_key_id": aws.access_key_id,
            "secret_hint": hint(&aws.secret_access_key),
            "region": aws.region,
        })
    });
    let public_key = match KeyPair::ours().await {
        Ok(key) => key.public,
        // The rest of the page works without it.
        Err(error) => {
            tracing::warn!(%error, "no SSH key for build machines");
            String::new()
        }
    };
    let machine = json!({
        "choice": machines::current().await?,
        // For the authorized_keys file of someone's own server.
        "public_key": public_key,
    });

    let umami = integrations::get::<umami::Settings>().await?.map(|umami| {
        json!({
            "url": umami.url,
            "key_hint": hint(&umami.api_key),
            "dashboard_url": umami.dashboard_url,
            "script_url": umami.script_url,
        })
    });
    let bugsink = integrations::get::<bugsink::Settings>()
        .await?
        .map(|bugsink| {
            json!({
                "url": bugsink.url,
                "key_hint": hint(&bugsink.token),
                "dashboard_url": bugsink.dashboard_url,
                "ingest_url": bugsink.ingest_url,
            })
        });

    Ok(Saved {
        umami: umami.unwrap_or(Value::Null),
        bugsink: bugsink.unwrap_or(Value::Null),
        email: email.unwrap_or(Value::Null),
        digitalocean: digitalocean.unwrap_or(Value::Null),
        aws: aws.unwrap_or(Value::Null),
        machine,
        storage: storage.unwrap_or(Value::Null),
    })
}

/// What was typed, or `None` for a field left blank.
fn filled(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

#[laravel::input]
#[validate(authenticated)]
pub struct EmailForm {
    #[validate(required, one_of("sendgrid", "resend", "smtp"))]
    provider: String,
    /// For SendGrid and Resend. Blank keeps the saved key.
    #[validate(max_length(200))]
    api_key: Option<String>,
    /// The rest is for SMTP.
    #[transform(lowercase)]
    #[validate(max_length(253), regex(r"\A[a-z0-9]([a-z0-9.-]*[a-z0-9])?\z").message("Enter the server's name, such as smtp.example.com."))]
    host: Option<String>,
    #[validate(min_value(1))]
    port: Option<u16>,
    #[validate(one_of("tls", "starttls", "none"))]
    security: Option<String>,
    /// Blank for a server that doesn't need signing in to.
    #[validate(max_length(254))]
    username: Option<String>,
    /// Blank keeps the saved password.
    #[validate(max_length(500))]
    password: Option<String>,
    #[validate(required, email, max_length(254))]
    from_address: String,
    #[validate(required, max_length(80))]
    from_name: String,
    /// Only used to look the domain's DKIM record up.
    #[transform(lowercase)]
    #[validate(max_length(63), regex(r"\A[a-z0-9_]([a-z0-9_.-]*[a-z0-9_])?\z").message("Enter only the part before ._domainkey, such as s1."))]
    dkim_selector: Option<String>,
}

pub async fn save_email(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<EmailForm>,
) -> laravel::Result<Redirect> {
    use mailer::Provider;

    admin_only(&user)?;
    let saved = integrations::get::<mailer::Settings>()
        .await?
        .map(|settings| settings.provider);
    let provider = match form.provider.as_str() {
        "smtp" => {
            let Some(host) = filled(&form.host) else {
                invalid!(host => "Enter the server's name, such as smtp.example.com.");
            };
            let security = match form.security.as_deref() {
                Some("tls") => smtp::Security::Tls,
                Some("none") => smtp::Security::None,
                _ => smtp::Security::StartTls,
            };
            let Some(port) = form.port else {
                invalid!(port => "Enter the server's port, such as 587.");
            };
            let login = match (filled(&form.username), form.password, saved) {
                (None, ..) => None,
                // Kept as typed: a password can start or end with a space.
                (Some(username), Some(password), _) if !password.is_empty() => {
                    Some(smtp::Login { username, password })
                }
                // A saved password only goes where it went before, and never
                // over a connection that's less safe.
                (Some(username), _, Some(Provider::Smtp(saved)))
                    if saved.host == host
                        && saved.port == port
                        && (saved.security == security || security != smtp::Security::None)
                        && saved.login.as_ref().is_some_and(|l| l.username == username) =>
                {
                    saved.login
                }
                _ => invalid!(password => "Enter the password for this server."),
            };
            Provider::Smtp(mailer::Smtp {
                host,
                port,
                security,
                login,
            })
        }
        "resend" => match (filled(&form.api_key), saved) {
            (Some(api_key), _) => Provider::Resend { api_key },
            (None, Some(saved @ Provider::Resend { .. })) => saved,
            _ => invalid!(api_key => "Paste a Resend API key."),
        },
        _ => match (filled(&form.api_key), saved) {
            (Some(api_key), _) => Provider::SendGrid { api_key },
            (None, Some(saved @ Provider::SendGrid { .. })) => saved,
            _ => invalid!(api_key => "Paste a SendGrid API key."),
        },
    };
    if let Err(message) = provider.verify().await {
        if matches!(provider, Provider::Smtp(_)) {
            invalid!(host => message);
        }
        invalid!(api_key => message);
    }

    let toast = format!("Supernova sends email through {} now.", provider.label());
    integrations::save(
        &mailer::Settings {
            provider,
            from_address: form.from_address.trim().to_string(),
            from_name: form.from_name.trim().to_string(),
            dkim_selector: filled(&form.dkim_selector),
        },
        Some(&user),
    )
    .await?;
    inertia::flash("toast", toast)?;
    setup::or(redirect!(index), &user).await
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
    setup::or(redirect!(index), &user).await
}

#[laravel::input]
#[validate(authenticated)]
pub struct AwsForm {
    #[validate(required, regex(r"\A[A-Z0-9]{16,128}\z").message("Paste the access key ID, such as AKIA…"))]
    access_key_id: String,
    /// Blank keeps the saved secret.
    #[validate(max_length(200))]
    secret_access_key: Option<String>,
    #[transform(lowercase)]
    #[validate(required, regex(r"\A[a-z]{2}(-[a-z]+)+-[0-9]\z").message("Enter a region such as us-east-1."))]
    region: String,
}

pub async fn save_aws(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<AwsForm>,
) -> laravel::Result<Redirect> {
    admin_only(&user)?;
    let saved = integrations::get::<Aws>().await?;
    let secret_access_key = match (form.secret_access_key.as_deref().map(str::trim), &saved) {
        (Some(secret), _) if !secret.is_empty() => secret.to_string(),
        // A saved secret only goes with the key it was saved with.
        (_, Some(saved)) if saved.access_key_id == form.access_key_id => {
            saved.secret_access_key.clone()
        }
        _ => invalid!(secret_access_key => "Paste the secret access key."),
    };
    let aws = Aws {
        access_key_id: form.access_key_id,
        secret_access_key,
        region: form.region,
    };
    if let Err(message) = Ec2::new(aws.clone(), "").verify_key().await {
        invalid!(secret_access_key => message);
    }
    if saved.is_some_and(|saved| saved.region != aws.region) {
        // An always-on machine is in the old region, out of the new
        // settings' reach.
        machines::release::<Aws>(Some(&user)).await?;
    }

    integrations::save(&aws, Some(&user)).await?;
    inertia::flash(
        "toast",
        "AWS is connected. Pick EC2 under Build machines to use it.",
    )?;
    setup::or(redirect!(index), &user).await
}

#[laravel::input]
#[validate(authenticated)]
pub struct MachineForm {
    #[validate(required, one_of("microvm", "droplet", "ec2", "server", "local"))]
    kind: String,
    /// For droplets.
    #[transform(lowercase)]
    #[validate(regex(r"\A[a-z]{3}[0-9]\z").message("Enter a region slug like nyc3."))]
    region: Option<String>,
    /// For droplets and EC2.
    #[transform(lowercase)]
    #[validate(regex(r"\A[a-z0-9][a-z0-9.-]{1,59}\z").message("Enter a size such as s-2vcpu-4gb-intel or c7i.large."))]
    size: Option<String>,
    /// For droplets and EC2: one machine that stays, instead of a fresh one
    /// per build.
    always_on: bool,
    /// For a server.
    #[validate(regex(r"\A[A-Za-z0-9]([A-Za-z0-9.:-]{0,251}[A-Za-z0-9])?\z").message("Enter the server's address."))]
    address: Option<String>,
    port: Option<u16>,
    #[validate(regex(r"\A[a-z_][a-z0-9_-]{0,31}\z").message("Enter the user to sign in as."))]
    user: Option<String>,
}

pub async fn save_machine(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<MachineForm>,
) -> laravel::Result<Redirect> {
    admin_only(&user)?;
    let always_on = form.always_on;
    let choice = match form.kind.as_str() {
        "droplet" => {
            let Some(region) = form.region else {
                invalid!(region => "Enter a region.");
            };
            let Some(size) = form.size else {
                invalid!(size => "Enter a droplet size.");
            };
            Choice::Droplet {
                region,
                size,
                always_on,
            }
        }
        "ec2" => {
            let Some(size) = form.size else {
                invalid!(size => "Enter an instance type.");
            };
            Choice::Ec2 { size, always_on }
        }
        "server" => {
            let Some(address) = form.address else {
                invalid!(address => "Enter the server's address.");
            };
            let Some(login) = form.user else {
                invalid!(user => "Enter the user to sign in as.");
            };
            let port = form.port.unwrap_or(22);
            let host_key = match Server::scan(&address, port).await {
                Ok(host_key) => host_key,
                Err(message) => invalid!(address => message),
            };
            Choice::Server(Server {
                address,
                port,
                user: login,
                host_key,
            })
        }
        "local" => Choice::Local,
        _ => Choice::MicroVm,
    };
    if let Err(message) = choice.verify().await {
        invalid!(kind => message);
    }
    if let Err(error) = machines::switch(&choice, Some(&user)).await {
        invalid!(kind => error.to_string());
    }
    inertia::flash("toast", "Builds run there from now on.")?;
    setup::or(redirect!(index), &user).await
}

#[laravel::input]
#[validate(authenticated)]
pub struct StorageForm {
    #[validate(required, one_of("r2", "spaces", "s3", "other"))]
    provider: String,
    /// For R2.
    #[transform(lowercase)]
    #[validate(regex(r"\A[0-9a-f]{32}\z").message("Paste the 32-character account ID from the Cloudflare dashboard."))]
    account_id: Option<String>,
    /// For Spaces, S3 and other services.
    #[transform(lowercase)]
    #[validate(regex(r"\A[a-z0-9][a-z0-9-]{1,39}\z").message("Enter a region such as nyc3 or us-east-1."))]
    region: Option<String>,
    /// For other services.
    #[transform(lowercase)]
    #[validate(regex(r"\A(https://)?[a-z0-9]([a-z0-9.-]{0,250}[a-z0-9])?(:[0-9]{1,5})?/?\z").message("Enter the service's https address, without the bucket."))]
    endpoint: Option<String>,
    #[transform(lowercase)]
    #[validate(required, regex(r"\A[a-z0-9][a-z0-9-]{1,61}[a-z0-9]\z").message("Enter the bucket's name: lowercase letters, numbers and hyphens."))]
    bucket: String,
    /// Has Supernova make the bucket and its key with the DigitalOcean
    /// token. Only for Spaces.
    create: bool,
    #[validate(max_length(200))]
    access_key_id: Option<String>,
    /// Blank keeps the saved secret.
    #[validate(max_length(200))]
    secret_access_key: Option<String>,
}

pub async fn save_storage(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<StorageForm>,
) -> laravel::Result<Redirect> {
    admin_only(&user)?;
    let region = filled(&form.region);
    let provider = match form.provider.as_str() {
        "r2" => match filled(&form.account_id) {
            Some(account_id) => Provider::R2 { account_id },
            None => invalid!(account_id => "Paste the account ID from the Cloudflare dashboard."),
        },
        "other" => match filled(&form.endpoint) {
            Some(endpoint) => Provider::Other {
                endpoint: endpoint
                    .trim_start_matches("https://")
                    .trim_end_matches('/')
                    .to_string(),
                // What most services that don't have regions expect.
                region: region.unwrap_or_else(|| "us-east-1".into()),
            },
            None => invalid!(endpoint => "Enter the service's address."),
        },
        provider => match region {
            Some(region) if provider == "spaces" => Provider::Spaces { region },
            Some(region) => Provider::S3 { region },
            None => invalid!(region => "Enter the bucket's region."),
        },
    };

    let saved = integrations::get::<Bucket>().await?;
    let bucket = match &provider {
        Provider::Spaces { region } if form.create => {
            let Some(digitalocean) = integrations::get::<microvm::Settings>().await? else {
                invalid!(create => "Connect DigitalOcean first.");
            };
            match crate::spaces::create(&digitalocean.token, region, &form.bucket).await {
                Ok(bucket) => bucket,
                Err(message) => invalid!(create => message),
            }
        }
        _ => {
            let Some(access_key_id) = filled(&form.access_key_id) else {
                invalid!(access_key_id => "Paste the access key ID.");
            };
            let secret_access_key = match (filled(&form.secret_access_key), &saved) {
                (Some(secret), _) => secret,
                // A saved secret only goes with the key it was saved with.
                (None, Some(saved)) if saved.access_key_id == access_key_id => {
                    saved.secret_access_key.clone()
                }
                _ => invalid!(secret_access_key => "Paste the secret access key."),
            };
            let bucket = Bucket {
                provider,
                name: form.bucket,
                access_key_id,
                secret_access_key,
            };
            if let Err(message) = bucket.verify().await {
                invalid!(secret_access_key => message);
            }
            bucket
        }
    };

    let before = crate::backups::switch_bucket(Some(&bucket), Some(&user)).await?;
    if before.is_some_and(|saved| saved.place() != bucket.place()) {
        // The new bucket starts without a backup, so don't wait for tonight.
        crate::workflows::BackUpDatabase { user_id: user.id }
            .start()
            .await?;
        inertia::flash(
            "toast",
            "Switched buckets, and a fresh backup is on its way. Files in the old bucket stay there.",
        )?;
    } else {
        inertia::flash("toast", "The build bucket is set up.")?;
    }
    setup::or(redirect!(index), &user).await
}

/// Umami's and Bugsink's form: an address, a key, and the addresses that
/// differ from the first.
#[laravel::input]
#[validate(authenticated)]
pub struct ServiceForm {
    #[validate(required, max_length(300), regex(r"\Ahttps?://[^\s/?#@]+(/[^\s?#]*)?\z").message("Enter a full address, such as https://stats.example.com."))]
    url: String,
    /// Blank keeps the saved key.
    #[validate(max_length(500))]
    key: Option<String>,
    #[validate(max_length(300), regex(r"\Ahttps?://[^\s/?#@]+(/[^\s?#]*)?\z").message("Enter a full address, or leave it empty."))]
    dashboard_url: Option<String>,
    /// Umami's script, or where sites send errors for Bugsink.
    #[validate(max_length(300), regex(r"\Ahttps?://[^\s/?#@]+(/[^\s?#]*)?\z").message("Enter a full address, or leave it empty."))]
    public_url: Option<String>,
}

fn address(url: &str) -> String {
    url.trim().trim_end_matches('/').to_string()
}

/// The typed key, or the saved one if it goes where it went before.
fn key_for(form: &ServiceForm, saved: Option<(&str, &str)>) -> Option<String> {
    filled(&form.key).or_else(|| {
        saved
            .filter(|(url, _)| *url == address(&form.url))
            .map(|(_, key)| key.to_string())
    })
}

pub async fn save_umami(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<ServiceForm>,
) -> laravel::Result<Redirect> {
    admin_only(&user)?;
    let saved = integrations::get::<umami::Settings>().await?;
    let saved = saved.as_ref().map(|s| (s.url.as_str(), s.api_key.as_str()));
    let Some(api_key) = key_for(&form, saved) else {
        invalid!(key => "Paste the API key for this address.");
    };
    let settings = umami::Settings {
        url: address(&form.url),
        api_key,
        dashboard_url: form.dashboard_url.as_deref().map(address),
        script_url: form.public_url.as_deref().map(address),
    };
    let found = match settings.verify().await {
        Ok(found) => found,
        Err(why) => invalid!(key => why),
    };
    integrations::save(&settings, Some(&user)).await?;
    inertia::flash(
        "toast",
        format!("Umami is connected, with {found} sites. Link yours on each site's Traffic tab."),
    )?;
    Ok(redirect!(index))
}

pub async fn save_bugsink(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<ServiceForm>,
) -> laravel::Result<Redirect> {
    admin_only(&user)?;
    let saved = integrations::get::<bugsink::Settings>().await?;
    let saved = saved.as_ref().map(|s| (s.url.as_str(), s.token.as_str()));
    let Some(token) = key_for(&form, saved) else {
        invalid!(key => "Paste the API token for this address.");
    };
    let settings = bugsink::Settings {
        url: address(&form.url),
        token,
        dashboard_url: form.dashboard_url.as_deref().map(address),
        ingest_url: form.public_url.as_deref().map(address),
    };
    let found = match settings.verify().await {
        Ok(found) => found,
        Err(why) => invalid!(key => why),
    };
    integrations::save(&settings, Some(&user)).await?;
    let others = match settings.adopt().await? {
        0 => String::new(),
        left => format!(" Sites linked to projects on another Bugsink: {left}. Link them again."),
    };
    inertia::flash(
        "toast",
        format!(
            "Bugsink is connected, with {found} projects. Link yours on each site's Monitoring tab.{others}"
        ),
    )?;
    Ok(redirect!(index))
}

#[laravel::input]
#[validate(authenticated)]
pub struct BuildCachesForm {
    keep_days: i64,
}

pub async fn save_build_caches(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<BuildCachesForm>,
) -> laravel::Result<Redirect> {
    admin_only(&user)?;
    let keep_days = form.keep_days;
    if !build_cache::KEEP_DAYS.contains(&keep_days) {
        invalid!(keep_days => "Pick how long to keep unused build caches.");
    }
    integrations::save(&build_cache::Settings { keep_days }, Some(&user)).await?;
    inertia::flash(
        "toast",
        format!("Unused build caches are kept for {keep_days} days now."),
    )?;
    Ok(redirect!(index))
}

pub async fn remove(
    Authenticated(user): Authenticated<User>,
    Params(service): Params<String>,
) -> laravel::Result<Redirect> {
    admin_only(&user)?;
    match service.as_str() {
        "email" => integrations::remove::<mailer::Settings>(Some(&user)).await?,
        // Deleting an always-on machine takes its provider's key.
        "digitalocean" => {
            machines::release::<microvm::Settings>(Some(&user)).await?;
            integrations::remove::<microvm::Settings>(Some(&user)).await?;
        }
        "aws" => {
            machines::release::<Aws>(Some(&user)).await?;
            integrations::remove::<Aws>(Some(&user)).await?;
        }
        "storage" => {
            crate::backups::switch_bucket(None, Some(&user)).await?;
        }
        "umami" => integrations::remove::<umami::Settings>(Some(&user)).await?,
        "bugsink" => integrations::remove::<bugsink::Settings>(Some(&user)).await?,
        _ => return Err(laravel::abort(404)),
    }
    inertia::flash("toast", "Removed.")?;
    setup::or(redirect!(index), &user).await
}
