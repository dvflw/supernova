//! What containers in gVisor need from Docker.

use bollard::Docker;
use bollard::errors::Error;
use bollard::models::{ContainerCreateBody, Mount, MountType};
use bollard::query_parameters::CreateContainerOptions;

/// gVisor's Docker runtime, which `deploy.sh` installs.
pub const RUNTIME: &str = "runsc";

/// Where a server lists the DNS servers it uses itself. The first is
/// systemd-resolved's list (Ubuntu, where `/etc/resolv.conf` only names a
/// resolver on the server's own loopback).
const RESOLVERS: [&str; 2] = ["/run/systemd/resolve/resolv.conf", "/etc/resolv.conf"];

/// Creates a container that runs in gVisor, and gives it the server's own
/// DNS servers. Docker's DNS server on a named network listens on the
/// container's loopback, outside gVisor, so nothing in gVisor can look up a
/// name there (<https://gvisor.dev/docs/user_guide/faq/>).
pub async fn create(
    docker: &Docker,
    name: &str,
    container: ContainerCreateBody,
) -> Result<(), Error> {
    let mut result = Ok(());
    for resolvers in RESOLVERS {
        let options = CreateContainerOptions {
            name: Some(name.to_string()),
            ..Default::default()
        };
        result = docker
            .create_container(Some(options), with_resolvers(container.clone(), resolvers))
            .await
            .map(|_| ());
        // The files are the server's, so only Docker can say which exist.
        if !matches!(&result, Err(e) if e.to_string().contains("bind source path does not exist")) {
            break;
        }
    }
    result
}

fn with_resolvers(mut container: ContainerCreateBody, path: &str) -> ContainerCreateBody {
    container
        .host_config
        .get_or_insert_default()
        .mounts
        .get_or_insert_default()
        .push(Mount {
            source: Some(path.into()),
            target: Some("/etc/resolv.conf".into()),
            typ: Some(MountType::BIND),
            read_only: Some(true),
            ..Default::default()
        });
    container
}
