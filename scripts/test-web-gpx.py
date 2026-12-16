#!/usr/bin/env python3
"""Headless browser test of the browser's GPX import (spec 2.7 *GPX routes
for hosted rides*, stage 3).

    scripts/test-web-gpx.py [--dir target/web] [--out test-output/DATE/gpx-import-web]
                            [--grid data/s3d/grid-q11/d7] [--zone 32N]
                            [--root-pub data/s3d/keys/root.pub.json]
                            [--package data/s3d/pkg/d7.ocwpkg] [--gpu webgpu|webgl2]

Serves DIR on a free local port with the signed test grid GRID (linked
under DIR/worlds/gpx-test/VERSION/; its test root trusted with
`trust-root=HEX`, a development page) and makes a made-up GPX on its
roads: `world-builder route` between two points of the grid's middle
tiles on a throwaway copy of PACKAGE (the package the grid was cut from),
exported, renamed "Ada's forest loop", with times added (the import strips
them) and one stretch moved 120 m off the road (an off-road part kept,
G1 (b)). Then in headless Chromium (muted, a fake microphone):

  entry     Navi -> Routes shows "Import GPX ..."   -> OUT/gpx-web-<gpu>-<time>-entry.jpg
  import    the entry opens the page's file chooser (intercepted, the
            made-up GPX set); the preview page counts the map blocks
            ("fetching N of M"), then shows the map, the report, the name
                                                     -> -preview.jpg
  ride      "Ride this route": the page starts again with ?route=gpx:KEY
            and rides the imported route             -> -riding.jpg
  listed    after a reload Navi -> Routes lists it ("imported")
                                                     -> -listed.jpg

Writes OUT/gpx-web-<gpu>-<time>.log and .json; exits 0 when every check
passed. Made-up names only; nothing is published.
"""

import argparse
import datetime
import importlib.util
import json
import math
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

NAME = "Ada's forest loop"
RENAMED = "Bea's forest loop"


def utm_to_latlon(e, n, zone, north=True):
    """UTM (m) to latitude, longitude (degrees), WGS 84."""
    a, f, k0 = 6378137.0, 1 / 298.257223563, 0.9996
    e2 = f * (2 - f)
    ep2 = e2 / (1 - e2)
    x, y = e - 500000.0, n if north else n - 10000000.0
    m = y / k0
    mu = m / (a * (1 - e2 / 4 - 3 * e2 ** 2 / 64 - 5 * e2 ** 3 / 256))
    e1 = (1 - math.sqrt(1 - e2)) / (1 + math.sqrt(1 - e2))
    p1 = (mu + (3 * e1 / 2 - 27 * e1 ** 3 / 32) * math.sin(2 * mu)
          + (21 * e1 ** 2 / 16 - 55 * e1 ** 4 / 32) * math.sin(4 * mu)
          + (151 * e1 ** 3 / 96) * math.sin(6 * mu))
    c1 = ep2 * math.cos(p1) ** 2
    t1 = math.tan(p1) ** 2
    n1 = a / math.sqrt(1 - e2 * math.sin(p1) ** 2)
    r1 = a * (1 - e2) / (1 - e2 * math.sin(p1) ** 2) ** 1.5
    d = x / (n1 * k0)
    lat = p1 - (n1 * math.tan(p1) / r1) * (
        d ** 2 / 2 - (5 + 3 * t1 + 10 * c1 - 4 * c1 ** 2 - 9 * ep2) * d ** 4 / 24
        + (61 + 90 * t1 + 298 * c1 + 45 * t1 ** 2 - 252 * ep2 - 3 * c1 ** 2) * d ** 6 / 720)
    lon = (d - (1 + 2 * t1 + c1) * d ** 3 / 6
           + (5 - 2 * c1 + 28 * t1 - 3 * c1 ** 2 + 8 * ep2 + 24 * t1 ** 2) * d ** 5 / 120) / math.cos(p1)
    return math.degrees(lat), (zone - 1) * 6 - 180 + 3 + math.degrees(lon)


