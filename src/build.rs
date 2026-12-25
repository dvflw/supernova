//! Builds a site's source into static files.
//!
//! The worker downloads the commit's tarball from GitHub and writes a small
//! Dockerfile for the site's package manager. The build itself runs with
//! Buildah on a build machine ([`run_remotely`], [`crate::machines`]), or in
//! a container on this server when an admin picked that ([`run_here`]).
//! Static sites can use the `buildkitd` container instead ([`run_buildkit`]).

use std::path::{Path, PathBuf};
use std::time::Instant;

use laravel::db;
use laravel::prelude::*;
use laravel::process::Process;
use laravel::stream::StreamExt;
use serde_json::Value;

use crate::deploy_steps;
use crate::machines::Machine;
use crate::models::{Framework, Site};

/// The droplet's own build settings, read at boot from `BUILDKIT_HOST` and
/// `BUILD_PATH`. Builds prefer a build machine, set up under Settings →
/// Integrations with a build bucket.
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
    /// The build restores and saves the site's cache (`CACHE_IN`).
    pub cached: bool,
    /// For a site without a build step, the folder (from the repository's
    /// root) that's published as it is.
    pub copies: Option<String>,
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
    /// Keep dependencies and the framework's build cache between builds.
    /// Only MicroVM builds can (`deploy/builder/sn-build` serves the cache).
    pub cache: bool,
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
            cache: false,
        }
    }
}

/// Where `sn-build` serves the saved cache and takes the new one, as plain
/// tar streams on the MicroVM's loopback. The build machine can't mount a
/// folder into a build, and this way client code never sees the signed links
/// to the bucket. When nothing listens there, the steps do nothing.
const CACHE_IN: u16 = 9101;
const CACHE_OUT: u16 = 9102;

/// A cache bigger than this starts over: a package manager's cache only
/// ever grows.
const CACHE_LIMIT_MB: u32 = 1024;

/// The environment that points every package manager at `/cache`.
const CACHE_ENV: &str = "ENV npm_config_cache=/cache/npm npm_config_store_dir=/cache/pnpm pnpm_config_store_dir=/cache/pnpm YARN_CACHE_FOLDER=/cache/yarn YARN_GLOBAL_FOLDER=/cache/yarn-berry COREPACK_HOME=/cache/corepack\n";

/// The Dockerfile parts that restore and save the cache around a build whose
/// framework keeps its own cache in `build_cache` (such as `.next/cache`).
struct CacheSteps {
    /// Before the install step.
    restore: String,
    /// In front of the build command: puts the framework's cache in place.
    before_build: String,
    /// After the build.
    save: String,
}

fn cache_steps(cache: bool, build_cache: &str) -> CacheSteps {
    if !cache {
        return CacheSteps {
            restore: String::new(),
            before_build: String::new(),
            save: String::new(),
        };
    }
    let parent = build_cache.rsplit_once('/').map_or(".", |(dir, _)| dir);
    CacheSteps {
        restore: format!(
            "{CACHE_ENV}\
             RUN mkdir -p /cache && node -e 'require(\"net\").connect({CACHE_IN},\"127.0.0.1\").on(\"error\",()=>{{}}).pipe(process.stdout)' | tar -x -C /cache 2>/dev/null || true\n"
        ),
        before_build: format!(
            "if [ -d /cache/build ]; then mkdir -p {parent} && rm -rf {build_cache} && mv /cache/build {build_cache}; fi && "
        ),
        save: format!(
            "RUN if [ -d {build_cache} ]; then rm -rf /cache/build && mv {build_cache} /cache/build; fi; \
             big() {{ [ \"$(du -sm /cache | cut -f1)\" -gt {CACHE_LIMIT_MB} ]; }}; \
             if big; then rm -rf /cache/npm /cache/pnpm /cache/yarn /cache/yarn-berry; fi; \
             if big; then rm -rf /cache/build; fi; \
             tar -c -C /cache . | node -e 'const s=require(\"net\").connect({CACHE_OUT},\"127.0.0.1\");s.on(\"error\",()=>process.exit(0));process.stdin.pipe(s)' || true\n"
        ),
    }
}

/// Prints a line the worker reads as the start of a step
/// (`crate::deploy_steps`).
fn mark(step: &str) -> String {
    format!("echo \"@sn {step} $(date +%s)\" && ")
}

/// The Node.js major versions a site can ask for, and the one it gets
/// without asking.
const NODE_MAJORS: [u32; 5] = [18, 20, 22, 24, 26];
const DEFAULT_NODE: u32 = 22;

