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
if [ ! -e /dev/kvm ]; then
  echo '/dev/kvm is missing: the VMs need hardware virtualization' >&2
  exit 1
fi
# The runner images leave /dev/kvm to root alone.
echo 'KERNEL=="kvm", GROUP="kvm", MODE="0666", OPTIONS+="static_node=kvm"' >/etc/udev/rules.d/99-fadogen-kvm.rules
udevadm control --reload-rules
udevadm trigger --name-match=kvm

case $(uname -m) in
  x86_64) firmware='qemu-system-x86 ovmf' ;;
  aarch64) firmware='qemu-system-arm qemu-efi-aarch64' ;;
  *) echo "unsupported architecture: $(uname -m)" >&2; exit 1 ;;
esac
export DEBIAN_FRONTEND=noninteractive
for attempt in 1 2 3; do
  # shellcheck disable=SC2086
  if apt-get update -qq && apt-get install -y -qq incus $firmware; then break; fi
  if [ "$attempt" -eq 3 ]; then echo 'apt-get failed after 3 attempts' >&2; exit 1; fi
  sleep 10
done
# The agent the guest runs is a package of its own where the distribution splits it.
if apt-cache show incus-agent >/dev/null 2>&1; then apt-get install -y -qq incus-agent; fi

# The runners mount a larger scratch disk on /mnt, which the VM disks go to.
pool_config='{}'
if mountpoint -q /mnt; then
  mkdir -p /mnt/incus-pool
  pool_config='{source: /mnt/incus-pool}'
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
