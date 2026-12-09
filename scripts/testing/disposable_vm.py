#!/usr/bin/env python3
"""Disposable Linux VMs for the benches, run by Incus.

Every VM handed out keeps one contract: an `admin` account with passwordless
sudo, a running SSH server, commands run as admin through the Incus guest
agent before any SSH connection exists, on Fedora SELinux enforcing, as a
stock install runs it, and Podman retrying a failed image download for longer
than it does by default. A VM is always created under a new
name, never selected among existing ones, and its caller deletes it on the
way out.

The host needs Incus with KVM, which scripts/testing/setup-incus-host.sh
prepares on a GitHub-hosted x64 runner, as the VM benches workflow does.

As a command, for the benches written in shell:

    disposable_vm.py exists <name>
    disposable_vm.py create <distro> <name> --cpu N --memory MIB --disk GIB --log FILE
    disposable_vm.py exec [--input] <name> -- <command>...
    disposable_vm.py ip <name>
    disposable_vm.py reboot <name>
    disposable_vm.py delete <name>
"""
import argparse
import json
import os
import subprocess
import time

IMAGES = {
    'debian': 'images:debian/13/cloud',
    'fedora': 'images:fedora/45/cloud',
    'ubuntu': 'images:ubuntu/26.04/cloud',
    'ubuntu-desktop': 'images:ubuntu/26.04/desktop',
}

# Shell functions for the package installs a VM runs as root.
PACKAGES = r'''
# An archive can publish between the read of its index and the download, its
# pool then answering 404 for a build the index still names, issue #499: the
# whole pair is retried, the next index naming what the pool serves.
apt_install() {
    for attempt in 1 2 3; do
        if apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq "$@"; then
            return 0
        fi
        if [ "$attempt" -eq 3 ]; then return 1; fi
        echo "apt-get attempt $attempt failed, retrying" >&2
        sleep 30
    done
}
dnf_install() {
    for attempt in 1 2 3; do
        if dnf -y -q --refresh install "$@"; then return 0; fi
        if [ "$attempt" -eq 3 ]; then return 1; fi
        echo "dnf attempt $attempt failed, retrying" >&2
        sleep 30
    done
}
'''

# Run as root once the first boot is over: it brings any of the images to the contract.
CONTRACT = 'set -eu\n' + PACKAGES + r'''
if command -v apt-get >/dev/null; then
    missing=
    command -v sudo >/dev/null || missing="$missing sudo"
    [ -x /usr/sbin/sshd ] || missing="$missing openssh-server"
    if [ -n "$missing" ]; then
        # shellcheck disable=SC2086
        apt_install $missing
    fi
    ssh_unit=ssh
else
    if ! command -v sudo >/dev/null || [ ! -x /usr/sbin/sshd ]; then
        dnf_install sudo openssh-server
    fi
    ssh_unit=sshd
fi
id admin >/dev/null 2>&1 || useradd -m -s /bin/bash admin
printf 'admin ALL=(ALL) NOPASSWD: ALL\n' >/etc/sudoers.d/90-fadogen-admin
chmod 440 /etc/sudoers.d/90-fadogen-admin
# Docker Hub's CDN resets a download from the runners now and then, for longer
# than Podman's own three retries two seconds apart. Podman reads these for
# pull, run, create and build alike, so every pull made in the VM, the bench's
# and the app's, retries for more than a minute and a half.
mkdir -p /etc/containers/containers.conf.d
printf '[engine]\nretry = 10\nretry_delay = "10s"\n' >/etc/containers/containers.conf.d/50-fadogen-bench-retry.conf
# Ubuntu listens through ssh.socket, which an enabled ssh.service would fight for port 22.
if systemctl is-enabled ssh.socket >/dev/null 2>&1; then
    systemctl start ssh.socket
else
    systemctl enable --now "$ssh_unit"
fi
'''


# The Fedora image ships no SELinux policy. Installing one later turns SELinux on
# at the next boot, which then relabels the whole disk and reboots again: it is
# installed here, on a disk still small, and the relabel done before the VM is
# handed out. An unlabeled disk cannot boot enforcing, systemd itself having no
# label to start under, so the relabel boot runs permissive and enforcing comes
# with the boot after it. Prints whether the VM must reboot for it.
# The guest agent is copied into /run at every boot, where it would be labeled
# var_run_t and refused execution: it gets the label the agent's own installer
# gives it under SELinux, applied once the copy exists.
SELINUX = 'set -eu\n' + PACKAGES + r'''
if command -v dnf >/dev/null && [ ! -d /etc/selinux/targeted/policy ]; then
    dnf_install selinux-policy-targeted policycoreutils-python-utils
    semanage fcontext -a -t bin_t /run/incus_agent/incus-agent
    mkdir -p /etc/systemd/system/incus-agent.service.d
    printf '[Service]\nExecStartPre=/usr/sbin/restorecon /run/incus_agent/incus-agent\n' \
        >/etc/systemd/system/incus-agent.service.d/selinux.conf
    sed -i 's/^SELINUX=.*/SELINUX=permissive/' /etc/selinux/config
    touch /.autorelabel
    echo relabel
fi
'''


