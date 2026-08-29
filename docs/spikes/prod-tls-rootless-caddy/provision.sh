#!/usr/bin/env bash
# SPIKE #71 — banc TLS de prod : Caddy en Quadlet rootless socket-activé sous deploy.
# À lancer en root dans la VM. Usage: provision.sh <dir_du_spike_monté>
set -euo pipefail
SPIKE="${1:?usage: provision.sh <spike_dir>}"

export DEBIAN_FRONTEND=noninteractive
apt-get update -q
apt-get install -yq podman uidmap passt curl jq python3 openssl

# Ports bas pour le rootless : sysctl host-wide, la voie officielle Podman/Red Hat
install -m 644 "$SPIKE/80-spin-unprivileged-ports.conf" /etc/sysctl.d/80-spin-unprivileged-ports.conf
sysctl --system >/dev/null
sysctl net.ipv4.ip_unprivileged_port_start

# deploy user, rootless podman via linger (modèle d'identité de prod)
id deploy &>/dev/null || useradd -m -s /bin/bash deploy
loginctl enable-linger deploy

# Quadlet dirs : chaque niveau avec le bon owner (provisioning.md piège #6)
for d in .config .config/containers .config/containers/systemd .config/systemd .config/systemd/user; do
    install -d -o deploy -g deploy "/home/deploy/$d"
done

# Config Caddy déposée sous deploy (le rootless possède tout son état)
install -d -o deploy -g deploy /home/deploy/caddy /home/deploy/caddy-image
install -o deploy -g deploy -m 644 "$SPIKE/caddy.json" /home/deploy/caddy/caddy.json
install -o deploy -g deploy -m 644 "$SPIKE/caddy.container" /home/deploy/.config/containers/systemd/caddy.container
install -o deploy -g deploy -m 644 "$SPIKE/spin.network" /home/deploy/.config/containers/systemd/spin.network
install -o deploy -g deploy -m 644 "$SPIKE/caddy.socket" /home/deploy/.config/systemd/user/caddy.socket
install -o deploy -g deploy -m 644 "$SPIKE/Containerfile" /home/deploy/caddy-image/Containerfile

# L'image custom (modules DNS précompilés) que caddy.container référence
runuser -u deploy -- podman build -q -t localhost/spin-caddy:spike /home/deploy/caddy-image

echo "provision done"
