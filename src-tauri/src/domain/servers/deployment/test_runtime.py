import importlib.util
import pathlib
import tempfile
import unittest

spec = importlib.util.spec_from_file_location('runtime', pathlib.Path(__file__).with_name('runtime.py'))
runtime = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runtime)

class SiteRoutesTests(unittest.TestCase):
    def test_site_routes_cover_exposed_and_tunneled_sites(self):
        exposed = {'match': [{'host': ['a.example.com']}]}
        tunneled = {'match': [{'host': ['b.example.com']}]}
        configuration = {'apps': {'http': {'servers': {
            'http': {'routes': [{'match': [{'host': ['a.example.com']}], 'handle': []}]},
            'https': {'routes': [exposed]},
            'tunnel': {'routes': [tunneled]},
        }}}}
        self.assertEqual(runtime.site_routes(configuration), [exposed, tunneled])
        self.assertEqual(runtime.site_routes({}), [])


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
                               'units': {color: '[Container]\nImage=FADOGEN_IMAGE_REFERENCE\n' for color in ['blue', 'green']}})
        self.calls = []
        self.fail_health = False
        self.images = set()
        self.reload_failures = 0
        self.serving = None

    def run(self, *args, **kwargs):
        self.calls.append(args)
        if args[:2] == ('podman', 'pull'):
            self.images.add(args[2])
        elif args[:2] == ('podman', 'images'):
            return runtime.json.dumps([{'Id': name, 'Names': [name], 'RepoDigests': []} for name in sorted(self.images)])
        elif args[:2] == ('podman', 'rmi'):
            self.images -= set(args[2:])
        return ''

    def health(self, color):
        if self.fail_health and color != self.active():
            raise RuntimeError('not ready')

    def read_configurations(self):
        import copy
        route = runtime.json.loads(self.fragment.read_text()) if self.fragment.exists() else None
        intended = {'apps': {'http': {'servers': {'https': {'routes': [route] if route else []}}}}}
        current = copy.deepcopy(intended)
        current['apps']['http']['servers']['https']['routes'] = [self.route(self.serving)] if self.serving else []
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
        self.assertNotIn(('systemctl', '--user', 'stop', 'fadogen-demo-blue.service'), self.deploy.calls)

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
            self.assertNotIn(('systemctl', '--user', 'stop', 'fadogen-demo-' + color + '.service'), self.deploy.calls)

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

class StreamCloseDelayTests(unittest.TestCase):
    def test_every_site_route_keeps_streams_open_until_the_drain_deadline(self):
        from unittest.mock import patch
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        deployment = FakeDeployment(directory.name)
        # The old colour keeps an established connection the whole time.
        deployment.run = lambda *args, **kwargs: 'ESTAB 0 0 127.0.0.1:18080 127.0.0.1:40000\n'
        clock = [0.0]
        def sleep(seconds):
            clock[0] += seconds
        with patch.object(runtime.time, 'monotonic', lambda: clock[0]), \
                patch.object(runtime.time, 'sleep', sleep), \
                patch.object(runtime.sys, 'stderr'):
            runtime.Deployment.drain(deployment, 'blue')
        for color in deployment.site['ports']:
            handler = deployment.route(color)['handle'][0]
            self.assertEqual(handler['handler'], 'reverse_proxy')
            delay = handler.get('stream_close_delay', '0s')
            self.assertRegex(delay, r'^[0-9]+s$')
            self.assertEqual(int(delay[:-1]), clock[0], 'a reload must keep streams open until the drain deadline')


class RegistrationAndRecoveryTests(unittest.TestCase):
    setUp = FailureAndRollbackTests.setUp

    def test_repeated_image_completes_interrupted_drain(self):
        self.deploy.deploy(self.second)
        self.deploy.write_unit('blue', self.first, True)
        self.deploy.calls.clear()
        self.deploy.deploy(self.second)
        self.assertNotIn('WantedBy', self.deploy.unit('blue').read_text())
        self.assertIn(('systemctl', '--user', 'stop', 'fadogen-demo-blue.service'), self.deploy.calls)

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
        self.assertNotIn(('systemctl', '--user', 'stop', 'fadogen-demo-blue.service'), self.deploy.calls)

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


