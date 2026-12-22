#!/usr/bin/env python3
"""Pictures of the navi's settings on a phone in the browser app (spec 3.2 H3).

    scripts/navi-h3-phone-shots.py --grid GRID_DIR [--dir target/web] [--out DIR] [--before]

Playwright's Chromium (`make deps-webkit`) as an Android phone (430 x 932,
muted) rides the grid version GRID_DIR (its root.json) alone on the page's
own server, WebGL 2 at Low, and goes by real touches Settings, Display,
HUD, Navi screens, Screens and fields, Ride: fewer fields, another value;
an own screen; then the navi's screens by taps on it. Checks on the way
that the navi shows the chosen fields, also after a reload. --before: a
build without H3 – its settings page and its Ride screen only.
Writes OUT/phone-*.png; exits 0 when every check passed.
"""
import argparse
import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading

import web_browser
from web_browser import MUTE_FLAGS, mute_browser  # (no sound: spec 11.4)

HERE = os.path.dirname(os.path.abspath(__file__))
VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
CONFIG = json.dumps({"worlds": "worlds/", "server": "", "voice": "", "signin": "", "build": "navi-h3"})
UA = ("Mozilla/5.0 (Linux; Android 14; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) "
      "Chrome/131.0.0.0 Mobile Safari/537.36")


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--grid", required=True)
    p.add_argument("--zone", default="32N")
    p.add_argument("--start", default=None, help="LAT,LON to start near")
    p.add_argument("--trust-root", default=None, metavar="FILE", help="the test root key the grid is signed with")
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/navi-h3")
    p.add_argument("--before", action="store_true")
    a = p.parse_args()
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        py = os.path.join(VENV, "bin", "python")
        if sys.executable == py or not os.path.exists(py):
            sys.exit("navi-h3-phone-shots: no Playwright here – run `make deps-webkit` first")
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    ws = load("web_serve", "web-serve.py")
    grid = os.path.abspath(os.path.expanduser(a.grid))
    version = json.load(open(os.path.join(grid, "root.json")))["signed"]["version"]
    os.makedirs(a.out, exist_ok=True)
    fails, log = [], []

    def check(name, ok, detail=""):
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {str(detail)[:300]}", flush=True)
        if not ok:
            fails.append(name)

    with tempfile.TemporaryDirectory(prefix="ocw-navi-h3-") as site, sync_playwright() as pw:
        site_dir = os.path.join(site, "web")
        shutil.copytree(a.dir, site_dir, symlinks=True, ignore=shutil.ignore_patterns("worlds"))
        os.makedirs(os.path.join(site_dir, "worlds", "grid"))
        os.symlink(grid, os.path.join(site_dir, "worlds", "grid", version))
        httpd = ws.server(site_dir, stats={})
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        url = (f"http://127.0.0.1:{httpd.server_address[1]}/?world=/worlds/grid/{version}/root.json%23{a.zone}"
               "&free=1&power=240&bots=3&touch=on&gpu=webgl2&quality=low&name=Mara%20Lind&safe-insets=59,0,34,0"
               + (f"&near={a.start}" if a.start else "")
               + (f"&trust-root={json.load(open(os.path.expanduser(a.trust_root)))['public_key']}" if a.trust_root else ""))
        browser = mute_browser(pw.chromium.launch(executable_path=web_browser.find(), args=[
            *MUTE_FLAGS, "--ignore-gpu-blocklist", "--disable-features=WebGPU,WebGPUService",
            "--disable-blink-features=WebGPU", "--no-proxy-server", "--password-store=basic",
            "--enable-features=Vulkan", "--use-angle=vulkan"]))
        size = {"width": 430, "height": 932}
        ctx = browser.new_context(viewport=size, screen=size, is_mobile=True, has_touch=True, user_agent=UA)
        ctx.route("**/config.json",
                  lambda r: r.fulfill(status=200, content_type="application/json", body=CONFIG))
        pg = ctx.new_page()
        pg.on("console", lambda m: log.append(m.text[:300]))
        pg.on("pageerror", lambda e: (log.append(f"PAGEERROR {e}"), fails.append(f"page error {e}")))
        cdp = ctx.new_cdp_session(pg)

        def ask(what):
            return json.loads(pg.evaluate(f"window.ocw.{what}()") or "{}")

        def start():
            try:
                pg.wait_for_function("() => window.ocwGpu && document.getElementById('ocw-status').hidden"
                                     " && window.ocwFrames > 20 && window.ocw && window.ocw.steer"
                                     " && JSON.parse(window.ocw.steer() || '{}').riding", timeout=300000)
            except Exception as e:  # noqa: BLE001
                check("the ride starts", False, e)
            pg.wait_for_timeout(15000)
            pg.evaluate("(() => { const p = document.getElementById('ocw-devices');"
                        " if (p && !p.hidden) document.getElementById('ocw-devices-hide').click(); })()")

        def console(line):
            pg.evaluate(f"window.ocw.console({json.dumps(line)})")
            pg.wait_for_timeout(700)

        def tap(x, y):
            cdp.send("Input.dispatchTouchEvent", {"type": "touchStart", "touchPoints": [{"x": x, "y": y}]})
            pg.wait_for_timeout(90)
            cdp.send("Input.dispatchTouchEvent", {"type": "touchEnd", "touchPoints": []})
            pg.wait_for_timeout(700)

        def menu():
            for _ in range(40):
                m = ask("menu")
                rows, items = m.get("rows") or [], m.get("items") or []
                if len(rows) == len(items) and all(rows):
                    return m
                pg.wait_for_timeout(100)
            return m

        def row(name):
            """The item called name (its number and value aside), its
            list's pages turned."""
            for _ in range(10):
                m = menu()
                items = m.get("items") or []
                for i, t in enumerate(items):
                    t = t.split(":")[0].strip()
                    if t == name or t.partition(". ")[2] == name:
                        return i, m
                nxt = next((i for i, t in enumerate(items) if t.strip().startswith("Next (")), None)
                if nxt is None:
                    break
                r = m["rows"][nxt]
                tap(r[0] + r[2] / 2, r[1] + r[3] / 2)
            check(f"the row {name}", False, m.get("items"))
            return None, m

        def pick(name):
            i, m = row(name)
            if i is not None:
                # On the label: a value row's arrows step it.
                r = m["rows"][i]
                tap(r[0] + 30, r[1] + r[3] / 2)

        def shot(what):
            pg.screenshot(path=os.path.join(a.out, f"phone-{what}.png"))

        def navi():
            m = ask("hudMap")
            return m.get("screen"), m.get("screen_text")

        pg.goto(url)
        start()
        console("time 2026-06-20 10:30")
        console("set display.navi_auto off")
        # With the chevrons shown a phone held upright has no room for the
        # navi above the junction picker (spec 3.2 H2): the eye button.
        console("set controls.touch_controls hidden")
        console("hud.navi ride")
        pg.wait_for_timeout(1500)
        shot("before-navi-ride" if a.before else "navi-default")
        console("menu open")
        for name in ["Settings", "Display", "HUD", "Navi screens"]:
            pick(name)
        shot("before-settings" if a.before else "settings-navi-screens")
        if a.before:
            print(json.dumps({"items": menu().get("items"), "navi": navi()}))
        else:
            pick("Screens and fields")
            shot("settings-list")
            pick("Ride")
            console("set display.navi_ride speed,power,cadence,heart_rate")
            shot("settings-screen")
            pick("Fields")
            pick("Field 2")
            shot("settings-groups")
            pick("Power")
            shot("settings-values")
            pick("Power per kg")
            shot("settings-fields")
            console("set display.navi_own1 power_3s,heart_rate")
            console("set display.navi_screens ride,own1,map,climb,totals,status:off")
            console("menu close")
            want = {"ride": ["Speed", "W per kg", "Cadence", "Heart rate"], "own1": ["Power 3 s", "Heart rate"]}
            for again in ("", " after a reload"):
                if again:
                    pg.reload()
                    start()
                    console("time 2026-06-20 10:30")
                for screen, labels in want.items():
                    console(f"hud.navi {screen}")
                    pg.wait_for_timeout(1000)
                    name, text = navi()
                    fields = (text or "").split(" | ")
                    check(f"the navi shows {screen}'s fields{again}",
                          len(fields) == len(labels) and all(f.startswith(l) for f, l in zip(fields, labels)),
                          (name, text))
                    if not again:
                        shot(f"navi-{screen}")
        browser.close()
        httpd.shutdown()
    name = "phone-before.log" if a.before else "phone.log"
    with open(os.path.join(a.out, name), "w") as f:
        f.write("\n".join(log) + "\n")
    print(f"{len(fails)} failed")
    sys.exit(1 if fails else 0)


if __name__ == "__main__":
    main()
