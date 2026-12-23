//! `StaticHost`: puts a built static site on Workers static assets.
//!
//! Each deploy uploads only the files Cloudflare doesn't already have,
//! creates a new version of the site's Worker, and sends all traffic to it.
//! Rolling back deploys an earlier version again, with no upload.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use sha2::{Digest, Sha256};

use crate::cloudflare::{self, AssetEntry, AssetRules, AssetUpload, Cloudflare};

/// Workers static assets limits on the Free plan.
pub const MAX_FILES: usize = 20_000;
pub const MAX_FILE_BYTES: u64 = 25 * 1024 * 1024;

/// A file of the built site, found on disk.
#[derive(Clone, Debug, PartialEq)]
pub struct LocalAsset {
    pub path: PathBuf,
    pub mime: String,
}

/// The manifest Cloudflare needs, plus where each hash's file is on disk.
pub struct Manifest {
    pub entries: BTreeMap<String, AssetEntry>,
    pub files: HashMap<String, LocalAsset>,
}

/// Why publishing failed, in words for the deployment page.
#[derive(Debug)]
pub enum Error {
    Site(String),
    Cloudflare(cloudflare::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Site(message) => f.write_str(message),
            Error::Cloudflare(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<cloudflare::Error> for Error {
    fn from(error: cloudflare::Error) -> Self {
        Error::Cloudflare(error)
    }
}

/// The hash Cloudflare keys an asset by: the first 32 hex characters of the
/// SHA-256 of the base64 content and the extension, as Cloudflare's direct
/// upload example computes it. Equal files share one upload.
pub fn hash(content: &[u8], path: &Path) -> String {
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let mut digest = Sha256::new();
    digest.update(STANDARD.encode(content).as_bytes());
    digest.update(extension.as_bytes());
    hex::encode(digest.finalize())[..32].to_string()
}

/// Files that configure Cloudflare instead of being served, as in Wrangler.
const CONFIG_FILES: [&str; 3] = ["_redirects", "_headers", ".assetsignore"];

/// Server code and routing that Astro's Cloudflare adapter writes next to the
/// pages. Never served, even when the site has no `.assetsignore`.
const SERVER_FILES: [&str; 2] = ["_worker.js", "_routes.json"];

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

/// The site's own redirects and headers, sent with each version.
pub fn rules(root: &Path) -> AssetRules {
    let read = |name: &str| {
        std::fs::read_to_string(root.join(name))
            .ok()
            .filter(|text| !text.trim().is_empty())
    };
    AssetRules {
        redirects: read("_redirects"),
        headers: read("_headers"),
    }
}

/// What won't work once the site is up, for the build log: rules Cloudflare
/// will ignore in `_redirects` and `_headers`, and pages that need a server.
pub fn rule_warnings(root: &Path) -> Vec<String> {
    let rules = rules(root);
    let mut warnings = Vec::new();
    let (mut fixed, mut dynamic) = (0, 0);
    for (number, line) in lines(rules.redirects.as_deref()) {
        let warn = |why: &str| format!("_redirects line {number} is ignored: {why}");
        let words: Vec<&str> = line.split_whitespace().collect();
        let [from, to, rest @ ..] = words.as_slice() else {
            warnings.push(warn("it needs a path and where to send it"));
            continue;
        };
        if line.len() > 1000 {
            warnings.push(warn("it's longer than 1,000 characters"));
        } else if !from.starts_with('/') {
            warnings.push(warn("the path has to start with a slash"));
        } else if !to.starts_with('/') && !to.starts_with("https://") && !to.starts_with("http://")
        {
            warnings.push(warn("the destination has to be a path or a URL"));
        } else if rest.len() > 1 {
            warnings.push(warn("it has more than a path, a destination and a status"));
        } else if !rest
            .first()
            .is_none_or(|status| ["200", "301", "302", "303", "307", "308"].contains(status))
        {
            warnings.push(warn("the status has to be 200, 301, 302, 303, 307 or 308"));
        } else if from.contains('*') || from.contains("/:") {
            dynamic += 1;
        } else {
            fixed += 1;
        }
    }
    if fixed > 2000 || dynamic > 100 {
        warnings.push(
            "_redirects has more rules than Cloudflare allows (2,000, and 100 with * or :name). The rest are ignored."
                .into(),
        );
    }

    let routes = server_routes(root);
    if !routes.is_empty() {
        warnings.push(format!(
            "this build expects a server to answer {}. Supernova serves Astro sites as static files, so those addresses will show the 404 page unless they're prerendered.",
            routes.join(", ")
        ));
    }

    let mut blocks = 0;
    for (number, line) in lines(rules.headers.as_deref()) {
        let warn = |why: &str| format!("_headers line {number} is ignored: {why}");
        if line.len() > 2000 {
            warnings.push(warn("it's longer than 2,000 characters"));
        } else if line.starts_with('/') || line.starts_with("https://") {
            blocks += 1;
        } else if blocks == 0 {
            warnings.push(warn("it comes before the first path"));
        } else if !line.starts_with("! ") && !line.contains(':') {
            warnings.push(warn("it isn't a header, such as X-Frame-Options: DENY"));
        }
    }
    if blocks > 100 {
        warnings.push(
            "_headers has more than 100 paths, Cloudflare's limit. The rest are ignored.".into(),
        );
    }
    warnings
}

/// The lines that say something, with their numbers.
fn lines(text: Option<&str>) -> impl Iterator<Item = (usize, &str)> {
    text.unwrap_or_default()
        .lines()
        .enumerate()
        .map(|(index, line)| (index + 1, line.trim()))
        .filter(|(_, line)| !line.is_empty() && !line.starts_with('#'))
}

/// Every file under `root`, keyed by its URL path (`/about/index.html`).
pub fn manifest(root: &Path) -> Result<Manifest, Error> {
    let mut entries = BTreeMap::new();
    let mut files = HashMap::new();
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
            let url = format!("/{}", relative.to_string_lossy().replace('\\', "/"));
            let content = std::fs::read(&path).map_err(|e| Error::Site(e.to_string()))?;
            let size = content.len() as u64;
            if size > MAX_FILE_BYTES {
                return Err(Error::Site(format!(
                    "{url} is {} MB. Cloudflare serves files up to 25 MB.",
                    size / 1024 / 1024
                )));
            }
            let hash = hash(&content, &path);
            let mime = mime_guess::from_path(&path)
                .first_raw()
                .unwrap_or("application/octet-stream")
                .to_string();
            files.insert(hash.clone(), LocalAsset { path, mime });
            entries.insert(url, AssetEntry { hash, size });
            if entries.len() > MAX_FILES {
                return Err(Error::Site(format!(
                    "The build has more than {MAX_FILES} files, which is Cloudflare's limit."
                )));
            }
        }
    }

    if entries.is_empty() {
        return Err(Error::Site("The build output is empty.".into()));
    }

    Ok(Manifest { entries, files })
}

/// Publishes static sites to one Cloudflare account.
pub struct StaticHost {
    client: Cloudflare,
    account_id: String,
}

impl StaticHost {
    pub fn new(client: Cloudflare, account_id: impl Into<String>) -> Self {
        Self {
            client,
            account_id: account_id.into(),
        }
    }

