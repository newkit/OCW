#!/usr/bin/env python3
"""The workshop in a desktop browser with the mouse (spec 14 Phase 4, 4C
*To the dressing room*, *Go Ride*, 4E / 4O *every starter bike*).

    scripts/test-web-workshop-mouse.py [--out test-output/workshop-mouse]

The user, 2026-12-05: "workshop bug: since the foldable bike became the
only default, the other bikes are quickly shown when the room opens and
are then later hidden. revert that. show all the other bikes from the
beginning. Clicking the Dressing room button in the workshop to go to
dressing room does not work. Add a new button on the garage door "Go
Ride! 🚴🏻"".

Serves target/web/ (`make web`), starts `ocw-server --auth-dev` (the fake
Google) and Playwright Chromium at 1280 × 720 with a mouse (no touch),
signs in as the made-up Ada Rider and:

 1. opens the account's workshop (`?open=workshop`): every starter bike
    from the first frame the scene is open, the same bikes on every frame
    for 5 s (the backend's answer to the opening's sync comes meanwhile);
 2. clicks "Dressing room ›" with the mouse – in its middle and on its
    left part, at the stand and in the overview – each lands in the
    dressing room;
 3. opens the app itself signed in (no `open=`), the workshop from its
    console: the garage door's "Go Ride! 🚴🏻" shows at the top left; the
    arrows (Up) reach it and a click on it leaves the workshop into the
    ride (the menu stays closed).

Screenshots and `index.md` into OUT/<time>/. Exits 0 when every check
passed. Needs Playwright (`make deps-webkit`) and `target/debug/ocw-server`.
"""

import argparse
import datetime
import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
from web_browser import mute_browser  # noqa: E402  (no sound: spec 11.4)

