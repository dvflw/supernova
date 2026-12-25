//! `DockerDriver`: runs releases with the Docker Engine on the droplet,
//! through the socket the `builder` container mounts.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bollard::Docker;
use bollard::container::LogOutput;
use bollard::exec::{CreateExecOptions, StartExecResults};
use bollard::models::{
    ContainerCreateBody, ContainerUpdateBody, HostConfig, HostConfigLogConfig, Mount, MountType,
    NetworkConnectRequest, NetworkCreateRequest, NetworkDisconnectRequest, RestartPolicy,
    RestartPolicyNameEnum,
};
use bollard::query_parameters::{
    CreateContainerOptions, ImportImageOptions, InspectContainerOptions, InspectImageOptions,
    ListContainersOptions, ListImagesOptions, LogsOptions, RemoveContainerOptions,
    RemoveImageOptions, StatsOptions, StopContainerOptions, UploadToContainerOptions,
};
use futures_util::StreamExt;
use tokio_util::io::ReaderStream;

use super::ResourcePlan;
use super::{
    KEEP_RELEASES, MAX_PREVIEWS, PORT, ReleaseSpec, RuntimeDriver, caddy_snippet, files,
    https_file, https_snippet, network_name, preview_container_name, preview_snippet,
    previews_to_sleep, redirect_file, sandbox, sleeping_snippet, snippet_file,
};

/// Labels that mark what Supernova started, so it never touches anything
/// else on the host.
const SITE_LABEL: &str = "dev.supernova.site";
const DEPLOYMENT_LABEL: &str = "dev.supernova.deployment";
const CONNECTOR_LABEL: &str = "dev.supernova.connector";
/// On preview containers: the pull request, and the hostname it serves.
const PREVIEW_LABEL: &str = "dev.supernova.preview";
const HOSTNAME_LABEL: &str = "dev.supernova.hostname";

/// The image that runs Cloudflare Tunnel connectors, pinned by digest. It
/// must match the `cloudflared` service in `deploy/stack.yml`: deploys pull
/// that one, so it's already on the droplet, and Dependabot updates it there.
const CLOUDFLARED_IMAGE: &str = "cloudflare/cloudflared:2026.12.1@sha256:f982e967f083fdb1c6da08954f21e839e117c269f914ec84bfb364f944788cc7";

/// How long a new release gets to start accepting connections.
const START_TIMEOUT: Duration = Duration::from_secs(90);

/// How long the home page may take to answer in a release check.
const PAGE_TIMEOUT_SECONDS: u64 = 10;
/// How long a new release may keep answering with server errors.
const PAGE_PATIENCE: Duration = Duration::from_secs(20);

