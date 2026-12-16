//! Runs Next.js sites in containers. `RuntimeDriver` is the contract, so a
//! Kubernetes driver can replace `DockerDriver` later; tests swap in
//! `FakeDriver`.
//!
//! A release is one container per deployment, on the site's own network.
//! Caddy, which every tunnel sends traffic to, joins each site's network and
//! routes the site's hostname to its live release. Earlier releases are
//! stopped but kept, with their images, so a rollback only starts one again.

pub mod docker;
pub mod fake;

use std::path::Path;

use async_trait::async_trait;

pub use docker::DockerDriver;
pub use fake::FakeDriver;

/// The port a site's server listens on inside its container.
pub const PORT: u16 = 3000;

/// How many releases a site keeps after the live one.
pub const KEEP_RELEASES: usize = 5;

/// What one release of a site may use.
#[derive(Clone, Debug, PartialEq)]
pub struct ResourcePlan {
    pub memory_mb: i64,
    pub cpus: f64,
    pub pids: i64,
}

impl Default for ResourcePlan {
    /// Enough for a typical Next.js site; 5 or 6 fit next to the platform
    /// on a 4 GB droplet (docs/architecture.md).
    fn default() -> Self {
        Self {
            memory_mb: 256,
            cpus: 0.5,
            pids: 256,
        }
    }
}

/// One release to run.
#[derive(Clone, Debug, PartialEq)]
pub struct ReleaseSpec {
    pub site_id: i64,
    pub deployment_id: i64,
    pub hostname: String,
    /// The image tag the build loaded, from `image_name`.
    pub image: String,
    pub env: Vec<(String, String)>,
    pub plan: ResourcePlan,
}

impl ReleaseSpec {
    pub fn container(&self) -> String {
        container_name(self.site_id, self.deployment_id)
    }

    pub fn network(&self) -> String {
        network_name(self.site_id)
    }
}

pub fn image_name(site_id: i64, deployment_id: i64) -> String {
    format!("supernova/site-{site_id}:{deployment_id}")
}

pub fn container_name(site_id: i64, deployment_id: i64) -> String {
    format!("sn-site-{site_id}-{deployment_id}")
}

pub fn network_name(site_id: i64) -> String {
    format!("sn-site-{site_id}")
}

/// The Caddy snippet that sends `hostname` to a release. Caddy imports
/// these ahead of the dashboard's own route.
pub fn caddy_snippet(site_id: i64, hostname: &str, container: &str) -> String {
    format!(
        "# Managed by Supernova: site {site_id}.\n\
         @site{site_id} host {hostname}\n\
         handle @site{site_id} {{\n\
         \treverse_proxy {container}:{PORT}\n\
         }}\n"
    )
}

#[async_trait]
pub trait RuntimeDriver: Send + Sync {
    /// Loads an image that BuildKit wrote as a Docker tarball.
    async fn load_image(&self, tarball: &Path) -> laravel::Result<()>;

    /// Starts the release and waits until it accepts connections. A release
    /// that never does is stopped and reported as an error.
    async fn start(&self, release: &ReleaseSpec) -> laravel::Result<()>;

    /// Sends the release's hostname to it, then stops the site's other
    /// releases and removes all but the last few.
    async fn promote(&self, release: &ReleaseSpec) -> laravel::Result<()>;

    /// Makes sure a `cloudflared` connector runs for a Cloudflare account's
    /// tunnel, so its hostnames reach Caddy.
    async fn ensure_connector(&self, account_id: i64, tunnel_token: &str) -> laravel::Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_caddy_snippet_routes_only_the_sites_hostname() {
        assert_eq!(
            caddy_snippet(12, "www.acme.test", "sn-site-12-40"),
            "# Managed by Supernova: site 12.\n@site12 host www.acme.test\nhandle @site12 {\n\treverse_proxy sn-site-12-40:3000\n}\n"
        );
    }
}