/// The major version a Node.js version setting asks for, such as `22` for
/// `v22.1.0`, `^22` or `22.x`. An open range (`>=18`) gets the default when
/// it's new enough. `None` when it names nothing we can build with.
fn node_major(wanted: &str) -> Option<u32> {
    let wanted = wanted.trim().to_ascii_lowercase();
    let codename = wanted.strip_prefix("lts/").unwrap_or(&wanted);
    let major = match codename {
        "*" | "node" | "lts" | "latest" | "current" => DEFAULT_NODE,
        "hydrogen" => 18,
        "iron" => 20,
        "jod" => 22,
        "krypton" => 24,
        _ => {
            // Of `18 || 20 || 22`, the newest.
            let part = wanted.rsplit("||").next().unwrap_or_default().trim();
            let digits: String = part
                .chars()
                .skip_while(|c| !c.is_ascii_digit())
                .take_while(char::is_ascii_digit)
                .collect();
            let least: u32 = digits.parse().ok()?;
            if part.starts_with('>') && !part.contains('<') {
                if least <= DEFAULT_NODE {
                    DEFAULT_NODE
                } else {
                    NODE_MAJORS.into_iter().find(|major| *major >= least)?
                }
            } else {
                least
            }
        }
    };
    NODE_MAJORS.contains(&major).then_some(major)
}

/// The image for the Node.js version the site asks for in `.nvmrc`,
/// `.node-version` or package.json's `engines.node`, looking in its own
/// folder, then the repository's. Also a note for the log when it matters.
fn node_image(source: &Path, checkout: &Path, package: Option<&Value>) -> (String, Option<String>) {
    let mut asked = None;
    for dir in [source, checkout] {
        for file in [".nvmrc", ".node-version"] {
            if asked.is_none()
                && let Ok(text) = std::fs::read_to_string(dir.join(file))
            {
                let first = text.lines().next().unwrap_or_default().trim().to_string();
                asked = (!first.is_empty()).then_some((file, first));
            }
        }
    }
    let asked = asked.or_else(|| {
        let engines = package?["engines"]["node"].as_str()?;
        Some(("package.json", engines.to_string()))
    });
    let Some((file, wanted)) = asked else {
        return (NODE_IMAGE.into(), None);
    };
    match node_major(&wanted) {
        Some(DEFAULT_NODE) => (NODE_IMAGE.into(), None),
        Some(major) => (
            format!("node:{major}-bookworm-slim"),
            Some(format!("on Node.js {major} (from {file})")),
        ),
        None => {
            let wanted: String = wanted
                .chars()
                .filter(|c| !c.is_control())
                .take(40)
                .collect();
            (
                NODE_IMAGE.into(),
                Some(format!(
                    "on Node.js {DEFAULT_NODE}, since \"{wanted}\" in {file} isn't a version Supernova has"
                )),
            )
        }
    }
}

/// Installs Bun, which the Node.js image comes without: the exact version in
/// package.json's `packageManager`, or the newest 1.x. Its packages aren't
/// kept in the site's cache: Bun stores them unpacked, so fetching them from
/// npm again is faster than moving that cache to and from the bucket.
fn bun_setup(package: Option<&Value>) -> String {
    let version = package
        .and_then(|package| package["packageManager"].as_str())
        .and_then(|manager| manager.strip_prefix("bun@"))
        // `bun@1.3.0+sha256.…` may carry a hash.
        .map(|version| version.split('+').next().unwrap_or_default())
        .filter(|version| {
            version.starts_with(|c: char| c.is_ascii_digit())
                && version
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
        })
        .unwrap_or("1");
    format!("npm install -g bun@{version}")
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
            cached: false,
            copies: Some(path),
        });
    }

    let has_lock = |names: &[&str]| names.iter().any(|name| source.join(name).exists());
    let bun_install = format!(
        "{} && bun install --frozen-lockfile",
        bun_setup(package.as_ref())
    );
    let (install, run) = if source.join("pnpm-lock.yaml").exists() {
        ("pnpm install --frozen-lockfile", "pnpm run")
    } else if source.join("yarn.lock").exists() {
        ("yarn install", "yarn run")
    } else if source.join("package-lock.json").exists() {
        ("npm ci", "npm run")
    } else if has_lock(&["bun.lock", "bun.lockb"]) {
        (bun_install.as_str(), "bun run")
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

    // `source` is the site's folder in the checkout.
    let mut checkout = source;
    if root != "." {
        for _ in root.split('/') {
            checkout = checkout.parent().unwrap_or(checkout);
        }
    }
    let (node, node_note) = node_image(source, checkout, package.as_ref());

    let mut recipe = if site.framework == Some(Framework::Nextjs) {
        nextjs_recipe(site, root, &node, install, &build)
    } else {
        static_recipe(site, &workdir, &node, install, &build, &output, &from)
    };
    if let Some(note) = node_note {
        recipe.summary = format!("{}, {note}", recipe.summary);
    }
    Ok(recipe)
}

