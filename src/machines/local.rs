//! Builds on this server, in containers, with no cloud account.
//!
//! The same builder image as everywhere else ([`super::ssh`]) runs in a
//! container per build. Nothing goes through the build bucket: the source is
//! copied into the container and the output out of it, and each site's cache
//! is a volume.
//!
//! Sites come first. A build gets a small share of a busy processor, a
//! memory limit, and is the first to be stopped when memory runs out. It has
//! a network of its own, so it can't reach the database or the sites, and
//! runs in gVisor (`SANDBOX`).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use async_trait::async_trait;
use bollard::Docker;
use bollard::container::LogOutput;
use bollard::exec::{CreateExecOptions, StartExecResults};
use bollard::models::{
    ContainerCreateBody, HostConfig, Mount, MountType, NetworkCreateRequest, VolumeCreateRequest,
};
use bollard::query_parameters::{
    CreateImageOptions, DownloadFromContainerOptions, InspectImageOptions, ListContainersOptions,
    ListVolumesOptions, RemoveContainerOptions, RemoveImageOptions, RemoveVolumeOptions,
    UploadToContainerOptions,
};
use futures_util::StreamExt;
use tokio::io::AsyncWriteExt;
use tokio_util::io::ReaderStream;

use crate::microvm::{BUILDER_IMAGE, Progress, parse_poll};
use crate::runtime::sandbox;

/// On a build's container: its deployment.
const BUILD_LABEL: &str = "dev.supernova.build";
/// On a cache volume: its key (`build_cache::Cache`).
const CACHE_LABEL: &str = "dev.supernova.build-cache";
/// The network builds run in. Its containers can't reach each other either.
const NETWORK: &str = "sn-builds";
/// The lock around counting the running builds and adding one.
const LOCK: &str = "local-builds";

/// gVisor's runtime, which `deploy.sh` installs. Buildah mounts things in a
/// namespace of its own, which Docker's syscall filter and AppArmor forbid on
/// the server's kernel. gVisor gives each build a kernel in user space, so
/// it can do that there, and client code never reaches the server's own.
const SANDBOX: &str = sandbox::RUNTIME;

/// Where the build's files are in its container.
pub const FILES: &str = "/sn";
/// Where the site's own cache is, and the one it may only read.
pub const CACHE: &str = "/sn-cache/own";
pub const FALLBACK: &str = "/sn-cache/fallback";

const GIB: i64 = 1024 * 1024 * 1024;

/// The least memory a server needs to build next to its sites. A "4 GB"
/// server has a little less than that.
const LEAST_MEMORY: i64 = 7 * GIB / 2;

/// Checks that a server with this much memory and this processor can build.
pub fn check(memory: i64, arch: &str) -> Result<(), String> {
    if arch != "x86_64" {
        return Err("Builds need an x86-64 server, and this one isn't.".into());
    }
    if memory < LEAST_MEMORY {
        return Err(format!(
            "This server has {:.1} GB of memory. Building next to your sites takes at least 4 GB, so pick another build machine or a bigger server.",
            memory as f64 / GIB as f64
        ));
    }
    Ok(())
}

/// A build's memory limit on a server with this much: half, from 1.5 to 4 GB.
pub fn memory_limit(memory: i64) -> i64 {
    (memory / 2).clamp(3 * GIB / 2, 4 * GIB)
}

/// How many builds run at once on a server with this much memory.
fn slots(memory: i64) -> usize {
    if memory < 7 * GIB { 1 } else { 2 }
}

/// One build to run.
pub struct Build {
    pub deployment_id: i64,
    /// Its container's name.
    pub name: String,
    pub environment: BTreeMap<String, String>,
    /// A tar archive to unpack in `FILES`.
    pub input: PathBuf,
    /// The keys of the caches at `CACHE` and `FALLBACK`.
    pub cache: Option<String>,
    pub fallback: Option<String>,
}

/// Where local builds run.
#[async_trait]
pub trait BuildHost: Send + Sync {
    /// Gets the server ready to build: checks for gVisor and downloads the
    /// builder image.
    async fn prepare(&self) -> laravel::Result<()>;
    /// Starts the build in the background. Returns `false` while there's no
    /// room for another one.
    async fn start(&self, build: &Build) -> laravel::Result<bool>;
    /// The build's state and its log from byte `offset` on.
    async fn poll(&self, name: &str, offset: usize) -> laravel::Result<Progress>;
    /// Copies the file at `path` out of the build's container to `to`.
    async fn fetch(&self, name: &str, path: &str, to: &Path) -> laravel::Result<()>;
    /// Removes the build's container.
    async fn remove(&self, name: &str);
    /// Deletes the cache volumes whose key isn't in `keep`, and fetches the
    /// newest builder image. Nothing waits for it.
    async fn tidy(&self, keep: &[String]);
}

