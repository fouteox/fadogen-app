import importlib.util
import pathlib
import tempfile
import unittest

spec = importlib.util.spec_from_file_location('runtime', pathlib.Path(__file__).with_name('runtime.py'))
runtime = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runtime)

class DeploymentTests(unittest.TestCase):
    def test_rejects_mutable_or_injected_image_before_io(self):
        for image in ['ghcr.io/acme/app:latest', 'ghcr.io/acme/app:abc;id', 'docker.io/acme/app:' + 'a' * 40]:
            with self.assertRaises(ValueError):
                runtime.validate_image(image, 'ghcr.io/acme/app')

    def test_accepts_commit_image_and_recovery_digest_unchanged(self):
        for image in ['ghcr.io/acme/app:' + 'a' * 40, 'ghcr.io/acme/app@sha256:' + 'b' * 64]:
            self.assertEqual(runtime.validate_image(image, 'ghcr.io/acme/app'), image)


class FakeDeployment(runtime.Deployment):
    def __init__(self, home):
        super().__init__(home, {'id': 'demo', 'domain': 'app.example.com',
                               'repository': 'ghcr.io/acme/app', 'healthPath': '/ready',
                               'ports': {'blue': 18080, 'green': 18081},
                               'units': {color: '[Container]\nImage=SPIN_IMAGE_REFERENCE\n' for color in ['blue', 'green']}})
        self.calls = []
        self.fail_health = False
        self.reload_failures = 0
        self.serving = None

    def run(self, *args, **kwargs):
        self.calls.append(args)
        return ''

    def health(self, color):
        if self.fail_health and color != self.active():
            raise RuntimeError('not ready')

    def read_configurations(self):
        import copy
        route = runtime.json.loads(self.fragment.read_text()) if self.fragment.exists() else None
        intended = {'apps': {'http': {'servers': {'https': {'routes': [route] if route else []}}}}}
        current = copy.deepcopy(intended)
        if self.serving and route:
            current['apps']['http']['servers']['https']['routes'][0]['handle'][0]['upstreams'][0]['dial'] = '127.0.0.1:' + str(self.site['ports'][self.serving])
        if self.serving is None:
            current['apps']['http']['servers']['https']['routes'] = []
        return intended, current

    def reload(self):
        if self.reload_failures and (self.active() != self.serving or getattr(self, 'restoring', False)):
            self.restoring = True
            self.reload_failures -= 1
            raise RuntimeError('reload failed')
        self.serving = self.active()

    def drain(self, color):
        self.calls.append(('drain', color))


class FailureAndRollbackTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.deploy = FakeDeployment(self.directory.name)
        self.first = 'ghcr.io/acme/app:' + 'a' * 40
        self.second = 'ghcr.io/acme/app:' + 'b' * 40
        self.deploy.deploy(self.first)
        self.deploy.calls.clear()

    def test_failed_readiness_preserves_traffic_and_boot(self):
        self.deploy.fail_health = True
        with self.assertRaisesRegex(RuntimeError, 'not ready'):
            self.deploy.deploy(self.second)
        self.assertEqual(self.deploy.serving, 'blue')
        self.assertEqual(self.deploy.active(), 'blue')
        self.assertIn('WantedBy=default.target', self.deploy.unit('blue').read_text())
        self.assertNotIn('WantedBy', self.deploy.unit('green').read_text())
        self.assertNotIn(('systemctl', '--user', 'stop', 'spin-demo-blue.service'), self.deploy.calls)

    def test_rejected_reload_restores_disk_runtime_and_boot(self):
        self.deploy.reload_failures = 1
        with self.assertRaisesRegex(RuntimeError, 'reload failed'):
            self.deploy.deploy(self.second)
        self.assertEqual(self.deploy.active(), 'blue')
        self.assertEqual(self.deploy.serving, 'blue')
        self.assertNotIn('WantedBy', self.deploy.unit('green').read_text())

    def test_uncertain_restoration_keeps_both_colours_running_and_bootable(self):
        self.deploy.reload_failures = 2
        with self.assertRaises(RuntimeError):
            self.deploy.deploy(self.second)
        for color in ['blue', 'green']:
            self.assertIn('WantedBy', self.deploy.unit(color).read_text())
            self.assertNotIn(('systemctl', '--user', 'stop', 'spin-demo-' + color + '.service'), self.deploy.calls)

    def test_rollback_reuses_the_previous_exact_image_and_gates_it(self):
        result = self.deploy.deploy(self.second)
        self.assertEqual(result['previousImage'], self.first)
        self.assertEqual(self.deploy.serving, 'green')
        result = self.deploy.deploy(self.deploy.image('blue'))
        self.assertEqual(result['image'], self.first)
        self.assertEqual(self.deploy.serving, 'blue')
        self.assertIn(('drain', 'green'), self.deploy.calls)

