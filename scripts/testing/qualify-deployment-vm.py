#!/usr/bin/env python3
"""Qualify the deployment path in a new, disposable Debian 13 VM run by Incus."""
import argparse
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
import uuid

import disposable_vm

REPO = Path(__file__).resolve().parents[2]
# The bench-only DNS module the DNS-01 issuance scenario presents its TXT record with.
ACMEPROXY = 'd26f4e3437db40f4210a1d61ca30bbd1f70b1e20'
BOOTSTRAP = disposable_vm.PACKAGES + r'''
export DEBIAN_FRONTEND=noninteractive
# The image schedules unattended upgrades, which would hold the APT lock and change packages mid-run.
systemctl disable --now apt-daily.timer apt-daily-upgrade.timer
systemd-run --wait --quiet --property=After=apt-daily.service --property=After=apt-daily-upgrade.service true
apt_install podman uidmap slirp4netns dbus-user-session curl iproute2 acl python3-venv nftables git
useradd -m -s /bin/bash deploy
for user in deploy admin; do
    chmod 700 "/home/$user"
    install -d -m 700 -o "$user" -g "$user" "/home/$user/.ssh"
done
printf '%s\n' "$1" > /home/deploy/.ssh/authorized_keys
printf '%s\n' "$2" > /home/admin/.ssh/authorized_keys
for user in deploy admin; do
    chown "$user:$user" "/home/$user/.ssh/authorized_keys"
    chmod 600 "/home/$user/.ssh/authorized_keys"
done
install -d -m 700 -o deploy -g deploy /home/deploy/.config /home/deploy/.config/containers /home/deploy/.config/containers/systemd /home/deploy/qualification /home/deploy/qualification/containers
loginctl enable-linger deploy
# A provider that hands out a password has cloud-init turn password logins on, in a file sshd reads
# before the settings of sshd_config: the hardening must win over it.
printf 'PasswordAuthentication yes\n' > /etc/ssh/sshd_config.d/50-cloud-init.conf
touch /etc/fadogen-qualification-vm
'''


