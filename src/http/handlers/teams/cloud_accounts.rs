//! Connecting Cloudflare accounts to a team. Each account is stored once with
//! its API token, and linked to every team that uses it.

use futures_util::future::{join, join_all};
use laravel::db::Json;
use laravel::inertia::{self, Page, props};
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::validation::{ValidRequest, invalid};
use serde_json::json;

use crate::cloud::{self, Check, Cloud, ZoneInfo};
use crate::cloudflare;
use crate::http::handlers::setup;
use crate::models::{
    AuditLog, CloudAccount, CloudProvider, Membership, Site, Team, TeamPolicy, User, Zone,
};
use crate::this_server;

pub async fn index(user: Authenticated<User>, team: Team) -> laravel::Result<Page> {
    user.authorize(TeamPolicy::view, &team).await?;

    let linked = team
        .cloud_accounts()
        .query()
        .filter(CloudAccount::provider.ne(CloudProvider::ThisServer))
        .order_by(CloudAccount::name.asc())
        .get()
        .await?;
    let zones = Zone::for_team(&team).await?;

    let manage = user.can(TeamPolicy::manage, &team).await?;

    // Domains this server answers for itself, when it can or once did.
    let own = this_server::account(&team).await?.map(|account| account.id);
    let domains: Vec<&Zone> = zones
        .iter()
        .filter(|zone| Some(zone.account_id) == own)
        .collect();
    let address = this_server::address();
    let server = (address.is_some() || !domains.is_empty())
        .then(|| json!({ "address": address, "domains": domains }));

    let accounts: Vec<_> = linked
        .iter()
        .map(|account| {
            let zones: Vec<_> = zones
                .iter()
                .filter(|zone| zone.account_id == account.id)
                .collect();
            json!({ "account": account, "zones": zones })
        })
        .collect();
    // By account ID, asked of Cloudflare after the page has rendered, all
    // accounts at once.
    let tunnels = inertia::defer(async move || {
        let summaries = join_all(linked.iter().map(|account| async move {
            (
                account.id.to_string(),
                tunnel_summary(account, manage).await,
            )
        }))
        .await;
        Ok::<_, laravel::Error>(serde_json::Value::Object(summaries.into_iter().collect()))
    });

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
    let permissions = cloudflare::PERMISSIONS;

    Ok(inertia::render(
        "cloudflare/Index",
        props! { team, accounts, server, linkable, can, permissions, tunnels => tunnels },
    ))
}

/// The account's tunnel, its health and its routes, read live from
/// Cloudflare. Without a tunnel, admins get the account's tunnels to pick from.
async fn tunnel_summary(account: &CloudAccount, manage: bool) -> serde_json::Value {
    let link = account.origin_link();

    let Some(tunnel_id) = &account.tunnel_id else {
        if !manage {
            return json!(null);
        }
        return match link.available().await {
            Ok(tunnels) => json!({
                "available": tunnels
                    .iter()
                    .map(|t| json!({ "id": t.id, "name": t.name, "status": t.status }))
                    .collect::<Vec<_>>(),
            }),
            Err(error) => json!({ "available": [], "error": error.to_string() }),
        };
    };

    let (tunnel, routes) = join(link.find(tunnel_id), link.routes(tunnel_id)).await;

    let error = tunnel
        .as_ref()
        .err()
        .or(routes.as_ref().err())
        .map(|error| error.to_string());

    json!({
        "id": tunnel_id,
        "name": account.tunnel_name,
        "status": tunnel.as_ref().map(|t| t.status.clone()).unwrap_or_else(|_| "unknown".into()),
        "connections": tunnel.as_ref().map(|t| t.connections).unwrap_or(0),
        "managed": tunnel.as_ref().map(|t| t.managed).unwrap_or(true),
        "routes": routes.unwrap_or_default(),
        "error": error,
    })
}

#[laravel::input]
#[validate(authorize(TeamPolicy::manage, route("team")))]
pub struct UseTunnel {
    /// An existing tunnel's ID, or none to create one.
    #[transform(lowercase)]
    #[validate(regex(r"\A[0-9a-f-]{36}\z").message("Pick a tunnel from the list."))]
    pub tunnel_id: Option<String>,
}

