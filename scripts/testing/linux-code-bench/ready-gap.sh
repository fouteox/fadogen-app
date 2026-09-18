#!/bin/bash
# The gap between the Unit of a member reading `active` and its server answering.
systemctl --user stop fadogen-$1-pod.service; sleep 2
t0=$(date +%s%N); systemctl --user start fadogen-$1-pod.service
for i in $(seq 1 60); do
  a=$(systemctl --user is-active fadogen-$1-db.service)
  if podman exec fadogen-$1-db sh -c "$2" >/dev/null 2>/tmp/err; then r=ready; else r="refused: $(tr '\n' ' ' </tmp/err | head -c 110)"; fi
  echo "$(( ($(date +%s%N) - t0) / 1000000 )) ms unit=$a server=$r"
  [ "$r" = ready ] && break; sleep 0.1
done
