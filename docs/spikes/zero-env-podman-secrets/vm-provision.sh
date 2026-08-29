#!/usr/bin/env bash
# PROTOTYPE — provision the throwaway spike VM (#72). Run as root inside the VM.
# Usage: vm-provision.sh <proto_dir>
set -euo pipefail
PROTO="${1:?usage: vm-provision.sh <proto_dir>}"

export DEBIAN_FRONTEND=noninteractive
apt-get update -q
apt-get install -yq podman uidmap passt curl jq openssh-server pass gnupg2

# deploy user, rootless podman via linger (same identity model as prod)
id deploy &>/dev/null || useradd -m -s /bin/bash deploy
loginctl enable-linger deploy

# Quadlet dirs: each level with the right owner (provisioning.md piege #6)
for d in .config .config/containers .config/containers/systemd; do
    install -d -o deploy -g deploy "/home/deploy/$d"
done

# Local sshd so the bounded-command key can be exercised end to end.
systemctl enable --now ssh
install -d -o deploy -g deploy -m 700 /home/deploy/.ssh

echo "provision done"