/// Picks the tunnel that carries the account's droplet-hosted sites: an
/// existing one, or a new one.
pub async fn set_tunnel(
    Authenticated(user): Authenticated<User>,
    team: Team,
    mut cloud_account: CloudAccount,
    input: ValidRequest<UseTunnel>,
) -> laravel::Result<Redirect> {
    in_a_cloud(&cloud_account)?;
    let (form, request) = input.into_parts();
    let link = cloud_account.origin_link();

    let tunnel = match form.tunnel_id.filter(|id| !id.is_empty()) {
        Some(id) => link.find(&id).await,
        None => match link.available().await {
            Ok(taken) => link.create(&free_name(&taken)).await,
            Err(error) => Err(error),
        },
    };
    let tunnel = match tunnel {
        Ok(tunnel) => tunnel,
        Err(error) => invalid!(tunnel_id => error.to_string()),
    };

    update!(cloud_account {
        tunnel_id: &tunnel.id,
        tunnel_name: &tunnel.name,
    })
    .await?;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "cloudflare.tunnel_set",
        format!("Set {}'s tunnel to {}", cloud_account.name, tunnel.name),
    )
    .await?;

    inertia::flash(
        "toast",
        format!(
            "{} now uses the tunnel {}.",
            cloud_account.name, tunnel.name
        ),
    )?;

    Ok(redirect!(index, &team))
}

/// A name for a new tunnel: "supernova", or "supernova-2" and so on, because
/// Cloudflare refuses a name the account already uses. The dashboard's own
/// tunnel is often the first.
fn free_name(taken: &[cloud::LinkInfo]) -> String {
    let used = |name: &str| taken.iter().any(|tunnel| tunnel.name == name);
    let mut name = "supernova".to_string();
    let mut number = 2;
    while used(&name) {
        name = format!("supernova-{number}");
        number += 1;
    }
    name
}

/// Stops using the tunnel. The tunnel itself stays in Cloudflare.
pub async fn forget_tunnel(
    Authenticated(user): Authenticated<User>,
    team: Team,
    mut cloud_account: CloudAccount,
    request: Request,
) -> laravel::Result<Redirect> {
    in_a_cloud(&cloud_account)?;
    user.authorize(TeamPolicy::manage, &team).await?;

    let name = cloud_account.tunnel_name.clone().unwrap_or_default();
    update!(cloud_account {
        tunnel_id: None::<String>,
        tunnel_name: None::<String>,
    })
    .await?;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "cloudflare.tunnel_forgotten",
        format!("Stopped using the tunnel {name} for {}", cloud_account.name),
    )
    .await?;

    Ok(redirect!(index, &team))
}

#[laravel::input]
#[validate(authorize(TeamPolicy::manage, route("team")))]
pub struct RouteForm {
    #[transform(lowercase)]
    #[validate(required, max_length(253), regex(r"\A([a-z0-9]([a-z0-9-]*[a-z0-9])?\.)+[a-z]{2,}\z").message("Enter a hostname like app.example.com."))]
    pub hostname: String,
    /// Where cloudflared sends the traffic, as seen from the droplet's
    /// Docker network, such as http://app:8000.
    #[validate(required, max_length(200), regex(r"\A(https?://[A-Za-z0-9._-]+(:[0-9]{1,5})?/?|http_status:[0-9]{3})\z").message("Enter a service like http://app:8000."))]
    pub service: String,
}

/// Sends a hostname in one of the account's zones through its tunnel.
pub async fn add_route(
    Authenticated(user): Authenticated<User>,
    team: Team,
    cloud_account: CloudAccount,
    input: ValidRequest<RouteForm>,
) -> laravel::Result<Redirect> {
    in_a_cloud(&cloud_account)?;
    let (form, request) = input.into_parts();
    let Some(tunnel_id) = &cloud_account.tunnel_id else {
        invalid!(hostname => "Pick a tunnel for this account first.");
    };
    let zone = zone_for(&cloud_account, &form.hostname).await?;
    let Some(zone) = zone else {
        invalid!(hostname => format!("None of {}'s zones covers this hostname.", cloud_account.name));
    };

    if let Err(error) = cloud_account
        .origin_link()
        .add_route(tunnel_id, &zone.external_id, &form.hostname, &form.service)
        .await
    {
        invalid!(hostname => error.to_string());
    }
    crate::dns_drift::refresh(&zone, &cloud_account, &[&form.hostname]).await;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "cloudflare.route_added",
        format!(
            "Routed {} through the tunnel to {}",
            form.hostname, form.service
        ),
    )
    .await?;

    inertia::flash(
        "toast",
        format!("{} now goes through the tunnel.", form.hostname),
    )?;

    Ok(redirect!(index, &team))
}

#[laravel::query]
pub struct RouteQuery {
    hostname: String,
}

