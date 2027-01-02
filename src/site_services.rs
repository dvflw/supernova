//! The services outside Supernova that know something about a site: Umami
//! counts its visitors and Bugsink collects its errors. An admin connects
//! each once, under Settings → Integrations, and a site is then linked to
//! its own Umami site and Bugsink project.

use laravel::db::{self, FromRow, col, values};
use laravel::http::client::{PendingRequest, Response};
use laravel::prelude::*;
use serde::Serialize;
use serde_json::Value;

use crate::models::Site;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Service {
    Umami,
    Bugsink,
}

impl Service {
    pub fn as_str(self) -> &'static str {
        match self {
            Service::Umami => "umami",
            Service::Bugsink => "bugsink",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Service::Umami => "Umami",
            Service::Bugsink => "Bugsink",
        }
    }
}

/// A site's counterpart in a service.
#[derive(Clone, Debug, PartialEq, Serialize, FromRow)]
pub struct Link {
    pub external_id: String,
    pub name: String,
    pub dsn: Option<String>,
    /// The Bugsink it's on. Umami's IDs are unique everywhere.
    pub server: Option<String>,
}

/// One a site can be linked to.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Choice {
    pub id: String,
    pub label: String,
    /// The site's own domain or name is on it.
    pub suggested: bool,
}

pub async fn link(site_id: i64, service: Service) -> laravel::Result<Option<Link>> {
    db::table("site_services")
        .select(["external_id", "name", "dsn", "server"])
        .filter(col("site_id").eq(site_id))
        .filter(col("service").eq(service.as_str()))
        .first()
        .await
}

/// Every link to a service, with its site.
pub async fn all(service: Service) -> laravel::Result<Vec<(i64, Link)>> {
    #[derive(FromRow)]
    struct Row {
        site_id: i64,
        external_id: String,
        name: String,
        dsn: Option<String>,
        server: Option<String>,
    }
    let rows: Vec<Row> = db::table("site_services")
        .select(["site_id", "external_id", "name", "dsn", "server"])
        .filter(col("service").eq(service.as_str()))
        .get()
        .await?;
    let link = |row: Row| Link {
        external_id: row.external_id,
        name: row.name,
        dsn: row.dsn,
        server: row.server,
    };
    Ok(rows
        .into_iter()
        .map(|row| (row.site_id, link(row)))
        .collect())
}

/// Links the site, in place of any earlier link.
pub async fn save(site_id: i64, service: Service, link: &Link) -> laravel::Result<()> {
    let now = laravel::now().timestamp();
    db::table("site_services")
        .upsert(
            [values! {
                site_id: site_id,
                service: service.as_str(),
                external_id: link.external_id.as_str(),
                name: link.name.as_str(),
                dsn: link.dsn.clone(),
                server: link.server.clone(),
                created_at: now,
                updated_at: now,
            }],
            ["site_id", "service"],
            ["external_id", "name", "dsn", "server", "updated_at"],
        )
        .await?;
    Ok(())
}

/// Forgets the link. What the service has stays there.
pub async fn unlink(site_id: i64, service: Service) -> laravel::Result<()> {
    db::table("site_services")
        .filter(col("site_id").eq(site_id))
        .filter(col("service").eq(service.as_str()))
        .delete()
        .await?;
    Ok(())
}

/// What the site is called in a service: its domain, or its name until it
/// has one.
pub(crate) fn name_of(site: &Site) -> &str {
    site.domain.as_deref().unwrap_or(&site.name)
}

/// A name or domain without what people leave out or add.
pub(crate) fn bare(name: &str) -> String {
    let name = name.trim().to_lowercase();
    name.strip_prefix("www.")
        .map(str::to_string)
        .unwrap_or(name)
}

/// Sends a request to a service and reads its JSON, or says what went wrong
/// in a sentence someone can act on.
pub(crate) async fn ask(service: &str, request: PendingRequest) -> Result<Value, String> {
    let response: Response =
        request
            .accept_json()
            .timeout(15.seconds())
            .await
            .map_err(|error| match error.is_timeout() {
                true => format!("{service} didn't answer within 15 seconds."),
                false => format!("Couldn't reach {service}."),
            })?;
    match response.status().as_u16() {
        200..=299 => response
            .json()
            .map_err(|_| format!("That address answered, but not like {service}'s API.")),
        401 | 403 => Err(format!(
            "{service} didn't accept the key, or the key isn't allowed to do this."
        )),
        404 => Err(format!("{service} has nothing there (HTTP 404).")),
        status => Err(format!("{service} answered HTTP {status}.")),
    }
}
