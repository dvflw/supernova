//! Domains this server answers for itself (`crate::this_server`): adding
//! one, the DNS records its owner has to set, and removing it.

use laravel::db::{self, col};
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::validation::{ValidRequest, invalid};
use serde_json::json;

use crate::http::handlers::setup;
use crate::models::{AuditLog, CloudAccount, CloudProvider, Site, Team, TeamPolicy, User, Zone};
use crate::this_server;

#[laravel::input]
#[validate(authorize(TeamPolicy::manage, route("team")))]
pub struct DomainForm {
    #[transform(lowercase)]
    #[validate(required, max_length(253), regex(r"\A([a-z0-9]([a-z0-9-]*[a-z0-9])?\.)+[a-z]{2,}\z").message("Enter a domain like example.com."))]
    pub domain: String,
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    team: Team,
    input: ValidRequest<DomainForm>,
) -> laravel::Result<Redirect> {
    let (form, request) = input.into_parts();
    if this_server::address().is_none() {
        invalid!(domain => "This server doesn't answer the internet directly. Set PUBLIC_IP in its .env first.");
    }
    let zone = match this_server::add_domain(&team, &form.domain).await? {
        Ok(zone) => zone,
        Err(why) => invalid!(domain => why),
    };

    AuditLog::record(
        &request,
        team.id,
        &user,
        "domain.added",
        format!("Added the domain {} to this server", zone.name),
    )
    .await?;

    inertia::flash(
        "toast",
        format!("Added {}. Point its DNS here next.", zone.name),
    )?;
    setup::or(redirect!(super::zones::show, &team, &zone), &user).await
}

/// The domain's page: its sites, and the records that point them here.
pub async fn page(user: Authenticated<User>, team: Team, zone: Zone) -> laravel::Result<Page> {
    let sites = sites(&zone).await?;
    let address = this_server::address();

    // Asked of public DNS after the page has rendered.
    let mut hostnames = hostnames(&zone, &sites).await?;
    if hostnames.is_empty() {
        hostnames.push(zone.name.clone());
    }
    let records = inertia::defer(async move || {
        Ok::<_, laravel::Error>(match address {
            Some(address) => this_server::check(&hostnames, address).await,
            None => Vec::new(),
        })
    });

    let can = json!({ "edit": user.can(TeamPolicy::manage, &team).await? });
    let record_type = address.map(this_server::record_type);

    Ok(inertia::render(
        "zones/Server",
        props! { team, zone, sites, address, record_type, can, records => records },
    ))
}

/// Forgets a domain that no site uses. Its DNS stays as it is.
pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    team: Team,
    zone: Zone,
    request: Request,
) -> laravel::Result<Redirect> {
    user.authorize(TeamPolicy::manage, &team).await?;
    let account = CloudAccount::find_or_fail(zone.account_id).await?;
    if account.provider != CloudProvider::ThisServer || !zone.belongs_to_team(&team).await? {
        return Err(laravel::abort(404));
    }

    if let Some(site) = sites(&zone).await?.first() {
        inertia::flash(
            "toast",
            format!(
                "{} still uses {}. Give it another domain or delete it first.",
                site.name, zone.name
            ),
        )?;
        return Ok(Redirect::back());
    }
    let name = zone.name.clone();
    zone.delete().await?;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "domain.removed",
        format!("Removed the domain {name} from this server"),
    )
    .await?;

    inertia::flash("toast", format!("Removed {name}."))?;
    Ok(redirect!(super::cloud_accounts::index, &team))
}

/// Every hostname in the domain that this server should be reached at: the
/// sites' own, the ones that redirect to a site, and open previews.
async fn hostnames(zone: &Zone, sites: &[Site]) -> laravel::Result<Vec<String>> {
    let mut hostnames: Vec<String> = sites
        .iter()
        .filter(|site| !site.hosted_elsewhere)
        .filter_map(|site| site.domain.clone())
        .collect();
    let redirects: Vec<String> = db::table("site_redirects")
        .filter(col("hostname").eq(&zone.name) | col("hostname").like(format!("%.{}", zone.name)))
        .pluck("hostname")
        .await?;
    let previews: Vec<String> = db::table("site_hosts")
        .filter(col("zone_id").eq(&zone.external_id))
        .filter(col("pull_request").is_not_null())
        .filter(col("retired_at").is_null())
        .pluck("hostname")
        .await?;
    hostnames.extend(redirects);
    hostnames.extend(previews);
    hostnames.sort();
    hostnames.dedup();
    Ok(hostnames)
}

async fn sites(zone: &Zone) -> laravel::Result<Vec<Site>> {
    Site::query()
        .filter(Site::zone_id.eq(zone.id))
        .order_by(Site::name.asc())
        .get()
        .await
}
