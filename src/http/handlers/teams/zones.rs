//! A zone's DNS records, read from and written to Cloudflare. Records aren't
//! stored in Supernova: Cloudflare is the source of truth.

use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::validation::{ValidRequest, invalid};
use serde::Deserialize;
use serde_json::json;

use crate::cloudflare::RecordInput;
use crate::edge_policy::{self, Part};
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

    // Asked of Cloudflare after the page has rendered.
    let (client, zone_id) = (account.client(), zone.cloudflare_id.clone());
    let dns = inertia::defer(async move || {
        Ok::<_, laravel::Error>(match client.dns_records(&zone_id).await {
            Ok(records) => json!({ "records": records, "error": null }),
            Err(error) => json!({ "records": [], "error": error.to_string() }),
        })
    })
    .group("dns");

    // The account may be shared with other teams; show only this team's sites.
    let projects: Vec<i64> = team.projects().get().await?.iter().map(|p| p.id).collect();
    let sites = Site::query()
        .filter(Site::zone_id.eq(zone.id))
        .filter(Site::project_id.is_in(&projects))
        .order_by(Site::name.asc())
        .get()
        .await?;

    let can = json!({ "edit": user.can(TeamPolicy::manage, &team).await? });

    // Five Cloudflare calls, made at once after the page has rendered.
    let cloudflare = account.client();
    let for_edge = zone.clone();
    let edge = inertia::defer(async move || edge_policy::state(&for_edge, &cloudflare).await);

    let account = json!({ "id": account.id, "name": account.name });
    let editable_types = EDITABLE_TYPES;

    Ok(inertia::render(
        "zones/Show",
        props! { team, zone, account, dns => dns, sites, editable_types, can, edge => edge },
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
        if self.kind == "MX" && self.priority.is_none() {
            invalid!(priority => "MX records need a priority.");
        }
        Ok(record_input(
            zone,
            self.kind,
            &self.name,
            &self.content,
            self.ttl,
            self.proxied,
            self.priority,
            self.comment,
        ))
    }
}

/// What Cloudflare is sent for a record, from fields already checked (an
/// MX record has its priority). `name` is `@`, a subdomain or a full name.
#[allow(clippy::too_many_arguments)]
pub fn record_input(
    zone: &Zone,
    kind: String,
    name: &str,
    content: &str,
    ttl: u32,
    proxied: bool,
    priority: Option<u32>,
    comment: Option<String>,
) -> RecordInput {
    let name = match name {
        "@" => zone.name.clone(),
        name if name == zone.name || name.ends_with(&format!(".{}", zone.name)) => name.to_owned(),
        name => format!("{name}.{}", zone.name),
    };
    // Only A, AAAA and CNAME records can go through Cloudflare's proxy.
    let proxied = proxied && matches!(kind.as_str(), "A" | "AAAA" | "CNAME");
    let priority = match kind.as_str() {
        "MX" => priority.map(|priority| priority as u16),
        _ => None,
    };
    RecordInput {
        kind,
        name,
        content: content.trim().to_owned(),
        // Proxied records always use automatic TTL.
        ttl: if proxied { 1 } else { ttl },
        proxied,
        priority,
        comment: comment.filter(|comment| !comment.trim().is_empty()),
    }
}

pub const RECORD_KINDS: [&str; 6] = ["A", "AAAA", "CNAME", "TXT", "MX", "NS"];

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