def run(*args, capture=False, timeout=1800, **kwargs):
    return subprocess.run(args, check=True, text=True, capture_output=capture,
                          timeout=timeout, **kwargs).stdout


def root_argv(vm, command):
    return ['incus', 'exec', vm, '-T', '-n', '--', *command]


_admin = {}


def exec_argv(vm, command, stdin=False):
    """The command line that runs a command as admin in the VM, through the guest agent."""
    if vm not in _admin:
        _admin[vm] = tuple(run(*root_argv(vm, ['id', flag, 'admin']), capture=True, timeout=60).strip()
                           for flag in ('-u', '-g'))
    uid, gid = _admin[vm]
    return ['incus', 'exec', vm, '-T', *([] if stdin else ['-n']), '--user', uid, '--group', gid,
            '--cwd', '/home/admin', '--env', 'HOME=/home/admin', '--env', 'USER=admin',
            '--env', 'LOGNAME=admin', '--', *command]


def create(distro, vm, cpu, memory, disk, log_path):
    """Creates and boots a VM of the distribution, then brings it to the contract."""
    with open(log_path, 'a') as log:
        def logged(argv, check=True, timeout=1200):
            log.write('$ ' + ' '.join(argv) + '\n')
            log.flush()
            subprocess.run(argv, check=check, stdin=subprocess.DEVNULL, stdout=log,
                           stderr=subprocess.STDOUT, timeout=timeout)

        logged(['incus', 'init', IMAGES[distro], vm, '--vm',
                '-c', 'limits.cpu=' + str(cpu), '-c', 'limits.memory=' + str(memory) + 'MiB',
                '-d', 'root,size=' + str(disk) + 'GiB'], timeout=1800)
        start(vm)
        # cloud-init owns the first boot of the cloud images, packages and accounts included.
        logged(root_argv(vm, ['sh', '-c', 'if command -v cloud-init >/dev/null; then cloud-init status --wait; fi']),
               check=False)
        logged(root_argv(vm, ['bash', '-c', CONTRACT]))
        if 'relabel' in run(*root_argv(vm, ['bash', '-c', SELINUX]), capture=True, timeout=1200).split():
            log.write('SELinux policy installed, rebooting to relabel\n')
            log.flush()
            reboot(vm)
            logged(root_argv(vm, ['sed', '-i', 's/^SELINUX=.*/SELINUX=enforcing/', '/etc/selinux/config']))
            log.write('Disk relabeled, rebooting enforcing\n')
            log.flush()
            reboot(vm)
        if distro == 'fedora':
            mode = run(*root_argv(vm, ['getenforce']), capture=True, timeout=60).strip()
            log.write('getenforce: ' + mode + '\n')
            log.flush()
            if mode != 'Enforcing':
                raise RuntimeError(vm + ' runs SELinux ' + mode + ', where the contract wants it enforcing')


def start(vm):
    run('incus', 'start', vm, timeout=300)
    deadline = time.monotonic() + 300
    while subprocess.run(root_argv(vm, ['true']), stdin=subprocess.DEVNULL,
                         capture_output=True, timeout=60).returncode:
        if time.monotonic() >= deadline:
            raise RuntimeError('The guest agent of ' + vm + ' did not answer after boot. Console:\n'
                               + console_tail(vm))
        time.sleep(2)
    settle(vm, time.monotonic() + 900)


def settle(vm, deadline):
    """Waits for the guest to finish booting and returns its boot identity.

    The guest agent answers before the system bus exists, and a boot can
    reboot on its own, as the SELinux relabel of Fedora does: the boot is over
    once systemd says so and the boot identity has not changed meanwhile. A
    degraded boot still counts as over, what failed being for the bench to read.
    """
    while True:
        try:
            current = boot_id(vm)
            subprocess.run(root_argv(vm, ['systemctl', 'is-system-running', '--wait']),
                           stdin=subprocess.DEVNULL, capture_output=True, timeout=600)
            if boot_id(vm) == current:
                return current
        except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
            pass
        if time.monotonic() >= deadline:
            raise RuntimeError(vm + ' did not finish booting. Console:\n' + console_tail(vm))
        time.sleep(2)


def state(vm):
    return json.loads(run('incus', 'query', '/1.0/instances/' + vm + '/state', capture=True, timeout=60))


def status(vm):
    # The instance record rather than its state: the state endpoint asks QEMU,
    # which stops answering while the VM shuts down.
    try:
        return json.loads(run('incus', 'query', '/1.0/instances/' + vm, capture=True, timeout=60)).get('status')
    except subprocess.CalledProcessError:
        return None


