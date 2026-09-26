"""Exercise the forced proxy reload against a fake Caddy admin socket."""
import fcntl
import http.server
import json
from pathlib import Path
import socketserver
import subprocess
import sys
import tempfile
import threading
import unittest

ROOT = Path(__file__).resolve().parents[2]
RELOAD = ROOT / 'src-tauri/ansible/roles/dns01_token/files/fadogen-caddy-force-reload'
CURRENT = {'admin': {'listen': 'unix//etc/caddy/admin.sock|0600'}, 'apps': {'tls': {'automation': {'policies': [
    {'issuers': [{'module': 'acme', 'challenges': {'dns': {'provider': {
        'name': 'cloudflare', 'api_token': '{file./etc/caddy/dns01/cloudflare.token}'}}}}]}]}}}}


class FakeAdmin(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def address_string(self):
        return 'admin.sock'

    def do_GET(self):
        self.server.requests.append(('GET', self.path, dict(self.headers), b''))
        body = json.dumps(CURRENT).encode()
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        body = self.rfile.read(int(self.headers['Content-Length']))
        self.server.requests.append(('POST', self.path, dict(self.headers), body))
        self.send_response(self.server.load_status)
        self.send_header('Content-Length', '0')
        self.end_headers()


class ForcedReloadTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(dir='/tmp')
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        (self.root / 'caddy').mkdir()
        self.admin = FakeAdmin(str(self.root / 'caddy/admin.sock'), Handler)
        self.admin.requests = []
        self.admin.load_status = 200
        threading.Thread(target=self.admin.serve_forever, daemon=True).start()
        self.addCleanup(self.admin.server_close)
        self.addCleanup(self.admin.shutdown)

    def run_reload(self, *extra):
        return subprocess.run([sys.executable, str(RELOAD), '--root', str(self.root), *extra],
                              capture_output=True, text=True, timeout=30)

    def test_the_current_configuration_is_loaded_again_under_must_revalidate(self):
        result = self.run_reload()
        self.assertEqual(result.returncode, 0, result.stderr)
        (get, post) = self.admin.requests
        self.assertEqual(get[:2], ('GET', '/config/'))
        self.assertEqual(post[:2], ('POST', '/load'))
        self.assertEqual(post[2]['Cache-Control'], 'must-revalidate')
        self.assertEqual(post[2]['Content-Type'], 'application/json')
        self.assertEqual(json.loads(post[3]), CURRENT)

    def test_a_held_deployment_lock_keeps_the_proxy_untouched(self):
        with (self.root / 'deployment.lock').open('a') as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            result = self.run_reload('--lock-timeout', '0.3')
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.admin.requests, [])

    def test_a_proxy_not_listening_reads_the_file_when_it_starts(self):
        self.admin.shutdown()
        self.admin.server_close()
        self.assertTrue((self.root / 'caddy/admin.sock').exists(), 'the stale socket file stays')
        result = self.run_reload()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.admin.requests, [])

    def test_a_refused_load_fails_the_reload(self):
        self.admin.load_status = 400
        result = self.run_reload()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('400', result.stderr)


if __name__ == '__main__':
    unittest.main()