/// Builds with the Docker Engine on this server, through the socket the
/// `builder` container mounts.
pub struct DockerBuilds {
    docker: Docker,
}

fn error(context: &str, error: impl std::fmt::Display) -> laravel::Error {
    laravel::Error::msg(format!("{context}: {error}"))
}

/// The volume with the cache `key`, such as
/// `sn-build-caches-12-production` for `build-caches/12/production.tar.zst`.
fn volume_name(key: &str) -> String {
    let key = key.split('.').next().unwrap_or_default();
    format!("sn-{}", key.replace('/', "-"))
}

impl DockerBuilds {
    /// Connects through `DOCKER_HOST`, or the local socket.
    pub fn connect() -> laravel::Result<Self> {
        let docker =
            Docker::connect_with_local_defaults().map_err(|e| error("Couldn't reach Docker", e))?;
        Ok(Self { docker })
    }

    async fn pull(&self) -> laravel::Result<()> {
        let (image, tag) = BUILDER_IMAGE.rsplit_once(':').expect("it has a tag");
        let options = CreateImageOptions {
            from_image: Some(image.into()),
            tag: Some(tag.into()),
            ..Default::default()
        };
        let mut progress = self.docker.create_image(Some(options), None, None);
        while let Some(step) = progress.next().await {
            step.map_err(|e| error("Couldn't download the builder image", e))?;
        }
        Ok(())
    }

    /// The ID of the builder image that's here.
    async fn image(&self) -> Option<String> {
        self.docker
            .inspect_image(BUILDER_IMAGE, None::<InspectImageOptions>)
            .await
            .ok()?
            .id
    }

    /// Makes sure everything a build needs is here. Returns the server's
    /// memory.
    async fn ready(&self) -> laravel::Result<i64> {
        let info = self
            .docker
            .info()
            .await
            .map_err(|e| error("Couldn't reach Docker", e))?;
        if !info.runtimes.unwrap_or_default().contains_key(SANDBOX) {
            return Err(laravel::Error::msg(
                "Builds here run in gVisor, which this server doesn't have. Run /opt/supernova/update.sh on it to install gVisor, then try again.",
            ));
        }
        if self.image().await.is_none() {
            self.pull().await?;
        }
        self.ensure_network().await?;
        Ok(info.mem_total.unwrap_or_default())
    }

    async fn ensure_network(&self) -> laravel::Result<()> {
        if self.docker.inspect_network(NETWORK, None).await.is_ok() {
            return Ok(());
        }
        self.docker
            .create_network(NetworkCreateRequest {
                name: NETWORK.into(),
                driver: Some("bridge".into()),
                options: Some(HashMap::from([(
                    "com.docker.network.bridge.enable_icc".to_string(),
                    "false".to_string(),
                )])),
                ..Default::default()
            })
            .await
            .map_err(|e| error("Couldn't create the builds' network", e))?;
        Ok(())
    }

    /// The cache `key`'s volume at `target`, made on first use.
    async fn cache(&self, key: &str, target: &str, read_only: bool) -> laravel::Result<Mount> {
        let name = volume_name(key);
        self.docker
            .create_volume(VolumeCreateRequest {
                name: Some(name.clone()),
                labels: Some(HashMap::from([(CACHE_LABEL.to_string(), key.to_string())])),
                ..Default::default()
            })
            .await
            .map_err(|e| error("Couldn't create the build cache", e))?;
        Ok(Mount {
            source: Some(name),
            target: Some(target.into()),
            typ: Some(MountType::VOLUME),
            read_only: Some(read_only),
            ..Default::default()
        })
    }

