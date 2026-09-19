#!/bin/bash
# Runs inside the WSL machine of Podman, as its rootless user (issue #148).
# Every line is a measure: nothing here stops at the first refusal.
set -u

echo "== user and home"
id
echo "HOME=$HOME"
echo "XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-unset}"

echo "== systemd"
ps -p 1 -o pid,comm
systemctl is-system-running
systemctl --user is-system-running
loginctl show-user "$(id -un)" -p State -p Linger

echo "== quadlet directory"
ls -la "$HOME/.config/containers/systemd" 2>&1
generator=/usr/lib/systemd/user-generators/podman-user-generator
ls -la "$generator" 2>&1

echo "== a pod with [Install], dropped where the app drops its own"
mkdir -p "$HOME/.config/containers/systemd"
cat >"$HOME/.config/containers/systemd/fadogen-bench148.pod" <<'UNIT'
[Pod]
PodName=fadogen-bench148

[Install]
WantedBy=default.target
UNIT
cat >"$HOME/.config/containers/systemd/fadogen-bench148-web.container" <<'UNIT'
[Container]
Image=docker.io/library/alpine:3.22
Pod=fadogen-bench148.pod
Exec=sleep infinity
UNIT
systemctl --user daemon-reload
"$generator" --user --dryrun 2>&1 | grep -c "fadogen-bench148" || true
systemctl --user start fadogen-bench148-pod.service
systemctl --user show fadogen-bench148-pod.service -p ActiveState -p UnitFileState -p ActiveEnterTimestamp
podman pod ps
