#!/bin/bash
# The AppArmor denials of every boot of the bench, by profile, operation and
# command. The journal is persistent on Ubuntu, and the kernel transport read
# without -k, which implies -b, covers both boots. Fails when a denial names a
# program of the container runtime, by its profile or its command: the
# project's mount at the same path and pasta are measured to pass with none.
set -euo pipefail

# Read apart from the filter, so a journal that cannot be read fails the
# bench rather than passing for one without denials.
journal=$(sudo journalctl _TRANSPORT=kernel --no-pager)
case $journal in
  '' | '-- No entries --')
    echo "the kernel journal holds no entry" >&2
    exit 1
    ;;
esac
denials=$(printf '%s\n' "$journal" | grep 'apparmor="DENIED"' || true)
fields() {
  awk '{
    line = ""
    split("profile operation comm", keys, " ")
    for (i = 1; i <= 3; i++) {
      value = "-"
      if (match($0, keys[i] "=\"[^\"]*\"")) value = substr($0, RSTART, RLENGTH)
      line = line (i > 1 ? " " : "") value
    }
    print line
  }'
}
if [ -n "$denials" ]; then
  printf '%s\n' "$denials" | fields | sort | uniq -c
fi
echo "AppArmor DENIED, every boot: $(printf '%s' "$denials" | grep -c . || true)"
# systemd names a process it forks "(name)" until the exec, as in comm="(python3)".
runtime=$(printf '%s\n' "$denials" | fields | grep -cE '(profile|comm)="\(?(podman|crun|conmon|passt|pasta)[^"]*"' || true)
echo "AppArmor DENIED, container runtime: $runtime"
[ "$runtime" = 0 ]