    /// Creates and starts the build's container if there's room for it.
    async fn create(&self, build: &Build, memory: i64) -> laravel::Result<bool> {
        let filters = HashMap::from([("label".to_string(), vec![BUILD_LABEL.to_string()])]);
        let builds = self
            .docker
            .list_containers(Some(ListContainersOptions {
                all: true,
                filters: Some(filters),
                ..Default::default()
            }))
            .await
            .map_err(|e| error("Couldn't list the running builds", e))?;
        let ours = build.deployment_id.to_string();
        let mut running = 0;
        for container in builds {
            let labels = container.labels.unwrap_or_default();
            if labels.get(BUILD_LABEL) == Some(&ours) {
                // This deployment's last try, whose worker was cut off.
                self.remove(&container.id.unwrap_or_default()).await;
            } else {
                running += 1;
            }
        }
        if running >= slots(memory) {
            return Ok(false);
        }

        // What's copied in and out goes through a volume: gVisor keeps the
        // rest of the container's files to itself. It goes with the container.
        let mut mounts = vec![Mount {
            target: Some(FILES.into()),
            typ: Some(MountType::VOLUME),
            ..Default::default()
        }];
        for (key, target, read_only) in [
            (&build.cache, CACHE, false),
            (&build.fallback, FALLBACK, true),
        ] {
            if let Some(key) = key {
                mounts.push(self.cache(key, target, read_only).await?);
            }
        }
        let limit = memory_limit(memory);
        let host = HostConfig {
            runtime: Some(SANDBOX.into()),
            // The filter would apply inside gVisor, to calls that its own
            // kernel answers. gVisor keeps its own filter on the server's.
            security_opt: Some(vec!["seccomp=unconfined".into()]),
            memory: Some(limit),
            memory_swap: Some(limit * 2),
            // Sites have 1024 each, so they win when the processor is busy.
            cpu_shares: Some(256),
            oom_score_adj: Some(500),
            pids_limit: Some(8192),
            network_mode: Some(NETWORK.into()),
            mounts: Some(mounts),
            init: Some(true),
            auto_remove: Some(true),
            ..Default::default()
        };
        let container = ContainerCreateBody {
            image: Some(BUILDER_IMAGE.into()),
            // It goes by itself after 40 minutes if nobody removes it.
            cmd: Some(vec!["sleep".into(), "2400".into()]),
            env: Some(
                build
                    .environment
                    .iter()
                    .map(|(name, value)| format!("{name}={value}"))
                    .collect(),
            ),
            labels: Some(HashMap::from([(BUILD_LABEL.to_string(), ours)])),
            host_config: Some(host),
            ..Default::default()
        };
        sandbox::create(&self.docker, &build.name, container)
            .await
            .map_err(|e| error("Couldn't create the build's container", e))?;
        self.docker
            .start_container(&build.name, None)
            .await
            .map_err(|e| error("Couldn't start the build's container", e))?;
        Ok(true)
    }

    /// Runs a command in the build's container. Returns what it printed.
    async fn exec(&self, name: &str, command: &[&str]) -> laravel::Result<Vec<u8>> {
        let failed = |e| error("Lost the build's container", e);
        let exec = self
            .docker
            .create_exec(
                name,
                CreateExecOptions {
                    cmd: Some(command.iter().map(ToString::to_string).collect()),
                    attach_stdout: Some(true),
                    attach_stderr: Some(true),
                    ..Default::default()
                },
            )
            .await
            .map_err(failed)?;
        let mut printed = Vec::new();
        if let StartExecResults::Attached { mut output, .. } = self
            .docker
            .start_exec(&exec.id, None)
            .await
            .map_err(failed)?
        {
            while let Some(chunk) = output.next().await {
                if let LogOutput::StdOut { message } = chunk.map_err(failed)? {
                    printed.extend_from_slice(&message);
                }
            }
        }
        Ok(printed)
    }
}

#[async_trait]
impl BuildHost for DockerBuilds {
    async fn prepare(&self) -> laravel::Result<()> {
        self.ready().await.map(|_| ())
    }

    async fn start(&self, build: &Build) -> laravel::Result<bool> {
        let memory = self.ready().await?;
        if !crate::support::exclusive(LOCK, self.create(build, memory)).await? {
            return Ok(false);
        }
        let file = tokio::fs::File::open(&build.input).await?;
        self.docker
            .upload_to_container(
                &build.name,
                Some(UploadToContainerOptions {
                    path: FILES.into(),
                    ..Default::default()
                }),
                bollard::body_try_stream(ReaderStream::new(file)),
            )
            .await
            .map_err(|e| error("Couldn't copy the source to the build", e))?;
        self.exec(&build.name, &["sn-start"]).await?;
        Ok(true)
    }

    async fn poll(&self, name: &str, offset: usize) -> laravel::Result<Progress> {
        let output = self.exec(name, &["sn-poll", &offset.to_string()]).await?;
        Ok(parse_poll(&output))
    }

