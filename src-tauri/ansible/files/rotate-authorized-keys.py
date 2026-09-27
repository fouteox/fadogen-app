"""Atomically rotate an app SSH key under the site's deployment lock, or verify one."""
import fcntl
import json
import os
from pathlib import Path
import sys
import tempfile
import time


def read_authorized_keys(home):
    path = home / '.ssh/authorized_keys'
    return path, path.read_text() if path.exists() else ''


def authorizes(home, key):
    # rotate writes each key as a line of its own, so a present key is a whole line.
    return key in read_authorized_keys(home)[1].splitlines()


def rotate(home, new_key, old_key=None):
    for key in [new_key, old_key]:
        if key and (not key.startswith('ssh-ed25519 ') or '\n' in key or '\r' in key):
            raise ValueError('Expected one Ed25519 public key per line')
    root = home / '.config/fadogen'
    root.mkdir(parents=True, mode=0o700, exist_ok=True)
    with (root / 'deployment.lock').open('a') as lock:
        deadline = time.monotonic() + 300
        while True:
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                break
            except BlockingIOError:
                if time.monotonic() >= deadline:
                    raise RuntimeError('Timed out waiting for the deployment lock')
                time.sleep(.25)
        path, original = read_authorized_keys(home)
        lines = original.splitlines()
        if new_key not in lines:
            lines.append(new_key)
        if old_key and old_key != new_key:
            lines = [line for line in lines if line != old_key]
        content = '\n'.join(lines) + '\n'
        if content == original:
            return False
        fd, temporary = tempfile.mkstemp(dir=path.parent)
        try:
            with os.fdopen(fd, 'w') as output:
                output.write(content)
                output.flush()
                os.fsync(output.fileno())
            os.replace(temporary, path)
            directory = os.open(path.parent, os.O_RDONLY)
            try:
                os.fsync(directory)
            finally:
                os.close(directory)
        finally:
            Path(temporary).unlink(missing_ok=True)
        return True


if __name__ == '__main__':
    request = json.load(sys.stdin)
    if sys.argv[1:] == ['verify']:
        if not authorizes(Path.home(), request['new']):
            sys.exit(f"FATAL ERROR: new {request['account']} key missing from authorized_keys")
    else:
        print('changed' if rotate(Path.home(), request['new'], request.get('old')) else 'unchanged')
