#!/usr/bin/env python3
"""The console button and the start page's "Open console" box (spec 14
Phase 10, 10G *The page log*, v10.89; 11.4).

    scripts/test-web-console.py [--out test-output/web-console] [--dir target/web]
                                [--cases phone,desktop] [--software] [--python PYTHON]

Playwright (the venv of `make deps-webkit`) on target/web/ (`make web`),
the pinned Chromium with the WebGL 2 build, at 390 x 844 (a phone, touch)
and 1280 x 800 (desktop, touch forced on). For each size:

  ride      the top-left row has the third button (right of the menu and the
            eye, 44 px or more, in the safe area); a real touch on it opens
            the page's log panel, the panel starts below the row, a second
            touch on the button closes it; the panel's own Hide shows in the
            button's state;
  start     the preview's start page has the "Open console" box (finger-sized
            label, off by default); ticking it puts log=1 in the ride links and
            is kept over a reload (localStorage); a ride opened from the link
            shows the panel from the first moment.

Pictures: OUT/web-console-<time>-<case>-{row,panel,start}.png.
Exits 0 when every check passed, 2 without Playwright.
"""

import argparse
import datetime
import importlib.util
import json
import os
import subprocess
import sys
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from web_browser import MUTE_FLAGS, mute_browser  # noqa: E402  (no sound: spec 11.4)

VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
CONFIG = json.dumps({
    "channel": "preview", "worlds": "worlds/", "server": "", "voice": "", "signin": "",
    "build": "test-web-console",
    "start": [{"title": "Hills (test route)", "text": "A test loop.", "query": "route=hills"}],
})
CASES = {
    "phone": ((390, 844), True, "Ada Rider"),
    "desktop": ((1280, 800), False, "Bea Climber"),
}


