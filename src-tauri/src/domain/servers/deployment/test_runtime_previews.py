import contextlib
import importlib.util
import io
import json
import pathlib
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('runtime', pathlib.Path(__file__).with_name('runtime.py'))
runtime = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runtime)

IMAGE = 'ghcr.io/acme/app:' + 'a' * 40
SITE = '0b7d2c1e-6f1a-4d55-9a8e-3b2f1c0d9e8a'
KEY = runtime.preview_key_prefix(SITE) + 'ssh-ed25519 AAAAPREVIEW fadogen-preview:' + SITE + '\n'
OTHER_KEY = 'ssh-ed25519 AAAAADMIN admin\n'


def template(**overrides):
    unit = ('[Container]\nImage=FADOGEN_IMAGE_REFERENCE\nContainerName=fadogen-FADOGEN_SITE_ID-blue\n'
            'PublishPort=127.0.0.1:FADOGEN_HOST_PORT:8080\n')
    return dict({'id': SITE, 'projectId': 'project', 'domain': 'preview.example.com',
                 'repository': 'ghcr.io/acme/app', 'previewPorts': [19000, 19003],
                 'healthPath': '/ready', 'units': {'blue': unit, 'green': unit}}, **overrides)


class FakeDeployment(runtime.Deployment):
    """Runs no process and serves exactly the fragments on disk."""

    def run(self, *args, **kwargs):
        return '[]' if args[:2] == ('podman', 'images') else ''

    unready = False

    def health(self, color):
        if self.unready:
            raise RuntimeError('not ready')

    def drain(self, color):
        pass

    def read_configurations(self):
        routes = [json.loads(path.read_text()) for path in sorted((self.root / 'caddy/sites').glob('*.json'))]
        configuration = {'apps': {'http': {'servers': {'https': {'routes': routes}}}}}
        return configuration, json.loads(json.dumps(configuration))

    def reload(self):
        pass


class PreviewTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.home = pathlib.Path(self.directory.name)
        self.root = self.home / '.config/fadogen'
        self.root.mkdir(parents=True)
        self.patches = [patch.object(runtime, 'Deployment', FakeDeployment),
                        patch.object(runtime.Path, 'home', return_value=self.home)]
        for active in self.patches:
            active.start()
        runtime.atomic_write(self.home / '.ssh/authorized_keys', OTHER_KEY + KEY)
        self.register(template())

    def tearDown(self):
        for active in reversed(self.patches):
            active.stop()
        self.directory.cleanup()

    def register(self, proposed):
        staged = self.home / 'staged.json'
        runtime.atomic_write(staged, json.dumps(proposed))
        return self.invoke(['--preview', SITE, 'register', str(staged)])

    def invoke(self, arguments, original_command=None):
        environment = {} if original_command is None else {'SSH_ORIGINAL_COMMAND': original_command}
        output = io.StringIO()
        with patch.object(runtime.sys, 'argv', ['fadogen-site-deploy'] + arguments), \
                patch.dict(runtime.os.environ, environment, clear=True), contextlib.redirect_stdout(output):
            runtime.main()
        return json.loads(output.getvalue())

    def workflow(self, command):
        return self.invoke(['--locked', '--preview', SITE], command)

    def site(self, number):
        return json.loads((self.root / 'sites' / (SITE + '-pr-' + str(number) + '.json')).read_text())

    def test_each_pull_request_gets_its_own_domain_ports_and_units(self):
        first = self.workflow('7 ' + IMAGE)
        second = self.workflow('12 ' + IMAGE)
        self.assertEqual((first['domain'], second['domain']), ('pr-7.preview.example.com', 'pr-12.preview.example.com'))
        self.assertEqual(self.site(7)['ports'], {'blue': 19000, 'green': 19001})
        self.assertEqual(self.site(12)['ports'], {'blue': 19002, 'green': 19003})
        unit = (self.home / '.config/containers/systemd' / ('fadogen-' + SITE + '-pr-12-blue.container')).read_text()
        self.assertIn('ContainerName=fadogen-' + SITE + '-pr-12-blue\n', unit)
        self.assertIn('PublishPort=127.0.0.1:19002:8080\n', unit)
        self.assertIn('Image=' + IMAGE + '\n', unit)
        self.assertEqual([site['id'] for site in self.invoke(['list'])], [SITE + '-pr-12', SITE + '-pr-7'])

    def test_a_full_range_waits_for_a_closed_preview_and_a_reopened_one_returns(self):
        self.workflow('1 ' + IMAGE)
        self.workflow('2 ' + IMAGE)
        with self.assertRaisesRegex(RuntimeError, 'preview port'):
            self.workflow('3 ' + IMAGE)
        self.assertFalse((self.root / 'sites' / (SITE + '-pr-3.json')).exists())
        self.workflow('1 remove')
        self.assertFalse((self.root / 'sites' / (SITE + '-pr-1.json')).exists())
        self.assertEqual(self.workflow('3 ' + IMAGE)['domain'], 'pr-3.preview.example.com')
        self.assertEqual(self.site(3)['ports'], {'blue': 19000, 'green': 19001})
        self.workflow('3 remove')
        self.workflow('3 remove')
        self.assertEqual(self.workflow('3 ' + IMAGE)['active'], 'blue')

    def test_a_preview_that_never_served_frees_its_ports(self):
        with patch.object(FakeDeployment, 'unready', True), self.assertRaisesRegex(RuntimeError, 'not ready'):
            self.workflow('1 ' + IMAGE)
        self.assertEqual(self.invoke(['list']), [])

    def test_the_workflow_key_never_registers_nor_removes_the_environment(self):
        for command in ['remove', 'register /tmp/staged.json', '0 ' + IMAGE, '1234567 ' + IMAGE,
                        '7 ghcr.io/other/app:' + 'a' * 40, '7 ' + IMAGE + ' extra', '../7 ' + IMAGE]:
            with self.assertRaises((ValueError, RuntimeError), msg=command):
                self.workflow(command)
        self.assertTrue((self.root / 'previews' / (SITE + '.json')).exists())
        self.assertEqual(list((self.root / 'sites').glob('*.json')) if (self.root / 'sites').exists() else [], [])

    def test_an_environment_never_overlaps_another_site(self):
        other = dict(template(id='other'), previewPorts=[19100, 19109])
        for clash in [dict(other, domain='preview.example.com'), dict(other, domain='pr-1.preview.example.com'),
                      dict(other, domain='example.com'), dict(other, previewPorts=[19003, 19009])]:
            with self.assertRaisesRegex(ValueError, 'already belong'):
                staged = self.home / 'staged.json'
                runtime.atomic_write(staged, json.dumps(clash))
                self.invoke(['--preview', 'other', 'register', str(staged)])
        for clash in [{'domain': 'pr-4.preview.example.com', 'ports': {'blue': 18080, 'green': 18081}},
                      {'domain': 'app.example.com', 'ports': {'blue': 19002, 'green': 19100}}]:
            staged = self.home / 'staged.json'
            runtime.atomic_write(staged, json.dumps(dict(clash, id='production')))
            with self.assertRaisesRegex(ValueError, 'already belong'):
                runtime.register_site(self.root, 'production', staged)

    def test_a_changed_template_waits_until_no_preview_runs(self):
        self.workflow('7 ' + IMAGE)
        with self.assertRaisesRegex(ValueError, 'relinking'):
            self.register(template(healthPath='/up'))
        self.workflow('7 remove')
        self.register(template(healthPath='/up'))

    def test_removing_the_environment_removes_its_key_previews_and_template_for_good(self):
        self.workflow('7 ' + IMAGE)
        self.workflow('8 ' + IMAGE)
        self.invoke(['--preview', SITE, 'remove'])
        self.assertEqual((self.home / '.ssh/authorized_keys').read_text(), OTHER_KEY)
        self.assertEqual(self.invoke(['list']), [])
        self.assertEqual(list((self.root / 'caddy/sites').glob('*.json')), [])
        self.assertFalse((self.root / 'previews' / (SITE + '.json')).exists())
        with self.assertRaisesRegex(RuntimeError, 'not registered'):
            self.workflow('7 ' + IMAGE)
        with self.assertRaisesRegex(RuntimeError, 'removed'):
            self.register(template())
        self.invoke(['--preview', SITE, 'remove'])


    def test_an_interrupted_removal_refuses_every_queued_preview(self):
        self.workflow('7 ' + IMAGE)
        self.workflow('8 ' + IMAGE)
        remove_instance = runtime.Previews.remove_instance

        def fail_on_eight(previews, number):
            if number == '8':
                raise RuntimeError('cleanup failed')
            remove_instance(previews, number)

        with patch.object(runtime.Previews, 'remove_instance', fail_on_eight), \
                self.assertRaisesRegex(RuntimeError, 'cleanup failed'):
            self.invoke(['--preview', SITE, 'remove'])
        # A command authenticated before the key went still waits on the lock.
        with self.assertRaisesRegex(RuntimeError, 'not registered'):
            self.workflow('7 ' + IMAGE)
        with self.assertRaisesRegex(RuntimeError, 'not registered'):
            self.workflow('8 ' + IMAGE)
        self.invoke(['--preview', SITE, 'remove'])
        self.assertEqual(self.invoke(['list']), [])

    def test_a_removal_interrupted_after_its_cleanup_frees_the_preview(self):
        self.workflow('7 ' + IMAGE)
        site = json.loads((self.root / 'sites' / (SITE + '-pr-7.json')).read_text())
        runtime.Deployment(self.home, site).remove()
        self.assertTrue((self.root / 'sites' / ('.removed-' + SITE + '-pr-7')).exists())
        self.workflow('7 ' + IMAGE)
        self.assertEqual([entry['id'] for entry in self.invoke(['list'])], [SITE + '-pr-7'])

if __name__ == '__main__':
    unittest.main()
