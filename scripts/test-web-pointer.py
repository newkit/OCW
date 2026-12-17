#!/usr/bin/env python3
"""The mouse in the browser app at a fractional pixel ratio (spec 14 Phase 10,
10G *Pixel ratio*; the user's Firefox report of 2026-12-16: menu rows that
take no click, a camera that does not turn, "could not set cursor position"
per mouse move at devicePixelRatio 1.25).

    scripts/test-web-pointer.py [--dir target/web] [--out test-output/DATE/web-pointer-firefox]
                                [--engines firefox,chromium] [--ratios 1.25,1.5]
                                [--grid DIR] [--label after] [--size 1600x900]

Playwright (`make deps-webkit`; Firefox: `python -m playwright install
firefox` in the same venv; run it under `xvfb-run -a` – headless Firefox
has no WebGL driver, on a virtual X server it draws through Mesa) on the WebGL 2 build, a fresh profile, muted,
a made-up rider name. With --grid (a grid version's directory holding
root.json) the page rides that grid zone (32N, free ride) as ocw-test's
page does; without it the Hills route. In each engine and pixel ratio:

- the mouse moving over the canvas logs no "could not set cursor position";
- Esc opens the menu; every row of the main menu, hovered at the centre
  of its drawn box, takes the focus, and a click on *Settings* opens it;
  in Settings a value row's › arrow changes its value and ‹ puts it back;
  *Back* (clicked) goes up;
- a left-button drag on the ride turns the chase camera (camera.where's
  yaw), the wheel changes its distance;
- the same hover, wheel and drag while a field of the page has the
  keyboard focus (not the canvas).

Each pixel ratio runs at the presets of --qualities: Medium (the canvas
uncapped up to 2x, as the user's page drew at 1.25) and Low (capped at
1x: the pointer positions are rescaled, apps/web/src/pointer_scale.rs).

Writes OUT/<label>-<engine>-<ratio>-<quality>-*.png and OUT/<label>.json; prints a
summary line; exit 1 if a check failed.
"""
import argparse
import datetime
import importlib.util
import json
import os
import re
import sys
import subprocess
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


CURSOR_ERR = "could not set cursor position"


def png_first_pixel(data):
    """The first pixel (r, g, b) of a PNG (Playwright's 1 x 1 clip): the
    first row's filter adds nothing to the first pixel of the first row."""
    import struct
    import zlib
    pos, idat, color = 8, b"", 6
    while pos < len(data):
        n, kind = struct.unpack(">I4s", data[pos:pos + 8])
        body = data[pos + 8:pos + 8 + n]
        if kind == b"IHDR":
            color = body[9]
        elif kind == b"IDAT":
            idat += body
        pos += 12 + n
    raw = zlib.decompress(idat)
    return tuple(raw[1:4]) if color in (2, 6) else (raw[1],) * 3


def lit(rgb):
    """The menu's focused row (amber), not a plain one (grey)."""
    r, g, b = rgb
    return r > 100 and g > 60 and r - b > 60
VENV = os.environ.get("PLAYWRIGHT_VENV", os.path.expanduser("~/.cache/ocw/playwright-venv"))


