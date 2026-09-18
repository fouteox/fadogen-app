#!/bin/bash
# Runs artisan of <name> against the NATIVE services, from a throwaway
# container that reaches the host loopback through the pasta gateway.
set -eu
name=$1; shift
P=$HOME/Sites/$name
podman run --rm --user 0:0 --network pasta:--map-host-loopback,169.254.1.3 \
  -e DB_HOST=169.254.1.3 -e REDIS_HOST=169.254.1.3 -e MAIL_HOST=169.254.1.3 \
  --security-opt label=disable -v $P:$P -w $P docker.io/serversideup/php:8.4.23-frankenphp-v4.5.1 php artisan "$@" 2>&1 | grep -v 'NOTICE (generate-ssl)'
