#!/bin/bash
# Kills the process of the bench VM with SIGKILL, as a crash of the VM or of
# the host would, then shows what Podman reads of it right after.
set -uo pipefail
. "$(dirname "$0")/env.sh"
pid=$(vm_pid)
[ -n "$pid" ] || { echo 'no VM process of this bench is running'; exit 1; }
echo "kill -9 $pid: $(ps -o comm= -p "$pid")"
kill -9 "$pid"
sleep 3
echo "-- after the kill"
pgrep -fl "(krunkit|vfkit|gvproxy).*($FMB_ROOT|$FMB_TMP)" | cut -c1-120 || true
podman machine list
podman machine inspect --format '{{.State}}' 2>&1