class InterruptedDeploymentTests(unittest.TestCase):
    setUp = FailureAndRollbackTests.setUp
    def test_retry_reconciles_disk_to_proxy_before_restarting_passive(self):
        self.deploy.deploy(self.second)
        self.deploy.serving = 'blue'  # Disk committed, /load was interrupted.
        original_run = self.deploy.run
        def observe(*args, **kwargs):
            if args[:3] == ('systemctl', '--user', 'restart'):
                self.assertEqual(self.deploy.serving, 'green')
            return original_run(*args, **kwargs)
        self.deploy.run = observe
        self.deploy.deploy('ghcr.io/acme/app:' + 'c' * 40)

    def test_failed_candidate_does_not_replace_successful_rollback_image(self):
        self.deploy.deploy(self.second)
        self.deploy.fail_health = True
        with self.assertRaises(RuntimeError):
            self.deploy.deploy('ghcr.io/acme/app:' + 'c' * 40)
        self.assertEqual(self.deploy.previous_image(), self.first)

class RepeatedReleaseTests(unittest.TestCase):
    setUp = FailureAndRollbackTests.setUp

    def test_redeploying_active_image_preserves_rollback_and_does_not_restart(self):
        self.deploy.deploy(self.second)
        self.deploy.calls.clear()
        self.deploy.deploy(self.second)
        self.assertEqual(self.deploy.previous_image(), self.first)
        self.assertFalse(any(call[:3] == ('systemctl', '--user', 'restart') for call in self.deploy.calls))

class RegistrationAndRecoveryTests(unittest.TestCase):
    setUp = FailureAndRollbackTests.setUp

    def test_repeated_image_completes_interrupted_drain(self):
        self.deploy.deploy(self.second)
        self.deploy.write_unit('blue', self.first, True)
        self.deploy.calls.clear()
        self.deploy.deploy(self.second)
        self.assertNotIn('WantedBy', self.deploy.unit('blue').read_text())
        self.assertIn(('systemctl', '--user', 'stop', 'spin-demo-blue.service'), self.deploy.calls)

    def test_registering_another_site_ignores_history_and_staging_files(self):
        proposed = dict(self.deploy.site, id='other', domain='other.example.com', ports={'blue': 18180, 'green': 18181})
        staged = self.deploy.root / 'sites/.pending-test.json'
        runtime.atomic_write(staged, runtime.json.dumps(proposed))
        runtime.register_site(self.deploy.root, 'other', staged)
        self.assertTrue((self.deploy.root / 'sites/other.json').exists())

class ReadinessProbeTests(unittest.TestCase):
    def test_redirect_never_contacts_its_target(self):
        from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
        import threading
        hits = []
        class Handler(BaseHTTPRequestHandler):
            def do_GET(self):
                hits.append(self.path)
                if self.path == '/ready':
                    self.send_response(302)
                    self.send_header('Location', '/target')
                else:
                    self.send_response(200)
                self.end_headers()
            def log_message(self, *args):
                pass
        with ThreadingHTTPServer(('127.0.0.1', 0), Handler) as server:
            worker = threading.Thread(target=server.serve_forever, daemon=True)
            worker.start()
            try:
                self.assertFalse(runtime.is_ready('http://127.0.0.1:' + str(server.server_port) + '/ready', 'example.com'))
                self.assertEqual(hits, ['/ready'])
            finally:
                server.shutdown()
                worker.join()


