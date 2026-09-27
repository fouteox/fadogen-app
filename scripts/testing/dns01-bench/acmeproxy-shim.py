"""Answer the acmeproxy protocol of caddy-dns/acmeproxy with pebble-challtestsrv.

The DNS-01 qualification's Caddy presents and cleans up its TXT record by
POST /present and /cleanup with {"fqdn", "value"}; the challenge server that
Pebble queries takes them on its management API. Each request is logged.
"""
import json
from http.server import BaseHTTPRequestHandler, HTTPServer
import urllib.request

CHALLTESTSRV = 'http://127.0.0.1:8055'
ROUTES = {'/present': '/set-txt', '/cleanup': '/clear-txt'}


class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        print(f'{self.path} {body["fqdn"]}', flush=True)
        payload = {'host': body['fqdn']}
        if self.path == '/present':
            payload['value'] = body['value']
        request = urllib.request.Request(CHALLTESTSRV + ROUTES[self.path], data=json.dumps(payload).encode(),
                                         headers={'Content-Type': 'application/json'})
        urllib.request.urlopen(request, timeout=10).close()
        answer = json.dumps(body).encode()
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(answer)))
        self.end_headers()
        self.wfile.write(answer)

    def log_message(self, *args):
        pass


HTTPServer(('127.0.0.1', 8056), Handler).serve_forever()
