#!/usr/bin/env python3
"""Pictures of the page log's buttons in the ride's button row on a phone
(spec 14 Phase 10, 10G *The page log*).

    scripts/log-row-phone-shots.py [--dir target/web] [--out DIR] [--tag after]
                                   [--world QUERY] [--case NAME ...]

Playwright's Chromium as an Android phone (muted), WebGL 2 at Low, on the
preview's page: 402 x 874 with a notch, 360 x 640 and a phone held
sideways, by day and at night. Each case takes the ride with the log
closed, open with its text, and open with the text hidden, all at one place
(the ride stands still), with a made-up weather credit in the top panel and
the echo test's box at the lower left. --tag names the build (before /
after). --world: the query of a world on the page's server
("world=liechtenstein&trust-root=HEX"), else the test route Hills. Every
rider has a look of their own, which needs an account in the browser: the
page signs in at the fake issuer.
"""
import argparse
import importlib.util
import json
import os
import subprocess
import sys
import threading
import urllib.parse

import shot_check
import web_browser
from web_browser import MUTE_FLAGS, mute_browser  # (no sound: spec 11.4)

HERE = os.path.dirname(os.path.abspath(__file__))
VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
CONFIG = json.dumps({"channel": "preview", "worlds": "worlds/", "server": "", "voice": "", "signin": "",
                     "build": "log-row", "start": []})
UA = ("Mozilla/5.0 (Linux; Android 14; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) "
      "Chrome/131.0.0.0 Mobile Safari/537.36")
