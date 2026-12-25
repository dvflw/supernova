//! A small client for DigitalOcean's DNS: the domains in an account and
//! their records. A domain has no ID there, so its name is its ID here.

use laravel::http::client::{self, PendingRequest};
use laravel::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::cloud::{Check, DnsRecord, Error, RecordInput, Result, ZoneInfo};
use crate::cloudflare::Permission;
use crate::models::CloudProvider;

pub const API: &str = "https://api.digitalocean.com/v2";

/// The most items DigitalOcean gives per page.
const PER_PAGE: usize = 200;
/// Seconds, for a record whose TTL is left to the provider.
const DEFAULT_TTL: u32 = 1800;
/// The shortest TTL DigitalOcean takes.
const SHORTEST_TTL: u32 = 30;

const LIST: Permission = Permission {
    permission: "domain:read",
    used_for: "listing domains and their records",
    optional: false,
};
const CREATE: Permission = Permission {
    permission: "domain:create",
    used_for: "pointing sites at this server and adding records",
    optional: false,
};
const UPDATE: Permission = Permission {
    permission: "domain:update",
    used_for: "changing records",
    optional: false,
};
const DELETE: Permission = Permission {
    permission: "domain:delete",
    used_for: "removing the records of sites that are gone",
    optional: false,
};

/// The scopes a token needs, besides `account:read` to tell whose it is.
pub const PERMISSIONS: [Permission; 4] = [LIST, CREATE, UPDATE, DELETE];

#[derive(Clone)]
pub struct DigitalOcean {
    token: String,
}

#[derive(Deserialize)]
struct Domain {
    name: String,
}

#[derive(Deserialize)]
struct Record {
    id: u64,
    #[serde(rename = "type")]
    kind: String,
    name: String,
    data: String,
    ttl: Option<u32>,
    priority: Option<u16>,
    port: Option<u16>,
    weight: Option<u16>,
    flags: Option<u8>,
    tag: Option<String>,
}

impl Record {
    fn into_dns(self, domain: &str) -> DnsRecord {
        let mut content = match self.data.as_str() {
            data if !points_at_a_name(&self.kind) => data.to_owned(),
            "@" => domain.to_owned(),
            data => data.trim_end_matches('.').to_owned(),
        };
        // Shown the way Cloudflare and most tools write them.
        if self.kind == "SRV" {
            let (weight, port) = (self.weight.unwrap_or(0), self.port.unwrap_or(0));
            content = format!("{weight} {port} {content}");
        } else if self.kind == "CAA" {
            let (flags, tag) = (self.flags.unwrap_or(0), self.tag.unwrap_or_default());
            content = format!("{flags} {tag} \"{content}\"");
        }
        DnsRecord {
            id: self.id.to_string(),
            name: match self.name.as_str() {
                "@" => domain.to_owned(),
                name => format!("{name}.{domain}"),
            },
            kind: self.kind,
            content,
            ttl: self.ttl.unwrap_or(DEFAULT_TTL),
            proxied: false,
            proxiable: false,
            priority: self.priority,
            comment: None,
        }
    }
}

/// Whether the record's data is a hostname, which DigitalOcean wants with a
/// dot at the end and gives back without one.
fn points_at_a_name(kind: &str) -> bool {
    matches!(kind, "CNAME" | "MX" | "NS" | "SRV")
}

/// `name` as DigitalOcean writes it: without the domain, or `@` for the
/// domain itself.
fn relative<'a>(name: &'a str, domain: &str) -> &'a str {
    if name == domain {
        return "@";
    }
    name.strip_suffix(domain)
        .and_then(|name| name.strip_suffix('.'))
        .unwrap_or(name)
}

fn body(domain: &str, input: &RecordInput) -> Value {
    let content = input.content.trim();
    let data = match points_at_a_name(&input.kind) {
        true => format!("{}.", content.trim_end_matches('.')),
        false => content.to_owned(),
    };
    let ttl = match input.ttl {
        1 => DEFAULT_TTL,
        ttl => ttl.max(SHORTEST_TTL),
    };
    json!({
        "type": input.kind,
        "name": relative(&input.name, domain),
        "data": data,
        "ttl": ttl,
        "priority": input.priority,
    })
}

