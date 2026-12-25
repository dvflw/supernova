//! Runs Next.js sites in containers, and serves static sites on this server
//! from disk (`files`). `RuntimeDriver` is the contract, so a
//! Kubernetes driver can replace `DockerDriver` later; tests swap in
//! `FakeDriver`.
//!
//! A release is one container per deployment, on the site's own network.
//! Caddy, which every tunnel sends traffic to, joins each site's network and
//! routes the site's hostname to its live release. Earlier releases are
//! stopped but kept, with their images, so a rollback only starts one again.

pub mod docker;
pub mod fake;
pub mod files;
pub mod sandbox;

use std::path::Path;

use async_trait::async_trait;

pub use docker::DockerDriver;
pub use fake::FakeDriver;

/// The port a site's server listens on inside its container.
pub const PORT: u16 = 3000;

/// How many releases a site keeps after the live one.
pub const KEEP_RELEASES: usize = 5;

/// How many Next.js previews run at once, across all sites. Starting one
/// more puts the longest-running to sleep (its address says how to wake it),
/// so previews never crowd out production on a small droplet.
pub const MAX_PREVIEWS: usize = 2;

/// The username a password-protected preview asks for.
pub const PREVIEW_USER: &str = "preview";

/// What one release of a site may use.
#[derive(Clone, Debug, PartialEq)]
pub struct ResourcePlan {
    pub memory_mb: i64,
    pub cpus: f64,
    pub pids: i64,
}

impl Default for ResourcePlan {
    /// The small plan: enough for a typical Next.js site.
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
    /// The image tag the build loaded, from `image_name`, or a static site's
    /// `files::name`.
    pub image: String,
    pub env: Vec<(String, String)>,
    pub plan: ResourcePlan,
    /// Whether the home page has to answer without a server error before the
    /// release counts as started.
    pub check_page: bool,
    /// The project databases whose networks the release joins.
    pub databases: Vec<i64>,
    /// Set for a pull request preview, which runs beside the live release
    /// at its own hostname and never replaces it.
    pub preview: Option<PreviewSpec>,
}

/// What makes a release a preview.
#[derive(Clone, Debug, PartialEq)]
pub struct PreviewSpec {
    pub pull_request: i32,
    /// A bcrypt hash of the site's preview password, if it has one.
    pub password_hash: Option<String>,
}

impl ReleaseSpec {
    pub fn container(&self) -> String {
        match &self.preview {
            Some(preview) => preview_container_name(self.site_id, preview.pull_request),
            None => container_name(self.site_id, self.deployment_id),
        }
    }

    /// The Caddy snippet that routes the release's hostname.
    pub fn snippet_file(&self) -> String {
        snippet_file(self.site_id, self.preview.as_ref().map(|p| p.pull_request))
    }

    pub fn network(&self) -> String {
        network_name(self.site_id)
    }

    /// What Caddy does with the release's visitors. The pattern in `import`
    /// lets Caddy start even when a folder is gone.
    pub fn handler(&self) -> String {
        match files::dir(&self.image) {
            Some(dir) => format!("import {dir}/*.caddy"),
            None => format!("reverse_proxy {}:{PORT}", self.container()),
        }
    }
}

pub fn image_name(site_id: i64, deployment_id: i64) -> String {
    format!("{}:{deployment_id}", image_repository(site_id))
}

/// What the names of all the site's images start with.
pub fn image_repository(site_id: i64) -> String {
    format!("supernova/site-{site_id}")
}

pub fn container_name(site_id: i64, deployment_id: i64) -> String {
    format!("sn-site-{site_id}-{deployment_id}")
}

/// A preview keeps one container per pull request; a new commit replaces it.
pub fn preview_container_name(site_id: i64, pull_request: i32) -> String {
    format!("sn-site-{site_id}-pr-{pull_request}")
}

/// Where Caddy reads a site's (or one of its previews') route.
pub fn snippet_file(site_id: i64, pull_request: Option<i32>) -> String {
    match pull_request {
        Some(number) => format!("/etc/caddy/sites/site-{site_id}-pr-{number}.caddy"),
        None => format!("/etc/caddy/sites/site-{site_id}.caddy"),
    }
}

pub fn network_name(site_id: i64) -> String {
    format!("sn-site-{site_id}")
}

/// Where Caddy reads that `hostname` only redirects.
pub fn redirect_file(hostname: &str) -> String {
    format!("/etc/caddy/sites/redirect-{hostname}.caddy")
}

/// Where Caddy reads that it answers the internet for `hostname`. It's named
/// after the hostname because Caddy refuses to load two for the same one.
pub fn https_file(hostname: &str) -> String {
    format!("/etc/caddy/sites/{hostname}.https")
}

/// Has Caddy answer for `hostname` itself, with its own certificate, and hand
/// visitors to the routes on port 8000, as a tunnel does.
pub fn https_snippet(hostname: &str) -> String {
    format!(
        "# Managed by Supernova.\n\
         {hostname} {{\n\
         \timport supernova_edge\n\
         }}\n"
    )
}

