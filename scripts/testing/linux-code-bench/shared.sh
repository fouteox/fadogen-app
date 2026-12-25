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
# Caddy and Mailpit at the versions the app bundles, checked against the
# digests scripts/setup-binaries.ts trusts: the sha512 checksums file of the
# Caddy release, the sha256 digests GitHub publishes for the Mailpit assets,
# which bench-linux-code.sh reads on the host into ~/mailpit-checksums.txt.
versions=~/fadogen/bundled-versions.json
if ! caddy_ver=$(jq -er .caddy "$versions") || ! mailpit_ver=$(jq -er .mailpit "$versions"); then
  echo "no Caddy or Mailpit version in $versions"; exit 1
fi
# A download fails on an HTTP error and retries a transfer that drops.
fetch() { curl -fsSL --retry 5 --retry-all-errors --retry-delay 5 --connect-timeout 30 "$@"; }
# install_binary <name> <archive URL> <sha256|sha512> <digest>: the archive is
# checked, then extracted aside, and the binary takes its place only whole, so
# a failed run never leaves an executable the next one takes for done.
install_binary() {
  local name=$1 url=$2 algorithm=$3 digest=$4 part
  part=$(mktemp -d "$d/$name.XXXXXX")
  if fetch -o "$part/archive.tar.gz" "$url" \
    && echo "$digest  $part/archive.tar.gz" | "${algorithm}sum" -c --quiet - \
    && tar xzf "$part/archive.tar.gz" -C "$part" "$name" \
    && mv "$part/$name" "$d/$name"; then
    rm -rf "$part"
  else
    rm -rf "$part"
    echo "$name: download or check of $url failed"
    exit 1
  fi
}
mailpit_asset=mailpit-linux-$go_arch.tar.gz
[ -x mailpit ] || {
  mailpit_digest=$(awk -v asset="$mailpit_asset" '$2 == asset { print $1 }' ~/mailpit-checksums.txt)
  [ -n "$mailpit_digest" ] || { echo "mailpit $mailpit_ver: no published digest for $mailpit_asset"; exit 1; }
  install_binary mailpit "https://github.com/axllent/mailpit/releases/download/$mailpit_ver/$mailpit_asset" sha256 "$mailpit_digest"
}
# Typesense comes from the metadata the app itself reads to install it, so the
# bench follows whatever version binaries.fadogen.app serves, checksum included.
bin=https://binaries.fadogen.app; ts_meta=$(curl -fsSL $bin/signed/metadata-typesense-linux-$arch.json | jq -e '.signed | fromjson | .catalogue') || { echo 'typesense metadata unreachable'; exit 1; }
ts_ver=$(jq -r .latest <<<"$ts_meta"); ts_file=$(jq -r .filename <<<"$ts_meta"); ts_sum=$(jq -r .sha256 <<<"$ts_meta")
[ -d typesense-$ts_ver ] || {
  curl -fsSL -o "$ts_file" "$bin/$ts_file" && echo "$ts_sum  $ts_file" | sha256sum -c --quiet - \
    && rm -rf typesense.part && mkdir typesense.part && tar xzf "$ts_file" -C typesense.part && rm "$ts_file" && mv typesense.part typesense-$ts_ver
} || { echo "typesense $ts_ver download failed"; exit 1; }
caddy_asset=caddy_${caddy_ver}_linux_$go_arch.tar.gz
[ -x caddy ] || {
  caddy_release=https://github.com/caddyserver/caddy/releases/download/v$caddy_ver
  caddy_digest=$(fetch "$caddy_release/caddy_${caddy_ver}_checksums.txt" | awk -v asset="$caddy_asset" '$2 == asset { print $1 }')
  [ -n "$caddy_digest" ] || { echo "caddy $caddy_ver: no published digest for $caddy_asset"; exit 1; }
  install_binary caddy "$caddy_release/$caddy_asset" sha512 "$caddy_digest"
}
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