impl DigitalOcean {
    pub fn new(token: impl Into<String>) -> Self {
        Self {
            token: token.into(),
        }
    }

    fn request(&self) -> PendingRequest {
        client::base_url(API)
            .token(&self.token)
            .accept_json()
            .timeout(20.seconds())
    }

    /// The ID of the team the token is for. People without a team have only
    /// their own.
    pub async fn account_id(&self) -> Result<String> {
        let body = send(self.request().get("/account")).await?;
        let account = &body["account"];
        account["team"]["uuid"]
            .as_str()
            .or(account["uuid"].as_str())
            .map(|id| id.replace('-', ""))
            .ok_or_else(|| unreachable("its answer had no account in it"))
    }

    pub async fn verify(&self, account_id: &str) -> Result<()> {
        if self.account_id().await? == account_id {
            return Ok(());
        }
        Err(Error::Refused {
            provider: CloudProvider::DigitalOcean,
            status: 422,
            message: "this token is for another account or team".into(),
        })
    }

    /// Every domain, as pending while its registrar doesn't send the internet
    /// to DigitalOcean's name servers: anyone can add any domain there.
    pub async fn zones(&self) -> Result<Vec<ZoneInfo>> {
        let domains: Vec<Domain> = self.pages("/domains", "domains").await?;
        let zones = domains.into_iter().map(|domain| async move {
            let status = match crate::dns_lookup::name_servers(&domain.name).await {
                Ok(servers) if !servers.iter().any(|name| is_digitaloceans(name)) => "pending",
                _ => "active",
            };
            ZoneInfo {
                id: domain.name.clone(),
                name: domain.name,
                status: status.into(),
            }
        });
        Ok(futures_util::future::join_all(zones).await)
    }

    /// Every record but the SOA, which can't be changed, sorted by type and
    /// name.
    pub async fn records(&self, domain: &str) -> Result<Vec<DnsRecord>> {
        let path = format!("/domains/{domain}/records");
        let records: Vec<Record> = self.pages(&path, "domain_records").await?;
        let mut records: Vec<DnsRecord> = records
            .into_iter()
            .filter(|record| record.kind != "SOA")
            .map(|record| record.into_dns(domain))
            .collect();
        records.sort_by(|a, b| (&a.kind, &a.name).cmp(&(&b.kind, &b.name)));
        Ok(records)
    }

    pub async fn record(&self, domain: &str, id: &str) -> Result<DnsRecord> {
        let request = self.on_record(domain, id, PendingRequest::get)?;
        one(send(request).await?, domain)
    }

    /// The records for one name, given in full.
    pub async fn records_named(&self, domain: &str, name: &str) -> Result<Vec<DnsRecord>> {
        let body = send(
            self.request()
                .get("/domains/{domain}/records")
                .url_parameters([("domain", domain)])
                .query(json!({ "name": name, "per_page": PER_PAGE })),
        )
        .await?;
        let records: Vec<Record> = parse(body["domain_records"].clone())?;
        Ok(records
            .into_iter()
            .map(|record| record.into_dns(domain))
            .filter(|record| record.name.eq_ignore_ascii_case(name))
            .collect())
    }

    pub async fn create(&self, domain: &str, input: &RecordInput) -> Result<DnsRecord> {
        let request = self
            .request()
            .post("/domains/{domain}/records")
            .url_parameters([("domain", domain)])
            .json(body(domain, input));
        one(send(request).await?, domain)
    }

    pub async fn update(&self, domain: &str, id: &str, input: &RecordInput) -> Result<DnsRecord> {
        let request = self
            .on_record(domain, id, PendingRequest::put)?
            .json(body(domain, input));
        one(send(request).await?, domain)
    }

