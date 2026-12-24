//! Checks the DNS records that let other mail servers trust the email
//! Supernova sends: SPF (who may send for the domain), DKIM (the key that
//! signs each email) and DMARC (what to do with email that fails both).
//!
//! The records are looked up over HTTPS at a public resolver, so the answer is
//! what the rest of the internet sees, not a copy cached on this server.

use futures_util::future::{join_all, join3};
use laravel::http::client;
use laravel::prelude::*;
use serde::Serialize;
use serde_json::Value;

use super::{Provider, Settings};

/// Public resolvers that answer in the same JSON. The second is asked when
/// the first can't be reached.
const RESOLVERS: [&str; 2] = [
    "https://cloudflare-dns.com/dns-query",
    "https://dns.google/resolve",
];

/// Names that mail services commonly give their DKIM key. DNS can't list
/// them, so any other name has to be typed in.
const COMMON_SELECTORS: [&str; 18] = [
    "default",
    "dkim",
    "mail",
    "google",
    "selector1",
    "selector2",
    "s1",
    "s2",
    "k1",
    "k2",
    "k3",
    "mx",
    "smtp",
    "pm",
    "fm1",
    "protonmail",
    "zoho",
    "brevo1",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ok,
    /// Email may still arrive, but something needs a look.
    Warning,
    Missing,
    /// The resolvers couldn't be reached.
    Unknown,
}

/// One record, as the Integrations page shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub status: Status,
    pub detail: String,
    /// Where the record is, or should be.
    pub host: Option<String>,
    /// What's there now.
    pub found: Option<String>,
    /// A record that would do, when it's the same for everyone.
    pub suggested: Option<String>,
}

impl Check {
    fn new(name: &'static str, status: Status, detail: impl Into<String>) -> Self {
        Self {
            name,
            status,
            detail: detail.into(),
            host: None,
            found: None,
            suggested: None,
        }
    }

    fn at(mut self, host: &str) -> Self {
        self.host = Some(host.to_string());
        self
    }

    fn found(mut self, record: &str) -> Self {
        self.found = Some(record.to_string());
        self
    }
}

/// The domain Supernova sends from, if the sender has a real one.
pub fn domain(settings: &Settings) -> Option<String> {
    let (_, domain) = settings.from_address.rsplit_once('@')?;
    let domain = domain.trim_end_matches('.').to_ascii_lowercase();
    domain.contains('.').then_some(domain)
}

/// Checks all three records at once.
pub async fn check(settings: &Settings, domain: &str) -> Vec<Check> {
    let (spf, dkim, dmarc) = join3(
        spf(&settings.provider, domain),
        dkim(settings, domain),
        dmarc(domain),
    )
    .await;
    let spf = match spf {
        Some(spf) => spf,
        // SendGrid returns bounces to a subdomain with a number we can't
        // guess. It's set up in the same step as the DKIM keys.
        None if dkim.status == Status::Ok => Check::new(
            "SPF",
            Status::Ok,
            "SendGrid sends with its own return address, which is set up together with DKIM.",
        ),
        None => Check::new(
            "SPF",
            dkim.status,
            "SendGrid sets this up together with DKIM, when you authenticate the domain there.",
        ),
    };
    vec![spf, dkim, dmarc]
}

fn unknown(name: &'static str, host: &str) -> Check {
    Check::new(
        name,
        Status::Unknown,
        "Couldn't look this up. Try again in a moment.",
    )
    .at(host)
}

/// `None` when only the DKIM check can tell.
async fn spf(provider: &Provider, domain: &str) -> Option<Check> {
    let host = match provider {
        Provider::SendGrid { .. } => return None,
        // Where Resend has bounces returned to, unless it was changed there.
        Provider::Resend { .. } => format!("send.{domain}"),
        Provider::Smtp(_) => domain.to_string(),
    };
    let Ok(records) = txt(&host).await else {
        return Some(unknown("SPF", &host));
    };
    let records: Vec<&String> = records
        .iter()
        .filter(|record| tagged(record, "v=spf1"))
        .collect();
    let resend = matches!(provider, Provider::Resend { .. });
    let check = match records.as_slice() {
        [] if resend => Check::new(
            "SPF",
            Status::Missing,
            "Add the SPF record from the domain's page at Resend. If you chose another return path there, the record is under that name instead.",
        ),
        [] => Check::new(
            "SPF",
            Status::Missing,
            "Nothing says which servers may send for this domain. Your mail service's setup page has the record to add.",
        ),
        [record] => {
            let words: Vec<String> = record
                .split_whitespace()
                .map(str::to_ascii_lowercase)
                .collect();
            let has = |word: &str| words.iter().any(|w| w == word);
            if has("+all") || has("all") {
                Check::new(
                    "SPF",
                    Status::Warning,
                    "It lets any server send for this domain. End it with ~all or -all.",
                )
            } else if words.len() == 2 && (has("-all") || has("~all")) {
                Check::new(
                    "SPF",
                    Status::Warning,
                    "It says no server sends for this domain. Add your mail service to it.",
                )
            } else if resend && !words.iter().any(|w| w.ends_with("include:amazonses.com")) {
                Check::new(
                    "SPF",
                    Status::Warning,
                    "It doesn't include amazonses.com, which Resend sends through.",
                )
            } else if resend {
                Check::new("SPF", Status::Ok, "Resend may send for this domain.")
            } else {
                Check::new(
                    "SPF",
                    Status::Ok,
                    "There is one. Make sure it names the mail service you use here.",
                )
            }
            .found(record)
        }
        _ => Check::new(
            "SPF",
            Status::Warning,
            "There's more than one SPF record, so mail servers ignore them all. Join them into one.",
        ),
    };
    Some(check.at(&host))
}

