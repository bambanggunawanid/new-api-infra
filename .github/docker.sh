#!/usr/bin/env bash
# Gets a machine of GitHub ready for the tests with real Docker (crates/ctl/tests/docker.rs, live/, crates/e2e/tests/deploy).
# The test machines borrow /usr of this one, so what blancectl needs on a server must be here.
set -Eeuo pipefail

sudo apt-get update -qq
sudo apt-get install -y -qq age binutils e2fsprogs iptables minisign rclone sqlite3 > /dev/null

has_store() { [[ "$(docker info --format '{{json .DriverStatus}}')" == *containerd* ]]; }

# A local image has the digest of the registry only in containerd's image store. Docker 29 begins with it, older ones do not.
if ! has_store; then
  settings=/etc/docker/daemon.json
  old='{}'
  if [[ -s "${settings}" ]]; then old="$(sudo cat "${settings}")"; fi
  jq '.features["containerd-snapshotter"] = true' <<< "${old}" | sudo tee "${settings}.new" > /dev/null
  sudo mv "${settings}.new" "${settings}"
  sudo systemctl restart docker
fi
docker info --format 'Docker {{.ServerVersion}}, images in {{.Driver}}'
has_store || { echo "::error::Docker has no containerd image store"; exit 1; }
