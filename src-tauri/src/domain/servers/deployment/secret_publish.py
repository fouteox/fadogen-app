#!/usr/bin/env python3
"""Publish an anchored APP_SECRET without replacing a live Podman object."""


"""Publish immutable APP_SECRET objects; never mount or replace a running release."""
import hmac
import json
from pathlib import Path
import re
import subprocess
import sys

from fadogen_deployment_runtime import acquire_lock, atomic_write


UUID = r'[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}'
MAX_REQUEST = 256 * 1024
# The app stops issuing before this limit (MAX_EMISSION_PREDECESSORS).
MAX_PREDECESSORS = 4096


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


def run(*args, input=None):
    return subprocess.run(args, input=input, text=True, check=True, capture_output=True, timeout=30).stdout


def main():
    data = sys.stdin.buffer.read(MAX_REQUEST + 1)
    if len(data) > MAX_REQUEST:
        raise ValueError('Secret publication request is too large')
    request = json.loads(data)
    root = Path.home() / '.config/fadogen'
    if not root.is_dir():
        raise ValueError('Deployment server is not prepared')
    with (root / 'deployment.lock').open('a') as lock:
        acquire_lock(lock)
        print(publish(Path.home(), request, run))


if __name__ == '__main__':
    try:
        main()
    except Exception:
        # Subprocess output and malformed input may contain secret values.
        print('Site secret publication failed; no existing secret was replaced', file=sys.stderr)
        sys.exit(1)
