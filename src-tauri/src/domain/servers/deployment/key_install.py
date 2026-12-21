#!/usr/bin/env python3
"""Install a site's bounded SSH deployment key without changing other access."""
import fcntl
import os
import re
import shlex
from pathlib import Path
import sys
import tempfile


def key_material(line):
    # Read only the key prefix: comments may contain unmatched quotes or spaces.
    if not line.strip() or line.lstrip().startswith('#'):
        return None
    tokens = shlex.shlex(line, posix=True)
    tokens.whitespace_split = True
    tokens.commenters = ''
    first = next(tokens, '')
    if not first or first.startswith('#'):
        return None
    if first != 'ssh-ed25519':
        first = next(tokens, '')
    if first == 'ssh-ed25519':
        return next(tokens, '')
    return None


def install(home, marker, key_line, staged_runtime):
    # A preview environment's key derives its pull requests' previews from
    # the environment's template, and reaches no other site.
    found = re.fullmatch(r'fadogen-(site|preview):([a-z0-9][a-z0-9-]{0,47})', marker)
    if not found:
        raise ValueError('Invalid site marker')
    kind, site = found.groups()
    scope = '--preview ' + site if kind == 'preview' else site
    prefix = f'restrict,command="/usr/bin/flock -w 300 /home/deploy/.config/fadogen/deployment.lock python3 /home/deploy/.local/bin/fadogen-site-deploy --locked {scope}" '
    if '\n' in key_line or '\r' in key_line or not key_line.startswith(prefix) or not key_line.endswith(' ' + marker):
        raise ValueError('Invalid bounded deployment key')
    material = key_material(key_line)
    if not material:
        raise ValueError('Expected an Ed25519 deployment key')
    home = Path(home)
    with (home / '.config/fadogen/deployment.lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        sites = home / '.config/fadogen' / ('previews' if kind == 'preview' else 'sites')
        if not (sites / (site + '.json')).exists() or any((sites / (state + site)).exists() for state in ['.removing-', '.removed-']):
            raise ValueError('Site is absent or being removed; finish linking it before installing a key')
        directory = home / '.ssh'
        directory.mkdir(mode=0o700, exist_ok=True)
        path = directory / 'authorized_keys'
        lines = path.read_text().splitlines() if path.exists() else []
        retained = []
        for line in lines:
            managed = line.startswith(prefix) and line.endswith(' ' + marker)
            if not managed:
                if key_material(line) == material:
                    raise ValueError('Deployment key is already authorized outside this site; use a dedicated key')
                retained.append(line)
        lines = retained
        lines.append(key_line)
        # Executor replacement and key changes share the deployment lock: no
        # active deployment can straddle a runtime update or key replacement.
        staged_runtime = Path(staged_runtime)
        os.chmod(staged_runtime, 0o700)
        with staged_runtime.open('rb') as runtime:
            os.fsync(runtime.fileno())
        runtime_directory = home / '.local/bin'
        os.replace(staged_runtime, runtime_directory / 'fadogen-site-deploy')
        runtime_fd = os.open(runtime_directory, os.O_RDONLY)
        try:
            os.fsync(runtime_fd)
        finally:
            os.close(runtime_fd)
        fd, temporary = tempfile.mkstemp(dir=directory)
        try:
            with os.fdopen(fd, 'w') as output:
                output.write('\n'.join(lines) + '\n')
                output.flush()
                os.fsync(output.fileno())
            os.replace(temporary, path)
            directory_fd = os.open(directory, os.O_RDONLY)
            try:
                os.fsync(directory_fd)
            finally:
                os.close(directory_fd)
        finally:
            Path(temporary).unlink(missing_ok=True)


if __name__ == '__main__':
    install(Path.home(), sys.argv[1], sys.argv[2], sys.argv[3])