class ReconciliationTests(unittest.TestCase):
    setUp = FailureAndRollbackTests.setUp

    def test_unhealthy_serving_app_can_be_replaced_when_disk_and_proxy_agree(self):
        old_health = self.deploy.health
        def health(color):
            if color == 'blue':
                raise RuntimeError('active is unhealthy')
            old_health(color)
        self.deploy.health = health
        self.deploy.deploy(self.second)
        self.assertEqual(self.deploy.serving, 'green')

    def test_unknown_runtime_configuration_never_restarts_a_colour(self):
        def unknown():
            raise RuntimeError('runtime unavailable')
        self.deploy.read_configurations = unknown
        with self.assertRaisesRegex(RuntimeError, 'runtime unavailable'):
            self.deploy.deploy(self.second)
        self.assertFalse(any(call[:3] == ('systemctl', '--user', 'restart') for call in self.deploy.calls))

    def test_other_divergent_site_is_gated_before_global_reload(self):
        other = dict(self.deploy.site, id='other', domain='other.example.com', ports={'blue': 18180, 'green': 18181})
        runtime.atomic_write(self.deploy.root / 'sites/other.json', runtime.json.dumps(other))
        expected = {'apps': {'http': {'servers': {'https': {'routes': [{
            'match': [{'host': ['other.example.com']}], 'handle': [{'handler': 'reverse_proxy', 'upstreams': [{'dial': '127.0.0.1:18181'}]}]
        }]}}}}}
        self.deploy.read_configurations = lambda: (expected, {})
        gates = []
        def unavailable(site, color):
            gates.append((site['id'], color))
            raise RuntimeError('other is unhealthy')
        self.deploy.gate_site = unavailable
        with self.assertRaisesRegex(RuntimeError, 'other is unhealthy'):
            self.deploy.deploy(self.second)
        self.assertEqual(gates, [('other', 'green')])
        self.assertEqual(self.deploy.serving, 'blue')
        self.assertFalse(any(call[:3] == ('systemctl', '--user', 'restart') for call in self.deploy.calls))


class ReconciliationBoundaryTests(unittest.TestCase):
    setUp = FailureAndRollbackTests.setUp

    def test_same_unhealthy_image_does_not_report_success_or_retire_another_colour(self):
        def unhealthy(color):
            raise RuntimeError('not healthy')
        self.deploy.health = unhealthy
        with self.assertRaisesRegex(RuntimeError, 'not healthy'):
            self.deploy.deploy(self.first)
        self.assertFalse(any(call[:3] == ('systemctl', '--user', 'stop') for call in self.deploy.calls))

    def test_unrelated_missing_fragment_is_not_removed_by_a_global_reload(self):
        actual = {'apps': {'http': {'servers': {'https': {'routes': [{'match': [{'host': ['other.example.com']}]}]}}}}}
        self.deploy.read_configurations = lambda: ({}, actual)
        with self.assertRaisesRegex(RuntimeError, 'missing deposited route'):
            self.deploy.deploy(self.second)
        self.assertEqual(self.deploy.serving, 'blue')

    def test_first_deploy_also_requires_known_global_proxy_state(self):
        fresh = FakeDeployment(runtime.Path(self.directory.name) / 'fresh')
        def unknown():
            raise RuntimeError('unknown global state')
        fresh.read_configurations = unknown
        with self.assertRaisesRegex(RuntimeError, 'unknown global state'):
            fresh.deploy(self.first)
        self.assertEqual(fresh.calls, [])


class ExplicitRecoveryTests(unittest.TestCase):
    setUp = FailureAndRollbackTests.setUp

    def test_rollback_recovers_healthy_serving_colour_from_unhealthy_unloaded_fragment(self):
        self.deploy.deploy(self.second)
        self.deploy.serving = 'blue'
        self.deploy.calls.clear()
        def health(color):
            if color == 'green':
                raise RuntimeError('failed candidate')
        self.deploy.health = health
        result = self.deploy.rollback()
        self.assertEqual(result['image'], self.first)
        self.assertEqual(self.deploy.active(), 'blue')
        self.assertEqual(self.deploy.serving, 'blue')
        self.assertIn('WantedBy', self.deploy.unit('blue').read_text())
        self.assertNotIn('WantedBy', self.deploy.unit('green').read_text())
        self.assertNotIn(('systemctl', '--user', 'stop', 'spin-demo-blue.service'), self.deploy.calls)

    def test_first_fragment_is_gated_and_loaded_when_proxy_has_no_site_yet(self):
        fresh = FakeDeployment(runtime.Path(self.directory.name) / 'fresh')
        fresh.write_unit('blue', self.first, True)
        route = {'match': [{'host': [fresh.site['domain']]}], 'handle': [{'handler': 'reverse_proxy', 'upstreams': [{'dial': '127.0.0.1:18080'}]}], 'terminal': True}
        runtime.atomic_write(fresh.fragment, runtime.json.dumps(route))
        fresh.fail_health = True
        called = []
        def health(color):
            called.append(color)
        fresh.health = health
        fresh.reconcile()
        self.assertEqual(called, ['blue'])
        self.assertEqual(fresh.serving, 'blue')