def ip(vm):
    deadline = time.monotonic() + 120
    while True:
        try:
            network = state(vm).get('network') or {}
        except subprocess.CalledProcessError:
            network = {}
        # Only the interfaces Incus attached have a host side, which leaves out any bridge the guest made.
        for interface in network.values():
            if interface.get('host_name'):
                for address in interface.get('addresses') or []:
                    if address.get('family') == 'inet' and address.get('scope') == 'global':
                        return address['address']
        if time.monotonic() >= deadline:
            raise RuntimeError(vm + ' has no IPv4 address')
        time.sleep(2)


def console_tail(vm, lines=60):
    """The end of the guest console, to say why a guest went silent."""
    result = subprocess.run(['incus', 'console', vm, '--show-log'], stdin=subprocess.DEVNULL,
                            capture_output=True, text=True, timeout=60)
    return '\n'.join((result.stdout + result.stderr).splitlines()[-lines:])


def boot_id(vm):
    return run(*root_argv(vm, ['cat', '/proc/sys/kernel/random/boot_id']), capture=True, timeout=60).strip()


def leave_behind(vm, command, seconds):
    # The guest agent dies with the guest, so the call is left behind rather than waited on.
    call = subprocess.Popen(root_argv(vm, command), stdin=subprocess.DEVNULL,
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        call.wait(timeout=seconds)
    except subprocess.TimeoutExpired:
        call.kill()
        call.wait()


def reboot(vm):
    """Reboots the guest from inside and returns its boot identity before and after."""
    before = boot_id(vm)
    leave_behind(vm, ['systemctl', 'reboot'], 10)
    deadline = time.monotonic() + 900
    while True:
        try:
            after = boot_id(vm)
        except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
            after = ''
        if after and after != before:
            return before, settle(vm, deadline)
        if time.monotonic() >= deadline:
            raise RuntimeError(vm + ' did not come back from its reboot. Console:\n' + console_tail(vm))
        time.sleep(2)


def power_cycle(vm):
    """Powers the guest off from inside, boots it again and returns its boot identity before and after."""
    before = boot_id(vm)
    # A poweroff inside the guest runs the whole systemd shutdown before the VM stops.
    leave_behind(vm, ['systemctl', 'poweroff'], 60)
    deadline = time.monotonic() + 180
    while status(vm) != 'Stopped':
        if time.monotonic() >= deadline:
            raise RuntimeError(vm + ' did not stop after its poweroff')
        time.sleep(2)
    start(vm)
    return before, boot_id(vm)


def exists(vm):
    return subprocess.run(['incus', 'query', '/1.0/instances/' + vm], stdin=subprocess.DEVNULL,
                          capture_output=True, timeout=60).returncode == 0


def delete(vm):
    """Deletes the VM, and raises if it is still there afterwards. A VM never created is no failure."""
    result = subprocess.run(['incus', 'delete', '--force', vm], stdin=subprocess.DEVNULL,
                            capture_output=True, text=True, timeout=300)
    if result.returncode and exists(vm):
        raise RuntimeError('Could not delete ' + vm + ': ' + result.stderr.strip())


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    verbs = parser.add_subparsers(dest='verb', required=True)
    creation = verbs.add_parser('create')
    creation.add_argument('distro', choices=sorted(IMAGES))
    creation.add_argument('name')
    creation.add_argument('--cpu', type=int, required=True)
    creation.add_argument('--memory', type=int, required=True, help='MiB')
    creation.add_argument('--disk', type=int, required=True, help='GiB')
    creation.add_argument('--log', required=True, help='File the creation steps write to')
    execution = verbs.add_parser('exec')
    execution.add_argument('--input', action='store_true', help='Pass standard input to the command')
    execution.add_argument('name')
    execution.add_argument('command', nargs=argparse.REMAINDER)
    for verb in ('exists', 'ip', 'reboot', 'delete'):
        verbs.add_parser(verb).add_argument('name')
    args = parser.parse_args()
    if args.verb == 'create':
        create(args.distro, args.name, args.cpu, args.memory, args.disk, args.log)
    elif args.verb == 'exec':
        command = args.command[1:] if args.command[:1] == ['--'] else args.command
        argv = exec_argv(args.name, command, stdin=args.input)
        os.execvp(argv[0], argv)
    elif args.verb == 'exists':
        raise SystemExit(0 if exists(args.name) else 1)
    elif args.verb == 'ip':
        print(ip(args.name))
    elif args.verb == 'reboot':
        before, after = reboot(args.name)
        print('boot_id before: ' + before)
        print('boot_id after:  ' + after)
    elif args.verb == 'delete':
        delete(args.name)


if __name__ == '__main__':
    main()
