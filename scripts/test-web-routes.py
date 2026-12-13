#!/usr/bin/env python3
"""Headless browser test of Navi -> Routes in the browser app (spec 2.7 Q1 (a)).

    scripts/test-web-routes.py [--dir target/web] [--out test-output/web]
                               [--package data/pilot/liechtenstein.ocwpkg]
                               [--route vaduz-malbun] [--chromium chromium]

Publishes the package into DIR/worlds/ and a route library beside the page
(DIR/routes/: `routes.json` and the GPX files, as `world-builder
route-index` writes them) with one route on the package's roads that is not
a package route ("Schaan - Planken"), signed by a throwaway test key
(deleted afterwards, never committed) whose root the page trusts
(`trust-root=HEX`, a development page). Serves DIR on a free local port and
opens the page with `?world=<id>&route=<package route>` in headless
Chromium (WebGPU), then checks:

  list      Navi -> Routes lists the package's route and the library's
            ("download")                       -> OUT/web-routes-<time>-list.jpg
  choose    `ride.library-route ID`: fetched, checked by SHA-256, kept;
            the page starts again with `?route=ID` and rides it
                                               -> -riding.jpg
  kept      the list says "library"            -> -kept.jpg
  offline   with the library's URLs blocked, a reload rides the kept route
                                               -> -offline.jpg

Writes OUT/web-routes-<time>.log and .json; exits 0 when every check passed.
"""

import argparse
import datetime
import importlib.util
import json
import os
import re
import shutil
import subprocess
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
import web_ui_test  # noqa: E402

LIB_ROUTE = "Schaan - Planken"


def world_builder():
    subprocess.run(["cargo", "build", "-q", "--release", "-p", "world-builder"], check=True)
    wb = "target/release/world-builder"
    return wb if os.path.exists(wb) else wb + ".exe"


def package_id(package):
    def find(v):
        if isinstance(v, dict):
            if "id" in v and "files" in v:
                return v["id"]
            for x in v.values():
                r = find(x)
                if r:
                    return r
        return None
    with open(package + ".manifest.json") as f:
        return find(json.load(f))


