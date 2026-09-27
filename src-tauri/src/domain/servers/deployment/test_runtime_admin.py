"""Exercise the deployment's proxy reload against a fake Caddy admin socket."""
import http.server
import importlib.util
import json
import os
import pathlib
import socketserver
import tempfile
import threading
import unittest

spec = importlib.util.spec_from_file_location('runtime', pathlib.Path(__file__).with_name('runtime.py'))
runtime = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runtime)

# The pinned caddy-dns/cloudflare module quotes the token it refuses.
TOKEN = 'sentinelTokenValue0123456789abcdefghijKL'
REFUSAL = f"loading module 'cloudflare': API token '{TOKEN}' appears invalid"


class FakeAdmin(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def address_string(self):
        return 'admin.sock'

    def do_POST(self):
        body = self.rfile.read(int(self.headers['Content-Length']))
        self.server.loads.append((self.path, dict(self.headers), body))
        answer = json.dumps({'error': REFUSAL}).encode() if self.server.status != 200 else b''
        self.send_response(self.server.status)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(answer)))
        self.end_headers()
        self.wfile.write(answer)


class ReloadTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(dir='/tmp')
        self.addCleanup(temp.cleanup)
        self.home = pathlib.Path(temp.name)
        (self.home / '.config/fadogen/caddy').mkdir(parents=True)
        renderer = self.home / '.local/bin/fadogen-caddy-render'
        renderer.parent.mkdir(parents=True)
        renderer.write_text('#!/bin/sh\necho \'{"apps": {}}\'\n')
        os.chmod(renderer, 0o700)
        self.admin = FakeAdmin(str(self.home / '.config/fadogen/caddy/admin.sock'), Handler)
        self.admin.loads = []
        self.admin.status = 200
        threading.Thread(target=self.admin.serve_forever, daemon=True).start()
        self.addCleanup(self.admin.server_close)
        self.addCleanup(self.admin.shutdown)
        self.deployment = runtime.Deployment(self.home, {'id': 'demo', 'domain': 'app.example.com',
                                                         'ports': {'blue': 18080, 'green': 18081}})

    def test_the_rendered_configuration_is_loaded(self):
        self.deployment.reload()
        ((path, headers, body),) = self.admin.loads
        self.assertEqual(path, '/load')
        self.assertEqual(headers['Content-Type'], 'application/json')
        self.assertEqual(json.loads(body), {'apps': {}})

    def test_a_refused_load_names_its_status_and_never_the_quoted_token(self):
        self.admin.status = 400
        with self.assertRaises(Exception) as caught:
            self.deployment.reload()
        error = caught.exception
        self.assertIn('HTTP 400', str(error))
        # Everything the entrypoint could print, or a caller could log.
        carried = [str(error), repr(error), *(repr(value) for value in vars(error).values())]
        for text in carried:
            self.assertNotIn(TOKEN, text)


if __name__ == '__main__':
    unittest.main()
