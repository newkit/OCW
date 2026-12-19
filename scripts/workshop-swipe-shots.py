#!/usr/bin/env python3
"""Pictures of the dressing room's tile row on a phone (spec 14 Phase 4,
4G *A row that swipes*): the workshop app (`make workshop-web`) in
headless Chromium (muted, loopback only) as an upright phone with touch
(390 x 844 by default, WebGL 2 as on an iPhone), a made-up rider with a
varied look, the helmet picker opened – one picture as it opens, then a
finger swiped twice to the left across the tiles (CDP touch events) and a
second picture scrolled to the end. Before the change the same run shows
the old grid (the fourth tile spilling out of the panel).

    scripts/workshop-swipe-shots.py --label after --out test-output/workshop-swipe

Pictures (one per file) and `index.md` rows go to OUT/. Needs Playwright
(`make deps-webkit`) and the pinned Chromium (scripts/web_browser.py).
"""

import argparse
import datetime
import importlib.util
import json
import os
import subprocess
import sys
import threading

HERE = os.path.dirname(os.path.abspath(__file__))
VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
# Made-up riders (CLAUDE.md: vary the looks between runs).
LOOKS = {
    "iris": ("character --seeded 17", "kit.design --jersey #1565C0 --pattern chevrons"),
    "emil": ("character --seeded 42", "kit.design --jersey #AD1457 --pattern sash"),
}


def in_venv():
    try:
        import playwright  # noqa: F401
        return True
    except ImportError:
        return False


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web-workshop")
    p.add_argument("--out", default="test-output/workshop-swipe")
    p.add_argument("--label", default="after", help="before / after: part of the file names")
    p.add_argument("--size", default="390x844")
    p.add_argument("--look", default="iris", choices=sorted(LOOKS))
    p.add_argument("--slot", default="head helmet", help="the workshop.dress tab and slot")
    p.add_argument("--dpr", type=float, default=1.0,
                   help="device pixel ratio (1: no capped pixel ratio in headless Chromium, as on an iPhone's WebKit)")
    p.add_argument("--angle", default="swiftshader",
                   help="ANGLE backend: swiftshader (software, the same picture on every machine) or vulkan")
    p.add_argument("--python", default=None)
    a = p.parse_args()
    if not in_venv():
        py = a.python or os.path.join(VENV, "bin", "python")
        if not os.path.exists(py):
            print("workshop-swipe-shots: no Playwright here – run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    from playwright.sync_api import sync_playwright
    sys.path.insert(0, HERE)
    from web_browser import MUTE_FLAGS, mute_browser  # noqa: E402  (no sound: spec 11.4)

    ws = load("web_serve", "web-serve.py")
    missing = ws.missing_build(a.dir, ["ocw-gpu.js", "ocw_workshop_webgl2_bg.wasm"])
    if missing:
        sys.exit(missing)
    os.makedirs(a.out, exist_ok=True)
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    slot = a.slot.replace(" ", "-")
    base = os.path.join(a.out, f"swipe-{stamp}-{a.label}-{slot}")
    httpd = ws.server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    root = f"http://127.0.0.1:{httpd.server_address[1]}/"
    w, h = (int(v) for v in a.size.split("x"))
    rows, lines, errors = [], [], []
    web_browser = load("web_browser", "web_browser.py")
    args = ["--disable-features=WebGPU,WebGPUService", "--disable-blink-features=WebGPU",
            "--enable-features=Vulkan", f"--use-angle={a.angle}", "--enable-unsafe-swiftshader",
            "--ignore-gpu-blocklist",
            "--no-proxy-server", "--password-store=basic", "--use-fake-device-for-media-stream"]
    ok = False
    try:
        with sync_playwright() as pw:
            browser = mute_browser(pw.chromium.launch(executable_path=web_browser.find(), args=[*args, *MUTE_FLAGS]))
            ctx = browser.new_context(viewport={"width": w, "height": h}, device_scale_factor=a.dpr,
                                      is_mobile=True, has_touch=True)
            pg = ctx.new_page()
            pg.on("console", lambda m: lines.append(f"{m.type}: {m.text}"))
            pg.on("pageerror", lambda e: errors.append(str(e)))

            def state():
                try:
                    return json.loads(pg.evaluate("() => window.ocw && window.ocw.state ? window.ocw.state() : '{}'") or "{}")
                except Exception:  # noqa: BLE001  (navigating)
                    return {}

            def console(line, settle=800):
                pg.evaluate("(l) => window.ocw.console(l)", line)
                pg.wait_for_timeout(settle)

            def shot(what, caption):
                f = f"{base}-{what}.jpg"
                pg.screenshot(path=f, type="jpeg", quality=88, timeout=180000)
                rows.append((os.path.basename(f), caption))
                print("picture:", f, flush=True)

            # Straight into the dressing room (the page's `open=mirror`).
            pg.goto(f"{root}?gpu=webgl2&auth=off&open=mirror")
            for _ in range(240):
                if str(state().get("view") or "").startswith(("Dress", "Mirror")):
                    break
                pg.wait_for_timeout(500)
            character, kit = LOOKS[a.look]
            console(character, 1200)
            console(kit, 1200)
            console("menu close", 300)
            console(f"workshop.dress {a.slot}", 1500)
            # The camera's flight into the dressing room (software rendering
            # is slow: wait for the scene's own state), then the thumbnails.
            st = {}
            for _ in range(240):
                st = state()
                if str(st.get("view") or "").startswith("Dress") and (st.get("tabs") or {}).get("open"):
                    break
                pg.wait_for_timeout(500)
            print("scene:", st.get("view"), st.get("tabs"), flush=True)
            pg.wait_for_timeout(12000)
            name = a.slot.split()[-1]
            shot("open", f"{a.label}: the {name} picker as it opens, upright phone {w} x {h} (WebGL 2, touch)")
            # A finger across the tile row, twice: from the right edge to the
            # left (the row lies at about 72 % of the height).
            cdp = ctx.new_cdp_session(pg)
            y = round(h * 0.72)
            for _ in range(2):
                x0, x1, n = round(w * 0.85), round(w * 0.12), 14
                cdp.send("Input.dispatchTouchEvent", {"type": "touchStart", "touchPoints": [{"x": x0, "y": y}]})
                for k in range(1, n + 1):
                    pg.wait_for_timeout(16)
                    x = x0 + (x1 - x0) * k / n
                    cdp.send("Input.dispatchTouchEvent", {"type": "touchMove", "touchPoints": [{"x": x, "y": y}]})
                cdp.send("Input.dispatchTouchEvent", {"type": "touchEnd", "touchPoints": []})
                pg.wait_for_timeout(1500)
            pg.wait_for_timeout(1500)
            shot("swiped", f"{a.label}: the {name} picker after two swipes to the left (the row scrolled to its end)")
            ok = not errors
            browser.close()
    finally:
        httpd.shutdown()
    with open(base + ".log", "w") as f:
        f.write("\n".join(lines) + "\n\n--- page errors ---\n" + "\n".join(errors) + "\n")
    index = os.path.join(a.out, "index.md")
    new = not os.path.exists(index)
    with open(index, "a") as f:
        if new:
            f.write("# The dressing room's tile row on a phone (spec 14 Phase 4, 4G *A row that swipes*)\n\n"
                    "| Picture | What it shows |\n|---|---|\n")
        for pic, what in rows:
            f.write(f"| [{pic}]({pic}) | {what}; scripts/workshop-swipe-shots.py, {stamp} |\n")
    print("page errors:", errors[:5])
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
