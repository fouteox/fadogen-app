import importlib.util
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

ROOT = Path(__file__).parent
runtime_spec = importlib.util.spec_from_file_location('fadogen_deployment_runtime', ROOT / 'runtime.py')
runtime = importlib.util.module_from_spec(runtime_spec)
sys.modules[runtime_spec.name] = runtime
runtime_spec.loader.exec_module(runtime)
spec = importlib.util.spec_from_file_location('secret_publish', ROOT / 'secret_publish.py')
publication = importlib.util.module_from_spec(spec)
spec.loader.exec_module(publication)
SITE = '11111111-1111-4111-8111-111111111111'
FIRST = 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'
SECOND = 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb'


class Registry:
    def __init__(self):
        self.values = {}
        self.calls = []

    def __call__(self, *args, input=None):
        self.calls.append((args, input))
        action = args[2]
        if action == 'inspect':
            name = args[-1]
            if name not in self.values:
                raise subprocess.CalledProcessError(125, args)
            return json.dumps([{'Spec': {'Name': name}, 'SecretData': self.values[name]}])
        if action == 'create':
            name = args[-2]
            if name in self.values:
                raise subprocess.CalledProcessError(125, args)
            self.values[name] = input
            return name
        raise AssertionError('Unexpected Podman operation')


class SecretPublicationTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.home = Path(self.temporary.name)
        self.root = self.home / '.config/fadogen'
        (self.root / 'sites').mkdir(parents=True)
        (self.root / 'sites' / (SITE + '.json')).write_text(json.dumps({'id': SITE}))
        self.registry = Registry()

    def request(self, epoch=FIRST, value='a' * 64, predecessors=None):
        return {'id': epoch, 'siteId': SITE, 'value': value,
                'teamGeneration': 0, 'incidentIds': [], 'predecessors': predecessors or []}

    def publish(self, **kwargs):
        return publication.publish(self.home, self.request(**kwargs), self.registry)

    def test_value_uses_stdin_and_never_appears_in_arguments_or_server_metadata(self):
        name = self.publish()
        self.assertEqual(self.registry.values[name], 'a' * 64)
        for args, _ in self.registry.calls:
            self.assertNotIn('a' * 64, repr(args))
            self.assertNotIn('--replace', args)
        for path in self.root.rglob('*'):
            if path.is_file():
                self.assertNotIn('a' * 64, path.read_text())

    def test_replay_compares_actual_value_and_rejects_a_conflicting_collision(self):
        name = self.publish()
        self.assertEqual(name, self.publish())
        self.assertEqual(sum(call[0][2] == 'create' for call in self.registry.calls), 1)
        with self.assertRaisesRegex(ValueError, 'collision'):
            self.publish(value='b' * 64)
        self.assertEqual(self.registry.values[name], 'a' * 64)

    def test_concurrent_or_stale_publication_cannot_replace_the_current_emission(self):
        first = self.publish()
        with self.assertRaisesRegex(ValueError, 'Concurrent'):
            self.publish(epoch=SECOND, value='b' * 64)
        second = self.publish(epoch=SECOND, value='b' * 64, predecessors=[FIRST])
        self.assertNotEqual(first, second)
        self.assertEqual(len(self.registry.values), 2, 'old mounts must keep their object')
        with self.assertRaisesRegex(ValueError, 'Concurrent'):
            self.publish()

    def test_publication_replays_after_podman_commit_before_metadata_commit(self):
        with patch.object(publication, 'atomic_write', side_effect=OSError('simulated power failure')):
            with self.assertRaises(OSError):
                self.publish()
        self.assertEqual(len(self.registry.values), 1)
        self.publish()
        self.assertEqual(len(self.registry.values), 1)

    def test_removal_missing_registration_and_recovery_are_refused_without_podman(self):
        marker = self.root / 'sites' / ('.removing-' + SITE)
        marker.touch()
        with self.assertRaises(ValueError):
            self.publish()
        marker.unlink()
        (self.root / 'sites' / (SITE + '.json')).unlink()
        with self.assertRaises(ValueError):
            self.publish()
        self.assertEqual(self.registry.calls, [])

    def test_same_epoch_cannot_rewrite_its_causal_metadata(self):
        self.publish()
        with self.assertRaisesRegex(ValueError, 'metadata collision'):
            self.publish(predecessors=[SECOND])

    def test_inspection_must_resolve_the_exact_name_and_return_a_value(self):
        for output in [[], [{'Spec': {'Name': 'another'}, 'SecretData': 'a' * 64}],
                       [{'Spec': {'Name': 'name'}}]]:
            with self.assertRaises(ValueError):
                publication.inspect('name', lambda *args: json.dumps(output))

    def test_permanent_removal_is_not_resurrected_by_a_stale_registration(self):
        (self.root / 'sites' / ('.removed-' + SITE)).touch()
        with self.assertRaises(ValueError):
            self.publish()
        self.assertEqual(self.registry.calls, [])

    def test_main_redacts_input_and_subprocess_diagnostics(self):
        program = ('import sys; sys.path.insert(0, ' + repr(str(ROOT)) + '); '
                   'import runtime; sys.modules["fadogen_deployment_runtime"] = runtime; '
                   'import runpy; publisher = runpy.run_path(' + repr(str(ROOT / 'secret_publish.py'))
                   + '); sys.exit(publisher["main"](publisher["podman_runner"](lambda: False)))')
        for data in ['test-secret-malformed-json', 'test-secret-' * 30000]:
            result = subprocess.run([sys.executable, '-c', program], input=data,
                                    text=True, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertNotIn('test-secret', result.stdout + result.stderr)
            self.assertNotIn('Traceback', result.stderr)
            self.assertIn('publication failed', result.stderr)

    def test_invalid_names_values_and_causal_records_are_refused_without_podman(self):
        for field, value in [('id', '../escape'), ('siteId', '../escape'), ('value', ''),
                             ('value', 'x\n' * 32), ('teamGeneration', 1), ('teamGeneration', False), ('incidentIds', ['incident']),
                             ('predecessors', [FIRST]), ('predecessors', [SECOND, SECOND])]:
            request = self.request()
            request[field] = value
            with self.assertRaises(ValueError, msg=field):
                publication.publish(self.home, request, self.registry)
        self.assertEqual(self.registry.calls, [])

    def test_a_site_request_label_is_refused_as_site_id(self):
        request = self.request()
        request['siteId'] = 'my-app'
        with self.assertRaises(ValueError):
            publication.validate(request)

    def test_request_at_the_predecessor_limit_is_valid_and_fits_the_input_bound(self):
        predecessors = ['%08x-0000-4000-8000-%012x' % (index, index)
                        for index in range(publication.MAX_PREDECESSORS + 1)]
        request = self.request(predecessors=predecessors[:-1])
        publication.validate(request)
        self.assertLessEqual(len(json.dumps(request).encode()), publication.MAX_REQUEST)
        request['predecessors'] = predecessors
        with self.assertRaises(ValueError):
            publication.validate(request)


# The supervisor polls its worker with os.waitid, which some macOS builds of Python lack.
needs_waitid = unittest.skipUnless(hasattr(os, 'waitid'), 'os.waitid is unavailable')


class SupervisorTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.record = Path(self.temporary.name) / 'group'

    def linger(self):
        """In the worker: start a process that outlives it, then record the worker's group."""
        self.lingering = subprocess.Popen(['sleep', '60'])
        temporary = self.record.with_suffix('.tmp')
        temporary.write_text(str(os.getpgid(0)))
        os.replace(temporary, self.record)

    def group(self):
        waited = time.monotonic() + 10
        while not self.record.exists():
            self.assertLess(time.monotonic(), waited, 'the worker never started')
            time.sleep(0.01)
        return int(self.record.read_text())

    def assert_group_gone(self, group, within=0):
        waited = time.monotonic() + within
        while publication.group_alive(group):
            self.assertLess(time.monotonic(), waited, 'a process of the worker group still runs')
            time.sleep(0.01)

    @needs_waitid
    def test_the_supervisor_returns_only_once_what_a_worker_left_running_is_killed(self):
        def work():
            self.linger()
            return 0
        self.assertEqual(publication.supervise(work, lambda: False), 0)
        self.assert_group_gone(self.group())

    @needs_waitid
    def test_a_worker_killed_from_outside_still_has_its_group_ended(self):
        def work():
            self.linger()
            os.kill(os.getpid(), signal.SIGKILL)
        self.assertEqual(publication.supervise(work, lambda: False), publication.SETTLED)
        self.assert_group_gone(self.group())

    @needs_waitid
    def test_the_deadline_ends_a_worker_that_never_returns(self):
        def work():
            self.linger()
            time.sleep(60)
            return 0
        started = time.monotonic()

        def expired():
            return self.record.exists() and time.monotonic() - started > 0.2
        self.assertEqual(publication.supervise(work, expired), publication.SETTLED)
        self.assertLess(time.monotonic() - started, 5)
        self.assert_group_gone(self.group())

    @needs_waitid
    def test_a_worker_ends_its_group_when_its_supervisor_dies(self):
        def work():
            self.linger()
            time.sleep(60)
            return 0
        supervisor = os.fork()
        if supervisor == 0:
            try:
                publication.supervise(work, lambda: False)
            finally:
                os._exit(0)
        group = self.group()
        os.kill(supervisor, signal.SIGKILL)
        os.waitpid(supervisor, 0)
        self.assert_group_gone(group, within=5)

    def test_start_refuses_another_boot_a_passed_deadline_or_malformed_arguments(self):
        started = []

        def work(expired):
            started.append(expired)
            return 0

        def unreadable():
            raise FileNotFoundError('/proc/sys/kernel/random/boot_id')

        def missing_uptime():
            raise FileNotFoundError('/proc/uptime')

        for argv, boot_id, uptime in [(['other', '100'], lambda: 'boot', lambda: 0.0),
                                      (['boot', '100'], lambda: 'boot', lambda: 100.0),
                                      (['boot', '100'], lambda: 'boot', lambda: float('nan')),
                                      (['boot', 'soon'], lambda: 'boot', lambda: 0.0),
                                      (['boot'], lambda: 'boot', lambda: 0.0),
                                      (['boot', '100'], unreadable, lambda: 0.0),
                                      (['boot', '100'], lambda: 'boot', missing_uptime)]:
            outcome = publication.start(argv, boot_id, uptime, lambda: 0.0, work)
            self.assertEqual(outcome, publication.SETTLED)
        self.assertEqual(started, [])

    @needs_waitid
    def test_start_supervises_work_before_the_deadline_on_the_same_boot(self):
        outcome = publication.start(['boot', '100'], lambda: 'boot', lambda: 99.0, lambda: 5.0,
                                    lambda expired: 1 if expired() else 0)
        self.assertEqual(outcome, 0)

    def test_the_deadline_is_counted_on_the_clock_from_one_uptime_reading(self):
        readings = []
        ticks = iter([1000.0, 1009.9, 1010.0])

        def uptime():
            readings.append(90.0)
            return 90.0
        expired = publication.deadline_check(100, uptime, lambda: next(ticks))
        self.assertFalse(expired())
        self.assertTrue(expired())
        self.assertEqual(readings, [90.0])

    def test_the_uptime_reading_accepts_only_the_kernel_format(self):
        path = Path(self.temporary.name) / 'uptime'
        path.write_text('12345.67 45678.90\n')
        self.assertEqual(publication.uptime(path), 12345.67)
        for content in ['', '\n', 'nan nan\n', 'inf 1.00\n', '12345 1.00\n']:
            path.write_text(content)
            with self.assertRaises(ValueError):
                publication.uptime(path)

    def test_the_runner_starts_no_command_past_the_deadline(self):
        marker = Path(self.temporary.name) / 'started'
        with self.assertRaises(TimeoutError):
            publication.podman_runner(lambda: True)('touch', str(marker))
        self.assertFalse(marker.exists())

    def test_the_script_refuses_to_start_without_its_boot_and_deadline(self):
        program = ('import sys; sys.path.insert(0, ' + repr(str(ROOT)) + '); '
                   'import runtime; sys.modules["fadogen_deployment_runtime"] = runtime; '
                   'import runpy; runpy.run_path(' + repr(str(ROOT / 'secret_publish.py'))
                   + ', run_name="__main__")')
        result = subprocess.run([sys.executable, '-c', program], input='{}', text=True,
                                capture_output=True)
        self.assertEqual(result.returncode, publication.SETTLED)
        self.assertEqual(result.stdout + result.stderr, '')


if __name__ == '__main__':
    unittest.main()