fn static_recipe(
    site: &Settings,
    workdir: &str,
    node: &str,
    install: &str,
    build: &str,
    output: &str,
    from: &str,
) -> Recipe {
    let (load, unload) = env_steps("/src", site.build_env);
    let cache = cache_steps(site.cache, "node_modules/.astro");

    let dockerfile = format!(
        "FROM {node} AS build\n\
         ENV CI=true NODE_ENV=production NPM_CONFIG_PRODUCTION=false\n\
         {restore}\
         {COREPACK}\
         WORKDIR /src\n\
         COPY . .\n\
         WORKDIR {workdir}\n\
         RUN {start_install}{load}{install}\n\
         RUN {start_build}{before_build}{load}{build}\n\
         {unload}\
         {save}\
         FROM scratch\n\
         COPY --from=build {from} /\n",
        restore = cache.restore,
        before_build = cache.before_build,
        save = cache.save,
        start_install = mark("install"),
        start_build = mark("build"),
    );

    Recipe {
        dockerfile,
        summary: format!("{install}, then {build}, serving {output}"),
        cached: site.cache,
        copies: None,
    }
}

/// Node.js 25 and later come without Corepack.
const COREPACK: &str =
    "RUN command -v corepack > /dev/null || npm install -g corepack; corepack enable\n";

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

/// A Next.js site becomes an image that serves it on port 3000 as the
/// unprivileged `node` user.
///
/// Next.js is asked for its standalone output, which holds only the files
/// the server uses, so the image is a fraction of the size. `next.config`
/// needs no change; a site can opt out with an empty
/// `NEXT_PRIVATE_STANDALONE` variable. Without standalone output (an old
/// Next.js, a custom `distDir`) the whole checkout comes along and runs
/// `next start`.
fn nextjs_recipe(site: &Settings, root: &str, node: &str, install: &str, build: &str) -> Recipe {
    let (load, unload) = env_steps("/app", site.build_env);
    let cache = cache_steps(site.cache, ".next/cache");
    let app = if root == "." {
        "/app".to_string()
    } else {
        format!("/app/{root}")
    };
    let out = app.replacen("/app", "/out", 1);
    let port = crate::runtime::PORT;
    let dockerfile = format!(
        "FROM {node} AS build\n\
         ENV CI=true NEXT_TELEMETRY_DISABLED=1 NPM_CONFIG_PRODUCTION=false\n\
         {restore}\
         {COREPACK}\
         WORKDIR /app\n\
         COPY . .\n\
         WORKDIR {app}\n\
         RUN {start_install}{load}{install}\n\
         RUN {start_build}{before_build}export NEXT_PRIVATE_STANDALONE=1 NEXT_PRIVATE_OUTPUT_TRACE_ROOT=/app && {load}export NODE_ENV=production && {build}\n\
         {unload}\
         {save}\
         RUN {start_package}rm -rf .next/cache && server= && \
         if [ -f .next/standalone/{root}/server.js ]; then server=/out; \
         elif [ -f .next/standalone/server.js ]; then server={out}; fi && \
         if [ -n \"$server\" ]; then \
         mkdir -p \"$server\" {out}/.next && cp -a .next/standalone/. \"$server\"/ && \
         rm -rf {out}/public {out}/.next/static && \
         if [ -d public ]; then cp -a public {out}/public; fi && \
         cp -a .next/static {out}/.next/static && \
         echo 'exec node server.js' > /out/.supernova-start; \
         else rm -rf .next/standalone && mv /app /out && \
         echo 'exec node_modules/.bin/next start --port {port}' > /out/.supernova-start; fi\n\
         FROM {node}\n\
         ENV NODE_ENV=production NEXT_TELEMETRY_DISABLED=1 PORT={port} HOSTNAME=0.0.0.0\n\
         COPY --from=build --chown=node:node /out /app\n\
         WORKDIR {app}\n\
         USER node\n\
         EXPOSE {port}\n\
         CMD [\"sh\", \"/app/.supernova-start\"]\n",
        restore = cache.restore,
        before_build = cache.before_build,
        save = cache.save,
        start_install = mark("install"),
        start_build = mark("build"),
        start_package = mark("package"),
    );
    Recipe {
        dockerfile,
        summary: format!("{install}, then {build}, running it with Next.js"),
        cached: site.cache,
        copies: None,
    }
}

