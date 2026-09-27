"""Key rotation and site removal share the same remote file lock."""
import fcntl
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[2] / 'src-tauri/ansible/files/rotate-authorized-keys.py'


class AuthorizedKeyRotationTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.home = Path(self.temporary.name)
        (self.home / '.config/fadogen').mkdir(parents=True)
        (self.home / '.ssh').mkdir()
        self.keys = self.home / '.ssh/authorized_keys'
        spec = importlib.util.spec_from_file_location('rotation', SCRIPT)
        self.rotation = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.rotation)

    def test_two_phase_rotation_preserves_other_keys_and_is_idempotent(self):
        other = 'restrict,command="site" ssh-ed25519 AAAASITE fadogen-site:demo'
        self.keys.write_text('ssh-ed25519 AAAAOLD\n' + other + '\n')
        self.assertTrue(self.rotation.rotate(self.home, 'ssh-ed25519 AAAANEW'))
        self.assertIn('ssh-ed25519 AAAAOLD', self.keys.read_text())
        self.assertTrue(self.rotation.rotate(self.home, 'ssh-ed25519 AAAANEW', 'ssh-ed25519 AAAAOLD'))
        self.assertEqual(self.keys.read_text(), other + '\nssh-ed25519 AAAANEW\n')
        self.assertEqual(self.keys.stat().st_mode & 0o777, 0o600)
        self.assertFalse(self.rotation.rotate(self.home, 'ssh-ed25519 AAAANEW', 'ssh-ed25519 AAAAOLD'))

    def test_rotation_waits_for_removal_and_reads_the_keys_after_acquiring_the_lock(self):
        self.keys.write_text('ssh-ed25519 AAAAOLD\nssh-ed25519 AAAASITE\n')
        program = '''
import importlib.util, sys
from pathlib import Path
spec = importlib.util.spec_from_file_location('rotation', sys.argv[1])
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
print('ready', flush=True)
module.rotate(Path(sys.argv[2]), 'ssh-ed25519 AAAANEW', 'ssh-ed25519 AAAAOLD')
'''
        with (self.home / '.config/fadogen/deployment.lock').open('a') as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            process = subprocess.Popen([sys.executable, '-c', program, str(SCRIPT), str(self.home)],
                                       stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            self.addCleanup(lambda: process.kill() if process.poll() is None else None)
            self.assertEqual(process.stdout.readline().strip(), 'ready')
            with self.assertRaises(subprocess.TimeoutExpired):
                process.wait(timeout=.1)
            self.keys.write_text('ssh-ed25519 AAAAOLD\n')
        output, error = process.communicate(timeout=5)
        self.assertEqual(process.returncode, 0, (output, error))
        self.assertEqual(self.keys.read_text(), 'ssh-ed25519 AAAANEW\n')

    def test_verification_finds_a_key_whose_quotes_and_substitutions_no_shell_reads(self):
        witness = self.home / 'witness'
        key = f'ssh-ed25519 AAAA"`touch {witness}`$(touch {witness}) fadogen'
        self.keys.write_text('ssh-ed25519 AAAAOTHER\n' + key + '\n')
        self.assertTrue(self.rotation.authorizes(self.home, key))
        self.assertFalse(witness.exists())

    def test_verification_of_a_missing_key_fails_the_way_the_playbook_runs_it(self):
        self.keys.write_text('ssh-ed25519 AAAAOLD\n')
        process = subprocess.run(
            [sys.executable, '-c', SCRIPT.read_text(), 'verify'],
            input=json.dumps({'new': 'ssh-ed25519 AAAANEW', 'account': 'deploy'}),
            env={**os.environ, 'HOME': str(self.home)}, capture_output=True, text=True, timeout=5)
        self.assertEqual(process.returncode, 1, (process.stdout, process.stderr))
        self.assertEqual(process.stderr, 'FATAL ERROR: new deploy key missing from authorized_keys\n')
        self.assertEqual(self.keys.read_text(), 'ssh-ed25519 AAAAOLD\n')


if __name__ == '__main__':
    unittest.main()