/// Deletes a record, returning what it was (for the audit log), and
/// refreshes the drift snapshot.
pub async fn delete_record(
    zone: &Zone,
    account: &CloudflareAccount,
    record_id: &str,
) -> Result<crate::cloudflare::DnsRecord, String> {
    let cloudflare = account.client();
    let record = cloudflare
        .dns_record(&zone.cloudflare_id, record_id)
        .await
        .map_err(|error| error.to_string())?;
    cloudflare
        .delete_dns_record(&zone.cloudflare_id, &record.id)
        .await
        .map_err(|error| error.to_string())?;
    crate::dns_drift::refresh(zone, account, &[&record.id]).await;
    Ok(record)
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

    let record = match delete_record(&zone, &account, &params.record).await {
        Ok(record) => record,
        Err(error) => {
            inertia::flash("toast", format!("Couldn't delete the record. {error}"))?;
            return Ok(Redirect::back());
        }
    };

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

#[derive(Deserialize)]
pub struct PartParams {
    part: String,
}

#[laravel::input]
#[validate(authorize(TeamPolicy::manage, route("team")))]
pub struct EdgeSwitch {
    pub on: bool,
}

/// Applies (on) or removes (off) Supernova's rules for one part of the edge
/// policy, keeping the zone's other rules.
pub async fn set_edge_part(
    Authenticated(user): Authenticated<User>,
    team: Team,
    zone: Zone,
    Params(params): Params<PartParams>,
    input: ValidRequest<EdgeSwitch>,
) -> laravel::Result<Redirect> {
    let account = authorize_zone(&team, &zone).await?;
    let part = Part::from_key(&params.part).ok_or_else(|| laravel::abort(404))?;
    let (form, request) = input.into_parts();

    if let Err(error) = edge_policy::write(&zone, &account.client(), part, form.on).await {
        inertia::flash(
            "toast",
            format!("Couldn't change {}. {error}", part.label()),
        )?;
        return Ok(Redirect::back());
    }

    let (action, description) = if form.on {
        (
            "edge.applied",
            format!("Applied the {} edge rules to {}", part.label(), zone.name),
        )
    } else {
        (
            "edge.removed",
            format!("Removed the {} edge rules from {}", part.label(), zone.name),
        )
    };
    AuditLog::record(&request, team.id, &user, action, description).await?;

    inertia::flash(
        "toast",
        if form.on {
            "Rules applied."
        } else {
            "Rules removed."
        },
    )?;

    Ok(Redirect::back())
}

/// Turns Under Attack mode on or off for the zone.
pub async fn set_under_attack(
    Authenticated(user): Authenticated<User>,
    team: Team,
    mut zone: Zone,
    input: ValidRequest<EdgeSwitch>,
) -> laravel::Result<Redirect> {
    let account = authorize_zone(&team, &zone).await?;
    let (form, request) = input.into_parts();

    if let Err(error) = edge_policy::set_under_attack(&mut zone, &account.client(), form.on).await {
        inertia::flash(
            "toast",
            format!("Couldn't change Under Attack mode. {error}"),
        )?;
        return Ok(Redirect::back());
    }

    let state = if form.on { "on" } else { "off" };
    AuditLog::record(
        &request,
        team.id,
        &user,
        "edge.under_attack",
        format!("Turned Under Attack mode {state} for {}", zone.name),
    )
    .await?;

    inertia::flash("toast", format!("Under Attack mode is {state}."))?;

    Ok(Redirect::back())
}

/// Turns Bot Fight Mode on or off for the zone.
pub async fn set_bot_fight_mode(
    Authenticated(user): Authenticated<User>,
    team: Team,
    zone: Zone,
    input: ValidRequest<EdgeSwitch>,
) -> laravel::Result<Redirect> {
    let account = authorize_zone(&team, &zone).await?;
    let (form, request) = input.into_parts();

    if let Err(error) = account
        .client()
        .set_bot_fight_mode(&zone.cloudflare_id, form.on)
        .await
    {
        let error = edge_policy::explain(&error, "Bot Management: Edit");
        inertia::flash("toast", format!("Couldn't change Bot Fight Mode. {error}"))?;
        return Ok(Redirect::back());
    }

    let state = if form.on { "on" } else { "off" };
    AuditLog::record(
        &request,
        team.id,
        &user,
        "edge.bot_fight_mode",
        format!("Turned Bot Fight Mode {state} for {}", zone.name),
    )
    .await?;

    inertia::flash("toast", format!("Bot Fight Mode is {state}."))?;

    Ok(Redirect::back())
}