/// Takes pairs of a file and its content in base64 (empty to delete it).
const WRITE_SNIPPETS: &str = r#"
undo() { for f in "$@"; do if [ -e "$f.old" ]; then mv "$f.old" "$f"; else rm -f "$f"; fi; done; }
files=
while [ $# -gt 0 ]; do
    rm -f "$1.old"
    [ -e "$1" ] && cp "$1" "$1.old"
    files="$files $1"
    if [ -z "$2" ]; then rm -f "$1"; else printf %s "$2" | base64 -d > "$1" || { undo $files; exit 1; }; fi
    shift 2
done
caddy reload --config /etc/caddy/Caddyfile || { undo $files; exit 1; }
for f in $files; do rm -f "$f.old"; done
"#;

pub struct DockerDriver {
    docker: Docker,
    /// The Compose project the platform runs as (`supernova`), which names
    /// its Caddy container and default network.
    project: String,
}

fn error(context: &str, error: impl std::fmt::Display) -> laravel::Error {
    laravel::Error::msg(format!("{context}: {error}"))
}

impl DockerDriver {
    /// Connects through `DOCKER_HOST`, or the local socket.
    pub fn connect(project: impl Into<String>) -> laravel::Result<Self> {
        let docker =
            Docker::connect_with_local_defaults().map_err(|e| error("Couldn't reach Docker", e))?;
        Ok(Self {
            docker,
            project: project.into(),
        })
    }

    /// The name of the platform's container for a Compose service.
    async fn service_container(&self, service: &str) -> laravel::Result<String> {
        let filters = HashMap::from([(
            "label".to_string(),
            vec![
                format!("com.docker.compose.project={}", self.project),
                format!("com.docker.compose.service={service}"),
            ],
        )]);
        let containers = self
            .docker
            .list_containers(Some(ListContainersOptions {
                filters: Some(filters),
                ..Default::default()
            }))
            .await
            .map_err(|e| error("Couldn't list containers", e))?;

        containers
            .into_iter()
            .find_map(|c| c.names.and_then(|names| names.into_iter().next()))
            .map(|name| name.trim_start_matches('/').to_string())
            .ok_or_else(|| laravel::Error::msg(format!("The {service} container isn't running.")))
    }

    /// Runs a command in a container. Returns its exit code and output.
    async fn exec(&self, container: &str, cmd: Vec<String>) -> laravel::Result<(i64, String)> {
        let exec = self
            .docker
            .create_exec(
                container,
                CreateExecOptions {
                    cmd: Some(cmd),
                    attach_stdout: Some(true),
                    attach_stderr: Some(true),
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| error("Couldn't run a command in Caddy", e))?;

        let mut text = String::new();
        if let StartExecResults::Attached { mut output, .. } = self
            .docker
            .start_exec(&exec.id, None)
            .await
            .map_err(|e| error("Couldn't run a command in Caddy", e))?
        {
            while let Some(Ok(chunk)) = output.next().await {
                text.push_str(&chunk.to_string());
            }
        }
        let code = self
            .docker
            .inspect_exec(&exec.id)
            .await
            .map_err(|e| error("Couldn't read a command's result", e))?
            .exit_code
            .unwrap_or(-1);

        Ok((code, text))
    }

    /// The site's network, created on first use, with Caddy on it so it can
    /// reach the site. Sites can't reach each other or the platform.
    async fn ensure_network(&self, site_id: i64, caddy: &str) -> laravel::Result<String> {
        let name = network_name(site_id);
        if self.docker.inspect_network(&name, None).await.is_err() {
            self.docker
                .create_network(NetworkCreateRequest {
                    name: name.clone(),
                    driver: Some("bridge".into()),
                    labels: Some(HashMap::from([(
                        SITE_LABEL.to_string(),
                        site_id.to_string(),
                    )])),
                    ..Default::default()
                })
                .await
                .map_err(|e| error("Couldn't create the site's network", e))?;
        }

        let network = self
            .docker
            .inspect_network(&name, None)
            .await
            .map_err(|e| error("Couldn't read the site's network", e))?;
        let caddy_id = self
            .docker
            .inspect_container(caddy, None)
            .await
            .map_err(|e| error("Couldn't read the Caddy container", e))?
            .id
            .unwrap_or_default();
        let joined = network
            .containers
            .unwrap_or_default()
            .contains_key(&caddy_id);
        if !joined {
            self.docker
                .connect_network(
                    &name,
                    NetworkConnectRequest {
                        container: caddy.to_string(),
                        ..Default::default()
                    },
                )
                .await
                .map_err(|e| error("Couldn't connect Caddy to the site", e))?;
        }

        Ok(name)
    }

    /// gVisor's `runsc` when the host has it, for a user-space kernel
    /// between the site and the host.
    async fn sandbox_runtime(&self) -> Option<String> {
        let info = self.docker.info().await.ok()?;
        info.runtimes?
            .contains_key(sandbox::RUNTIME)
            .then(|| sandbox::RUNTIME.to_string())
    }

    /// `cpus` as Docker's nano-CPUs, capped at the droplet's cores: Docker
    /// refuses a limit above what the machine has.
    async fn nano_cpus(&self, cpus: f64) -> i64 {
        let cores = match self.docker.info().await {
            Ok(info) => info.ncpu.unwrap_or(1).max(1) as f64,
            Err(_) => 1.0,
        };
        (cpus.min(cores) * 1e9) as i64
    }

    /// The site's release containers, newest deployment first.
    async fn releases(&self, site_id: i64) -> laravel::Result<Vec<(i64, String, String)>> {
        let filters =
            HashMap::from([("label".to_string(), vec![format!("{SITE_LABEL}={site_id}")])]);
        let containers = self
            .docker
            .list_containers(Some(ListContainersOptions {
                all: true,
                filters: Some(filters),
                ..Default::default()
            }))
            .await
            .map_err(|e| error("Couldn't list the site's releases", e))?;

        let mut releases: Vec<(i64, String, String)> = containers
            .into_iter()
            .filter_map(|c| {
                // Previews aren't releases of the site.
                if c.labels.as_ref()?.contains_key(PREVIEW_LABEL) {
                    return None;
                }
                let deployment = c.labels.as_ref()?.get(DEPLOYMENT_LABEL)?.parse().ok()?;
                let name = c
                    .names?
                    .into_iter()
                    .next()?
                    .trim_start_matches('/')
                    .to_string();
                Some((deployment, name, c.image.unwrap_or_default()))
            })
            .collect();
        releases.sort_by_key(|release| std::cmp::Reverse(release.0));
        Ok(releases)
    }

    /// Writes (or with `None`, deletes) Caddy snippets, then reloads Caddy
    /// once. If Caddy refuses them, the files go back to how they were, so
    /// that Caddy still starts after a reboot. The snippets are ours (validated hostnames, our container names,
    /// bcrypt hashes); they're passed as base64 so nothing in them reaches
    /// the shell.
    async fn write_snippets(&self, snippets: Vec<(String, Option<String>)>) -> laravel::Result<()> {
        let caddy = self.service_container("caddy").await?;
        let script = WRITE_SNIPPETS;
        let mut command = vec!["sh".into(), "-c".into(), script.into(), "sh".into()];
        for (file, snippet) in snippets {
            command.push(file);
            command.push(snippet.map(|s| STANDARD.encode(s)).unwrap_or_default());
        }
        let (code, output) = self.exec(&caddy, command).await?;
        if code != 0 {
            return Err(laravel::Error::msg(format!(
                "Caddy refused the route: {}",
                output.trim()
            )));
        }
        Ok(())
    }

    /// Stops the oldest running previews past `MAX_PREVIEWS`, and returns
    /// the snippets that tell their visitors they're asleep.
    async fn sleep_previews(&self) -> laravel::Result<Vec<(String, Option<String>)>> {
        let filters = HashMap::from([
            ("label".to_string(), vec![PREVIEW_LABEL.to_string()]),
            ("status".to_string(), vec!["running".to_string()]),
        ]);
        let containers = self
            .docker
            .list_containers(Some(ListContainersOptions {
                filters: Some(filters),
                ..Default::default()
            }))
            .await
            .map_err(|e| error("Couldn't list the running previews", e))?;

        let mut running = Vec::new();
        let mut details = HashMap::new();
        for container in containers {
            let (Some(labels), Some(name)) = (
                container.labels,
                container
                    .names
                    .and_then(|names| names.into_iter().next())
                    .map(|name| name.trim_start_matches('/').to_string()),
            ) else {
                continue;
            };
            let site = labels.get(SITE_LABEL).and_then(|v| v.parse::<i64>().ok());
            let number = labels
                .get(PREVIEW_LABEL)
                .and_then(|v| v.parse::<i32>().ok());
            let hostname = labels.get(HOSTNAME_LABEL).cloned();
            if let (Some(site), Some(number), Some(hostname)) = (site, number, hostname) {
                running.push((container.created.unwrap_or_default(), name.clone()));
                details.insert(name, (site, number, hostname));
            }
        }

        let dashboard = super::dashboard_host(&laravel::config().app.url);
        let mut snippets = Vec::new();
        for name in previews_to_sleep(running, MAX_PREVIEWS) {
            let _ = self
                .docker
                .stop_container(
                    &name,
                    Some(StopContainerOptions {
                        t: Some(10),
                        ..Default::default()
                    }),
                )
                .await;
            if let Some((site, number, hostname)) = details.remove(&name) {
                snippets.push((
                    snippet_file(site, Some(number)),
                    Some(sleeping_snippet(
                        site,
                        number,
                        &hostname,
                        dashboard.as_deref(),
                    )),
                ));
            }
        }
        Ok(snippets)
    }

    /// Ready when Caddy, which will route to it, can open its port and, for
    /// a release that has to, gets its home page without a server error.
    async fn wait_until_ready(
        &self,
        release: &ReleaseSpec,
        caddy: &str,
        name: &str,
    ) -> laravel::Result<()> {
        let started = std::time::Instant::now();
        let mut listening = false;
        let mut page_failed: Option<(String, std::time::Instant)> = None;
        while started.elapsed() < START_TIMEOUT {
            if !listening {
                let probe = ["nc", "-z", "-w", "2", name, &PORT.to_string()];
                let (code, _) = self.exec(caddy, probe.map(String::from).to_vec()).await?;
                listening = code == 0;
            }
            if listening {
                if !release.check_page {
                    return Ok(());
                }
                let problem = match self.home_page(caddy, name, &release.hostname).await? {
                    Some(status) if status < 500 => return Ok(()),
                    Some(status) => format!("answered HTTP {status}"),
                    None => format!("didn't answer within {PAGE_TIMEOUT_SECONDS} seconds"),
                };
                // An app can answer with errors while it warms up, so one
                // bad answer isn't the end of it.
                let since = match page_failed {
                    Some((_, since)) => since,
                    None => std::time::Instant::now(),
                };
                page_failed = Some((problem, since));
                if since.elapsed() >= PAGE_PATIENCE {
                    break;
                }
            }
            let state = self
                .docker
                .inspect_container(name, None)
                .await
                .ok()
                .and_then(|c| c.state)
                .and_then(|s| s.running);
            if state == Some(false) {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }

        Err(laravel::Error::msg(match page_failed {
            Some((problem, _)) => format!(
                "The new release's home page {problem}, so it didn't go live.{}",
                self.last_lines(name).await
            ),
            None => format!(
                "The site didn't start listening on port {PORT} within {} seconds. Check that `npm start` runs the server and honours PORT.{}",
                START_TIMEOUT.as_secs(),
                self.last_lines(name).await
            ),
        }))
    }

    /// The status of the release's home page, asked from Caddy's container
    /// because only that one shares the site's network.
    async fn home_page(
        &self,
        caddy: &str,
        name: &str,
        hostname: &str,
    ) -> laravel::Result<Option<u16>> {
        // `nc` turns into a shell whose input and output are the connection,
        // so nothing is left running in Caddy's container, where nothing
        // would clean it up. Descriptor 3 is one `nc` uses itself. The
        // request is passed as an argument, never as shell code.
        let ask = format!(
            "printf %s \"$1\"; read -r -t {PAGE_TIMEOUT_SECONDS} line; printf '%s\\n' \"$line\" >&9"
        );
        let script = format!(
            "exec nc -w {PAGE_TIMEOUT_SECONDS} \"$2\" {PORT} -e sh -c \"$3\" sh \"$1\" 9>&1"
        );
        let command = vec![
            "sh".into(),
            "-c".into(),
            script,
            "sh".into(),
            super::page_request(hostname),
            name.to_string(),
            ask,
        ];
        let (_, answer) = self.exec(caddy, command).await?;
        Ok(super::answered_status(&answer))
    }

    /// The last lines the container printed, for a failed release's log: it's
    /// removed right after, and its output with it.
    async fn last_lines(&self, name: &str) -> String {
        let mut stream = self.docker.logs(
            name,
            Some(LogsOptions {
                stdout: true,
                stderr: true,
                tail: "20".into(),
                ..Default::default()
            }),
        );
        let mut text = String::new();
        while let Some(Ok(chunk)) = stream.next().await {
            text.push_str(&chunk.to_string());
        }
        let text = text.trim();
        if text.is_empty() {
            return String::new();
        }
        let from = text.char_indices().rev().nth(3_999).map_or(0, |(at, _)| at);
        format!("\n\nIts last output:\n{}", &text[from..])
    }

    /// Where the image keeps Next.js's build: `.next` in its working
    /// directory, which is the site's folder in a monorepo.
    async fn next_directory(&self, image: &str) -> laravel::Result<String> {
        let workdir = self
            .docker
            .inspect_image(image, None::<InspectImageOptions>)
            .await
            .map_err(|e| error("Couldn't read the release's image", e))?
            .config
            .and_then(|config| config.working_dir)
            .filter(|dir| !dir.is_empty())
            .unwrap_or_else(|| "/app".into());
        Ok(format!("{}/.next", workdir.trim_end_matches('/')))
    }

    /// Removes the site's network once none of its containers are left.
    async fn drop_unused_network(&self, site_id: i64) -> laravel::Result<()> {
        let filters =
            HashMap::from([("label".to_string(), vec![format!("{SITE_LABEL}={site_id}")])]);
        let left = self
            .docker
            .list_containers(Some(ListContainersOptions {
                all: true,
                filters: Some(filters),
                ..Default::default()
            }))
            .await
            .map_err(|e| error("Couldn't list the site's containers", e))?;
        let name = network_name(site_id);
        if !left.is_empty() || self.docker.inspect_network(&name, None).await.is_err() {
            return Ok(());
        }
        let caddy = self.service_container("caddy").await?;
        let _ = self
            .docker
            .disconnect_network(
                &name,
                NetworkDisconnectRequest {
                    container: caddy,
                    force: Some(true),
                },
            )
            .await;
        self.docker
            .remove_network(&name)
            .await
            .map_err(|e| error("Couldn't remove the site's network", e))
    }

    /// Deletes the site's (or preview's) static releases, except the last
    /// `keep` that were live. The site is live by now, so a failure is only
    /// logged: the next deploy tries again.
    async fn keep_files(&self, release: &ReleaseSpec, keep: usize) -> laravel::Result<()> {
        let parent = files::parent(
            release.site_id,
            release.preview.as_ref().map(|p| p.pull_request),
        );
        let live = files::dir(&release.image).unwrap_or_default();
        let caddy = self.service_container("caddy").await?;
        let run = async |command: &[&str]| {
            let command = command.iter().map(ToString::to_string).collect();
            self.exec(&caddy, command).await
        };
        // A folder's time is when it last went live. The mark goes first,
        // because adding a file changes that time.
        let mark = format!("{live}/{}", files::PUBLISHED);
        let (marked, output) = run(&["touch", &mark, &live]).await?;
        let (listed, listing) = run(&["ls", "-1t", &parent]).await?;
        let find = ["find", &parent, "-maxdepth", "2", "-name", files::PUBLISHED];
        let (found, marks) = run(&find).await?;
        if marked != 0 || listed != 0 || found != 0 {
            tracing::warn!(site = release.site_id, output, "couldn't list old files");
            return Ok(());
        }
        for old in files::outdated(&parent, &listing, &marks, &live, keep) {
            let (code, output) = run(&["rm", "-rf", &old]).await?;
            if code != 0 {
                tracing::warn!(old, output, "couldn't delete old files");
            }
        }
        Ok(())
    }

    async fn remove_files(&self, site_id: i64, pull_request: Option<i32>) -> laravel::Result<()> {
        let caddy = self.service_container("caddy").await?;
        let command = ["rm", "-rf", &files::parent(site_id, pull_request)];
        let (code, output) = self
            .exec(&caddy, command.map(String::from).to_vec())
            .await?;
        if code != 0 {
            return Err(error("Couldn't delete the site's files", output.trim()));
        }
        Ok(())
    }

    /// Drops the second name (`localhost/…`) that builds before December 2026
    /// gave the site's images. It kept them on the disk after their release
    /// was gone. Docker refuses for an image without another name that a
    /// container still uses.
    async fn drop_spare_names(&self, site_id: i64) {
        let name = format!("localhost/{}", super::image_repository(site_id));
        let options = ListImagesOptions {
            filters: Some(HashMap::from([(
                "reference".to_string(),
                vec![name.clone()],
            )])),
            ..Default::default()
        };
        let images = match self.docker.list_images(Some(options)).await {
            Ok(images) => images,
            Err(error) => {
                tracing::warn!(site = site_id, %error, "couldn't list the site's images");
                return;
            }
        };
        let names = images.into_iter().flat_map(|image| image.repo_tags);
        for spare in names.filter(|tag| tag.starts_with(&format!("{name}:"))) {
            self.remove_image(&spare).await;
        }
    }

    async fn remove_image(&self, image: &str) {
        let _ = self
            .docker
            .remove_image(image, Some(RemoveImageOptions::default()), None)
            .await;
    }

    async fn remove(&self, container: &str) {
        let _ = self
            .docker
            .remove_container(
                container,
                Some(RemoveContainerOptions {
                    force: true,
                    // Its `.next` volume goes with it.
                    v: true,
                    ..Default::default()
                }),
            )
            .await;
    }
}

#[async_trait]
impl RuntimeDriver for DockerDriver {
    async fn load_image(&self, tarball: &Path) -> laravel::Result<()> {
        let file = tokio::fs::File::open(tarball).await?;
        let mut progress = self.docker.import_image_stream(
            ImportImageOptions::default(),
            ReaderStream::new(file),
            None,
        );
        while let Some(step) = progress.next().await {
            step.map_err(|e| error("Docker couldn't load the image", e))?;
        }
        Ok(())
    }

    async fn load_files(&self, tarball: &Path) -> laravel::Result<()> {
        let caddy = self.service_container("caddy").await?;
        let file = tokio::fs::File::open(tarball).await?;
        self.docker
            .upload_to_container(
                &caddy,
                Some(UploadToContainerOptions {
                    path: files::ROOT.into(),
                    ..Default::default()
                }),
                bollard::body_try_stream(ReaderStream::new(file)),
            )
            .await
            .map_err(|e| error("Couldn't copy the files to Caddy", e))
    }

    async fn start(&self, release: &ReleaseSpec) -> laravel::Result<()> {
        if let Some(dir) = files::dir(&release.image) {
            let caddy = self.service_container("caddy").await?;
            let there = vec!["test".into(), "-f".into(), format!("{dir}/site.caddy")];
            if self.exec(&caddy, there).await?.0 != 0 {
                return Err(laravel::Error::msg(
                    "This release's files aren't on the server anymore. Redeploy its commit instead.",
                ));
            }
            return Ok(());
        }
        let caddy = self.service_container("caddy").await?;
        let network = self.ensure_network(release.site_id, &caddy).await?;
        let name = release.container();
        // A preview's earlier commit, whose image goes once this one runs.
        let replaced_image = match &release.preview {
            Some(_) => self
                .docker
                .inspect_container(&name, None)
                .await
                .ok()
                .and_then(|c| c.config)
                .and_then(|config| config.image)
                .filter(|image| *image != release.image),
            None => None,
        };
        // A retry (or a preview's new commit) starts over with a fresh
        // container.
        self.remove(&name).await;

        let mut env: Vec<String> = release
            .env
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect();
        env.extend([
            format!("PORT={PORT}"),
            "HOSTNAME=0.0.0.0".into(),
            "NODE_ENV=production".into(),
        ]);

        let runtime = self.sandbox_runtime().await;
        let sandboxed = runtime.is_some();
        let host = HostConfig {
            memory: Some(release.plan.memory_mb * 1024 * 1024),
            memory_swap: Some(release.plan.memory_mb * 1024 * 1024),
            nano_cpus: Some(self.nano_cpus(release.plan.cpus).await),
            pids_limit: Some(release.plan.pids),
            cap_drop: Some(vec!["ALL".into()]),
            security_opt: Some(vec!["no-new-privileges".into()]),
            readonly_rootfs: Some(true),
            tmpfs: Some(HashMap::from([(
                "/tmp".to_string(),
                "rw,size=64m".to_string(),
            )])),
            // The one folder Next.js writes to: refreshed (ISR) pages go in
            // `.next/server` and fetched data in `.next/cache`. A volume of
            // the container's own, which Docker fills from the image first,
            // so refreshed pages survive a restart and go with the release.
            mounts: Some(vec![Mount {
                target: Some(self.next_directory(&release.image).await?),
                typ: Some(MountType::VOLUME),
                ..Default::default()
            }]),
            runtime,
            network_mode: Some(network),
            init: Some(true),
            // Docker's own copy, rotated by size; the `monitor` service copies
            // lines into Postgres for 7 days of search.
            log_config: Some(HostConfigLogConfig {
                typ: Some("local".into()),
                config: Some(HashMap::from([
                    ("max-size".to_string(), "10m".to_string()),
                    ("max-file".to_string(), "3".to_string()),
                ])),
            }),
            restart_policy: Some(RestartPolicy {
                name: Some(RestartPolicyNameEnum::UNLESS_STOPPED),
                maximum_retry_count: None,
            }),
            ..Default::default()
        };

        let mut labels = HashMap::from([
            (SITE_LABEL.to_string(), release.site_id.to_string()),
            (
                DEPLOYMENT_LABEL.to_string(),
                release.deployment_id.to_string(),
            ),
        ]);
        if let Some(preview) = &release.preview {
            labels.insert(PREVIEW_LABEL.into(), preview.pull_request.to_string());
            labels.insert(HOSTNAME_LABEL.into(), release.hostname.clone());
        }
        let container = ContainerCreateBody {
            image: Some(release.image.clone()),
            env: Some(env),
            labels: Some(labels),
            host_config: Some(host),
            ..Default::default()
        };
        let created = if sandboxed {
            sandbox::create(&self.docker, &name, container).await
        } else {
            let options = CreateContainerOptions {
                name: Some(name.clone()),
                ..Default::default()
            };
            self.docker
                .create_container(Some(options), container)
                .await
                .map(|_| ())
        };
        created.map_err(|e| error("Couldn't create the container", e))?;
        for database in &release.databases {
            // Before it starts, because gVisor only looks at networks then.
            let request = NetworkConnectRequest {
                container: name.clone(),
                ..Default::default()
            };
            self.docker
                .connect_network(&crate::databases::name(*database), request)
                .await
                .map_err(|e| error("Couldn't connect the site to its database", e))?;
        }
        self.docker
            .start_container(&name, None)
            .await
            .map_err(|e| error("Couldn't start the container", e))?;

        if let Err(problem) = self.wait_until_ready(release, &caddy, &name).await {
            self.remove(&name).await;
            return Err(problem);
        }
        if let Some(image) = replaced_image {
            self.remove_image(&image).await;
        }
        Ok(())
    }

    async fn promote(&self, release: &ReleaseSpec) -> laravel::Result<()> {
        if let Some(preview) = &release.preview {
            let snippet = preview_snippet(
                release.site_id,
                preview.pull_request,
                &release.hostname,
                &release.handler(),
                preview.password_hash.as_deref(),
            );
            let mut snippets = vec![(release.snippet_file(), Some(snippet))];
            if files::dir(&release.image).is_some() {
                self.write_snippets(snippets).await?;
                return self.keep_files(release, 2).await;
            }
            snippets.extend(self.sleep_previews().await?);
            return self.write_snippets(snippets).await;
        }

        let snippet = caddy_snippet(release.site_id, &release.hostname, &release.handler());
        self.write_snippets(vec![(release.snippet_file(), Some(snippet))])
            .await?;
        if files::dir(&release.image).is_some() {
            self.keep_files(release, KEEP_RELEASES + 1).await?;
        }

        Ok(())
    }

    async fn stop_others(&self, release: &ReleaseSpec) -> laravel::Result<()> {
        if release.preview.is_some() {
            return Ok(());
        }
        // Keep the newest few for rollbacks.
        let current = release.container();
        let others: Vec<_> = self
            .releases(release.site_id)
            .await?
            .into_iter()
            .filter(|(_, name, _)| *name != current)
            .collect();
        let work = others
            .iter()
            .enumerate()
            .map(|(index, (_, name, image))| async move {
                if index < KEEP_RELEASES {
                    let options = StopContainerOptions {
                        t: Some(10),
                        ..Default::default()
                    };
                    let _ = self.docker.stop_container(name, Some(options)).await;
                } else {
                    self.remove(name).await;
                    if image != &release.image {
                        let _ = self
                            .docker
                            .remove_image(image, Some(RemoveImageOptions::default()), None)
                            .await;
                    }
                }
            });
        futures_util::future::join_all(work).await;
        self.drop_spare_names(release.site_id).await;

        Ok(())
    }

    async fn remove_preview(&self, site_id: i64, pull_request: i32) -> laravel::Result<()> {
        let name = preview_container_name(site_id, pull_request);
        let image = self
            .docker
            .inspect_container(&name, None)
            .await
            .ok()
            .and_then(|c| c.config)
            .and_then(|config| config.image);
        self.remove(&name).await;
        if let Some(image) = image {
            self.remove_image(&image).await;
        }
        self.write_snippets(vec![(snippet_file(site_id, Some(pull_request)), None)])
            .await?;
        self.remove_files(site_id, Some(pull_request)).await?;
        self.drop_unused_network(site_id).await
    }

    async fn remove_releases(&self, site_id: i64) -> laravel::Result<()> {
        self.write_snippets(vec![(snippet_file(site_id, None), None)])
            .await?;
        self.remove_files(site_id, None).await?;
        for (_, name, image) in self.releases(site_id).await? {
            self.remove(&name).await;
            self.remove_image(&image).await;
        }
        self.drop_spare_names(site_id).await;
        let left = self.releases(site_id).await?;
        if let Some((_, name, _)) = left.first() {
            return Err(laravel::Error::msg(format!(
                "Docker couldn't remove {name}."
            )));
        }
        self.drop_unused_network(site_id).await
    }

    async fn resize(&self, site_id: i64, plan: &ResourcePlan) -> laravel::Result<bool> {
        let filters =
            HashMap::from([("label".to_string(), vec![format!("{SITE_LABEL}={site_id}")])]);
        let running = self
            .docker
            .list_containers(Some(ListContainersOptions {
                filters: Some(filters),
                ..Default::default()
            }))
            .await
            .map_err(|e| error("Couldn't list the site's containers", e))?;

        let mut resized = false;
        for container in running {
            let labels = container.labels.unwrap_or_default();
            if labels.contains_key(PREVIEW_LABEL) {
                continue;
            }
            let Some(id) = container.id else { continue };
            let bytes = plan.memory_mb * 1024 * 1024;
            let update = ContainerUpdateBody {
                memory: Some(bytes),
                memory_swap: Some(bytes),
                nano_cpus: Some(self.nano_cpus(plan.cpus).await),
                pids_limit: Some(plan.pids),
                ..Default::default()
            };
            self.docker
                .update_container(&id, update)
                .await
                .map_err(|e| error("Docker couldn't change the container's limits", e))?;
            resized = true;
        }

        Ok(resized)
    }

    async fn redirect(&self, hostname: &str, domain: Option<&str>) -> laravel::Result<()> {
        let snippet = domain.map(|domain| files::redirect_snippet(hostname, domain));
        self.write_snippets(vec![(redirect_file(hostname), snippet)])
            .await
    }

    async fn serve_https(&self, hostname: &str, on: bool) -> laravel::Result<()> {
        let snippet = on.then(|| https_snippet(hostname));
        self.write_snippets(vec![(https_file(hostname), snippet)])
            .await
    }

    async fn ensure_connector(&self, account_id: i64, tunnel_token: &str) -> laravel::Result<()> {
        let name = format!("sn-cloudflared-{account_id}");
        let wanted = format!("TUNNEL_TOKEN={tunnel_token}");

        if let Ok(existing) = self.docker.inspect_container(&name, None).await {
            let same_token = existing
                .config
                .and_then(|config| config.env)
                .is_some_and(|env| env.contains(&wanted));
            let running = existing.state.and_then(|s| s.running) == Some(true);
            if same_token && running {
                return Ok(());
            }
            self.remove(&name).await;
        }

        self.docker
            .create_container(
                Some(CreateContainerOptions {
                    name: Some(name.clone()),
                    ..Default::default()
                }),
                ContainerCreateBody {
                    image: Some(CLOUDFLARED_IMAGE.into()),
                    cmd: Some(vec![
                        "tunnel".into(),
                        "--no-autoupdate".into(),
                        "run".into(),
                    ]),
                    env: Some(vec![wanted]),
                    labels: Some(HashMap::from([(
                        CONNECTOR_LABEL.to_string(),
                        account_id.to_string(),
                    )])),
                    host_config: Some(HostConfig {
                        // Next to Caddy, which serves every site.
                        network_mode: Some(format!("{}_default", self.project)),
                        restart_policy: Some(RestartPolicy {
                            name: Some(RestartPolicyNameEnum::UNLESS_STOPPED),
                            maximum_retry_count: None,
                        }),
                        cap_drop: Some(vec!["ALL".into()]),
                        security_opt: Some(vec!["no-new-privileges".into()]),
                        readonly_rootfs: Some(true),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| error("Couldn't create the tunnel connector", e))?;
        self.docker
            .start_container(&name, None)
            .await
            .map_err(|e| error("Couldn't start the tunnel connector", e))?;

        Ok(())
    }
}

/// Reads site containers' logs from Docker, for the `monitor` service.
pub struct DockerLogs {
    docker: Docker,
}

impl DockerLogs {
    pub fn connect() -> laravel::Result<Self> {
        let docker =
            Docker::connect_with_local_defaults().map_err(|e| error("Couldn't reach Docker", e))?;
        Ok(Self { docker })
    }
}

#[async_trait]
impl crate::logs::LogSource for DockerLogs {
    async fn containers(&self) -> laravel::Result<Vec<crate::logs::Container>> {
        let filters = HashMap::from([("label".to_string(), vec![SITE_LABEL.to_string()])]);
        let containers = self
            .docker
            .list_containers(Some(ListContainersOptions {
                all: true,
                filters: Some(filters),
                ..Default::default()
            }))
            .await
            .map_err(|e| error("Couldn't list containers", e))?;

        Ok(containers
            .into_iter()
            .filter_map(|c| {
                let labels = c.labels.as_ref()?;
                Some(crate::logs::Container {
                    id: c.id.clone()?,
                    name: c
                        .names
                        .as_ref()?
                        .first()?
                        .trim_start_matches('/')
                        .to_string(),
                    site_id: labels.get(SITE_LABEL)?.parse().ok()?,
                    pull_request: labels.get(PREVIEW_LABEL).and_then(|pr| pr.parse().ok()),
                })
            })
            .collect())
    }

    async fn read(
        &self,
        container: &str,
        since: i64,
        batch: &mut crate::logs::Batch,
    ) -> laravel::Result<()> {
        let mut stream = self.docker.logs(
            container,
            Some(LogsOptions {
                stdout: true,
                stderr: true,
                timestamps: true,
                since: i32::try_from(since).unwrap_or(i32::MAX),
                ..Default::default()
            }),
        );
        while let Some(output) = stream.next().await {
            let (stream_name, message) =
                match output.map_err(|e| error("Couldn't read container logs", e))? {
                    LogOutput::StdOut { message } | LogOutput::Console { message } => {
                        ("stdout", message)
                    }
                    LogOutput::StdErr { message } => ("stderr", message),
                    LogOutput::StdIn { .. } => continue,
                };
            let text = String::from_utf8_lossy(&message);
            if let Some(line) = crate::logs::parse_line(&text, stream_name) {
                batch.push(line);
            }
        }
        Ok(())
    }
}

/// Samples every running container's CPU and memory, plus the host, for the
/// `monitor` service.
pub struct DockerMetrics {
    docker: Docker,
}

impl DockerMetrics {
    pub fn connect() -> laravel::Result<Self> {
        let docker =
            Docker::connect_with_local_defaults().map_err(|e| error("Couldn't reach Docker", e))?;
        Ok(Self { docker })
    }

    async fn sample(
        &self,
        id: String,
        name: String,
        labels: HashMap<String, String>,
    ) -> laravel::Result<crate::metrics::ContainerSample> {
        // Not a one-shot read: Docker waits for a second reading, so the
        // CPU share has something to compare with.
        let stats = self
            .docker
            .stats(
                &id,
                Some(StatsOptions {
                    stream: false,
                    one_shot: false,
                }),
            )
            .next()
            .await
            .ok_or_else(|| laravel::Error::msg("Docker sent no stats"))?
            .map_err(|e| error("Couldn't read container stats", e))?;
        let inspect = self
            .docker
            .inspect_container(&id, None::<InspectContainerOptions>)
            .await
            .map_err(|e| error("Couldn't inspect container", e))?;

        let cpu = match (&stats.cpu_stats, &stats.precpu_stats) {
            (Some(now), Some(before)) => {
                let used = |s: &bollard::models::ContainerCpuStats| {
                    s.cpu_usage
                        .as_ref()
                        .and_then(|u| u.total_usage)
                        .unwrap_or(0)
                };
                let container = used(now).saturating_sub(used(before)) as f64;
                let system = now
                    .system_cpu_usage
                    .unwrap_or(0)
                    .saturating_sub(before.system_cpu_usage.unwrap_or(0))
                    as f64;
                let cores = f64::from(now.online_cpus.unwrap_or(1));
                if system > 0.0 {
                    container / system * cores
                } else {
                    0.0
                }
            }
            _ => 0.0,
        };
        // Like `docker stats`: usage less the file cache the kernel can drop.
        let memory = stats
            .memory_stats
            .as_ref()
            .map(|m| {
                let inactive = m
                    .stats
                    .as_ref()
                    .and_then(|s| s.get("inactive_file").copied())
                    .unwrap_or(0);
                m.usage.unwrap_or(0).saturating_sub(inactive)
            })
            .unwrap_or(0);
        let host_config = inspect.host_config.as_ref();
        let limit = |value: Option<i64>| value.filter(|v| *v > 0);

        Ok(crate::metrics::ContainerSample {
            name,
            site_id: labels.get(SITE_LABEL).and_then(|v| v.parse().ok()),
            pull_request: labels.get(PREVIEW_LABEL).and_then(|v| v.parse().ok()),
            cpu,
            cpu_limit: limit(host_config.and_then(|h| h.nano_cpus)).map(|n| n as f64 / 1e9),
            memory: i64::try_from(memory).unwrap_or(i64::MAX),
            memory_limit: limit(host_config.and_then(|h| h.memory)),
            restarts: inspect.restart_count.unwrap_or(0),
        })
    }
}

#[async_trait]
impl crate::metrics::MetricSource for DockerMetrics {
    async fn containers(&self) -> laravel::Result<Vec<crate::metrics::ContainerSample>> {
        let running = self
            .docker
            .list_containers(None::<ListContainersOptions>)
            .await
            .map_err(|e| error("Couldn't list containers", e))?;

        let samples = running.into_iter().filter_map(|c| {
            let id = c.id?;
            let name = c.names?.first()?.trim_start_matches('/').to_string();
            Some(self.sample(id, name, c.labels.unwrap_or_default()))
        });
        // All at once: each read takes about a second.
        let mut taken = Vec::new();
        for sample in futures_util::future::join_all(samples).await {
            match sample {
                Ok(sample) => taken.push(sample),
                // A container that stopped mid-read is simply left out.
                Err(error) => tracing::debug!(%error, "skipped a container"),
            }
        }
        Ok(taken)
    }

    async fn host(&self) -> laravel::Result<crate::metrics::HostCounters> {
        crate::metrics::read_host().await
    }
}

#[cfg(test)]
mod tests {
    use super::CLOUDFLARED_IMAGE;

    #[test]
    fn connectors_use_the_stacks_cloudflared_image() {
        let stack = include_str!("../../deploy/stack.yml");
        assert!(
            stack.contains(&format!("image: {CLOUDFLARED_IMAGE}\n")),
            "update CLOUDFLARED_IMAGE to the cloudflared image in deploy/stack.yml"
        );
    }

    #[test]
    fn the_stack_uses_the_images_dependabot_updates() {
        let stack = include_str!("../../deploy/stack.yml");
        let images = include_str!("../../deploy/images/docker-compose.yml");
        let pinned: Vec<&str> = stack
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with("image: ") && !line.contains("${"))
            .collect();
        assert!(!pinned.is_empty());
        for image in pinned {
            assert!(
                images.lines().any(|line| line.trim() == image),
                "deploy/stack.yml's {image} isn't the one in deploy/images/docker-compose.yml"
            );
        }
    }

    #[test]
    fn ci_tests_against_the_stacks_postgres() {
        let stack = include_str!("../../deploy/stack.yml");
        let ci = include_str!("../../.github/workflows/ci.yml");
        let postgres = stack
            .lines()
            .find_map(|line| line.trim().strip_prefix("image: postgres:"))
            .expect("deploy/stack.yml runs postgres");
        assert!(
            ci.contains(&format!("library/postgres:{postgres}\n")),
            "update the postgres image in .github/workflows/ci.yml to deploy/stack.yml's"
        );
    }
}
