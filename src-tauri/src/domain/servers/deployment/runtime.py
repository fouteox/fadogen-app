#!/usr/bin/env python3
"""Rootless deployment executor. Unit structure is supplied by Spin's Rust emitter."""
import fcntl
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request


def validate_image(image, repository):
    if not re.fullmatch(re.escape(repository) + r'(?::[0-9a-f]{40}|@sha256:[0-9a-f]{64})', image):
        raise ValueError('Expected this site repository with a full commit SHA tag or SHA256 digest')
    return image


def atomic_write(path, content):
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, temporary = tempfile.mkstemp(dir=path.parent)
    try:
        with os.fdopen(fd, 'w') as output:
            output.write(content)
            output.flush()
            os.fsync(output.fileno())
        os.replace(temporary, path)
        directory = os.open(path.parent, os.O_RDONLY)
        try:
            os.fsync(directory)
        finally:
            os.close(directory)
    finally:
        if os.path.exists(temporary):
            os.unlink(temporary)


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, fp, code, message, headers, new_url):
        return None


def is_ready(url, host):
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
    try:
        request = urllib.request.Request(url, headers={'Host': host})
        with opener.open(request, timeout=3) as response:
            return response.status == 200
    except urllib.error.HTTPError as error:
        error.close()
        return False
    except (OSError, ValueError):
        return False


class Deployment:
    def __init__(self, home, site):
        self.home = Path(home)
        self.site = site
        self.root = self.home / '.config/spin'
        self.units = self.home / '.config/containers/systemd'
        self.fragment = self.root / 'caddy/sites' / (site['id'] + '.json')
        self.history = self.root / 'sites' / ('.history-' + site['id'] + '.json')

    def run(self, *args, **kwargs):
        return subprocess.run(args, check=True, text=True, capture_output=True, timeout=300, **kwargs).stdout

    def systemctl(self, action, color=None):
        args = ['systemctl', '--user', action]
        if color:
            args.append('spin-' + self.site['id'] + '-' + color + '.service')
        return self.run(*args)

    def unit(self, color):
        return self.units / ('spin-' + self.site['id'] + '-' + color + '.container')

    def active(self):
        if not self.fragment.exists():
            return None
        fragment = json.loads(self.fragment.read_text())
        dial = fragment['handle'][0]['upstreams'][0]['dial']
        for color, port in self.site['ports'].items():
            if dial == '127.0.0.1:' + str(port):
                return color
        raise ValueError('Caddy fragment does not match the site; refusing to guess active colour')

    def image(self, color):
        for line in self.unit(color).read_text().splitlines():
            if line.startswith('Image='):
                return validate_image(line[6:], self.site['repository'])
        raise ValueError('Missing image in colour Unit')

    def previous_image(self):
        active = self.active()
        if active is None or not self.history.exists():
            return None
        return json.loads(self.history.read_text()).get(self.image(active))

    def write_unit(self, color, image, install):
        rendered = self.site['units'][color].replace('SPIN_IMAGE_REFERENCE', image)
        if install:
            rendered += '\n[Install]\nWantedBy=default.target\n'
        atomic_write(self.unit(color), rendered)

    def reload(self):
        configuration = self.run(str(self.home / '.local/bin/spin-caddy-render'))
        self.run('curl', '--fail', '--silent', '--show-error', '--max-time', '30',
                 '--unix-socket', str(self.root / 'caddy/admin.sock'),
                 '-H', 'Content-Type: application/json', '--data-binary', '@-',
                 'http://localhost/load', input=configuration)

    def health(self, color):
        deadline = time.monotonic() + 180
        url = 'http://127.0.0.1:' + str(self.site['ports'][color]) + self.site['healthPath']
        # Readiness must come from the application, never an image-only health command.
        while time.monotonic() < deadline:
            if is_ready(url, self.site['domain']):
                return
            time.sleep(1)
        raise RuntimeError('Application readiness timed out; serving colour remains unchanged')

    def drain(self, color):
        deadline = time.monotonic() + 60
        while time.monotonic() < deadline:
            # Established connections conservatively include idle keep-alives.
            if not self.run('ss', '-Htn', 'state', 'established',
                            '( sport = :' + str(self.site['ports'][color]) + ' )').strip():
                return
            time.sleep(1)
        print('Drain deadline reached; remaining connections will close', file=sys.stderr)

    def retire(self, color):
        if self.unit(color).exists():
            self.drain(color)
            self.systemctl('stop', color)
            self.write_unit(color, self.image(color), False)
            self.systemctl('daemon-reload')

    def deploy(self, image):
        validate_image(image, self.site['repository'])
        old = self.active()
        new = 'green' if old == 'blue' else 'blue'
        old_image = self.image(old) if old else None
        if old:
            # Recover disk/runtime divergence before the passive colour can be
            # reused: a crash may have happened immediately before /load.
            self.health(old)
            self.reload()
            if image == old_image:
                self.retire(new)
                return {'id': self.site['id'], 'domain': self.site['domain'], 'active': old,
                        'image': image, 'previousImage': self.previous_image()}
        previous_fragment = self.fragment.read_text() if old else None
        self.run('podman', 'pull', image)
        self.write_unit(new, image, False)
        self.systemctl('daemon-reload')
        try:
            self.systemctl('restart', new)
            self.health(new)
        except Exception:
            self.systemctl('stop', new)
            raise
        # Both colours boot during switch/drain, including after interruption.
        self.write_unit(new, image, True)
        self.systemctl('daemon-reload')
        route = {'match': [{'host': [self.site['domain']]}], 'handle': [{
            'handler': 'reverse_proxy', 'upstreams': [{'dial': '127.0.0.1:' + str(self.site['ports'][new])}]
        }], 'terminal': True}
        history = json.loads(self.history.read_text()) if self.history.exists() else {}
        history[image] = old_image
        atomic_write(self.history, json.dumps(history))
        atomic_write(self.fragment, json.dumps(route))
        try:
            self.reload()
        except Exception:
            if previous_fragment is None:
                self.fragment.unlink()
            else:
                atomic_write(self.fragment, previous_fragment)
            # A timed-out /load may have committed. Do not stop either colour
            # until the restoration reload positively acknowledges its config.
            self.reload()
            self.systemctl('stop', new)
            self.write_unit(new, image, False)
            self.systemctl('daemon-reload')
            raise
        if old:
            self.retire(old)
        return {'id': self.site['id'], 'domain': self.site['domain'], 'active': new,
                'image': image, 'previousImage': old_image}