/// Appends build output to a deployment's log, writing to the database at
/// most once a second so a chatty build doesn't flood it.
pub struct BuildLog {
    deployment_id: i64,
    pending: String,
    /// The start of a line whose end hasn't arrived.
    partial: String,
    flushed_at: Instant,
}

impl BuildLog {
    pub fn new(deployment_id: i64) -> Self {
        Self {
            deployment_id,
            pending: String::new(),
            partial: String::new(),
            flushed_at: Instant::now(),
        }
    }

    /// Notes that a step of the deployment starts now.
    pub async fn step(&mut self, step: &str) -> laravel::Result<()> {
        self.end_line();
        self.flush().await?;
        deploy_steps::start(self.deployment_id, step).await
    }

    pub async fn line(&mut self, text: impl AsRef<str>) -> laravel::Result<()> {
        self.end_line();
        self.pending.push_str(text.as_ref());
        self.pending.push('\n');
        self.flush().await
    }

    /// Adds build output, which may stop in the middle of a line. Lines
    /// that mark a step are recorded instead of shown.
    pub async fn chunk(&mut self, text: &str) -> laravel::Result<()> {
        for piece in text.split_inclusive('\n') {
            self.partial.push_str(piece);
            if !piece.ends_with('\n') {
                break;
            }
            let line = std::mem::take(&mut self.partial);
            match deploy_steps::parse_mark(&line) {
                Some((step, at)) => {
                    if let Ok(at) = laravel::time::Timestamp::from_second(at) {
                        // The step notes where in the log it starts.
                        self.flush().await?;
                        deploy_steps::start_at(self.deployment_id, step, at).await?;
                    }
                }
                None => self.pending.push_str(&line),
            }
        }
        if self.flushed_at.elapsed().as_millis() >= 1000 {
            self.flush().await?;
        }
        Ok(())
    }

    /// Keeps a last line that never ended.
    fn end_line(&mut self) {
        if !self.partial.is_empty() {
            self.pending.push_str(&std::mem::take(&mut self.partial));
            self.pending.push('\n');
        }
    }

