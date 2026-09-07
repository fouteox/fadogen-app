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

if __name__ == '__main__':
    unittest.main()
