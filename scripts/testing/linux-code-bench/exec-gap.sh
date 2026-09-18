#!/bin/bash
# Usage: exec-gap.sh <name>
# The window of issue #204: from the start of the pod's service, whether
# `podman exec` reaches the database member, beside what its Unit reads.
systemctl --user stop fadogen-$1-pod.service; sleep 2
t0=$(date +%s%N); systemctl --user start fadogen-$1-pod.service
for i in $(seq 1 60); do
  a=$(systemctl --user is-active fadogen-$1-db.service)
  echo 'exit 0' | podman exec -i fadogen-$1-db sh -s >/dev/null 2>/tmp/err; rc=$?
  echo "$(( ($(date +%s%N) - t0) / 1000000 )) ms unit=$a exec rc=$rc $(tr '\n' ' ' </tmp/err | head -c 140)"
  [ "$rc" = 0 ] && break; sleep 0.05
done