    pub async fn flush(&mut self) -> laravel::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let text = std::mem::take(&mut self.pending);
        let id = self.deployment_id;
        db::query!(
            "UPDATE deployments
                SET log_length = greatest(log_length, char_length(coalesce(log, ''))) + char_length({text}::text),
                    log = right(coalesce(log, '') || {text}::text, {LOG_LIMIT}::int)
              WHERE id = {id}"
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

/// Deletes hidden files and folders (`.gitignore`, `.env`, `.github`) under
/// `folder` of `checkout`, at any depth, and returns how many it deleted. A
/// site without a build step is published straight from its repository, where
/// these are for tools and people, not visitors. `.well-known` stays: browsers
/// and certificate checks ask for it. So do the ignore files the build reads
/// from the top of the checkout, which keep other files from being published;
/// they're made to leave themselves out.
pub fn remove_hidden(checkout: &Path, folder: &str) -> std::io::Result<usize> {
    // The repository decides what `folder` is. If it's missing, the build
    // says so; if it's a link out of the checkout, nothing there is ours to
    // delete.
    let Ok(dir) = checkout.join(folder).canonicalize() else {
        return Ok(0);
    };
    let checkout = checkout.canonicalize()?;
    if !dir.is_dir() || !dir.starts_with(&checkout) {
        return Ok(0);
    }
    for name in IGNORE_FILES {
        let path = checkout.join(name);
        // Written through a link, this could change a file somewhere else.
        if path.symlink_metadata().is_ok_and(|file| file.is_file()) {
            let mut rules = std::fs::read(&path)?;
            // The last matching rule wins, so these go at the end.
            rules.extend(format!("\n{}\n", IGNORE_FILES.join("\n")).bytes());
            std::fs::write(&path, rules)?;
        }
    }
    remove_hidden_in(&dir, dir == checkout)
}

/// What Buildah and BuildKit read from the top of a build's context.
const IGNORE_FILES: [&str; 2] = [".containerignore", ".dockerignore"];

fn remove_hidden_in(dir: &Path, top: bool) -> std::io::Result<usize> {
    let mut removed = 0;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        // Not followed, so a link out of the checkout is left alone.
        let is_dir = entry.file_type()?.is_dir();
        let name = entry.file_name();
        if top && IGNORE_FILES.iter().any(|ignore| name == *ignore) {
            continue;
        }
        if name.to_string_lossy().starts_with('.') && name != ".well-known" {
            if is_dir {
                std::fs::remove_dir_all(entry.path())?;
            } else {
                std::fs::remove_file(entry.path())?;
            }
            removed += 1;
        } else if is_dir {
            removed += remove_hidden_in(&entry.path(), false)?;
        }
    }
    Ok(removed)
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
    log.end_line();
    log.flush().await?;

    let result = build.wait().await?;
    if result.failed() {
        return Err(laravel::Error::msg(
            "The build failed. The log above shows where.",
        ));
    }
    Ok(())
}

/// How often the worker checks whether a build machine is up.
const BOOT_SECONDS: i64 = 2;

/// What a build machine hands back.
pub enum Output<'a> {
    /// The final stage's files, unpacked into this folder (static sites).
    Files(&'a Path),
    /// The image, tagged `tag`, as a compressed Docker archive at `archive`
    /// (Next.js sites). Trivy's report on it lands at `scan`, when the scan
    /// finished.
    Image {
        tag: &'a str,
        archive: &'a Path,
        scan: &'a Path,
    },
}

/// Builds `dir/source` with the Dockerfile in `dir/recipe` on a build
/// machine, and hands back `output`.
///
/// The outer error is Supernova's or the machine provider's problem and worth a
/// retry; the inner one means the build itself failed.
pub async fn run_remotely(
    choice: &crate::machines::Choice,
    bucket: &crate::storage::Bucket,
    deployment_id: i64,
    dir: &Path,
    output: Output<'_>,
    cache: Option<&crate::build_cache::Cache>,
    log: &mut BuildLog,
) -> laravel::Result<Result<(), String>> {
    let bundle = dir.join("bundle.tar.gz");
    pack(dir, &["source", "recipe"], &bundle).await?;

    let prefix = format!(
        "{BUCKET_PREFIX}{deployment_id}/{}",
        dir.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    );
    let bundle_key = format!("{prefix}/bundle.tar.gz");
    let output_key = format!("{prefix}/output.tar.gz");
    let scan_key = format!("{prefix}/scan.json");
    let scanned = matches!(output, Output::Image { .. });

    let result = build_remotely(
        choice,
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
        cache,
        log,
    )
    .await;

    // The bucket holds private source and output: delete them whatever
    // happened, since a retry uses a fresh prefix. `delete_leftovers` tries
    // again for any that stay.
    let _ = std::fs::remove_file(&bundle);
    let keys = [&bundle_key, &output_key, &scan_key];
    for key in &keys[..if scanned { 3 } else { 2 }] {
        if let Err(error) = bucket.delete_confirmed(key).await {
            tracing::warn!(key, %error, "couldn't delete a build object from the bucket");
        }
    }
    result
}

/// Builds `dir/source` with the Dockerfile in `dir/recipe` in a container on
/// this server, and hands back `output`. The errors are `run_remotely`'s.
pub async fn run_here(
    deployment_id: i64,
    dir: &Path,
    output: Output<'_>,
    cache: Option<&crate::build_cache::Cache>,
    log: &mut BuildLog,
) -> laravel::Result<Result<(), String>> {
    use crate::machines::local::{Build, CACHE, FALLBACK, FILES};

    // `sn-build` moves files with curl, so its links can be paths too.
    let link = |file: &str| format!("file://{FILES}/{file}");
    pack(dir, &["source", "recipe"], &dir.join("bundle.tar.gz")).await?;
    let input = dir.join("input.tar.gz");
    pack(dir, &["bundle.tar.gz"], &input).await?;

    let mut environment = std::collections::BTreeMap::from([
        ("SN_SOURCE_URL".to_string(), link("bundle.tar.gz")),
        ("SN_OUTPUT_URL".into(), link("output.tar.gz")),
    ]);
    match &output {
        Output::Files(_) => {
            environment.insert("SN_MODE".into(), "files".into());
        }
        Output::Image { tag, .. } => {
            environment.insert("SN_MODE".into(), "image".into());
            environment.insert("SN_IMAGE".into(), tag.to_string());
            environment.insert("SN_SCAN_URL".into(), link("scan.json"));
        }
    }
    let mut fallback = None;
    if let Some(cache) = cache {
        let own = format!("file://{CACHE}/cache.tar.zst");
        environment.insert("SN_CACHE_PUT_URL".into(), own.clone());
        if !cache.read.is_empty() {
            environment.insert("SN_CACHE_GET_URL".into(), own);
        }
        fallback = cache.read.get(1).cloned();
        if fallback.is_some() {
            environment.insert(
                "SN_CACHE_FALLBACK_URL".into(),
                format!("file://{FALLBACK}/cache.tar.zst"),
            );
        }
    }

    log.step("machine").await?;
    log.line(crate::machines::Choice::Local.starting()).await?;
    let name = format!(
        "sn-build-{deployment_id}-{}",
        laravel::str::random(8).to_lowercase()
    );
    let mut machine = Machine::local(Build {
        deployment_id,
        name: name.clone(),
        environment,
        input,
        cache: cache.map(|cache| cache.write.clone()),
        fallback,
    })
    .await?;
    let result = watch(&mut machine, deployment_id, log).await;
    let result = match (result, output) {
        (Ok(Ok(())), output) => {
            log.step("transfer").await?;
            fetch(&name, dir, output).await.map(Ok)
        }
        (other, _) => other,
    };
    machine.finish().await?;

    // The deploy doesn't wait for this.
    laravel::task::spawn(async {
        if let Err(error) = tidy().await {
            tracing::warn!(%error, "couldn't tidy up after a build");
        }
    });
    result
}

/// Clears unused caches off this server and gets the newest builder image.
async fn tidy() -> laravel::Result<()> {
    let host = laravel::resolve::<dyn crate::machines::local::BuildHost>().await?;
    host.tidy(&crate::build_cache::in_use().await?).await;
    Ok(())
}

/// Copies a finished build's output out of its container on this server.
async fn fetch(name: &str, dir: &Path, output: Output<'_>) -> laravel::Result<()> {
    use crate::machines::local::{BuildHost, FILES};

    let host = laravel::resolve::<dyn BuildHost>().await?;
    let file = format!("{FILES}/output.tar.gz");
    match output {
        Output::Files(folder) => {
            let archive = dir.join("output.tar.gz");
            host.fetch(name, &file, &archive).await?;
            unpack_into(&archive, folder).await
        }
        Output::Image { archive, scan, .. } => {
            host.fetch(name, &file, archive).await?;
            // Missing when the scan didn't finish, which never holds up a
            // deploy.
            if let Err(error) = host.fetch(name, &format!("{FILES}/scan.json"), scan).await {
                tracing::info!(%error, "no image scan report");
                let _ = std::fs::remove_file(scan);
            }
            Ok(())
        }
    }
}

/// Where builds put their files in the bucket.
const BUCKET_PREFIX: &str = "deployments/";

/// Build files older than this belong to no running build: builds stop after
/// 15 minutes, and their links after an hour.
const LEFTOVER_HOURS: i64 = 24;

/// Deletes build files that stayed in the bucket because the worker died or
/// the provider didn't delete them. Returns how many went.
pub async fn delete_leftovers() -> laravel::Result<usize> {
    let Some(bucket) = crate::integrations::get::<crate::storage::Bucket>().await? else {
        return Ok(0);
    };
    let cutoff = laravel::now().minus(LEFTOVER_HOURS.hours()).timestamp();
    let mut deleted = 0;
    let mut after = String::new();
    loop {
        let page = match bucket.list(BUCKET_PREFIX, &after).await {
            Ok(page) => page,
            Err(error) => {
                tracing::warn!(%error, "couldn't look for leftover build files");
                break;
            }
        };
        let Some(last) = page.last() else { break };
        after = last.key.clone();
        for object in page {
            // The prefix is checked again, since this deletes.
            if object.modified >= cutoff || !object.key.starts_with(BUCKET_PREFIX) {
                continue;
            }
            match bucket.delete_confirmed(&object.key).await {
                Ok(()) => deleted += 1,
                Err(error) => {
                    tracing::warn!(key = object.key, %error, "couldn't delete a leftover build file")
                }
            }
        }
    }
    if deleted > 0 {
        tracing::info!(deleted, "deleted leftover build files");
    }
    Ok(deleted)
}

/// Where a build's objects sit in the bucket.
struct Keys<'a> {
    bundle: &'a str,
    output: &'a str,
    scan: &'a str,
}