/// The Caddy snippet that sends `hostname` to a release. Caddy imports
/// these ahead of the dashboard's own route.
pub fn caddy_snippet(site_id: i64, hostname: &str, handler: &str) -> String {
    format!(
        "# Managed by Supernova: site {site_id}.\n\
         @site{site_id} host {hostname}\n\
         handle @site{site_id} {{\n\
         \t{handler}\n\
         }}\n"
    )
}

/// The Caddy snippet for a preview: its hostname to its release, behind
/// the preview password when there is one, and never indexed or cached by
/// anyone but the visitor.
pub fn preview_snippet(
    site_id: i64,
    pull_request: i32,
    hostname: &str,
    handler: &str,
    password_hash: Option<&str>,
) -> String {
    let auth = password_hash
        .map(|hash| format!("\tbasic_auth {{\n\t\t{PREVIEW_USER} {hash}\n\t}}\n"))
        .unwrap_or_default();
    format!(
        "# Managed by Supernova: site {site_id}, pull request {pull_request}.\n\
         @site{site_id}pr{pull_request} host {hostname}\n\
         handle @site{site_id}pr{pull_request} {{\n\
         \theader >X-Robots-Tag noindex\n\
         \theader >Cache-Control \"private, no-store\"\n\
         {auth}\
         \t{handler}\n\
         }}\n"
    )
}

/// What a preview that was put to sleep answers instead.
///
/// Every request goes to the dashboard's wake page (`/previews/.../wake`),
/// which starts the preview again and reloads until it's up. Caddy sends it
/// back to its own `:8000` server under the dashboard's hostname, so it
/// reaches whichever app slot is live. Without a dashboard hostname, the page
/// only says how to wake it.
pub fn sleeping_snippet(
    site_id: i64,
    pull_request: i32,
    hostname: &str,
    dashboard_host: Option<&str>,
) -> String {
    let body = match dashboard_host {
        Some(dashboard) => format!(
            "\trewrite * /previews/{site_id}/{pull_request}/wake\n\
             \treverse_proxy localhost:8000 {{\n\
             \t\theader_up Host {dashboard}\n\
             \t}}\n"
        ),
        None => "\trespond \"This preview is asleep to save memory. Push a commit or redeploy it in Supernova to wake it.\" 503\n".into(),
    };
    format!(
        "# Managed by Supernova: site {site_id}, pull request {pull_request} (asleep).\n\
         @site{site_id}pr{pull_request} host {hostname}\n\
         handle @site{site_id}pr{pull_request} {{\n\
         \theader X-Robots-Tag noindex\n\
         {body}\
         }}\n"
    )
}

/// The dashboard's hostname, from `APP_URL`.
pub fn dashboard_host(app_url: &str) -> Option<String> {
    let rest = app_url.split_once("://").map_or(app_url, |(_, rest)| rest);
    let host = rest.split(['/', ':', '?', '#']).next().unwrap_or_default();
    let valid = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
    valid.then(|| host.to_ascii_lowercase())
}

/// What to send a new release to ask for its home page, as Caddy would for a
/// visitor.
pub fn page_request(hostname: &str) -> String {
    format!(
        "GET / HTTP/1.1\r\nHost: {hostname}\r\nX-Forwarded-Proto: https\r\nX-Forwarded-Host: {hostname}\r\nUser-Agent: Supernova release check\r\nAccept: text/html\r\nConnection: close\r\n\r\n"
    )
}

/// The status in an HTTP answer's first line.
pub fn answered_status(answer: &str) -> Option<u16> {
    let line = answer.lines().next()?;
    let mut words = line.split_whitespace();
    if !words.next()?.starts_with("HTTP/") {
        return None;
    }
    words.next()?.parse().ok()
}

/// Which running previews to put to sleep so at most `max` keep running:
/// the oldest ones, given (created, name) pairs.
pub fn previews_to_sleep(mut running: Vec<(i64, String)>, max: usize) -> Vec<String> {
    running.sort_by_key(|(created, _)| std::cmp::Reverse(*created));
    running
        .into_iter()
        .skip(max)
        .map(|(_, name)| name)
        .collect()
}

#[async_trait]
pub trait RuntimeDriver: Send + Sync {
    /// Loads an image that BuildKit wrote as a Docker tarball.
    async fn load_image(&self, tarball: &Path) -> laravel::Result<()>;

    /// Unpacks static releases that `files::stage` laid out, from a tarball,
    /// to where Caddy serves them.
    async fn load_files(&self, tarball: &Path) -> laravel::Result<()>;

    /// Starts the release and waits until it accepts connections, and with
    /// `check_page`, until its home page answers without a server error. A
    /// release that never does is removed and reported as an error. For a
    /// static release, only makes sure its files are there.
    async fn start(&self, release: &ReleaseSpec) -> laravel::Result<()>;

