//! `DockerDriver`: runs releases with the Docker Engine on the droplet,
//! through the socket the `builder` container mounts.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bollard::Docker;
use bollard::exec::{CreateExecOptions, StartExecResults};
use bollard::models::{
    ContainerCreateBody, HostConfig, NetworkConnectRequest, NetworkCreateRequest, RestartPolicy,
    RestartPolicyNameEnum,
};
use bollard::query_parameters::{
    CreateContainerOptions, ImportImageOptions, ListContainersOptions, RemoveContainerOptions,
    RemoveImageOptions, StopContainerOptions,
};
use futures_util::StreamExt;
use tokio_util::io::ReaderStream;

use super::{KEEP_RELEASES, PORT, ReleaseSpec, RuntimeDriver, caddy_snippet, network_name};

/// Labels that mark what Supernova started, so it never touches anything
/// else on the host.
const SITE_LABEL: &str = "dev.supernova.site";
const DEPLOYMENT_LABEL: &str = "dev.supernova.deployment";
const CONNECTOR_LABEL: &str = "dev.supernova.connector";

/// The image that runs Cloudflare Tunnel connectors.
const CLOUDFLARED_IMAGE: &str = "cloudflare/cloudflared:latest";

/// How long a new release gets to start accepting connections.
const START_TIMEOUT: Duration = Duration::from_secs(90);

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
            .contains_key("runsc")
            .then(|| "runsc".to_string())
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

    async fn remove(&self, container: &str) {
        let _ = self
            .docker
            .remove_container(
                container,
                Some(RemoveContainerOptions {
                    force: true,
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

    async fn start(&self, release: &ReleaseSpec) -> laravel::Result<()> {
        let caddy = self.service_container("caddy").await?;
        let network = self.ensure_network(release.site_id, &caddy).await?;
        let name = release.container();
        // A retry starts over with a fresh container.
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

        let host = HostConfig {
            memory: Some(release.plan.memory_mb * 1024 * 1024),
            memory_swap: Some(release.plan.memory_mb * 1024 * 1024),
            nano_cpus: Some((release.plan.cpus * 1e9) as i64),
            pids_limit: Some(release.plan.pids),
            cap_drop: Some(vec!["ALL".into()]),
            security_opt: Some(vec!["no-new-privileges".into()]),
            readonly_rootfs: Some(true),
            // Next.js writes its cache and temporary files here.
            tmpfs: Some(HashMap::from([
                ("/tmp".to_string(), "rw,size=64m".to_string()),
                (
                    "/app/.next/cache".to_string(),
                    "rw,size=128m,mode=1777".to_string(),
                ),
            ])),
            runtime: self.sandbox_runtime().await,
            network_mode: Some(network),
            init: Some(true),
            restart_policy: Some(RestartPolicy {
                name: Some(RestartPolicyNameEnum::UNLESS_STOPPED),
                maximum_retry_count: None,
            }),
            ..Default::default()
        };

        self.docker
            .create_container(
                Some(CreateContainerOptions {
                    name: Some(name.clone()),
                    ..Default::default()
                }),
                ContainerCreateBody {
                    image: Some(release.image.clone()),
                    env: Some(env),
                    labels: Some(HashMap::from([
                        (SITE_LABEL.to_string(), release.site_id.to_string()),
                        (
                            DEPLOYMENT_LABEL.to_string(),
                            release.deployment_id.to_string(),
                        ),
                    ])),
                    host_config: Some(host),
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| error("Couldn't create the container", e))?;
        self.docker
            .start_container(&name, None)
            .await
            .map_err(|e| error("Couldn't start the container", e))?;

        // Ready when Caddy, which will route to it, can open its port.
        let started = std::time::Instant::now();
        while started.elapsed() < START_TIMEOUT {
            let (code, _) = self
                .exec(
                    &caddy,
                    vec![
                        "nc".into(),
                        "-z".into(),
                        "-w".into(),
                        "2".into(),
                        name.clone(),
                        PORT.to_string(),
                    ],
                )
                .await?;
            if code == 0 {
                return Ok(());
            }
            let state = self
                .docker
                .inspect_container(&name, None)
                .await
                .ok()
                .and_then(|c| c.state)
                .and_then(|s| s.running);
            if state == Some(false) {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }

        self.remove(&name).await;
        Err(laravel::Error::msg(format!(
            "The site didn't start listening on port {PORT} within {} seconds. Check that `npm start` runs the server and honours PORT.",
            START_TIMEOUT.as_secs()
        )))
    }

    async fn promote(&self, release: &ReleaseSpec) -> laravel::Result<()> {
        let caddy = self.service_container("caddy").await?;
        let snippet = caddy_snippet(release.site_id, &release.hostname, &release.container());
        let file = format!("/etc/caddy/sites/site-{}.caddy", release.site_id);
        // The snippet is ours (a validated hostname and our container name);
        // it's passed as base64 so nothing in it reaches the shell.
        let script =
            "printf %s \"$1\" | base64 -d > \"$2\" && caddy reload --config /etc/caddy/Caddyfile";
        let (code, output) = self
            .exec(
                &caddy,
                vec![
                    "sh".into(),
                    "-c".into(),
                    script.into(),
                    "sh".into(),
                    STANDARD.encode(snippet),
                    file,
                ],
            )
            .await?;
        if code != 0 {
            return Err(laravel::Error::msg(format!(
                "Caddy refused the route: {}",
                output.trim()
            )));
        }

        // Stop the other releases; keep the newest few for rollbacks.
        let current = release.container();
        let others: Vec<_> = self
            .releases(release.site_id)
            .await?
            .into_iter()
            .filter(|(_, name, _)| *name != current)
            .collect();
        for (index, (_, name, image)) in others.iter().enumerate() {
            if index < KEEP_RELEASES {
                let _ = self
                    .docker
                    .stop_container(
                        name,
                        Some(StopContainerOptions {
                            t: Some(10),
                            ..Default::default()
                        }),
                    )
                    .await;
            } else {
                self.remove(name).await;
                if image != &release.image {
                    let _ = self
                        .docker
                        .remove_image(image, Some(RemoveImageOptions::default()), None)
                        .await;
                }
            }
        }

        Ok(())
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
