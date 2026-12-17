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


GOLDEN = Path(__file__).with_name('golden') / 'caddy-two-sites.json'
POLICY = {'subjects': ['a.example.com'], 'issuers': [{'module': 'acme', 'email': 'ops@example.com', 'challenges': {
    'dns': {'provider': {'name': 'cloudflare', 'api_token': '{file./etc/caddy/dns01/cloudflare/example.com.token}'}}}}]}


class RegisteredSiteTest(unittest.TestCase):
    """The layout of the deployment account: `caddy/` holds the route fragments,
    `sites/` the registrations, whose TLS policy and tunnel follow the
    published route."""

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        (self.root / 'caddy/sites').mkdir(parents=True)
        (self.root / 'sites').mkdir()
        (self.root / 'caddy/base.json').write_text(BASE.read_text())

    def run_renderer(self):
        return subprocess.run([sys.executable, str(RENDERER), '--directory', str(self.root / 'caddy')],
                              capture_output=True, text=True)

    def publish(self, name, host, port):
        route = {'match': [{'host': [host]}], 'handle': [{'handler': 'reverse_proxy', 'upstreams': [{'dial': f'127.0.0.1:{port}'}]}], 'terminal': True}
        (self.root / 'caddy/sites' / f'{name}.json').write_text(json.dumps(route))

    def register(self, name, host, tls=None, tunneled=False):
        registration = {'id': name, 'domain': host, 'ports': {'blue': 18080, 'green': 18081}}
        if tls is not None:
            registration['tls'] = tls
        if tunneled:
            registration['tunneled'] = True
        (self.root / 'sites' / f'{name}.json').write_text(json.dumps(registration))

    def publish_both(self):
        self.publish('a', 'a.example.com', 18080)
        self.publish('z', 'z.example.com', 18082)

    def test_sites_without_dns01_render_what_they_always_did(self):
        self.publish_both()
        self.assertEqual(self.run_renderer().stdout, GOLDEN.read_text())
        self.register('a', 'a.example.com')
        self.register('z', 'z.example.com')
        result = self.run_renderer()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, GOLDEN.read_text())

    def test_a_published_site_bound_to_dns01_adds_its_policy_only(self):
        self.publish_both()
        self.register('a', 'a.example.com', POLICY)
        self.register('z', 'z.example.com')
        result = self.run_renderer()
        self.assertEqual(result.returncode, 0, result.stderr)
        config = json.loads(result.stdout)
        self.assertEqual(config['apps'].pop('tls'), {'automation': {'policies': [POLICY]}})
        self.assertEqual(config, json.loads(GOLDEN.read_text()))

    def test_site_policies_come_before_the_policies_of_the_base(self):
        catch_all = {'issuers': [{'module': 'acme', 'ca': 'https://localhost:14000/dir'}]}
        base = json.loads(BASE.read_text())
        base['apps']['tls'] = {'automation': {'policies': [catch_all]}}
        (self.root / 'caddy/base.json').write_text(json.dumps(base))
        self.publish_both()
        self.register('a', 'a.example.com', POLICY)
        result = self.run_renderer()
        self.assertEqual(result.returncode, 0, result.stderr)
        # Caddy takes the first policy whose subjects match a name.
        self.assertEqual(json.loads(result.stdout)['apps']['tls'], {'automation': {'policies': [POLICY, catch_all]}})

    def test_a_policy_follows_its_published_route(self):
        self.publish('z', 'z.example.com', 18082)
        self.register('a', 'a.example.com', POLICY)
        result = self.run_renderer()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn('tls', json.loads(result.stdout)['apps'])

    def test_a_policy_for_another_hostname_than_its_route_is_refused(self):
        self.publish_both()
        self.register('z', 'z.example.com', POLICY)
        result = self.run_renderer()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('policy', result.stderr)

    def test_a_tunneled_site_leaves_the_public_ports_and_takes_no_certificate(self):
        self.publish_both()
        self.register('a', 'a.example.com', tunneled=True)
        self.register('z', 'z.example.com')
        result = self.run_renderer()
        self.assertEqual(result.returncode, 0, result.stderr)
        servers = json.loads(result.stdout)['apps']['http']['servers']
        def hosts(routes):
            return [host for route in routes for matcher in route['match'] for host in matcher['host']]
        self.assertEqual(hosts(servers['tunnel']['routes']), ['a.example.com'])
        self.assertEqual(servers['tunnel']['listen'], [':10080'])
        self.assertEqual(servers['tunnel']['automatic_https'], {'disable': True})
        self.assertEqual(hosts(servers['https']['routes']), ['z.example.com'])
        self.assertEqual(hosts(servers['http']['routes']), ['z.example.com'])

    def test_no_tunnel_listener_without_a_tunneled_site(self):
        self.publish_both()
        self.register('a', 'a.example.com')
        result = self.run_renderer()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn('tunnel', json.loads(result.stdout)['apps']['http']['servers'])

    def test_a_tunneled_site_with_a_certificate_policy_is_refused(self):
        self.publish_both()
        self.register('a', 'a.example.com', POLICY, tunneled=True)
        result = self.run_renderer()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('tunneled', result.stderr)

    def test_a_hostname_is_unique_across_exposed_and_tunneled_sites(self):
        self.publish('a', 'same.example.com', 18080)
        self.publish('z', 'same.example.com', 18082)
        self.register('a', 'same.example.com', tunneled=True)
        result = self.run_renderer()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('duplicate', result.stderr)


if __name__ == '__main__':
    unittest.main()