    async fn fetch(&self, name: &str, path: &str, to: &Path) -> laravel::Result<()> {
        // Docker hands files over in a tar archive.
        let archive = to.with_extension("fetched");
        let mut file = tokio::fs::File::create(&archive).await?;
        let mut chunks = std::pin::pin!(self.docker.download_from_container(
            name,
            Some(DownloadFromContainerOptions { path: path.into() }),
        ));
        while let Some(chunk) = chunks.next().await {
            file.write_all(&chunk.map_err(|e| error("Couldn't copy the build's output", e))?)
                .await?;
        }
        file.flush().await?;
        drop(file);
        let result = laravel::process::Process::new([
            "sh",
            "-c",
            "tar -xOf \"$1\" > \"$2\"",
            "sh",
            &archive.to_string_lossy(),
            &to.to_string_lossy(),
        ])
        .timeout(std::time::Duration::from_secs(300))
        .run()
        .await;
        let _ = std::fs::remove_file(&archive);
        let result = result?;
        if result.failed() {
            return Err(error(
                "Couldn't unpack the build's output",
                result.error_output().trim(),
            ));
        }
        Ok(())
    }

    async fn remove(&self, name: &str) {
        let options = RemoveContainerOptions {
            force: true,
            v: true,
            ..Default::default()
        };
        if let Err(error) = self.docker.remove_container(name, Some(options)).await {
            tracing::debug!(name, %error, "couldn't remove a build's container");
        }
    }

    async fn tidy(&self, keep: &[String]) {
        let filters = HashMap::from([("label".to_string(), vec![CACHE_LABEL.to_string()])]);
        let options = ListVolumesOptions {
            filters: Some(filters),
        };
        let volumes = match self.docker.list_volumes(Some(options)).await {
            Ok(list) => list.volumes.unwrap_or_default(),
            Err(error) => {
                tracing::warn!(%error, "couldn't list the build caches");
                Vec::new()
            }
        };
        for volume in volumes {
            if volume
                .labels
                .get(CACHE_LABEL)
                .is_some_and(|key| !keep.contains(key))
            {
                // Docker refuses while a build uses it.
                let _ = self
                    .docker
                    .remove_volume(&volume.name, None::<RemoveVolumeOptions>)
                    .await;
            }
        }

        let before = self.image().await;
        if let Err(error) = self.pull().await {
            tracing::warn!(%error, "couldn't refresh the builder image");
        }
        if let Some(old) = before
            && self.image().await.as_ref() != Some(&old)
        {
            let _ = self
                .docker
                .remove_image(&old, None::<RemoveImageOptions>, None)
                .await;
        }
    }
}

/// A `BuildHost` for tests. Every build works at once, and its files hold
/// `output`.
#[derive(Default)]
pub struct FakeBuilds {
    pub calls: Mutex<Vec<String>>,
    pub environments: Mutex<Vec<BTreeMap<String, String>>>,
    /// How many times to say there's no room.
    pub busy: Mutex<usize>,
}

impl FakeBuilds {
    fn record(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
}

#[async_trait]
impl BuildHost for FakeBuilds {
    async fn prepare(&self) -> laravel::Result<()> {
        self.record("prepare".into());
        Ok(())
    }

    async fn start(&self, build: &Build) -> laravel::Result<bool> {
        {
            let mut busy = self.busy.lock().unwrap();
            if *busy > 0 {
                *busy -= 1;
                return Ok(false);
            }
        }
        self.record(format!(
            "start {}",
            build.cache.as_deref().unwrap_or("no cache")
        ));
        self.environments
            .lock()
            .unwrap()
            .push(build.environment.clone());
        Ok(true)
    }

    async fn poll(&self, _name: &str, _offset: usize) -> laravel::Result<Progress> {
        Ok(Progress {
            exit_code: Some(0),
            log: b"Build finished\n".to_vec(),
        })
    }

    async fn fetch(&self, _name: &str, path: &str, to: &Path) -> laravel::Result<()> {
        self.record(format!("fetch {path}"));
        std::fs::write(to, "archive bytes")?;
        Ok(())
    }

    async fn remove(&self, _name: &str) {
        self.record("remove".into());
    }

    async fn tidy(&self, keep: &[String]) {
        self.record(format!("keep {}", keep.join(" ")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_server_doesnt_build() {
        // What a 4 GB droplet and a 2 GB one report.
        assert_eq!(check(4_103_000_000, "x86_64"), Ok(()));
        let refused = check(2_055_000_000, "x86_64").unwrap_err();
        assert!(refused.starts_with("This server has 1.9 GB"), "{refused}");
        assert!(check(16 * GIB, "aarch64").is_err());
    }

    #[test]
    fn builds_leave_room_for_sites() {
        for (memory, limit, at_once) in [(4, 2, 1), (8, 4, 2), (32, 4, 2)] {
            assert_eq!(memory_limit(memory * GIB), limit * GIB);
            assert_eq!(slots(memory * GIB), at_once);
        }
    }

    #[test]
    fn each_cache_has_a_volume() {
        assert_eq!(
            volume_name("build-caches/12/production.tar.zst"),
            "sn-build-caches-12-production"
        );
    }
}
