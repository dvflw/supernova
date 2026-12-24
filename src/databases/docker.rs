//! `DockerDatabases`: project databases with the Docker Engine on this
//! server.
//!
//! Each database has a network of its own that leads nowhere else. Only its
//! sites' containers join it (`DockerDriver::start`). Postgres runs as its
//! own user without any privileges, and nothing but its data is writable.
//! Commands go through the container's local socket, as the superuser, whose
//! network password nobody knows.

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
    RemoveVolumeOptions, StopContainerOptions,
};
use futures_util::StreamExt;
use tokio::io::{AsyncRead, AsyncWriteExt};

use super::host::{DatabaseHost, DatabaseSpec, Part, addresses, name};

/// Marks what belongs to a database, with its ID.
const DATABASE_LABEL: &str = "dev.supernova.database";
/// What the container was made with, to tell when it has to be replaced.
const CONFIG_LABEL: &str = "dev.supernova.database.config";

/// The same image as Supernova's own database in `deploy/stack.yml`, where
/// Dependabot updates it. A database moves to a new one after its nightly
/// backup.
const IMAGE: &str =
    "postgres:17.12@sha256:2c8b5bd9fc09bfde001dd6a6f7cd19294a20be098d555b64c945a1de8a233a49";

/// How long Postgres gets to accept connections, after a crash included.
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

/// Creates each part's user and database unless they're there, and sets the
/// passwords. Also undoes a restore that was cut off.
fn setup_sql(database: &DatabaseSpec) -> String {
    let mut sql = String::new();
    for (part, password) in [
        (Part::App, &database.password),
        (Part::Preview, &database.preview_password),
    ] {
        let name = part.name();
        sql.push_str(&format!(
            "SELECT 'CREATE ROLE {name} LOGIN' WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname = '{name}')\\gexec\n\
             ALTER ROLE {name} PASSWORD '{password}';\n\
             SELECT 'CREATE DATABASE {name} OWNER {name}' WHERE NOT EXISTS (SELECT FROM pg_database WHERE datname = '{name}')\\gexec\n\
             ALTER DATABASE {name} ALLOW_CONNECTIONS true;\n\
             REVOKE ALL ON DATABASE {name} FROM PUBLIC;\n"
        ));
    }
    sql.push_str("REVOKE ALL ON DATABASE postgres FROM PUBLIC;\n\\q\n");
    sql
}