#[allow(clippy::too_many_arguments)]
async fn build_remotely(
    choice: &crate::machines::Choice,
    bucket: &crate::storage::Bucket,
    deployment_id: i64,
    bundle: &Path,
    keys: Keys<'_>,
    dir: &Path,
    output: Output<'_>,
    cache: Option<&crate::build_cache::Cache>,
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
    if let Some(cache) = cache {
        environment.insert("SN_CACHE_PUT_URL".into(), bucket.link("PUT", &cache.write));
        for (name, key) in ["SN_CACHE_GET_URL", "SN_CACHE_FALLBACK_URL"]
            .into_iter()
            .zip(&cache.read)
        {
            environment.insert(name.into(), bucket.link("GET", key));
        }
    }
    log.step("machine").await?;
    log.line(choice.starting()).await?;
    let name = format!("sn-build-{deployment_id}");
    let mut machine = Machine::create(choice, &name, &environment).await?;

    let result = watch(&mut machine, deployment_id, log).await;
    if let Err(error) = machine.finish().await {
        tracing::warn!(name, %error, "couldn't delete a build machine");
    }

    let result = result?;
    if result.is_ok() {
        log.step("transfer").await?;
    }
    match (result, output) {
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

/// Why a build that was stopped ended. The deployment's page says who or what
/// stopped it.
const STOPPED: &str = "The build was stopped.";

/// Starts the build once the machine is up, then streams its log until it
/// exits or runs out of time.
async fn watch(
    machine: &mut Machine,
    deployment_id: i64,
    log: &mut BuildLog,
) -> laravel::Result<Result<(), String>> {
    let mut started = Instant::now();
    let mut waited = false;
    let timeout = std::time::Duration::from_secs(BUILD_TIMEOUT_MINUTES as u64 * 60);

    // Booting a MicroVM takes about half a minute, a droplet or an EC2
    // instance about one.
    loop {
        if crate::stopping::stopped(deployment_id).await? {
            return Ok(Err(STOPPED.into()));
        }
        if machine.start_build().await? {
            break;
        }
        if started.elapsed() > machine.patience() {
            let trouble = machine.trouble().await?;
            return Err(laravel::Error::msg(format!(
                "The build machine didn't start ({trouble})."
            )));
        }
        if !waited && matches!(machine, Machine::Local { .. }) {
            log.line("Waiting for the builds that are running now")
                .await?;
        }
        waited = true;
        laravel::task::sleep(BOOT_SECONDS.seconds()).await;
    }
    log.line("Build machine ready").await?;
    // Waiting for the machine takes nothing from the build's own time.
    started = Instant::now();

    let mut offset = 0;
    loop {
        let progress = machine.poll(offset).await?;
        offset += progress.log.len();
        log.chunk(&String::from_utf8_lossy(&progress.log)).await?;
        // A full chunk means there's more log to read, even after the build
        // exits: the end of a failed build's log says why.
        if progress.log.len() >= crate::microvm::POLL_LIMIT {
            continue;
        }
        if let Some(code) = progress.exit_code {
            log.end_line();
            log.flush().await?;
            return Ok(if code == 0 {
                Ok(())
            } else {
                Err("The build failed. The log above shows where.".into())
            });
        }
        if crate::stopping::stopped(deployment_id).await? {
            log.flush().await?;
            return Ok(Err(STOPPED.into()));
        }
        if started.elapsed() > timeout {
            log.flush().await?;
            return Ok(Err(format!(
                "The build took longer than {BUILD_TIMEOUT_MINUTES} minutes and was stopped."
            )));
        }
        laravel::task::sleep(machine.poll_every()).await;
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
                .replace('/', "_")
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, content) in files {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        dir
    }

    /// The install and build steps, with `load` in front of each command.
    fn steps(load: &str, install: &str, build: &str) -> String {
        format!(
            "RUN {}{load}{install}\nRUN {}{load}{build}\n",
            mark("install"),
            mark("build")
        )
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

        assert!(recipe.dockerfile.contains(&steps(
            "",
            "pnpm install --frozen-lockfile",
            "pnpm run build"
        )));
        assert!(
            recipe
                .dockerfile
                .ends_with("COPY --from=build /src/dist /\n")
        );
    }

    #[test]
    fn a_bun_lockfile_builds_with_bun() {
        for (package, version) in [
            (r#"{"scripts":{"build":"astro build"}}"#, "1"),
            (
                r#"{"packageManager":"bun@1.3.2+sha256.ab","scripts":{"build":"astro build"}}"#,
                "1.3.2",
            ),
            (
                r#"{"packageManager":"bun@1 && id","scripts":{"build":"astro build"}}"#,
                "1",
            ),
        ] {
            let dir = source(&[("package.json", package), ("bun.lock", "")]);
            let recipe = recipe(&astro(), &dir).unwrap();
            assert!(recipe.dockerfile.contains(&steps(
                "",
                &format!("npm install -g bun@{version} && bun install --frozen-lockfile"),
                "bun run build"
            )));
        }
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

        assert!(recipe.dockerfile.contains(&format!(
            "WORKDIR /src/apps/web\n{}",
            steps("", "npm ci", "npm run build:site")
        )));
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

        assert!(recipe.dockerfile.contains(&format!(
            "{}RUN rm -f /src/.supernova-env\nFROM scratch\n",
            steps(". /src/.supernova-env && ", "npm ci", "npm run build")
        )));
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
                .contains("export NODE_ENV=production && npm run build\n")
        );
        assert!(recipe.dockerfile.contains("USER node\n"));
        assert!(
            recipe
                .dockerfile
                .ends_with("CMD [\"sh\", \"/app/.supernova-start\"]\n")
        );
        assert!(!recipe.cached && !recipe.dockerfile.contains("/cache/npm"));
    }

    #[test]
    fn a_cached_build_restores_before_installing_and_saves_after() {
        let dir = source(&[
            ("package.json", r#"{"scripts":{"build":"next build"}}"#),
            ("package-lock.json", ""),
        ]);
        let settings = Settings {
            framework: Some(Framework::Nextjs),
            cache: true,
            ..Settings::default()
        };
        let recipe = recipe(&settings, &dir).unwrap();
        assert!(recipe.cached);
        let at = |text: &str| recipe.dockerfile.find(text).expect(text);
        assert!(at("connect(9101") < at("npm ci"));
        assert!(at("npm ci") < at("mv /cache/build .next/cache"));
        assert!(at("npm run build") < at("mv .next/cache /cache/build"));
        assert!(at("connect(9102") < at("cp -a .next/standalone"));
    }

    #[test]
    fn the_site_picks_its_node_version() {
        for (wanted, major) in [
            ("v20.11.1", Some(20)),
            ("24", Some(24)),
            ("^22.1", Some(22)),
            ("20.x", Some(20)),
            ("18 || 20", Some(20)),
            (">=18.17", Some(22)),
            (">=23", Some(24)),
            (">=18 <21", Some(18)),
            ("lts/*", Some(22)),
            ("lts/iron", Some(20)),
            ("16", None),
            ("; rm -rf /", None),
        ] {
            assert_eq!(node_major(wanted), major, "{wanted}");
        }

        let dir = source(&[
            ("package.json", r#"{"scripts":{"build":"astro build"}}"#),
            (".nvmrc", "v24.1.0\n"),
        ]);
        let recipe = recipe(&astro(), &dir).unwrap();
        assert!(
            recipe
                .dockerfile
                .starts_with("FROM node:24-bookworm-slim AS build\n")
        );
        assert!(recipe.summary.ends_with("on Node.js 24 (from .nvmrc)"));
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
    fn hidden_files_are_left_out_except_well_known() {
        let dir = source(&[
            ("index.html", "<h1>Hi</h1>"),
            (".env", "SECRET=1"),
            (".github/workflows/ci.yml", ""),
            (".well-known/security.txt", "Contact: us"),
            ("docs/.htaccess", ""),
            ("docs/index.html", "<h1>Docs</h1>"),
        ]);

        assert_eq!(remove_hidden(&dir, ".").unwrap(), 3);
        for kept in ["index.html", ".well-known/security.txt", "docs/index.html"] {
            assert!(dir.join(kept).exists(), "{kept}");
        }
        for gone in [".env", ".github", "docs/.htaccess"] {
            assert!(!dir.join(gone).exists(), "{gone}");
        }

        // The build still leaves out what an ignore file says, and the file.
        let ignoring = source(&[
            (".dockerignore", "credentials.json"),
            ("docs/.dockerignore", ""),
        ]);
        assert_eq!(remove_hidden(&ignoring, ".").unwrap(), 1);
        assert_eq!(
            std::fs::read_to_string(ignoring.join(".dockerignore")).unwrap(),
            "credentials.json\n.containerignore\n.dockerignore\n"
        );

        // A folder that links out of the checkout is left alone.
        let outside = source(&[(".keep", "")]);
        std::os::unix::fs::symlink(&outside, dir.join("public")).unwrap();
        assert_eq!(remove_hidden(&dir, "public").unwrap(), 0);
        assert!(outside.join(".keep").exists());
        assert_eq!(remove_hidden(&dir, "missing").unwrap(), 0);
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
