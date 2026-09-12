#!/usr/bin/env python3
"""Qualify the deployment path in a newly created, disposable OrbStack VM."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
import uuid

REPO = Path(__file__).resolve().parents[2]
BOOTSTRAP = r'''
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq podman uidmap slirp4netns dbus-user-session curl iproute2 acl python3-venv sudo openssh-server nftables git
for user in deploy admin; do
    useradd -m -s /bin/bash "$user"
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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True, help='New directory for qualification logs')
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    name = 'fadogen-qualification-' + uuid.uuid4().hex[:12]
    created = False
    with tempfile.TemporaryDirectory(prefix='fadogen-qualification-') as temporary:
        keys = Path(temporary)

        def vm(user, *command, **kwargs):
            home = '/root' if user == 'root' else '/home/' + user
            return run('orbctl', 'run', '-m', name, '-u', user, '-w', home,
                       *command, **kwargs)

        def deploy(command, **kwargs):
            return vm('deploy', 'bash', '-ceu',
                      'export XDG_RUNTIME_DIR=/run/user/$(id -u); ' + command, **kwargs)

        try:
            print('Creating isolated Debian 13 VM: ' + name, flush=True)
            run('orb', 'create', '--isolated', '--isolate-network', '--cpus', '4',
                '--memory', '6G', '--disk', '24G', 'debian:13', name)
            created = True
            for key in ('deploy', 'admin', 'ci'):
                run('ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', str(keys / key))
            # OrbStack's control channel supplies the host identity before any SSH connection.
            with (output / 'bootstrap.log').open('w') as log:
                vm('root', 'bash', '-ceu', BOOTSTRAP, 'bootstrap',
                   (keys / 'deploy.pub').read_text().strip(), (keys / 'admin.pub').read_text().strip(),
                   stdout=log, stderr=subprocess.STDOUT)
            info = json.loads(run('orb', 'info', name, '-f', 'json', capture=True))
            host = info['ip4']
            public_key = vm('root', 'cat', '/etc/ssh/ssh_host_ed25519_key.pub', capture=True).strip()
            known_hosts = keys / 'known_hosts'
            known_hosts.write_text(host + ' ' + public_key + '\n')
            options = ['-F', '/dev/null', '-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=yes',
                       '-o', 'UserKnownHostsFile=' + str(known_hosts), '-i', str(keys / 'deploy')]
            target = 'deploy@' + host
            # Native scp avoids stdin/EOF differences in the VM control channel.
            run('scp', *options, '-r', str(REPO / 'containers/caddy'), target + ':qualification/containers/')
            run('scp', *options, str(REPO / 'scripts/testing/prepare-deployment-vm.py'), target + ':qualification/')
            revision = run('git', 'rev-parse', 'HEAD', cwd=REPO, capture=True).strip()
            proxy_image = 'ghcr.io/qualification/fadogen-caddy:sha-' + revision
            print('Building the actual Caddy image and preparing registry/ACME fixtures', flush=True)
            arch = vm('deploy', 'uname', '-m', capture=True).strip()
            target_arch = {'aarch64': 'arm64', 'x86_64': 'amd64'}[arch]
            with (output / 'fixture.log').open('w') as log:
                deploy('podman build --build-arg BUILDPLATFORM=linux/' + target_arch
                       + ' --build-arg TARGETOS=linux --build-arg TARGETARCH=' + target_arch
                       + ' -t ' + proxy_image + ' -f qualification/containers/caddy/Containerfile qualification/containers/caddy',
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
            ]:
                with (output / (test + '.log')).open('w') as log:
                    run('cargo', 'test', '--manifest-path', str(REPO / 'src-tauri/Cargo.toml'),
                        test, '--', *extra, '--nocapture', env=environment,
                        stdout=log, stderr=subprocess.STDOUT)
            before = deploy('cat /proc/sys/kernel/random/boot_id', capture=True).strip()
            print('Rebooting the VM with the ACME authority stopped', flush=True)
            run('orb', 'restart', name)
            after = deploy('cat /proc/sys/kernel/random/boot_id', capture=True).strip()
            if before == after:
                raise RuntimeError('VM restart did not change the boot identity')
            new_host = json.loads(run('orb', 'info', name, '-f', 'json', capture=True))['ip4']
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
            print('PASS: SSH, HTTP-01, traffic, revocation, secrets, QUIC gossip and CA-offline reboot. Logs: ' + str(output))
        finally:
            if created:
                print('Deleting disposable VM: ' + name, flush=True)
                run('orb', 'delete', '--force', name, timeout=120)


if __name__ == '__main__':
    main()