def world_builder():
    subprocess.run(["cargo", "build", "-q", "--release", "-p", "world-builder"], check=True)
    wb = "target/release/world-builder"
    return wb if os.path.exists(wb) else wb + ".exe"


def middle_points(grid):
    """Two points ~6 km apart east - west through the middle of the grid's
    tiles (lat, lon)."""
    with open(os.path.join(grid, "grid.json")) as f:
        z = json.load(f)["zones"][0]
    zone = int(re.match(r"\d+", z["zone"]).group(0))
    keys = [t["name"].split("/") for t in z["tiles"]]
    es = sorted(int(k[1]) for k in keys)
    ns = sorted(int(k[2]) for k in keys)
    e, n = es[len(es) // 2] * 1000.0 + 500.0, ns[len(ns) // 2] * 1000.0 + 500.0
    return utm_to_latlon(e - 3000.0, n, zone), utm_to_latlon(e + 3000.0, n, zone)


def made_up_gpx(wb, package, grid, out):
    """The made-up GPX (see the module) written to `out`; returns its point
    count."""
    tmp = tempfile.mkdtemp(prefix="ocw-webgpx-", dir=os.environ.get("TMPDIR"))
    try:
        pkg = os.path.join(tmp, "copy.ocwpkg")
        shutil.copy(package, pkg)
        if os.path.exists(package + ".manifest.json"):
            shutil.copy(package + ".manifest.json", pkg + ".manifest.json")
        a, b = middle_points(grid)
        subprocess.run([wb, "route", "--world", pkg, "--name", "forest",
                        "--from", f"{a[0]:.6f},{a[1]:.6f}", "--to", f"{b[0]:.6f},{b[1]:.6f}"],
                       check=True, stdout=subprocess.DEVNULL)
        exp = os.path.join(tmp, "gpx")
        subprocess.run([wb, "routes", "--world", pkg, "--export-dir", exp],
                       check=True, stdout=subprocess.DEVNULL)
        src = next(os.path.join(exp, f) for f in os.listdir(exp) if f.endswith(".gpx"))
        with open(src) as f:
            text = f.read()
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    pts = [(float(la), float(lo)) for la, lo in
           re.findall(r'<trkpt lat="([-0-9.]+)" lon="([-0-9.]+)"', text)]
    eles = re.findall(r"<ele>([-0-9.]+)</ele>", text)
    # One stretch in the middle third moved 120 m off the road (north of
    # it): an off-road part of the track.
    lo_i, hi_i = len(pts) * 2 // 5, len(pts) * 3 // 5
    out_pts = []
    for i, (la, lo) in enumerate(pts):
        if lo_i < i < hi_i:
            w = math.sin(math.pi * (i - lo_i) / (hi_i - lo_i))
            la += w * 120.0 / 111_195.0
        out_pts.append((la, lo))
    lines = ['<?xml version="1.0" encoding="UTF-8"?>',
             '<gpx version="1.1" creator="Made-up watch" xmlns="http://www.topografix.com/GPX/1/1">',
             f"<trk><name>{NAME.replace(chr(39), '&apos;')}</name><trkseg>"]
    for i, (la, lo) in enumerate(out_pts):
        ele = f"<ele>{eles[i]}</ele>" if i < len(eles) else ""
        lines.append(f'<trkpt lat="{la:.7f}" lon="{lo:.7f}">{ele}'
                     f"<time>2026-12-16T09:{(i // 60) % 60:02d}:{i % 60:02d}Z</time></trkpt>")
    lines.append("</trkseg></trk></gpx>")
    with open(out, "w") as f:
        f.write("\n".join(lines) + "\n")
    return len(out_pts)


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default=None)
    p.add_argument("--grid", default="data/s3d/grid-q11/d7")
    p.add_argument("--zone", default="32N")
    p.add_argument("--root-pub", default="data/s3d/keys/root.pub.json")
    p.add_argument("--package", default="data/s3d/pkg/d7.ocwpkg")
    p.add_argument("--gpx", default=None, help="a made-up GPX to import instead of making one")
    p.add_argument("--gpu", default="webgpu", choices=["webgpu", "webgl2"])
    p.add_argument("--chromium", default=None)
    p.add_argument("--size", default="1280x720")
    p.add_argument("--timeout", type=float, default=180.0)
    a = p.parse_args()
    a.chromium = a.chromium or web_browser.find()
    a.out = a.out or os.path.join("test-output", datetime.date.today().isoformat(), "gpx-import-web")
    missing = ws.missing_build(a.dir, ["ocw_web_bg.wasm"])
    if missing:
        sys.exit(missing)
    grid = os.path.abspath(a.grid)
    with open(os.path.join(grid, "root.json")) as f:
        version = json.load(f)["signed"]["version"]
    with open(a.root_pub) as f:
        root = json.load(f)["public_key"]
    os.makedirs(a.out, exist_ok=True)
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    base = os.path.join(a.out, f"gpx-web-{a.gpu}-{stamp}")
    gpx = a.gpx or base + ".gpx"
    if not a.gpx:
        n = made_up_gpx(world_builder(), a.package, grid, gpx)
        print(f"made-up GPX: {n} points -> {gpx}")
    worlds = os.path.join(a.dir, "worlds", "gpx-test")
    os.makedirs(worlds, exist_ok=True)
    link = os.path.join(worlds, version)
    if os.path.islink(link) or os.path.exists(link):
        if os.path.islink(link):
            os.unlink(link)
        else:
            shutil.rmtree(link)
    os.symlink(grid, link)
    httpd = ws.server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    origin = f"http://127.0.0.1:{httpd.server_address[1]}"
    world = f"{origin}/worlds/gpx-test/{version}/root.json%23{a.zone}"
    common = (f"allow-unsigned=1&trust=dev&trust-root={root}&name=Bea+Climber&bots=0"
              f"&routes=off&quality=low&lean=0")
    url = f"{origin}/?world={world}&free=1&{common}"
    w, h = a.size.split("x")
    profile = tempfile.mkdtemp(prefix="ocw-chromium-", dir=os.environ.get("TMPDIR"))
    log = open(base + ".log", "w")
    proc, cdp = tw.start_browser(a.chromium, tw.chromium_flags(profile, w, h, gpu=a.gpu), log)
    lines, checks, shots = [], [], {}
    try:
        targets = cdp.call("Target.getTargets", session=False)["targetInfos"]
        page = next(t for t in targets if t["type"] == "page")
        cdp.session = cdp.call("Target.attachToTarget",
                               {"targetId": page["targetId"], "flatten": True},
                               session=False)["sessionId"]
        for m in ("Runtime.enable", "Log.enable", "Page.enable", "Network.enable", "DOM.enable"):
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
            ui.pump(0.5)
            path = cdp.screenshot(f"{base}-{name}.jpg")
            shots[name] = path
            return path

        def routes_page(want=None, timeout=60.0):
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

        ready_re = r"local server running.*ticks|world ready:|solo ride: session started"
        # 1. The entry.
        mark = len(cdp.events)
        cdp.call("Page.navigate", {"url": url})
        ready = wait(lambda: said(ready_re, mark), a.timeout)
        check("start: the grid world rides", ready)
        ui.pump(4.0)
        ok, m = routes_page("Import GPX")
        items = m.get("items") or []
        check("entry: Navi -> Routes has Import GPX ...", any(i.startswith("Import GPX") for i in items), items)
        ui.focus_item("Import GPX")
        shot("entry")
        # 2. The chooser (intercepted): the made-up GPX.
        cdp.call("Page.setInterceptFileChooserDialog", {"enabled": True})
        mark = len(cdp.events)
        ui.key("Enter")
        chooser = None
        end = time.time() + 10
        while time.time() < end and chooser is None:
            ui.pump(0.2)
            chooser = next((e for e in cdp.events[mark:] if e["method"] == "Page.fileChooserOpened"), None)
        check("import: the entry opens the page's file chooser", chooser is not None)
        if chooser is not None:
            cdp.call("DOM.setFileInputFiles", {"files": [os.path.abspath(gpx)],
                                               "backendNodeId": chooser["params"]["backendNodeId"]})
        else:
            with open(gpx) as f:
                cdp.eval(f"window.ocw.importGpx({json.dumps(os.path.basename(gpx))}, {json.dumps(f.read())})")
        seen_fetch = []

        def preview_ready():
            mm = ui.menu()
            text = " ".join(mm.get("text") or [])
            if "map blocks" in text and "fetching" in text:
                seen_fetch.append(text)
            return mm.get("title") == "Imported GPX" and any(
                i.startswith("Ride this route") for i in (mm.get("items") or []))
        got = wait(preview_ready, 120)
        m = ui.menu()
        text = m.get("text") or []
        check("import: the preview page shows the finished import", got, m)
        check("import: the report names the map blocks fetched",
              any("map blocks fetched" in t for t in text), text)
        check("import: an off-road part is kept",
              any("off-road part" in t for t in text), text)
        lines.append(f"progress seen: {seen_fetch[:3]}")
        lines.append(f"report: {text}")
        # The name: typed into its row (key events, as a keyboard sends
        # them).
        def press(key, code, vk, text=""):
            down = {"type": "keyDown", "key": key, "code": code,
                    "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk}
            if text:
                down["text"] = text
            cdp.call("Input.dispatchKeyEvent", down)
            cdp.call("Input.dispatchKeyEvent", {"type": "keyUp", "key": key, "code": code,
                                                "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk})
            ui.pump(0.05)

        def type_char(c):
            if c == " ":
                press(" ", "Space", 32, " ")
            elif c == "'":
                press("'", "Quote", 222, "'")
            else:
                press(c, "Key" + c.upper(), ord(c.upper()), c)

        ui.focus_item("Name")
        ui.key("Enter")
        for _ in range(len(NAME) + 2):
            press("Backspace", "Backspace", 8)
        for c in RENAMED:
            type_char(c)
        ui.key("Enter")
        ui.pump(0.5)
        m = ui.menu()
        check("preview: the name is edited", any(RENAMED in i for i in (m.get("items") or [])), m.get("items"))
        ui.focus_item("Ride this route")
        shot("preview")
        # 3. Ride.
        mark = len(cdp.events)
        ui.key("Enter")
        moved = wait(lambda: "route=gpx" in (cdp.eval("location.search") or ""), 30)
        check("ride: the page starts again with ?route=gpx:KEY", moved, cdp.eval("location.search"))
        rides = wait(lambda: said(r"world ride: imported route " + re.escape(RENAMED), mark), a.timeout)
        check("ride: the imported route rides", rides)
        # The ride's scene is drawn once the world load says so (the
        # server's ready line comes earlier, under the loading screen).
        wait(lambda: said(r"scene rebuilt: riding", mark), a.timeout)
        ui.pump(10.0)
        shot("riding")
        # 4. After a reload: listed.
        mark = len(cdp.events)
        cdp.call("Page.reload", {})
        wait(lambda: said(ready_re, mark), a.timeout)
        ui.pump(4.0)
        ok, m = routes_page(RENAMED)
        listed = [i for i in (m.get("items") or []) if i.startswith(RENAMED)]
        check("listed: after a reload Navi -> Routes lists the imported route", bool(listed), m.get("items"))
        ui.focus_item(RENAMED)
        shot("listed")
        ui.close_menu()
    finally:
        ui_lines = lines
        try:
            cdp.send("Browser.close", session=False)
            proc.wait(timeout=10)
        except Exception:  # noqa: BLE001
            proc.kill()
        shutil.rmtree(profile, ignore_errors=True)
        httpd.shutdown()
        if os.path.islink(link):
            os.unlink(link)
    ok = bool(checks) and all(c["ok"] for c in checks)
    with open(base + ".json", "w") as f:
        json.dump({"gpu": a.gpu, "grid": version, "gpx": gpx, "ok": ok,
                   "checks": checks, "shots": shots}, f, indent=2)
    log.write("\n".join(ui_lines) + "\n")
    log.close()
    print(f"{'OK' if ok else 'FAILED'}: {base}.json; screenshots: {', '.join(shots.values())}")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
