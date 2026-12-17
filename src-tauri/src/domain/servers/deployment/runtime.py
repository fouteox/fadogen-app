#!/usr/bin/env python3
"""Rootless deployment executor. Unit structure is supplied by Fadogen's Rust emitter."""
import fcntl
import contextlib
import http.client
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

# The drain of an old colour and the close delay of every site route share this
# deadline: a reload keeps proxied streams, WebSockets included, open on the
# old configuration's upstream until the drain stops that colour.
DRAIN_SECONDS = 60


def validate_image(image, repository):
    if not re.fullmatch(re.escape(repository) + r'(?::[0-9a-f]{40}|@sha256:[0-9a-f]{64})', image):
        raise ValueError('Expected this site repository with a full commit SHA tag or SHA256 digest')
    return image


def atomic_write(path, content, mode=0o600):
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, temporary = tempfile.mkstemp(dir=path.parent)
    try:
        os.fchmod(fd, mode)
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


def acquire_lock(lock, timeout=300):
    deadline = time.monotonic() + timeout
    while True:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return
        except BlockingIOError:
            if time.monotonic() >= deadline:
                raise RuntimeError(f'Another deployment still holds the server lock after {timeout} seconds')
            time.sleep(min(0.25, max(0, deadline - time.monotonic())))


def refresh_executor(home, source):
    target = home / '.local/bin/fadogen-site-deploy'
    if source.resolve() != target.resolve():
        atomic_write(target, source.read_text(), mode=0o700)


def durable_unlink(path):
    path.unlink()
    directory = os.open(path.parent, os.O_RDONLY)
    try:
        os.fsync(directory)
    finally:
        os.close(directory)


SITE_SERVERS = ('https', 'tunnel')


def site_routes(configuration):
    """The routes of every site, exposed on the HTTPS server or tunneled on the
    plain HTTP listener the server's Cloudflare connector reaches."""
    servers = configuration.get('apps', {}).get('http', {}).get('servers', {})
    return [route for name in SITE_SERVERS for route in servers.get(name, {}).get('routes', [])]


