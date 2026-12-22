#!/usr/bin/env python3
"""World -> Where to ride in the browser app against the map server (spec
3.2.1 *Start point on the globe*): pick a point on the globe, *Ride from
here*, and check that the ride stands there.

    scripts/test-web-where-to-ride.py [--dir target/web] [--out DIR] [--label after]
                                      [--cases andorra-mouse,blackforest-keys,...]

Playwright (`make deps-webkit`) with Chromium on the WebGL 2 build, a fresh
profile, muted, made-up rider names; the worlds are the public server's
(read only: `ocw_client::public::PUBLIC_WORLD_LIST`). Each case PLACE-INPUT
opens the page on a test route, turns the globe to the place (console: the
camera only) and then does what the rider does with INPUT:

- mouse: a click on the globe, on *Ride from here*, on *Ride now*;
- touch: the same with taps (a phone-sized page with a touch screen);
- keys: Tab to the globe, Enter picks, Tab back, the arrows to *Ride from
  here*, Enter, and in the question the arrows to *Ride now*, Enter;
- double: as mouse, but *Ride from here* and the question by Enter Enter.

Writes OUT/<label>-<case>-{globe,pick,ask,ride}.png, the page's log and
OUT/<label>.json; exit 1 if a check failed.
"""
import argparse
import datetime
import importlib.util
import json
import math
import os
import re
import subprocess
import sys
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
VENV = os.environ.get("PLAYWRIGHT_VENV", os.path.expanduser("~/.cache/ocw/playwright-venv"))
# Place: latitude, longitude (beside a road), the globe's height (km).
PLACES = {
    "andorra": (42.5450, 1.5150, 12.0),
    "blackforest": (48.7606, 8.2398, 12.0),
    "tenerife": (28.4142, -16.5487, 12.0),
}
RIDERS = {"andorra": "Ada%20Rider", "blackforest": "Bea%20Climber", "tenerife": "Cy%20Sprinter"}


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def km(a, b):
    la, lb = math.radians(a[0]), math.radians(b[0])
    x = math.radians(b[1] - a[1]) * math.cos((la + lb) / 2)
    return 6371.0 * math.hypot(lb - la, x)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--dir", default=os.path.join(ROOT, "target", "web"))
    p.add_argument("--url", help="a served ride page instead of --dir (solo rides only)")
    p.add_argument("--out", default=os.path.join(ROOT, "test-output", datetime.date.today().isoformat(),
                                                 "web-where-to-ride"))
    p.add_argument("--label", default="run")
    p.add_argument("--cases", default="andorra-mouse,blackforest-mouse,blackforest-touch,blackforest-keys")
    p.add_argument("--gl", default="swiftshader", choices=["swiftshader", "vulkan"])
    p.add_argument("--timeout", type=float, default=240.0)
    a = p.parse_args()
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        py = os.path.join(VENV, "bin", "python")
        if sys.executable == py or not os.path.exists(py):
            print("test-web-where-to-ride: no Playwright here - run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    serve, wb = load("web_serve", "web-serve.py"), load("web_browser", "web_browser.py")
    os.makedirs(a.out, exist_ok=True)
    httpd = serve.server(os.path.abspath(a.dir))
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{httpd.server_address[1]}/"
    if a.url:
        base = a.url
    results = {"label": a.label, "checks": [], "cases": {}}

    def check(name, ok, detail=""):
        results["checks"].append({"name": name, "ok": bool(ok), "detail": str(detail)[:600]})
        print(("PASS " if ok else "FAIL ") + f"{a.label} {name}  {detail}", flush=True)

    def run(browser, case):
        place, how = case.split("-")
        lat, lon, alt = PLACES[place]
        touch = how == "touch"
        size = {"width": 960, "height": 540} if touch else {"width": 1280, "height": 720}
        ctx = browser.new_context(viewport=size, has_touch=touch)
        pg = ctx.new_page()
        log = []
        pg.on("console", lambda m: log.append(m.text))
        pg.on("pageerror", lambda e: log.append(f"pageerror {e}"))

        def shot(what):
            pg.screenshot(path=os.path.join(a.out, f"{a.label}-{case}-{what}.png"))

        def rides():
            pg.wait_for_function(
                "(() => { try { return window.ocwFrames > 20 && JSON.parse(window.ocw.steer() || '{}').riding; }"
                " catch (e) { return false; } })()", timeout=a.timeout * 1000)

        def menu():
            return json.loads(pg.evaluate("window.ocw.menu()") or "{}")

        def wait_menu(pred, timeout=30.0):
            end = time.time() + timeout
            m = menu()
            while time.time() < end and not pred(m):
                pg.wait_for_timeout(200)
                m = menu()
            return m

        def console(line):
            before = len(log)
            pg.evaluate(f"window.ocw.console({json.dumps(line)})")
            pg.wait_for_timeout(700)
            return log[before:]

        def press(x, y):
            if touch:
                pg.touchscreen.tap(x, y)
            else:
                pg.mouse.move(x, y, steps=3)
                pg.wait_for_timeout(250)
                pg.mouse.click(x, y, delay=60)

        def row(m, start):
            return next((i for i, t in enumerate(m.get("items") or []) if t.strip().startswith(start)), None)

        def press_row(m, i):
            # Where the row is once the list stands still (the boxes are
            # measured a frame after the rows are drawn).
            name, last = m["items"][i].split(":")[0], None
            for _ in range(60):
                pg.evaluate("new Promise(r => { const f = window.ocwFrames; const w = () => "
                            "window.ocwFrames > f + 2 ? r() : setTimeout(w, 20); w(); })")
                m = menu()
                i = row(m, name)
                if i is not None and len(m["rows"]) == len(m["items"]) and m["rows"] == last:
                    break
                last = m["rows"]
            r = m["rows"][i]
            press(r[0] + r[2] / 2, r[1] + r[3] / 2)

        def focus_row(start):
            for _ in range(40):
                m = menu()
                i = row(m, start)
                if i is None or m.get("focused") == i:
                    return i is not None
                pg.keyboard.press("ArrowDown" if (m.get("focused") or 0) < i else "ArrowUp")
                pg.wait_for_timeout(250)
            return False

        out = results["cases"].setdefault(case, {})
        pg.goto(f"{base}?route=hills&gpu=webgl2&quality=low&name={RIDERS[place]}")
        rides()
        pg.wait_for_timeout(1500)
        # What the menu shows over time, and the pointer events the page got.
        pg.evaluate("""() => { const t0 = performance.now(), tr = window.wtrTrace = []; let last = "";
          const at = () => Math.round(performance.now() - t0);
          setInterval(() => { let m = {}; try { m = JSON.parse(window.ocw.menu() || "{}"); } catch (e) { return; }
            const s = JSON.stringify([m.title, m.focused, (m.items || []).slice(0, 3)]);
            if (s !== last) { last = s; tr.push([at(), window.ocwFrames, s]); } }, 30);
          for (const k of ["pointerdown", "pointerup", "pointercancel", "keydown"])
            addEventListener(k, e => tr.push([at(), window.ocwFrames, k, e.key || [e.clientX, e.clientY]]), true); }""")
        console("menu worlds")
        wait_menu(lambda m: m.get("title", "").startswith("Where"))
        pg.wait_for_timeout(8000)
        out["list"] = " | ".join(console("world.list"))[:1500]
        console(f"globe goto {lat} {lon} {alt}")
        pg.wait_for_timeout(9000)
        shot("globe")
        # The globe fills the window left of the menu's panel.
        m = menu()
        left = min((r[0] for r in m.get("rows") or [] if r), default=size["width"] * 2 / 3)
        x, y = (left - 12) / 2, size["height"] / 2
        if how == "keys":
            pg.evaluate("document.getElementById('ocw-canvas').focus()")
            pg.keyboard.press("Tab")
            pg.wait_for_timeout(500)
            pg.keyboard.press("Enter")
            pg.wait_for_timeout(500)
            pg.keyboard.press("Tab")
        else:
            press(x, y)
        m = wait_menu(lambda m: row(m, "Ride from here") is not None, 6)
        out["rows"] = m.get("items")
        shot("pick")
        out["trace"] = pg.evaluate("window.wtrTrace")
        i = row(m, "Ride from here")
        check(f"{case}: a pick offers Ride from here", i is not None, m.get("items"))
        if i is None:
            i = row(m, "Ride this world")
        if i is None:
            ctx.close()
            return
        url = pg.url
        if how in ("keys", "double"):
            focus_row(m["items"][i].strip()[:15])
            pg.keyboard.press("Enter")
        else:
            press_row(m, i)
        if how == "double":
            pg.wait_for_timeout(150)
            pg.keyboard.press("Enter")
        else:
            m = wait_menu(lambda m: row(m, "Ride now") is not None, 6)
            pg.wait_for_timeout(300)
            shot("ask")
            m = menu()
            out["ask"] = {k: m.get(k) for k in ("title", "items", "focused")}
            if how == "keys":
                focus_row("Ride now")
                pg.keyboard.press("Enter")
            elif row(m, "Ride now") is not None:
                press_row(m, row(m, "Ride now"))
        try:
            out["trace"] = pg.evaluate("window.wtrTrace") or out["trace"]
        except Exception:  # noqa: BLE001 - the page is going
            pass
        for _ in range(40):
            if pg.url != url:
                break
            pg.wait_for_timeout(250)
        out["url"] = pg.url
        shot("after")
        check(f"{case}: the ride starts (the page of that world)", pg.url != url, pg.url)
        if pg.url != url:
            t0 = time.time()
            ok = True
            try:
                pg.wait_for_function("!!(window.ocw && window.ocw.menu)", timeout=60000)
                rides()
                pg.wait_for_timeout(9000)
            except Exception as e:  # noqa: BLE001
                ok = False
                out["error"] = repr(e)[:300]
            out["load_s"] = round(time.time() - t0, 1)
            shot("ride")
            here = ""
            if ok:
                # About this place says where the rider is.
                console("menu place-info")
                here = " | ".join(wait_menu(lambda m: m.get("title", "").startswith("About")).get("items") or [])
                shot("about")
            at = re.search(r"(-?\d+\.\d+)°? ?([NS]?),? *(-?\d+\.\d+)°? ?([EW]?)", here)
            out["here"] = here[:800]
            d = None
            if at:
                d = km((lat, lon), (float(at[1]) * (-1 if at[2] == "S" else 1),
                                    float(at[3]) * (-1 if at[4] == "W" else 1)))
            check(f"{case}: the ride stands at the picked point", d is not None and d < 1.5,
                  f"{d if d is None else round(d, 2)} km off")
        with open(os.path.join(a.out, f"{a.label}-{case}.log"), "w") as f:
            f.write("\n".join(log))
        ctx.close()

    with sync_playwright() as pw:
        gl = (["--use-angle=swiftshader", "--enable-unsafe-swiftshader"] if a.gl == "swiftshader"
              else ["--enable-features=Vulkan", "--use-angle=vulkan"])
        browser = wb.mute_browser(pw.chromium.launch(executable_path=wb.find(), args=[
            "--ignore-gpu-blocklist", "--no-proxy-server", "--password-store=basic", *gl, *wb.MUTE_FLAGS]))
        for case in [c.strip() for c in a.cases.split(",") if c.strip()]:
            try:
                run(browser, case)
            except Exception as e:  # noqa: BLE001
                check(f"{case}: run", False, repr(e))
        browser.close()
    httpd.shutdown()
    with open(os.path.join(a.out, f"{a.label}.json"), "w") as f:
        json.dump(results, f, indent=1)
    sys.exit(1 if any(not c["ok"] for c in results["checks"]) else 0)


if __name__ == "__main__":
    main()