    /// Sends the release's hostname to it. For a preview, also puts the
    /// oldest previews to sleep past `MAX_PREVIEWS`.
    async fn promote(&self, release: &ReleaseSpec) -> laravel::Result<()>;

    /// Stops the site's other releases once this one is live, and removes all
    /// but the last few. Takes up to ten seconds, while they finish what
    /// they're answering. Does nothing for a preview.
    async fn stop_others(&self, release: &ReleaseSpec) -> laravel::Result<()>;

    /// Removes a pull request's preview: its container, image and route.
    async fn remove_preview(&self, site_id: i64, pull_request: i32) -> laravel::Result<()>;

    /// Removes the site's production releases: their containers, images and
    /// route. For a site that was deleted or moved off the droplet.
    async fn remove_releases(&self, site_id: i64) -> laravel::Result<()>;

    /// Makes sure a `cloudflared` connector runs for a Cloudflare account's
    /// tunnel, so its hostnames reach Caddy.
    async fn ensure_connector(&self, account_id: i64, tunnel_token: &str) -> laravel::Result<()>;

    /// Has Caddy send every address at `hostname` to the same one at
    /// `domain`, or with `None`, stop.
    async fn redirect(&self, hostname: &str, domain: Option<&str>) -> laravel::Result<()>;

    /// Starts or stops answering the internet for `hostname` directly, with
    /// a certificate that Caddy gets and renews.
    async fn serve_https(&self, hostname: &str, on: bool) -> laravel::Result<()>;

    /// Changes the limits of the site's running production release in
    /// place, without a restart. Returns false when no release is running
    /// (the next deploy uses the new plan anyway).
    async fn resize(&self, site_id: i64, plan: &ResourcePlan) -> laravel::Result<bool>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_caddy_snippet_routes_only_the_sites_hostname() {
        assert_eq!(
            caddy_snippet(12, "www.acme.test", "reverse_proxy sn-site-12-40:3000"),
            "# Managed by Supernova: site 12.\n@site12 host www.acme.test\nhandle @site12 {\n\treverse_proxy sn-site-12-40:3000\n}\n"
        );
    }

    #[test]
    fn a_preview_snippet_asks_for_the_password_and_keeps_out_robots() {
        assert_eq!(
            preview_snippet(
                12,
                7,
                "pr-7-acme.acme.test",
                "reverse_proxy sn-site-12-pr-7:3000",
                Some("$2a$12$hash")
            ),
            "# Managed by Supernova: site 12, pull request 7.\n@site12pr7 host pr-7-acme.acme.test\nhandle @site12pr7 {\n\theader >X-Robots-Tag noindex\n\theader >Cache-Control \"private, no-store\"\n\tbasic_auth {\n\t\tpreview $2a$12$hash\n\t}\n\treverse_proxy sn-site-12-pr-7:3000\n}\n"
        );
        assert!(
            !preview_snippet(12, 7, "pr-7-acme.acme.test", "respond ok", None)
                .contains("basic_auth")
        );
    }

    #[test]
    fn a_sleeping_preview_sends_visitors_to_the_wake_page() {
        assert_eq!(
            sleeping_snippet(12, 7, "pr-7-acme.acme.test", Some("supernova.dvflw.co")),
            "# Managed by Supernova: site 12, pull request 7 (asleep).\n@site12pr7 host pr-7-acme.acme.test\nhandle @site12pr7 {\n\theader X-Robots-Tag noindex\n\trewrite * /previews/12/7/wake\n\treverse_proxy localhost:8000 {\n\t\theader_up Host supernova.dvflw.co\n\t}\n}\n"
        );
        assert!(sleeping_snippet(12, 7, "pr-7-acme.acme.test", None).contains("respond"));
        assert_eq!(
            dashboard_host("https://Supernova.dvflw.co/").as_deref(),
            Some("supernova.dvflw.co")
        );
        assert_eq!(
            dashboard_host("http://localhost:8000").as_deref(),
            Some("localhost")
        );
        assert_eq!(dashboard_host("https://"), None);
        assert_eq!(dashboard_host("https://bad host\n.co"), None);
    }

    #[test]
    fn a_release_check_reads_the_status_line() {
        assert!(page_request("www.acme.test").contains("\r\nHost: www.acme.test\r\n"));
        assert_eq!(answered_status("HTTP/1.1 200 OK\r\n"), Some(200));
        assert_eq!(answered_status("HTTP/1.1 500\r\nX: y"), Some(500));
        assert_eq!(answered_status("nc: timed out"), None);
        assert_eq!(answered_status(""), None);
    }

    #[test]
    fn the_oldest_previews_go_to_sleep() {
        let running = vec![
            (100, "a".to_string()),
            (300, "c".to_string()),
            (200, "b".to_string()),
        ];
        assert_eq!(previews_to_sleep(running.clone(), 2), ["a"]);
        assert_eq!(previews_to_sleep(running.clone(), 1), ["b", "a"]);
        assert!(previews_to_sleep(running, 3).is_empty());
    }
}
