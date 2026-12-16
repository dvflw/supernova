//! Builds a site's source into static files with BuildKit.
//!
//! The worker downloads the commit's tarball from GitHub, writes a small
//! Dockerfile for the site's package manager, and asks the `buildkitd`
//! container to build it. BuildKit runs the install and build in its own
//! sandbox, capped in memory, and sends back only the output directory.

use std::path::{Path, PathBuf};
use std::time::Instant;

use laravel::db;
use laravel::prelude::*;
use laravel::process::Process;
use laravel::stream::StreamExt;
use serde_json::Value;

use crate::models::{Framework, Site};

/// Where builds run, read at boot from `BUILDKIT_HOST` and `BUILD_PATH`.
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

/// The Node.js image that builds JavaScript sites.
const NODE_IMAGE: &str = "node:22-bookworm-slim";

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
}

impl Settings {
    pub fn of(site: &Site) -> Self {
        Self {
            framework: Some(site.framework),
            root_directory: site.root_directory.clone(),
            build_command: site.build_command.clone(),
            output_directory: site.output_directory.clone(),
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

    let dockerfile = format!(
        "FROM {NODE_IMAGE} AS build\n\
         ENV CI=true NODE_ENV=production NPM_CONFIG_PRODUCTION=false\n\
         RUN corepack enable\n\
         WORKDIR /src\n\
         COPY . .\n\
         WORKDIR {workdir}\n\
         RUN {install}\n\
         RUN {build}\n\
         FROM scratch\n\
         COPY --from=build {from} /\n"
    );

    Ok(Recipe {
        dockerfile,
        summary: format!("{install}, then {build}, serving {output}"),
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    fn source(files: &[(&str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "sn-recipe-{}-{}",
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