def release(letter):
    return 'ghcr.io/acme/app:' + letter * 40


class StaleImageTests(unittest.TestCase):
    REPOSITORY = 'ghcr.io/acme/app'

    def stale(self, images, kept=()):
        return runtime.stale_images(images, self.REPOSITORY, set(kept))

    def test_only_unreferenced_images_of_the_repository_are_stale(self):
        images = [{'Id': letter, 'Names': [name], 'RepoDigests': []} for letter, name in [
            ('1', release('a')), ('2', release('b')), ('3', 'ghcr.io/acme/app-other:' + 'c' * 40),
            ('4', 'docker.io/library/debian:13')]]
        images.append({'Id': '5', 'Names': None, 'RepoDigests': None})
        self.assertEqual(self.stale(images, [release('b')]), [release('a')])

    def test_a_kept_build_only_loses_its_other_tags(self):
        # Podman lists an image once per name.
        image = {'Id': '1', 'Names': [release('a'), release('b')], 'RepoDigests': []}
        self.assertEqual(self.stale([image, image], [release('b')]), [release('a')])

    def test_an_image_deployed_by_digest_is_known_by_it(self):
        digest = self.REPOSITORY + '@sha256:' + 'd' * 64
        image = {'Id': '1', 'Names': None, 'RepoDigests': [digest]}
        self.assertEqual(self.stale([image]), ['1'])
        self.assertEqual(self.stale([image], [digest]), [])
        tagged = {'Id': '1', 'Names': [release('a')], 'RepoDigests': [digest]}
        self.assertEqual(self.stale([tagged], [digest]), [])


