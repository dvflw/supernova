//! `DockerDatabases`: project databases with the Docker Engine on this
//! server.
//!
//! Each database has a network of its own that leads nowhere else. Only its
//! sites' containers join it (`DockerDriver::start`). Each runs as its own user
//! without any privileges, and nothing but its data is writable. Commands run
//! inside the container, as a superuser whose password nobody knows.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bollard::Docker;
use bollard::container::LogOutput;
use bollard::errors::Error;
use bollard::exec::{CreateExecOptions, StartExecResults};
use bollard::models::{
    ContainerCreateBody, EndpointIpamConfig, EndpointSettings, HostConfig, HostConfigLogConfig,
    Ipam, IpamConfig, Mount, MountType, NetworkCreateRequest, NetworkDisconnectRequest,
    NetworkingConfig, RestartPolicy, RestartPolicyNameEnum, VolumeCreateRequest,
};
use bollard::query_parameters::{
    CreateContainerOptions, CreateImageOptions, InspectImageOptions, RemoveContainerOptions,
    RemoveVolumeOptions, RestartContainerOptions, StopContainerOptions,
};
use futures_util::StreamExt;
use tokio::io::{AsyncRead, AsyncWriteExt};

use super::host::{DatabaseHost, DatabaseSpec, Part, addresses, name};
use super::{files, postgres};
use crate::models::DatabaseKind;

/// Marks what belongs to a database, with its ID.
const DATABASE_LABEL: &str = "dev.supernova.database";
/// What the container was made with, to tell when it has to be replaced.
const CONFIG_LABEL: &str = "dev.supernova.database.config";

/// How long a database gets to accept connections, after a crash included.
const START_TIMEOUT: Duration = Duration::from_secs(120);

pub struct DockerDatabases {
    docker: Docker,
}

fn error(context: &str, error: impl std::fmt::Display) -> laravel::Error {
    laravel::Error::msg(format!("{context}: {error}"))
}

/// Whether Docker says that something doesn't exist.
fn missing(error: &Error) -> bool {
    matches!(
        error,
        Error::DockerResponseServerError {
            status_code: 404,
            ..
        }
    )
}

/// Leaves out "it isn't there", for removing things.
fn gone<T>(result: Result<T, Error>, context: &str) -> laravel::Result<()> {
    match result {
        Ok(_) => Ok(()),
        Err(e) if missing(&e) => Ok(()),
        Err(e) => Err(error(context, e)),
    }
}

/// How a kind of database runs.
#[derive(Default)]
struct Engine {
    entrypoint: Option<Vec<String>>,
    command: Vec<String>,
    env: Vec<String>,
    user: &'static str,
    uid: i64,
    /// Where it keeps its data.
    data: &'static str,
    pids: i64,
}

fn image(kind: DatabaseKind) -> &'static str {
    match kind {
        DatabaseKind::Postgres => postgres::IMAGE,
        DatabaseKind::Files => files::IMAGE,
    }
}

impl DockerDatabases {
    pub fn connect() -> laravel::Result<Self> {
        let docker =
            Docker::connect_with_local_defaults().map_err(|e| error("Couldn't reach Docker", e))?;
        Ok(Self { docker })
    }

    /// Runs a command in the database's container with `input`. Its output
    /// goes to `output`, and what it complains about is the error.
    async fn exec(
        &self,
        id: i64,
        command: &[&str],
        input: Option<impl AsyncRead + Unpin + Send>,
        mut output: impl AsyncWriteExt + Unpin + Send,
    ) -> laravel::Result<()> {
        let what = command[0];
        let failed = |e: Error| error(&format!("Couldn't run {what}"), e);
        let exec = self
            .docker
            .create_exec(
                &name(id),
                CreateExecOptions {
                    cmd: Some(command.iter().map(ToString::to_string).collect::<Vec<_>>()),
                    attach_stdin: Some(input.is_some()),
                    attach_stdout: Some(true),
                    attach_stderr: Some(true),
                    ..Default::default()
                },
            )
            .await
            .map_err(failed)?;
        let StartExecResults::Attached {
            output: mut replies,
            input: mut stdin,
        } = self
            .docker
            .start_exec(&exec.id, None)
            .await
            .map_err(failed)?
        else {
            return Err(laravel::Error::msg(format!("Couldn't attach to {what}.")));
        };

        // Both at once: a program that waits for its output to be read
        // stops reading its input. One that quits early leaves the rest of
        // the input unread, and its exit code says why.
        let send = async {
            if let Some(mut input) = input
                && tokio::io::copy(&mut input, &mut stdin).await.is_ok()
            {
                let _ = stdin.shutdown().await;
            }
        };
        let mut complaint = String::new();
        let receive = async {
            while let Some(chunk) = replies.next().await {
                match chunk.map_err(failed)? {
                    LogOutput::StdErr { message } => {
                        complaint.push_str(&String::from_utf8_lossy(&message));
                    }
                    other => output.write_all(&other.into_bytes()).await?,
                }
            }
            output.flush().await?;
            Ok::<_, laravel::Error>(())
        };
        tokio::join!(send, receive).1?;

        let code = self
            .docker
            .inspect_exec(&exec.id)
            .await
            .map_err(failed)?
            .exit_code;
        if code == Some(0) {
            return Ok(());
        }
        let lines: Vec<&str> = complaint.trim().lines().collect();
        let tail = lines[lines.len().saturating_sub(5)..].join(" ");
        Err(laravel::Error::msg(format!("{what} failed: {tail}")))
    }

