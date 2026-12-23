//! `StaticHost`: publishes a built static site, on whichever provider hosts it.

use std::path::{Path, PathBuf};

use crate::cloud;
use crate::cloudflare;
use crate::cloudflare::workers::Workers;

/// Why publishing failed, in words for the deployment page.
#[derive(Debug)]
pub enum Error {
    Site(String),
    Cloud(cloud::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Site(message) => f.write_str(message),
            Error::Cloud(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<cloudflare::Error> for Error {
    fn from(error: cloudflare::Error) -> Self {
        Error::Cloud(error.into())
    }
}

/// What a preview version adds to an upload.
pub struct Preview<'a> {
    /// A short name for the preview, which becomes part of its address.
    pub alias: &'a str,
    /// Visitors must give it (any username) to see the preview.
    pub password: Option<&'a str>,
}

/// The folder of an Astro build that visitors should see. An adapter that
/// splits its output puts the pages in `client` and the server's code, which
/// must not be published, in `server`.
pub fn astro_pages(output: &Path) -> PathBuf {
    let client = output.join("client");
    if client.is_dir() && output.join("server").is_dir() && !output.join("index.html").exists() {
        client
    } else {
        output.to_path_buf()
    }
}

/// The addresses an Astro build expects a server to answer, from the
/// Cloudflare adapter's `_routes.json`. The adapter always lists its own
/// `/_…` helpers, so those don't count.
pub fn server_routes(root: &Path) -> Vec<String> {
    std::fs::read_to_string(root.join("_routes.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|routes| {
            Some(
                routes["include"]
                    .as_array()?
                    .iter()
                    .filter_map(|route| route.as_str())
                    .filter(|route| !route.starts_with("/_"))
                    .map(str::to_string)
                    .collect(),
            )
        })
        .unwrap_or_default()
}

/// Publishes static sites to one cloud account. A site has a `name` there, and
/// each upload makes a version that can go live, or live again, at once.
#[derive(Clone)]
pub enum StaticHost {
    Cloudflare(Workers),
}

impl StaticHost {
    /// What won't work once the site in `dir` is up, for the build log.
    pub fn warnings(&self, dir: &Path) -> Vec<String> {
        match self {
            StaticHost::Cloudflare(_) => crate::cloudflare::workers::rule_warnings(dir),
        }
    }

    /// Uploads the site in `dir` as a new version of `name`, without sending
    /// traffic to it. Returns the version ID.
    pub async fn upload(&self, name: &str, dir: &Path, tag: &str) -> Result<String, Error> {
        match self {
            StaticHost::Cloudflare(workers) => workers.upload(name, dir, tag).await,
        }
    }

    /// Uploads the site as a preview version reachable at its alias's URL
    /// (see `preview_url`), without sending production traffic to it.
    pub async fn upload_preview(
        &self,
        name: &str,
        dir: &Path,
        tag: &str,
        preview: &Preview<'_>,
    ) -> Result<String, Error> {
        match self {
            StaticHost::Cloudflare(workers) => {
                workers.upload_preview(name, dir, tag, preview).await
            }
        }
    }

    /// Where a preview uploaded with `alias` is served.
    pub async fn preview_url(&self, name: &str, alias: &str) -> Result<String, Error> {
        match self {
            StaticHost::Cloudflare(workers) => workers.preview_url(name, alias).await,
        }
    }

    /// Sends all of the site's traffic to `version_id`.
    pub async fn promote(&self, name: &str, version_id: &str) -> Result<(), Error> {
        match self {
            StaticHost::Cloudflare(workers) => workers.promote(name, version_id).await,
        }
    }

    /// Serves `hostname`, in the zone the provider calls `zone_id`, from the site.
    pub async fn attach_domain(
        &self,
        name: &str,
        zone_id: &str,
        hostname: &str,
    ) -> Result<(), Error> {
        match self {
            StaticHost::Cloudflare(workers) => workers.attach_domain(name, zone_id, hostname).await,
        }
    }

    /// Stops serving `hostname` from the site.
    pub async fn detach_domain(&self, name: &str, hostname: &str) -> Result<(), Error> {
        match self {
            StaticHost::Cloudflare(workers) => workers.detach_domain(name, hostname).await,
        }
    }

    /// Deletes the site, with every version of it.
    pub async fn remove(&self, name: &str) -> Result<(), Error> {
        match self {
            StaticHost::Cloudflare(workers) => workers.remove(name).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_split_astro_build_serves_its_client_folder() {
        let dir = std::env::temp_dir().join(format!("sn-split-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("client")).unwrap();
        assert_eq!(astro_pages(&dir), dir);
        std::fs::create_dir_all(dir.join("server")).unwrap();
        assert_eq!(astro_pages(&dir), dir.join("client"));
        // A site that happens to have pages at /client and /server.
        std::fs::write(dir.join("index.html"), "").unwrap();
        assert_eq!(astro_pages(&dir), dir);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
