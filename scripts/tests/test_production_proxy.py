"""Exercise the deployed renderer against disposable configuration directories."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
RENDERER = ROOT / 'src-tauri/ansible/roles/production_proxy/files/fadogen-caddy-render'
BASE = ROOT / 'src-tauri/ansible/roles/production_proxy/files/base.json'


class RendererTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.directory = Path(self.temp.name)
        (self.directory / 'sites').mkdir()
        (self.directory / 'base.json').write_text(BASE.read_text())

    def run_renderer(self):
        return subprocess.run([sys.executable, str(RENDERER), '--directory', str(self.directory), '--write'], capture_output=True, text=True)

    def write_site(self, name, host):
        route = {'@id': f'fadogen-{name}-blue', 'match': [{'host': [host]}], 'handle': [{'handler': 'reverse_proxy', 'upstreams': [{'dial': '127.0.0.1:18080'}]}], 'terminal': True}
        (self.directory / 'sites' / f'{name}.json').write_text(json.dumps(route))
        return route

    def test_boot_and_reload_render_identical_routes_without_accumulation(self):
        z = self.write_site('z', 'z.example.com')
        a = self.write_site('a', 'a.example.com')
        first = self.run_renderer()
        self.assertEqual(first.returncode, 0, first.stderr)
        second = self.run_renderer()
        self.assertEqual(second.stdout, first.stdout)
        config = json.loads(first.stdout)
        self.assertEqual(config['apps']['http']['servers']['https']['routes'], [a, z])
        self.assertEqual(json.loads((self.directory / 'caddy.json').read_text()), config)
        self.assertEqual((self.directory / 'caddy.json').stat().st_mode & 0o777, 0o600)
        self.assertEqual(config['admin']['listen'], 'unix//etc/caddy/admin.sock|0600')
        redirects = config['apps']['http']['servers']['http']['routes']
        self.assertEqual(redirects[0]['match'], [{'host': ['a.example.com', 'z.example.com']}])
        self.assertEqual(redirects[0]['handle'][0]['status_code'], 308)

    def test_broken_fragment_preserves_previous_boot_configuration(self):
        self.write_site('a', 'a.example.com')
        self.assertEqual(self.run_renderer().returncode, 0)
        previous = (self.directory / 'caddy.json').read_bytes()
        (self.directory / 'sites' / 'a.json').write_text('{')
        self.assertNotEqual(self.run_renderer().returncode, 0)
        self.assertEqual((self.directory / 'caddy.json').read_bytes(), previous)

    def test_duplicate_domain_is_rejected_before_replacing_configuration(self):
        self.write_site('a', 'same.example.com')
        self.write_site('b', 'same.example.com')
        result = self.run_renderer()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('duplicate', result.stderr)
        self.assertFalse((self.directory / 'caddy.json').exists())

    def test_empty_server_keeps_socket_activation_and_persistent_storage(self):
        result = self.run_renderer()
        self.assertEqual(result.returncode, 0, result.stderr)
        servers = json.loads(result.stdout)['apps']['http']['servers']
        self.assertEqual(servers['http']['listen'], ['fd/3'])
        self.assertEqual(servers['https']['listen'], ['fd/4', 'fdgram/5'])
        self.assertEqual(servers['https']['routes'], [])
        self.assertEqual(servers['http']['routes'], [])


if __name__ == '__main__':
    unittest.main()
