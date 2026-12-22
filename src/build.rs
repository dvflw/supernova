//! Builds a site's source into static files.
//!
//! The worker downloads the commit's tarball from GitHub and writes a small
//! Dockerfile for the site's package manager. The build itself runs in a
//! fresh DigitalOcean MicroVM with Buildah ([`run_microvm`]), so client code
//! never runs on the droplet. Servers without MicroVMs set up can use the
//! `buildkitd` container instead ([`run_buildkit`]).

use std::path::{Path, PathBuf};
use std::time::Instant;

use laravel::db;
use laravel::prelude::*;
use laravel::process::Process;
use laravel::stream::StreamExt;
use serde_json::Value;

use crate::models::{Framework, Site};

/// The droplet's own build settings, read at boot from `BUILDKIT_HOST` and
/// `BUILD_PATH`. Builds prefer MicroVMs, which are set up under Settings →
/// Integrations (DigitalOcean and R2).
#[derive(Clone, Debug)]
pub struct BuildConfig {
    /// BuildKit's address, such as `tcp://buildkitd:1234`. Without one,
    /// deployments fail with a message saying builds aren't set up.
    pub buildkit_host: Option<String>,
    /// A scratch folder for sources and output, emptied after each build.
    pub work_dir: PathBuf,
}

impl Default for BuildConfig {
    fn default() -> Self {
        Self {
            buildkit_host: None,
            work_dir: std::env::temp_dir().join("supernova-builds"),
        }
    }
}

/// The most build output kept per deployment.
const LOG_LIMIT: i64 = 200 * 1024;

/// Builds give up after this long.
const BUILD_TIMEOUT_MINUTES: i64 = 15;

/// The Node.js image that builds JavaScript sites, pinned by digest. It's
/// the same image as the dashboard's own build stage in `Dockerfile`, which
/// Dependabot updates; a test fails until this follows.
const NODE_IMAGE: &str =
    "node:22-bookworm-slim@sha256:bb1bfa8eeb0ecbb463fc52f1b689d147b73f53cc57ab6cf0d22eb27504e27070";

/// How the build runs: the Dockerfile and where it puts the site.
#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    pub dockerfile: String,
    /// A plain-words summary for the log, such as "pnpm install, then pnpm run build".
    pub summary: String,
}

/// A path setting (root or output directory) that's safe to put in a
/// Dockerfile: relative, no `..`, and plain characters only.
pub fn is_safe_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && path.split('/').all(|part| {
            !part.is_empty()
                && part != ".."
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        })
}

/// A site's build settings.
#[derive(Clone, Debug, Default)]
pub struct Settings {
    pub framework: Option<Framework>,
    pub root_directory: Option<String>,
    pub build_command: Option<String>,
    pub output_directory: Option<String>,
    /// The site has environment variables: the checkout carries them in
    /// `ENV_FILE`, which install and build steps load and then delete.
    pub build_env: bool,
}

/// Where a build's environment variables sit in the checkout, from
/// `env_file`. Removed before the output is copied out, so it never ships.
pub const ENV_FILE: &str = ".supernova-env";

/// The site's variables as a shell file of `export KEY='value'` lines.
/// Keys are validated identifiers; values are single-quoted.
pub fn env_file(vars: &[(String, String)]) -> String {
    vars.iter()
        .map(|(key, value)| format!("export {key}='{}'\n", value.replace('\'', "'\\''")))
        .collect()
}

/// Writes `env_file(vars)` to `ENV_FILE` in `checkout`. Whatever the
/// repository put at that path (a file, a folder, or a symlink pointing
/// outside the checkout) is removed first, and the new file is created
/// without following links.
pub fn write_env_file(checkout: &Path, vars: &[(String, String)]) -> std::io::Result<()> {
    use std::io::Write;

    let path = checkout.join(ENV_FILE);
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(&path)?,
        Ok(_) => std::fs::remove_file(&path)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    file.write_all(env_file(vars).as_bytes())
}

impl Settings {
    pub fn of(site: &Site) -> Self {
        Self {
            framework: Some(site.framework),
            root_directory: site.root_directory.clone(),
            build_command: site.build_command.clone(),
            output_directory: site.output_directory.clone(),
            build_env: false,
        }
    }
}