    /// Uploads the site in `dir` as a new version of `script`, without
    /// sending traffic to it. Returns the version ID.
    pub async fn upload(&self, script: &str, dir: &Path, tag: &str) -> Result<String, Error> {
        self.upload_as(script, dir, tag, None).await
    }

    /// Uploads the site as a preview version reachable at its alias's URL
    /// (see `preview_url`), without sending production traffic to it.
    pub async fn upload_preview(
        &self,
        script: &str,
        dir: &Path,
        tag: &str,
        preview: &crate::cloudflare::Preview<'_>,
    ) -> Result<String, Error> {
        self.upload_as(script, dir, tag, Some(preview)).await
    }

    /// Where a preview uploaded with `alias` is served, turning on the
    /// Worker's version URLs if they're off.
    pub async fn preview_url(&self, script: &str, alias: &str) -> Result<String, Error> {
        self.client
            .enable_version_urls(&self.account_id, script)
            .await?;
        let subdomain = self.client.workers_subdomain(&self.account_id).await?;
        Ok(format!("https://{alias}-{script}.{subdomain}.workers.dev"))
    }

    async fn upload_as(
        &self,
        script: &str,
        dir: &Path,
        tag: &str,
        preview: Option<&crate::cloudflare::Preview<'_>>,
    ) -> Result<String, Error> {
        let manifest = manifest(dir)?;
        let session = self
            .client
            .assets_upload_session(&self.account_id, script, &manifest.entries)
            .await?;

        let mut token = session.jwt.clone();
        for bucket in &session.buckets {
            let mut uploads = Vec::with_capacity(bucket.len());
            for hash in bucket {
                let file = manifest.files.get(hash).ok_or_else(|| {
                    Error::Site(format!(
                        "Cloudflare asked for a file we didn't list ({hash})."
                    ))
                })?;
                let content = std::fs::read(&file.path).map_err(|e| Error::Site(e.to_string()))?;
                uploads.push(AssetUpload {
                    hash: hash.clone(),
                    content,
                    mime: file.mime.clone(),
                });
            }
            if let Some(done) = self
                .client
                .upload_assets(&self.account_id, &session.jwt, uploads)
                .await?
            {
                token = done;
            }
        }

        Ok(self
            .client
            .upload_static_version(&self.account_id, script, &token, tag, &rules(dir), preview)
            .await?)
    }

