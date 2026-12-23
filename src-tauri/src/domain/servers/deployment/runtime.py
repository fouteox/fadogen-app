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


def stale_images(images, repository, kept):
    """What to remove of `images`, as Podman lists them, so that `repository`
    keeps only the references `kept`: names, or the identity of a build pulled by
    digest, which has none. A build that keeps another name only loses one."""
    stale = set()
    for image in images:
        names, digests = image.get('Names') or [], image.get('RepoDigests') or []
        if kept.intersection(digests):
            continue
        if not names and any(digest.partition('@')[0] == repository for digest in digests):
            stale.add(image['Id'])
        stale.update(name for name in names if name.rpartition(':')[0] == repository and name not in kept)
    return sorted(stale)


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

    def discard_images(self):
        """Frees the disk of the images of this repository that no Unit runs
        and no site rolls back to. The registry keeps every one of them, so
        what fails here never fails the operation that came before."""
        repository = self.site['repository']
        try:
            kept = {line[6:] for unit in self.units.glob('fadogen-*.container')
                    for line in unit.read_text().splitlines() if line.startswith('Image=')}
            for path in (self.root / 'sites').glob('*.json'):
                if path.name.startswith('.'):
                    continue
                site = json.loads(path.read_text())
                if site['repository'] == repository:
                    kept.add(Deployment(self.home, site).previous_image())
            stale = stale_images(json.loads(self.run('podman', 'images', '--format', 'json')), repository, kept)
            if stale:
                self.run('podman', 'rmi', *stale)
        except Exception as error:
            print('Unused images retained: ' + str(error), file=sys.stderr)

    def discard_unserved(self):
        """Stops and removes the colours of a site the proxy does not serve,
        and keeps its registration for its next deployment."""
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
        if self.history.exists():
            durable_unlink(self.history)
        self.discard_images()

    def discard_unpublished(self):
        """Forgets a site the proxy does not serve, its registration included."""
        self.discard_unserved()
        registration = self.root / 'sites' / (self.site['id'] + '.json')
        if registration.exists():
            durable_unlink(registration)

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
        self.discard_images()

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
        # The serving release goes back to its own previous one until the proxy
        # takes this one; nothing older is ever read again.
        history = {release: previous for release, previous in history.items() if release == old_image}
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
        self.discard_images()
        return {'id': self.site['id'], 'domain': self.site['domain'], 'active': new,
                'image': image, 'previousImage': old_image}


def under(name, base):
    return name.endswith('.' + base)


def claims(root, exclude=()):
    """The domain and host ports every registered site and preview environment
    holds: a preview environment holds every name under its domain."""
    for path in (root / 'sites').glob('*.json'):
        if not path.name.startswith('.') and path not in exclude:
            site = json.loads(path.read_text())
            yield site['domain'], set(site['ports'].values()), False
    for path in (root / 'previews').glob('*.json'):
        if not path.name.startswith('.') and path not in exclude:
            template = json.loads(path.read_text())
            first, last = template['previewPorts']
            yield template['domain'], set(range(first, last + 1)), True


def refuse_conflicts(root, domain, ports, preview, exclude=()):
    for other_domain, other_ports, other_preview in claims(root, exclude):
        if (other_domain == domain or other_ports & ports
                or (other_preview and under(domain, other_domain))
                or (preview and under(other_domain, domain))):
            raise ValueError('Domain or host ports already belong to another site')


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
    refuse_conflicts(root, proposed['domain'], set(proposed['ports'].values()), False, [site_file])
    if existing:
        recover(existing)
    atomic_write(site_file, json.dumps(proposed))


PREVIEW_NUMBER = '[1-9][0-9]{0,5}'


def preview_key_prefix(site_id):
    return f'restrict,command="/usr/bin/flock -w 300 /home/deploy/.config/fadogen/deployment.lock python3 /home/deploy/.local/bin/fadogen-site-deploy --locked --preview {site_id}" '