def in_venv():
    try:
        import playwright  # noqa: F401
        return True
    except ImportError:
        return False


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--dir", default=os.path.join(ROOT, "target", "web"))
    p.add_argument("--out", default=os.path.join(ROOT, "test-output", datetime.date.today().isoformat(),
                                                 "web-pointer-firefox"))
    p.add_argument("--engines", default="firefox,chromium")
    p.add_argument("--ratios", default="1.25,1.5")
    p.add_argument("--grid", default="", help="a grid version's directory (root.json); else the Hills")
    p.add_argument("--label", default="run")
    p.add_argument("--size", default="1600x900")
    p.add_argument("--qualities", default="medium,low",
                   help="presets: medium leaves 1.25 / 1.5 uncapped, low caps the canvas at 1x")
    p.add_argument("--timeout", type=float, default=240.0)
    p.add_argument("--chromium-gl", default="swiftshader", choices=["swiftshader", "vulkan"],
                   help="Chromium's WebGL 2: SwiftShader (the same everywhere, slow) or ANGLE on Vulkan (the GPU)")
    p.add_argument("--python", default=None, help="a Python with Playwright (default: make deps-webkit's venv)")
    a = p.parse_args()
    if not in_venv():
        py = a.python or os.path.join(VENV, "bin", "python")
        if not os.path.exists(py):
            print("test-web-pointer: no Playwright here – run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    from playwright.sync_api import sync_playwright

    serve = load("web_serve", "web-serve.py")
    wb = load("web_browser", "web_browser.py")
    os.makedirs(a.out, exist_ok=True)
    root = os.path.abspath(a.dir)
    if a.grid:
        # The grid under worlds/grid/<version>/ beside the page (a link, as
        # the test server's site lays it out).
        ver = os.path.basename(os.path.normpath(a.grid))
        gdir = os.path.join(root, "worlds", "grid")
        os.makedirs(gdir, exist_ok=True)
        link = os.path.join(gdir, ver)
        if not os.path.exists(link):
            os.symlink(os.path.abspath(a.grid), link)
    httpd = serve.server(root)
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{httpd.server_address[1]}/"
    w, h = (int(x) for x in a.size.split("x"))

    results = {"label": a.label, "checks": [], "shots": [], "cursor_errors": {}}

    def check(name, ok, detail=""):
        results["checks"].append({"name": name, "ok": bool(ok), "detail": str(detail)[:400]})
        print(("PASS " if ok else "FAIL ") + name + ("" if ok else f"  {detail}"), flush=True)

    def run(engine, browser, ratio, quality):
        tag = f"{a.label}-{engine}-{ratio}-{quality}"
        # Firefox on a Linux desktop at 125 % is layout.css.devPixelsPerPx
        # (set at launch, below), not an emulated device: its canvas boxes
        # then come in the real device pixels.
        # No emulated viewport there either: the window's own size.
        if engine == "firefox":
            ctx = browser.new_context(no_viewport=True)
        else:
            ctx = browser.new_context(viewport={"width": w, "height": h}, device_scale_factor=ratio)
        pg = ctx.new_page()
        log = []
        pg.on("console", lambda m: log.append(m.text))
        pg.on("pageerror", lambda e: log.append(f"pageerror {e}"))
        q = f"gpu=webgl2&quality={quality}&name=Ada%20Rider"
        if a.grid:
            ver = os.path.basename(os.path.normpath(a.grid))
            url = f"{base}?{q}&world={base}worlds/grid/{ver}/root.json#32N&free=1"
        else:
            url = f"{base}?route=hills&{q}"
        pg.goto(url)
        try:
            pg.wait_for_function("(() => { try { return window.ocwFrames > 20 && window.ocw && window.ocw.steer"
                                 " && JSON.parse(window.ocw.steer() || '{}').riding; } catch (e) { return false; } })()",
                                 timeout=a.timeout * 1000)
        except Exception as e:  # noqa: BLE001
            check(f"{tag}: rides", False, repr(e))
            pg.screenshot(path=os.path.join(a.out, f"{tag}-no-ride.png"))
            with open(os.path.join(a.out, f"{tag}-console.log"), "w") as f:
                f.write("\n".join(log))
            ctx.close()
            return
        pg.wait_for_timeout(1500)
        vw, vh = pg.evaluate("[innerWidth, innerHeight]")
        env = pg.evaluate("JSON.stringify({dpr: devicePixelRatio, w: innerWidth, h: innerHeight,"
                          " cw: document.querySelector('canvas').width, ch: document.querySelector('canvas').height})")
        results.setdefault("env", {})[tag] = json.loads(env)

        def shot(what):
            path = os.path.join(a.out, f"{tag}-{what}.png")
            pg.screenshot(path=path)
            results["shots"].append(path)

        def menu():
            return json.loads(pg.evaluate("window.ocw.menu()") or "{}")

        def wait_menu(pred, timeout=4.0):
            end = time.time() + timeout
            m = menu()
            while time.time() < end:
                rows, items = m.get("rows") or [], m.get("items") or []
                # Every row and every value row's two arrows laid out.
                values = sum(1 for t in items if ":  < " in t and t.rstrip().endswith(">"))
                if pred(m) and (not m.get("open") or (rows and all(rows) and len(rows) == len(items)
                                                      and len(m.get("arrows") or []) >= 2 * values)):
                    return m
                pg.wait_for_timeout(100)
                m = menu()
            return m

        def console(line):
            pg.evaluate(f"window.ocw.console({json.dumps(line)})")
            pg.wait_for_timeout(300)

        def orbit():
            """camera.where's answer: a new line of the page's log (an
            older answer may still be the last one there)."""
            pat = r"camera orbit yaw (-?\d+), pitch (-?\d+), distance ([\d.]+)"
            before = len(log)
            console("camera.where")
            for _ in range(40):
                for ln in reversed(log[before:]):
                    m = re.search(pat, ln)
                    if m:
                        return float(m.group(1)), float(m.group(2)), float(m.group(3))
                pg.wait_for_timeout(100)
            return None

        def focused_becomes(i, tries=12):
            """The menu's focus once it is `i` (or after ~2 s)."""
            f = menu().get("focused")
            for _ in range(tries):
                if f == i:
                    break
                pg.wait_for_timeout(150)
                f = menu().get("focused")
            return f

        def centre(r):
            return r[0] + r[2] / 2, r[1] + r[3] / 2

        # 1. Moving the mouse over the ride: no cursor error.
        before = sum(CURSOR_ERR in ln for ln in log)
        for i in range(40):
            pg.mouse.move(vw * 0.2 + i * vw * 0.015, vh * 0.3 + (i % 7) * vh * 0.04)
            pg.wait_for_timeout(30)
        pg.wait_for_timeout(500)
        errs = sum(CURSOR_ERR in ln for ln in log) - before
        results["cursor_errors"][tag] = errs
        check(f"{tag}: mouse moves log no '{CURSOR_ERR}'", errs == 0, f"{errs} errors")

        # 2. The camera: a drag turns it, the wheel zooms.
        console("set controls.camera_return stay")
        console("camera.orbit 0 22 7")
        pg.wait_for_timeout(800)
        o0 = orbit()
        shot("camera-before")
        pg.mouse.move(vw * 0.5, vh * 0.55)
        pg.mouse.down()
        for i in range(1, 21):
            pg.mouse.move(vw * 0.5 + i * 12, vh * 0.55)
            pg.wait_for_timeout(30)
        pg.mouse.up()
        pg.wait_for_timeout(500)
        o1 = orbit()
        shot("camera-dragged")
        turned = None if not o0 or not o1 else abs((o1[0] - o0[0] + 180) % 360 - 180)
        check(f"{tag}: a mouse drag turns the camera", turned is not None and turned > 10, (o0, o1))
        pg.mouse.move(vw * 0.5, vh * 0.5)
        for _ in range(6):
            pg.mouse.wheel(0, 240)
            pg.wait_for_timeout(150)
        pg.wait_for_timeout(600)
        o2 = orbit()
        shot("camera-wheel")
        check(f"{tag}: the wheel changes the camera's distance",
              o1 is not None and o2 is not None and abs(o2[2] - o1[2]) > 0.3, (o1, o2))
        console("camera.orbit 0 22 7")
        console("set controls.camera_return spring")

        # 3. The menu by mouse.
        pg.keyboard.press("Escape")
        m = wait_menu(lambda m: m.get("open"))
        check(f"{tag}: Esc opens the menu", m.get("open"), m.get("title"))
        items, rows = m.get("items") or [], m.get("rows") or []
        hovered, seen = [], []
        for i, r in enumerate(rows):
            if not r or not items[i].strip():
                continue
            pg.mouse.move(*centre(r), steps=4)
            pg.wait_for_timeout(250)
            hovered.append((i, focused_becomes(i)))
            # What the rider sees: the lit row's colour under the pointer
            # (a pixel of the page, not the app's own boxes).
            x, y = r[0] + 6, r[1] + r[3] / 2
            px = (0, 0, 0)
            for _ in range(8):  # the next frames may still draw the old focus
                if not (0 <= x < vw - 1 and 0 <= y < vh - 1):
                    break
                px = png_first_pixel(pg.screenshot(clip={"x": x, "y": y, "width": 1, "height": 1}, scale="css"))
                if lit(px):
                    break
                pg.wait_for_timeout(250)
            seen.append((i, px))
        bad = [(i, f) for i, f in hovered if f != i]
        check(f"{tag}: each main-menu row takes the focus under the mouse ({len(hovered)} rows)",
              hovered and not bad, bad or hovered)
        unlit = [(i, px) for i, px in seen if not lit(px)]
        check(f"{tag}: the row drawn under the mouse is the lit one (page pixels)", seen and not unlit, unlit or seen)
        outside = [r for r in rows if r and (r[0] < 0 or r[1] < 0 or r[0] + r[2] > vw + 1 or r[1] + r[3] > vh + 1)]
        check(f"{tag}: the menu's row boxes are inside the page ({vw} x {vh} CSS px)", not outside, outside)
        si = next((i for i, t in enumerate(items) if t.strip().startswith("Settings")), None)
        if si is not None and si < len(rows) and rows[si]:
            pg.mouse.move(*centre(rows[si]), steps=4)
            pg.wait_for_timeout(200)
            shot("menu-hover-settings")
            pg.mouse.click(*centre(rows[si]))
            m = wait_menu(lambda m: m.get("title") == "Settings")
            check(f"{tag}: a click on Settings opens it", m.get("title") == "Settings", m.get("title"))
            shot("menu-settings")
            # The last row (Back) at the bottom of the page, a row at the top.
            items, rows = m.get("items") or [], m.get("rows") or []
            low = max((i for i, r in enumerate(rows) if r), key=lambda i: rows[i][1], default=None)
            if low is not None:
                pg.mouse.move(*centre(rows[low]), steps=4)
                pg.wait_for_timeout(250)
                check(f"{tag}: the bottom row ({items[low].strip()[:30]}) takes the focus",
                      focused_becomes(low) == low, (low, menu().get("focused")))
            # Into the first sub-page with value rows: its › and ‹ arrows.
            arrows_ok = None
            for i, t in enumerate(items):
                if not rows[i] or t.strip().startswith("Back"):
                    continue
                pg.mouse.click(*centre(rows[i]))
                sub = wait_menu(lambda mm: mm.get("title") != "Settings")
                arrows = sub.get("arrows") or []
                if arrows:
                    row = arrows[0][0]
                    fwd = next((x for x in arrows if x[0] == row and x[1] > 0), arrows[0])
                    bwd = next((x for x in arrows if x[0] == row and x[1] < 0), None)
                    v0 = (sub.get("items") or [])[row]
                    def value_after(click_rect, old):
                        pg.mouse.click(*centre(click_rect))
                        v = old
                        for _ in range(30):
                            pg.wait_for_timeout(100)
                            v = (menu().get("items") or [""] * (row + 1))[row]
                            if v != old:
                                break
                        return v

                    v1 = value_after(fwd[2:6], v0)
                    shot("menu-arrow")
                    v2 = None
                    if bwd:
                        v2 = value_after(bwd[2:6], v1)
                    arrows_ok = (v0 != v1 and (v2 is None or v2 == v0), v0, v1, v2, sub.get("title"))
                    break
                back = next((k for k, tt in enumerate(sub.get("items") or []) if tt.strip().startswith("Back")), None)
                if back is not None and (sub.get("rows") or [None] * (back + 1))[back]:
                    pg.mouse.click(*centre(sub["rows"][back]))
                    wait_menu(lambda mm: mm.get("title") == "Settings")
                if i > 6:
                    break
            check(f"{tag}: a value row's arrow changes the value by mouse",
                  arrows_ok is not None and arrows_ok[0], arrows_ok)
        else:
            check(f"{tag}: a Settings row", False, items)
        for _ in range(4):
            if not menu().get("open"):
                break
            pg.keyboard.press("Escape")
            pg.wait_for_timeout(300)
        # 4. The canvas without the keyboard focus (a click into the page
        # log, a field of the page, another window and back): winit sends
        # the mouse's motion (DeviceEvent) only while the canvas has the
        # focus, so the menu's hover and the camera's drag must not
        # depend on it.
        blur = ("(() => { let i = document.getElementById('ocw-test-focus');"
                " if (!i) { i = document.createElement('input'); i.id = 'ocw-test-focus';"
                " i.style.cssText = 'position:fixed;left:-100px;top:0;width:10px';"
                " document.body.appendChild(i); } i.focus();"
                " return document.activeElement === i; })()")
        check(f"{tag}: unfocused: a page field takes the focus", pg.evaluate(blur))
        console("menu open")
        m = wait_menu(lambda m: m.get("open"))
        items, rows = m.get("items") or [], m.get("rows") or []
        hovered = []
        for i, r in enumerate(rows):
            if not r or not items[i].strip():
                continue
            pg.mouse.move(*centre(r), steps=4)
            pg.wait_for_timeout(250)
            hovered.append((i, focused_becomes(i)))
        bad = [(i, f) for i, f in hovered if f != i]
        check(f"{tag}: unfocused: each main-menu row takes the focus under the mouse",
              hovered and not bad, bad or hovered)
        shot("unfocused-menu-hover")
        console("menu close")
        pg.wait_for_timeout(400)
        pg.evaluate(blur)
        console("set controls.camera_return stay")
        console("camera.orbit 0 22 7")
        pg.wait_for_timeout(600)
        pg.evaluate(blur)
        o0 = orbit()
        pg.mouse.move(vw * 0.5, vh * 0.5)
        for _ in range(6):
            pg.mouse.wheel(0, 240)
            pg.wait_for_timeout(150)
        pg.wait_for_timeout(600)
        o1 = orbit()
        check(f"{tag}: unfocused: the wheel changes the camera's distance",
              o0 is not None and o1 is not None and abs(o1[2] - o0[2]) > 0.3, (o0, o1))
        pg.evaluate(blur)
        pg.mouse.move(vw * 0.5, vh * 0.55)
        pg.mouse.down()
        for i in range(1, 21):
            pg.mouse.move(vw * 0.5 + i * 12, vh * 0.55)
            pg.wait_for_timeout(30)
        pg.mouse.up()
        pg.wait_for_timeout(500)
        o2 = orbit()
        shot("unfocused-camera-dragged")
        turned = None if not o1 or not o2 else abs((o2[0] - o1[0] + 180) % 360 - 180)
        check(f"{tag}: unfocused: a mouse drag turns the camera", turned is not None and turned > 10, (o1, o2))
        console("camera.orbit 0 22 7")
        console("set controls.camera_return spring")

        errs = sum(CURSOR_ERR in ln for ln in log)
        results["cursor_errors"][tag] = errs
        check(f"{tag}: no '{CURSOR_ERR}' in the whole run", errs == 0, f"{errs} errors")
        with open(os.path.join(a.out, f"{tag}-console.log"), "w") as f:
            f.write("\n".join(log))
        ctx.close()

    ratios = [float(r) for r in a.ratios.split(",") if r.strip()]
    def launch(pw, engine, ratio):
        if engine == "firefox":
            # Headless Firefox finds no GL driver for WebGL; under a virtual
            # X server (xvfb-run) it draws through Mesa.
            return wb.mute_browser(pw.firefox.launch(
                headless=not os.environ.get("DISPLAY"),
                args=["-width", str(round(w * ratio)), "-height", str(round(h * ratio))],
                firefox_user_prefs={
                "layout.css.devPixelsPerPx": str(ratio),
                "webgl.force-enabled": True, "webgl.disabled": False,
                "media.volume_scale": "0.0", "media.navigator.streams.fake": True,
                "dom.webgpu.enabled": False}))
        exe = wb.find()
        return wb.mute_browser(pw.chromium.launch(executable_path=exe, args=[
            "--ignore-gpu-blocklist", "--disable-features=WebGPU,WebGPUService",
            "--disable-blink-features=WebGPU", "--no-proxy-server", "--password-store=basic",
            # SwiftShader: the same pixels on every machine (ANGLE on
            # Vulkan drew garbage on leela's GPU); Vulkan where it draws.
            *(["--use-angle=swiftshader", "--enable-unsafe-swiftshader"] if a.chromium_gl == "swiftshader"
              else ["--enable-features=Vulkan", "--use-angle=vulkan"]),
            *wb.MUTE_FLAGS]))

    with sync_playwright() as pw:
        for engine in [e.strip() for e in a.engines.split(",") if e.strip()]:
            for r in ratios:
                browser = launch(pw, engine, r)
                results.setdefault("browsers", {})[engine] = browser.version
                for qual in [x.strip() for x in a.qualities.split(",") if x.strip()]:
                    try:
                        run(engine, browser, r, qual)
                    except Exception as e:  # noqa: BLE001
                        check(f"{a.label}-{engine}-{r}-{qual}: run", False, repr(e))
                browser.close()
    httpd.shutdown()
    fails = [c for c in results["checks"] if not c["ok"]]
    with open(os.path.join(a.out, f"{a.label}.json"), "w") as f:
        json.dump(results, f, indent=1)
    print(json.dumps({"label": a.label, "checks": len(results["checks"]), "failed": len(fails),
                      "cursor_errors": results["cursor_errors"], "env": results.get("env")}))
    sys.exit(1 if fails else 0)


if __name__ == "__main__":
    main()
