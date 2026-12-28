#!/usr/bin/env python3
"""The browser's sky on a phone's screen, one flat colour and the sky dome
(spec 14 Phase 9, 9B *The sky without compute shaders*; realism plan L1).

    make web && scripts/sky-dome-web-shots.py [--engine chromium|webkit]
        [--only PLACE,...] [--out DIR] [--dir target/web] [--frames SECONDS]

Rides every place of scripts/sky-dome-shots.json in the WebGL 2 build at Low,
402 x 874 at 3, and saves PLACE-SHOT-{before,after}.png: the same page,
camera, rider and paused clock with `sky.dome off` and `on`. With --frames
also the frame times of both, and with the clock 600 times as fast (a new sky
table all the time). OUT/report.json has the numbers; exits 1 on an error in
the page. webkit: Playwright's WebKit as an iPhone (on a Mac: Apple's GPU).
The places are on the published earth (scripts/earth_place.py).
"""
import argparse
import importlib.util
import json
import os
import re
import sys
import threading
import time
import urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--engine", default="chromium", choices=["chromium", "webkit"])
    p.add_argument("--only", default="")
    p.add_argument("--out", default="test-output/sky-dome/phone")
    p.add_argument("--dir", default="target/web")
    p.add_argument("--frames", type=float, default=0.0)
    p.add_argument("--settle", type=float, default=15.0)
    a = p.parse_args()
    shots = load("material_web_shots", "material-web-shots.py")
    sync_playwright = shots.playwright()
    ios = load("test_web_ios", "test-web-ios.py")
    import earth_place
    import web_browser
    with open(os.path.join(HERE, "sky-dome-shots.json")) as f:
        conf = json.load(f)
    with open(shots.ROOTS) as f:
        root_key = re.search(r'"public_key"\s*:\s*"([0-9a-fA-F]{64})"', f.read()).group(1)
    only = [n for n in a.only.split(",") if n]
    os.makedirs(a.out, exist_ok=True)
    httpd = ios.web_serve().server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    root = f"http://127.0.0.1:{httpd.server_address[1]}/"
    report, failed = [], False
    with sync_playwright() as pw:
        if a.engine == "webkit":
            browser = web_browser.mute_browser(pw.webkit.launch())
        else:
            browser = web_browser.mute_browser(pw.chromium.launch(
                executable_path=web_browser.find(), env=web_browser.browser_env(),
                args=["--ignore-gpu-blocklist", "--enable-gpu-rasterization", "--use-angle=vulkan",
                      "--enable-features=Vulkan", "--disable-frame-rate-limit", "--disable-gpu-vsync",
                      *web_browser.MUTE_FLAGS]))
        device = {k: v for k, v in pw.devices["iPhone 15"].items() if k != "default_browser_type"}
        size = {"width": 402, "height": 874}
        device.update(viewport=size, screen=size)
        for place in conf["places"]:
            if only and place["name"] not in only:
                continue
            ctx = browser.new_context(**device)
            pg = ctx.new_page()
            lines = []
            pg.on("console", lambda m, lines=lines: lines.append(f"{m.type}: {m.text[:600]}"))
            pg.on("pageerror", lambda e, lines=lines: lines.append(f"PAGEERROR {e}"))
            q = {"gpu": "webgl2", "quality": "low", "memory": "phone", "bots": 0, "power": 0,
                 "materials": "off", "world": earth_place.world(place["world"], place["near"]), "trust-root": root_key,
                 "name": place["rider"], "free": 1, "near": place["near"]}
            pg.goto(root + "?" + urllib.parse.urlencode(q))

            def say(*commands):
                for c in commands:
                    pg.evaluate("(c) => window.ocw.console(c)", c)

            def frames(n, longest=60.0):
                # Frames drawn, not only time: a busy GPU draws few a second.
                end = time.time() + longest
                last = (pg.evaluate("window.ocwFrames") or 0) + n
                while time.time() < end and (pg.evaluate("window.ocwFrames") or 0) < last:
                    pg.wait_for_timeout(100)

            end, riding = time.time() + 240, False
            while time.time() < end and not riding:
                pg.wait_for_timeout(500)
                riding = pg.evaluate("!!window.ocw && (window.ocwFrames || 0) > 30"
                                     " && document.getElementById('ocw-status').hidden")
            say("view auto off", "traffic road off", "traffic air off", "hud off", "key.hold Down on")
            pg.keyboard.press("Shift")
            pg.wait_for_timeout(int(a.settle * 1000))
            r = {"place": place["name"], "engine": a.engine, "riding": bool(riding), "frames": {}}
            for s in place["shots"]:
                say(f"time {s['time']}", "time pause", f"weather {s['weather']} wind=0",
                    f"camera.look {s['look']}")
                pg.wait_for_timeout(4000)
                frames(60)
                for state, dome in (("before", "off"), ("after", "on")):
                    say(f"sky.dome {dome}")
                    frames(20)
                    pg.screenshot(path=os.path.join(a.out, f"{place['name']}-{s['name']}-{state}.png"))
            if a.frames:
                s = place["shots"][0]
                say(f"time {s['time']}", "time pause", f"camera.look {s['look']}")
                pg.wait_for_timeout(4000)
                for turn in ("1", "2"):
                    for state, commands in (("before", ["time pause", "sky.dome off"]),
                                            ("after", ["time pause", "sky.dome on"]),
                                            ("before-x600", ["sky.dome off", "time play", "time speed 600"]),
                                            ("after-x600", ["sky.dome on", "time play", "time speed 600"])):
                        say(f"time {s['time']}", *commands)
                        frames(60)
                        r["frames"][f"{state}-{turn}"] = pg.evaluate(shots.FRAMES_JS, a.frames)
            r["errors"] = [x for x in lines
                           if re.search(r"PAGEERROR|panicked|wgpu error|Validation|INVALID_", x)
                           and "openid-configuration" not in x][:5]
            failed |= bool(r["errors"]) or not riding
            with open(os.path.join(a.out, f"{place['name']}.log"), "w") as f:
                f.write("\n".join(lines) + "\n")
            report.append(r)
            print(json.dumps(r), flush=True)
            ctx.close()
        browser.close()
    httpd.shutdown()
    with open(os.path.join(a.out, "report.json"), "w") as f:
        json.dump(report, f, indent=1)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