class Previews:
    """A preview environment: a template from which each pull request's
    preview is derived as a site of its own, `<site>-pr-<number>`, served as
    `pr-<number>.<domain>` on the first free pair of the environment's ports."""

    def __init__(self, home, site_id):
        self.home = Path(home)
        self.root = self.home / '.config/fadogen'
        self.site_id = site_id
        self.template_path = self.root / 'previews' / (site_id + '.json')
        self.removed = self.root / 'previews' / ('.removed-' + site_id)

    def register(self, staged):
        if self.removed.exists():
            raise RuntimeError('Preview environment was removed; create a new deployment identity')
        proposed = json.loads(staged.read_text())
        staged.unlink()
        if proposed['id'] != self.site_id:
            raise ValueError('Site identifier mismatch')
        first, last = proposed['previewPorts']
        # At most 50 previews of two ports each, as the app validates.
        if not (isinstance(first, int) and isinstance(last, int) and 1024 <= first < last < 65536 and last - first < 100):
            raise ValueError('Invalid preview port range')
        existing = json.loads(self.template_path.read_text()) if self.template_path.exists() else None
        if existing == proposed:
            return
        if self.instances():
            raise ValueError('Existing preview environment differs and still serves previews; relinking is not supported')
        refuse_conflicts(self.root, proposed['domain'], set(range(first, last + 1)), True, [self.template_path])
        atomic_write(self.template_path, json.dumps(proposed))

    def instance_id(self, number):
        if not re.fullmatch(PREVIEW_NUMBER, number):
            raise ValueError('Invalid pull request number')
        return self.site_id + '-pr-' + number

    def instances(self):
        pattern = re.escape(self.site_id) + '-pr-' + PREVIEW_NUMBER
        found = set()
        for path in (self.root / 'sites').iterdir() if (self.root / 'sites').exists() else []:
            name = path.name.removeprefix('.removing-').removesuffix('.json')
            if (path.name.endswith('.json') or path.name.startswith('.removing-')) and re.fullmatch(pattern, name):
                found.add(name)
        return sorted(found)

    def template(self):
        if not self.template_path.exists() or self.removed.exists():
            raise RuntimeError('Preview environment is not registered on this server')
        return json.loads(self.template_path.read_text())

    def instance(self, number, image):
        """The preview of a pull request, registered on its first deployment
        of an image of the environment's repository."""
        template = self.template()
        validate_image(image, template['repository'])
        instance_id = self.instance_id(number)
        site_file = self.root / 'sites' / (instance_id + '.json')
        if site_file.exists():
            return json.loads(site_file.read_text())
        if (self.root / 'sites' / ('.removing-' + instance_id)).exists():
            raise RuntimeError('Preview removal is pending; finish removal before deploying it again')
        # A removal interrupted after its cleanup leaves only its tombstone:
        # the preview is gone, so its identity is free again.
        removed = self.root / 'sites' / ('.removed-' + instance_id)
        if removed.exists():
            durable_unlink(removed)
        first, last = template['previewPorts']
        taken = set()
        for _, ports, preview in claims(self.root):
            if not preview:
                taken |= ports
        # A preview being removed keeps its ports until its Units are gone.
        for marker in (self.root / 'sites').glob('.removing-*'):
            taken |= set(json.loads(marker.read_text())['ports'].values())
        blue = next((port for port in range(first, last, 2) if not {port, port + 1} & taken), None)
        if blue is None:
            raise RuntimeError('Every preview port of this environment is taken; close a preview first')
        ports = {'blue': blue, 'green': blue + 1}
        site = {'id': instance_id, 'projectId': template['projectId'],
                'domain': 'pr-' + number + '.' + template['domain'],
                'repository': template['repository'], 'ports': ports,
                'healthPath': template['healthPath'],
                'units': {color: template['units'][color].replace('FADOGEN_SITE_ID', instance_id)
                          .replace('FADOGEN_HOST_PORT', str(ports[color])) for color in ports}}
        refuse_conflicts(self.root, site['domain'], set(ports.values()), False, [self.template_path])
        atomic_write(site_file, json.dumps(site))
        return site

    def remove_instance(self, number):
        """Removes a pull request's preview. Its identity is freed, so a
        reopened pull request gets its preview again."""
        instance_id = self.instance_id(number)
        site_file = self.root / 'sites' / (instance_id + '.json')
        marker = self.root / 'sites' / ('.removing-' + instance_id)
        if site_file.exists():
            Deployment(self.home, json.loads(site_file.read_text())).remove()
        elif marker.exists():
            # The registration goes last: its absence proves the cleanup.
            durable_unlink(marker)
        removed = self.root / 'sites' / ('.removed-' + instance_id)
        if removed.exists():
            durable_unlink(removed)

    def remove(self):
        """Removes the environment: its removal marker first, so that no
        command already past the key derives a preview, then its key, every
        preview and its template."""
        atomic_write(self.removed, self.site_id)
        keys = self.home / '.ssh/authorized_keys'
        if keys.exists():
            prefix = preview_key_prefix(self.site_id)
            suffix = ' fadogen-preview:' + self.site_id
            retained = ''.join(line for line in keys.read_text().splitlines(keepends=True)
                               if not (line.startswith(prefix) and line.rstrip('\r\n').endswith(suffix)))
            atomic_write(keys, retained)
        for instance_id in self.instances():
            self.remove_instance(instance_id.removeprefix(self.site_id + '-pr-'))
        if self.template_path.exists():
            durable_unlink(self.template_path)