    /// Sends all of the site's traffic to `version_id`.
    pub async fn promote(&self, script: &str, version_id: &str) -> Result<(), Error> {
        Ok(self
            .client
            .deploy_version(&self.account_id, script, version_id)
            .await?)
    }

    /// Serves `hostname`, in the zone with Cloudflare ID `zone_id`, from the site.
    pub async fn attach_domain(
        &self,
        script: &str,
        zone_id: &str,
        hostname: &str,
    ) -> Result<(), Error> {
        Ok(self
            .client
            .attach_domain(&self.account_id, script, zone_id, hostname)
            .await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_lists_every_file_by_url_path() {
        let dir = std::env::temp_dir().join(format!("sn-manifest-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("about")).unwrap();
        std::fs::write(dir.join("index.html"), "<h1>Home</h1>").unwrap();
        std::fs::write(dir.join("about/index.html"), "<h1>About</h1>").unwrap();
        std::fs::write(dir.join("_redirects"), "/old /new 301").unwrap();
        std::fs::write(dir.join("_headers"), "").unwrap();

        let manifest = manifest(&dir).unwrap();
        let rules = rules(&dir);
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(
            manifest.entries.keys().collect::<Vec<_>>(),
            ["/about/index.html", "/index.html"]
        );
        let home = &manifest.entries["/index.html"];
        assert_eq!(home.size, 13);
        assert_eq!(home.hash.len(), 32);
        assert_eq!(manifest.files[&home.hash].mime, "text/html");
        assert_eq!(rules.redirects.as_deref(), Some("/old /new 301"));
        assert_eq!(rules.headers, None);
    }

    #[test]
    fn server_code_from_an_astro_adapter_stays_out() {
        let dir = std::env::temp_dir().join(format!("sn-adapter-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("_worker.js/chunks")).unwrap();
        std::fs::create_dir_all(dir.join("drafts")).unwrap();
        for (name, text) in [
            ("index.html", "<h1>Home</h1>"),
            ("_worker.js/index.js", "secret"),
            ("_worker.js/chunks/a.mjs", "secret"),
            (
                "_routes.json",
                r#"{"include":["/_server-islands/*","/_image","/api/*"]}"#,
            ),
            ("drafts/index.html", "Draft"),
            ("a.map", "{}"),
        ] {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let urls = |dir: &Path| {
            manifest(dir)
                .unwrap()
                .entries
                .into_keys()
                .collect::<Vec<_>>()
        };
        let without = urls(&dir);
        std::fs::write(dir.join(".assetsignore"), "*.map\ndrafts/\n!_worker.js\n").unwrap();
        let with = urls(&dir);
        let warnings = rule_warnings(&dir);
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(without, ["/a.map", "/drafts/index.html", "/index.html"]);
        assert_eq!(with, ["/index.html"]);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("a server to answer /api/*."));
    }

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

    #[test]
    fn rules_cloudflare_ignores_are_pointed_out() {
        let dir = std::env::temp_dir().join(format!("sn-rules-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("_redirects"),
            "# Moved\n/a /b\n/c https://x.test/:splat 301\n/lonely\nblog /news\n/d /e 404\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("_headers"),
            "X-Early: 1\n/*\n  X-Frame-Options: DENY\n  ! Server\n  nonsense\n",
        )
        .unwrap();
        let warnings = rule_warnings(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            warnings,
            [
                "_redirects line 4 is ignored: it needs a path and where to send it",
                "_redirects line 5 is ignored: the path has to start with a slash",
                "_redirects line 6 is ignored: the status has to be 200, 301, 302, 303, 307 or 308",
                "_headers line 1 is ignored: it comes before the first path",
                "_headers line 5 is ignored: it isn't a header, such as X-Frame-Options: DENY",
            ]
        );
    }
}
