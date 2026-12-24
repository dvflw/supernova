#!/bin/bash
# Runs a command as root on a new Ubuntu server with Docker, which is itself
# a privileged container. The server has ports of its own: the machines that
# run our checks sometimes use 443 themselves.
#
#     tests/server.sh tests/install.sh
set -euo pipefail

cd "$(dirname "$0")/.."
server=sn-test-server
trap 'docker rm -fv $server > /dev/null' EXIT

docker run -d --privileged --name $server --hostname $server \
    -v "$PWD:$PWD" -w "$PWD" -v /var/lib/docker -v /var/lib/containerd \
    mirror.gcr.io/library/ubuntu:24.04 sleep infinity > /dev/null
docker exec -e DEBIAN_FRONTEND=noninteractive $server sh -c '
    apt-get update -q
    apt-get install -yq --no-install-recommends \
        ca-certificates curl docker-compose-v2 docker-buildx docker.io gnupg iproute2 iptables openssl procps
    # No systemd in a container. This is all the installer asks of it.
    printf "#!/bin/sh\n[ \"\$*\" = \"reload docker\" ] && exec pkill -HUP -x dockerd\n" > /usr/local/bin/systemctl
    chmod +x /usr/local/bin/systemctl
' > /dev/null
# Lets the server limit its own containers' memory: with cgroup v2, only a
# group without processes of its own can. Docker's own docker-in-docker image
# does the same.
docker exec $server sh -c '
    cd /sys/fs/cgroup
    [ -f cgroup.controllers ] || exit 0
    mkdir -p init
    xargs -rn1 < cgroup.procs > init/cgroup.procs || true
    sed -e "s/ / +/g" -e "s/^/+/" cgroup.controllers > cgroup.subtree_control
'
docker exec -d $server sh -c 'exec dockerd > /var/log/dockerd.log 2>&1'
for _ in $(seq 60); do
    docker exec $server docker info > /dev/null 2>&1 && break
    sleep 0.5
done
docker exec $server docker info > /dev/null || { docker exec $server tail -n 30 /var/log/dockerd.log; exit 1; }
docker exec $server "$@"
