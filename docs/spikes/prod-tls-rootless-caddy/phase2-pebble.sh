#!/usr/bin/env bash
# SPIKE #71 phase 2 — Pebble (CA ACME de test) + challtestsrv + shim acmeproxy + CoreDNS,
# tous sur le réseau spin, en deploy. Usage: phase2-pebble.sh <spike_dir>
set -euo pipefail
SPIKE="${1:?usage: phase2-pebble.sh <spike_dir>}"

mkdir -p /home/deploy/pebble/coredns
cd /home/deploy/pebble

# CA + cert du endpoint HTTPS de Pebble, SAN=pebble (nom sur le réseau podman)
if [[ ! -f pebble-ca.pem ]]; then
    openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
        -keyout pebble-ca-key.pem -out pebble-ca.pem -days 7 \
        -subj "/CN=spike-pebble-ca" 2>/dev/null
    openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
        -keyout pebble-key.pem -out pebble.csr -subj "/CN=pebble" 2>/dev/null
    openssl x509 -req -in pebble.csr -CA pebble-ca.pem -CAkey pebble-ca-key.pem \
        -CAcreateserial -out pebble-cert.pem -days 7 \
        -extfile <(printf "subjectAltName=DNS:pebble") 2>/dev/null
fi
cp "$SPIKE/pebble-config.json" pebble-config.json
cp "$SPIKE/shim.py" shim.py
cp "$SPIKE/coredns/Corefile" "$SPIKE/coredns/acme.test.db" coredns/
cp pebble-ca.pem /home/deploy/caddy/pebble-ca.pem

podman rm -f pebble challtestsrv dns-shim zonedns 2>/dev/null || true

# challtestsrv : le DNS que Pebble interroge, TXT posés par son API de management
podman run -d --name challtestsrv --network spin \
    ghcr.io/letsencrypt/pebble-challtestsrv:latest \
    -defaultIPv4 '' -defaultIPv6 ''
CTS_IP=$(podman inspect challtestsrv --format '{{ (index .NetworkSettings.Networks "spin").IPAddress }}')

# shim : protocole acmeproxy (/present, /cleanup) -> challtestsrv (/set-txt, /clear-txt)
podman run -d --name dns-shim --network spin \
    -v /home/deploy/pebble/shim.py:/shim.py:ro \
    docker.io/library/python:3-alpine python /shim.py

# CoreDNS autoritaire sur acme.test : le repérage de zone certmagic exige des SOA,
# que challtestsrv ne sert pas (NOTIMP). L'IP de ns doit suivre CTS_IP si elle change.
podman run -d --name zonedns --network spin \
    -v /home/deploy/pebble/coredns:/etc/coredns:ro \
    docker.io/coredns/coredns:latest -conf /etc/coredns/Corefile

podman run -d --name pebble --network spin \
    --add-host site.acme.test:host-gateway \
    -v /home/deploy/pebble/pebble-config.json:/pebble-config.json:ro \
    -v /home/deploy/pebble/pebble-cert.pem:/pebble-certs/pebble-cert.pem:ro \
    -v /home/deploy/pebble/pebble-key.pem:/pebble-certs/pebble-key.pem:ro \
    -e PEBBLE_VA_NOSLEEP=1 \
    ghcr.io/letsencrypt/pebble:latest \
    -config /pebble-config.json -dnsserver "$CTS_IP:8053"

sleep 2
podman ps --format '{{.Names}} {{.Status}}' | sort