def run(*args, capture=False, timeout=1800, **kwargs):
    return subprocess.run(args, check=True, text=True, capture_output=capture,
                          timeout=timeout, **kwargs).stdout


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True, help='New directory for qualification logs')
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    # A VM stays on the host until deleted, so termination must still reach the cleanup below.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    name = 'fadogen-qualification-' + uuid.uuid4().hex[:12]
    # A name that was already taken belongs to another VM, never deleted here.
    if disposable_vm.exists(name):
        raise RuntimeError('A VM named ' + name + ' already exists')
    with tempfile.TemporaryDirectory(prefix='fadogen-qualification-') as temporary:
        keys = Path(temporary)

        def vm(user, *command, **kwargs):
            # The guest agent runs commands as admin, whose passwordless sudo reaches every account.
            return run(*disposable_vm.exec_argv(name, ['sudo', '-H', '-u', user, '--', 'bash', '-c',
                                                       'cd && exec "$@"', 'vm', *command]), **kwargs)

        def deploy(command, **kwargs):
            return vm('deploy', 'bash', '-ceu',
                      'export XDG_RUNTIME_DIR=/run/user/$(id -u); ' + command, **kwargs)

        try:
            print('Creating disposable Debian 13 VM: ' + name, flush=True)
            disposable_vm.create('debian', name, cpu=4, memory=6144, disk=24, log_path=output / 'vm-create.log')
            for key in ('deploy', 'admin', 'ci'):
                run('ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', str(keys / key))
            # The guest agent supplies the host identity before any SSH connection.
            with (output / 'bootstrap.log').open('w') as log:
                vm('root', 'bash', '-ceu', BOOTSTRAP, 'bootstrap',
                   (keys / 'deploy.pub').read_text().strip(), (keys / 'admin.pub').read_text().strip(),
                   stdout=log, stderr=subprocess.STDOUT)
            host = disposable_vm.ip(name)
            public_key = vm('root', 'cat', '/etc/ssh/ssh_host_ed25519_key.pub', capture=True).strip()
            known_hosts = keys / 'known_hosts'
            known_hosts.write_text(host + ' ' + public_key + '\n')
            options = ['-F', '/dev/null', '-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=yes',
                       '-o', 'UserKnownHostsFile=' + str(known_hosts), '-i', str(keys / 'deploy')]
            target = 'deploy@' + host
            # Native scp avoids streaming files through the guest agent.
            run('scp', *options, '-r', str(REPO / 'containers/caddy'), target + ':qualification/containers/')
            run('scp', *options, str(REPO / 'scripts/testing/prepare-deployment-vm.py'), target + ':qualification/')
            run('scp', *options, str(REPO / 'scripts/testing/websocket-probe.py'), target + ':qualification/')
            run('scp', *options, '-r', str(REPO / 'scripts/testing/dns01-bench'), target + ':qualification/')
            # The bench image adds the acmeproxy DNS module, which only the
            # DNS-01 issuance scenario names. The production modules are kept.
            containerfile = (REPO / 'containers/caddy/Containerfile').read_text()
            production = '    --with github.com/caddy-dns/hetzner/v2@8dd9e5b6f483e37d4fb64e06727637d67147d6ed\n'
            if production not in containerfile:
                raise RuntimeError('The Caddy Containerfile no longer ends its module list as the bench expects')
            bench = containerfile.replace(production, production.rstrip('\n') + ' \\\n'
                                          + '    --with github.com/caddy-dns/acmeproxy@' + ACMEPROXY + '\n')
            bench += 'RUN caddy list-modules | grep -Fx dns.providers.acmeproxy\n'
            (keys / 'Containerfile.bench').write_text(bench)
            run('scp', *options, str(keys / 'Containerfile.bench'), target + ':qualification/containers/caddy/')
            revision = run('git', 'rev-parse', 'HEAD', cwd=REPO, capture=True).strip()
            proxy_image = 'ghcr.io/qualification/fadogen-caddy:sha-' + revision
            print('Building the actual Caddy image and preparing registry/ACME fixtures', flush=True)
            arch = vm('deploy', 'uname', '-m', capture=True).strip()
            target_arch = {'aarch64': 'arm64', 'x86_64': 'amd64'}[arch]
            with (output / 'fixture.log').open('w') as log:
                deploy('podman build --build-arg BUILDPLATFORM=linux/' + target_arch
                       + ' --build-arg TARGETOS=linux --build-arg TARGETARCH=' + target_arch
                       + ' -t ' + proxy_image + ' -f qualification/containers/caddy/Containerfile.bench qualification/containers/caddy',
                       stdout=log, stderr=subprocess.STDOUT)
                deploy('FADOGEN_DISPOSABLE_DEPLOYMENT_TESTS=1 python3 qualification/prepare-deployment-vm.py',
                       stdout=log, stderr=subprocess.STDOUT)
            run('scp', *options, target + ':qualification/root.pem', str(keys / 'root.pem'))
            fixture = keys / 'fixture.json'
            fixture.write_text(json.dumps({
                'host': host, 'port': 22, 'hostPublicKey': public_key, 'proxyImage': proxy_image,
                'deployKey': str(keys / 'deploy'), 'adminKey': str(keys / 'admin'),
                'ciKey': str(keys / 'ci'), 'ciPublicKey': str(keys / 'ci.pub'),
                'rootCertificate': str(keys / 'root.pem'),
            }))
            fixture.chmod(0o600)
            print('Running real QUIC gossip and SSH/HTTPS qualification', flush=True)
            environment = dict(os.environ, FADOGEN_DISPOSABLE_DEPLOYMENT_TESTS='1',
                               FADOGEN_DEPLOYMENT_FIXTURE=str(fixture))
            for test, extra in [
                ('shared_site_creation_and_removal_converge_over_real_gossip', []),
                ('deployment_over_real_ssh_and_acme', ['--ignored']),
                ('site_secrets_over_real_ssh', ['--ignored']),
                ('dns01_issuance_over_real_ssh', ['--ignored']),
                ('dns01_token_over_real_ssh', ['--ignored']),
                # Last: it re-provisions the server twice, which the reboot check below then covers.
                ('reprovisioning_converges_over_real_ssh', ['--ignored']),
            ]:
                with (output / (test + '.log')).open('w') as log:
                    run('cargo', 'test', '--manifest-path', str(REPO / 'src-tauri/Cargo.toml'),
                        test, '--', *extra, '--nocapture', env=environment,
                        stdout=log, stderr=subprocess.STDOUT)
            # The server names the methods it still offers when it refuses a login that brings none.
            offered = subprocess.run(['ssh', *options, '-o', 'PreferredAuthentications=none', target, 'true'],
                                     text=True, capture_output=True, timeout=60).stderr
            if '(publickey)' not in offered:
                raise RuntimeError('The hardened server offers more than its keys: ' + offered)
            print('Rebooting the VM with the ACME authority stopped', flush=True)
            before, after = disposable_vm.power_cycle(name)
            if before == after:
                raise RuntimeError('VM restart did not change the boot identity')
            new_host = disposable_vm.ip(name)
            known_hosts.write_text(new_host + ' ' + public_key + '\n')
            deadline = time.monotonic() + 60
            while True:
                result = subprocess.run([
                    'curl', '--noproxy', '*', '--fail', '--silent', '--show-error', '--max-time', '5',
                    '--cacert', str(keys / 'root.pem'), '--resolve', 'retained.example.com:443:' + new_host,
                    'https://retained.example.com/',
                ], text=True, capture_output=True, timeout=10)
                if result.returncode == 0 and 'Hostname:' in result.stdout:
                    break
                if time.monotonic() >= deadline:
                    raise RuntimeError('HTTPS did not recover after reboot: ' + result.stderr)
                time.sleep(1)
            status = run('ssh', *options, 'deploy@' + new_host,
                         'export XDG_RUNTIME_DIR=/run/user/$(id -u); '
                         "test \"$(podman inspect qualification-ca --format '{{.State.Running}}')\" = false && "
                         "test \"$(podman inspect qualification-dns --format '{{.State.Running}}')\" = false && "
                         'systemctl --user is-active caddy.socket caddy.service', capture=True)
            (output / 'reboot.log').write_text('Boot identity changed; HTTPS verified with ACME and DNS stopped.\n' + status)
            print('PASS: SSH, HTTP-01, traffic, revocation, secrets, DNS-01 issuance and token, QUIC gossip and CA-offline reboot. Logs: ' + str(output))
        finally:
            print('Deleting disposable VM: ' + name, flush=True)
            disposable_vm.delete(name)


if __name__ == '__main__':
    main()