/// Works out how to build a site from the source in `source` (already
/// inside the site's root directory).
pub fn recipe(site: &Settings, source: &Path) -> Result<Recipe, String> {
    let root = site.root_directory.as_deref().unwrap_or(".");
    if root != "." && !is_safe_path(root) {
        return Err(format!(
            "The root directory \"{root}\" isn't a plain relative path."
        ));
    }

    let package: Option<Value> = std::fs::read_to_string(source.join("package.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok());
    let has_build_script = package
        .as_ref()
        .is_some_and(|package| package["scripts"]["build"].is_string());

    let output = match (&site.output_directory, site.framework) {
        (Some(dir), _) => dir.clone(),
        (None, Some(Framework::Static)) if package.is_none() => ".".into(),
        _ => "dist".into(),
    };
    if output != "." && !is_safe_path(&output) {
        return Err(format!(
            "The output directory \"{output}\" isn't a plain relative path."
        ));
    }
    let workdir = if root == "." {
        "/src".into()
    } else {
        format!("/src/{root}")
    };
    let from = if output == "." {
        workdir.clone()
    } else {
        format!("{workdir}/{output}")
    };

    if site.framework == Some(Framework::Nextjs) && package.is_none() {
        return Err("A Next.js site needs a package.json in its root directory.".into());
    }

    // A plain static site: copy it as it is.
    if package.is_none() && site.build_command.is_none() {
        let path = if root == "." {
            output.clone()
        } else {
            format!("{root}/{output}")
        };
        return Ok(Recipe {
            dockerfile: format!("FROM scratch\nCOPY {path} /\n"),
            summary: "no build step, uploading the files as they are".into(),
        });
    }

    let (install, run) = if source.join("pnpm-lock.yaml").exists() {
        ("pnpm install --frozen-lockfile", "pnpm run")
    } else if source.join("yarn.lock").exists() {
        ("yarn install", "yarn run")
    } else if source.join("package-lock.json").exists() {
        ("npm ci", "npm run")
    } else if package.is_some() {
        ("npm install", "npm run")
    } else {
        ("true", "npm run")
    };

    let build = match &site.build_command {
        Some(command) => {
            if command.contains('\n') || command.contains('\r') {
                return Err("The build command must be one line.".into());
            }
            command.clone()
        }
        None if has_build_script => format!("{run} build"),
        None => {
            return Err(
                "package.json has no \"build\" script. Add one, or set a build command for the site."
                    .into(),
            );
        }
    };

    if site.framework == Some(Framework::Nextjs) {
        return Ok(nextjs_recipe(root, install, &build, site.build_env));
    }
    let (load, unload) = env_steps("/src", site.build_env);

    let dockerfile = format!(
        "FROM {NODE_IMAGE} AS build\n\
         ENV CI=true NODE_ENV=production NPM_CONFIG_PRODUCTION=false\n\
         RUN corepack enable\n\
         WORKDIR /src\n\
         COPY . .\n\
         WORKDIR {workdir}\n\
         RUN {load}{install}\n\
         RUN {load}{build}\n\
         {unload}\
         FROM scratch\n\
         COPY --from=build {from} /\n"
    );

    Ok(Recipe {
        dockerfile,
        summary: format!("{install}, then {build}, serving {output}"),
    })
}

/// A Next.js site becomes an image that runs `next start` on port 3000 as
/// the unprivileged `node` user. The whole checkout comes along (with its
/// `node_modules`), so monorepo workspaces and `next.config` keep working.
/// The prefix that loads `ENV_FILE` into a `RUN` step, and the step that
/// deletes it; both empty without variables.
fn env_steps(checkout: &str, build_env: bool) -> (String, String) {
    if build_env {
        (
            format!(". {checkout}/{ENV_FILE} && "),
            format!("RUN rm -f {checkout}/{ENV_FILE}\n"),
        )
    } else {
        (String::new(), String::new())
    }
}

fn nextjs_recipe(root: &str, install: &str, build: &str, build_env: bool) -> Recipe {
    let (load, unload) = env_steps("/app", build_env);
    let app = if root == "." {
        "/app".to_string()
    } else {
        format!("/app/{root}")
    };
    let dockerfile = format!(
        "FROM {NODE_IMAGE} AS build\n\
         ENV CI=true NEXT_TELEMETRY_DISABLED=1 NPM_CONFIG_PRODUCTION=false\n\
         RUN corepack enable\n\
         WORKDIR /app\n\
         COPY . .\n\
         WORKDIR {app}\n\
         RUN {load}{install}\n\
         RUN {load}NODE_ENV=production {build}\n\
         RUN rm -rf .next/cache\n\
         {unload}\
         FROM {NODE_IMAGE}\n\
         ENV NODE_ENV=production NEXT_TELEMETRY_DISABLED=1 PORT={port} HOSTNAME=0.0.0.0\n\
         COPY --from=build --chown=node:node /app /app\n\
         WORKDIR {app}\n\
         USER node\n\
         EXPOSE {port}\n\
         CMD [\"node_modules/.bin/next\", \"start\", \"--port\", \"{port}\"]\n",
        port = crate::runtime::PORT,
    );
    Recipe {
        dockerfile,
        summary: format!("{install}, then {build}, running next start"),
    }
}

/// Appends build output to a deployment's log, writing to the database at
/// most once a second so a chatty build doesn't flood it.
pub struct BuildLog {
    deployment_id: i64,
    pending: String,
    flushed_at: Instant,
}

impl BuildLog {
    pub fn new(deployment_id: i64) -> Self {
        Self {
            deployment_id,
            pending: String::new(),
            flushed_at: Instant::now(),
        }
    }

    pub async fn line(&mut self, text: impl AsRef<str>) -> laravel::Result<()> {
        self.pending.push_str(text.as_ref());
        self.pending.push('\n');
        self.flush().await
    }

    pub async fn chunk(&mut self, text: &str) -> laravel::Result<()> {
        self.pending.push_str(text);
        if self.flushed_at.elapsed().as_millis() >= 1000 {
            self.flush().await?;
        }
        Ok(())
    }

    pub async fn flush(&mut self) -> laravel::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let text = std::mem::take(&mut self.pending);
        let id = self.deployment_id;
        db::query!(
            "UPDATE deployments SET log = right(coalesce(log, '') || {text}::text, {LOG_LIMIT}::int) WHERE id = {id}"
        )
        .update()
        .await?;
        self.flushed_at = Instant::now();
        Ok(())
    }
}

/// Unpacks a GitHub tarball into `dest`, dropping its top-level folder.
pub async fn unpack(tarball: &[u8], dest: &Path) -> laravel::Result<()> {
    std::fs::create_dir_all(dest)?;
    let archive = dest.with_extension("tar.gz");
    std::fs::write(&archive, tarball)?;

    let result = Process::new([
        "tar",
        "-xzf",
        &archive.to_string_lossy(),
        "--strip-components=1",
        "--no-same-owner",
        "-C",
        &dest.to_string_lossy(),
    ])
    .timeout(2.minutes())
    .run()
    .await;
    let _ = std::fs::remove_file(&archive);

    let result = result?;
    if result.failed() {
        return Err(laravel::Error::msg(format!(
            "Couldn't unpack the source: {}",
            result.error_output().trim()
        )));
    }
    Ok(())
}

/// Builds the Dockerfile in `recipe_dir` with `context` as its context and
/// writes the final stage's files to `output`, streaming BuildKit's
/// progress into the log. Returns an error with the reason when it fails.
pub async fn run_buildkit(
    buildkit_host: &str,
    context: &Path,
    recipe_dir: &Path,
    output: &Path,
    log: &mut BuildLog,
) -> laravel::Result<()> {
    let mut build = Process::new([
        "buildctl".to_string(),
        "--addr".into(),
        buildkit_host.into(),
        "build".into(),
        "--frontend".into(),
        "dockerfile.v0".into(),
        "--local".into(),
        format!("context={}", context.display()),
        "--local".into(),
        format!("dockerfile={}", recipe_dir.display()),
        "--output".into(),
        format!("type=local,dest={}", output.display()),
        "--progress".into(),
        "plain".into(),
    ])
    // buildctl needs nothing from Supernova's environment, and the build
    // must never see its secrets.
    .without_inheriting_env()
    .env("PATH", "/usr/local/bin:/usr/bin:/bin")
    .timeout(BUILD_TIMEOUT_MINUTES.minutes())
    .quietly()
    .start()?;

    let mut chunks = build.chunks();
    while let Some(output) = chunks.next().await {
        log.chunk(&output.text()).await?;
    }
    drop(chunks);
    log.flush().await?;

    let result = build.wait().await?;
    if result.failed() {
        return Err(laravel::Error::msg(
            "The build failed. The log above shows where.",
        ));
    }
    Ok(())
}

/// How often the worker asks a MicroVM for build progress.
const POLL_SECONDS: i64 = 2;

/// What a MicroVM build hands back.
pub enum Output<'a> {
    /// The final stage's files, unpacked into this folder (static sites).
    Files(&'a Path),
    /// The image, tagged `tag`, as a gzipped Docker archive at `archive`
    /// (Next.js sites). Trivy's report on it lands at `scan`, when the scan
    /// finished.
    Image {
        tag: &'a str,
        archive: &'a Path,
        scan: &'a Path,
    },
}

/// Builds `dir/source` with the Dockerfile in `dir/recipe` in a fresh
/// MicroVM, and hands back `output`.
///
/// The outer error is Supernova's or DigitalOcean's problem and worth a
/// retry; the inner one means the build itself failed.
pub async fn run_microvm(
    settings: &crate::microvm::Settings,
    bucket: &crate::r2::Bucket,
    deployment_id: i64,
    dir: &Path,
    output: Output<'_>,
    log: &mut BuildLog,
) -> laravel::Result<Result<(), String>> {
    let bundle = dir.join("bundle.tar.gz");
    pack(dir, &["source", "recipe"], &bundle).await?;

    let prefix = format!(
        "deployments/{deployment_id}/{}",
        dir.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    );
    let bundle_key = format!("{prefix}/bundle.tar.gz");
    let output_key = format!("{prefix}/output.tar.gz");
    let scan_key = format!("{prefix}/scan.json");
    let scanned = matches!(output, Output::Image { .. });

    let result = build_remotely(
        settings,
        bucket,
        deployment_id,
        &bundle,
        Keys {
            bundle: &bundle_key,
            output: &output_key,
            scan: &scan_key,
        },
        dir,
        output,
        log,
    )
    .await;

    // The bucket holds private source and output: delete them whatever
    // happened, since a retry uses a fresh prefix.
    let _ = std::fs::remove_file(&bundle);
    let keys = [&bundle_key, &output_key, &scan_key];
    for key in &keys[..if scanned { 3 } else { 2 }] {
        if let Err(error) = bucket.delete(key).await {
            tracing::warn!(key, %error, "couldn't delete a build object from R2");
        }
    }
    result
}

/// Where a build's objects sit in the bucket.
struct Keys<'a> {
    bundle: &'a str,
    output: &'a str,
    scan: &'a str,
}

