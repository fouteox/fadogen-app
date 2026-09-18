#!/bin/bash
# The project file the app wrote, served by the pinned Caddy on high ports.
set -u
name=$1; d=~/fadogen-bench/shared; cd $d
printf '{\n  http_port 8081\n  https_port 8443\n  admin off\n  skip_install_trust\n}\nimport %s/fadogen-bench/app/config/caddy/projects/*\n' $HOME > Caddyfile.bench
nohup ./caddy run --config Caddyfile.bench --adapter caddyfile >caddy.log 2>&1 </dev/null &
sleep 4
curl -sk -m 10 --resolve $name.dev.localhost:8443:127.0.0.1 https://$name.dev.localhost:8443/bench/read | grep '^{' || { echo 'no JSON answer'; tail -5 caddy.log; }
pkill -x caddy
