//! Connecting Cloudflare accounts to a team. Each account is stored once with
//! its API token, and linked to every team that uses it.

use laravel::db::Json;
use laravel::inertia::{self, Page, props};
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::validation::{ValidRequest, invalid};
use serde_json::json;

use crate::cloudflare::{self, Cloudflare};
use crate::models::{AuditLog, CloudflareAccount, Membership, Site, Team, TeamPolicy, User, Zone};

pub async fn index(user: Authenticated<User>, team: Team) -> laravel::Result<Page> {
    user.authorize(TeamPolicy::view, &team).await?;

    let linked = team
        .cloudflare_accounts()
        .query()
        .order_by(CloudflareAccount::name.asc())
        .get()
        .await?;
    let zones = Zone::for_team(&team).await?;

    let accounts: Vec<_> = linked
        .iter()
        .map(|account| {
            let zones: Vec<_> = zones
                .iter()
                .filter(|zone| zone.cloudflare_account_id == account.id)
                .collect();
            json!({ "account": account, "zones": zones })
        })
        .collect();

    let manage = user.can(TeamPolicy::manage, &team).await?;
    let linkable = if manage {
        linkable_accounts(&user, &team)
            .await?
            .into_iter()
            .map(|account| json!({ "id": account.id, "name": account.name }))
            .collect()
    } else {
        Vec::new()
    };

    let can = json!({ "manage": manage });

    Ok(inertia::render(
        "cloudflare/Index",
        props! { team, accounts, linkable, can },
    ))
}

/// Accounts linked to other teams the user manages, which they may also link
/// to this team.
async fn linkable_accounts(user: &User, team: &Team) -> laravel::Result<Vec<CloudflareAccount>> {
    let mut accounts: Vec<CloudflareAccount> = Vec::new();
    let linked: Vec<i64> = team
        .cloudflare_accounts()
        .get()
        .await?
        .iter()
        .map(|account| account.id)
        .collect();

    let memberships = Membership::query()
        .filter(Membership::user_id.eq(user.id))
        .get()
        .await?;

    for membership in memberships {
        if !membership.role.manages_team() || membership.team_id == team.id {
            continue;
        }
        let Some(other) = Team::find(membership.team_id).await? else {
            continue;
        };
        for account in other.cloudflare_accounts().get().await? {
            if !linked.contains(&account.id) && !accounts.iter().any(|a| a.id == account.id) {
                accounts.push(account);
            }
        }
    }

    accounts.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(accounts)
}

#[laravel::input]
#[validate(authorize(TeamPolicy::manage, route("team")))]
pub struct ConnectAccount {
    #[validate(required, max_length(80))]
    pub name: String,
    #[transform(lowercase)]
    #[validate(required, regex(r"\A[0-9a-f]{32}\z").message("Paste the 32-character account ID from the account's overview page."))]
    pub cloudflare_id: String,
    #[validate(required, max_length(200))]
    pub api_token: String,
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    team: Team,
    input: ValidRequest<ConnectAccount>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();
    let token = form.api_token.trim();

    if let Some(existing) =
        CloudflareAccount::first_where(CloudflareAccount::cloudflare_id.eq(&form.cloudflare_id))
            .await?
    {
        if existing
            .teams()
            .query()
            .filter(Team::id.eq(team.id))
            .exists()
            .await?
        {
            invalid!(cloudflare_id => "This account is already connected to this team.");
        }
        invalid!(cloudflare_id => "This account is already connected to another team. An admin of that team can link it here.");
    }

    let cloudflare = Cloudflare::new(token);
    if let Err(error) = cloudflare.verify(&form.cloudflare_id).await {
        invalid!(api_token => token_error(&error));
    }
    let zones = match cloudflare.zones(&form.cloudflare_id).await {
        Ok(zones) => zones,
        Err(error) if error.is_forbidden() => {
            invalid!(api_token => "This token can't list the account's zones. Give it the Zone: Read permission.");
        }
        Err(error) => invalid!(api_token => error.to_string()),
    };
    let checks = cloudflare
        .check_permissions(
            &form.cloudflare_id,
            zones.first().map(|zone| zone.id.as_str()),
        )
        .await;

    let account = laravel::db::transaction(async |_| {
        let checks = Json(checks.clone());
        let account = create!(CloudflareAccount {
            name: form.name.trim(),
            cloudflare_id: &form.cloudflare_id,
            api_token: token,
            token_hint: CloudflareAccount::hint(token),
            checks,
            checked_at: Timestamp::now(),
        })
        .await?;
        account.teams().attach(&team).await?;
        store_zones(&account, &zones).await?;
        Ok(account)
    })
    .await?;

    Site::match_zones(&team).await?;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "cloudflare.connected",
        format!("Connected the Cloudflare account {}", account.name),
    )
    .await?;

    inertia::flash(
        "toast",
        format!("Connected {} with {} zones.", account.name, zones.len()),
    )?;

    Ok(redirect!(index, &team))
}

#[laravel::input]
#[validate(authorize(TeamPolicy::manage, route("team")))]
pub struct LinkAccount {
    pub account_id: i64,
}