async fn dkim(settings: &Settings, domain: &str) -> Check {
    let chosen = settings.dkim_selector.as_deref();
    let selectors: Vec<&str> = match (chosen, &settings.provider) {
        (Some(selector), _) => vec![selector],
        (None, Provider::SendGrid { .. }) => vec!["s1", "s2", "m1"],
        (None, Provider::Resend { .. }) => vec!["resend"],
        (None, Provider::Smtp(_)) => COMMON_SELECTORS.to_vec(),
    };
    // A mail server may sign for a subdomain with the main domain's key.
    // SendGrid and Resend want each sending domain set up on its own.
    let domains = match settings.provider {
        Provider::Smtp(_) => with_parents(domain),
        _ => vec![domain],
    };
    let hosts: Vec<String> = domains
        .iter()
        .flat_map(|domain| {
            selectors
                .iter()
                .map(move |selector| format!("{selector}._domainkey.{domain}"))
        })
        .collect();
    let answers = join_all(hosts.iter().map(|host| txt(host))).await;

    let mut revoked = None;
    for (host, records) in hosts.iter().zip(&answers) {
        for record in records.iter().flatten() {
            match public_key(record) {
                Some("") => revoked = revoked.or(Some(host)),
                Some(_) => {
                    // One of the usual names may be another service's key.
                    let detail = match (&settings.provider, chosen) {
                        (Provider::Smtp(_), None) => {
                            "There is one. Make sure it's from the mail service you use here."
                        }
                        _ => "Email can be signed with this key.",
                    };
                    return Check::new("DKIM", Status::Ok, detail)
                        .at(host)
                        .found(record);
                }
                None => {}
            }
        }
    }
    if let Some(host) = revoked {
        return Check::new(
            "DKIM",
            Status::Warning,
            "The key here was withdrawn (it's empty). Add the current one from your mail service.",
        )
        .at(host);
    }
    if answers.iter().any(Result::is_err) {
        return unknown("DKIM", &hosts[0]);
    }
    match (&settings.provider, chosen) {
        (_, Some(_)) => Check::new(
            "DKIM",
            Status::Missing,
            "There's no key under this name. Check the selector, or add the record from your mail service.",
        )
        .at(&hosts[0]),
        (Provider::SendGrid { .. }, None) => Check::new(
            "DKIM",
            Status::Missing,
            "Authenticate this domain in SendGrid and add the records it gives you. If you picked your own selector there, enter it above.",
        )
        .at(&hosts[0]),
        (Provider::Resend { .. }, None) => Check::new(
            "DKIM",
            Status::Missing,
            "Add this domain at Resend and create the records it gives you.",
        )
        .at(&hosts[0]),
        (Provider::Smtp(_), None) => Check::new(
            "DKIM",
            Status::Warning,
            "No key under the usual names. If your mail service gave you a DKIM selector, enter it above to check it.",
        ),
    }
}