def in_venv():
    try:
        import playwright  # noqa: F401
        return True
    except ImportError:
        return False


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/web-console")
    p.add_argument("--cases", default=",".join(CASES))
    p.add_argument("--software", action="store_true", help="Chromium's WebGL 2 on SwiftShader")
    p.add_argument("--python", default=None)
    a = p.parse_args()
    if not in_venv():
        py = a.python or os.path.join(VENV, "bin", "python")
        if not os.path.exists(py):
            print("test-web-console: no Playwright here – run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    from playwright.sync_api import sync_playwright

    ws = load("web_serve", "web-serve.py")
    missing = ws.missing_build(a.dir, ["ocw-log.js", "ocw-gpu.js", "ocw_web_webgl2_bg.wasm"])
    if missing:
        sys.exit(missing)
    os.makedirs(a.out, exist_ok=True)
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    base = os.path.join(a.out, "web-console-" + stamp)
    httpd = ws.server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    root = f"http://127.0.0.1:{httpd.server_address[1]}/"
    checks, lines, shots = [], [], []
    t0 = time.time()
    summary = {"ok": False}

    def check(name, ok, detail=""):
        checks.append({"check": name, "ok": bool(ok), "detail": str(detail)[:600]})
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {str(detail)[:200]}", flush=True)

    web_browser = load("web_browser", "web_browser.py")
    with sync_playwright() as pw:
        exe = web_browser.find()
        args = ["--ignore-gpu-blocklist", "--disable-features=WebGPU,WebGPUService",
                "--disable-blink-features=WebGPU", "--no-proxy-server", "--password-store=basic"]
        args += (["--use-angle=swiftshader", "--enable-unsafe-swiftshader"] if a.software
                 else ["--enable-features=Vulkan", "--use-angle=vulkan"])
        browser = mute_browser(pw.chromium.launch(executable_path=exe, args=[*args, *MUTE_FLAGS]))
        summary["browser"] = browser.version
        for case in a.cases.split(","):
            (w, h), mobile, name = CASES[case]
            try:
                ctx = browser.new_context(viewport={"width": w, "height": h}, device_scale_factor=1,
                                          is_mobile=mobile, has_touch=True)
                ctx.route("**/config.json", lambda route: route.fulfill(
                    status=200, content_type="application/json", body=CONFIG))
                pg = ctx.new_page()
                pg.on("console", lambda m, case=case: lines.append(f"[{case}] {time.time() - t0:7.2f} s  {m.type}: {m.text[:400]}"))
                pg.on("pageerror", lambda e, case=case: lines.append(f"[{case}] PAGEERROR {e}"))
                cdp = ctx.new_cdp_session(pg)

                def shot(what, pg=pg, case=case):
                    path = f"{base}-{case}-{what}.png"
                    pg.screenshot(path=path)
                    shots.append(path)

                def tap(x, y, pg=pg, cdp=cdp):
                    pt = [{"x": x, "y": y, "id": 1}]
                    cdp.send("Input.dispatchTouchEvent", {"type": "touchStart", "touchPoints": pt})
                    pg.wait_for_timeout(60)
                    cdp.send("Input.dispatchTouchEvent", {"type": "touchEnd", "touchPoints": []})
                    pg.wait_for_timeout(500)

                def log_state(pg=pg):
                    return json.loads(pg.evaluate("window.ocwLog.state()"))

                def steer(pg=pg):
                    return json.loads(pg.evaluate("window.ocw.steer()") or "{}")

                def wait_ride(pg=pg):
                    pg.wait_for_function("() => window.ocwGpu && document.getElementById('ocw-status').hidden"
                                         " && window.ocwFrames > 20 && window.ocw && window.ocw.steer"
                                         " && JSON.parse(window.ocw.steer() || '{}').riding", timeout=180000)
                    pg.wait_for_timeout(2500)

                # The start page and its box.
                pg.goto(root)
                pg.wait_for_selector("#ocw-start:not([hidden])", timeout=30000)
                box = pg.evaluate("(() => { const i = document.getElementById('ocw-start-console');"
                                  " const r = i.closest('label').getBoundingClientRect();"
                                  " return {ticked: i.checked, h: r.height, text: i.closest('label').textContent.trim()}; })()")
                check(f"{case}: the start page has an 'Open console' box, off at first, finger-sized",
                      box["text"].startswith("Open console") and not box["ticked"] and box["h"] >= 44, box)
                href = pg.evaluate("document.querySelector('#ocw-start a.ride').getAttribute('href')")
                check(f"{case}: unticked, the ride link has no log=1", "log=1" not in href, href)
                pg.click("#ocw-start-console")
                href = pg.evaluate("document.querySelector('#ocw-start a.ride').getAttribute('href')")
                check(f"{case}: ticked, the ride link carries log=1", "log=1" in href, href)
                shot("start")
                pg.reload()
                pg.wait_for_selector("#ocw-start:not([hidden])", timeout=30000)
                check(f"{case}: the box stays ticked after a reload (localStorage)",
                      pg.evaluate("document.getElementById('ocw-start-console').checked") is True)

                # A ride opened with it ticked: the panel from the first moment.
                ride = (f"?route=hills&bots=1&touch=on&gpu=webgl2&quality=low&log=1&name={name.replace(' ', '%20')}")
                pg.goto(root + ride)
                pg.wait_for_selector("#ocw-log:not([hidden])", timeout=15000)
                early = log_state()
                check(f"{case}: the ride opened with the box ticked shows the panel before the app started",
                      early["shown"] and early["built"], early)
                wait_ride()
                check(f"{case}: the panel is still open in the ride", log_state()["shown"])
                # Close it with its own Hide: the button's state follows.
                pg.click("#ocw-log button[data-log=hide]")
                pg.wait_for_timeout(600)
                check(f"{case}: Hide closes the panel", not log_state()["shown"])
                pg.evaluate("sessionStorage.clear()")

                # A ride without it: the button row.
                pg.goto(root + ride.replace("&log=1", ""))
                wait_ride()
                st = steer()
                menu, eye, con = st.get("menu_button"), st.get("hide_button"), st.get("console_button")
                check(f"{case}: the row has a console button", con is not None, st.get("buttons"))
                if con is None:
                    shot("row")
                    ctx.close()
                    continue
                size = (con[2] - con[0], con[3] - con[1])
                check(f"{case}: it is right of the menu and the eye, on their row, 44 px or more",
                      con[0] > eye[2] > eye[0] > menu[2] > menu[0] and con[1] == eye[1] == menu[1]
                      and size[0] >= 44 and size[1] >= 44, [menu, eye, con])
                check(f"{case}: it is inside the window", con[2] <= w and con[3] <= h, con)
                check(f"{case}: the panel is not open at first", not log_state()["shown"])
                shot("row")
                cx, cy = (con[0] + con[2]) / 2, (con[1] + con[3]) / 2
                tap(cx, cy)
                s = log_state()
                check(f"{case}: a touch on it opens the log panel", s["shown"] and s["built"], s)
                pg.wait_for_timeout(600)
                top = pg.evaluate("document.getElementById('ocw-log').getBoundingClientRect().top")
                check(f"{case}: the panel starts below the button row", top >= con[3] - 0.5, [top, con])
                shot("panel")
                st2 = steer()
                check(f"{case}: the button row stays where it was", st2.get("console_button") == con, st2.get("console_button"))
                tap(cx, cy)
                check(f"{case}: a second touch closes the panel", not log_state()["shown"], log_state())
                # The panel's own Hide, then the button opens it again.
                tap(cx, cy)
                pg.click("#ocw-log button[data-log=hide]")
                pg.wait_for_timeout(600)
                tap(cx, cy)
                check(f"{case}: after the panel's own Hide the button opens it again", log_state()["shown"], log_state())
                ctx.close()
            except Exception as e:  # noqa: BLE001
                summary.setdefault("errors", []).append(f"{case}: {e!r}")
                check(f"{case}: the run finished", False, repr(e))
        browser.close()
    summary["ok"] = bool(checks) and all(c["ok"] for c in checks)
    httpd.shutdown()
    summary["checks"] = checks
    summary["screenshots"] = shots
    with open(base + ".log", "w") as f:
        f.write("\n".join(lines) + "\n\n--- summary ---\n" + json.dumps(summary, indent=2) + "\n")
    with open(base + ".json", "w") as f:
        json.dump(summary, f, indent=2)
    failed = [c for c in checks if not c["ok"]]
    print(f"{len(checks) - len(failed)} of {len(checks)} checks passed; log: {base}.log")
    sys.exit(0 if summary["ok"] else 1)


if __name__ == "__main__":
    main()