#[allow(clippy::too_many_arguments)]
async fn build_remotely(
    settings: &crate::microvm::Settings,
    bucket: &crate::r2::Bucket,
    deployment_id: i64,
    bundle: &Path,
    keys: Keys<'_>,
    dir: &Path,
    output: Output<'_>,
    log: &mut BuildLog,
) -> laravel::Result<Result<(), String>> {
    bucket.upload(keys.bundle, bundle).await?;
    let _ = std::fs::remove_file(bundle);

    let mut environment = std::collections::BTreeMap::from([
        ("SN_SOURCE_URL".to_string(), bucket.link("GET", keys.bundle)),
        ("SN_OUTPUT_URL".into(), bucket.link("PUT", keys.output)),
    ]);
    match &output {
        Output::Files(_) => {
            environment.insert("SN_MODE".into(), "files".into());
        }
        Output::Image { tag, .. } => {
            environment.insert("SN_MODE".into(), "image".into());
            environment.insert("SN_IMAGE".into(), tag.to_string());
            environment.insert("SN_SCAN_URL".into(), bucket.link("PUT", keys.scan));
        }
    }
    let vms = crate::microvm::MicroVms::new(settings.clone());
    log.line("Starting a build machine").await?;
    let vm = vms
        .create(&format!("sn-build-{deployment_id}"), &environment)
        .await?;

    let result = watch(&vms, &vm.id, log).await;
    if let Err(error) = vms.delete(&vm.id).await {
        tracing::warn!(vm = %vm.id, %error, "couldn't delete a build MicroVM");
    }

    match (result?, output) {
        (Ok(()), Output::Files(folder)) => {
            let archive = dir.join("output.tar.gz");
            bucket.download(keys.output, &archive).await?;
            unpack_into(&archive, folder).await.map(Ok)
        }
        (Ok(()), Output::Image { archive, scan, .. }) => {
            bucket.download(keys.output, archive).await?;
            // The report is missing when the scan didn't finish, which
            // never holds up a deploy.
            if let Err(error) = bucket.download(keys.scan, scan).await {
                tracing::info!(%error, "no image scan report");
                let _ = std::fs::remove_file(scan);
            }
            Ok(Ok(()))
        }
        (Err(failure), _) => Ok(Err(failure)),
    }
}

