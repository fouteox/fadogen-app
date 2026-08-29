# SPIKE #71 — shim acmeproxy -> pebble-challtestsrv.
# Translates POST /present|/cleanup {"fqdn","value"} into challtestsrv /set-txt|/clear-txt.
import json
import sys
import urllib.request
from http.server import BaseHTTPRequestHandler, HTTPServer

CHALLTESTSRV = "http://challtestsrv:8055"


class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        print(f"shim: {self.path} {body}", flush=True)
        fqdn = body["fqdn"]
        if self.path == "/present":
            payload = {"host": fqdn, "value": body["value"]}
            target = "/set-txt"
        else:
            payload = {"host": fqdn}
            target = "/clear-txt"
        req = urllib.request.Request(
            CHALLTESTSRV + target,
            data=json.dumps(payload).encode(),
            headers={"Content-Type": "application/json"},
        )
        urllib.request.urlopen(req)
        out = json.dumps(body).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)


print("shim listening on :8056", flush=True)
HTTPServer(("0.0.0.0", 8056), Handler).serve_forever()
