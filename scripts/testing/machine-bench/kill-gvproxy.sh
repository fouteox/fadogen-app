#!/bin/bash
# Kills the gvproxy of the bench VM with SIGKILL and leaves the VM running,
# then shows what Podman reads of the Machine right after (issue #364).
set -uo pipefail
. "$(dirname "$0")/env.sh"
pid=$(gvproxy_pid)
[ -n "$pid" ] || { echo 'no gvproxy of this bench is running'; exit 1; }
echo "kill -9 $pid: $(ps -o comm= -p "$pid")"
kill -9 "$pid"
sleep 3
echo "-- after the kill"
pgrep -fl "(krunkit|vfkit|gvproxy).*($FMB_ROOT|$FMB_TMP)" | cut -c1-120 || true
podman machine list
podman machine inspect --format '{{.State}}' 2>&1
podman machine ssh -- true 2>&1 | tail -1 || true