def register_site(root, site_id, staged):
    site_file = root / 'sites' / (site_id + '.json')
    proposed = json.loads(staged.read_text())
    staged.unlink()
    if proposed['id'] != site_id:
        raise ValueError('Site identifier mismatch')
    if site_file.exists():
        if json.loads(site_file.read_text()) != proposed:
            raise ValueError('Existing site configuration differs; relinking is not supported')
        return
    for other_path in (root / 'sites').glob('*.json'):
        if other_path.name.startswith('.'):
            continue
        other = json.loads(other_path.read_text())
        if other['domain'] == proposed['domain'] or set(other['ports'].values()) & set(proposed['ports'].values()):
            raise ValueError('Domain or host ports already belong to another site')
    atomic_write(site_file, json.dumps(proposed))


def main():
    home = Path.home()
    os.environ['XDG_RUNTIME_DIR'] = '/run/user/' + str(os.getuid())
    forced_command = len(sys.argv) == 2 and 'SSH_ORIGINAL_COMMAND' in os.environ
    if forced_command:
        sys.argv.append(os.environ['SSH_ORIGINAL_COMMAND'])
    root = home / '.config/spin'
    root.mkdir(parents=True, exist_ok=True)
    with (root / 'deployment.lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if sys.argv[1:] == ['list']:
            sites = []
            for site_path in sorted((root / 'sites').glob('*.json')):
                if site_path.name.startswith('.'):
                    continue
                deployment = Deployment(home, json.loads(site_path.read_text()))
                active = deployment.active()
                if active:
                    previous = 'green' if active == 'blue' else 'blue'
                    sites.append({'id': deployment.site['id'], 'domain': deployment.site['domain'],
                                  'active': active, 'image': deployment.image(active),
                                  'previousImage': deployment.previous_image()})
            print(json.dumps(sites))
            return
        if len(sys.argv) not in (3, 4):
            raise ValueError('Usage: spin-site-deploy SITE IMAGE|rollback')
        site_id, image = sys.argv[1:3]
        if not re.fullmatch('[a-z0-9][a-z0-9-]{0,47}', site_id):
            raise ValueError('Invalid site identifier')
        site_file = root / 'sites' / (site_id + '.json')
        if len(sys.argv) == 4:
            register_site(root, site_id, Path(sys.argv[3]))
        site = json.loads(site_file.read_text())
        deployment = Deployment(home, site)
        if forced_command:
            validate_image(image, site['repository'])
        if image == 'rollback':
            active = deployment.active()
            if active is None:
                raise ValueError('No deployment to roll back')
            image = deployment.previous_image()
            if image is None:
                raise ValueError('No successful previous release to roll back to')
        print(json.dumps(deployment.deploy(image)))


if __name__ == '__main__':
    try:
        main()
    except Exception as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