class RegistrationRetryTests(unittest.TestCase):
    setUp = FailureAndRollbackTests.setUp

    def test_corrected_unpublished_registration_can_replace_the_failed_contract(self):
        original = dict(self.deploy.site, id='pending', domain='pending.example.com', ports={'blue': 18280, 'green': 18281})
        runtime.atomic_write(self.deploy.root / 'sites/pending.json', runtime.json.dumps(original))
        corrected = dict(original, healthPath='/actual-ready')
        staged = self.deploy.root / 'sites/.pending-corrected.json'
        runtime.atomic_write(staged, runtime.json.dumps(corrected))
        recovered = []
        runtime.register_site(self.deploy.root, 'pending', staged, lambda site: recovered.append(site))
        self.assertEqual(recovered, [original])
        self.assertEqual(runtime.json.loads((self.deploy.root / 'sites/pending.json').read_text()), corrected)

    def test_failed_new_site_releases_registration_after_proving_no_live_route(self):
        fresh = FakeDeployment(runtime.Path(self.directory.name) / 'fresh')
        runtime.atomic_write(fresh.root / 'sites/demo.json', runtime.json.dumps(fresh.site))
        fresh.write_unit('blue', self.first, False)
        fresh.discard_unpublished()
        self.assertFalse((fresh.root / 'sites/demo.json').exists())
        self.assertFalse(fresh.unit('blue').exists())

    def test_unknown_proxy_state_keeps_the_pending_registration(self):
        fresh = FakeDeployment(runtime.Path(self.directory.name) / 'fresh')
        runtime.atomic_write(fresh.root / 'sites/demo.json', runtime.json.dumps(fresh.site))
        def unknown():
            raise RuntimeError('unknown')
        fresh.read_configurations = unknown
        with self.assertRaises(RuntimeError):
            fresh.discard_unpublished()
        self.assertTrue((fresh.root / 'sites/demo.json').exists())

class ExecutorUpgradeTests(unittest.TestCase):
    def test_app_runtime_atomically_refreshes_existing_ci_executor(self):
        with tempfile.TemporaryDirectory() as directory:
            home = runtime.Path(directory)
            target = home / '.local/bin/spin-site-deploy'
            runtime.atomic_write(target, 'old executor')
            source = home / 'uploaded.py'
            source.write_text('new executor')
            runtime.refresh_executor(home, source)
            self.assertEqual(target.read_text(), 'new executor')
            self.assertEqual(target.stat().st_mode & 0o777, 0o700)

class QueueTests(unittest.TestCase):
    def test_competing_deployment_waits_until_current_lock_is_released(self):
        import threading
        with tempfile.NamedTemporaryFile() as first:
            with open(first.name, 'a') as second:
                runtime.fcntl.flock(first, runtime.fcntl.LOCK_EX)
                released = threading.Event()
                def release():
                    runtime.time.sleep(0.05)
                    runtime.fcntl.flock(first, runtime.fcntl.LOCK_UN)
                    released.set()
                worker = threading.Thread(target=release)
                worker.start()
                try:
                    runtime.acquire_lock(second, timeout=1)
                    self.assertTrue(released.is_set())
                finally:
                    worker.join()


class RuntimeEntrypointTests(unittest.TestCase):
    def test_failed_first_attempt_releases_its_registration_from_the_entrypoint(self):
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as directory:
            fake = FakeDeployment(directory)
            fake.fail_health = True
            staged = fake.home / 'request.json'
            runtime.atomic_write(staged, runtime.json.dumps(fake.site))
            with patch.object(runtime.Path, 'home', return_value=fake.home), patch.object(runtime, 'Deployment', return_value=fake), patch.object(runtime.sys, 'argv', ['spin', 'demo', 'ghcr.io/acme/app:' + 'a' * 40, str(staged)]):
                with self.assertRaisesRegex(RuntimeError, 'not ready'):
                    runtime.main()
            self.assertFalse((fake.root / 'sites/demo.json').exists())
            self.assertFalse(fake.unit('blue').exists())
            self.assertTrue((fake.home / '.local/bin/spin-site-deploy').exists())

    def test_lock_timeout_is_bounded_and_does_not_steal_lock(self):
        with tempfile.NamedTemporaryFile() as first, open(first.name, 'a') as second:
            runtime.fcntl.flock(first, runtime.fcntl.LOCK_EX)
            with self.assertRaisesRegex(RuntimeError, 'server lock'):
                runtime.acquire_lock(second, timeout=0.01)
            with self.assertRaises(BlockingIOError):
                runtime.fcntl.flock(second, runtime.fcntl.LOCK_EX | runtime.fcntl.LOCK_NB)

if __name__ == '__main__':
    unittest.main()