class AdminConnection(http.client.HTTPConnection):
    """HTTP over the production proxy's admin socket."""

    def __init__(self, path):
        super().__init__('localhost', timeout=30)
        self.path = path

    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(self.timeout)
        self.sock.connect(self.path)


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
        self.root = self.home / '.config/fadogen'
        self.units = self.home / '.config/containers/systemd'
        self.fragment = self.root / 'caddy/sites' / (site['id'] + '.json')
        self.history = self.root / 'sites' / ('.history-' + site['id'] + '.json')
        self.removed = self.root / 'sites' / ('.removed-' + site['id'])
        self.removal = self.root / 'sites' / ('.removing-' + site['id'])

    def require_not_removing(self):
        if self.removed.exists():
            raise RuntimeError('Site was removed; create a new deployment identity')
        if self.removal.exists():
            raise RuntimeError('Site removal is pending; finish removal before deploying or relinking')

    def run(self, *args, **kwargs):
        return subprocess.run(args, check=True, text=True, capture_output=True, timeout=300, **kwargs).stdout

    def systemctl(self, action, color=None):
        args = ['systemctl', '--user', action]
        if color:
            args.append('fadogen-' + self.site['id'] + '-' + color + '.service')
        return self.run(*args)

    def unit(self, color):
        return self.units / ('fadogen-' + self.site['id'] + '-' + color + '.container')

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
        rendered = self.site['units'][color].replace('FADOGEN_IMAGE_REFERENCE', image)
        if install:
            rendered += '\n[Install]\nWantedBy=default.target\n'
        atomic_write(self.unit(color), rendered)

    def admin(self, method, path, body=None):
        connection = AdminConnection(str(self.root / 'caddy/admin.sock'))
        try:
            connection.request(method, path, body=body,
                               headers={'Content-Type': 'application/json'} if body is not None else {})
            response = connection.getresponse()
            data = response.read()
        finally:
            connection.close()
        if response.status != 200:
            # The body is left out: a DNS module refusing its token quotes it.
            raise RuntimeError(f'The production proxy refused {method} {path}: HTTP {response.status}')
        return data

    def read_configurations(self):
        intended = json.loads(self.run(str(self.home / '.local/bin/fadogen-caddy-render')))
        current = json.loads(self.admin('GET', '/config/'))
        if not isinstance(intended, dict) or not isinstance(current, dict):
            raise RuntimeError('Cannot establish the production proxy configuration')
        return intended, current

    def gate_site(self, site, color):
        deployment = self if site['id'] == self.site['id'] else Deployment(self.home, site)
        deployment.health(color)

    def reconcile(self):
        intended, current = self.read_configurations()
        if intended == current:
            return
        def domain(route):
            return route['match'][0]['host'][0]
        intended_routes, current_routes = site_routes(intended), site_routes(current)
        intended_domains = {domain(route) for route in intended_routes}
        if len(intended_domains) != len(intended_routes) or len({domain(route) for route in current_routes}) != len(current_routes):
            raise RuntimeError('Ambiguous proxy routes; refusing to guess the serving site')
        for route in current_routes:
            if domain(route) not in intended_domains and (domain(route) != self.site['domain'] or self.active() is not None):
                raise RuntimeError('Another site has a missing deposited route; restore its configuration first')
        sites = [self.site]
        for path in (self.root / 'sites').glob('*.json'):
            if not path.name.startswith('.'):
                sites.append(json.loads(path.read_text()))
        for route in intended_routes:
            if route in current_routes:
                continue
            site = next((site for site in sites if site['domain'] == domain(route)), None)
            if site is None:
                raise RuntimeError('Cannot establish the owner of a divergent proxy route')
            dial = route['handle'][0]['upstreams'][0]['dial']
            color = next((color for color, port in site['ports'].items() if dial == '127.0.0.1:' + str(port)), None)
            if color is None:
                raise RuntimeError('Divergent proxy upstream does not belong to its site')
            self.gate_site(site, color)
        # Every changed intended upstream is ready before the global reload.
        self.reload()

    def reload(self):
        configuration = self.run(str(self.home / '.local/bin/fadogen-caddy-render'))
        self.admin('POST', '/load', configuration.encode())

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
        deadline = time.monotonic() + DRAIN_SECONDS
        while time.monotonic() < deadline:
            # Established connections conservatively include idle keep-alives.
            if not self.run('ss', '-Htn', 'state', 'established',
                            '( sport = :' + str(self.site['ports'][color]) + ' )').strip():
                return
            time.sleep(1)
        print('Drain deadline reached; remaining connections will close', file=sys.stderr)

    def discard_unpublished(self):
        self.require_not_removing()
        if self.fragment.exists():
            raise RuntimeError('An active site cannot be relinked')
        _, current = self.read_configurations()
        if any(self.site['domain'] in match.get('host', []) for route in site_routes(current) for match in route.get('match', [])):
            raise RuntimeError('The proxy still serves this pending site; retry its existing configuration before changing it')
        for color in self.site['ports']:
            if self.unit(color).exists():
                self.systemctl('stop', color)
                durable_unlink(self.unit(color))
        self.systemctl('daemon-reload')
        for path in [self.root / 'sites' / (self.site['id'] + '.json'), self.history]:
            if path.exists():
                durable_unlink(path)

    def remove(self):
        # The durable intent blocks deployment and key installation across
        # interrupted reloads, partial cleanup and subsequent app sessions.
        atomic_write(self.removal, json.dumps(self.site))
        keys = self.home / '.ssh/authorized_keys'
        if keys.exists():
            prefix = f'restrict,command="/usr/bin/flock -w 300 /home/deploy/.config/fadogen/deployment.lock python3 /home/deploy/.local/bin/fadogen-site-deploy --locked {self.site["id"]}" '
            suffix = ' fadogen-site:' + self.site['id']
            retained = ''.join(line for line in keys.read_text().splitlines(keepends=True)
                               if not (line.startswith(prefix) and line.rstrip('\r\n').endswith(suffix)))
            atomic_write(keys, retained)
        if self.fragment.exists():
            durable_unlink(self.fragment)
        # Reuse the global reconciliation gate: unrelated missing routes or
        # unready divergent upstreams must never be published by this removal.
        self.reconcile()
        _, current = self.read_configurations()
        if any(self.site['domain'] in match.get('host', []) for route in site_routes(current) for match in route.get('match', [])):
            raise RuntimeError('The proxy still serves this site; retry removal before stopping its colours')
        for color in self.site['ports']:
            if self.unit(color).exists():
                self.drain(color)
                self.systemctl('stop', color)
                durable_unlink(self.unit(color))
        self.systemctl('daemon-reload')
        # Registration is removed last: its absence proves route and Unit
        # cleanup completed, even if the final intent unlink was interrupted.
        for path in [self.history, self.root / 'sites' / (self.site['id'] + '.json')]:
            if path.exists():
                durable_unlink(path)
        atomic_write(self.removed, self.site['id'])
        durable_unlink(self.removal)

    def route(self, color):
        return {'match': [{'host': [self.site['domain']]}], 'handle': [{
            'handler': 'reverse_proxy', 'upstreams': [{'dial': '127.0.0.1:' + str(self.site['ports'][color])}],
            'stream_close_delay': str(DRAIN_SECONDS) + 's',
        }], 'terminal': True}

    def rollback(self):
        self.require_not_removing()
        intended_color = self.active()
        if intended_color is None:
            raise ValueError('No deployment to roll back')
        _, current = self.read_configurations()
        current_routes = [route for route in site_routes(current) if route.get('match') == [{'host': [self.site['domain']]}]]
        if len(current_routes) > 1:
            raise RuntimeError('Ambiguous running route; refusing recovery')
        if current_routes and current_routes[0] != self.route(intended_color):
            actual = next((color for color in self.site['ports'] if current_routes[0] == self.route(color)), None)
            previous = self.previous_image()
            if actual is None or previous is None or self.image(actual) != previous:
                raise RuntimeError('Running route is not the recorded previous release; refusing recovery')
            self.health(actual)
            self.write_unit(actual, previous, True)
            self.systemctl('daemon-reload')
            atomic_write(self.fragment, json.dumps(current_routes[0]))
            # Other sites may also have interrupted publications. Never make
            # their disk state live merely to recover this site's fragment.
            self.reconcile()
            self.retire(intended_color)
            return {'id': self.site['id'], 'domain': self.site['domain'], 'active': actual,
                    'image': previous, 'previousImage': self.previous_image()}
        previous = self.previous_image()
        if previous is None:
            raise ValueError('No successful previous release to roll back to')
        return self.deploy(previous)

    def retire(self, color):
        if self.unit(color).exists():
            self.drain(color)
            self.systemctl('stop', color)
            self.write_unit(color, self.image(color), False)
            self.systemctl('daemon-reload')

    def deploy(self, image):
        self.require_not_removing()
        validate_image(image, self.site['repository'])
        old = self.active()
        new = 'green' if old == 'blue' else 'blue'
        old_image = self.image(old) if old else None
        self.reconcile()
        if old and image == old_image:
            self.health(old)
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
        route = self.route(new)
        history = json.loads(self.history.read_text()) if self.history.exists() else {}
        history[image] = old_image
        atomic_write(self.history, json.dumps(history))
        atomic_write(self.fragment, json.dumps(route))
        try:
            self.reload()
        except Exception:
            if previous_fragment is None:
                durable_unlink(self.fragment)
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


