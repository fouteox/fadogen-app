"""Exercise the proxy's replacement under live sites against a simulated host."""
import json
from pathlib import Path
import subprocess
import tempfile
from types import ModuleType
import unittest
from unittest.mock import patch

FILES = Path(__file__).resolve().parents[2] / 'src-tauri/ansible/roles/production_proxy/files'
# Compiled here: the import system would leave its cache in the role, which the app embeds.
SOURCE = FILES / 'fadogen-caddy-apply'
module = ModuleType('fadogen_caddy_apply')
exec(compile(SOURCE.read_text(), str(SOURCE), 'exec'), module.__dict__)

IMAGE = 'ghcr.io/acme/fadogen-caddy:sha-'


def unit(letter):
    return f'[Container]\nImage={IMAGE}{letter * 40}\n'


class Interrupted(BaseException):
    """The run is cut: nothing after this point executes."""


class Host(module.Proxy):
    """Units, images and listeners in memory, artifacts and backups on disk.
    The running proxy is the image and the configuration it last took."""

    refused = ()    # Images whose `caddy validate` fails.
    crashing = ()   # Images that validate and never start.
    silencing = ()  # Images that start and no longer serve the sites.
    cut_at = None

    def __init__(self, home, staged, state):
        super().__init__(home, staged)
        self.state = state
        self.calls = []

    def run(self, *args):
        self.calls.append(args)
        if self.cut_at == args[:len(self.cut_at or ())] and self.cut_at:
            raise Interrupted
        failed = subprocess.CalledProcessError(1, args)
        if args[:3] == ('podman', 'image', 'exists') and args[3] not in self.state['images']:
            raise failed
        if args[:2] == ('podman', 'pull'):
            self.state['images'].add(args[2])
        elif args[:2] == ('podman', 'run') and self.image() in self.refused:
            raise failed
        elif args[:3] == ('systemctl', '--user', 'stop'):
            self.state['image'] = None
        elif args[:2] == ('systemctl', '--user') and args[-1] == 'caddy.service':
            image = module.image_of((self.home / module.ARTIFACTS['caddy.container'][0]).read_bytes())
            if args[2] == 'start' and self.state['image'] is not None:
                return ''
            self.state['image'] = None
            if image in self.crashing:
                raise failed
            self.state.update(image=image, configuration=self.rendered())
        elif 'render' in args[0]:
            return subprocess.run(args, check=True, text=True, capture_output=True,
                                  env={'HOME': str(self.home), 'PATH': '/usr/bin:/bin'}).stdout
        return ''

    def attempt(self, *args):
        self.calls.append(args)
        if args[:2] == ('podman', 'rmi'):
            self.state['images'].discard(args[2])

    def admin(self, method, path, body=None):
        if self.state['image'] is None:
            raise ConnectionRefusedError
        if method == 'POST':
            self.state['configuration'] = body.decode()
        return self.state['configuration'].encode()

    def answers(self, host, site):
        return self.state['image'] not in (None, *self.silencing) and host not in self.state['down']

    def activations(self):
        return [call[2:] for call in self.calls if call[0] == 'systemctl' and call[2] in ('stop', 'restart')]


class ApplyTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.home = Path(temporary.name)
        self.root = self.home / '.config/fadogen'
        (self.root / 'caddy/sites').mkdir(parents=True)
        self.state = {'image': None, 'configuration': None, 'images': set(), 'down': set()}
        clock = iter(range(0, 10**6, 30))
        for target, value in [('monotonic', lambda: next(clock)), ('sleep', lambda _: None)]:
            patcher = patch.object(module.time, target, value)
            patcher.start()
            self.addCleanup(patcher.stop)

    def stage(self, letter='a', **changes):
        staged = self.home / 'staged'
        staged.mkdir(exist_ok=True)
        for name in ('fadogen-caddy-render', 'base.json', 'caddy.socket'):
            (staged / name).write_text(changes.get(name, (FILES / name).read_text()))
        (staged / 'caddy.container').write_text(unit(letter))
        return Host(self.home, staged, self.state)

    def test_commands_run_from_the_deployment_home(self):
        # Ansible leaves this account in the administrator's home, which it
        # cannot enter, and Podman refuses to start from there.
        self.stage()
        proxy = module.Proxy(self.home, self.home / 'staged')
        self.assertEqual(proxy.run('pwd', '-P').strip(), str(self.home.resolve()))
        proxy.attempt('touch', 'attempted')
        self.assertTrue((self.home / 'attempted').exists())

    def prepare(self, letter='a', **changes):
        proxy = self.stage(letter, **changes)
        proxy.fetch()
        return proxy, proxy.apply()

    def publish(self, name):
        (self.root / 'caddy/sites' / (name + '.json')).write_text(json.dumps(
            {'match': [{'host': [name + '.example.com']}], 'handle': []}))
        self.state['configuration'] = self.stage().rendered() if self.state['image'] else None

    def live(self):
        """A server prepared with image `a` that serves a site."""
        self.prepare('a')
        self.publish('shop')

    def in_place(self):
        return self.stage().installed()

    def assert_serves(self, letter):
        self.assertEqual(self.state['image'], IMAGE + letter * 40)
        self.assertEqual(self.in_place()['caddy.container'].decode(), unit(letter))
        self.assertEqual(self.state['configuration'], self.stage().rendered())
        self.assertFalse((self.root / 'caddy-previous').exists())
        self.assertEqual([path.name for path in self.root.iterdir() if path.name.startswith('.')], [])

    def test_an_unchanged_preparation_never_touches_the_running_proxy(self):
        self.live()
        proxy, changed = self.prepare('a')
        self.assertFalse(changed)
        self.assertEqual(proxy.activations(), [])
        self.assertEqual([call for call in proxy.calls if call[:2] == ('podman', 'run')], [])
        self.assert_serves('a')

    def test_a_new_image_replaces_the_proxy_of_a_live_site_and_frees_the_old_one(self):
        self.live()
        proxy, changed = self.prepare('b')
        self.assertTrue(changed)
        self.assertEqual(proxy.activations(), [('restart', 'caddy.service')])
        self.assert_serves('b')
        self.assertEqual(self.state['images'], {IMAGE + 'b' * 40})

    def test_a_new_base_or_renderer_is_loaded_without_a_restart(self):
        self.live()
        base = json.loads((FILES / 'base.json').read_text())
        base['apps']['http']['grace_period'] = '5s'
        proxy, changed = self.prepare('a', **{'base.json': json.dumps(base)})
        self.assertTrue(changed)
        self.assertEqual(proxy.activations(), [])
        self.assertEqual(json.loads(self.state['configuration'])['apps']['http']['grace_period'], '5s')

    def test_new_listeners_stop_both_units_together(self):
        self.live()
        socket = (FILES / 'caddy.socket').read_text() + '# changed\n'
        proxy, _ = self.prepare('a', **{'caddy.socket': socket})
        self.assertEqual(proxy.activations(), [('stop', 'caddy.socket', 'caddy.service')])
        self.assertEqual(self.in_place()['caddy.socket'].decode(), socket)

    def test_an_image_that_refuses_the_configuration_changes_nothing(self):
        self.live()
        proxy = self.stage('b')
        proxy.refused = {IMAGE + 'b' * 40}
        proxy.fetch()
        with self.assertRaisesRegex(RuntimeError, 'nothing was changed'):
            proxy.apply()
        self.assertEqual(proxy.activations(), [])
        self.assert_serves('a')

    def test_the_previous_proxy_comes_back_when_the_new_one_dies_or_serves_nothing(self):
        for fault in ('crashing', 'silencing'):
            with self.subTest(fault):
                self.live()
                proxy = self.stage('b')
                setattr(proxy, fault, {IMAGE + 'b' * 40})
                proxy.fetch()
                with self.assertRaisesRegex(RuntimeError, 'previous proxy is back'):
                    proxy.apply()
                self.assert_serves('a')

    def test_a_route_the_proxy_never_took_is_not_taken_by_replacing_it(self):
        # What a deployment or a removal cut before its reload leaves.
        def redirect(fragment):
            fragment.write_text(json.dumps(dict(json.loads(fragment.read_text()), handle=[{'handler': 'other'}])))
        self.live()
        for cut in (redirect, Path.unlink):
            with self.subTest(cut.__name__):
                self.publish('shop')
                serving = self.state['configuration']
                cut(self.root / 'caddy/sites/shop.json')
                proxy = self.stage('b')
                proxy.fetch()
                with self.assertRaisesRegex(RuntimeError, 'shop.example.com'):
                    proxy.apply()
                self.assertEqual(self.state['configuration'], serving)
                self.assertEqual(self.state['image'], IMAGE + 'a' * 40)
                self.assertEqual(self.in_place()['caddy.container'].decode(), unit('a'))

    def test_a_site_already_down_never_blocks_the_change(self):
        self.live()
        self.publish('broken')
        self.state['down'] = {'broken.example.com'}
        self.prepare('b')
        self.assert_serves('b')

    def test_a_run_cut_midway_still_falls_back_to_the_last_good_proxy(self):
        self.live()
        proxy = self.stage('b')
        proxy.cut_at = ('systemctl', '--user', 'restart')
        proxy.fetch()
        with self.assertRaises(Interrupted):
            proxy.apply()
        self.assertEqual(self.in_place()['caddy.container'].decode(), unit('b'))
        proxy = self.stage('c')
        proxy.crashing = {IMAGE + 'c' * 40}
        proxy.fetch()
        with self.assertRaisesRegex(RuntimeError, 'previous proxy is back'):
            proxy.apply()
        self.assert_serves('a')

    def test_a_run_cut_midway_is_finished_by_the_next(self):
        self.live()
        proxy = self.stage('b')
        proxy.cut_at = ('systemctl', '--user', 'restart')
        proxy.fetch()
        with self.assertRaises(Interrupted):
            proxy.apply()
        _, changed = self.prepare('b')
        self.assertTrue(changed)
        self.assert_serves('b')

    def test_a_first_preparation_that_fails_leaves_no_artifact(self):
        proxy = self.stage('a')
        proxy.crashing = {IMAGE + 'a' * 40}
        proxy.fetch()
        with self.assertRaisesRegex(RuntimeError, 'No proxy was installed'):
            proxy.apply()
        self.assertEqual(self.in_place(), {})
        self.assertIn(('systemctl', '--user', 'stop', *module.UNITS), proxy.calls)
        self.assertFalse((self.root / 'caddy-previous').exists())


if __name__ == '__main__':
    unittest.main()
