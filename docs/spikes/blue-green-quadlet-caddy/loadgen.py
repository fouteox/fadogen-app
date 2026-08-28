#!/usr/bin/env python3
"""PROTOTYPE — continuous traffic generator measuring lost requests (#76).

Hits http://127.0.0.1:80/ with N keep-alive workers plus M fresh-connection
workers. Every request is logged; any non-200 or transport error counts as a
lost request. Prints a summary and the timeline of color transitions.

Usage: loadgen.py <duration_seconds> <csv_out>
"""
import http.client
import json
import sys
import threading
import time

DURATION = float(sys.argv[1])
CSV = sys.argv[2]
KEEPALIVE_WORKERS = 4
FRESH_WORKERS = 2
PAUSE = 0.01  # per-worker pause between requests

lock = threading.Lock()
rows = []  # (t, ok, detail, latency_ms)
stop_at = time.monotonic() + DURATION


def record(t, ok, detail, lat):
    with lock:
        rows.append((t, ok, detail, lat))


def one_request(conn):
    conn.request("GET", "/", headers={"Host": "demo.test"})
    resp = conn.getresponse()
    body = resp.read()
    if resp.status == 200:
        d = json.loads(body)
        return True, f"{d['color']}:{d['tag']}"
    return False, f"HTTP{resp.status}"


def keepalive_worker():
    # A reused idle connection the server just closed is retried once on a
    # fresh connection, like every spec-compliant HTTP client (browsers, curl,
    # requests). Success on retry = "recovered" (the stale keep-alive race),
    # not a lost request. Failure on the fresh retry = hard loss.
    conn = None
    while time.monotonic() < stop_at:
        t0 = time.monotonic()
        reused = conn is not None
        try:
            if conn is None:
                conn = http.client.HTTPConnection("127.0.0.1", 80, timeout=5)
            ok, detail = one_request(conn)
            record(t0, ok, detail, (time.monotonic() - t0) * 1000)
        except Exception as e:
            conn = None
            if reused:
                try:
                    conn = http.client.HTTPConnection("127.0.0.1", 80, timeout=5)
                    ok, detail = one_request(conn)
                    record(t0, ok, f"recovered({type(e).__name__})->{detail}", (time.monotonic() - t0) * 1000)
                except Exception as e2:
                    conn = None
                    record(t0, False, type(e2).__name__, (time.monotonic() - t0) * 1000)
            else:
                record(t0, False, type(e).__name__, (time.monotonic() - t0) * 1000)
        time.sleep(PAUSE)


def fresh_worker():
    while time.monotonic() < stop_at:
        t0 = time.monotonic()
        try:
            conn = http.client.HTTPConnection("127.0.0.1", 80, timeout=5)
            ok, detail = one_request(conn)
            record(t0, ok, detail, (time.monotonic() - t0) * 1000)
            conn.close()
        except Exception as e:
            record(t0, False, type(e).__name__, (time.monotonic() - t0) * 1000)
        time.sleep(PAUSE)


threads = [threading.Thread(target=keepalive_worker) for _ in range(KEEPALIVE_WORKERS)]
threads += [threading.Thread(target=fresh_worker) for _ in range(FRESH_WORKERS)]
t_start = time.monotonic()
for t in threads:
    t.start()
for t in threads:
    t.join()

rows.sort()
with open(CSV, "w") as f:
    f.write("t_rel_s,ok,detail,latency_ms\n")
    for t, ok, detail, lat in rows:
        f.write(f"{t - t_start:.3f},{int(ok)},{detail},{lat:.1f}\n")

total = len(rows)
failures = [(t - t_start, d) for t, ok, d, _ in rows if not ok]
recovered = [(t - t_start, d) for t, ok, d, _ in rows if ok and d.startswith("recovered")]
transitions = []
last = None
for t, ok, detail, _ in rows:
    if ok:
        detail = detail.split("->")[-1]
        if detail != last:
            transitions.append((t - t_start, detail))
            last = detail
lats = sorted(lat for _, ok, _, lat in rows if ok)
p99 = lats[int(len(lats) * 0.99)] if lats else 0
print(
    f"total={total} rps={total / DURATION:.0f} hard_failures={len(failures)} "
    f"recovered_races={len(recovered)} p99={p99:.1f}ms"
)
for t, d in transitions:
    print(f"  serving {d} from t={t:.3f}s")
for t, d in recovered:
    print(f"  RACE t={t:.3f}s {d}")
for t, d in failures[:20]:
    print(f"  LOST t={t:.3f}s {d}")
if len(failures) > 20:
    print(f"  ... {len(failures) - 20} more")