def register_site(root, site_id, staged, recover=None):
    if (root / 'sites' / ('.removed-' + site_id)).exists():
        raise RuntimeError('Site was removed; create a new deployment identity')
    if (root / 'sites' / ('.removing-' + site_id)).exists():
        raise RuntimeError('Site removal is pending; finish removal before relinking')
    site_file = root / 'sites' / (site_id + '.json')
    proposed = json.loads(staged.read_text())
    staged.unlink()
    if proposed['id'] != site_id:
        raise ValueError('Site identifier mismatch')
    existing = json.loads(site_file.read_text()) if site_file.exists() else None
    if existing == proposed:
        return
    if existing and ((root / 'caddy/sites' / (site_id + '.json')).exists() or recover is None):
        raise ValueError('Existing active site configuration differs; relinking is not supported')
    for other_path in (root / 'sites').glob('*.json'):
        if other_path.name.startswith('.') or other_path == site_file:
            continue
        other = json.loads(other_path.read_text())
        if other['domain'] == proposed['domain'] or set(other['ports'].values()) & set(proposed['ports'].values()):
            raise ValueError('Domain or host ports already belong to another site')
    if existing:
        recover(existing)
    atomic_write(site_file, json.dumps(proposed))


def main():
    home = Path.home()
    os.environ['XDG_RUNTIME_DIR'] = '/run/user/' + str(os.getuid())
    # Restricted CI keys acquire flock before Python opens the runtime file.
    # App uploads acquire it here before replacing the persistent executor.
    externally_locked = sys.argv[1:2] == ['--locked']
    if externally_locked:
        del sys.argv[1]
    forced_command = len(sys.argv) == 2 and 'SSH_ORIGINAL_COMMAND' in os.environ
    if forced_command:
        sys.argv.append(os.environ['SSH_ORIGINAL_COMMAND'])
    root = home / '.config/fadogen'
    root.mkdir(parents=True, exist_ok=True)
    with contextlib.nullcontext() if externally_locked else (root / 'deployment.lock').open('a') as lock:
        if lock is not None:
            acquire_lock(lock)
        refresh_executor(home, Path(__file__))
        if sys.argv[1:] == ['list']:
            sites = []
            paths = {path.stem: path for path in (root / 'sites').glob('*.json') if not path.name.startswith('.')}
            # Retain a visible retry target if registration cleanup committed
            # but the final removal-intent unlink was interrupted.
            for marker in (root / 'sites').glob('.removing-*'):
                paths[marker.name.removeprefix('.removing-')] = marker
            for _, site_path in sorted(paths.items()):
                deployment = Deployment(home, json.loads(site_path.read_text()))
                if deployment.removal.exists():
                    sites.append({'id': deployment.site['id'], 'domain': deployment.site['domain'], 'active': 'removing', 'image': '', 'previousImage': None})
                    continue
                active = deployment.active()
                if not active:
                    sites.append({'id': deployment.site['id'], 'domain': deployment.site['domain'], 'active': 'pending', 'image': '', 'previousImage': None})
                else:
                    sites.append({'id': deployment.site['id'], 'domain': deployment.site['domain'],
                                  'active': active, 'image': deployment.image(active),
                                  'previousImage': deployment.previous_image()})
            print(json.dumps(sites))
            return
        if len(sys.argv) not in (3, 4):
            raise ValueError('Usage: fadogen-site-deploy SITE IMAGE|rollback|remove')
        site_id, image = sys.argv[1:3]
        if not re.fullmatch('[a-z0-9][a-z0-9-]{0,47}', site_id):
            raise ValueError('Invalid site identifier')
        site_file = root / 'sites' / (site_id + '.json')
        if image == 'remove' and not forced_command:
            if len(sys.argv) != 3:
                raise ValueError('Removal does not accept site registration')
            if site_file.exists():
                Deployment(home, json.loads(site_file.read_text())).remove()
            else:
                atomic_write(root / 'sites' / ('.removed-' + site_id), site_id)
                marker = root / 'sites' / ('.removing-' + site_id)
                if marker.exists():
                    durable_unlink(marker)
            print('null')
            return
        if len(sys.argv) == 4:
            register_site(root, site_id, Path(sys.argv[3]), lambda existing: Deployment(home, existing).discard_unpublished())
        site = json.loads(site_file.read_text())
        deployment = Deployment(home, site)
        if forced_command:
            validate_image(image, site['repository'])
        try:
            result = deployment.rollback() if image == 'rollback' else deployment.deploy(image)
        except Exception:
            if not deployment.fragment.exists():
                try:
                    deployment.discard_unpublished()
                except Exception as cleanup_error:
                    print('Pending site retained: ' + str(cleanup_error), file=sys.stderr)
            raise
        print(json.dumps(result))


if __name__ == '__main__':
    try:
        main()
    except Exception as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