pub async fn remove_route(
    Authenticated(user): Authenticated<User>,
    team: Team,
    cloud_account: CloudAccount,
    Query(query): Query<RouteQuery>,
    request: Request,
) -> laravel::Result<Redirect> {
    in_a_cloud(&cloud_account)?;
    user.authorize(TeamPolicy::manage, &team).await?;
    let hostname = query.hostname.to_ascii_lowercase();

    let (Some(tunnel_id), Some(zone)) = (
        cloud_account.tunnel_id.as_deref(),
        zone_for(&cloud_account, &hostname).await?,
    ) else {
        return Err(laravel::abort(404));
    };

    if let Err(error) = cloud_account
        .origin_link()
        .remove_route(tunnel_id, &zone.external_id, &hostname)
        .await
    {
        inertia::flash("toast", format!("Couldn't remove the route. {error}"))?;
        return Ok(redirect!(index, &team));
    }
    crate::dns_drift::refresh(&zone, &cloud_account, &[&hostname]).await;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "cloudflare.route_removed",
        format!("Stopped routing {hostname} through the tunnel"),
    )
    .await?;

    inertia::flash("toast", format!("Removed the route for {hostname}."))?;

    Ok(redirect!(index, &team))
}

/// The account's zone that covers `hostname`.
async fn zone_for(account: &CloudAccount, hostname: &str) -> laravel::Result<Option<Zone>> {
    let zones = Zone::query()
        .filter(Zone::account_id.eq(account.id))
        .get()
        .await?;
    Ok(Zone::best_match(&zones, hostname).cloned())
}