    pub async fn delete(&self, domain: &str, id: &str) -> Result<()> {
        match send(self.on_record(domain, id, PendingRequest::delete)?).await {
            Err(Error::Refused { status: 404, .. }) => Ok(()),
            other => other.map(|_| ()),
        }
    }

    /// Points `hostname` at `address`, unless a record sends it elsewhere.
    pub async fn point_here(&self, domain: &str, hostname: &str, address: &str) -> Result<()> {
        let kind = address_kind(address);
        let existing = self.records_named(domain, hostname).await?;
        let other = existing.iter().find(|record| {
            matches!(record.kind.as_str(), "A" | "AAAA" | "CNAME") && record.content != address
        });
        if let Some(other) = other {
            return Err(Error::Refused {
                provider: CloudProvider::DigitalOcean,
                status: 409,
                message: format!(
                    "{hostname} already has a DNS record ({} {}). Delete it on the domain's page if this site should take over",
                    other.kind, other.content
                ),
            });
        }
        if existing.iter().any(|record| record.kind == kind) {
            return Ok(());
        }
        let input = RecordInput {
            kind: kind.into(),
            name: hostname.into(),
            content: address.into(),
            // Short, so a site can move without a long wait.
            ttl: 300,
            proxied: false,
            priority: None,
            comment: None,
        };
        self.create(domain, &input).await.map(|_| ())
    }

    /// Removes the record that points `hostname` at `address`.
    pub async fn stop_pointing_here(
        &self,
        domain: &str,
        hostname: &str,
        address: &str,
    ) -> Result<()> {
        let records = match self.records_named(domain, hostname).await {
            // The whole domain is gone.
            Err(Error::Refused { status: 404, .. }) => return Ok(()),
            records => records?,
        };
        for record in records {
            if record.kind == address_kind(address) && record.content == address {
                self.delete(domain, &record.id).await?;
            }
        }
        Ok(())
    }

    /// Checks each of `PERMISSIONS`, all at once and without changing
    /// anything: writes are tried in a way DigitalOcean can't carry out, on a
    /// record that doesn't exist. A 403 means the token may not, and any
    /// other complaint that it may.
    pub async fn check_permissions(&self, domain: Option<&str>) -> Vec<Check> {
        let list = async {
            let request = self.request().get("/domains").query([("per_page", "1")]);
            send(request).await.map(|_| ())
        };
        let on = domain.unwrap_or("supernova-permission-check.invalid");
        let url = |request: PendingRequest| request.url_parameters([("domain", on)]);
        let create = probe(url(self.request().post("/domains/{domain}/records")).json(json!({})));
        let update = probe(url(self.request().put("/domains/{domain}/records/0")).json(json!({})));
        let delete = probe(url(self.request().delete("/domains/{domain}/records/0")));
        let (list, create, update, delete) = futures_util::join!(list, create, update, delete);
        vec![
            check(&LIST, list),
            check(&CREATE, create),
            check(&UPDATE, update),
            check(&DELETE, delete),
        ]
    }

    fn on_record(
        &self,
        domain: &str,
        id: &str,
        method: fn(&PendingRequest, &'static str) -> PendingRequest,
    ) -> Result<PendingRequest> {
        // It comes from the page's address, and goes into DigitalOcean's.
        if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(Error::Refused {
                provider: CloudProvider::DigitalOcean,
                status: 404,
                message: "there's no such record".into(),
            });
        }
        Ok(
            method(&self.request(), "/domains/{domain}/records/{record}")
                .url_parameters([("domain", domain), ("record", id)]),
        )
    }

    async fn pages<T: serde::de::DeserializeOwned>(&self, path: &str, key: &str) -> Result<Vec<T>> {
        let mut all = Vec::new();
        for page in 1.. {
            let request = self
                .request()
                .get(path)
                .query(json!({ "per_page": PER_PAGE, "page": page }));
            let body = send(request).await?;
            let items: Vec<T> = parse(body[key].clone())?;
            let last = items.len() < PER_PAGE;
            all.extend(items);
            if last {
                break;
            }
        }
        Ok(all)
    }
}