    /// Runs SQL as the superuser, from standard input so that it never shows
    /// up in a list of processes. Returns what it printed.
    async fn sql(&self, id: i64, sql: &str) -> laravel::Result<String> {
        let mut output = Vec::new();
        let command = [
            "psql",
            "--username=postgres",
            "--dbname=postgres",
            "--no-psqlrc",
            "--quiet",
            "--tuples-only",
            "--no-align",
            "--set=ON_ERROR_STOP=1",
        ];
        self.exec(id, &command, Some(sql.as_bytes()), &mut output)
            .await?;
        Ok(String::from_utf8_lossy(&output).trim().to_string())
    }

    /// Runs a script in the container, itself from standard input if there's
    /// nothing else to read.
    async fn sh(&self, id: i64, script: &str) -> laravel::Result<String> {
        let mut output = Vec::new();
        self.exec(id, &["sh", "-s"], Some(script.as_bytes()), &mut output)
            .await?;
        Ok(String::from_utf8_lossy(&output).trim().to_string())
    }

    async fn set_up(&self, database: &DatabaseSpec) -> laravel::Result<()> {
        match database.kind {
            DatabaseKind::Postgres => self.sql(database.id, &postgres::setup_sql(database)).await,
            DatabaseKind::Files => self.sh(database.id, &files::setup_script(database)).await,
        }
        .map(|_| ())
    }

    async fn pull(&self, image: &str) -> laravel::Result<()> {
        if self
            .docker
            .inspect_image(image, None::<InspectImageOptions>)
            .await
            .is_ok()
        {
            return Ok(());
        }
        let options = CreateImageOptions {
            from_image: Some(image.into()),
            ..Default::default()
        };
        let mut progress = self.docker.create_image(Some(options), None, None);
        while let Some(step) = progress.next().await {
            step.map_err(|e| error("Couldn't download the database's image", e))?;
        }
        Ok(())
    }

    fn labels(id: i64) -> HashMap<String, String> {
        HashMap::from([(DATABASE_LABEL.to_string(), id.to_string())])
    }

    async fn create_network(&self, id: i64) -> laravel::Result<()> {
        match self.docker.inspect_network(&name(id), None).await {
            Ok(_) => return Ok(()),
            Err(e) if missing(&e) => {}
            Err(e) => return Err(error("Couldn't read the database's network", e)),
        }
        let addresses = addresses(id);
        let request = NetworkCreateRequest {
            name: name(id),
            driver: Some("bridge".into()),
            // No way out, to the internet or to anything else here.
            internal: Some(true),
            ipam: Some(Ipam {
                config: Some(vec![IpamConfig {
                    subnet: Some(addresses.subnet),
                    ip_range: Some(addresses.sites),
                    ..Default::default()
                }]),
                ..Default::default()
            }),
            labels: Some(Self::labels(id)),
            ..Default::default()
        };
        self.docker
            .create_network(request)
            .await
            .map(|_| ())
            .map_err(|e| error("Couldn't create the database's network", e))
    }

