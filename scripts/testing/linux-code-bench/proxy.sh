#!/bin/bash
# The project file the app wrote, served by the pinned Caddy on high ports.
set -u
name=$1; d=~/fadogen-bench/shared; cd $d
printf '{\n  http_port 8081\n  https_port 8443\n  admin off\n  skip_install_trust\n}\nimport %s/fadogen-bench/app/config/caddy/projects/*\n' $HOME > Caddyfile.bench
nohup ./caddy run --config Caddyfile.bench --adapter caddyfile >caddy.log 2>&1 </dev/null &
sleep 4
# A client that claims another address in either header the image reads
# reaches PHP with the address of the Proxy local's own client, as PHP-FPM
# gets it natively: the member trusts every peer but loopback and reads only
# the X-Forwarded-For the Proxy local rewrites, so its walk stops on the
# loopback address curl comes from. A request straight to the published port
# carries no forwarded address and gets the host as the pod's network
# presents it, logged for comparison.
port=$(grep -o '127.0.0.1:[0-9]*:8080' ~/.config/containers/systemd/fadogen-$name.pod | cut -d: -f2)
direct=$(curl -s -m 10 http://127.0.0.1:$port/bench/read | grep '^{' | jq -r .remote_addr 2>/dev/null)
read=$(curl -sk -m 10 --resolve $name.dev.localhost:8443:127.0.0.1 \
  -H 'CF-Connecting-IP: 203.0.113.7' -H 'X-Forwarded-For: 203.0.113.8' \
  https://$name.dev.localhost:8443/bench/read | grep '^{')
echo "${read:-no JSON answer}"
[ -n "$read" ] || tail -5 caddy.log
remote=$(jq -r .remote_addr <<<"$read" 2>/dev/null)
echo "REMOTE_ADDR through the proxy: $remote, straight to the pod: ${direct:-none}"
case $remote in
  127.0.0.1) ;;
  *) echo "REMOTE_ADDR through the proxy of $name" >>~/fadogen-bench/failed-tests ;;
esac
pkill -x caddy