fn address_kind(address: &str) -> &'static str {
    match address.contains(':') {
        true => "AAAA",
        false => "A",
    }
}

fn is_digitaloceans(name_server: &str) -> bool {
    name_server
        .trim_end_matches('.')
        .to_ascii_lowercase()
        .ends_with(".digitalocean.com")
}

fn one(body: Value, domain: &str) -> Result<DnsRecord> {
    let record: Record = parse(body["domain_record"].clone())?;
    Ok(record.into_dns(domain))
}

fn parse<T: serde::de::DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value)
        .map_err(|error| unreachable(format!("unexpected answer: {error}")))
}

fn unreachable(reason: impl Into<String>) -> Error {
    Error::Unreachable {
        provider: CloudProvider::DigitalOcean,
        reason: reason.into(),
    }
}

async fn send(request: PendingRequest) -> Result<Value> {
    let response = request
        .await
        .map_err(|error| unreachable(error.to_string()))?;
    let body: Value = response.json().unwrap_or(Value::Null);
    if response.successful() {
        return Ok(body);
    }
    let status = response.status().as_u16();
    let message = body["message"]
        .as_str()
        .filter(|message| !message.is_empty())
        .map_or_else(|| format!("HTTP {status}"), str::to_owned);
    Err(Error::Refused {
        provider: CloudProvider::DigitalOcean,
        status,
        message,
    })
}

/// A request that can't succeed: being told what's wrong with it is a yes.
async fn probe(request: PendingRequest) -> Result<()> {
    match send(request).await {
        Err(Error::Refused {
            status: 400 | 404 | 422,
            ..
        }) => Ok(()),
        other => other.map(|_| ()),
    }
}

fn check(permission: &Permission, outcome: Result<()>) -> Check {
    let (ok, unsure, detail) = match outcome {
        Ok(()) => (true, false, None),
        Err(error) if error.is_forbidden() => (
            false,
            false,
            Some("The token doesn't have this scope.".into()),
        ),
        Err(error) => (
            false,
            true,
            Some(format!("Couldn't check this one. {error}")),
        ),
    };
    Check {
        permission: permission.permission.into(),
        used_for: permission.used_for.into(),
        ok,
        detail,
        optional: permission.optional,
        unsure,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_read_the_same_as_they_were_written() {
        let input = RecordInput {
            kind: "MX".into(),
            name: "mail.acme.test".into(),
            content: "mx.example.com".into(),
            ttl: 1,
            proxied: false,
            priority: Some(10),
            comment: Some("Not kept".into()),
        };
        let sent = body("acme.test", &input);
        assert_eq!(
            sent,
            json!({ "type": "MX", "name": "mail", "data": "mx.example.com.", "ttl": 1800, "priority": 10 })
        );

        let mut answer = sent;
        answer["id"] = 7.into();
        answer["data"] = "mx.example.com".into();
        let read = parse::<Record>(answer).unwrap().into_dns("acme.test");
        assert_eq!(read.name, input.name);
        assert_eq!(read.content, input.content);
        // `@` is the domain where a hostname goes, and just text elsewhere.
        for (kind, content) in [("CNAME", "acme.test"), ("TXT", "@")] {
            let record = json!({ "id": 8, "type": kind, "name": "www", "data": "@" });
            let read = parse::<Record>(record).unwrap().into_dns("acme.test");
            assert_eq!(read.content, content);
        }
        assert_eq!(relative("acme.test", "acme.test"), "@");
        assert_eq!(relative("*.acme.test", "acme.test"), "*");
    }

    #[test]
    fn a_service_record_shows_all_its_parts() {
        let record = json!({
            "id": 1, "type": "SRV", "name": "_sip._tcp", "data": "sip.example.com",
            "ttl": 60, "priority": 5, "weight": 10, "port": 5060, "flags": null, "tag": null,
        });
        let read = parse::<Record>(record).unwrap().into_dns("acme.test");
        assert_eq!(read.content, "10 5060 sip.example.com");
        assert_eq!(read.name, "_sip._tcp.acme.test");
    }
}
