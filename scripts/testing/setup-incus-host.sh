#!/bin/bash
# Prepares a Debian or Ubuntu host for the disposable VMs of
# scripts/testing/disposable_vm.py: Incus with QEMU and KVM, a storage pool, and
# a NAT bridge the VMs reach the internet through. Written for the GitHub-hosted
# x64 runners, the only hosted runners that expose KVM, and run as root once per
# host.
#
# Usage: sudo setup-incus-host.sh <user who runs the benches>
#
# The user joins incus-admin, which only a new login applies: run the benches
# through `sg incus-admin -c '...'` in the session that called this script.
set -euo pipefail

user=$1
# The device keeps its permissions: incusd runs as root, and QEMU opens it
# before dropping to its unprivileged user.
if [ ! -e /dev/kvm ]; then
  echo '/dev/kvm is missing: the VMs need hardware virtualization' >&2
  exit 1
fi

case $(uname -m) in
  x86_64) firmware='qemu-system-x86 ovmf' ;;
  aarch64) firmware='qemu-system-arm qemu-efi-aarch64' ;;
  *) echo "unsupported architecture: $(uname -m)" >&2; exit 1 ;;
esac
export DEBIAN_FRONTEND=noninteractive
# apt prints what it fetches. A request that stops answering gives up after
# 30 seconds and is retried, while a slow one is left to finish under the
# step's bound. apt-get update and the download take their locks without
# waiting, so each attempt first waits for any other apt run to end, and
# DPkg::Lock::Timeout waits for dpkg's own lock. The loop retries the fetch
# alone, which resumes what an attempt left in the cache, and dpkg runs once,
# from that cache.
apt_options=(-q -o Acquire::Retries=3 -o Acquire::http::Timeout=30
  -o Acquire::https::Timeout=30 -o DPkg::Lock::Timeout=120)
wait_for_apt() {
  local waited=0
  while fuser /var/lib/apt/lists/lock /var/cache/apt/archives/lock /var/lib/dpkg/lock-frontend >/dev/null 2>&1; do
    if [ "$waited" -ge 300 ]; then
      echo 'another apt run held its locks for 5 minutes' >&2
      return 1
    fi
    sleep 5
    waited=$((waited + 5))
  done
}
packages="incus $firmware"
for attempt in 1 2 3; do
  if wait_for_apt && apt-get "${apt_options[@]}" update; then
    # The agent the guest runs is a package of its own where the distribution
    # splits it.
    if apt-cache show incus-agent >/dev/null 2>&1; then packages="incus $firmware incus-agent"; fi
    # shellcheck disable=SC2086
    if apt-get "${apt_options[@]}" install -y --download-only $packages; then break; fi
  fi
  if [ "$attempt" -eq 3 ]; then echo 'apt-get failed after 3 attempts' >&2; exit 1; fi
  echo "apt-get attempt $attempt failed, retrying" >&2
  sleep 5
done
# shellcheck disable=SC2086
apt-get "${apt_options[@]}" install -y $packages

# The runners mount a larger scratch disk on /mnt, which the VM disks go to.
pool_config='{}'
if mountpoint -q /mnt; then
  mkdir -p /mnt/incus-pool
  pool_config='{source: /mnt/incus-pool}'
fi
# The guests ask the DNS server of the bridge, which would forward to whatever
# /etc/resolv.conf names. Some hosted runners put a resolver of their own first
# there, which answers api.github.com with a loopback address that only the host
# serves, and a guest that follows it is refused at once. The bridge therefore
# forwards to the servers of the network alone.
dnsmasq=''
for server in $(cat /run/systemd/resolve/resolv.conf /etc/resolv.conf 2>/dev/null |
  awk '$1 == "nameserver" && $2 !~ /^(127\.|::1$)/ && !seen[$2]++ { print $2 }'); do
  dnsmasq="${dnsmasq:-no-resolv}\nserver=$server"
done
if [ -z "$dnsmasq" ]; then
  echo 'no DNS server of the network in resolv.conf: the guests use the one of the host' >&2
fi
# No IPv6 on the bridge: the runners route none, and a guest would try it first.
incus admin init --preseed <<EOF
networks:
- name: incusbr0
  type: bridge
  config:
    ipv4.address: auto
    ipv4.nat: "true"
    ipv6.address: none
    raw.dnsmasq: "$dnsmasq"
storage_pools:
- name: default
  driver: dir
  config: $pool_config
profiles:
- name: default
  devices:
    eth0:
      name: eth0
      network: incusbr0
      type: nic
    root:
      path: /
      pool: default
      type: disk
EOF

# Docker drops forwarded traffic it does not know, the bridge's included.
if iptables -n -L DOCKER-USER >/dev/null 2>&1; then
  iptables -I DOCKER-USER -i incusbr0 -j ACCEPT
  iptables -I DOCKER-USER -o incusbr0 -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT
fi

usermod -a -G incus-admin "$user"
df -h / /mnt
incus version
incus remote list --format csv | grep '^images,'