HERE = os.path.dirname(os.path.abspath(__file__))
VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
PANIC = ("panicked at", "RuntimeError: unreachable", "unreachable executed", "Unreachable code")
# The workshop's state at each of the next N animation frames.
FRAMES_JS = """(n) => new Promise((ok) => {
  const out = [];
  const tick = () => {
    try { out.push(JSON.parse(window.ocw.workshop() || '{}')); } catch (e) { out.push({}); }
    if (out.length >= n) ok(JSON.stringify(out)); else requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
})"""
# Every frame's bikes from now until the scene opened and `ms` later.
FIRST_FRAMES_JS = """(ms) => new Promise((ok) => {
  const out = [];
  let opened = null;
  const tick = (t) => {
    let w = {};
    try { w = JSON.parse(window.ocw.workshop() || '{}'); } catch (e) { w = {}; }
    if (w.open) {
      if (opened === null) opened = t;
      out.push({t: Math.round(t - opened), bikes: w.bikes || []});
    }
    if (opened !== null && t - opened > ms) ok(JSON.stringify(out)); else requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
})"""
# The number of starter bikes (`ocw_core::ProfileId::ALL`).
STARTERS = 7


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
    p.add_argument("--out", default="test-output/workshop-mouse")
    p.add_argument("--server", default="target/debug/ocw-server")
    p.add_argument("--timeout", type=float, default=150.0)
    p.add_argument("--python", default=None)
    a = p.parse_args()
    if not in_venv():
        py = a.python or os.path.join(VENV, "bin", "python")
        if not os.path.exists(py):
            print("test-web-workshop-mouse: no Playwright here – run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    from playwright.sync_api import sync_playwright

    ws = load("web_serve", "web-serve.py")
    missing = ws.missing_build(a.dir, ["ocw-gpu.js"])
    if missing:
        sys.exit(missing)
    out = os.path.join(a.out, datetime.datetime.now().strftime("%Y%m%d-%H%M%S"))
    os.makedirs(out, exist_ok=True)
    httpd = ws.server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    page_url = f"http://127.0.0.1:{httpd.server_address[1]}/"
    work = tempfile.mkdtemp(prefix="ocw-workshop-mouse-")
    info = os.path.join(work, "info.json")
    env = dict(os.environ, OCW_AUTH_DEV_MAIL_DIR=os.path.join(work, "mail"))
    os.makedirs(env["OCW_AUTH_DEV_MAIL_DIR"])
    srv_log = open(os.path.join(out, "server.log"), "w")
    server = subprocess.Popen([a.server, "--auth-dev", "127.0.0.1:0", "--auth-dev-web", page_url,
                               "--auth-info-file", info, "--bots", "0"],
                              stdout=srv_log, stderr=subprocess.STDOUT, env=env)
    for _ in range(300):
        if os.path.exists(info) and os.path.getsize(info) > 0:
            break
        time.sleep(0.1)
    issuer = json.load(open(info))["issuer"]
    account = issuer + "/account"
    ret = urllib.parse.quote(account, safe="")
    checks, lines, shots = [], [], []
    t0 = time.time()

    def check(name, ok, detail=""):
        checks.append({"check": name, "ok": bool(ok), "detail": str(detail)[:900]})
        lines.append(f"check {'ok ' if ok else 'FAIL'} {name}: {str(detail)[:400]}")
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {str(detail)[:260]}", flush=True)
        return ok

    def run(browser):
        ctx = browser.new_context(viewport={"width": 1280, "height": 720}, device_scale_factor=1)
        pg = ctx.new_page()
        errors, panics = [], []

        def on_console(m):
            lines.append(f"{time.time() - t0:7.2f} s  {m.type}: {m.text[:1500]}")
            if any(k in m.text for k in PANIC):
                panics.append(m.text[:1500])

        def on_error(e):
            lines.append(f"PAGEERROR {e}")
            errors.append(str(e)[:600])
        pg.on("console", on_console)
        pg.on("pageerror", on_error)

        def text():
            try:
                return pg.evaluate("document.body ? document.body.innerText : ''") or ""
            except Exception:  # noqa: BLE001 – between documents
                return ""

        def wait(cond, timeout, step=250):
            end = time.time() + timeout
            while time.time() < end:
                try:
                    v = cond()
                except Exception:  # noqa: BLE001 – a navigation
                    v = None
                if v:
                    return v
                pg.wait_for_timeout(step)
            try:
                return cond()
            except Exception:  # noqa: BLE001
                return None

        def ws_json():
            try:
                raw = pg.evaluate("window.ocw && window.ocw.workshop ? window.ocw.workshop() : ''") or ""
                return json.loads(raw) if raw else {}
            except Exception:  # noqa: BLE001
                return {}

        def deep():
            try:
                raw = pg.evaluate("window.ocw && window.ocw.deepLink ? window.ocw.deepLink() : ''") or ""
                return json.loads(raw) if raw else {}
            except Exception:  # noqa: BLE001
                return {}

        def console(line):
            pg.evaluate(f"window.ocw.console({json.dumps(line)})")

        def shot(name, what):
            path = os.path.join(out, f"{name}.png")
            try:
                pg.screenshot(path=path)
                shots.append((os.path.basename(path), what))
            except Exception as e:  # noqa: BLE001
                lines.append(f"screenshot {name}: {e!r}")

        def settled(timeout=10):
            return wait(lambda: (lambda w: w.get("open") and not w.get("moving") and w)(ws_json()), timeout)

        def target(name, w=None):
            w = w or ws_json()
            return next((t for t in (w.get("targets") or []) if t.get("name") == name), None)

        def click(x, y):
            pg.mouse.move(x - 30, y - 10)
            pg.wait_for_timeout(120)
            pg.mouse.move(x, y, steps=4)
            pg.wait_for_timeout(120)
            pg.mouse.down()
            pg.wait_for_timeout(90)
            pg.mouse.up()
            pg.wait_for_timeout(300)

        def in_dressing_room():
            return (lambda w: w.get("tabs") is not None and not w.get("moving") and w)(ws_json())

        def dressing_click(where, frac, station):
            console(f"workshop station {station}")
            w = settled(10) or ws_json()
            pg.wait_for_timeout(600)
            arrow = target("dressing")
            if not check(f"{where}: Dressing room › shows", arrow, {"to_dressing": w.get("to_dressing"),
                                                                    "targets": w.get("targets")}):
                return
            r = arrow["rect"]
            x, y = r[0] + r[2] * frac, r[1] + r[3] / 2
            click(x, y)
            got = wait(in_dressing_room, 12)
            check(f"{where}: a mouse click on Dressing room › at {round(frac * 100)} % of its width: the dressing room",
                  got, {"at": [round(x), round(y)], "rect": r, "last_tap": ws_json().get("last_tap"),
                        "arrival": ws_json().get("arrival")})
            return got

        try:
            # Signed in with the fake Google (Ada Rider).
            pg.goto(account)
            wait(lambda: "Sign in with Google" in text(), 30)
            pg.evaluate("[...document.querySelectorAll('a[href]')].find(a => /Sign in with Google/.test(a.textContent)).click()")
            check("signed in on the account page", wait(lambda: "Signed in as" in text(), 30), pg.url)
            # 1. The account's workshop: every bike from the first frame.
            pg.goto(f"{page_url}?auth={issuer}&open=workshop&return={ret}")
            if wait(lambda: "Continue as" in text(), a.timeout):
                try:
                    pg.click("button.primary", timeout=10000)
                except Exception as e:  # noqa: BLE001
                    lines.append(f"continue: {e!r}")
            wait(lambda: pg.url.startswith(page_url) and pg.evaluate("!!(window.ocw && window.ocw.workshop)"),
                 a.timeout)
            frames = json.loads(pg.evaluate(FIRST_FRAMES_JS, 5000) or "[]")
            counts = sorted({len(f["bikes"]) for f in frames})
            first = frames[0]["bikes"] if frames else []
            check(f"the workshop opened: every starter bike ({STARTERS}) on the first frame",
                  len(first) == STARTERS and "folding" in first, {"first": first, "deep": deep()})
            check("the same bikes on every frame for 5 s (none hidden or added when the account answers)",
                  frames and all(f["bikes"] == first for f in frames),
                  {"frames": len(frames), "counts": counts,
                   "changed_at": [f["t"] for f in frames if f["bikes"] != first][:5]})
            settled(15)
            pg.wait_for_timeout(1500)
            shot("01-workshop-all-bikes", "The account's workshop right after opening: every starter bike on the "
                 "wall, the folding bike on the stand")
            # 2. Dressing room › with the mouse.
            for where, frac, station in [("the stand", 0.5, 3), ("the stand", 0.12, 3),
                                         ("the overview", 0.5, 1), ("the overview", 0.12, 1)]:
                got = dressing_click(where, frac, station)
                if got and frac == 0.5 and station == 3:
                    pg.wait_for_timeout(1200)
                    shot("02-dressing-room-by-click", "After a mouse click on Dressing room › at the stand: "
                         "the dressing room")
            check("no panic, no page error in the account's workshop", not panics and not errors,
                  (panics or errors)[:3])
            # 3. The app itself, signed in: the garage door's Go Ride.
            pg.goto(f"{page_url}?auth={issuer}")
            opened = None
            end = time.time() + a.timeout
            while time.time() < end and not opened:
                try:
                    console("workshop open")
                except Exception:  # noqa: BLE001 – still loading
                    pass
                opened = wait(lambda: ws_json().get("open"), 3)
            check("the app's workshop opens signed in", opened, ws_json().get("hearts"))
            settled(15)
            pg.wait_for_timeout(1500)
            w = ws_json()
            ride = target("ride", w)
            check("Go Ride! 🚴🏻 shows at the top left of the room", ride and ride["rect"][0] < 200
                  and ride["rect"][1] < 120 and w.get("go_ride") is not None,
                  {"ride": ride, "go_ride": w.get("go_ride")})
            shot("03-go-ride-button", "The workshop with the garage door's Go Ride! 🚴🏻 at the top left")
            # The keys reach it: Up until it has the focus.
            pg.mouse.move(640, 700)
            for _ in range(8):
                if ws_json().get("go_ride") is True:
                    break
                pg.keyboard.press("ArrowUp")
                pg.wait_for_timeout(250)
            check("the arrows (Up) reach Go Ride! (its focus frame)", ws_json().get("go_ride") is True,
                  ws_json().get("go_ride"))
            shot("04-go-ride-focused", "Go Ride! 🚴🏻 with the keys' focus frame")
            # A click on it: out of the workshop, riding, the menu closed.
            ride = target("ride") or ride
            if ride:
                r = ride["rect"]
                click(r[0] + r[2] / 2, r[1] + r[3] / 2)
            left = wait(lambda: not ws_json().get("open"), 10)
            pg.wait_for_timeout(1500)
            menu = pg.evaluate("window.ocw && window.ocw.menu ? window.ocw.menu() : ''") or ""
            check("a click on Go Ride! leaves the workshop into the ride (the menu closed)",
                  left and '"open":true' not in menu.replace(" ", ""), {"menu": menu[:200]})
            shot("05-after-go-ride", "After a click on Go Ride!: the ride, no workshop, no menu")
            check("no panic, no page error", not panics and not errors, (panics or errors)[:3])
        except Exception as e:  # noqa: BLE001
            check("the run finished", False, repr(e))
        ctx.close()

    try:
        with sync_playwright() as pw:
            web_browser = load("web_browser", "web_browser.py")
            browser = mute_browser(pw.chromium.launch(
                executable_path=web_browser.find(),
                args=["--ignore-gpu-blocklist", "--enable-features=Vulkan", "--use-angle=vulkan",
                      "--disable-features=WebGPU,WebGPUService", "--no-proxy-server",
                      "--mute-audio"]))
            lines.append(f"chromium: {browser.version}")
            run(browser)
            browser.close()
    finally:
        httpd.shutdown()
        server.terminate()
        try:
            server.wait(10)
        except subprocess.TimeoutExpired:
            server.kill()
    ok = bool(checks) and all(c["ok"] for c in checks)
    with open(os.path.join(out, "run.log"), "w") as f:
        f.write("\n".join(lines) + "\n")
    with open(os.path.join(out, "checks.json"), "w") as f:
        json.dump(checks, f, indent=2)
    with open(os.path.join(out, "index.md"), "w") as f:
        f.write(f"# The workshop with a mouse – {os.path.basename(out)}\n\n")
        f.write("Playwright Chromium at 1280 × 720 with a mouse, signed in as the made-up Ada Rider "
                "(`scripts/test-web-workshop-mouse.py`, spec 4C, 4E, 4O).\n\n")
        for name, what in shots:
            f.write(f"- [{name}]({name}) – {what}\n")
        f.write(f"\n{sum(c['ok'] for c in checks)} of {len(checks)} checks passed.\n")
    failed = [c for c in checks if not c["ok"]]
    print(f"{len(checks) - len(failed)} of {len(checks)} checks passed; {out}")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
