#!/usr/bin/env python3
"""Prepare registry/ACME fixtures in an explicitly marked disposable Linux VM."""
import json
import os
from pathlib import Path
import subprocess
import sys


def run(*args):
    return subprocess.run(args, check=True, text=True, capture_output=True, timeout=600).stdout.strip()


def main():
    home = Path.home()
    if sys.platform != 'linux' or home != Path('/home/deploy') or os.getuid() == 0 or not Path('/etc/fadogen-qualification-vm').exists():
        raise RuntimeError('Requires the deploy user in a marked disposable qualification VM')
    if os.environ.get('FADOGEN_DISPOSABLE_DEPLOYMENT_TESTS') != '1' or (home / '.config/fadogen').exists():
        raise RuntimeError('Requires explicit opt-in and a fresh Fadogen configuration')
    os.environ['XDG_RUNTIME_DIR'] = '/run/user/' + str(os.getuid())
    fixture = home / 'qualification'
    fixture.mkdir(exist_ok=True)
    registry = home / '.config/containers/registries.conf'
    registry.write_text('[[registry]]\nprefix="ghcr.io/qualification"\nlocation="127.0.0.1:5000/qualification"\ninsecure=true\n')
    # The executor still uses its real registry pull; only this VM resolves the
    # qualification namespace to a private loopback fixture registry.
    source = 'docker.io/traefik/whoami:v1.11.0'
    run('podman', 'run', '-d', '--name', 'qualification-registry', '-p', '127.0.0.1:5000:5000',
        'docker.io/library/registry:2.8.3')
    run('curl', '--retry', '20', '--retry-connrefused', '--retry-delay', '1', '--fail',
        '--silent', '--show-error', 'http://127.0.0.1:5000/v2/')
    run('podman', 'pull', source)
    for letter in ['a', 'b']:
        run('podman', 'push', '--tls-verify=false', source, '127.0.0.1:5000/qualification/app:' + letter * 40)
    bad = fixture / 'unready.containerfile'
    bad.write_text('FROM ' + source + '\nCMD ["--port", "8081"]\n')
    run('podman', 'build', '-t', 'localhost/unready', '-f', str(bad), str(fixture))
    run('podman', 'push', '--tls-verify=false', 'localhost/unready', '127.0.0.1:5000/qualification/app:' + 'c' * 40)
    test = fixture / 'pebble-test'
    run('podman', 'create', '--name', 'qualification-pebble-files', 'ghcr.io/letsencrypt/pebble:2.10.1')
    run('podman', 'cp', 'qualification-pebble-files:/test', str(test))
    run('podman', 'rm', 'qualification-pebble-files')
    configuration = json.loads((test / 'config/pebble-config.json').read_text())
    configuration['pebble'].update({
        'listenAddress': '127.0.0.1:14000', 'managementListenAddress': '127.0.0.1:15000',
        'certificate': '/fixtures/pebble-test/certs/localhost/cert.pem',
        'privateKey': '/fixtures/pebble-test/certs/localhost/key.pem',
        'httpPort': 80, 'tlsPort': 443,
    })
    (fixture / 'pebble.json').write_text(json.dumps(configuration))
    run('podman', 'run', '-d', '--name', 'qualification-dns', '--network', 'host',
        'ghcr.io/letsencrypt/pebble-challtestsrv:2.10.1', '-defaultIPv4', '127.0.0.1', '-defaultIPv6', '',
        '-dnsserver', '127.0.0.1:8053', '-http01', '', '-https01', '', '-tlsalpn01', '', '-management', '127.0.0.1:8055')
    run('podman', 'run', '-d', '--name', 'qualification-ca', '--network', 'host',
        '-e', 'PEBBLE_VA_NOSLEEP=1', '-v', str(fixture) + ':/fixtures:ro',
        'ghcr.io/letsencrypt/pebble:2.10.1', '-config', '/fixtures/pebble.json', '-dnsserver', '127.0.0.1:8053')
    root = run('curl', '--retry', '20', '--retry-connrefused', '--retry-delay', '1', '--fail', '--silent', '--show-error',
        '--cacert', str(test / 'certs/pebble.minica.pem'), 'https://localhost:15000/roots/0')
    (fixture / 'root.pem').write_text(root + '\n')
    # DNS-01: the proxy's acmeproxy module presents its TXT record through this
    # shim to the challenge server Pebble queries, and certmagic finds the zone
    # through an authoritative server answering its SOA.
    bench = fixture / 'dns01-bench'
    run('podman', 'run', '-d', '--name', 'qualification-dns01-shim', '--network', 'host',
        '-v', str(bench / 'acmeproxy-shim.py') + ':/shim.py:ro', 'docker.io/library/python:3.13-alpine',
        'python', '-u', '/shim.py')
    run('podman', 'run', '-d', '--name', 'qualification-dns01-zone', '--network', 'host',
        '-v', str(bench) + ':/etc/coredns:ro', 'docker.io/coredns/coredns:1.14.7', '-conf', '/etc/coredns/Corefile')
    print('Registry images and real local ACME fixtures are ready')


if __name__ == '__main__':
    main()
