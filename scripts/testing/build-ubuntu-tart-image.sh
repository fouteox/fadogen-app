#!/bin/bash
# Builds a local Ubuntu 26.04 LTS arm64 Tart VM from the official ISO, as the
# base image of the Container mode code bench (issue #194). Cirrus Labs
# publishes no Ubuntu 26.04 image.
#
# Usage: build-ubuntu-tart-image.sh <server|desktop> <VM name>
#
# The pinned ISO is downloaded once into a cache outside the repository and
# checked against both its pinned SHA-256 and the SHA256SUMS that
# cdimage.ubuntu.com publishes. A copy of it gets `autoinstall` on its live
# kernel command line, the one way the installer writes a disk without asking,
# and `noprompt`, so that casper powers off without waiting for the medium to
# be removed. The autoinstall itself rides on a NoCloud `cidata` seed attached
# as a second disk. The install creates `admin`, uid 1000, with passwordless
# sudo, openssh-server and the Tart guest agent, so that `tart exec` works as
# on the Cirrus Labs images. The VM is never one that already exists.
set -euo pipefail

variant=${1:-}
name=${2:-}
case $variant in
  server)
    iso=ubuntu-26.04.1-live-server-arm64.iso
    iso_sha256=af78753c94b924c85c4964c670692a853f7c80299a4064e317edad95462e3168
    ;;
  desktop)
    iso=ubuntu-26.04.1-desktop-arm64.iso
    iso_sha256=c54d196489d3c867975fb3bbb72ca52ec2e137456e305481f81096304e4d2517
    ;;
  *) echo "usage: $0 <server|desktop> <VM name>" >&2; exit 2 ;;
esac
[ -n "$name" ] || { echo "usage: $0 <server|desktop> <VM name>" >&2; exit 2; }
release_url=https://cdimage.ubuntu.com/ubuntu/releases/26.04/release
agent_version=0.15.0
agent_deb=tart-guest-agent_${agent_version}_linux_arm64.deb
agent_sha256=13e7f91eb327f7e8db126826dafa89269da808f3b5199390980742e2cbff1163
cache=${FADOGEN_BENCH_CACHE:-$HOME/Library/Caches/fadogen-bench}
install_timeout=${FADOGEN_IMAGE_INSTALL_TIMEOUT:-5400}

for tool in tart xorriso curl shasum openssl; do
  command -v "$tool" >/dev/null || { echo "missing tool: $tool (xorriso: brew install xorriso)" >&2; exit 2; }
done
if tart list --quiet | grep -qx "$name"; then
  echo "VM $name already exists: it is never replaced" >&2
  exit 1
fi

mkdir -p "$cache"
fetch() {
  # fetch <URL> <file> <SHA-256>: keeps a cached file only when its digest matches.
  if [ -f "$2" ] && echo "$3  $2" | shasum -a 256 -c --quiet - 2>/dev/null; then return; fi
  echo "Downloading $1"
  curl -fL --retry 4 -o "$2.part" "$1"
  echo "$3  $2.part" | shasum -a 256 -c --quiet -
  mv "$2.part" "$2"
}
fetch "$release_url/$iso" "$cache/$iso" "$iso_sha256"
# The pinned digest must also be the one Canonical publishes today.
curl -fsSL "$release_url/SHA256SUMS" | grep -qx "$iso_sha256 \*$iso" \
  || { echo "$iso: pinned SHA-256 not found in $release_url/SHA256SUMS" >&2; exit 1; }
fetch "https://github.com/cirruslabs/tart-guest-agent/releases/download/v$agent_version/$agent_deb" \
  "$cache/$agent_deb" "$agent_sha256"

work=$(mktemp -d "$cache/build-$name.XXXXXX")
created=0
cleanup() {
  status=$?
  if [ -n "${run_pid:-}" ]; then kill "$run_pid" 2>/dev/null || true; fi
  # A VM this script created and did not finish is not a base image.
  if [ "$status" != 0 ] && [ "$created" = 1 ]; then
    tart stop "$name" >/dev/null 2>&1 || true
    tart delete "$name" >/dev/null 2>&1 || true
    echo "Deleted the unfinished VM $name" >&2
  fi
  [ "$status" = 0 ] && rm -rf "$work"
  [ "$status" = 0 ] || echo "Build files kept in $work" >&2
}
trap cleanup EXIT
trap 'exit 1' INT TERM

# An APFS clone of the cached ISO, grown by one xorriso session that holds the
# new grub.cfg: a few megabytes on disk instead of a second ISO.
cp -c "$cache/$iso" "$work/install.iso"
xorriso -osirrox on -indev "$cache/$iso" -extract /boot/grub/grub.cfg "$work/grub.cfg" 2>/dev/null
chmod u+w "$work/grub.cfg"
sed -E -i '' \
  -e 's/^(set timeout=).*/\11/' \
  -e '/^[[:space:]]*linux[[:space:]]+\/casper\// s/ +---/ autoinstall noprompt ---/' \
  "$work/grub.cfg"
grep -q 'autoinstall noprompt ---' "$work/grub.cfg" || { echo "grub.cfg of $iso has no casper kernel line" >&2; exit 1; }
xorriso -dev "$work/install.iso" -boot_image any replay \
  -map "$work/grub.cfg" /boot/grub/grub.cfg -commit 2>"$work/xorriso.log" \
  || { cat "$work/xorriso.log" >&2; exit 1; }

