#!/bin/bash
# The reads of systemd and Podman the note quotes, for the pod of <name>.
name=$1; p=fadogen-$name
echo "== generator"; ls "$XDG_RUNTIME_DIR"/systemd/generator/ | grep $p
echo "== pod service"; systemctl --user cat $p-pod.service | grep -v '^#\|^$' | grep 'TimeoutStartSec\|ExecStartPre=\|Restart=\|Type=\|WantedBy\|^\[' | cut -c1-330
echo "== TimeoutStartUSec"; for u in pod php db cache; do printf '%s ' $u; systemctl --user show $p-$u.service -p TimeoutStartUSec; done
echo "== php member"; systemctl --user cat $p-php.service | grep 'ExecStart=' | tr ' ' '\n' | grep -A1 '^--user\|^-v$\|^--pod' | tr '\n' ' '; echo
podman exec $p-php id
echo "== pasta"; pgrep -a pasta | cut -c1-260
echo "== published port"; ss -ltnH | grep ':200[0-9][0-9] '
echo "== linger"; loginctl show-user admin -p Linger; ls -l /var/lib/systemd/linger/
echo "== network-online"; systemctl is-active network-online.target
echo "== caddy project file"; cat ~/fadogen-bench/app/config/caddy/projects/*$name* 2>/dev/null | grep -v '^$' | head -20