/// Starts the build once the MicroVM is up, then streams its log until it
/// exits or runs out of time.
async fn watch(
    vms: &crate::microvm::MicroVms,
    id: &str,
    log: &mut BuildLog,
) -> laravel::Result<Result<(), String>> {
    let started = Instant::now();
    let timeout = std::time::Duration::from_secs(BUILD_TIMEOUT_MINUTES as u64 * 60);
    let pause = || laravel::task::sleep(POLL_SECONDS.seconds());

    // Booting takes about half a minute.
    loop {
        if vms.start_build(id).await? {
            break;
        }
        if started.elapsed() > std::time::Duration::from_secs(180) {
            let vm = vms.get(id).await?;
            return Err(laravel::Error::msg(format!(
                "The build machine didn't start ({}).",
                vm.failure_reason.unwrap_or(vm.state)
            )));
        }
        pause().await;
    }
    log.line("Build machine ready").await?;

    let mut offset = 0;
    loop {
        let progress = vms.poll(id, offset).await?;
        offset += progress.log.len();
        log.chunk(&String::from_utf8_lossy(&progress.log)).await?;
        // A full chunk means there's more log to read, even after the build
        // exits: the end of a failed build's log says why.
        if progress.log.len() >= crate::microvm::POLL_LIMIT {
            continue;
        }
        if let Some(code) = progress.exit_code {
            log.flush().await?;
            return Ok(if code == 0 {
                Ok(())
            } else {
                Err("The build failed. The log above shows where.".into())
            });
        }
        if started.elapsed() > timeout {
            log.flush().await?;
            return Ok(Err(format!(
                "The build took longer than {BUILD_TIMEOUT_MINUTES} minutes and was stopped."
            )));
        }
        pause().await;
    }
}

