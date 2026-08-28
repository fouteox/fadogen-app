#!/usr/bin/env python3
"""PROTOTYPE — throwaway test app for the blue-green spike (#76).

Endpoints:
  GET  /            -> 200 JSON {color, tag}
  GET  /healthz     -> 200 "ok" once warmed up (WARMUP_SECONDS), 503 before;
                       HEALTH_BROKEN=1 -> always 503 (simulates a sick build)
  GET  /inflight    -> 200 current number of in-flight requests (excluding itself)
  POST /slow?s=N    -> reads body, sleeps N seconds, then 200 (in-flight probe)

SIGTERM: stop accepting, finish in-flight requests, then exit (graceful drain).
`migrate` argv mode: one-shot migration simulation, exit MIGRATE_EXIT (default 0).
"""
import json
import os
import signal
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlparse, parse_qs

COLOR = os.environ.get("COLOR", "?")
TAG = os.environ.get("TAG", "?")
WARMUP = float(os.environ.get("WARMUP_SECONDS", "0"))
HEALTH_BROKEN = os.environ.get("HEALTH_BROKEN", "0") == "1"
STARTED = time.monotonic()

inflight = 0
inflight_lock = threading.Lock()


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def _reply(self, code, body):
        data = body.encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        global inflight
        path = urlparse(self.path).path
        if path == "/healthz":
            warmed = (time.monotonic() - STARTED) >= WARMUP
            if HEALTH_BROKEN or not warmed:
                self._reply(503, '{"status":"unhealthy"}')
            else:
                self._reply(200, '{"status":"ok"}')
        elif path == "/inflight":
            with inflight_lock:
                n = inflight
            self._reply(200, json.dumps({"inflight": n}))
        else:
            with inflight_lock:
                inflight += 1
            try:
                self._reply(200, json.dumps({"color": COLOR, "tag": TAG}))
            finally:
                with inflight_lock:
                    inflight -= 1

    def do_POST(self):
        global inflight
        parsed = urlparse(self.path)
        secs = float(parse_qs(parsed.query).get("s", ["0"])[0])
        length = int(self.headers.get("Content-Length", 0))
        self.rfile.read(length)
        with inflight_lock:
            inflight += 1
        try:
            time.sleep(secs)
            self._reply(200, json.dumps({"color": COLOR, "tag": TAG, "slept": secs}))
        finally:
            with inflight_lock:
                inflight -= 1


def migrate():
    print(f"[migrate] tag={TAG} running migrations...", flush=True)
    time.sleep(1)
    code = int(os.environ.get("MIGRATE_EXIT", "0"))
    print(f"[migrate] done, exit={code}", flush=True)
    sys.exit(code)


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "migrate":
        migrate()
    server = ThreadingHTTPServer(("0.0.0.0", 8000), Handler)
    # Idle keep-alive connections must not block the stop: daemon threads,
    # and SIGTERM waits only for in-flight requests before exiting.
    server.daemon_threads = True

    def on_term(_sig, _frm):
        print(f"[{COLOR}] SIGTERM: draining...", flush=True)
        threading.Thread(target=server.shutdown).start()

    signal.signal(signal.SIGTERM, on_term)
    print(f"[{COLOR}] serving tag={TAG} on :8000", flush=True)
    server.serve_forever()
    while True:
        with inflight_lock:
            if inflight == 0:
                break
        time.sleep(0.2)
    print(f"[{COLOR}] drained, bye", flush=True)


if __name__ == "__main__":
    main()