NOTCH, SIDE, NONE = (59, 0, 34, 0), (0, 59, 21, 59), (0, 0, 0, 0)
DAY, NIGHT = "2026-06-20 12:30", "2026-06-20 23:30"
# name: (size, insets, time, the rider's look)
CASES = {
    "402-day": ((402, 874), NOTCH, DAY,
                ("character --seeded 3", "kit.design --pattern band --jersey #1565C0 --second #FFEB3B --helmet #FAFAFA",
                 "workshop.paint #D81B60")),
    "402-night": ((402, 874), NOTCH, NIGHT,
                  ("character --seeded 6", "kit.design --pattern stripes --jersey #FF7043 --second #37474F"
                   " --helmet #FFCA28", "workshop.paint #00ACC1")),
    "360-day": ((360, 640), NONE, DAY,
                ("character --seeded 9", "kit.design --pattern chevrons --jersey #2E7D32 --second #F5F5F5"
                 " --helmet #D32F2F", "workshop.paint #FB8C00")),
    "sideways-day": ((874, 402), SIDE, DAY,
                     ("character --seeded 12", "kit.design --pattern sash --jersey #6A1B9A --second #FAFAFA"
                      " --helmet #29B6F6", "workshop.paint #C0CA33")),
    "sideways-night": ((874, 402), SIDE, NIGHT,
                       ("character --seeded 15", "kit.design --pattern band --jersey #00897B --second #FFF176"
                        " --helmet #F2F2EE", "workshop.paint #8E24AA")),
}


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/log-row")
    p.add_argument("--tag", default="after")
    p.add_argument("--world", default="route=hills")
    p.add_argument("--case", action="append", choices=list(CASES))
    a = p.parse_args()
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        py = os.path.join(VENV, "bin", "python")
        if sys.executable == py or not os.path.exists(py):
            sys.exit("log-row-phone-shots: no Playwright here – run `make deps-webkit` first")
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    ws = load("web_serve", "web-serve.py")
    os.makedirs(a.out, exist_ok=True)
    fails, log = [], []
    issuer_p = subprocess.Popen(["cargo", "run", "-q", "-p", "ocw-test-issuer", "--example", "serve"],
                                stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, cwd=os.path.dirname(HERE))
    issuer = issuer_p.stdout.readline().strip()
    if not issuer.startswith("http"):
        sys.exit(f"log-row-phone-shots: no issuer: {issuer!r}")

    def ride(pw, url, case):
        size, insets, clock, look = CASES[case]
        browser = mute_browser(pw.chromium.launch(executable_path=web_browser.find(), args=[
            *MUTE_FLAGS, "--ignore-gpu-blocklist", "--disable-features=WebGPU,WebGPUService",
            "--disable-blink-features=WebGPU", "--no-proxy-server", "--password-store=basic",
            "--enable-features=Vulkan", "--use-angle=vulkan"], env=web_browser.browser_env()))
        vp = {"width": size[0], "height": size[1]}
        ctx = browser.new_context(viewport=vp, screen=vp, is_mobile=True, has_touch=True, user_agent=UA,
                                  device_scale_factor=2)
        ctx.route("**/config.json",
                  lambda r: r.fulfill(status=200, content_type="application/json", body=CONFIG))
        ctx.add_init_script("try { for (const k of ['fullscreen', 'turn']) localStorage.setItem('ocw.tip.' + k, '1'); }"
                            " catch (e) {}"
                            " if (!navigator.share) Object.defineProperty(navigator, 'share', {value: () => Promise.resolve()});")
        pg = ctx.new_page()
        pg.on("console", lambda m: log.append(f"{case}: {m.text[:300]}"))
        cdp = ctx.new_cdp_session(pg)
        riding = ("() => window.ocwGpu && document.getElementById('ocw-status').hidden"
                  " && window.ocwFrames > 20 && window.ocw && window.ocw.steer"
                  " && JSON.parse(window.ocw.steer() || '{}').riding")

        def signed_in():
            try:
                return pg.evaluate("!!localStorage.getItem('ocw.account.session')")
            except Exception:  # noqa: BLE001 (the page is on its way to the issuer and back)
                return False

        page = url + "&safe-insets=" + ",".join(map(str, insets))
        pg.goto(page)
        pg.wait_for_function(riding, timeout=300000)
        pg.evaluate("window.ocw.console('account signin google')")
        for _ in range(120):
            if signed_in():
                break
            pg.wait_for_timeout(500)
        # (again: the page forgets the safe-insets test option on the way back)
        pg.wait_for_load_state()
        pg.goto(page)
        pg.wait_for_function(riding, timeout=300000)

        def ask(what):
            return json.loads(pg.evaluate(f"window.ocw.{what}()") or "{}")

        def tap(x, y, wait=900):
            cdp.send("Input.dispatchTouchEvent", {"type": "touchStart", "touchPoints": [{"x": x, "y": y, "id": 1}]})
            pg.wait_for_timeout(60)
            cdp.send("Input.dispatchTouchEvent", {"type": "touchEnd", "touchPoints": []})
            pg.wait_for_timeout(wait)

        def shot(what):
            # (never a garbled 3D view: spec 11.4.4)
            data, info = shot_check.guarded_shot(pg.screenshot, log=print)
            if info["verdict"] == "garbled":
                fails.append(f"{case} {what}: garbled")
            with open(os.path.join(a.out, f"{case}-{what}-{a.tag}.png"), "wb") as f:
                f.write(data)

        for line in [*look, f"time {clock}", "set controls.touch_controls shown", "set controls.touch_tip_seen on",
                     "dev.hud_credit Weather: DWD, MET Norway, CC BY 4.0", "voice.echo on"]:
            pg.evaluate(f"window.ocw.console({json.dumps(line)})")
        pg.evaluate("(() => { const p = document.getElementById('ocw-devices');"
                    " if (p && !p.hidden) document.getElementById('ocw-devices-hide').click(); })()")
        pg.wait_for_timeout(9000)
        pg.evaluate("window.ocw.console('teleport 0.6')")
        pg.wait_for_timeout(6000)
        shot("closed")
        r = ask("steer")["console_button"]
        x, y = (r[0] + r[2]) / 2, (r[1] + r[3]) / 2
        tap(x, y)
        shot("text")
        pg.click("#ocw-log button[data-log=size]")
        pg.wait_for_timeout(900)
        shot("buttons")
        hud = ask("hudLayout")
        print(json.dumps({"case": case, "tag": a.tag, "row": r, "log": pg.evaluate(
            "[...document.querySelectorAll('#ocw-log button')].filter((b) => b.getClientRects().length)"
            ".map((b) => { const r = b.getBoundingClientRect(); return [b.dataset.log, r.left, r.top, r.width, r.height]; })"),
            "panel": hud.get("top_panel"), "credit": hud.get("credit"), "voice_box": hud.get("voice_box"),
            "junction_fan": hud.get("junction_fan"), "navi": ask("hudMap").get("rect"),
            "profile": hud.get("profile"), "preview": pg.evaluate(
                "(() => { const r = document.getElementById('ocw-preview-bar').getBoundingClientRect();"
                " return [r.left, r.top, r.width, r.height]; })()")}), flush=True)
        browser.close()

    httpd = ws.server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    url = (f"http://127.0.0.1:{httpd.server_address[1]}/?{a.world}&auth={urllib.parse.quote(issuer, safe='')}"
           "&power=150&bots=2&touch=on&gpu=webgl2&quality=low")
    with sync_playwright() as pw:
        for case in a.case or CASES:
            try:
                ride(pw, url, case)
            except Exception as e:  # noqa: BLE001
                print(f"FAIL {case}: {e}", flush=True)
                fails.append(case)
    httpd.shutdown()
    issuer_p.stdin.close()
    issuer_p.wait(10)
    with open(os.path.join(a.out, f"{a.tag}.log"), "w") as f:
        f.write("\n".join(log) + "\n")
    print(f"{len(fails)} failed {fails}")
    sys.exit(1 if fails else 0)


if __name__ == "__main__":
    main()