    fn container(database: &DatabaseSpec, config: &str, cpus: f64) -> ContainerCreateBody {
        let memory = database.plan.memory_mb * 1024 * 1024;
        // Only used while this container lives, or when Postgres makes its
        // data folder. Nobody else needs to know it.
        let root_password = super::new_password();
        let engine = match database.kind {
            DatabaseKind::Postgres => Engine {
                command: postgres::command(database.plan.memory_mb),
                env: vec![format!("POSTGRES_PASSWORD={root_password}")],
                user: "postgres",
                uid: 999,
                data: "/var/lib/postgresql/data",
                pids: 256,
                ..Default::default()
            },
            DatabaseKind::Files => Engine {
                entrypoint: Some(["sh", "-c", files::START].map(String::from).to_vec()),
                env: files::env(&root_password),
                user: "rustfs",
                uid: 10001,
                data: "/data",
                pids: 1024,
                ..Default::default()
            },
        };
        let mut labels = Self::labels(database.id);
        labels.insert(CONFIG_LABEL.into(), config.into());
        let addresses = addresses(database.id);
        let small_folder =
            |mode: &str| format!("rw,size=16m,uid={0},gid={0},mode={mode}", engine.uid);

        ContainerCreateBody {
            image: Some(image(database.kind).into()),
            user: Some(engine.user.into()),
            entrypoint: engine.entrypoint,
            cmd: Some(engine.command),
            env: Some(engine.env),
            labels: Some(labels),
            stop_timeout: Some(60),
            host_config: Some(HostConfig {
                memory: Some(memory),
                memory_swap: Some(memory),
                nano_cpus: Some((cpus * 1e9) as i64),
                pids_limit: Some(engine.pids),
                shm_size: Some(memory / 4),
                cap_drop: Some(vec!["ALL".into()]),
                security_opt: Some(vec!["no-new-privileges".into()]),
                readonly_rootfs: Some(true),
                tmpfs: Some(HashMap::from([
                    ("/tmp".to_string(), small_folder("1777")),
                    ("/var/run/postgresql".to_string(), small_folder("3775")),
                ])),
                // Docker fills an empty volume from the image's folder, so it
                // starts out belonging to its user.
                mounts: Some(vec![Mount {
                    source: Some(name(database.id)),
                    target: Some(engine.data.into()),
                    typ: Some(MountType::VOLUME),
                    ..Default::default()
                }]),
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
                network_mode: Some(name(database.id)),
                ..Default::default()
            }),
            networking_config: Some(NetworkingConfig {
                endpoints_config: Some(HashMap::from([(
                    name(database.id),
                    EndpointSettings {
                        ipam_config: Some(EndpointIpamConfig {
                            ipv4_address: Some(addresses.database),
                            ..Default::default()
                        }),
                        mac_address: Some(addresses.mac),
                        ..Default::default()
                    },
                )])),
            }),
            ..Default::default()
        }
    }

