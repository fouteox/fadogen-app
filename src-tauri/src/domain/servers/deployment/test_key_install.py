"""Exercise deployment-key installation against disposable homes."""
import fcntl
import importlib.util
from pathlib import Path
import tempfile
import unittest
import shlex
import shutil
import subprocess
import sys

SPEC = importlib.util.spec_from_file_location('key_install', Path(__file__).with_name('key_install.py'))
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class KeyInstallTest(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.home = Path(self.temporary.name)
        (self.home / '.config/fadogen').mkdir(parents=True)
        (self.home / '.config/fadogen/sites').mkdir()
        (self.home / '.config/fadogen/sites/demo.json').write_text('{}')
        (self.home / '.ssh').mkdir()
        self.path = self.home / '.ssh/authorized_keys'
        (self.home / '.local/bin').mkdir(parents=True)
        self.staged = self.home / '.local/bin/.pending-runtime'
        self.staged.write_text('# new runtime')
        self.runtime = self.home / '.local/bin/fadogen-site-deploy'
        self.runtime.write_text('# old runtime')
        self.line = 'restrict,command="/usr/bin/flock -w 300 /home/deploy/.config/fadogen/deployment.lock python3 /home/deploy/.local/bin/fadogen-site-deploy --locked demo" ssh-ed25519 AAAANEW fadogen-site:demo'

    def test_unrestricted_key_reuse_is_rejected_without_mutating_access(self):
        original = "ssh-ed25519 AAAANEW app's unrestricted key\n"
        self.path.write_text(original)
        with self.assertRaisesRegex(ValueError, 'already authorized'):
            MODULE.install(self.home, 'fadogen-site:demo', self.line, self.staged)
        self.assertEqual(self.path.read_text(), original)
        self.assertEqual(self.runtime.read_text(), '# old runtime')
        self.assertTrue(self.staged.exists())

    def test_other_site_key_reuse_is_rejected_without_mutating_access(self):
        original = 'restrict,command="/usr/bin/flock -w 300 /home/deploy/.config/fadogen/deployment.lock python3 /home/deploy/.local/bin/fadogen-site-deploy --locked other" ssh-ed25519 AAAANEW fadogen-site:other\n'
        self.path.write_text(original)
        with self.assertRaisesRegex(ValueError, 'already authorized'):
            MODULE.install(self.home, 'fadogen-site:demo', self.line, self.staged)
        self.assertEqual(self.path.read_text(), original)
        self.assertEqual(self.runtime.read_text(), '# old runtime')
        self.assertTrue(self.staged.exists())

    def test_replacement_preserves_unrelated_access_and_is_idempotent(self):
        unrelated = "# deployment home\nssh-ed25519 AAAAOTHER app's key\n"
        old = self.line.replace('AAAANEW', 'AAAAOLD')
        self.path.write_text(unrelated + old + '\n')
        MODULE.install(self.home, 'fadogen-site:demo', self.line, self.staged)
        expected = unrelated + self.line + '\n'
        self.assertEqual(self.path.read_text(), expected)
        self.assertEqual(self.runtime.read_text(), '# new runtime')
        self.assertEqual(self.runtime.stat().st_mode & 0o777, 0o700)
        self.assertFalse(self.staged.exists())
        self.staged.write_text('# new runtime')
        MODULE.install(self.home, 'fadogen-site:demo', self.line, self.staged)
        self.assertEqual(self.path.read_text(), expected)
        self.assertEqual(self.path.stat().st_mode & 0o777, 0o600)

    def test_a_preview_key_is_scoped_to_its_registered_environment(self):
        line = self.line.replace('--locked demo"', '--locked --preview demo"').replace('fadogen-site:demo', 'fadogen-preview:demo')
        with self.assertRaisesRegex(ValueError, 'absent'):
            MODULE.install(self.home, 'fadogen-preview:demo', line, self.staged)
        for marker, key in [('fadogen-preview:demo', self.line), ('fadogen-site:demo', line)]:
            with self.assertRaisesRegex(ValueError, 'bounded'):
                MODULE.install(self.home, marker, key, self.staged)
        (self.home / '.config/fadogen/previews').mkdir()
        (self.home / '.config/fadogen/previews/demo.json').write_text('{}')
        site_key = self.line.replace('AAAANEW', 'AAAASITE')
        self.path.write_text(site_key + '\n')
        MODULE.install(self.home, 'fadogen-preview:demo', line, self.staged)
        self.assertEqual(self.path.read_text(), site_key + '\n' + line + '\n')
        (self.home / '.config/fadogen/previews/.removed-demo').write_text('demo')
        with self.assertRaisesRegex(ValueError, 'absent'):
            MODULE.install(self.home, 'fadogen-preview:demo', line, self.staged)

    def test_marker_in_an_unrestricted_comment_does_not_claim_or_remove_the_key(self):
        original = 'ssh-ed25519 AAAANEW fadogen-site:demo\n'
        self.path.write_text(original)
        with self.assertRaisesRegex(ValueError, 'already authorized'):
            MODULE.install(self.home, 'fadogen-site:demo', self.line, self.staged)
        self.assertEqual(self.path.read_text(), original)
        self.assertEqual(self.runtime.read_text(), '# old runtime')
        self.assertTrue(self.staged.exists())

    def test_active_deployment_prevents_key_mutation(self):
        original = 'ssh-ed25519 AAAAOLD app\n'
        self.path.write_text(original)
        with (self.home / '.config/fadogen/deployment.lock').open('a') as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            with self.assertRaises(BlockingIOError):
                MODULE.install(self.home, 'fadogen-site:demo', self.line, self.staged)
        self.assertEqual(self.path.read_text(), original)
        self.assertEqual(self.runtime.read_text(), '# old runtime')
        self.assertTrue(self.staged.exists())

    def test_removed_or_removing_site_cannot_receive_a_deployment_key(self):
        self.path.write_text("ssh-ed25519 AAAAOLD app\n")
        marker = self.home / '.config/fadogen/sites/.removing-demo'
        marker.touch()
        for removing in [True, False]:
            if not removing:
                marker.unlink()
                (self.home / '.config/fadogen/sites/demo.json').unlink()
            with self.assertRaisesRegex(ValueError, 'Site is absent or being removed'):
                MODULE.install(self.home, 'fadogen-site:demo', self.line, self.staged)
            self.assertEqual(self.path.read_text(), "ssh-ed25519 AAAAOLD app\n")
            self.assertTrue(self.staged.exists())

    @unittest.skipUnless(sys.platform == 'linux' and shutil.which('flock'), 'requires Linux flock')
    def test_queued_ci_command_loads_the_current_executor_after_acquiring_the_lock(self):
        self.staged.write_text("print('old runtime')\n")
        MODULE.install(self.home, 'fadogen-site:demo', self.line, self.staged)
        command = self.line.split('command="', 1)[1].split('" ', 1)[0]
        command = command.replace('/home/deploy', str(self.home))
        with (self.home / '.config/fadogen/deployment.lock').open('a') as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            process = subprocess.Popen(shlex.split(command), stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            self.addCleanup(lambda: process.kill() if process.poll() is None else None)
            with self.assertRaises(subprocess.TimeoutExpired):
                process.wait(timeout=.2)
            self.runtime.write_text("print('current runtime')\n")
        output, error = process.communicate(timeout=5)
        self.assertEqual(process.returncode, 0, error)
        self.assertEqual(output.strip(), 'current runtime')


if __name__ == '__main__':
    unittest.main()
