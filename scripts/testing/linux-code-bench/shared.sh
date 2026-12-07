#!/bin/bash
# Real shared services bound to the loopback of the host, on Fadogen's ports,
# then read from the PHP member of <name> through the gateway it was given.
set -u
name=$1; d=~/fadogen-bench/shared; mkdir -p $d; cd $d
# Mailpit and Caddy name the architectures as Go does, binaries.fadogen.app as uname does.
case $(uname -m) in
  x86_64) go_arch=amd64; arch=x86_64 ;;
  aarch64) go_arch=arm64; arch=arm64 ;;
  *) echo "unsupported architecture: $(uname -m)"; exit 1 ;;
esac
[ -x mailpit ] || { curl -sL https://github.com/axllent/mailpit/releases/download/v1.31.1/mailpit-linux-$go_arch.tar.gz | tar xz mailpit; }
# Typesense comes from the metadata the app itself reads to install it, so the
# bench follows whatever version binaries.fadogen.app serves, checksum included.
bin=https://binaries.fadogen.app; ts_meta=$(curl -fsSL $bin/metadata-typesense-linux-$arch.json) || { echo 'typesense metadata unreachable'; exit 1; }
ts_ver=$(jq -r .latest <<<"$ts_meta"); ts_file=$(jq -r .filename <<<"$ts_meta"); ts_sum=$(jq -r .sha256 <<<"$ts_meta")
[ -d typesense-$ts_ver ] || {
  curl -fsSL -o "$ts_file" "$bin/$ts_file" && echo "$ts_sum  $ts_file" | sha256sum -c --quiet - \
    && rm -rf typesense.part && mkdir typesense.part && tar xzf "$ts_file" -C typesense.part && rm "$ts_file" && mv typesense.part typesense-$ts_ver
} || { echo "typesense $ts_ver download failed"; exit 1; }
[ -x caddy ] || { curl -sL https://github.com/caddyserver/caddy/releases/download/v2.11.4/caddy_2.11.4_linux_$go_arch.tar.gz | tar xz caddy; }
ls; ./mailpit version | head -1; ./caddy version
# The braces keep the background job to nohup alone: a backgrounded `a || b`
# list is a subshell that holds the SSH session open for as long as b runs.
pgrep -x mailpit >/dev/null || { nohup ./mailpit --listen 127.0.0.1:8025 --smtp 127.0.0.1:1025 >mailpit.log 2>&1 </dev/null & }
ts=$(find typesense-$ts_ver -name 'typesense-server' -type f | head -1); mkdir -p tsdata; echo "typesense $ts_ver"
pgrep -f typesense-server >/dev/null || { nohup $ts --data-dir $d/tsdata --api-key bench --api-address 127.0.0.1 --api-port 8108 >typesense.log 2>&1 </dev/null & }
sleep 6; ss -ltnH | grep -E ':(8025|1025|8108) '
port=$(grep -o '127.0.0.1:[0-9]*:8080' ~/.config/containers/systemd/fadogen-$name.pod | cut -d: -f2)
echo "== env of the member"; curl -s -m 10 http://127.0.0.1:$port/bench/env | grep '^{'
echo "== typesense from the member"; ts_health=$(podman exec fadogen-$name-php curl -s -m 5 http://169.254.1.3:8108/health); echo "$ts_health"
echo "== mailpit ui from the member"; podman exec fadogen-$name-php curl -s -m 5 -o /dev/null -w '%{http_code}\n' http://169.254.1.3:8025/
echo "== mail through Laravel"; curl -s -m 15 http://127.0.0.1:$port/bench/mail | grep '^{' || echo 'no JSON answer'
sleep 1; curl -s http://127.0.0.1:8025/api/v1/messages | jq -c '{total, first: (.messages[0] | {Subject, To: .To[0].Address})}'
# The step fails, and the bench with it, when Typesense never answered the member.
grep -q '"ok":true' <<<"$ts_health" || { echo 'typesense did not answer the member'; exit 1; }
