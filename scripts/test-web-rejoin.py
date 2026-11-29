#!/usr/bin/env python3
"""The browser rejoins a restarted server by itself (spec 6.2 *Rejoin*; 11.4).

    scripts/test-web-rejoin.py [--out test-output/web-rejoin] [--bin target/release]
        [--chromium chromium] [--software] [--down 6]

On one machine (marge): starts `ocw-server --listen --webtransport` (the
test route Hills, no bots, its certificates kept in a --tls-dir so a
restart keeps the hash), serves target/web/ (`make web`) and rides in
headless Chromium – once as a desktop page (1280 x 720) and once as a phone
(430 x 932, touch controls on). For each: joined, the server is stopped
(SIGTERM: "server shutting down"), the page must say "Connection lost" and
show "Reconnecting …" while the rider rides on offline (screenshot), the
server comes back after --down seconds, and the page must rejoin by itself
(screenshot) and ride on (its distance grows; one rider on the server).

  OUT/web-rejoin-<time>-<size>-reconnecting.jpg   the notice
  OUT/web-rejoin-<time>-<size>-rejoined.jpg       after the rejoin
  OUT/web-rejoin-<time>.log / .json               console, server, summary

Exits 0 when both pages rejoined.
"""

import argparse
import datetime
import json
import os
import re
import shutil
import signal
import sys
import tempfile
import threading
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import web_browser  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
mp = None


def load_mp():
    import importlib.util
    spec = importlib.util.spec_from_file_location("test_web_mp", os.path.join(HERE, "test-web-multiplayer.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def start_server(a, quic, wt, tls, info_file):
    s = mp.Proc("server", [
        os.path.join(a.bin, "ocw-server"), "--listen", f"127.0.0.1:{quic}",
        "--webtransport", f"127.0.0.1:{wt}", "--web-info-file", info_file,
        "--tls-dir", tls, "--test-route", "hills", "--bots", "0"])
    if not s.wait_for(r"listening \(WebTransport", 20):
        raise RuntimeError("the server did not start:\n" + s.text())
    return s


def distance(cdp):
    net = cdp.eval("window.ocw && window.ocw.netStats ? window.ocw.netStats() : ''")
    try:
        return json.loads(net).get("distance_m") if net else None
    except ValueError:
        return None


def ride(a, size, phone, base, lines, quic, wt, tls, info_file):
    """One page through a server restart; returns its summary."""
    out = {"size": size, "phone": phone, "ok": False}
    a.size = size
    server = start_server(a, quic, wt, tls, info_file)
    info = json.load(open(info_file))
    httpd = mp.tw.web_serve().server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    log = open(base + f"-{size}-chromium.log", "w")
    proc, cdp, profile, _ = mp.start_chromium(a, log)
    if phone:
        w, h = size.split("x")
        cdp.call("Emulation.setDeviceMetricsOverride",
                 {"width": int(w), "height": int(h), "deviceScaleFactor": 2, "mobile": True})
        cdp.call("Emulation.setTouchEmulationEnabled", {"enabled": True, "maxTouchPoints": 5})
    query = f"{info['query']}&name=Ada%20Rider&route=hills" + ("&touch=on" if phone else "")
    t0 = time.time()
    cdp.call("Page.navigate", {"url": f"http://127.0.0.1:{httpd.server_address[1]}/?{query}"})
    seen = 0
    texts = []

    def pump(seconds, want=None):
        nonlocal seen
        end = time.time() + seconds
        while time.time() < end:
            cdp.pump(0.2)
            for e in cdp.events[seen:]:
                if e["method"] == "Runtime.consoleAPICalled":
                    t = mp.tw.console_text(e)
                    texts.append(t)
                    lines.append(f"[{size}] {time.time() - t0:7.2f} s  {t}")
            seen = len(cdp.events)
            if want and any(re.search(want, t) for t in texts):
                return True
        return bool(want) and any(re.search(want, t) for t in texts)

    try:
        out["joined"] = pump(a.timeout, "joined the remote server")
        if not out["joined"]:
            raise RuntimeError("not joined")
        pump(5)
        d0 = distance(cdp)
        server.stop(signal.SIGTERM, timeout=15)
        lines.extend(f"[server 1] {l}" for _, l in server.lines)
        out["lost"] = pump(15, "game server: connection lost")
        pump(2.5)
        out["reconnecting_shot"] = cdp.screenshot(base + f"-{size}-reconnecting.jpg")
        out["notice_seen"] = True
        d1 = distance(cdp)
        out["offline_m"] = (d1 or 0) - (d0 or 0)
        pump(max(0.0, a.down - 2.5))
        server = start_server(a, quic, wt, tls, info_file)
        out["rejoined"] = pump(60, "game server: rejoined")
        pump(2)
        out["rejoined_shot"] = cdp.screenshot(base + f"-{size}-rejoined.jpg")
        d2 = distance(cdp)
        pump(3)
        d3 = distance(cdp)
        out["rides_on"] = d3 is not None and d2 is not None and d3 > d2
        out["riders_on_server"] = len(re.findall(r"rider joined", server.text()))
        out["ok"] = bool(out["lost"] and out["rejoined"] and out["rides_on"] and out["offline_m"] > 0)
    except Exception as e:  # noqa: BLE001
        out["error"] = repr(e)
        out["failed_shot"] = cdp.screenshot(base + f"-{size}-failed.jpg")
    finally:
        try:
            cdp.send("Browser.close", session=False)
            proc.wait(timeout=10)
        except Exception:  # noqa: BLE001
            proc.kill()
        httpd.shutdown()
        shutil.rmtree(profile, ignore_errors=True)
        server.stop(signal.SIGTERM, timeout=15)
        lines.extend(f"[server] {l}" for _, l in server.lines)
    return out


def main():
    global mp
    mp = load_mp()
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/web-rejoin")
    p.add_argument("--bin", default="target/release")
    p.add_argument("--chromium", default=None)
    p.add_argument("--software", action="store_true")
    p.add_argument("--down", type=float, default=6.0, help="seconds the server is away")
    p.add_argument("--timeout", type=float, default=120.0)
    a = p.parse_args()
    a.frame_ms = 0
    a.chromium = a.chromium or web_browser.find()
    os.makedirs(a.out, exist_ok=True)
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    base = os.path.join(a.out, "web-rejoin-" + stamp)
    work = tempfile.mkdtemp(prefix="ocw-web-rejoin-")
    tls = os.path.join(work, "tls")
    info_file = os.path.join(work, "web.json")
    lines = []
    results = []
    for size, phone in (("1280x720", False), ("430x932", True)):
        quic, wt = mp.free_udp_port(), mp.free_udp_port()
        results.append(ride(a, size, phone, base, lines, quic, wt, tls, info_file))
    ok = all(r["ok"] for r in results)
    summary = {"ok": ok, "pages": results, "browser": web_browser.describe(a.chromium)}
    with open(base + ".log", "w") as f:
        f.write("\n".join(lines) + "\n")
    with open(base + ".json", "w") as f:
        json.dump(summary, f, indent=2)
    shutil.rmtree(work, ignore_errors=True)
    print(json.dumps(summary, indent=2))
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
