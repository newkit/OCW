#!/usr/bin/env python3
"""Atmospheric fog (spec 4.6.4) in the browser's WebGL 2 build: each view
twice from one page, `sky.atmospheric-fog off` (before) and on (after).

    scripts/atmospheric-fog-web-shots.py [--out DIR] [--dir target/web]

Needs the WebGL 2 build and Liechtenstein for the web (`WEB_GPU=webgl2
make web`, `make web-worlds`) and Playwright (`make deps-webkit`); run it
with that venv's python.
"""

import argparse
import importlib.util
import os
import sys
import threading

from playwright.sync_api import sync_playwright

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import web_browser  # noqa: E402

# name, local date and time, far.goto (latitude longitude height above the
# ground, heading, pitch): from above Triesenberg west over the Rhine valley.
VIEWS = [
    ("rhine-valley-noon", "2026-06-21 11:30", "47.118 9.553 350 285 -7"),
    ("rhine-valley-evening", "2026-06-21 20:30", "47.118 9.553 350 295 -5"),
]


def test_web():
    spec = importlib.util.spec_from_file_location("test_web", os.path.join(HERE, "test-web.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/atmospheric-fog")
    a = p.parse_args()
    os.makedirs(a.out, exist_ok=True)
    httpd = test_web().web_serve().server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    root = f"http://127.0.0.1:{httpd.server_address[1]}/"
    trust = open("target/web-keys/root.hex").read().strip()
    url = f"{root}?world=liechtenstein&trust-root={trust}&gpu=webgl2&quality=high&bots=0"
    with sync_playwright() as pw:
        browser = web_browser.mute_browser(pw.chromium.launch(
            executable_path=web_browser.find(),
            args=["--mute-audio", "--use-fake-device-for-media-stream", "--ignore-gpu-blocklist",
                  "--enable-gpu-rasterization", "--use-angle=vulkan", "--enable-features=Vulkan"]))
        pg = browser.new_context(viewport={"width": 1600, "height": 900}).new_page()
        pg.on("pageerror", lambda e: print("PAGEERROR", str(e)[:300], flush=True))
        pg.on("console", lambda m: print(m.text[:300], flush=True)
              if "fog" in m.text or m.type == "error" else None)
        pg.goto(url)
        pg.wait_for_function("() => window.ocwGpu && document.getElementById('ocw-status').hidden"
                             " && window.ocwFrames > 20", timeout=300000)

        def console(line, wait_ms=300):
            pg.evaluate("line => window.ocw.console(line)", line)
            pg.wait_for_timeout(wait_ms)

        # The page's own panels out of the picture.
        pg.add_style_tag(content="#ocw-devices, #ocw-devices-show { display: none !important; }")

        for line in ("hud off", "hud.profile off", "sim.power 0", "weather.transition instant",
                     "weather clear", "time pause", "god.flight hover", "god on"):
            console(line)
        for name, when, pose in VIEWS:
            console(f"time {when}")
            console(f"far.goto {pose}", 25000)
            for side, switch in (("before", "off"), ("after", "on")):
                console(f"sky.atmospheric-fog {switch}", 6000)
                path = os.path.join(a.out, f"web-webgl2-{name}-{side}.png")
                pg.screenshot(path=path)
                frames = pg.evaluate("[window.ocwFrames, performance.now()]")
                pg.wait_for_timeout(8000)
                later = pg.evaluate("[window.ocwFrames, performance.now()]")
                fps = (later[0] - frames[0]) * 1000.0 / (later[1] - frames[1])
                print(f"{path}  {fps:.1f} frames/s", flush=True)
        browser.close()
    httpd.shutdown()


if __name__ == "__main__":
    main()
