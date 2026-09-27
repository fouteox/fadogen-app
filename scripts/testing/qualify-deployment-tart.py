#!/usr/bin/env python3
"""Qualify the deployment path in a newly cloned, disposable Tart VM."""
import argparse
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile
import time
import uuid

REPO = Path(__file__).resolve().parents[2]
IMAGE = 'ghcr.io/cirruslabs/debian:trixie'
# The bench-only DNS module the DNS-01 issuance scenario presents its TXT record with.
ACMEPROXY = 'd26f4e3437db40f4210a1d61ca30bbd1f70b1e20'
BOOTSTRAP = r'''
export DEBIAN_FRONTEND=noninteractive
# vmnet's DNS forwarder can fail names such as ghcr.io, so the VM queries the Mac's resolvers directly.
systemctl disable --now systemd-resolved
rm /etc/resolv.conf
printf '%s' "$3" > /etc/resolv.conf
# The image schedules unattended upgrades, which would hold the APT lock and change packages mid-run.
systemctl disable --now apt-daily.timer apt-daily-upgrade.timer
systemd-run --wait --quiet --property=After=apt-daily.service --property=After=apt-daily-upgrade.service true
# The image gives admin a well-known password.
usermod -p '*' admin
apt-get update -qq
apt-get install -y -qq podman uidmap slirp4netns dbus-user-session curl iproute2 acl python3-venv sudo openssh-server nftables git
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
printf 'admin ALL=(ALL) NOPASSWD: ALL\n' > /etc/sudoers.d/fadogen-qualification
chmod 440 /etc/sudoers.d/fadogen-qualification
install -d -m 700 -o deploy -g deploy /home/deploy/.config /home/deploy/.config/containers /home/deploy/.config/containers/systemd /home/deploy/qualification /home/deploy/qualification/containers
loginctl enable-linger deploy
systemctl enable --now ssh
touch /etc/fadogen-qualification-vm
'''


def run(*args, capture=False, timeout=1800, **kwargs):
    return subprocess.run(args, check=True, text=True, capture_output=capture,
                          timeout=timeout, **kwargs).stdout


def host_resolv_conf():
    # The Mac's default resolvers, IPv4 first, without the link-local and loopback ones the VM cannot reach.
    default = re.search(r'^resolver #1\n(.*?)(?:\n\n|\Z)', run('scutil', '--dns', capture=True), re.M | re.S)
    servers = [line.split(':', 1)[1].strip() for line in default.group(1).splitlines()
               if line.lstrip().startswith('nameserver[')] if default else []
    servers = sorted((server for server in servers if not server.startswith(('fe80:', '127.', '::1'))),
                     key=lambda server: ':' in server)
    if not servers:
        raise RuntimeError('The Mac has no default DNS resolver the VM can reach')
    return ''.join('nameserver ' + server + '\n' for server in servers)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True, help='New directory for qualification logs')
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    # A Tart VM stays on disk until deleted, so termination must still reach the cleanup below.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    resolv_conf = host_resolv_conf()
    name = 'fadogen-qualification-' + uuid.uuid4().hex[:12]
    created = False
    machine = None
    with tempfile.TemporaryDirectory(prefix='fadogen-qualification-') as temporary, \
            (output / 'tart-run.log').open('w') as console:
        keys = Path(temporary)

        def vm(user, *command, **kwargs):
            # The image's guest agent runs as admin, whose passwordless sudo reaches every account.
            return run('tart', 'exec', name, 'sudo', '-H', '-u', user, '--',
                       'bash', '-c', 'cd && exec "$@"', 'vm', *command, **kwargs)

        def deploy(command, **kwargs):
            return vm('deploy', 'bash', '-ceu',
                      'export XDG_RUNTIME_DIR=/run/user/$(id -u); ' + command, **kwargs)

        def boot():
            nonlocal machine
            machine = subprocess.Popen(['tart', 'run', '--no-graphics', name], stdin=subprocess.DEVNULL,
                                       stdout=console, stderr=subprocess.STDOUT)
            deadline = time.monotonic() + 180
            while subprocess.run(['tart', 'exec', name, 'true'], capture_output=True, timeout=30).returncode:
                if machine.poll() is not None or time.monotonic() >= deadline:
                    raise RuntimeError('The guest agent did not answer after boot')
                time.sleep(1)

        try:
            print('Cloning disposable Debian 13 VM: ' + name, flush=True)
            run('tart', 'clone', IMAGE, name)
            created = True
            run('tart', 'set', name, '--cpu', '4', '--memory', '6144', '--disk-size', '24')
            boot()
            for key in ('deploy', 'admin', 'ci'):
                run('ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', str(keys / key))
            # Tart's guest agent supplies the host identity before any SSH connection.
            with (output / 'bootstrap.log').open('w') as log:
                vm('root', 'bash', '-ceu', BOOTSTRAP, 'bootstrap',
                   (keys / 'deploy.pub').read_text().strip(), (keys / 'admin.pub').read_text().strip(), resolv_conf,
                   stdout=log, stderr=subprocess.STDOUT)
            host = run('tart', 'ip', '--wait', '120', name, capture=True).strip()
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
            before = deploy('cat /proc/sys/kernel/random/boot_id', capture=True).strip()
            print('Rebooting the VM with the ACME authority stopped', flush=True)
            # A poweroff inside the guest runs the whole systemd shutdown before Tart's VM exits.
            subprocess.run(['tart', 'exec', name, 'sudo', 'systemctl', 'poweroff'], capture_output=True, timeout=60)
            machine.wait(timeout=120)
            boot()
            after = deploy('cat /proc/sys/kernel/random/boot_id', capture=True).strip()
            if before == after:
                raise RuntimeError('VM restart did not change the boot identity')
            new_host = run('tart', 'ip', '--wait', '120', name, capture=True).strip()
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
            if machine is not None and machine.poll() is None:
                subprocess.run(['tart', 'stop', name], timeout=180)
                machine.wait(timeout=60)
            if created:
                print('Deleting disposable VM: ' + name, flush=True)
                run('tart', 'delete', name, timeout=120)


if __name__ == '__main__':
    main()
