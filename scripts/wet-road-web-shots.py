#!/usr/bin/env python3
"""The wet road in the browser (spec 14 Phase 9, S4 *Wet surfaces*, realism
plan L10a): the Vaduz view of scripts/wet-road-scenes.toml in rain, on the
WebGPU build at High and the WebGL 2 build at Low.

    make web && scripts/wet-road-web-shots.py [--out test-output/wet-road/web]

Saves OUT/web-<gpu>-<quality>-{sky,ambient,dry}.jpg: the rule, the look before
it (`wet.reflection ambient`) and the dry road in the same light. Exits 1 on a
rendering error. The place is on the published
earth (scripts/earth_place.py)."""

import argparse
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import earth_place  # noqa: E402
import web_browser  # noqa: E402

NEAR = "-2430,2220"
WORLD = urllib.parse.quote(earth_place.world("liechtenstein", NEAR), safe="")
# The public key the published earth is signed under.
ROOTS = os.path.join(HERE, "../crates/ocw-worldstore/keys/preview-roots.json")
SETUP = ["view auto off", "traffic road off", "traffic air off", "hud off",
         "camera.orbit 160 6 7", "camera.aim 6 2", "time 2026-05-20 15:00", "time pause",
         "weather rain", "weather wet=1 puddles=0.6"]
STATES = [("sky", ["wet.reflection sky"]), ("ambient", ["wet.reflection ambient"]),
          ("dry", ["wet.reflection sky", "weather wet=0 puddles=0"])]


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/wet-road/web")
    p.add_argument("--size", default="1280x720")
    a = p.parse_args()
    with open(ROOTS) as f:
        root_key = re.search(r'"public_key"\s*:\s*"([0-9a-fA-F]{64})"', f.read()).group(1)
    webgl2 = load("test_web_webgl2", "test-web-webgl2.py")
    tw = webgl2.test_web()
    os.makedirs(a.out, exist_ok=True)
    httpd = tw.web_serve().server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    root = f"http://127.0.0.1:{httpd.server_address[1]}/"
    w, h = a.size.split("x")
    profile = tempfile.mkdtemp(prefix="ocw-chromium-")
    cmd_r, cmd_w = os.pipe()
    res_r, res_w = os.pipe()
    os.set_inheritable(cmd_r, True)
    os.set_inheritable(res_w, True)

    def child_fds():
        os.dup2(cmd_r, 3)
        os.dup2(res_w, 4)

    lines, runs = [], []
    with open(os.path.join(a.out, "browser.log"), "w") as log:
        proc = subprocess.Popen(
            [web_browser.find(), "--headless=new", "--remote-debugging-pipe", f"--user-data-dir={profile}",
             "--no-first-run", "--no-default-browser-check", "--disable-extensions", "--password-store=basic",
             f"--window-size={w},{h}", "--hide-scrollbars", "--mute-audio", "--use-fake-device-for-media-stream",
             "--ignore-gpu-blocklist", "--enable-gpu-rasterization", "--enable-unsafe-webgpu",
             "--enable-features=Vulkan,WebGPUService", "--use-angle=vulkan", "about:blank"],
            preexec_fn=child_fds, close_fds=False, stdout=log, stderr=subprocess.STDOUT,
            env=web_browser.browser_env())
        os.close(cmd_r)
        os.close(res_w)
        cdp = tw.Cdp(proc, cmd_w, res_r)
        try:
            targets = cdp.call("Target.getTargets", session=False)["targetInfos"]
            page = next(t for t in targets if t["type"] == "page")
            cdp.session = cdp.call("Target.attachToTarget", {"targetId": page["targetId"], "flatten": True},
                                   session=False)["sessionId"]
            for m in ("Runtime.enable", "Log.enable", "Page.enable"):
                cdp.call(m)
            cdp.call("Emulation.setDeviceMetricsOverride",
                     {"width": int(w), "height": int(h), "deviceScaleFactor": 1, "mobile": False})

            def say(commands):
                for c in commands:
                    cdp.eval(f"window.ocw.console({json.dumps(c)})")

            def frames(n, longest=240.0):
                # A software or shared GPU draws a few frames a second: wait
                # for frames, not only for time.
                end, last = time.time() + longest, cdp.eval("window.ocwFrames") + n
                while time.time() < end and cdp.eval("window.ocwFrames") < last:
                    cdp.pump(0.2)
                    time.sleep(0.2)

            for gpu, quality in (("webgpu", "high"), ("webgl2", "low")):
                label = f"web-{gpu}-{quality}"
                url = (f"{root}?gpu={gpu}&quality={quality}&bots=0&power=0&world={WORLD}"
                       f"&trust-root={root_key}&free=1&near={NEAR}")
                r = webgl2.ride(tw, cdp, url, label, lines, timeout=180.0)
                say(SETUP)
                time.sleep(20.0)
                frames(120)
                for state, commands in STATES:
                    say(commands)
                    frames(12)
                    r[state] = cdp.screenshot(os.path.join(a.out, f"{label}-{state}.jpg"))
                for e in cdp.events:
                    if e["method"] == "Runtime.consoleAPICalled":
                        text = tw.console_text(e)
                        if any(k in text for k in webgl2.RENDER_ERRORS):
                            r["errors"].append(text[:400])
                runs.append(r)
        finally:
            try:
                cdp.send("Browser.close", session=False)
                proc.wait(timeout=10)
            except Exception:  # noqa: BLE001
                proc.kill()
            httpd.shutdown()
            shutil.rmtree(profile, ignore_errors=True)
            log.write("\n".join(lines) + "\n")
    print(json.dumps(runs, indent=2))
    sys.exit(1 if any(r["errors"] or (r.get("chosen") or {}).get("api") not in r["label"] for r in runs) else 0)


if __name__ == "__main__":
    main()
