//! `StaticHost`: publishes a built static site, on whichever provider hosts it.

use std::path::{Path, PathBuf};

use ignore::gitignore::{Gitignore, GitignoreBuilder};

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

/// Files that configure the host instead of being served, as in Wrangler.
const CONFIG_FILES: [&str; 3] = ["_redirects", "_headers", ".assetsignore"];

/// Server code and routing that Astro's Cloudflare adapter writes next to the
/// pages. Never served, even when the site has no `.assetsignore`.
const SERVER_FILES: [&str; 2] = ["_worker.js", "_routes.json"];

/// What stays out of the upload: `SERVER_FILES`, and what the site's
/// `.assetsignore` lists, in `.gitignore`'s format as in Wrangler.
fn ignored(root: &Path) -> Result<Gitignore, Error> {
    let mut rules = GitignoreBuilder::new(root);
    let file = root.join(".assetsignore");
    // A link could point outside the build output.
    if file.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
        // Lines it can't read are skipped, as Git does.
        let _ = rules.add(&file);
    }
    // Last, since the last matching rule wins.
    for name in SERVER_FILES {
        rules
            .add_line(None, &format!("/{name}"))
            .map_err(|e| Error::Site(e.to_string()))?;
    }
    rules.build().map_err(|e| Error::Site(e.to_string()))
}

/// Every file under `root` that visitors may see, with its URL path
/// (`/about/index.html`).
pub fn served_files(root: &Path) -> Result<Vec<(String, PathBuf)>, Error> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    let ignored = ignored(root)?;

    while let Some(dir) = pending.pop() {
        let listing = std::fs::read_dir(&dir)
            .map_err(|e| Error::Site(format!("Couldn't read the build output: {e}")))?;
        for entry in listing {
            let entry = entry.map_err(|e| Error::Site(e.to_string()))?;
            let kind = entry.file_type().map_err(|e| Error::Site(e.to_string()))?;
            let path = entry.path();
            if ignored.matched(&path, kind.is_dir()).is_ignore() {
                continue;
            }
            if kind.is_dir() {
                pending.push(path);
                continue;
            }
            // Symlinks could point outside the build output.
            if !kind.is_file() {
                continue;
            }
            let relative = path.strip_prefix(root).expect("walked from the root");
            if CONFIG_FILES.iter().any(|name| relative == Path::new(name)) {
                continue;
            }
            // A backslash is an ordinary character here. As a slash, it would
            // let a name such as `..\file` point outside the site.
            let url = format!("/{}", relative.to_string_lossy());
            files.push((url, path));
        }
    }

    if files.is_empty() {
        return Err(Error::Site("The build output is empty.".into()));
    }
    Ok(files)
}

/// What won't work once the site in `root` is up, for the build log: rules
/// that are ignored, and pages that need a server.
pub fn warnings(root: &Path) -> Vec<String> {
    let mut warnings = crate::site_rules::of(root).warnings;
    let routes = server_routes(root);
    if !routes.is_empty() {
        warnings.push(format!(
            "this build expects a server to answer {}. Supernova serves Astro sites as static files, so those addresses will show the 404 page unless they're prerendered.",
            routes.join(", ")
        ));
    }
    warnings
}

/// Publishes static sites to one cloud account. A site has a `name` there, and
/// each upload makes a version that can go live, or live again, at once.
#[derive(Clone)]
pub enum StaticHost {
    Cloudflare(Workers),
}

impl StaticHost {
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
