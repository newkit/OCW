#!/usr/bin/env python3
"""Headless browser test of the "please update" notice (spec 4.7.5 E4a).

    scripts/test-web-update.py [--dir target/web] [--out test-output/web]
                               [--chromium chromium]

Puts a made-up grid root that needs a newer app (`min_app` 999.1, plus a
field this app does not know) into DIR/worlds/grid/newer-app/ (removed
afterwards), serves DIR on a free local port and opens the page with
`?world=<that root>#32N` in headless Chromium (WebGPU, muted), then checks:

  notice    the loading screen (`#ocw-status`) says "This world needs Open
            Cycling World 999.1 or newer – please update" under its
            heading                         -> OUT/web-update-<time>-notice.jpg

Writes OUT/web-update-<time>.log and .json; exits 0 when every check passed.
"""

import argparse
import datetime
import importlib.util
import json
import os
import shutil
import sys
import tempfile
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


tw = load("test_web", "test-web.py")
ws = load("web_serve", "web-serve.py")
sys.path.insert(0, HERE)
import web_browser  # noqa: E402

NOTICE = "This world needs Open Cycling World 999.1 or newer – please update"
ROOT = {
    "signed": {
        "format": 1,
        "min_app": "999.1",
        "version": "newer-app",
        "created_unix_s": 1_800_000_000,
        "source": "made up for the update notice",
        "zones": [],
        "manifests": [],
        "a_field_of_a_newer_builder": {"made_up": True},
    }
}


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/web")
    p.add_argument("--chromium", default=None)
    p.add_argument("--size", default="1280x720")
    p.add_argument("--timeout", type=float, default=90.0)
    a = p.parse_args()
    a.chromium = a.chromium or web_browser.find()
    missing = ws.missing_build(a.dir, ["ocw_web_bg.wasm"])
    if missing:
        sys.exit(missing)
    grid = os.path.join(a.dir, "worlds", "grid", "newer-app")
    os.makedirs(grid, exist_ok=True)
    with open(os.path.join(grid, "root.json"), "w") as f:
        json.dump(ROOT, f)
    os.makedirs(a.out, exist_ok=True)
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    base = os.path.join(a.out, f"web-update-{stamp}")
    httpd = ws.server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    origin = f"http://127.0.0.1:{httpd.server_address[1]}"
    url = f"{origin}/?world={origin}/worlds/grid/newer-app/root.json%2332N"
    w, h = a.size.split("x")
    profile = tempfile.mkdtemp(prefix="ocw-chromium-")
    log = open(base + ".log", "w")
    proc, cdp = tw.start_browser(a.chromium, tw.chromium_flags(profile, w, h), log)
    checks, shots, status = [], {}, ""
    try:
        targets = cdp.call("Target.getTargets", session=False)["targetInfos"]
        page = next(t for t in targets if t["type"] == "page")
        cdp.session = cdp.call("Target.attachToTarget",
                               {"targetId": page["targetId"], "flatten": True},
                               session=False)["sessionId"]
        for m in ("Runtime.enable", "Log.enable", "Page.enable"):
            cdp.call(m)
        cdp.call("Emulation.setDeviceMetricsOverride",
                 {"width": int(w), "height": int(h), "deviceScaleFactor": 1, "mobile": False})
        cdp.call("Page.navigate", {"url": url})
        end = time.time() + a.timeout
        while time.time() < end:
            status = cdp.eval("document.getElementById('ocw-status')?.hidden ? '' : "
                              "(document.getElementById('ocw-status')?.textContent || '')") or ""
            if NOTICE in status:
                break
            time.sleep(0.5)
        lines = [ln.strip() for ln in status.splitlines() if ln.strip()]
        ok = NOTICE in status
        checks.append({"name": "notice: the loading screen asks for an update",
                       "ok": ok, "detail": status[:500]})
        checks.append({"name": "notice: right under the heading",
                       "ok": len(lines) > 1 and lines[1] == NOTICE, "detail": lines[:3]})
        for c in checks:
            print(("ok   " if c["ok"] else "FAIL ") + c["name"]
                  + ("" if c["ok"] else f": {c['detail']}"))
        time.sleep(1.0)
        shots["notice"] = cdp.screenshot(f"{base}-notice.jpg")
    finally:
        try:
            cdp.send("Browser.close", session=False)
            proc.wait(timeout=10)
        except Exception:  # noqa: BLE001
            proc.kill()
        shutil.rmtree(profile, ignore_errors=True)
        shutil.rmtree(grid, ignore_errors=True)
        httpd.shutdown()
    ok = bool(checks) and all(c["ok"] for c in checks)
    with open(base + ".json", "w") as f:
        json.dump({"url": url, "ok": ok, "status": status, "checks": checks, "shots": shots},
                  f, indent=2)
    log.close()
    print(f"{'OK' if ok else 'FAILED'}: {base}.json; screenshots: {', '.join(shots.values())}")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
