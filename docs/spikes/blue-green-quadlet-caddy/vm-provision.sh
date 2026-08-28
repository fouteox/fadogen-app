#!/usr/bin/env bash
# PROTOTYPE — provision the throwaway spike VM (#76). Run as root inside the VM.
# Usage: vm-provision.sh <proto_dir>
set -euo pipefail
PROTO="${1:?usage: vm-provision.sh <proto_dir>}"

export DEBIAN_FRONTEND=noninteractive
apt-get update -q
apt-get install -yq podman uidmap passt curl python3 jq gpg

# Caddy from the official repo (Debian's 2.6.2 is from 2022)
if [[ ! -f /etc/apt/sources.list.d/caddy-stable.list ]]; then
    curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/gpg.key' |
        gpg --dearmor -o /usr/share/keyrings/caddy-stable-archive-keyring.gpg
    curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/debian.deb.txt' \
        >/etc/apt/sources.list.d/caddy-stable.list
    apt-get update -q
fi
apt-get install -yq caddy
caddy version

# deploy user, rootless podman via linger (same identity model as prod)
id deploy &>/dev/null || useradd -m -s /bin/bash deploy
loginctl enable-linger deploy

# Quadlet dirs: each level with the right owner (provisioning.md piège #6)
for d in .config .config/containers .config/containers/systemd; do
    install -d -o deploy -g deploy "/home/deploy/$d"
done

# Caddy: JSON base + site fragments depositable by deploy; boot re-renders from files
install -d -o root -g root /etc/caddy
install -m 644 "$PROTO/caddy/base.json" /etc/caddy/base.json
install -d -o caddy -g deploy -m 775 /etc/caddy/sites
touch /etc/caddy/caddy.json && chown caddy:caddy /etc/caddy/caddy.json
install -m 755 "$PROTO/bin/caddy-render-config" /usr/local/bin/caddy-render-config
install -m 755 "$PROTO/bin/spin-deploy" /usr/local/bin/spin-deploy

mkdir -p /etc/systemd/system/caddy.service.d
cat >/etc/systemd/system/caddy.service.d/override.conf <<'EOF'
[Service]
ExecStartPre=/usr/local/bin/caddy-render-config --write
ExecStart=
ExecStart=/usr/bin/caddy run --config /etc/caddy/caddy.json
ExecReload=
EOF
systemctl daemon-reload

# Initial site fragment: blue is the first active color
cat >/etc/caddy/sites/demo.json <<'EOF'
{"handle":[{"handler":"reverse_proxy","upstreams":[{"@id":"demo-upstream","dial":"127.0.0.1:8081"}]}]}
EOF
chown deploy:deploy /etc/caddy/sites/demo.json
systemctl restart caddy
systemctl --no-pager --lines=5 status caddy

# App sources for image builds under deploy
install -d -o deploy -g deploy /home/deploy/app
install -o deploy -g deploy -m 644 "$PROTO/app/server.py" "$PROTO/app/Containerfile" /home/deploy/app/
install -o deploy -g deploy -m 644 "$PROTO/loadgen.py" /home/deploy/loadgen.py
echo "provision done"