def publish(wb, package, web_dir):
    """The package into web_dir/worlds/, the library into web_dir/routes/;
    returns (world id, library route id, root public key hex)."""
    wid = package_id(package)
    if not wid:
        sys.exit(f"{package}: no package id in its manifest")
    subprocess.run([wb, "publish", package, "--out", os.path.join(web_dir, "worlds")],
                   check=True, stdout=subprocess.DEVNULL)
    tmp = tempfile.mkdtemp(prefix="ocw-webroutes-")
    try:
        extra = os.path.join(tmp, "extra.ocwpkg")
        shutil.copy(package, extra)
        shutil.copy(package + ".manifest.json", extra + ".manifest.json")
        subprocess.run([wb, "route", "--world", extra, "--name", LIB_ROUTE,
                        "--from", "47.1650,9.5095", "--to", "47.1855,9.5440"],
                       check=True, stdout=subprocess.DEVNULL)
        subprocess.run([wb, "routes", "--world", extra, "--export-dir", os.path.join(tmp, "gpx")],
                       check=True, stdout=subprocess.DEVNULL)
        lib = os.path.join(tmp, "lib")
        os.makedirs(lib)
        shutil.copy(os.path.join(tmp, "gpx", "Schaan_-_Planken.gpx"),
                    os.path.join(lib, "schaan-planken.gpx"))
        keys = os.path.join(tmp, "keys")
        subprocess.run([wb, "keys", "init-root", "--name", "Route library test root", "--dir", keys],
                       check=True, stdout=subprocess.DEVNULL)
        subprocess.run([wb, "keys", "new-signing", "--name", "routes-test", "--root",
                        os.path.join(keys, "root.key"), "--days", "2", "--out",
                        os.path.join(keys, "routes.key")], check=True, stdout=subprocess.DEVNULL)
        routes = os.path.join(web_dir, "routes")
        shutil.rmtree(routes, ignore_errors=True)
        subprocess.run([wb, "route-index", "--world", wid, "--gpx-dir", lib, "--out", routes,
                        "--key", os.path.join(keys, "routes.key")], check=True,
                       stdout=subprocess.DEVNULL)
        with open(os.path.join(keys, "root.pub.json")) as f:
            root = json.load(f)["public_key"]
        return wid, wid.rsplit("/", 1)[-1] + "/schaan-planken", root
    finally:
        # The throwaway key never outlives the test.
        shutil.rmtree(tmp, ignore_errors=True)


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/web")
    p.add_argument("--package", default="data/pilot/liechtenstein.ocwpkg")
    p.add_argument("--route", default="vaduz-malbun")
    p.add_argument("--chromium", default=None)
    p.add_argument("--size", default="1280x720")
    p.add_argument("--timeout", type=float, default=150.0)
    a = p.parse_args()
    a.chromium = a.chromium or web_browser.find()
    missing = ws.missing_build(a.dir, ["ocw_web_bg.wasm"])
    if missing:
        sys.exit(missing)
    if not os.path.isfile(a.package):
        sys.exit(f"{a.package}: no such package")
    wid, lib_id, root = publish(world_builder(), a.package, a.dir)
    os.makedirs(a.out, exist_ok=True)
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    base = os.path.join(a.out, f"web-routes-{stamp}")
    httpd = ws.server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    origin = f"http://127.0.0.1:{httpd.server_address[1]}"
    common = f"allow-unsigned=1&trust=dev&trust-root={root}&name=Bea+Climber&bots=1"
    url = f"{origin}/?world={wid}&route={a.route}&{common}"
    w, h = a.size.split("x")
    profile = tempfile.mkdtemp(prefix="ocw-chromium-")
    log = open(base + ".log", "w")
    proc, cdp = tw.start_browser(a.chromium, tw.chromium_flags(profile, w, h), log)
    lines, checks, shots = [], [], {}
    try:
        targets = cdp.call("Target.getTargets", session=False)["targetInfos"]
        page = next(t for t in targets if t["type"] == "page")
        cdp.session = cdp.call("Target.attachToTarget",
                               {"targetId": page["targetId"], "flatten": True},
                               session=False)["sessionId"]
        for m in ("Runtime.enable", "Log.enable", "Page.enable", "Network.enable"):
            cdp.call(m)
        cdp.call("Emulation.setDeviceMetricsOverride",
                 {"width": int(w), "height": int(h), "deviceScaleFactor": 1, "mobile": False})
        ui = web_ui_test.UiTest(cdp, base, lines, a.out)

        def check(name, ok, detail=""):
            checks.append({"name": name, "ok": bool(ok), "detail": str(detail)[:300]})
            print(("ok   " if ok else "FAIL ") + name + (f": {detail}" if not ok else ""))

        def said(pattern, since):
            return any(e["method"] == "Runtime.consoleAPICalled"
                       and re.search(pattern, tw.console_text(e))
                       for e in cdp.events[since:])

        def wait(pred, timeout):
            end = time.time() + timeout
            while time.time() < end:
                if pred():
                    return True
                ui.pump(0.2)
            return pred()

        def shot(name):
            path = cdp.screenshot(f"{base}-{name}.jpg")
            shots[name] = path
            return path

        def routes_page(want=None, timeout=90.0):
            # The menu opens once the page is past "Getting ready"; the
            # library's rows come when its index is in. Try again until then.
            end = time.time() + timeout
            while True:
                ui.close_menu()
                ui.console("menu open")
                ok = ui.open_item("Navi", "Navi") and ui.open_item("Routes", "Routes")
                ui.pump(0.8)
                m = ui.menu()
                items = m.get("items") or []
                done = ok and (want is None or any(i.startswith(want) for i in items))
                if done or time.time() > end:
                    return ok, m
                ui.close_menu()
                ui.pump(3.0)

        # 1. The list.
        mark = len(cdp.events)
        cdp.call("Page.navigate", {"url": url})
        ready = wait(lambda: said(r"local server running.*ticks", mark), a.timeout)
        check("start: the package route rides", ready)
        ui.pump(3.0)
        ok, m = routes_page(LIB_ROUTE)
        items = m.get("items") or []
        values = " | ".join(items)
        check("list: Navi -> Routes opens in the browser", ok, m.get("title"))
        check("list: the library's route is listed after the package's",
              any(i.startswith(LIB_ROUTE) for i in items) and items and not items[0].startswith(LIB_ROUTE),
              values)
        shot("list")
        # 2. Chosen: fetched, checked, kept; the page starts again on it.
        ui.close_menu()
        mark = len(cdp.events)
        ui.console(f'ride.library-route "{lib_id}"')
        moved = wait(lambda: f"route={lib_id}" in (cdp.eval("location.search") or ""), 30)
        check("choose: the page starts again with ?route=<library id>", moved,
              cdp.eval("location.search"))
        rides = wait(lambda: said(r"world ride: library route " + re.escape(LIB_ROUTE), mark), a.timeout)
        check("choose: the library route rides", rides)
        wait(lambda: said(r"local server running.*ticks", mark), 60)
        ui.pump(8.0)
        shot("riding")
        # 3. The list says it is kept.
        ok, m = routes_page()
        kept = [i for i in (m.get("items") or []) if i.startswith(LIB_ROUTE)]
        check("kept: the list marks it as kept (library)", ok, m.get("items"))
        shot("kept")
        ui.close_menu()
        # 4. Offline (the library's URLs blocked): the kept route rides.
        cdp.call("Network.setBlockedURLs", {"urls": ["*/routes/*"]})
        mark = len(cdp.events)
        cdp.call("Page.reload", {})
        again = wait(lambda: said(r"world ride: library route " + re.escape(LIB_ROUTE), mark), a.timeout)
        check("offline: a reload rides the kept route without the library", again)
        wait(lambda: said(r"local server running.*ticks", mark), 60)
        ui.pump(6.0)
        shot("offline")
        lines.append(f"kept rows: {kept}")
    finally:
        try:
            cdp.send("Browser.close", session=False)
            proc.wait(timeout=10)
        except Exception:  # noqa: BLE001
            proc.kill()
        shutil.rmtree(profile, ignore_errors=True)
        httpd.shutdown()
    ok = bool(checks) and all(c["ok"] for c in checks)
    with open(base + ".json", "w") as f:
        json.dump({"world": wid, "library_route": lib_id, "ok": ok,
                   "checks": checks, "shots": shots}, f, indent=2)
    log.write("\n".join(lines) + "\n")
    log.close()
    print(f"{'OK' if ok else 'FAILED'}: {base}.json; screenshots: {', '.join(shots.values())}")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