def run_preview(home, args, forced_command):
    """`--preview SITE register STAGED` and `--preview SITE remove` come from
    the app; `--preview SITE NUMBER IMAGE|remove` from the environment's
    workflow, whose forced command passes NUMBER and IMAGE in one argument."""
    if forced_command:
        if len(args) != 2:
            raise ValueError('Usage: NUMBER IMAGE|remove')
        args = [args[0]] + args[1].split()
    if not args or not re.fullmatch('[a-z0-9][a-z0-9-]{0,47}', args[0]):
        raise ValueError('Invalid site identifier')
    previews = Previews(home, args[0])
    action = args[1:]
    if action[:1] == ['register'] and len(action) == 2 and not forced_command:
        previews.register(Path(action[1]))
        return None
    if action == ['remove'] and not forced_command:
        previews.remove()
        return None
    if len(action) != 2:
        raise ValueError('Usage: fadogen-site-deploy --preview SITE register STAGED|remove|NUMBER IMAGE|NUMBER remove')
    number, image = action
    if image == 'remove':
        previews.remove_instance(number)
        return None
    site = previews.instance(number, image)
    # A preview is registered by its deployment: one that never served frees its ports.
    deployment = Deployment(home, site)
    return deploy_or_discard(deployment, lambda: deployment.deploy(image), deployment.discard_unpublished)


def deploy_or_discard(deployment, action, discard):
    try:
        return action()
    except Exception:
        if not deployment.fragment.exists():
            try:
                discard()
            except Exception as cleanup_error:
                print('Pending site retained: ' + str(cleanup_error), file=sys.stderr)
        raise


def main():
    home = Path.home()
    os.environ['XDG_RUNTIME_DIR'] = '/run/user/' + str(os.getuid())
    # Restricted CI keys acquire flock before Python opens the runtime file.
    # App uploads acquire it here before replacing the persistent executor.
    externally_locked = sys.argv[1:2] == ['--locked']
    if externally_locked:
        del sys.argv[1]
    preview = sys.argv[1:2] == ['--preview']
    forced_command = len(sys.argv) == (3 if preview else 2) and 'SSH_ORIGINAL_COMMAND' in os.environ
    if forced_command:
        sys.argv.append(os.environ['SSH_ORIGINAL_COMMAND'])
    root = home / '.config/fadogen'
    root.mkdir(parents=True, exist_ok=True)
    with contextlib.nullcontext() if externally_locked else (root / 'deployment.lock').open('a') as lock:
        if lock is not None:
            acquire_lock(lock)
        refresh_executor(home, Path(__file__))
        if preview:
            print(json.dumps(run_preview(home, sys.argv[2:], forced_command)))
            return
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
            raise ValueError('Usage: fadogen-site-deploy SITE IMAGE|register STAGED|rollback|remove')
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
        if image == 'register' and not forced_command:
            if len(sys.argv) != 4:
                raise ValueError('Registration requires the site configuration')
            staged = Path(sys.argv[3])
            if (root / 'caddy/sites' / (site_id + '.json')).exists():
                # A published site keeps the configuration it serves with.
                staged.unlink()
            else:
                register_site(root, site_id, staged, lambda existing: Deployment(home, existing).discard_unpublished())
            print('null')
            return
        if len(sys.argv) == 4:
            register_site(root, site_id, Path(sys.argv[3]), lambda existing: Deployment(home, existing).discard_unpublished())
        site = json.loads(site_file.read_text())
        deployment = Deployment(home, site)
        if forced_command:
            validate_image(image, site['repository'])
        # The app registered the site before its first deployment, whose failure leaves it ready for the next.
        result = deploy_or_discard(deployment, lambda: deployment.rollback() if image == 'rollback' else deployment.deploy(image),
                                   deployment.discard_unserved)
        print(json.dumps(result))


if __name__ == '__main__':
    try:
        main()
    except Exception as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
