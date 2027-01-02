//! Requests to websites Supernova doesn't host. Anyone who edits a team's
//! sites can name one, so these only connect to public addresses: a domain
//! (or a redirect) that points at this server's own network gets nowhere.

use std::net::{IpAddr, SocketAddr};

use laravel::http::client::reqwest;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect::Policy;

const MAX_REDIRECTS: usize = 10;

/// Whether an address is reachable from the internet at large, so a webhook
/// can't be pointed at the droplet's own services.
pub(crate) fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_broadcast()
                || ip.is_documentation()
                // Shared address space (carrier-grade NAT).
                || (a == 100 && (64..128).contains(&b))
                || a == 0)
        }
        IpAddr::V6(ip) => {
            if let Some(v4) = ip.to_ipv4_mapped() {
                return is_public(IpAddr::V4(v4));
            }
            let first = ip.segments()[0];
            !(ip.is_loopback()
                || ip.is_unspecified()
                // Unique local (fc00::/7) and link-local (fe80::/10).
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80)
        }
    }
}

/// The addresses a name has now, or why it can't be used.
pub(crate) async fn addresses(host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
    let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|_| format!("Couldn't look up {host}."))?
        .collect();
    if addresses.is_empty() {
        return Err(format!("Couldn't look up {host}."));
    }
    if addresses.iter().any(|address| !is_public(address.ip())) {
        return Err("That host points at a private address.".into());
    }
    Ok(addresses)
}

/// Looks names up like the system does, and refuses private answers. The
/// connection uses what was checked, so the answer can't change in between.
pub(crate) struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found = addresses(name.as_str(), 0).await?;
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

/// Follows redirects as usual, except to a private address written out,
/// which is never looked up.
pub(crate) fn redirects() -> Policy {
    Policy::custom(|attempt| {
        let private = attempt
            .url()
            .host_str()
            .map(|host| host.trim_start_matches('[').trim_end_matches(']'))
            .and_then(|host| host.parse::<IpAddr>().ok())
            .is_some_and(|ip| !is_public(ip));
        if private {
            attempt.error("it redirects to a private address")
        } else if attempt.previous().len() >= MAX_REDIRECTS {
            attempt.error("it redirects too many times")
        } else {
            attempt.follow()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn builder() -> reqwest::ClientBuilder {
        #[expect(
            deprecated,
            reason = "it lacks post-quantum key exchange, and nothing here is secret"
        )]
        let provider = rustls::crypto::ring::default_provider();
        // Another test may have been first.
        let _ = provider.install_default();
        reqwest::Client::builder()
    }

    #[tokio::test]
    async fn names_of_this_server_are_refused() {
        let why = addresses("localhost", 443).await.unwrap_err();
        assert!(why.contains("private address"), "{why}");
        let client = builder()
            .no_proxy()
            .dns_resolver(std::sync::Arc::new(PublicOnly))
            .redirect(redirects())
            .build()
            .expect("a client");
        let error = client.get("http://localhost:1/").send().await.unwrap_err();
        assert!(
            format!("{error:?}").contains("private address"),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn redirects_to_a_written_out_private_address_stop() {
        use tokio::io::AsyncWriteExt;
        let server = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let port = server.local_addr().expect("an address").port();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = server.accept().await {
                let answer =
                    "HTTP/1.1 302 Found\r\nlocation: http://10.0.0.1/\r\ncontent-length: 0\r\n\r\n";
                let _ = stream.write_all(answer.as_bytes()).await;
            }
        });
        let client = builder()
            .no_proxy()
            .redirect(redirects())
            .build()
            .expect("a client");
        let error = client
            .get(format!("http://127.0.0.1:{port}/"))
            .send()
            .await
            .unwrap_err();
        assert!(error.is_redirect(), "{error:?}");
    }
}