/// Accounts linked to other teams the user manages, which they may also link
/// to this team.
async fn linkable_accounts(user: &User, team: &Team) -> laravel::Result<Vec<CloudAccount>> {
    let mut accounts: Vec<CloudAccount> = Vec::new();
    let linked: Vec<i64> = team
        .cloud_accounts()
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
        for account in other.cloud_accounts().get().await? {
            // A team's own domains stay its own.
            if account.provider == CloudProvider::ThisServer {
                continue;
            }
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
        CloudAccount::first_where(CloudAccount::external_id.eq(&form.cloudflare_id)).await?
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

    let provider = CloudProvider::Cloudflare;
    let cloud = Cloud::new(provider, &form.cloudflare_id, token);
    if let Err(error) = cloud.verify().await {
        invalid!(api_token => token_error(&error));
    }
    let zones = match cloud.zones().await {
        Ok(zones) => zones,
        Err(error) if error.is_forbidden() => {
            invalid!(api_token => "This token can't list the account's zones. Give it the Zone: Read permission.");
        }
        Err(error) => invalid!(api_token => error.to_string()),
    };
    let checks = cloud.check_permissions(cloud::zone_to_test(&zones)).await;

    let account = laravel::db::transaction(async |_| {
        let checks = Json(checks.clone());
        let account = create!(CloudAccount {
            name: form.name.trim(),
            provider,
            external_id: &form.cloudflare_id,
            api_token: token,
            token_hint: CloudAccount::hint(token),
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
        format!(
            "Connected {} with {} zones.{}",
            account.name,
            zones.len(),
            missing_note(&checks)
        ),
    )?;

    setup::or(redirect!(index, &team), &user).await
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
    mut cloud_account: CloudAccount,
    input: ValidRequest<ReplaceToken>,
) -> laravel::Result<Redirect> {
    in_a_cloud(&cloud_account)?;
    let (form, request) = input.into_parts();
    let token = form.api_token.trim();

    let cloud = Cloud::new(cloud_account.provider, &cloud_account.external_id, token);
    if let Err(error) = cloud.verify().await {
        invalid!(api_token => token_error(&error));
    }
    if let Err(error) = cloud.zones().await {
        invalid!(api_token => match error.is_forbidden() {
            true => "This token can't list the account's zones. Give it the Zone: Read permission.".to_owned(),
            false => error.to_string(),
        });
    }

    let token_hint = CloudAccount::hint(token);
    update!(cloud_account {
        api_token: token,
        token_hint
    })
    .await?;

    let message = match refresh(&cloud_account).await? {
        Ok(synced) => format!("Token saved.{}", missing_note(&synced.checks)),
        Err(error) => format!("Token saved, but the zones didn't refresh. {error}"),
    };

    AuditLog::record(
        &request,
        team.id,
        &user,
        "cloudflare.token_replaced",
        format!("Replaced the API token for {}", cloud_account.name),
    )
    .await?;

    inertia::flash("toast", message)?;

    Ok(redirect!(index, &team))
}

/// Pulls the account's zones again and re-runs the permission check.
pub async fn sync(
    user: Authenticated<User>,
    team: Team,
    cloud_account: CloudAccount,
) -> laravel::Result<Redirect> {
    in_a_cloud(&cloud_account)?;
    user.authorize(TeamPolicy::manage, &team).await?;

    let message = match refresh(&cloud_account).await? {
        Ok(synced) => format!(
            "Found {} zones in {}.{}",
            synced.zones,
            cloud_account.name,
            missing_note(&synced.checks)
        ),
        Err(error) => format!("Couldn't refresh {}. {error}", cloud_account.name),
    };

    inertia::flash("toast", message)?;

    Ok(redirect!(index, &team))
}

/// Unlinks the account from the team. Once no team uses it, Supernova forgets
/// the account and its token.
pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    team: Team,
    cloud_account: CloudAccount,
    request: Request,
) -> laravel::Result<Redirect> {
    in_a_cloud(&cloud_account)?;
    user.authorize(TeamPolicy::manage, &team).await?;

    let name = cloud_account.name.clone();

    laravel::db::transaction(async |_| {
        cloud_account.teams().detach(&team).await?;
        if cloud_account.teams().count().await? == 0 {
            cloud_account.clone().delete().await?;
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

/// What a refresh found.
pub struct Synced {
    pub zones: usize,
    pub checks: Vec<Check>,
}

/// Refreshes every account, so a permission taken off a token, or one a new
/// Supernova release needs, shows up without anyone asking. One account's
/// failure doesn't stop the others.
pub async fn refresh_all() -> laravel::Result<()> {
    let accounts = CloudAccount::query()
        .filter(CloudAccount::provider.ne(CloudProvider::ThisServer))
        .get()
        .await?;
    for account in accounts {
        match refresh(&account).await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => {
                tracing::warn!(account = %account.name, %error, "couldn't refresh a cloud account")
            }
            Err(error) => {
                tracing::warn!(account = %account.name, %error, "couldn't save a cloud account's refresh")
            }
        }
    }

    Ok(())
}

/// Names the missing permissions at the end of a toast.
fn missing_note(checks: &[Check]) -> String {
    match cloud::missing(checks).as_slice() {
        [] => String::new(),
        missing => format!(" Its token is missing {}.", missing.join(", ")),
    }
}

/// Syncs zones and permission checks, then re-matches the sites of every team
/// that uses the account. The outer error is a database failure; the inner
/// one is the provider's.
pub async fn refresh(account: &CloudAccount) -> laravel::Result<cloud::Result<Synced>> {
    let cloud = account.cloud();
    let zones = match cloud.zones().await {
        Ok(zones) => zones,
        Err(error) => return Ok(Err(error)),
    };
    let checks = cloud.check_permissions(cloud::zone_to_test(&zones)).await;

    let mut account = account.clone();
    let synced = Synced {
        zones: zones.len(),
        checks: checks.clone(),
    };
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

    Ok(Ok(synced))
}

/// 404s for the account that only holds this server's own domains: it has no
/// token, tunnel or zones to fetch.
fn in_a_cloud(account: &CloudAccount) -> laravel::Result<()> {
    match account.provider {
        CloudProvider::ThisServer => Err(laravel::abort(404)),
        CloudProvider::Cloudflare => Ok(()),
    }
}

/// Makes the account's stored zones match Cloudflare's list.
async fn store_zones(account: &CloudAccount, zones: &[ZoneInfo]) -> laravel::Result<()> {
    for zone in zones {
        Zone::update_or_create(
            Zone::external_id.eq(&zone.id),
            create!(Zone {
                account_id: account.id,
                name: &zone.name,
                status: &zone.status,
                ..
            }),
        )
        .await?;
    }

    let ids: Vec<String> = zones.iter().map(|zone| zone.id.clone()).collect();
    Zone::query()
        .filter(Zone::account_id.eq(account.id))
        .filter(Zone::external_id.is_not_in(&ids))
        .delete()
        .await?;

    Ok(())
}

fn token_error(error: &cloud::Error) -> String {
    match error {
        cloud::Error::Refused {
            provider,
            status: 400 | 401 | 403,
            ..
        } => {
            format!(
                "{} didn't accept this token. Check that you copied all of it and that it hasn't expired.",
                provider.label()
            )
        }
        other => other.to_string(),
    }
}
