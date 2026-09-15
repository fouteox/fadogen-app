#!/usr/bin/env python3
"""Publish an anchored APP_SECRET without replacing a live Podman object."""


"""Publish immutable APP_SECRET objects; never mount or replace a running release."""
import hmac
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import threading
import time

from fadogen_deployment_runtime import acquire_lock, atomic_write


UUID = r'[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}'
MAX_REQUEST = 256 * 1024
# The app stops issuing before this limit (MAX_EMISSION_PREDECESSORS).
MAX_PREDECESSORS = 4096
# A publication waits for the deployment lock less than a deployment does, which leaves its
# Podman calls time before the deadline.
PUBLICATION_LOCK_WAIT = 240
PODMAN_TIMEOUT = 30
# The supervisor exits with 0 when the publication succeeded and with SETTLED when it did not,
# in both cases once no process of the publication remains, which the app trusts. It exits
# with UNSETTLED when killed processes remain, after which the app waits out the deadline.
SETTLED = 3
UNSETTLED = 4
# How often the supervisor checks its worker and the deadline, and the worker its supervisor.
POLL = 0.05
# How long the supervisor waits for the processes it killed to exit. The app keeps waiting
# ten seconds longer.
KILL_GRACE = 5


def validate(request):
    if not isinstance(request, dict) or set(request) != {
            'id', 'siteId', 'value', 'teamGeneration', 'incidentIds', 'predecessors'}:
        raise ValueError('Invalid secret publication record')
    for field in ('id', 'siteId'):
        if not isinstance(request[field], str) or not re.fullmatch(UUID, request[field]):
            raise ValueError('Invalid secret publication identifier')
    if not isinstance(request['value'], str) or not re.fullmatch('[0-9a-f]{64}', request['value']):
        raise ValueError('Invalid APP_SECRET value')
    if type(request['teamGeneration']) is not int or request['teamGeneration'] != 0 or request['incidentIds'] != []:
        raise ValueError('Secret integrity recovery is required')
    parents = request['predecessors']
    if (not isinstance(parents, list) or len(parents) > MAX_PREDECESSORS
            or any(not isinstance(p, str) or not re.fullmatch(UUID, p) for p in parents)
            or len(set(parents)) != len(parents) or request['id'] in parents):
        raise ValueError('Invalid secret publication predecessors')


def inspect(name, run):
    try:
        output = run('podman', 'secret', 'inspect', '--showsecret', name)
    except subprocess.CalledProcessError:
        return None
    try:
        records = json.loads(output)
        if (not isinstance(records, list) or len(records) != 1
                or records[0]['Spec']['Name'] != name
                or not isinstance(records[0]['SecretData'], str)):
            raise ValueError('Invalid Podman secret inspection')
        return records[0]['SecretData']
    except (KeyError, TypeError, json.JSONDecodeError) as error:
        raise ValueError('Invalid Podman secret inspection') from error


def publish(home, request, run):
    """Caller holds the deployment lock through the object and metadata commits."""
    validate(request)
    root = home / '.config/fadogen'
    site = request['siteId']
    registration = root / 'sites' / (site + '.json')
    if (not registration.is_file()
            or any((root / 'sites' / (marker + site)).exists() for marker in ('.removing-', '.removed-'))):
        raise ValueError('An active site registration is required')
    if json.loads(registration.read_text()).get('id') != site:
        raise ValueError('Site registration does not match')
    metadata = root / 'site-secrets' / (site + '.json')
    name = 'fadogen-' + site + '-app-secret-' + request['id']
    proposed = {key: request[key] for key in ('id', 'siteId', 'teamGeneration', 'incidentIds', 'predecessors')}
    proposed['name'] = name
    if metadata.exists():
        current = json.loads(metadata.read_text())
        if current.get('siteId') != site or not re.fullmatch(UUID, str(current.get('id'))):
            raise ValueError('Invalid current secret publication metadata')
        if current['id'] == request['id']:
            if current != proposed:
                raise ValueError('Secret publication metadata collision')
        elif current['id'] not in request['predecessors'] or request['id'] in current.get('predecessors', []):
            raise ValueError('Concurrent or stale secret publication')
    stored = inspect(name, run)
    if stored is None:
        try:
            run('podman', 'secret', 'create', '--label', 'fadogen.site=' + site,
                '--label', 'fadogen.epoch=' + request['id'], name, '-', input=request['value'])
        except subprocess.CalledProcessError:
            # A lost response or a concurrent creator is safe only after inspection.
            pass
        stored = inspect(name, run)
    if stored is None or not hmac.compare_digest(stored, request['value']):
        raise ValueError('Podman secret collision or publication failure')
    atomic_write(metadata, json.dumps(proposed))
    return name


