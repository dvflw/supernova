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
use crate::machines::ec2::{Aws, Ec2};
use crate::machines::ssh::{KeyPair, Server};
use crate::machines::{self, Choice};
use crate::microvm::{self, MicroVms};
use crate::models::{Membership, Team, User};
use crate::storage::{Bucket, Provider};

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

    let page: Page = inertia::render(
        "settings/Integrations",
        props! {
            team,
            "sendgrid" => sendgrid.unwrap_or(Value::Null),
            "digitalocean" => digitalocean.unwrap_or(Value::Null),
            "aws" => aws.unwrap_or(Value::Null),
            machine,
            "storage" => storage.unwrap_or(Value::Null),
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
    Ok(redirect!(index))
}

#[laravel::input]
#[validate(authenticated)]
pub struct MachineForm {
    #[validate(required, one_of("microvm", "droplet", "ec2", "server"))]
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
        _ => Choice::MicroVm,
    };
    if let Err(message) = choice.verify().await {
        invalid!(kind => message);
    }
    if let Err(error) = machines::switch(&choice, Some(&user)).await {
        invalid!(kind => error.to_string());
    }
    inertia::flash("toast", "Builds run there from now on.")?;
    Ok(redirect!(index))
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
    let filled = |value: &Option<String>| {
        value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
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

    integrations::save(&bucket, Some(&user)).await?;
    crate::backups::bucket_changed(saved.as_ref(), Some(&bucket)).await?;
    if saved.is_some_and(|saved| saved.place() != bucket.place()) {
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
    Ok(redirect!(index))
}

pub async fn remove(
    Authenticated(user): Authenticated<User>,
    Params(service): Params<String>,
) -> laravel::Result<Redirect> {
    admin_only(&user)?;
    match service.as_str() {
        "sendgrid" => integrations::remove::<SendGrid>(Some(&user)).await?,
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
            let old = integrations::get::<Bucket>().await?;
            integrations::remove::<Bucket>(Some(&user)).await?;
            crate::backups::bucket_changed(old.as_ref(), None).await?;
        }
        _ => return Err(laravel::abort(404)),
    }
    inertia::flash("toast", "Removed.")?;
    Ok(redirect!(index))
}
