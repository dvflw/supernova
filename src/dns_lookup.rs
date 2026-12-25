//! Looks DNS records up over HTTPS at a public resolver, so the answer is what
//! the rest of the internet sees, not a copy cached on this server.

use std::net::IpAddr;

use futures_util::future::join;
use laravel::http::client;
use laravel::prelude::*;
use serde::Serialize;
use serde_json::Value;

/// Public resolvers that answer in the same JSON. The second is asked when
/// the first can't be reached.
const RESOLVERS: [&str; 2] = [
    "https://cloudflare-dns.com/dns-query",
    "https://dns.google/resolve",
];

/// How a record compares with what it should be.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ok,
    /// It may still work, but something needs a look.
    Warning,
    Missing,
    /// The resolvers couldn't be reached.
    Unknown,
}

/// No resolver could be reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unanswered;

/// The TXT records at `host`, following CNAMEs. None is an empty list.
pub async fn txt(host: &str) -> Result<Vec<String>, Unanswered> {
    let records = lookup(host, "TXT", 16).await?;
    Ok(records.iter().map(|data| unquote(data)).collect())
}

/// The IPv4 and IPv6 addresses `host` leads to, following CNAMEs.
pub async fn addresses(host: &str) -> Result<Vec<IpAddr>, Unanswered> {
    let (v4, v6) = join(lookup(host, "A", 1), lookup(host, "AAAA", 28)).await;
    Ok(v4?
        .into_iter()
        .chain(v6?)
        .filter_map(|data| data.parse().ok())
        .collect())
}

/// The name servers the internet asks about `domain`.
pub async fn name_servers(domain: &str) -> Result<Vec<String>, Unanswered> {
    lookup(domain, "NS", 2).await
}

/// The data of `host`'s records of one kind, by its name and its number.
async fn lookup(host: &str, kind: &str, number: u64) -> Result<Vec<String>, Unanswered> {
    for resolver in RESOLVERS {
        let answer = client::get(resolver)
            .query([("name", host), ("type", kind)])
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
            .filter(|record| record["type"] == number)
            .filter_map(|record| Some(record["data"].as_str()?.to_owned()))
            .collect());
    }
    Err(Unanswered)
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
    fn a_split_text_record_is_joined() {
        assert_eq!(unquote(r#""v=DKIM1; p=abc" "def""#), "v=DKIM1; p=abcdef");
        assert_eq!(unquote("v=DMARC1; p=none"), "v=DMARC1; p=none");
        assert_eq!(unquote(r#""a\"b""#), "a\"b");
    }
}