class ImageRetentionTests(unittest.TestCase):
    setUp = FailureAndRollbackTests.setUp

    def register(self, deployment):
        runtime.atomic_write(deployment.root / 'sites' / (deployment.site['id'] + '.json'),
                             runtime.json.dumps(deployment.site))

    def test_a_site_keeps_its_release_and_the_one_it_rolls_back_to(self):
        self.register(self.deploy)
        for letter in 'bcd':
            self.deploy.deploy(release(letter))
        self.assertEqual(self.deploy.images, {release('c'), release('d')})
        self.assertEqual(self.deploy.previous_image(), release('c'))
        self.assertLessEqual(len(runtime.json.loads(self.deploy.history.read_text())), 2)

    def test_a_failed_candidate_costs_neither_release(self):
        self.register(self.deploy)
        self.deploy.deploy(release('b'))
        self.deploy.fail_health = True
        with self.assertRaisesRegex(RuntimeError, 'not ready'):
            self.deploy.deploy(release('c'))
        self.assertLessEqual({release('a'), release('b')}, self.deploy.images)
        self.deploy.fail_health = False
        self.assertEqual(self.deploy.rollback()['image'], release('a'))

    def test_another_site_of_the_repository_keeps_its_images(self):
        self.register(self.deploy)
        other = runtime.Deployment(self.deploy.home, dict(
            self.deploy.site, id='other', domain='other.example.com', ports={'blue': 18180, 'green': 18181}))
        self.register(other)
        other.write_unit('blue', release('e'), True)
        # Its retired colour ran a candidate that failed: only the history
        # still names the release it rolls back to.
        other.write_unit('green', release('f'), False)
        runtime.atomic_write(other.fragment, runtime.json.dumps(other.route('blue')))
        runtime.atomic_write(other.history, runtime.json.dumps({release('e'): release('9')}))
        self.deploy.images |= {release(letter) for letter in 'ef98'}
        self.deploy.deploy(release('b'))
        self.assertEqual(self.deploy.images, {release(letter) for letter in 'abef9'})

    def test_removing_a_site_frees_its_images(self):
        self.register(self.deploy)
        self.deploy.deploy(release('b'))
        self.deploy.remove()
        self.assertEqual(self.deploy.images, set())

    def test_an_image_podman_keeps_never_fails_a_successful_deployment(self):
        original = self.deploy.run
        def refuse(*args, **kwargs):
            if args[:2] == ('podman', 'rmi'):
                raise RuntimeError('image is in use')
            return original(*args, **kwargs)
        self.deploy.run = refuse
        for letter in 'bc':
            result = self.deploy.deploy(release(letter))
        self.assertEqual(result['image'], release('c'))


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
            target = home / '.local/bin/fadogen-site-deploy'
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
    def invoke(self, fake, *arguments, command=None):
        import contextlib
        import io
        from unittest.mock import patch
        environment = {} if command is None else {'SSH_ORIGINAL_COMMAND': command}
        output = io.StringIO()
        with patch.object(runtime.Path, 'home', return_value=fake.home), \
                patch.object(runtime, 'Deployment', return_value=fake), \
                patch.object(runtime.sys, 'argv', ['fadogen', *arguments]), \
                patch.dict(runtime.os.environ, environment, clear=True), contextlib.redirect_stdout(output):
            runtime.main()
        return runtime.json.loads(output.getvalue())

    def stage(self, fake, **changes):
        staged = fake.home / 'request.json'
        runtime.atomic_write(staged, runtime.json.dumps(dict(fake.site, **changes)))
        return str(staged)

    def test_a_registered_site_waits_for_the_first_deployment_of_its_workflow(self):
        with tempfile.TemporaryDirectory() as directory:
            fake = FakeDeployment(directory)
            self.assertIsNone(self.invoke(fake, 'demo', 'register', self.stage(fake)))
            self.assertEqual([call for call in fake.calls if call[0] == 'podman'], [])
            self.assertEqual(self.invoke(fake, 'list')[0]['active'], 'pending')
            # A release that fails leaves the site ready for the next push.
            fake.fail_health = True
            with self.assertRaisesRegex(RuntimeError, 'not ready'):
                self.invoke(fake, '--locked', 'demo', command='ghcr.io/acme/app:' + 'a' * 40)
            self.assertFalse(fake.unit('blue').exists())
            fake.fail_health = False
            deployed = self.invoke(fake, '--locked', 'demo', command='ghcr.io/acme/app:' + 'b' * 40)
            self.assertEqual(deployed['active'], 'blue')

    def test_registering_a_published_site_again_leaves_what_it_serves(self):
        with tempfile.TemporaryDirectory() as directory:
            fake = FakeDeployment(directory)
            self.invoke(fake, 'demo', 'register', self.stage(fake))
            self.invoke(fake, 'demo', 'ghcr.io/acme/app:' + 'a' * 40)
            before = (fake.root / 'sites/demo.json').read_text()
            staged = self.stage(fake, healthPath='/other')
            self.invoke(fake, 'demo', 'register', staged)
            self.assertEqual((fake.root / 'sites/demo.json').read_text(), before)
            self.assertFalse(runtime.Path(staged).exists())

    def test_the_workflow_key_never_registers_a_site(self):
        with tempfile.TemporaryDirectory() as directory:
            fake = FakeDeployment(directory)
            self.invoke(fake, 'demo', 'register', self.stage(fake))
            for command in ['register', 'register ' + self.stage(fake)]:
                with self.assertRaises(ValueError):
                    self.invoke(fake, '--locked', 'demo', command=command)

    def test_failed_first_attempt_keeps_its_registration_from_the_entrypoint(self):
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as directory:
            fake = FakeDeployment(directory)
            fake.fail_health = True
            staged = fake.home / 'request.json'
            runtime.atomic_write(staged, runtime.json.dumps(fake.site))
            with patch.object(runtime.Path, 'home', return_value=fake.home), patch.object(runtime, 'Deployment', return_value=fake), patch.object(runtime.sys, 'argv', ['fadogen', 'demo', 'ghcr.io/acme/app:' + 'a' * 40, str(staged)]):
                with self.assertRaisesRegex(RuntimeError, 'not ready'):
                    runtime.main()
            self.assertTrue((fake.root / 'sites/demo.json').exists())
            self.assertFalse(fake.unit('blue').exists())
            self.assertTrue((fake.home / '.local/bin/fadogen-site-deploy').exists())

    def test_lock_timeout_is_bounded_and_does_not_steal_lock(self):
        with tempfile.NamedTemporaryFile() as first, open(first.name, 'a') as second:
            runtime.fcntl.flock(first, runtime.fcntl.LOCK_EX)
            with self.assertRaisesRegex(RuntimeError, 'server lock'):
                runtime.acquire_lock(second, timeout=0.01)
            with self.assertRaises(BlockingIOError):
                runtime.fcntl.flock(second, runtime.fcntl.LOCK_EX | runtime.fcntl.LOCK_NB)