    /// Ready when Postgres answers over the network: while it's still setting
    /// itself up, it only does on its local socket.
    async fn wait_until_ready(&self, id: i64, kind: DatabaseKind) -> laravel::Result<()> {
        let started = Instant::now();
        let command: &[&str] = match kind {
            DatabaseKind::Postgres => &["pg_isready", "--quiet", "--host=127.0.0.1"],
            DatabaseKind::Files => &files::READY,
        };
        loop {
            let ready = self
                .exec(id, command, None::<&[u8]>, tokio::io::sink())
                .await;
            if ready.is_ok() {
                return Ok(());
            }
            if started.elapsed() > START_TIMEOUT {
                return Err(laravel::Error::msg(format!(
                    "The database didn't start within {} seconds. Its log is in: docker logs {}",
                    START_TIMEOUT.as_secs(),
                    name(id)
                )));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
}

#[async_trait]
impl DatabaseHost for DockerDatabases {
    async fn ensure(&self, database: &DatabaseSpec) -> laravel::Result<()> {
        let id = database.id;
        let container = name(id);
        // Docker refuses more processors than the server has.
        let info = self.docker.info().await;
        let cores = info.ok().and_then(|info| info.ncpu).unwrap_or(1).max(1);
        let cpus = database.plan.cpus.min(cores as f64);
        let config = format!(
            "{} {}MB {cpus}",
            image(database.kind),
            database.plan.memory_mb
        );

        let current = match self.docker.inspect_container(&container, None).await {
            Ok(current) => Some(current),
            Err(e) if missing(&e) => None,
            Err(e) => return Err(error("Couldn't read the database's container", e)),
        };
        let same = current
            .as_ref()
            .and_then(|current| current.config.as_ref()?.labels.as_ref()?.get(CONFIG_LABEL))
            .is_some_and(|label| *label == config);
        if !same {
            // Before stopping the old one, so it's only away for a moment.
            self.pull(image(database.kind)).await?;
            self.create_network(id).await?;
            if current.is_some() {
                let options = StopContainerOptions {
                    t: Some(60),
                    ..Default::default()
                };
                gone(
                    self.docker.stop_container(&container, Some(options)).await,
                    "Couldn't stop the database",
                )?;
                let options = RemoveContainerOptions::default();
                gone(
                    self.docker
                        .remove_container(&container, Some(options))
                        .await,
                    "Couldn't replace the database's container",
                )?;
            }
            // Naming a volume that exists returns it as it is.
            self.docker
                .create_volume(VolumeCreateRequest {
                    name: Some(container.clone()),
                    labels: Some(Self::labels(id)),
                    ..Default::default()
                })
                .await
                .map_err(|e| error("Couldn't create the database's volume", e))?;
            let options = CreateContainerOptions {
                name: Some(container.clone()),
                ..Default::default()
            };
            self.docker
                .create_container(Some(options), Self::container(database, &config, cpus))
                .await
                .map_err(|e| error("Couldn't create the database's container", e))?;
        }
        // Nothing happens if it runs already.
        self.docker
            .start_container(&container, None)
            .await
            .map_err(|e| error("Couldn't start the database", e))?;
        self.wait_until_ready(id, database.kind).await?;
        self.set_up(database).await
    }

    async fn remove(&self, id: i64) -> laravel::Result<()> {
        let name = name(id);
        let options = RemoveContainerOptions {
            force: true,
            ..Default::default()
        };
        gone(
            self.docker.remove_container(&name, Some(options)).await,
            "Couldn't remove the database's container",
        )?;
        gone(
            self.docker
                .remove_volume(&name, None::<RemoveVolumeOptions>)
                .await,
            "Couldn't delete the database's data",
        )?;
        // Sites that used it are still on its network.
        if let Ok(network) = self.docker.inspect_network(&name, None).await {
            for container in network.containers.unwrap_or_default().into_keys() {
                let request = NetworkDisconnectRequest {
                    container,
                    force: Some(true),
                };
                let _ = self.docker.disconnect_network(&name, request).await;
            }
        }
        gone(
            self.docker.remove_network(&name).await,
            "Couldn't remove the database's network",
        )
    }

    async fn dump(&self, database: &DatabaseSpec, path: &Path) -> laravel::Result<()> {
        let id = database.id;
        let (dump, list): (&[&str], &[&str]) = match database.kind {
            DatabaseKind::Postgres => (
                &[
                    "pg_dump",
                    "--username=postgres",
                    "--format=custom",
                    "--no-owner",
                    "--no-privileges",
                    Part::App.name(),
                ],
                &["pg_restore", "--list"],
            ),
            DatabaseKind::Files => (&["sh", "-c", files::DUMP], &["tar", "-tf", "-"]),
        };
        let file = tokio::fs::File::create(path).await?;
        self.exec(id, dump, None::<&[u8]>, file).await?;
        // A file that doesn't list back isn't a backup.
        let file = tokio::fs::File::open(path).await?;
        self.exec(id, list, Some(file), tokio::io::sink()).await
    }

    async fn restore(&self, database: &DatabaseSpec, path: &Path) -> laravel::Result<()> {
        let id = database.id;
        let file = tokio::fs::File::open(path).await?;
        if database.kind == DatabaseKind::Files {
            let unpack = ["sh", "-c", files::UNPACK];
            self.exec(id, &unpack, Some(file), tokio::io::sink())
                .await?;
            self.docker
                .restart_container(&name(id), None::<RestartContainerOptions>)
                .await
                .map_err(|e| error("Couldn't restart the file storage", e))?;
            self.wait_until_ready(id, database.kind).await?;
            // The backup may be from before a change of limits.
            return self.set_up(database).await;
        }

        self.sql(id, postgres::NEW_SQL).await?;
        let command = [
            "pg_restore",
            "--username=postgres",
            "--role=app",
            "--no-owner",
            "--no-privileges",
            "--single-transaction",
            "--exit-on-error",
            "--dbname=app_new",
        ];
        self.exec(id, &command, Some(file), tokio::io::sink())
            .await?;
        if let Err(problem) = self.sql(id, postgres::SWAP_SQL).await {
            // Let sites back in to the data they had.
            let _ = self
                .sql(id, "ALTER DATABASE app ALLOW_CONNECTIONS true;\n\\q\n")
                .await;
            return Err(problem);
        }
        Ok(())
    }

    async fn size(&self, database: &DatabaseSpec) -> laravel::Result<i64> {
        let (size, unit) = match database.kind {
            DatabaseKind::Postgres => (self.sql(database.id, postgres::SIZE_SQL).await?, 1),
            DatabaseKind::Files => (self.sh(database.id, files::SIZE).await?, 1024),
        };
        size.parse::<i64>()
            .map(|size| size * unit)
            .map_err(|_| laravel::Error::msg(format!("The database gave an odd size: {size}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn databases_use_the_images_dependabot_updates() {
        let stack = include_str!("../../deploy/stack.yml");
        assert!(
            stack.contains(&format!("image: {}\n", postgres::IMAGE)),
            "update postgres::IMAGE to the postgres image in deploy/stack.yml"
        );
        let images = include_str!("../../deploy/images/docker-compose.yml");
        assert!(
            images.contains(&format!("image: {}\n", files::IMAGE)),
            "update files::IMAGE to the rustfs image in deploy/images/docker-compose.yml"
        );
    }
}
