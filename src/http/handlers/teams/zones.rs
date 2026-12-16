//! A zone's DNS records, read from and written to Cloudflare. Records aren't
//! stored in Supernova: Cloudflare is the source of truth.

use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::validation::{ValidRequest, invalid};
use serde::Deserialize;
use serde_json::json;

use crate::cloudflare::RecordInput;
use crate::models::{AuditLog, CloudflareAccount, Site, Team, TeamPolicy, User, Zone};

/// The record types the dashboard can create and edit. Others are shown but
/// left to the Cloudflare dashboard.
pub const EDITABLE_TYPES: [&str; 6] = ["A", "AAAA", "CNAME", "TXT", "MX", "NS"];

/// 404s unless the zone's account is linked to the team.
async fn authorize_zone(team: &Team, zone: &Zone) -> laravel::Result<CloudflareAccount> {
    if !zone.belongs_to_team(team).await? {
        return Err(laravel::abort(404));
    }
    CloudflareAccount::find(zone.cloudflare_account_id)
        .await?
        .ok_or_else(|| laravel::abort(404))
}

pub async fn show(user: Authenticated<User>, team: Team, zone: Zone) -> laravel::Result<Page> {
    user.authorize(TeamPolicy::view, &team).await?;
    let account = authorize_zone(&team, &zone).await?;

    let (records, error) = match account.client().dns_records(&zone.cloudflare_id).await {
        Ok(records) => (records, None),
        Err(error) => (Vec::new(), Some(error.to_string())),
    };

    // The account may be shared with other teams; show only this team's sites.
    let projects: Vec<i64> = team.projects().get().await?.iter().map(|p| p.id).collect();
    let sites = Site::query()
        .filter(Site::zone_id.eq(zone.id))
        .filter(Site::project_id.is_in(&projects))
        .order_by(Site::name.asc())
        .get()
        .await?;

    let can = json!({ "edit": user.can(TeamPolicy::manage, &team).await? });
    let account = json!({ "id": account.id, "name": account.name });
    let editable_types = EDITABLE_TYPES;

    Ok(inertia::render(
        "zones/Show",
        props! { team, zone, account, records, error, sites, editable_types, can },
    ))
}

#[laravel::input]
#[validate(authorize(TeamPolicy::manage, route("team")))]
pub struct RecordForm {
    #[transform(uppercase)]
    #[validate(required, one_of("A", "AAAA", "CNAME", "TXT", "MX", "NS"))]
    pub kind: String,
    /// `@` for the zone apex, a subdomain such as `www`, or the full name.
    #[transform(lowercase)]
    #[validate(required, max_length(253), regex(r"\A(@|\*|(\*\.)?[a-z0-9_]([a-z0-9_-]*[a-z0-9_])?(\.[a-z0-9_]([a-z0-9_-]*[a-z0-9_])?)*)\z").message("Enter @, a subdomain such as www, or a full name."))]
    pub name: String,
    #[validate(required, max_length(4096))]
    pub content: String,
    /// Seconds, or 1 for automatic.
    #[validate(between(1, 86400))]
    pub ttl: u32,
    pub proxied: bool,
    #[validate(between(0, 65535))]
    pub priority: Option<u32>,
    #[validate(max_length(100))]
    pub comment: Option<String>,
}

impl RecordForm {
    fn into_input(self, zone: &Zone) -> laravel::Result<RecordInput> {
        let name = match self.name.as_str() {
            "@" => zone.name.clone(),
            name if name == zone.name || name.ends_with(&format!(".{}", zone.name)) => {
                name.to_owned()
            }
            name => format!("{name}.{}", zone.name),
        };

        // Only A, AAAA and CNAME records can go through Cloudflare's proxy.
        let proxied = self.proxied && matches!(self.kind.as_str(), "A" | "AAAA" | "CNAME");
        let priority = match self.kind.as_str() {
            "MX" => match self.priority {
                Some(priority) => Some(priority as u16),
                None => invalid!(priority => "MX records need a priority."),
            },
            _ => None,
        };

        Ok(RecordInput {
            kind: self.kind,
            name,
            content: self.content.trim().to_owned(),
            // Proxied records always use automatic TTL.
            ttl: if proxied { 1 } else { self.ttl },
            proxied,
            priority,
            comment: self.comment.filter(|comment| !comment.trim().is_empty()),
        })
    }
}

#[derive(Deserialize)]
pub struct RecordParams {
    record: String,
}

pub async fn store_record(
    Authenticated(user): Authenticated<User>,
    team: Team,
    zone: Zone,
    input: ValidRequest<RecordForm>,
) -> laravel::Result<Redirect> {
    let account = authorize_zone(&team, &zone).await?;
    let (form, request) = input.into_parts();
    let input = form.into_input(&zone)?;

    let record = match account
        .client()
        .create_dns_record(&zone.cloudflare_id, &input)
        .await
    {
        Ok(record) => record,
        Err(error) => invalid!(content => error.to_string()),
    };

    crate::dns_drift::refresh(&zone, &account, &[&record.id]).await;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "dns.created",
        format!(
            "Added the {} record {} → {}",
            record.kind, record.name, record.content
        ),
    )
    .await?;

    inertia::flash("toast", "Record added.")?;

    Ok(Redirect::back())
}

pub async fn update_record(
    Authenticated(user): Authenticated<User>,
    team: Team,
    zone: Zone,
    Params(params): Params<RecordParams>,
    input: ValidRequest<RecordForm>,
) -> laravel::Result<Redirect> {
    let account = authorize_zone(&team, &zone).await?;
    let (form, request) = input.into_parts();
    let input = form.into_input(&zone)?;

    let record = match account
        .client()
        .update_dns_record(&zone.cloudflare_id, &params.record, &input)
        .await
    {
        Ok(record) => record,
        Err(error) => invalid!(content => error.to_string()),
    };

    crate::dns_drift::refresh(&zone, &account, &[&record.id]).await;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "dns.updated",
        format!(
            "Changed the {} record {} → {}",
            record.kind, record.name, record.content
        ),
    )
    .await?;

    inertia::flash("toast", "Record saved.")?;

    Ok(Redirect::back())
}

pub async fn destroy_record(
    Authenticated(user): Authenticated<User>,
    team: Team,
    zone: Zone,
    Params(params): Params<RecordParams>,
    request: Request,
) -> laravel::Result<Redirect> {
    user.authorize(TeamPolicy::manage, &team).await?;
    let account = authorize_zone(&team, &zone).await?;

    let cloudflare = account.client();
    let deleted = match cloudflare
        .dns_record(&zone.cloudflare_id, &params.record)
        .await
    {
        Ok(record) => cloudflare
            .delete_dns_record(&zone.cloudflare_id, &record.id)
            .await
            .map(|()| record),
        Err(error) => Err(error),
    };
    let record = match deleted {
        Ok(record) => record,
        Err(error) => {
            inertia::flash("toast", format!("Couldn't delete the record. {error}"))?;
            return Ok(Redirect::back());
        }
    };

    crate::dns_drift::refresh(&zone, &account, &[&record.id]).await;

    AuditLog::record(
        &request,
        team.id,
        &user,
        "dns.deleted",
        format!(
            "Deleted the {} record {} → {}",
            record.kind, record.name, record.content
        ),
    )
    .await?;

    inertia::flash("toast", "Record deleted.")?;

    Ok(Redirect::back())
}
