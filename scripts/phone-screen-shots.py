#!/usr/bin/env python3
"""Pictures of the ride screen on a phone in the browser app (spec 3.2 *The
ride screen on a phone*): the status box, the first-ride tip, the navi's
Climb screen and the exit keys at a junction.

    scripts/phone-screen-shots.py --grid GRID_DIR --trust-root KEY.json
        [--dir target/web] [--out DIR] [--tag after] [--case NAME ...]

Playwright's Chromium as an Android phone (muted) rides the grid version
GRID_DIR alone on the page's own server, WebGL 2 at Low, upright at 390 and
430 px and sideways: --tag names the build (before, after), both take their
pictures at the same places. Each case checks the page's own layout data
(window.ocw.hudLayout(), hudMap()) too; a build of before fails there. Every
rider has a look of their own, which needs an account: the page signs in at
the fake issuer. Exits 0 when every check passed.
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
CONFIG = json.dumps({"worlds": "worlds/", "server": "", "voice": "", "signin": "", "build": "phone-screen"})
UA = ("Mozilla/5.0 (Linux; Android 14; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) "
      "Chrome/131.0.0.0 Mobile Safari/537.36")
NOTCH, SIDE = (59, 0, 34, 0), (0, 59, 21, 59)
LOOKS = {
    "ada": ("character --seeded 2", "kit.design --pattern band --jersey #C62828 --second #FDD835 --helmet #212121",
            "workshop.paint #1E88E5"),
    "bea": ("character --seeded 5", "kit.design --pattern stripes --jersey #FF8F00 --second #263238 --helmet #F2F2EE",
            "workshop.paint #43A047"),
    "cy": ("character --seeded 8", "kit.design --pattern chevrons --jersey #6A1B9A --second #F5F5F5 --helmet #FFB300",
           "workshop.paint #FDD835"),
    "dee": ("character --seeded 11", "kit.design --pattern sash --jersey #00897B --second #FAFAFA --helmet #E53935",
            "workshop.paint #E53935"),
}
# name: (size, insets, what, rider, time). what: "tip" – the first ride with
# its tip and the status box; "climb" – the navi's Climb screen on a climb;
# "click" / "keys" – at a junction after a mouse click / with a key pressed;
# "devices" – at the junction on the route's first metres, ridden by touch:
# the page's Devices button; "shadow" – at --shadow-km, the HUD off: the
# rider's shadow on the road (--query "&shadowfix=wide": as before v-next).
CASES = {
    "430-tip": ((430, 932), NOTCH, "tip", "ada", "2026-06-20 12:30"),
    "390-tip": ((390, 844), NOTCH, "tip", "bea", "2026-06-20 10:00"),
    "sideways-tip": ((932, 430), SIDE, "tip", "cy", "2026-06-20 15:30"),
    "430-climb": ((430, 932), NOTCH, "climb", "dee", "2026-06-20 12:30"),
    "390-climb": ((390, 844), NOTCH, "climb", "cy", "2026-06-20 09:30"),
    "360-climb": ((360, 640), (0, 0, 0, 0), "climb", "ada", "2026-06-20 16:30"),
    "430-click": ((430, 932), NOTCH, "click", "bea", "2026-06-20 11:30"),
    "390-keys": ((390, 844), NOTCH, "keys", "dee", "2026-06-20 13:30"),
    "sideways-keys": ((932, 430), SIDE, "keys", "ada", "2026-06-20 14:30"),
    "390-devices": ((390, 844), NOTCH, "devices", "ada", "2026-06-20 10:30"),
    "430-devices": ((430, 932), NOTCH, "devices", "cy", "2026-06-20 15:00"),
    "sideways-devices": ((844, 390), SIDE, "devices", "bea", "2026-06-20 12:00"),
    "390-shadow": ((390, 844), NOTCH, "shadow", "cy", "2026-06-20 10:30"),
    "430-shadow": ((430, 932), NOTCH, "shadow", "dee", "2026-06-20 15:30"),
    "sideways-shadow": ((844, 390), SIDE, "shadow", "ada", "2026-06-20 10:30"),
    "sideways-shadow-2": ((844, 390), SIDE, "shadow", "bea", "2026-06-20 15:30"),
    "320-devices": ((320, 568), (0, 0, 0, 0), "devices", "dee", "2026-06-20 16:00"),
}


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--grid", required=True)
    p.add_argument("--zone", default="32N")
    p.add_argument("--route", default="Vaduz - Malbun")
    p.add_argument("--climb-km", default="2.4", help="where the route climbs")
    p.add_argument("--trust-root", default=None, metavar="FILE", help="the test root key the grid is signed with")
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/phone-screen")
    p.add_argument("--tag", default="after")
    p.add_argument("--power", default="260")
    p.add_argument("--shadow-km", default="1.2", help="where the shadow cases stand")
    p.add_argument("--query", default="", help="more options for the page's address (&key=value)")
    p.add_argument("--case", action="append", choices=list(CASES))
    a = p.parse_args()
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        py = os.path.join(VENV, "bin", "python")
        if sys.executable == py or not os.path.exists(py):
            sys.exit("phone-screen-shots: no Playwright here – run `make deps-webkit` first")
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    ws = load("web_serve", "web-serve.py")
    grid = os.path.abspath(os.path.expanduser(a.grid))
    version = json.load(open(os.path.join(grid, "root.json")))["signed"]["version"]
    os.makedirs(a.out, exist_ok=True)
    fails, log = [], []
    issuer_p = subprocess.Popen(["cargo", "run", "-q", "-p", "ocw-test-issuer", "--example", "serve"],
                                stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, cwd=os.path.dirname(HERE))
    issuer = issuer_p.stdout.readline().strip()
    if not issuer.startswith("http"):
        sys.exit(f"phone-screen-shots: no issuer: {issuer!r}")

    def check(name, ok, detail=""):
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {str(detail)[:500]}", flush=True)
        if not ok:
            fails.append(name)

    def ride(pw, base, case):
        size, insets, what, rider, clock = CASES[case]
        browser = mute_browser(pw.chromium.launch(executable_path=web_browser.find(), args=[
            *MUTE_FLAGS, "--ignore-gpu-blocklist", "--disable-features=WebGPU,WebGPUService",
            "--disable-blink-features=WebGPU", "--no-proxy-server", "--password-store=basic",
            "--enable-features=Vulkan", "--use-angle=vulkan"], env=web_browser.browser_env()))
        vp = {"width": size[0], "height": size[1]}
        ctx = browser.new_context(viewport=vp, screen=vp, device_scale_factor=2, is_mobile=True, has_touch=True,
                                  user_agent=UA)
        ctx.route("**/config.json",
                  lambda r: r.fulfill(status=200, content_type="application/json", body=CONFIG))
        ctx.add_init_script("try { for (const k of ['fullscreen', 'turn'])"
                            " localStorage.setItem('ocw.tip.' + k, '1'); } catch (e) {}")
        pg = ctx.new_page()
        pg.on("console", lambda m: log.append(f"{case}: {m.text[:300]}"))
        pg.on("pageerror", lambda e: check(f"{case}: no page error", False, e))
        riding = ("() => window.ocwGpu && document.getElementById('ocw-status').hidden"
                  " && window.ocwFrames > 20 && window.ocw && window.ocw.steer"
                  " && JSON.parse(window.ocw.steer() || '{}').riding")
        junction = what in ("click", "keys")
        url = (base + "&safe-insets=" + ",".join(map(str, insets))
               + ("&free=1" if junction else "&route=" + urllib.parse.quote(a.route))
               + ("" if junction else "&touch=on"))

        def signed_in():
            try:
                return pg.evaluate("!!localStorage.getItem('ocw.account.session')")
            except Exception:  # noqa: BLE001 (the page is on its way to the issuer and back)
                return False

        def ask(name):
            return json.loads(pg.evaluate(f"window.ocw.{name}()") or "{}")

        def say(line):
            pg.evaluate(f"window.ocw.console({json.dumps(line)})")

        try:
            pg.goto(url)
            pg.wait_for_function(riding, timeout=300000)
            say("account signin google")
            for _ in range(120):
                if signed_in():
                    break
                pg.wait_for_timeout(500)
            check(f"{case}: signed in", signed_in())
            pg.wait_for_load_state()
            pg.goto(url)
            pg.wait_for_function(riding, timeout=300000)
        except Exception as e:  # noqa: BLE001
            check(f"{case}: the ride starts", False, e)
            browser.close()
            return
        for line in [*LOOKS[rider], f"time {clock}", "set display.navi_auto off",
                     "set controls.touch_controls shown", "hud.navi " + ("climb" if what == "climb" else "map")]:
            say(line)
        pg.evaluate("(() => { const p = document.getElementById('ocw-devices');"
                    " if (p && !p.hidden) document.getElementById('ocw-devices-hide').click(); })()")
        if what == "climb":
            say("set controls.touch_tip_seen on")
            say(f"teleport {a.climb_km}")
        if what == "devices":
            say("set controls.touch_tip_seen on")
            pg.wait_for_timeout(6000)
            say("teleport 0.06")
        if what == "shadow":
            for line in ("hud off", f"teleport {a.shadow_km}"):
                say(line)
            pg.add_style_tag(content="#ocw-devices, #ocw-devices-show { display: none !important; }")
        if junction:
            say("set controls.touch_tip_seen on")
            end = time.monotonic() + 150
            while time.monotonic() < end and not ask("hudMap").get("bar"):
                pg.wait_for_timeout(200)
            check(f"{case}: a junction ahead", time.monotonic() < end or size[0] > size[1])
            if what == "click":
                pg.mouse.click(size[0] / 2, size[1] * 0.55)
            else:
                pg.keyboard.press("PageDown")
            pg.wait_for_timeout(1500)
        else:
            pg.wait_for_timeout(12000)
        data, info = shot_check.guarded_shot(pg.screenshot, log=print)
        check(f"{case}: the picture is not garbled", info["verdict"] != "garbled", info["verdict"])
        with open(os.path.join(a.out, f"{case}-{a.tag}.png"), "wb") as f:
            f.write(data)
        hud, m = ask("hudLayout"), ask("hudMap")
        print(json.dumps({"case": case, "hud": hud, "navi": m}, ensure_ascii=False), flush=True)
        top = hud.get("top_panel")
        if what != "shadow":
            check(f"{case}: the status box shows", bool(top), hud.get("text"))
        if what == "devices":
            b = pg.evaluate("(() => { const r = document.getElementById('ocw-devices-show').getBoundingClientRect();"
                            " return [r.left, r.top, r.width, r.height]; })()")
            boxes = {n: hud.get(n) for n in ("top_panel", "top_right", "profile", "junction_fan")}
            boxes.update({f"chevron {i}": c for i, c in enumerate(hud.get("chevrons") or [])}, navi=m.get("rect"))
            on = [n for n, r in boxes.items() if r and b[0] < r[0] + r[2] - 0.5 and r[0] < b[0] + b[2] - 0.5
                  and b[1] < r[1] + r[3] - 0.5 and r[1] < b[1] + b[3] - 0.5]
            check(f"{case}: the Devices button lies over nothing", b[2] > 0 and not on, {"button": b, "over": on, **boxes})
        if what == "tip":
            t = hud.get("touch_tip")
            check(f"{case}: the tip shows", bool(t))
            for b in hud.get("zone_bands") or []:
                check(f"{case}: the tip is clear of the zone's mark",
                      bool(t) and (t[1] >= b[1] + b[3] - 0.5 or t[1] + t[3] <= b[1] + 0.5), {"tip": t, "band": b})
        browser.close()

    with tempfile.TemporaryDirectory(prefix="ocw-phone-screen-") as site, sync_playwright() as pw:
        site_dir = os.path.join(site, "web")
        shutil.copytree(a.dir, site_dir, symlinks=True, ignore=shutil.ignore_patterns("worlds"))
        os.makedirs(os.path.join(site_dir, "worlds", "grid"))
        os.symlink(grid, os.path.join(site_dir, "worlds", "grid", version))
        httpd = ws.server(site_dir, stats={})
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        url = (f"http://127.0.0.1:{httpd.server_address[1]}/?world=/worlds/grid/{version}/root.json%23{a.zone}"
               f"&auth={urllib.parse.quote(issuer, safe='')}&power={a.power}&bots=2&gpu=webgl2&quality=low" + a.query
               + (f"&trust-root={json.load(open(os.path.expanduser(a.trust_root)))['public_key']}" if a.trust_root else ""))
        for case in a.case or CASES:
            ride(pw, url, case)
        httpd.shutdown()
    issuer_p.stdin.close()
    issuer_p.wait(10)
    with open(os.path.join(a.out, f"{a.tag}.log"), "w") as f:
        f.write("\n".join(log) + "\n")
    print(f"{len(fails)} failed")
    sys.exit(1 if fails else 0)


if __name__ == "__main__":
    main()
