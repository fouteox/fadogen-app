#!/bin/bash
# Runs inside the WSL machine of Podman (issue #148): Garage has no Windows
# binary, so it would be a pod member there. Its configuration travels by a
# volume, and the cluster is initialized by the commands the native
# initializer runs. Every line is a measure: nothing stops at a refusal.
set -u
image=docker.io/dxflrs/garage:v2.4.1
config=/etc/garage/garage.toml

echo "== configuration by volume"
podman volume create fadogen-bench148-garage-config
podman volume create fadogen-bench148-garage-meta
podman volume create fadogen-bench148-garage-data
secret=$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')
podman run --rm -i -v fadogen-bench148-garage-config:/etc/garage \
  docker.io/library/alpine:3.22 sh -c "cat >$config" <<TOML
metadata_dir = "/var/lib/garage/meta"
data_dir = "/var/lib/garage/data"
db_engine = "sqlite"
replication_factor = 1

rpc_secret = "$secret"
rpc_bind_addr = "[::]:3901"
rpc_public_addr = "127.0.0.1:3901"

[s3_api]
s3_region = "garage"
api_bind_addr = "[::]:3900"

[admin]
api_bind_addr = "[::]:3903"
TOML

echo "== server"
podman run -d --name fadogen-bench148-garage -p 127.0.0.1:13900:3900 \
  -v fadogen-bench148-garage-config:/etc/garage \
  -v fadogen-bench148-garage-meta:/var/lib/garage/meta \
  -v fadogen-bench148-garage-data:/var/lib/garage/data \
  "$image" /garage -c "$config" server

garage() {
  podman exec fadogen-bench148-garage /garage -c "$config" "$@"
}

for _ in $(seq 1 30); do
  garage status >/dev/null 2>&1 && break
  sleep 1
done
garage status

echo "== layout, key and bucket"
node=$(garage node id -q | cut -d@ -f1)
echo "node $node"
garage layout assign -z dc1 -c 1G "$node"
garage layout apply --version 1
garage key create fadogen-bench148
garage bucket create fadogen-bench148
garage bucket allow --read --write fadogen-bench148 --key fadogen-bench148

echo "== what a restart keeps"
podman restart fadogen-bench148-garage
for _ in $(seq 1 30); do
  garage status >/dev/null 2>&1 && break
  sleep 1
done
garage layout show
garage bucket list
podman logs --tail 20 fadogen-bench148-garage 2>&1
