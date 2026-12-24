#!/usr/bin/env python3
"""The aircraft's lights on a phone in the browser (spec 14 Phase 18, 18C
*The aircraft's lights*): WebGL 2 at Low, the phone's size.

    scripts/test-web-air-lights.py [--dir target/web] [--out DIR]
                                   [--label after] [--no-checks]

One headless Chromium (muted, 390 x 844, two pixels per point) rides the
Hills route by the default place's sky with a made-up rider, follows one
simulated airliner with a standing world clock from its front left, 500 m,
3 km and 10 km away, at night, at dusk and by day. Each view is taken 40
times over about 8 s, and the lit pixels round the picture's middle (where
the aircraft is) are measured: the brightest at rest and at a flash.

  OUT/air-lights-<label>-<view>.png        the brightest of the pictures
  OUT/air-lights-<label>-<view>-dark.png   the darkest (between the flashes)
  OUT/air-lights-<label>.json              the numbers and checks

Exits 0 when the airliner's lights flash at night at every distance
(--no-checks: a build from before, only its pictures and numbers).
"""

import argparse
import importlib.util
import io
import json
import os
import shutil
import sys
import tempfile
import threading
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import web_browser  # noqa: E402  (scripts/web_browser.py: the pinned browser)

HERE = os.path.dirname(os.path.abspath(__file__))
SIZE = (390, 844)
SHOTS = 40
VIEWS = [
    ("night", "2026-07-15 23:30", "--body b --hair bun --hair-colour #C49A6C --skin 6"),
    ("dusk", "2026-07-15 21:35", "--body a --hair short --hair-colour #8D5524 --skin 9 --beard 1"),
    ("noon", "2026-07-15 13:00", "--body c --hair afro --hair-colour #111111 --skin 15"),
]
EYES = {"500m": (-350, -120, 335), "3km": (-2100, -550, 2070), "10km": (-7100, -700, 7000)}


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def measure(png, box=60):
    """The brightest pixel (0 - 255, its largest channel) and how many
    pixels stand out of the sky (a quarter of the way to it, at least 12
    levels) within `box` px of the middle; `white`: the brightest
    colourless light (its smallest channel: a strobe)."""
    from PIL import Image

    im = Image.open(io.BytesIO(png)).convert("RGB")
    w, h = im.size
    c = im.crop((w // 2 - box, h // 2 - box, w // 2 + box, h // 2 + box))
    data = list(c.getdata())
    v = sorted(max(p) for p in data)
    sky, peak = v[len(v) // 2], v[-1]
    over = sky + max(12, (peak - sky) / 4)
    return {"sky": sky, "peak": peak, "pixels": sum(1 for x in v if x >= over),
            "white": max(min(p) for p in data)}


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/web-air-lights")
    p.add_argument("--label", default="after")
    p.add_argument("--date-ms", type=int, default=1_784_150_000_000)
    p.add_argument("--no-checks", action="store_true")
    p.add_argument("--chromium", default=None)
    a = p.parse_args()
    a.chromium = a.chromium or web_browser.find()
    tw = load("test_web", "test-web.py")
    missing = tw.web_serve().missing_build(a.dir, ["ocw_web_webgl2_bg.wasm"])
    if missing:
        sys.exit(missing)
    import base64

    import web_ui_test

    os.makedirs(a.out, exist_ok=True)
    base = os.path.join(a.out, f"air-lights-{a.label}")
    httpd = tw.web_serve().server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    url = (f"http://127.0.0.1:{httpd.server_address[1]}/"
           "?bots=0&power=0&gpu=webgl2&quality=low")
    profile = tempfile.mkdtemp(prefix="ocw-chromium-")
    flags = tw.chromium_flags(profile, str(SIZE[0]), str(SIZE[1]), "webgl2", False)
    log = open(base + ".log", "w")
    proc, cdp = tw.start_browser(a.chromium, flags, log)
    lines, out = [], {"browser": web_browser.describe(a.chromium), "views": {}, "ok": False}
    try:
        targets = cdp.call("Target.getTargets", session=False)["targetInfos"]
        page = next(t for t in targets if t["type"] == "page")
        cdp.session = cdp.call("Target.attachToTarget",
                               {"targetId": page["targetId"], "flatten": True},
                               session=False)["sessionId"]
        for m in ("Runtime.enable", "Log.enable", "Page.enable"):
            cdp.call(m)
        cdp.call("Emulation.setDeviceMetricsOverride",
                 {"width": SIZE[0], "height": SIZE[1], "deviceScaleFactor": 2, "mobile": True})
        # The computer's date stands (the timers run): the session's start
        # gives the air traffic, so every build shows the same aircraft.
        cdp.call("Page.addScriptToEvaluateOnNewDocument",
                 {"source": f"Date.now = () => {a.date_ms};"})
        cdp.call("Page.navigate", {"url": url})
        ui = web_ui_test.UiTest(cdp, base, lines, a.out)
        end = time.time() + 120
        while time.time() < end and not any("ticks" in x and "local server running" in x
                                            for x in lines):
            ui.pump(0.3)
        for line in ("weather.transition instant", "weather clear wind=6 dir=300", "hud off",
                     "hud.profile off", "fps off"):
            ui.console(line)
            ui.pump(0.3)
        # Nothing over the sky: the Devices panel closed (the click also puts
        # the note about the muted sound away).
        ui.click("#ocw-devices header button")
        for when, clock, rider in VIEWS:
            for line in ("air.follow stop", "time pause", f"time {clock}", f"character {rider}"):
                ui.console(line)
                ui.pump(0.5)
            ui.pump(2.0)
            ui.console("air.follow pick airliner")
            ui.pump(1.0)
            for dist, (x, y, z) in EYES.items():
                if when == "noon" and dist != "500m":
                    continue
                # The key at 0 s replaces the last view's.
                ui.console(f"air.follow key 0 {x} {y} {z} 0 0 0")
                ui.pump(3.0)
                shots = []
                for _ in range(SHOTS):
                    png = base64.b64decode(cdp.call("Page.captureScreenshot",
                                                    {"format": "png"})["data"])
                    shots.append((measure(png), png))
                    ui.pump(0.13)
                light = [(m["white"], m["peak"], m["pixels"]) for m, _ in shots]
                best = max(range(len(shots)), key=lambda i: light[i])
                dark = min(range(len(shots)), key=lambda i: light[i])
                name = f"{when}-{dist}"
                for i, tail in ((best, ""), (dark, "-dark")):
                    with open(f"{base}-{name}{tail}.png", "wb") as f:
                        f.write(shots[i][1])
                out["views"][name] = {"flash": shots[best][0], "rest": shots[dark][0],
                                      "all": light}
        out["console"] = [str(x) for x in (ui.console_state().get("log") or [])][-40:]
        nights = [v for k, v in out["views"].items() if k.startswith("night")]
        out["ok"] = len(nights) == 3 and all(
            v["flash"]["pixels"] > v["rest"]["pixels"] or v["flash"]["peak"] > v["rest"]["peak"] + 20
            for v in nights)
    except Exception as e:  # noqa: BLE001 – reported in the summary
        out["error"] = repr(e)
    finally:
        try:
            cdp.send("Browser.close", session=False)
            proc.wait(timeout=10)
        except Exception:  # noqa: BLE001
            proc.kill()
        httpd.shutdown()
        shutil.rmtree(profile, ignore_errors=True)
    log.write("\n--- console ---\n" + "\n".join(lines) + "\n")
    log.close()
    with open(base + ".json", "w") as f:
        json.dump(out, f, indent=1, ensure_ascii=False)
    for k, v in out["views"].items():
        print(f"{k:12} flash {v['flash']}  rest {v['rest']}")
    print("ok" if out["ok"] else f"not ok {out.get('error', '')}")
    sys.exit(0 if out["ok"] or (a.no_checks and "error" not in out) else 1)


if __name__ == "__main__":
    main()