async fn dmarc(domain: &str) -> Check {
    // The closest one counts: the domain's own, then its parents'.
    let hosts: Vec<String> = with_parents(domain)
        .iter()
        .map(|domain| format!("_dmarc.{domain}"))
        .collect();
    let answers = join_all(hosts.iter().map(|host| txt(host))).await;
    for (index, (host, records)) in hosts.iter().zip(answers).enumerate() {
        let Ok(records) = records else {
            return unknown("DMARC", host);
        };
        let records: Vec<&String> = records
            .iter()
            .filter(|record| tagged(record, "v=DMARC1"))
            .collect();
        let record = match records.as_slice() {
            [] => continue,
            [record] => record,
            _ => {
                return Check::new(
                    "DMARC",
                    Status::Warning,
                    "There's more than one DMARC record, so mail servers ignore them all. Keep one.",
                )
                .at(host);
            }
        };
        // A parent's record can have a separate policy for its subdomains.
        let policy = (index > 0)
            .then(|| tag(record, "sp"))
            .flatten()
            .or_else(|| tag(record, "p"))
            .unwrap_or_default()
            .to_ascii_lowercase();
        let (status, detail) = match policy.as_str() {
            "reject" => (Status::Ok, "Email that fails SPF and DKIM is refused."),
            "quarantine" => (Status::Ok, "Email that fails SPF and DKIM goes to spam."),
            "none" => (
                Status::Ok,
                "It only watches for now. Once SPF and DKIM are in place, p=quarantine or p=reject stops others from faking your address.",
            ),
            _ => (
                Status::Warning,
                "It has no policy that mail servers understand. It needs p=none, p=quarantine or p=reject.",
            ),
        };
        return Check::new("DMARC", status, detail).at(host).found(record);
    }
    Check {
        suggested: Some("v=DMARC1; p=none;".into()),
        ..Check::new(
            "DMARC",
            Status::Missing,
            "Some mail providers want one before they accept email. This one is a safe start: it doesn't block anything.",
        )
        .at(&hosts[0])
    }
}

/// The domain and its parents, down to two labels: `a.b.example.com` gives
/// itself, `b.example.com` and `example.com`.
fn with_parents(domain: &str) -> Vec<&str> {
    let mut domains = vec![domain];
    let mut rest = domain;
    while let Some((_, parent)) = rest.split_once('.')
        && parent.contains('.')
    {
        domains.push(parent);
        rest = parent;
    }
    domains
}

/// Whether the record's first word or tag is `version`.
fn tagged(record: &str, version: &str) -> bool {
    record
        .split([' ', ';'])
        .next()
        .is_some_and(|first| first.eq_ignore_ascii_case(version))
}

/// The value of a tag in a `name=value; name=value` record.
fn tag<'a>(record: &'a str, name: &str) -> Option<&'a str> {
    record.split(';').find_map(|part| {
        let (key, value) = part.split_once('=')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

/// A DKIM record's key, empty when it was withdrawn. `None` for a record
/// that isn't DKIM, such as one a wildcard answers with.
fn public_key(record: &str) -> Option<&str> {
    match tag(record, "v") {
        Some(version) if version != "DKIM1" => None,
        _ => tag(record, "p"),
    }
}

/// The TXT records at `host`, following CNAMEs. None is an empty list.
async fn txt(host: &str) -> Result<Vec<String>, ()> {
    for resolver in RESOLVERS {
        let answer = client::get(resolver)
            .query([("name", host), ("type", "TXT")])
            .header("accept", "application/dns-json")
            .timeout(4.seconds())
            .await;
        let Ok(body) = answer.and_then(|response| response.json::<Value>()) else {
            continue;
        };
        // 0 is an answer, and 3 says the name doesn't exist.
        if !matches!(body["Status"].as_u64(), Some(0 | 3)) {
            continue;
        }
        return Ok(body["Answer"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|record| record["type"] == 16)
            .filter_map(|record| record["data"].as_str())
            .map(unquote)
            .collect());
    }
    Err(())
}

/// Joins a TXT record's pieces: `"abc" "def"` is `abcdef`. One of the
/// resolvers leaves the quotes out.
fn unquote(data: &str) -> String {
    if !data.starts_with('"') {
        return data.to_string();
    }
    let mut text = String::with_capacity(data.len());
    let (mut quoted, mut escaped) = (false, false);
    for character in data.chars() {
        match character {
            _ if escaped => {
                text.push(character);
                escaped = false;
            }
            '\\' => escaped = true,
            '"' => quoted = !quoted,
            _ if quoted => text.push(character),
            _ => {}
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_are_read_as_mail_servers_read_them() {
        assert_eq!(unquote(r#""v=DKIM1; p=abc" "def""#), "v=DKIM1; p=abcdef");
        assert_eq!(unquote("v=DMARC1; p=none"), "v=DMARC1; p=none");
        assert_eq!(unquote(r#""a\"b""#), "a\"b");

        assert!(tagged("v=spf1 -all", "v=spf1"));
        assert!(!tagged("v=spf10 -all", "v=spf1"));
        assert_eq!(tag("v=DMARC1; sp=reject; p=none", "p"), Some("none"));

        // SendGrid's keys don't say v=DKIM1.
        assert_eq!(public_key("k=rsa; t=s; p=MII"), Some("MII"));
        assert_eq!(public_key("v=DKIM1; p="), Some(""));
        assert_eq!(public_key("v=spf1 -all"), None);
    }

    #[test]
    fn parents_stop_at_the_main_domain() {
        assert_eq!(
            with_parents("a.b.example.com"),
            ["a.b.example.com", "b.example.com", "example.com"]
        );
        assert_eq!(with_parents("example.com"), ["example.com"]);
    }
}
