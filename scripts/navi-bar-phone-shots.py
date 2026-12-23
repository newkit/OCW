#!/usr/bin/env python3
"""Pictures of the slim navigation bar on a phone in the browser app (spec
3.2 *The slim bar*).

    scripts/navi-bar-phone-shots.py --grid GRID_DIR --trust-root KEY.json \\
        [--dir target/web] [--out DIR] [--before] [--case NAME ...]

Playwright's Chromium as an Android phone (muted) rides the grid version
GRID_DIR alone on the page's own server, WebGL 2 at Low, touch controls
shown: 430 x 932 with a notch on the Ride and (at night) the Map screen,
360 x 640, and a phone held sideways as the control. Each case takes a
picture with the junction picker up and one after it, and follows the ride
meanwhile: the bar over none of the HUD's boxes and inside the safe area,
the navi and the bar never at once, each for a while. The pictures' ridden
distances go to OUT/places.json; --before (a build without the bar) takes
its pictures at the same ones. Every rider has a look of their own, which
needs an account in the browser: the page signs in at the fake issuer.
Exits 0 when every check passed.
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
import time
import urllib.parse

import shot_check
import web_browser
from web_browser import MUTE_FLAGS, mute_browser  # (no sound: spec 11.4)

HERE = os.path.dirname(os.path.abspath(__file__))
VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
CONFIG = json.dumps({"worlds": "worlds/", "server": "", "voice": "", "signin": "", "build": "navi-bar"})
UA = ("Mozilla/5.0 (Linux; Android 14; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) "
      "Chrome/131.0.0.0 Mobile Safari/537.36")
NOTCH, SIDE, NONE = (59, 0, 34, 0), (0, 59, 21, 59), (0, 0, 0, 0)
# name: (size, insets, screen, time, the rider's look)
CASES = {
    "430-ride": ((430, 932), NOTCH, "ride", "2026-06-20 12:30",
                 ("character --seeded 2", "kit.design --pattern band --jersey #C62828 --second #FDD835 --helmet #212121",
                  "workshop.paint #1E88E5")),
    "430-map-night": ((430, 932), NOTCH, "map", "2026-06-20 23:30",
                      ("character --seeded 5", "kit.design --pattern stripes --jersey #FF8F00 --second #263238"
                       " --helmet #F2F2EE", "workshop.paint #43A047")),
    "360-ride": ((360, 640), NONE, "ride", "2026-06-20 09:30",
                 ("character --seeded 8", "kit.design --pattern chevrons --jersey #6A1B9A --second #F5F5F5"
                  " --helmet #FFB300", "workshop.paint #FDD835")),
    "sideways-ride": ((932, 430), SIDE, "ride", "2026-06-20 12:30",
                      ("character --seeded 11", "kit.design --pattern sash --jersey #00897B --second #FAFAFA"
                       " --helmet #E53935", "workshop.paint #E53935")),
}


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def overlap(a, b):
    return (min(a[0] + a[2], b[0] + b[2]) - max(a[0], b[0]) > 0.5
            and min(a[1] + a[3], b[1] + b[3]) - max(a[1], b[1]) > 0.5)


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--grid", required=True)
    p.add_argument("--zone", default="32N")
    p.add_argument("--start", default=None, help="LAT,LON to start near")
    p.add_argument("--trust-root", default=None, metavar="FILE", help="the test root key the grid is signed with")
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/navi-bar")
    p.add_argument("--power", default="260")
    p.add_argument("--seconds", type=float, default=150, help="the longest ride of a case")
    p.add_argument("--case", action="append", choices=list(CASES))
    p.add_argument("--before", action="store_true")
    a = p.parse_args()
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        py = os.path.join(VENV, "bin", "python")
        if sys.executable == py or not os.path.exists(py):
            sys.exit("navi-bar-phone-shots: no Playwright here – run `make deps-webkit` first")
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    ws = load("web_serve", "web-serve.py")
    grid = os.path.abspath(os.path.expanduser(a.grid))
    version = json.load(open(os.path.join(grid, "root.json")))["signed"]["version"]
    os.makedirs(a.out, exist_ok=True)
    places_file = os.path.join(a.out, "places.json")
    places = json.load(open(places_file)) if os.path.exists(places_file) else {}
    tag = "before" if a.before else "after"
    fails, log = [], []
    issuer_p = subprocess.Popen(["cargo", "run", "-q", "-p", "ocw-test-issuer", "--example", "serve"],
                                stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, cwd=os.path.dirname(HERE))
    issuer = issuer_p.stdout.readline().strip()
    if not issuer.startswith("http"):
        sys.exit(f"navi-bar-phone-shots: no issuer: {issuer!r}")

    def check(name, ok, detail=""):
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {str(detail)[:400]}", flush=True)
        if not ok:
            fails.append(name)

    def ride(pw, url, case):
        size, insets, screen, clock, look = CASES[case]
        browser = mute_browser(pw.chromium.launch(executable_path=web_browser.find(), args=[
            *MUTE_FLAGS, "--ignore-gpu-blocklist", "--disable-features=WebGPU,WebGPUService",
            "--disable-blink-features=WebGPU", "--no-proxy-server", "--password-store=basic",
            "--enable-features=Vulkan", "--use-angle=vulkan"], env=web_browser.browser_env()))
        vp = {"width": size[0], "height": size[1]}
        ctx = browser.new_context(viewport=vp, screen=vp, is_mobile=True, has_touch=True, user_agent=UA)
        ctx.route("**/config.json",
                  lambda r: r.fulfill(status=200, content_type="application/json", body=CONFIG))
        # The page's one-time hints seen already.
        ctx.add_init_script("try { for (const k of ['fullscreen', 'turn'])"
                            " localStorage.setItem('ocw.tip.' + k, '1'); } catch (e) {}")
        pg = ctx.new_page()
        pg.on("console", lambda m: log.append(f"{case}: {m.text[:300]}"))
        pg.on("pageerror", lambda e: check(f"{case}: no page error", False, e))
        riding = ("() => window.ocwGpu && document.getElementById('ocw-status').hidden"
                  " && window.ocwFrames > 20 && window.ocw && window.ocw.steer"
                  " && JSON.parse(window.ocw.steer() || '{}').riding")

        def signed_in():
            try:
                return pg.evaluate("!!localStorage.getItem('ocw.account.session')")
            except Exception:  # noqa: BLE001 (the page is on its way to the issuer and back)
                return False

        try:
            page = url + "&safe-insets=" + ",".join(map(str, insets))
            pg.goto(page)
            pg.wait_for_function(riding, timeout=300000)
            pg.evaluate("window.ocw.console('account signin google')")
            for _ in range(120):
                if signed_in():
                    break
                pg.wait_for_timeout(500)
            check(f"{case}: signed in", signed_in())
            # (again: the page forgets the safe-insets test option on the way back)
            pg.wait_for_load_state()
            pg.goto(page)
            pg.wait_for_function(riding, timeout=300000)
        except Exception as e:  # noqa: BLE001
            check(f"{case}: the ride starts", False, e)
            browser.close()
            return

        def ask(what):
            return json.loads(pg.evaluate(f"window.ocw.{what}()") or "{}")

        for line in [*look, f"time {clock}", "set display.navi_auto off",
                     "set controls.touch_controls shown", f"hud.navi {screen}"]:
            pg.evaluate(f"window.ocw.console({json.dumps(line)})")
        pg.evaluate("(() => { const p = document.getElementById('ocw-devices');"
                    " if (p && !p.hidden) document.getElementById('ocw-devices-hide').click(); })()")

        def ridden():
            return round(ask("devices").get("distance_m") or 0.0, 1)

        def shot(what):
            # (never a garbled 3D view: spec 11.4.4)
            data, info = shot_check.guarded_shot(pg.screenshot, log=print)
            check(f"{case}: the picture {what} is not garbled", info["verdict"] != "garbled", info["verdict"])
            with open(os.path.join(a.out, f"{case}-{what}-{tag}.png"), "wb") as f:
                f.write(data)

        end = time.monotonic() + a.seconds
        if a.before:
            for what, at in places.get(case, {}).items():
                while ridden() < at and time.monotonic() < end + 60:
                    pg.wait_for_timeout(30)
                shot(what)
                m = ask("hudMap")
                print(json.dumps({"case": case, "what": what, "ridden": ridden(), "shown": m.get("shown")}))
            browser.close()
            return
        upright = size[1] > size[0]
        spans, taken = [], {}
        while time.monotonic() < end:
            pg.wait_for_timeout(200)
            m, hud, now = ask("hudMap"), ask("hudLayout"), time.monotonic()
            kind = "bar" if m.get("bar") else "navi" if m.get("shown") else "nothing"
            if m.get("bar") and m.get("shown"):
                check(f"{case}: not both at once", False, m)
            if not spans or spans[-1][0] != kind:
                spans.append([kind, now, now, m.get("bar_text")])
            spans[-1][2] = now
            held = now - spans[-1][1]
            if kind == "bar" and held > 3 and "junction" not in taken:
                taken["junction"] = ridden()
                shot("junction")
                bar = m["bar"]
                boxes = {k: hud.get(k) for k in ("top_panel", "top_right", "profile", "touch_tip")}
                for i, c in enumerate((hud.get("chevrons") or []) + (hud.get("buttons") or [])):
                    boxes[f"touch {i}"] = c
                on = [k for k, b in boxes.items() if b and overlap(bar, b)]
                check(f"{case}: the bar covers none of the HUD's boxes", not on, {"bar": bar, "on": on})
                w, h = size
                check(f"{case}: the bar is inside the safe area",
                      bar[0] >= insets[3] and bar[1] >= insets[0] and bar[0] + bar[2] <= w - insets[1]
                      and bar[1] + bar[3] <= h - insets[2], bar)
                n = len((m.get("bar_text") or "").split(" | "))
                check(f"{case}: two or three values", 2 <= n <= 3, m.get("bar_text"))
            if kind == "navi" and held > 3 and "junction" in taken and "after-it" not in taken:
                taken["after-it"] = ridden()
                shot("after-it")
                break
            if not upright and now > end - a.seconds + 30:
                taken["junction"] = ridden()
                shot("junction")
                break
        print(json.dumps({"case": case, "spans": [[k, round(t1 - t0, 1), x] for k, t0, t1, x in spans],
                          "taken": taken}, ensure_ascii=False), flush=True)
        if upright:
            check(f"{case}: a bar at a junction, the full navi after it", len(taken) == 2, taken)
            check(f"{case}: no flicker", all(s[2] - s[1] > 1.0 for s in spans[1:-1]), len(spans))
        else:
            check(f"{case}: no bar", all(s[0] != "bar" for s in spans), len(spans))
        places[case] = taken
        browser.close()

    with tempfile.TemporaryDirectory(prefix="ocw-navi-bar-") as site, sync_playwright() as pw:
        site_dir = os.path.join(site, "web")
        shutil.copytree(a.dir, site_dir, symlinks=True, ignore=shutil.ignore_patterns("worlds"))
        os.makedirs(os.path.join(site_dir, "worlds", "grid"))
        os.symlink(grid, os.path.join(site_dir, "worlds", "grid", version))
        httpd = ws.server(site_dir, stats={})
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        url = (f"http://127.0.0.1:{httpd.server_address[1]}/?world=/worlds/grid/{version}/root.json%23{a.zone}"
               f"&auth={urllib.parse.quote(issuer, safe='')}&free=1&power={a.power}&bots=2&touch=on&gpu=webgl2&quality=low"
               + (f"&near={a.start}" if a.start else "")
               + (f"&trust-root={json.load(open(os.path.expanduser(a.trust_root)))['public_key']}" if a.trust_root else ""))
        for case in a.case or CASES:
            ride(pw, url, case)
        httpd.shutdown()
    issuer_p.stdin.close()
    issuer_p.wait(10)
    if not a.before:
        with open(places_file, "w") as f:
            json.dump(places, f, indent=1)
    with open(os.path.join(a.out, f"{tag}.log"), "w") as f:
        f.write("\n".join(log) + "\n")
    print(f"{len(fails)} failed")
    sys.exit(1 if fails else 0)


if __name__ == "__main__":
    main()