/// Links an account that another team already uses.
pub async fn link(
    Authenticated(user): Authenticated<User>,
    team: Team,
    input: ValidRequest<LinkAccount>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();

    let Some(account) = linkable_accounts(&user, &team)
        .await?
        .into_iter()
        .find(|account| account.id == form.account_id)
    else {
        invalid!(account_id => "Pick an account from a team you manage.");
    };

    account.teams().attach(&team).await?;
    Site::match_zones(&team).await?;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "cloudflare.linked",
        format!("Linked the Cloudflare account {}", account.name),
    )
    .await?;

    inertia::flash("toast", format!("Linked {}.", account.name))?;

    Ok(redirect!(index, &team))
}

#[laravel::input]
#[validate(authorize(TeamPolicy::manage, route("team")))]
pub struct ReplaceToken {
    #[validate(required, max_length(200))]
    pub api_token: String,
}

/// Replaces the account's API token, for example after rotating it.
pub async fn update(
    Authenticated(user): Authenticated<User>,
    team: Team,
    mut cloudflare_account: CloudflareAccount,
    input: ValidRequest<ReplaceToken>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();
    let token = form.api_token.trim();
    let account_id = cloudflare_account.cloudflare_id.clone();

    let cloudflare = Cloudflare::new(token);
    if let Err(error) = cloudflare.verify(&account_id).await {
        invalid!(api_token => token_error(&error));
    }
    if let Err(error) = cloudflare.zones(&account_id).await {
        invalid!(api_token => match error.is_forbidden() {
            true => "This token can't list the account's zones. Give it the Zone: Read permission.".to_owned(),
            false => error.to_string(),
        });
    }

    let token_hint = CloudflareAccount::hint(token);
    update!(cloudflare_account {
        api_token: token,
        token_hint
    })
    .await?;

    let message = match refresh(&cloudflare_account).await? {
        Ok(_) => "Token saved.".to_owned(),
        Err(error) => format!("Token saved, but the zones didn't refresh. {error}"),
    };

    AuditLog::record(
        &request,
        team.id,
        &user,
        "cloudflare.token_replaced",
        format!("Replaced the API token for {}", cloudflare_account.name),
    )
    .await?;

    inertia::flash("toast", message)?;

    Ok(redirect!(index, &team))
}

/// Pulls the account's zones again and re-runs the permission check.
pub async fn sync(
    user: Authenticated<User>,
    team: Team,
    cloudflare_account: CloudflareAccount,
) -> laravel::Result<Redirect> {
    user.authorize(TeamPolicy::manage, &team).await?;

    let message = match refresh(&cloudflare_account).await? {
        Ok(count) => format!("Found {count} zones in {}.", cloudflare_account.name),
        Err(error) => format!("Couldn't refresh {}. {error}", cloudflare_account.name),
    };

    inertia::flash("toast", message)?;

    Ok(redirect!(index, &team))
}

/// Unlinks the account from the team. Once no team uses it, Supernova forgets
/// the account and its token.
pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    team: Team,
    cloudflare_account: CloudflareAccount,
    request: Request,
) -> laravel::Result<Redirect> {
    user.authorize(TeamPolicy::manage, &team).await?;

    let name = cloudflare_account.name.clone();

    laravel::db::transaction(async |_| {
        cloudflare_account.teams().detach(&team).await?;
        if cloudflare_account.teams().count().await? == 0 {
            cloudflare_account.clone().delete().await?;
        }
        Ok(())
    })
    .await?;

    Site::match_zones(&team).await?;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "cloudflare.disconnected",
        format!("Disconnected the Cloudflare account {name}"),
    )
    .await?;

    inertia::flash("toast", format!("Disconnected {name}."))?;

    Ok(redirect!(index, &team))
}

/// Syncs zones and permission checks, then re-matches the sites of every team
/// that uses the account. The outer error is a database failure; the inner
/// one is Cloudflare's.
async fn refresh(account: &CloudflareAccount) -> laravel::Result<cloudflare::Result<usize>> {
    let cloudflare = account.client();
    let zones = match cloudflare.zones(&account.cloudflare_id).await {
        Ok(zones) => zones,
        Err(error) => return Ok(Err(error)),
    };
    let checks = cloudflare
        .check_permissions(
            &account.cloudflare_id,
            zones.first().map(|zone| zone.id.as_str()),
        )
        .await;

    let mut account = account.clone();
    let checks = Json(checks);
    update!(account {
        checks,
        checked_at: Timestamp::now()
    })
    .await?;
    store_zones(&account, &zones).await?;

    for team in account.teams().get().await? {
        Site::match_zones(&team).await?;
    }

    Ok(Ok(zones.len()))
}

/// Makes the account's stored zones match Cloudflare's list.
async fn store_zones(
    account: &CloudflareAccount,
    zones: &[cloudflare::ZoneInfo],
) -> laravel::Result<()> {
    for zone in zones {
        Zone::update_or_create(
            Zone::cloudflare_id.eq(&zone.id),
            create!(Zone {
                cloudflare_account_id: account.id,
                name: &zone.name,
                status: &zone.status,
                ..
            }),
        )
        .await?;
    }

    let ids: Vec<String> = zones.iter().map(|zone| zone.id.clone()).collect();
    Zone::query()
        .filter(Zone::cloudflare_account_id.eq(account.id))
        .filter(Zone::cloudflare_id.is_not_in(&ids))
        .delete()
        .await?;

    Ok(())
}

fn token_error(error: &cloudflare::Error) -> String {
    match error {
        cloudflare::Error::Api { status: 400 | 401 | 403, .. } => {
            "Cloudflare didn't accept this token. Check that you copied all of it and that it hasn't expired.".to_owned()
        }
        other => other.to_string(),
    }
}