/// Puts the restored `app_new` in place of `app`, in one step.
const SWAP_SQL: &str = "\
ALTER DATABASE app ALLOW_CONNECTIONS false;
SELECT pg_terminate_backend(pid, 5000) FROM pg_stat_activity WHERE datname IN ('app', 'app_new');
BEGIN;
ALTER DATABASE app RENAME TO app_old;
ALTER DATABASE app_new RENAME TO app;
COMMIT;
DROP DATABASE app_old;
\\q
";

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

    async fn pull(&self) -> laravel::Result<()> {
        if self
            .docker
            .inspect_image(IMAGE, None::<InspectImageOptions>)
            .await
            .is_ok()
        {
            return Ok(());
        }
        let options = CreateImageOptions {
            from_image: Some(IMAGE.into()),
            ..Default::default()
        };
        let mut progress = self.docker.create_image(Some(options), None, None);
        while let Some(step) = progress.next().await {
            step.map_err(|e| error("Couldn't download Postgres", e))?;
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
        let quarter = database.plan.memory_mb / 4;
        let settings = [
            format!("shared_buffers={quarter}MB"),
            format!("effective_cache_size={}MB", quarter * 3),
            format!("maintenance_work_mem={}MB", quarter / 4),
            "max_connections=50".into(),
        ];
        let command = std::iter::once("postgres".to_string())
            .chain(settings.into_iter().flat_map(|s| ["-c".to_string(), s]))
            .collect();
        let mut labels = Self::labels(database.id);
        labels.insert(CONFIG_LABEL.into(), config.into());
        let addresses = addresses(database.id);
        let small_folder = |mode: &str| format!("rw,size=16m,uid=999,gid=999,mode={mode}");

        ContainerCreateBody {
            image: Some(IMAGE.into()),
            user: Some("postgres".into()),
            cmd: Some(command),
            // Only used when the data folder is made, and then forgotten.
            env: Some(vec![format!("POSTGRES_PASSWORD={}", super::new_password())]),
            labels: Some(labels),
            stop_timeout: Some(60),
            host_config: Some(HostConfig {
                memory: Some(memory),
                memory_swap: Some(memory),
                nano_cpus: Some((cpus * 1e9) as i64),
                pids_limit: Some(256),
                shm_size: Some(memory / 4),
                cap_drop: Some(vec!["ALL".into()]),
                security_opt: Some(vec!["no-new-privileges".into()]),
                readonly_rootfs: Some(true),
                tmpfs: Some(HashMap::from([
                    ("/tmp".to_string(), small_folder("1777")),
                    ("/var/run/postgresql".to_string(), small_folder("3775")),
                ])),
                // Docker fills an empty volume from the image's folder, so it
                // starts out belonging to Postgres's user.
                mounts: Some(vec![Mount {
                    source: Some(name(database.id)),
                    target: Some("/var/lib/postgresql/data".into()),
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
    async fn wait_until_ready(&self, id: i64) -> laravel::Result<()> {
        let started = Instant::now();
        let command = ["pg_isready", "--quiet", "--host=127.0.0.1"];
        loop {
            let ready = self
                .exec(id, &command, None::<&[u8]>, tokio::io::sink())
                .await;
            if ready.is_ok() {
                return Ok(());
            }
            if started.elapsed() > START_TIMEOUT {
                return Err(laravel::Error::msg(format!(
                    "Postgres didn't start within {} seconds. Its log is in: docker logs {}",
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
        let config = format!("{IMAGE} {}MB {cpus}", database.plan.memory_mb);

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
            self.pull().await?;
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
        self.wait_until_ready(id).await?;
        self.sql(id, &setup_sql(database)).await?;
        Ok(())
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

    async fn dump(&self, id: i64, path: &Path) -> laravel::Result<()> {
        let file = tokio::fs::File::create(path).await?;
        let command = [
            "pg_dump",
            "--username=postgres",
            "--format=custom",
            "--no-owner",
            "--no-privileges",
            Part::App.name(),
        ];
        self.exec(id, &command, None::<&[u8]>, file).await?;
        // A file that doesn't list back isn't a backup.
        let file = tokio::fs::File::open(path).await?;
        self.exec(id, &["pg_restore", "--list"], Some(file), tokio::io::sink())
            .await
    }

    async fn restore(&self, id: i64, path: &Path) -> laravel::Result<()> {
        self.sql(
            id,
            "DROP DATABASE IF EXISTS app_old;\n\
             DROP DATABASE IF EXISTS app_new WITH (FORCE);\n\
             CREATE DATABASE app_new OWNER app;\n\
             REVOKE ALL ON DATABASE app_new FROM PUBLIC;\n\\q\n",
        )
        .await?;
        let file = tokio::fs::File::open(path).await?;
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
        if let Err(problem) = self.sql(id, SWAP_SQL).await {
            // Let sites back in to the data they had.
            let _ = self
                .sql(id, "ALTER DATABASE app ALLOW_CONNECTIONS true;\n\\q\n")
                .await;
            return Err(problem);
        }
        Ok(())
    }

    async fn size(&self, id: i64) -> laravel::Result<i64> {
        let size = self
            .sql(
                id,
                "SELECT sum(pg_database_size(oid))::bigint FROM pg_database WHERE datallowconn;\n\\q\n",
            )
            .await?;
        size.parse()
            .map_err(|_| laravel::Error::msg(format!("Postgres gave an odd size: {size}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn databases_use_the_stacks_postgres() {
        let stack = include_str!("../../deploy/stack.yml");
        assert!(
            stack.contains(&format!("image: {IMAGE}\n")),
            "update IMAGE to the postgres image in deploy/stack.yml"
        );
    }
}
