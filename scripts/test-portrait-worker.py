#!/usr/bin/env python3
"""The portrait worker's hand-over (spec 9.2.1 P4) against a fake accounts
service on the loopback interface: `ocw-portrait serve` asks
GET /internal/portrait/next with its token (a wrong token is refused with
401 first), renders the one job (a seeded made-up rider), PUTs the three
PNGs to /internal/portrait/{job}; the fake checks the token, the hash and
the PNGs' sizes. The real service's side is tested in the private hosting repository.

    scripts/test-portrait-worker.py [--bin target/release/ocw-portrait] [--out DIR]
"""

import argparse
import base64
import http.server
import json
import os
import struct
import subprocess
import sys
import threading
import time

TOKEN = "portrait-test-token-not-a-secret"
HASH = "00000000c0ffee00"


def png_size(b):
    if b[:8] != b"\x89PNG\r\n\x1a\n" or b[12:16] != b"IHDR":
        return None
    return struct.unpack(">II", b[16:24])


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", default="target/release/ocw-portrait")
    ap.add_argument("--out", default="test-output/portrait/worker")
    ap.add_argument("--rider", default=None, help="a rider JSON (default: a made-up one)")
    a = ap.parse_args()
    os.makedirs(a.out, exist_ok=True)
    rider = {"name": "Gia Gravel", "weight_kg": 63.0, "hair_style": "bun", "hair_color": "#8a4b2a",
             "skin_tone": 9, "jersey_color": "#1f6fb2", "kit": "band", "kit_second": "#f2c230",
             "character_version": 2}
    if a.rider:
        with open(a.rider, encoding="utf-8") as f:
            rider = json.load(f)
    state = {"asked": 0, "refused": 0, "uploads": [], "served": False, "errors": []}

    class H(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def authed(self):
            if self.headers.get("authorization") != "Bearer " + TOKEN:
                state["refused"] += 1
                self.send_response(401)
                self.end_headers()
                return False
            return True

        def do_GET(self):
            if self.path != "/internal/portrait/next":
                self.send_response(404)
                self.end_headers()
                return
            if not self.authed():
                return
            state["asked"] += 1
            if state["served"]:
                self.send_response(204)
                self.end_headers()
                return
            state["served"] = True
            body = json.dumps({"job": "job-1", "hash": HASH, "rider": rider,
                               "kit": ["cap-cotton", "helmet-off"]}).encode()
            self.send_response(200)
            self.send_header("content-type", "application/json")
            self.send_header("content-length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_PUT(self):
            n = int(self.headers.get("content-length", "0"))
            body = self.rfile.read(n)
            if not self.authed():
                return
            if self.path != "/internal/portrait/job-1":
                state["errors"].append("PUT to " + self.path)
            up = json.loads(body)
            if up.get("hash") != HASH:
                state["errors"].append("hash %r" % up.get("hash"))
            for size in (512, 128, 64):
                png = base64.b64decode(up["png_%d" % size])
                if png_size(png) != (size, size):
                    state["errors"].append("png_%d is %r" % (size, png_size(png)))
                with open(os.path.join(a.out, "%s-%d.png" % (HASH, size)), "wb") as f:
                    f.write(png)
            state["uploads"].append(up.get("render_ms"))
            self.send_response(204)
            self.end_headers()

    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
    port = srv.server_address[1]
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    url = "http://127.0.0.1:%d" % port
    ok = True
    # A wrong token: refused, the worker keeps waiting (no job taken).
    env = dict(os.environ, OCW_PORTRAIT_TOKEN="wrong")
    p = subprocess.Popen([a.bin, "serve", "--accounts", url, "--poll-s", "0.5"], env=env,
                         stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    time.sleep(4)
    p.terminate()
    out, _ = p.communicate(timeout=20)
    if state["refused"] == 0 or state["served"]:
        print("FAIL: a wrong token was not refused")
        ok = False
    else:
        print("ok: a wrong token is refused (%d asks), no job taken" % state["refused"])
    # The right token: the job rendered and handed over, then idle polls.
    env["OCW_PORTRAIT_TOKEN"] = TOKEN
    p = subprocess.Popen([a.bin, "serve", "--accounts", url, "--poll-s", "0.5"], env=env,
                         stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    deadline = time.time() + 120
    while time.time() < deadline and not state["uploads"]:
        time.sleep(0.5)
    time.sleep(2)
    p.terminate()
    out, _ = p.communicate(timeout=20)
    lines = [l for l in out.splitlines() if l.startswith("portrait ")]
    print("\n".join(lines))
    if len(state["uploads"]) != 1 or state["errors"]:
        print("FAIL: uploads %r, errors %r" % (state["uploads"], state["errors"]))
        print(out[-3000:])
        ok = False
    elif state["asked"] < 3:
        print("FAIL: the worker stopped asking after the job (%d asks)" % state["asked"])
        ok = False
    else:
        print("ok: one job rendered in %s ms and handed over (512, 128, 64 px PNGs), %d asks"
              % (state["uploads"][0], state["asked"]))
    srv.shutdown()
    print("portrait worker: %s" % ("OK" if ok else "FAILED"))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
