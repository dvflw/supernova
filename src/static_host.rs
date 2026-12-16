//! `StaticHost`: puts a built static site on Workers static assets.
//!
//! Each deploy uploads only the files Cloudflare doesn't already have,
//! creates a new version of the site's Worker, and sends all traffic to it.
//! Rolling back deploys an earlier version again, with no upload.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest, Sha256};

use crate::cloudflare::{self, AssetEntry, AssetUpload, Cloudflare};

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

/// Every file under `root`, keyed by its URL path (`/about/index.html`).
pub fn manifest(root: &Path) -> Result<Manifest, Error> {
    let mut entries = BTreeMap::new();
    let mut files = HashMap::new();
    let mut pending = vec![root.to_path_buf()];

    while let Some(dir) = pending.pop() {
        let listing = std::fs::read_dir(&dir)
            .map_err(|e| Error::Site(format!("Couldn't read the build output: {e}")))?;
        for entry in listing {
            let entry = entry.map_err(|e| Error::Site(e.to_string()))?;
            let kind = entry.file_type().map_err(|e| Error::Site(e.to_string()))?;
            let path = entry.path();
            if kind.is_dir() {
                pending.push(path);
                continue;
            }
            // Symlinks could point outside the build output.
            if !kind.is_file() {
                continue;
            }
            let relative = path.strip_prefix(root).expect("walked from the root");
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
            .upload_static_version(&self.account_id, script, &token, tag, preview)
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

        let manifest = manifest(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(
            manifest.entries.keys().collect::<Vec<_>>(),
            ["/about/index.html", "/index.html"]
        );
        let home = &manifest.entries["/index.html"];
        assert_eq!(home.size, 13);
        assert_eq!(home.hash.len(), 32);
        assert_eq!(manifest.files[&home.hash].mime, "text/html");
    }
}
