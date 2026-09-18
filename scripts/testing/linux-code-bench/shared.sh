#!/bin/bash
# Real shared services bound to the loopback of the host, on Fadogen's ports,
# then read from the PHP member of <name> through the gateway it was given.
set -u
name=$1; d=~/fadogen-bench/shared; mkdir -p $d; cd $d
[ -x mailpit ] || { curl -sL https://github.com/axllent/mailpit/releases/download/v1.31.1/mailpit-linux-arm64.tar.gz | tar xz mailpit; }
[ -x typesense-server ] || { curl -sL https://binaries.fadogen.app/typesense-30.2-linux-arm64.tar.gz | tar xz; }
[ -x caddy ] || { curl -sL https://github.com/caddyserver/caddy/releases/download/v2.11.4/caddy_2.11.4_linux_arm64.tar.gz | tar xz caddy; }
ls; ./mailpit version | head -1; ./caddy version
# The braces keep the background job to nohup alone: a backgrounded `a || b`
# list is a subshell that holds the SSH session open for as long as b runs.
pgrep -x mailpit >/dev/null || { nohup ./mailpit --listen 127.0.0.1:8025 --smtp 127.0.0.1:1025 >mailpit.log 2>&1 </dev/null & }
ts=$(find . -name 'typesense-server' -type f | head -1); mkdir -p tsdata
pgrep -f typesense-server >/dev/null || { nohup $ts --data-dir $d/tsdata --api-key bench --api-address 127.0.0.1 --api-port 8108 >typesense.log 2>&1 </dev/null & }
sleep 6; ss -ltnH | grep -E ':(8025|1025|8108) '
port=$(grep -o '127.0.0.1:[0-9]*:8080' ~/.config/containers/systemd/fadogen-$name.pod | cut -d: -f2)
echo "== env of the member"; curl -s -m 10 http://127.0.0.1:$port/bench/env | grep '^{'
echo "== typesense from the member"; podman exec fadogen-$name-php curl -s -m 5 http://169.254.1.3:8108/health; echo
echo "== mailpit ui from the member"; podman exec fadogen-$name-php curl -s -m 5 -o /dev/null -w '%{http_code}\n' http://169.254.1.3:8025/
echo "== mail through Laravel"; curl -s -m 15 http://127.0.0.1:$port/bench/mail | grep '^{' || echo 'no JSON answer'
sleep 1; curl -s http://127.0.0.1:8025/api/v1/messages | jq -c '{total, first: (.messages[0] | {Subject, To: .To[0].Address})}'