/// Packs `entries` of `dir` into a gzipped tarball at `archive`.
async fn pack(dir: &Path, entries: &[&str], archive: &Path) -> laravel::Result<()> {
    let mut command = vec![
        "tar".to_string(),
        "-czf".into(),
        archive.to_string_lossy().into_owned(),
        "-C".into(),
        dir.to_string_lossy().into_owned(),
    ];
    command.extend(entries.iter().map(|entry| entry.to_string()));
    let result = Process::new(command).timeout(5.minutes()).run().await?;
    if result.failed() {
        return Err(laravel::Error::msg(format!(
            "Couldn't pack the source: {}",
            result.error_output().trim()
        )));
    }
    Ok(())
}

/// Unpacks a build's output tarball into `dest`.
async fn unpack_into(archive: &Path, dest: &Path) -> laravel::Result<()> {
    std::fs::create_dir_all(dest)?;
    let result = Process::new([
        "tar",
        "-xzf",
        &archive.to_string_lossy(),
        "--no-same-owner",
        "-C",
        &dest.to_string_lossy(),
    ])
    .timeout(5.minutes())
    .run()
    .await;
    let _ = std::fs::remove_file(archive);
    let result = result?;
    if result.failed() {
        return Err(laravel::Error::msg(format!(
            "Couldn't unpack the build output: {}",
            result.error_output().trim()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_builds_use_the_same_node_image_as_the_dashboard() {
        let dockerfile = include_str!("../Dockerfile");
        assert!(
            dockerfile.contains(&format!("library/{NODE_IMAGE} ")),
            "update NODE_IMAGE to the node image in Dockerfile"
        );
    }

    fn source(files: &[(&str, &str)]) -> PathBuf {
        // Tests run in parallel, often with the same file names, so each
        // gets its own folder.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "sn-recipe-{}-{n}-{}",
            std::process::id(),
            files
                .iter()
                .map(|(name, _)| *name)
                .collect::<Vec<_>>()
                .join("-")
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, content) in files {
            std::fs::write(dir.join(name), content).unwrap();
        }
        dir
    }

    fn astro() -> Settings {
        Settings {
            framework: Some(Framework::Astro),
            ..Settings::default()
        }
    }

    #[test]
    fn the_lockfile_picks_the_package_manager() {
        let dir = source(&[
            ("package.json", r#"{"scripts":{"build":"astro build"}}"#),
            ("pnpm-lock.yaml", ""),
        ]);
        let recipe = recipe(&astro(), &dir).unwrap();

        assert!(
            recipe
                .dockerfile
                .contains("RUN pnpm install --frozen-lockfile\nRUN pnpm run build\n")
        );
        assert!(
            recipe
                .dockerfile
                .ends_with("COPY --from=build /src/dist /\n")
        );
    }

    #[test]
    fn settings_override_the_command_and_folders() {
        let dir = source(&[("package.json", "{}"), ("package-lock.json", "")]);
        let settings = Settings {
            root_directory: Some("apps/web".into()),
            build_command: Some("npm run build:site".into()),
            output_directory: Some("public".into()),
            ..astro()
        };
        let recipe = recipe(&settings, &dir).unwrap();

        assert!(
            recipe
                .dockerfile
                .contains("WORKDIR /src/apps/web\nRUN npm ci\nRUN npm run build:site\n")
        );
        assert!(
            recipe
                .dockerfile
                .ends_with("COPY --from=build /src/apps/web/public /\n")
        );
    }

    #[test]
    fn variables_are_loaded_for_install_and_build_then_deleted() {
        let dir = source(&[
            ("package.json", r#"{"scripts":{"build":"astro build"}}"#),
            ("package-lock.json", ""),
        ]);
        let settings = Settings {
            framework: Some(Framework::Astro),
            build_env: true,
            ..Settings::default()
        };
        let recipe = recipe(&settings, &dir).unwrap();

        assert!(recipe.dockerfile.contains(
            "RUN . /src/.supernova-env && npm ci\nRUN . /src/.supernova-env && npm run build\nRUN rm -f /src/.supernova-env\nFROM scratch\n"
        ));
    }

    #[test]
    fn the_env_file_replaces_a_symlink_instead_of_following_it() {
        let dir = source(&[("package.json", "{}")]);
        let outside = dir.with_extension("outside");
        std::fs::write(&outside, "untouched").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join(ENV_FILE)).unwrap();

        write_env_file(&dir, &[("A".into(), "b".into())]).unwrap();

        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "untouched");
        let meta = std::fs::symlink_metadata(dir.join(ENV_FILE)).unwrap();
        assert!(meta.file_type().is_file());
        assert_eq!(
            std::fs::read_to_string(dir.join(ENV_FILE)).unwrap(),
            "export A='b'\n"
        );
        let _ = std::fs::remove_file(outside);
    }

    #[test]
    fn a_nextjs_site_needs_a_package_json() {
        let dir = source(&[("index.html", "<h1>Hi</h1>")]);
        let settings = Settings {
            framework: Some(Framework::Nextjs),
            ..Settings::default()
        };
        assert_eq!(
            recipe(&settings, &dir).unwrap_err(),
            "A Next.js site needs a package.json in its root directory."
        );
    }

    #[test]
    fn the_env_file_quotes_every_value() {
        let file = env_file(&[
            ("API_URL".into(), "https://api.test".into()),
            ("QUOTE".into(), "it's $HOME `x`".into()),
        ]);
        assert_eq!(
            file,
            "export API_URL='https://api.test'\nexport QUOTE='it'\\''s $HOME `x`'\n"
        );
        let output = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("{file}printf %s \"$QUOTE\""))
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout), "it's $HOME `x`");
    }

    #[test]
    fn nextjs_sites_become_an_image_that_runs_next_start() {
        let dir = source(&[
            ("package.json", r#"{"scripts":{"build":"next build"}}"#),
            ("package-lock.json", ""),
        ]);
        let settings = Settings {
            framework: Some(Framework::Nextjs),
            ..Settings::default()
        };
        let recipe = recipe(&settings, &dir).unwrap();

        assert!(
            recipe
                .dockerfile
                .contains("RUN npm ci\nRUN NODE_ENV=production npm run build\n")
        );
        assert!(recipe.dockerfile.contains("USER node\n"));
        assert!(
            recipe
                .dockerfile
                .ends_with("CMD [\"node_modules/.bin/next\", \"start\", \"--port\", \"3000\"]\n")
        );
    }

    #[test]
    fn plain_static_sites_are_copied_as_they_are() {
        let dir = source(&[("index.html", "<h1>Hi</h1>")]);
        let settings = Settings {
            framework: Some(Framework::Static),
            ..Settings::default()
        };

        assert_eq!(
            recipe(&settings, &dir).unwrap().dockerfile,
            "FROM scratch\nCOPY . /\n"
        );
    }

    #[test]
    fn a_missing_build_script_or_unsafe_path_is_explained() {
        let dir = source(&[("package.json", r#"{"scripts":{}}"#)]);
        assert!(
            recipe(&astro(), &dir)
                .unwrap_err()
                .contains("no \"build\" script")
        );

        let escape = Settings {
            output_directory: Some("../etc".into()),
            ..astro()
        };
        assert!(
            recipe(&escape, &dir)
                .unwrap_err()
                .contains("isn't a plain relative path")
        );
        assert!(!is_safe_path("/etc"));
        assert!(is_safe_path("apps/web"));
    }
}