class SiteRemovalTests(unittest.TestCase):
    def setUp(self):
        FailureAndRollbackTests.setUp(self)
        self.deploy.deploy(self.second)
        self.registration = self.deploy.root / 'sites/demo.json'
        runtime.atomic_write(self.registration, runtime.json.dumps(self.deploy.site))
        self.marker = self.deploy.root / 'sites/.removing-demo'
        self.keys = self.deploy.home / '.ssh/authorized_keys'
        self.unrelated_keys = (
            "# team access\nssh-ed25519 AAAAADMIN admin's key\n"
            'ssh-ed25519 AAAAUNMANAGED fadogen-site:demo\n'
            'restrict,command="/usr/bin/flock -w 300 /home/deploy/.config/fadogen/deployment.lock python3 /home/deploy/.local/bin/fadogen-site-deploy --locked other" ssh-ed25519 AAAAOTHER fadogen-site:other\n'
        )
        self.site_key = 'restrict,command="/usr/bin/flock -w 300 /home/deploy/.config/fadogen/deployment.lock python3 /home/deploy/.local/bin/fadogen-site-deploy --locked demo" ssh-ed25519 AAAADEMO fadogen-site:demo\n'
        runtime.atomic_write(self.keys, self.unrelated_keys + self.site_key)
        self.deploy.calls.clear()

    def stopped(self):
        return [call[3] for call in self.deploy.calls if call[:3] == ('systemctl', '--user', 'stop')]

    def assert_removed(self):
        self.assertIsNone(self.deploy.serving)
        for path in [self.registration, self.marker, self.deploy.fragment, self.deploy.history,
                     self.deploy.unit('blue'), self.deploy.unit('green')]:
            self.assertFalse(path.exists(), str(path))
        self.assertEqual(self.keys.read_text(), self.unrelated_keys)
        self.assertEqual(self.keys.stat().st_mode & 0o777, 0o600)

    def test_removal_releases_only_this_site_after_the_proxy_stops_routing_to_it(self):
        other_unit = self.deploy.units / 'fadogen-other-blue.container'
        runtime.atomic_write(other_unit, 'other site unit')
        certificate = self.deploy.root / 'caddy/certificate-fixture'
        runtime.atomic_write(certificate, 'shared certificate state')
        original_run = self.deploy.run
        def observe(*args, **kwargs):
            if args[:3] == ('systemctl', '--user', 'stop'):
                self.assertIsNone(self.deploy.serving)
                self.assertTrue(self.marker.exists())
                self.assertNotIn(self.site_key, self.keys.read_text())
            return original_run(*args, **kwargs)
        self.deploy.run = observe
        self.deploy.remove()
        self.assert_removed()
        self.assertEqual(set(self.stopped()), {'fadogen-demo-blue.service', 'fadogen-demo-green.service'})
        self.assertEqual(other_unit.read_text(), 'other site unit')
        self.assertEqual(certificate.read_text(), 'shared certificate state')
        self.assertFalse(any(call[:3] == ('systemctl', '--user', 'restart') for call in self.deploy.calls))
        self.assertFalse(any(call[:2] == ('podman', 'pull') for call in self.deploy.calls))

    def test_failed_reload_retains_registration_and_running_colours_then_retry_converges(self):
        self.deploy.reload_failures = 1
        with self.assertRaisesRegex(RuntimeError, 'reload failed'):
            self.deploy.remove()
        self.assertTrue(self.marker.exists())
        self.assertTrue(self.registration.exists())
        self.assertFalse(self.deploy.fragment.exists())
        self.assertEqual(self.deploy.serving, 'green')
        self.assertEqual(self.stopped(), [])
        self.assertIn('WantedBy', self.deploy.unit('green').read_text())
        self.assertEqual(self.keys.read_text(), self.unrelated_keys)
        for operation in [lambda: self.deploy.deploy(self.first), self.deploy.rollback]:
            with self.assertRaisesRegex(RuntimeError, 'removal'):
                operation()
        self.deploy.remove()
        self.assert_removed()

    def test_unknown_proxy_state_never_stops_colours_or_releases_registration(self):
        def disconnected():
            raise RuntimeError('proxy unavailable')
        self.deploy.read_configurations = disconnected
        with self.assertRaisesRegex(RuntimeError, 'proxy unavailable'):
            self.deploy.remove()
        self.assertEqual(self.stopped(), [])
        self.assertTrue(self.registration.exists())
        self.assertTrue(self.marker.exists())

    def test_successful_reload_without_observed_route_removal_does_not_stop_colours(self):
        self.deploy.reload = lambda: None
        with self.assertRaisesRegex(RuntimeError, 'still serves'):
            self.deploy.remove()
        self.assertEqual(self.stopped(), [])
        self.assertTrue(self.registration.exists())

    def test_missing_unrelated_fragment_blocks_reload_and_removal(self):
        read = self.deploy.read_configurations
        other_route = {'match': [{'host': ['other.example.com']}], 'handle': []}
        def configurations():
            intended, current = read()
            current['apps']['http']['servers']['https']['routes'].append(other_route)
            return intended, current
        self.deploy.read_configurations = configurations
        with self.assertRaisesRegex(RuntimeError, 'Another site'):
            self.deploy.remove()
        self.assertEqual(self.deploy.serving, 'green')
        self.assertEqual(self.stopped(), [])

    def test_interrupted_stop_resumes_without_recreating_the_removed_colour(self):
        original_run = self.deploy.run
        def fail_stop(*args, **kwargs):
            if args == ('systemctl', '--user', 'stop', 'fadogen-demo-green.service'):
                raise RuntimeError('stop interrupted')
            return original_run(*args, **kwargs)
        self.deploy.run = fail_stop
        with self.assertRaisesRegex(RuntimeError, 'stop interrupted'):
            self.deploy.remove()
        self.assertFalse(self.deploy.unit('blue').exists())
        self.assertTrue(self.deploy.unit('green').exists())
        self.assertTrue(self.registration.exists())
        self.deploy.run = original_run
        self.deploy.remove()
        self.assert_removed()

    def test_retired_identity_cannot_be_recreated_by_an_offline_device(self):
        self.deploy.remove()
        staged = self.deploy.root / 'staged.json'
        staged.write_text(runtime.json.dumps(self.deploy.site))
        with self.assertRaisesRegex(RuntimeError, 'remov'):
            runtime.register_site(self.deploy.root, 'demo', staged)
        with self.assertRaisesRegex(RuntimeError, 'remov'):
            self.deploy.deploy(self.first)

    def test_removing_site_cannot_be_relinked(self):
        runtime.atomic_write(self.marker, '')
        staged = self.deploy.home / 'request.json'
        runtime.atomic_write(staged, self.registration.read_text())
        with self.assertRaisesRegex(RuntimeError, 'removal'):
            runtime.register_site(self.deploy.root, 'demo', staged, lambda _: self.fail('Must not relink'))

    def invoke(self, arguments, environment=None):
        import contextlib
        import io
        from unittest.mock import patch
        output = io.StringIO()
        with patch.object(runtime.Path, 'home', return_value=self.deploy.home), \
                patch.object(runtime, 'Deployment', return_value=self.deploy), \
                patch.object(runtime.sys, 'argv', ['fadogen', *arguments]), \
                patch.dict(runtime.os.environ, environment or {}, clear=True), contextlib.redirect_stdout(output):
            runtime.main()
        return runtime.json.loads(output.getvalue())

    def test_pending_removal_is_visible_and_cli_removal_is_idempotent(self):
        self.deploy.reload_failures = 1
        with self.assertRaisesRegex(RuntimeError, 'reload failed'):
            self.invoke(['demo', 'remove'])
        self.assertEqual(self.invoke(['list'])[0]['active'], 'removing')
        self.invoke(['demo', 'remove'])
        self.invoke(['demo', 'remove'])
        self.assert_removed()
        self.assertEqual(self.invoke(['list']), [])

    def test_restricted_ci_key_cannot_remove_a_site(self):
        for arguments in [['demo'], ['--locked', 'demo']]:
            with self.assertRaisesRegex(ValueError, 'Expected this site repository'):
                self.invoke(arguments, {'SSH_ORIGINAL_COMMAND': 'remove'})
        self.assertFalse(self.marker.exists())
        self.assertTrue(self.registration.exists())
        self.assertEqual(self.deploy.serving, 'green')

    def test_retry_after_interrupted_registration_cleanup_removes_the_remaining_intent(self):
        from unittest.mock import patch
        unlink = runtime.durable_unlink
        def interrupt(path):
            unlink(path)
            if path == self.registration:
                raise InterruptedError('connection lost after registration removal')
        with patch.object(runtime, 'durable_unlink', side_effect=interrupt):
            with self.assertRaises(InterruptedError):
                self.invoke(['demo', 'remove'])
        self.assertTrue(self.marker.exists())
        self.assertFalse(self.registration.exists())
        status = self.invoke(['list'])
        self.assertEqual([(site['id'], site['active']) for site in status], [('demo', 'removing')])
        self.invoke(['demo', 'remove'])
        self.assert_removed()

    def test_failed_key_revocation_does_not_unpublish_or_stop_the_site(self):
        from unittest.mock import patch
        write = runtime.atomic_write
        def fail_keys(path, content, **kwargs):
            if path == self.keys:
                raise OSError('cannot persist keys')
            return write(path, content, **kwargs)
        with patch.object(runtime, 'atomic_write', side_effect=fail_keys):
            with self.assertRaisesRegex(OSError, 'cannot persist keys'):
                self.deploy.remove()
        self.assertTrue(self.marker.exists())
        self.assertEqual(self.deploy.serving, 'green')
        self.assertTrue(self.deploy.fragment.exists())
        self.assertEqual(self.stopped(), [])
        with self.assertRaisesRegex(RuntimeError, 'removal'):
            self.invoke(['demo'], {'SSH_ORIGINAL_COMMAND': self.first})
        self.assertTrue(self.registration.exists())
        self.deploy.remove()
        self.assert_removed()

    def test_unpublished_site_can_be_removed_and_its_ports_and_domain_reused(self):
        runtime.durable_unlink(self.deploy.fragment)
        self.deploy.serving = None
        self.deploy.fail_health = True
        self.deploy.remove()
        self.assert_removed()
        replacement = dict(self.deploy.site, id='replacement')
        staged = self.deploy.home / 'request.json'
        runtime.atomic_write(staged, runtime.json.dumps(replacement))
        runtime.register_site(self.deploy.root, 'replacement', staged)
        self.assertEqual(runtime.json.loads((self.deploy.root / 'sites/replacement.json').read_text()), replacement)

    def test_unready_divergent_site_prevents_a_global_removal_reload(self):
        other = dict(self.deploy.site, id='other', domain='other.example.com',
                     ports={'blue': 19080, 'green': 19081})
        runtime.atomic_write(self.deploy.root / 'sites/other.json', runtime.json.dumps(other))
        route = runtime.Deployment(self.deploy.home, other).route('blue')
        read = self.deploy.read_configurations
        def configurations():
            intended, current = read()
            intended['apps']['http']['servers']['https']['routes'].append(route)
            return intended, current
        self.deploy.read_configurations = configurations
        def fail_other(site, color):
            self.assertEqual(site['id'], 'other')
            raise RuntimeError('other application is not ready')
        self.deploy.gate_site = fail_other
        with self.assertRaisesRegex(RuntimeError, 'other application'):
            self.deploy.remove()
        self.assertEqual(self.deploy.serving, 'green')
        self.assertEqual(self.stopped(), [])


if __name__ == '__main__':
    unittest.main()
