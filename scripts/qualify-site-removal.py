#!/usr/bin/env python3
"""Exercise site removal on a fresh, disposable rootless Linux user."""
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import threading
import time
import urllib.request


def run(*args, **kwargs):
    return subprocess.run(args, check=True, capture_output=True, text=True, timeout=300, **kwargs).stdout


def main():
    if sys.platform != 'linux' or os.getuid() == 0 or os.environ.get('FADOGEN_DISPOSABLE_DEPLOYMENT_TESTS') != '1':
        raise RuntimeError('Requires an explicitly opted-in disposable rootless Linux user')
    repo = Path(__file__).resolve().parents[1]
    home = Path.home()
    root = home / '.config/fadogen'
    units = home / '.config/containers/systemd'
    if root.exists() or units.exists():
        raise RuntimeError('Requires a fresh home without Fadogen state or Quadlet Units')
    shared = json.loads(Path(os.environ['FADOGEN_SHARED_SITE_FIXTURE']).read_text()) if os.environ.get('FADOGEN_SHARED_SITE_FIXTURE') else None
    removed_id = shared['id'] if shared else 'removed'
    runtime_path = repo / 'src-tauri/src/domain/servers/deployment/runtime.py'
    spec = importlib.util.spec_from_file_location('runtime', runtime_path)
    runtime = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(runtime)

    class LocalImages(runtime.Deployment):
        def run(self, *args, **kwargs):
            if args[:2] == ('podman', 'pull'):
                return super().run('podman', 'image', 'exists', args[2])
            return super().run(*args, **kwargs)

    for directory in [root / 'sites', root / 'caddy/sites', units, home / '.local/bin']:
        directory.mkdir(parents=True, exist_ok=True)
    renderer = home / '.local/bin/fadogen-caddy-render'
    shutil.copyfile(repo / 'src-tauri/ansible/roles/production_proxy/files/fadogen-caddy-render', renderer)
    renderer.chmod(0o700)
    base = {
        'admin': {'listen': f'unix/{root}/caddy/admin.sock|0600', 'config': {'persist': False}},
        'apps': {'http': {'servers': {
            'http': {'listen': ['127.0.0.1:18000'], 'routes': [], 'automatic_https': {'disable': True}},
            'https': {'listen': ['127.0.0.1:18443'], 'routes': [], 'automatic_https': {'disable': True}}
        }}}
    }
    runtime.atomic_write(root / 'caddy/base.json', json.dumps(base))
    run(str(renderer), '--write')
    for image in ['docker.io/library/caddy:2.11.4', 'docker.io/traefik/whoami:v1.11.0']:
        run('podman', 'pull', image)
    run('podman', 'run', '-d', '--name', 'qualification-proxy', '--network', 'host',
        '-v', f'{root}/caddy:{root}/caddy', 'docker.io/library/caddy:2.11.4',
        'caddy', 'run', '--config', f'{root}/caddy/caddy.json')
    stop = threading.Event()
    traffic_started = threading.Event()
    worker = None
    results = {'requests': 0, 'failures': 0}
    try:
        for _ in range(100):
            if (root / 'caddy/admin.sock').exists():
                break
            time.sleep(.1)
        deployments = []
        images = ['ghcr.io/qualification/app:' + letter * 40 for letter in ['a', 'b']]
        for image in images:
            run('podman', 'tag', 'docker.io/traefik/whoami:v1.11.0', image)
        for site_id, first_port in [(removed_id, 18080), ('retained', 19080)]:
            site = {'id': site_id, 'domain': site_id + '.example.com', 'repository': 'ghcr.io/qualification/app',
                    'ports': {'blue': first_port, 'green': first_port + 1}, 'healthPath': '/', 'units': {}}
            for color, port in site['ports'].items():
                site['units'][color] = (
                    f'[Container]\nImage=FADOGEN_IMAGE_REFERENCE\nContainerName=fadogen-{site_id}-{color}\n'
                    f'PublishPort=127.0.0.1:{port}:80\n\n[Service]\nRestart=always\n'
                    'TimeoutStartSec=300\nTimeoutStopSec=90\n'
                )
            if shared and site_id == removed_id:
                site = shared
            runtime.atomic_write(root / 'sites' / (site_id + '.json'), json.dumps(site))
            deployment = LocalImages(home, site)
            deployment.deploy(images[0])
            deployments.append(deployment)
        removed, retained = deployments
        removed.deploy(images[1])
        keys = home / '.ssh/authorized_keys'
        original_keys = keys.read_text() if keys.exists() else ''
        unrelated_key = 'ssh-ed25519 AAAATEST fixture fadogen-site:removed\n'
        managed_key = f'restrict,command="/usr/bin/flock -w 300 /home/deploy/.config/fadogen/deployment.lock python3 /home/deploy/.local/bin/fadogen-site-deploy --locked {removed_id}" ssh-ed25519 AAAAREMOVED fadogen-site:{removed_id}\n'
        preserved_keys = original_keys + ('\n' if original_keys and not original_keys.endswith('\n') else '') + unrelated_key
        runtime.atomic_write(keys, preserved_keys + managed_key)

        def traffic():
            opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
            while not stop.is_set():
                try:
                    request = urllib.request.Request('http://127.0.0.1:18443/', headers={'Host': retained.site['domain']})
                    with opener.open(request, timeout=2) as response:
                        if response.status != 200 or b'Hostname:' not in response.read():
                            raise RuntimeError('Retained site did not serve the application')
                    results['requests'] += 1
                    if results['requests'] >= 20:
                        traffic_started.set()
                except Exception:
                    results['failures'] += 1
                time.sleep(.005)

        worker = threading.Thread(target=traffic)
        worker.start()
        assert traffic_started.wait(timeout=10), results
        reload_proxy = removed.reload
        def uncertain_reload():
            reload_proxy()
            raise RuntimeError('simulated response lost after accepted reload')
        removed.reload = uncertain_reload
        try:
            removed.remove()
        except RuntimeError as error:
            if str(error) != 'simulated response lost after accepted reload':
                raise
        else:
            raise AssertionError('The interrupted removal should fail visibly')
        assert removed.removal.exists()
        assert run('systemctl', '--user', 'is-active', f'fadogen-{removed_id}-green.service').strip() == 'active'
        assert next(site for site in json.loads(run('python3', str(runtime_path), 'list')) if site['id'] == removed_id)['active'] == 'removing'
        removed.reload = reload_proxy
        unlink = runtime.durable_unlink
        def interrupted_cleanup(path):
            unlink(path)
            if path == root / 'sites' / (removed_id + '.json'):
                raise InterruptedError('simulated interruption after registration cleanup')
        runtime.durable_unlink = interrupted_cleanup
        try:
            removed.remove()
        except InterruptedError:
            pass
        else:
            raise AssertionError('The interrupted cleanup should fail visibly')
        finally:
            runtime.durable_unlink = unlink
        assert not (root / 'sites' / (removed_id + '.json')).exists()
        assert next(site for site in json.loads(run('python3', str(runtime_path), 'list')) if site['id'] == removed_id)['active'] == 'removing'
        assert json.loads(run('python3', str(runtime_path), removed_id, 'remove')) is None
        assert json.loads(run('python3', str(runtime_path), removed_id, 'remove')) is None
        for color in removed.site['ports']:
            assert not removed.unit(color).exists()
            assert subprocess.run(['systemctl', '--user', 'is-active', f'fadogen-{removed_id}-{color}.service'], capture_output=True).returncode != 0
        assert not removed.fragment.exists() and not removed.history.exists() and not removed.removal.exists()
        assert removed.removed.exists()
        staged = root / 'stale-device.json'
        runtime.atomic_write(staged, json.dumps(removed.site))
        try:
            runtime.register_site(root, removed_id, staged)
        except RuntimeError as error:
            assert 'removed' in str(error)
        else:
            raise AssertionError('A stale device recreated the retired identity')
        assert keys.read_text() == preserved_keys
        assert run('systemctl', '--user', 'is-active', 'fadogen-retained-blue.service').strip() == 'active'
        assert [site['id'] for site in json.loads(run('python3', str(runtime_path), 'list'))] == ['retained']
        _, configuration = retained.read_configurations()
        assert [route['match'][0]['host'][0] for route in runtime.https_routes(configuration)] == [retained.site['domain']]
        time.sleep(1)
        stop.set()
        worker.join()
        assert results['requests'] > 0 and results['failures'] == 0, results
        retained.remove()
        print(json.dumps({'removal': 'passed', 'interrupted_reload_retry': 'passed',
                          'interrupted_cleanup_retry': 'passed', 'stale_device_rejected': 'passed',
                          'shared_rust_configuration': shared is not None, **results}))
    finally:
        stop.set()
        if worker is not None:
            worker.join()
        for site_id in [removed_id, 'retained']:
            for color in ['blue', 'green']:
                subprocess.run(['systemctl', '--user', 'stop', f'fadogen-{site_id}-{color}.service'], capture_output=True)
        run('podman', 'rm', '-f', 'qualification-proxy')


if __name__ == '__main__':
    main()