def podman_runner(expired):
    """Run commands for `publish` in a worker that leads its own process group, starting none
    once `expired()`."""
    def run(*args, input=None):
        if expired():
            raise TimeoutError('The publication deadline has passed')
        try:
            return subprocess.run(args, input=input, text=True, check=True, capture_output=True,
                                  timeout=PODMAN_TIMEOUT).stdout
        except subprocess.TimeoutExpired:
            # Killing the Podman client can leave its child running, and unwinding would release
            # the deployment lock before the supervisor ends that child. Kill the worker's whole
            # group instead, so that the child dies with the worker holding the lock.
            os.killpg(os.getpid(), signal.SIGKILL)
            raise
    return run


def main(run):
    """Publish the request read from stdin and return the exit code."""
    try:
        data = sys.stdin.buffer.read(MAX_REQUEST + 1)
        if len(data) > MAX_REQUEST:
            raise ValueError('Secret publication request is too large')
        request = json.loads(data)
        root = Path.home() / '.config/fadogen'
        if not root.is_dir():
            raise ValueError('Deployment server is not prepared')
        with (root / 'deployment.lock').open('a') as lock:
            acquire_lock(lock, timeout=PUBLICATION_LOCK_WAIT)
            print(publish(Path.home(), request, run), flush=True)
        return 0
    except Exception:
        # Subprocess output and malformed input may contain secret values.
        print('Site secret publication failed; no existing secret was replaced', file=sys.stderr)
        return 1


def end_group_when_orphaned(supervisor):
    """Kill the group this process leads once `supervisor` is no longer its parent."""
    while os.getppid() == supervisor:
        time.sleep(POLL)
    os.killpg(os.getpid(), signal.SIGKILL)


def kill_group(group):
    try:
        os.killpg(group, signal.SIGKILL)
    except (ProcessLookupError, PermissionError):
        pass


def group_alive(group):
    try:
        os.killpg(group, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        # Unknown, so counted as alive: macOS reports it for a group left with zombies, and Linux
        # for members this user cannot signal.
        pass
    return True


def supervise(work, expired):
    """Run `work` in a child that leads its own process group. Return 0 when it returned 0 and
    SETTLED otherwise, only once no process of that group remains, or UNSETTLED when killed
    processes outlive KILL_GRACE.

    The group is killed as soon as the child exits, however it exits, and once `expired()`:
    a Podman client killed on its timeout, or a worker killed from outside, can leave a child
    that still creates the secret. The child kills its group if this process dies first.
    """
    supervisor = os.getpid()
    sys.stdout.flush()
    worker = os.fork()
    if worker == 0:
        code = 1
        try:
            os.setpgid(0, 0)
            threading.Thread(target=end_group_when_orphaned, args=(supervisor,), daemon=True).start()
            code = int(work())
            sys.stdout.flush()
        except BaseException:
            code = 1
        finally:
            os._exit(code)
    try:
        os.setpgid(worker, worker)
    except OSError:
        # The worker already leads its group, or has already exited.
        pass
    while os.waitid(os.P_PID, worker, os.WEXITED | os.WNOHANG | os.WNOWAIT) is None and not expired():
        time.sleep(POLL)
    # The worker is not reaped yet, so its pid still names this group and no other.
    kill_group(worker)
    ending = time.monotonic() + KILL_GRACE
    status = None
    while True:
        if status is None:
            reaped, value = os.waitpid(worker, os.WNOHANG)
            if reaped:
                status = value
        if status is not None and not group_alive(worker):
            return 0 if os.waitstatus_to_exitcode(status) == 0 else SETTLED
        if time.monotonic() >= ending:
            return UNSETTLED
        time.sleep(POLL)


def deadline_check(deadline, uptime, clock):
    """Return a check telling whether the uptime has reached `deadline`, or None when it already
    has. `uptime()` is read once; the time since is counted on `clock()`, which never blocks."""
    started = clock()
    remaining = deadline - uptime()
    if not remaining > 0:
        return None
    return lambda: clock() - started >= remaining


def start(argv, boot_id, uptime, clock, work):
    """Supervise `work(expired)` when `argv` holds the current `boot_id()` and an uptime deadline
    still ahead, or return SETTLED without starting it."""
    if len(argv) != 2 or not re.fullmatch('[0-9]+', argv[1]):
        return SETTLED
    try:
        expired = deadline_check(int(argv[1]), uptime, clock) if boot_id() == argv[0] else None
    except (OSError, ValueError):
        return SETTLED
    if expired is None:
        return SETTLED
    return supervise(lambda: work(expired), expired)


def current_boot_id():
    return Path('/proc/sys/kernel/random/boot_id').read_text().strip()


def uptime(path=Path('/proc/uptime')):
    # The file the app's reading came from, so that both agree even where it is virtualized.
    reading = re.match(r'([0-9]+\.[0-9]+) ', path.read_text())
    if not reading:
        raise ValueError('Unexpected uptime reading')
    return float(reading.group(1))


def boot_clock():
    # Counts time spent suspended, as the uptime does.
    return time.clock_gettime(time.CLOCK_BOOTTIME)


if __name__ == '__main__':
    sys.exit(start(sys.argv[1:], current_boot_id, uptime, boot_clock,
                   lambda expired: main(podman_runner(expired))))