# The NoCloud seed. The password hash is that of `admin`, as on the Cirrus Labs
# images, and the code bench locks it before any measure.
mkdir "$work/seed"
cp "$cache/$agent_deb" "$work/seed/tart-guest-agent.deb"
printf 'instance-id: %s\nlocal-hostname: %s\n' "$name" "$name" >"$work/seed/meta-data"
password=$(openssl passwd -6 -salt fadogenbench admin)
if [ "$variant" = desktop ]; then
  # The desktop keeps what it ships: NetworkManager, GDM and graphical.target,
  # which the first boot reads rather than sets.
  network_lines=""
else
  # The installer would bind the interface to the MAC address of this VM,
  # which a clone does not keep: every en* interface takes DHCP instead, under
  # its MAC address, the identifier the lease `tart ip` reads is filed under.
  # systemd-networkd would otherwise ask under its DUID, after the initramfs
  # took a first lease under the MAC: two addresses, and `tart ip` names the
  # one nothing answers on.
  network_lines="  network:
    version: 2
    ethernets:
      all-en:
        match:
          name: en*
        dhcp4: true
        dhcp-identifier: mac"
fi
cat >"$work/seed/user-data" <<USERDATA
#cloud-config
autoinstall:
  version: 1
  locale: en_US.UTF-8
  keyboard:
    layout: us
  timezone: Etc/UTC
  # Subiquity refuses admin in the identity section, a name it reserves: the
  # user is made by the late commands instead, and the user-data that
  # replaces the identity keeps cloud-init from adding its default user.
  user-data:
    hostname: $name
    users: []
  ssh:
    install-server: true
    allow-pw: false
  storage:
    layout:
      name: direct
$network_lines
  late-commands:
    - |
      curtin in-target -- sh -c 'groups=\$(for g in adm cdrom sudo dip plugdev users lpadmin; do getent group \$g >/dev/null && printf %s, \$g; done); useradd -m -u 1000 -U -s /bin/bash -c admin -G "\${groups%,}" -p "\$1" admin' sh '$password'
    - echo 'admin ALL=(ALL) NOPASSWD:ALL' > /target/etc/sudoers.d/admin && chmod 440 /target/etc/sudoers.d/admin
    - mkdir -p /run/fadogen-seed && mount -o ro LABEL=cidata /run/fadogen-seed && cp /run/fadogen-seed/tart-guest-agent.deb /target/tmp/ && umount /run/fadogen-seed
    # systemctl ignores daemon-reload and start inside a chroot, so the
    # package's postinst only enables the unit.
    - curtin in-target -- dpkg -i /tmp/tart-guest-agent.deb
    - curtin in-target -- systemctl enable ssh.service tart-guest-agent.service
    - test "\$(curtin in-target -- id -u admin)" = 1000
    - echo $name > /target/etc/hostname
  shutdown: poweroff
USERDATA
xorriso -as mkisofs -quiet -V cidata -J -r -o "$work/seed.iso" "$work/seed"

echo "Creating $name from $iso"
tart create --linux --disk-size 40 "$name"
created=1
tart set "$name" --cpu 4 --memory 12288
# The installer powers the VM off when it is done, which ends `tart run`.
started=$(date +%s)
# No serial console: with one, `tart run` was still running twenty minutes
# into an install that powers the VM off after four without it.
tart run --no-graphics "$name" --disk "$work/install.iso:ro" --disk "$work/seed.iso:ro" \
  >"$work/tart-install.log" 2>&1 &
run_pid=$!
while kill -0 "$run_pid" 2>/dev/null; do
  if [ $(( $(date +%s) - started )) -gt "$install_timeout" ]; then
    echo "install still running after ${install_timeout}s, see $work" >&2
    exit 1
  fi
  sleep 15
done
run_pid=
echo "Installed in $(( $(date +%s) - started ))s"

# First boot from the disk alone: the guest agent must answer.
tart run --no-graphics "$name" >"$work/tart-first-boot.log" 2>&1 &
run_pid=$!
for _ in $(seq 1 120); do tart exec "$name" true 2>/dev/null && break; sleep 5; done
tart exec "$name" true
tart exec -i "$name" sudo bash -s -- "$variant" "$iso" "$iso_sha256" <<'FINISH'
set -eu
variant=$1
id admin
if id ubuntu 2>/dev/null; then echo "cloud-init added its default user" >&2; exit 1; fi
systemctl is-enabled ssh.service tart-guest-agent.service
if command -v cloud-init >/dev/null; then cloud-init status --wait >/dev/null || true; fi
if [ "$variant" = desktop ]; then
  systemctl get-default
  systemctl is-enabled NetworkManager.service
  # GDM is enabled through this alias, its own unit reading `disabled`.
  readlink /etc/systemd/system/display-manager.service
fi
printf 'variant=%s\niso=%s\niso_sha256=%s\nbuilt=%s\n' "$variant" "$2" "$3" "$(date -u +%FT%TZ)" >/etc/fadogen-base-image
apt-get clean
# Every clone draws its own machine ID at its first boot, as on the Cirrus
# Labs images.
truncate -s 0 /etc/machine-id
rm -f /var/lib/dbus/machine-id
FINISH
tart exec "$name" sudo systemctl poweroff >/dev/null 2>&1 &
for _ in $(seq 1 60); do kill -0 "$run_pid" 2>/dev/null || break; sleep 2; done
tart stop "$name" >/dev/null 2>&1 || true
run_pid=
du -sh "$HOME/.tart/vms/$name" | sed 's/^/Size on disk: /'
echo "Base image ready: $name"
