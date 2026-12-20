#!/usr/bin/env python3
"""The browser ride's memory per other rider on a phone (spec 14 Phase 10,
10G *Other riders' memory*; 11.4.3 T4).

    scripts/test-web-riders-memory.py [--out test-output/riders-memory]
        [--dir target/web] [--browser webkit|chromium] [--steps 0,10,20,40,0,40,0]
        [--settle 25] [--check] [--shots] [--query EXTRA]

Why: the iPhone 15 of 2026-12-19 closed the page in a room of 43 riders
(40 bots), also at the crash guard's last step; alone it rides.

The page rides the Hills route with the in-page server (`bots=0`) as an
iPhone 15 (390 x 844 CSS px at 3, touch, Safari's user agent, the WebGL 2
build and Low as the preview's start page gives a phone, WebKit by default;
`--browser chromium` the same in Chromium). For each step the field is set
with the console's `event group --bots N` (the riders join and leave as in
a room) and, after `--settle` s, the page's memory is read
(`window.ocw.heap()`): the live wasm heap, the wasm memory (never shrinks),
the GPU memory the renderer allocated (meshes, buffers, textures) and the
main world's entities, meshes, images, materials and avatars (full / all).
Prints the table and MB per rider against the first step.

`--check` (`make test-web-riders-memory`) exits 1 unless, with 40 riders,
the live heap grows by at most RIDER_HEAP_MB per rider and the GPU memory by
at most RIDER_GPU_MB per rider over the empty ride, the full avatars stay
within the phone's budget, and after they all left the live heap, the GPU
memory and the entities come back to within LEFT_* of the empty ride, and a
second round of 40 joining and leaving keeps at most AGAIN_HEAP_MB more
(what stays is kept capacity, not a leak; the in-page server's state of the
riders and the event counts here, on a phone in a room it is the server's).

  OUT/riders-memory-<time>-<browser>.json   the samples and the verdict
  OUT/riders-memory-<time>-<browser>-N.jpg  the ride with N riders (--shots)

Needs `make web` (the WebGL 2 build) and Playwright (`make deps-webkit`;
WebKit starts on Debian: marge).
"""
import argparse
import datetime
import importlib.util
import json
import os
import subprocess
import sys
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
MB = 1 << 20
# The budget at 40 riders (MB = 2^20 bytes), per rider over the empty ride.
RIDER_HEAP_MB = 0.6
RIDER_GPU_MB = 0.5
# The full avatars on a phone at most (ocw_render::riders::RiderBudget::LOW
# with its rank margin of 3).
FULL_MAX = 9
# After the riders left: back to within this much of the empty ride.
LEFT_HEAP_MB = 15.0
AGAIN_HEAP_MB = 3.0
LEFT_GPU_MB = 4.0
LEFT_ENTITIES = 50
UA = ("Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15 "
      "(KHTML, like Gecko) Version/26.0 Mobile/15E148 Safari/604.1")
SAMPLE_JS = """() => {
  const o = window.ocw || {};
  let h = null, g = null;
  try { h = JSON.parse(o.heap()); } catch (e) { h = {error: String(e)}; }
  try { g = JSON.parse(o.gpuAllocated()); } catch (e) { g = null; }
  return JSON.stringify({heap: h, gpu: g, frames: window.ocwFrames || 0});
}"""


def flat(m):
    """The numbers of one sample."""
    h = m.get("heap") or {}
    g = m.get("gpu") if isinstance(m.get("gpu"), dict) else {}
    e = h.get("ecs") or {}
    return {
        "live": h.get("live") or 0,
        "wasm": h.get("wasm") or 0,
        "gpu": g.get("total") or ((h.get("gpu_buffers") or 0) + (h.get("gpu_textures") or 0)),
        "gpu_meshes": h.get("gpu_meshes") or 0,
        "cpu_meshes": h.get("cpu_meshes") or 0,
        "entities": e.get("entities") or 0,
        "meshes": e.get("meshes") or 0,
        "images": e.get("images") or 0,
        "materials": (e.get("materials") or 0) + (e.get("gear_materials") or 0),
        "avatars": e.get("avatars") or 0,
        "full": e.get("avatars_full") or 0,
    }


def verdict(rows):
    """(ok, lines): the budget against the samples [(riders, numbers)]."""
    base = next((n for r, n in rows if r == 0), None)
    top = max((p for p in rows if p[0] > 0), key=lambda p: p[0], default=None)
    after = [n for r, n in rows[1:] if r == 0]
    problems, text = [], []
    if not base or not top:
        return False, ["no empty ride or no riders sampled"]
    riders, n = top
    heap_per = (n["live"] - base["live"]) / riders / MB
    gpu_per = (n["gpu"] - base["gpu"]) / riders / MB
    text.append(f"{riders} riders: heap +{heap_per:.2f} MB per rider (<= {RIDER_HEAP_MB}), "
                f"GPU +{gpu_per:.2f} MB per rider (<= {RIDER_GPU_MB}), full avatars {n['full']} (<= {FULL_MAX})")
    if heap_per > RIDER_HEAP_MB:
        problems.append("heap per rider")
    if gpu_per > RIDER_GPU_MB:
        problems.append("GPU per rider")
    if n["full"] > FULL_MAX:
        problems.append("full avatars")
    if n["avatars"] < riders // 2:
        problems.append(f"only {n['avatars']} avatars built for {riders} riders")
    if after:
        a = after[-1]
        dh, dg, de = (a["live"] - base["live"]) / MB, (a["gpu"] - base["gpu"]) / MB, a["entities"] - base["entities"]
        text.append(f"after they left: heap {dh:+.1f} MB (<= {LEFT_HEAP_MB}), GPU {dg:+.1f} MB (<= {LEFT_GPU_MB}), "
                    f"entities {de:+d} (<= {LEFT_ENTITIES})")
        if dh > LEFT_HEAP_MB:
            problems.append("heap kept after leaving")
        if dg > LEFT_GPU_MB:
            problems.append("GPU kept after leaving")
        if de > LEFT_ENTITIES:
            problems.append("entities kept after leaving")
    if len(after) >= 2:
        again = (after[-1]["live"] - after[0]["live"]) / MB
        text.append(f"a second round of riders: heap {again:+.1f} MB (<= {AGAIN_HEAP_MB})")
        if again > AGAIN_HEAP_MB:
            problems.append("heap grows with every round")
    if problems:
        text.append("FAILED: " + ", ".join(problems))
    return not problems, text


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", default="test-output/riders-memory")
    ap.add_argument("--dir", default="target/web")
    ap.add_argument("--browser", default="webkit", choices=["webkit", "chromium"])
    ap.add_argument("--steps", default="0,10,20,40,0,40,0")
    ap.add_argument("--settle", type=float, default=25)
    ap.add_argument("--query", default="")
    ap.add_argument("--shots", action="store_true")
    ap.add_argument("--shot-cmds", default="time 13:30;camera.orbit 155 18 14",
                    help="console commands before the pictures (;-separated): daylight, the camera in front looking back at the group")
    ap.add_argument("--check", action="store_true")
    a = ap.parse_args()
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        py = os.path.join(VENV, "bin", "python")
        if os.environ.get("OCW_RIDERS_MEM_REEXEC") or not os.path.exists(py):
            sys.exit("test-web-riders-memory: Playwright cannot be imported (make deps-webkit makes its venv)")
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]],
                                 env=dict(os.environ, OCW_RIDERS_MEM_REEXEC="1")))
    sys.path.insert(0, HERE)
    from web_browser import MUTE_FLAGS, mute_browser  # noqa: E402  (no sound: spec 11.4)
    spec = importlib.util.spec_from_file_location("web_serve", os.path.join(HERE, "web-serve.py"))
    ws = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(ws)
    directory = a.dir if os.path.isabs(a.dir) else os.path.join(ROOT, a.dir)
    missing = ws.missing_build(directory, ["ocw-gpu.js", "ocw_web_webgl2_bg.wasm"])
    if missing:
        sys.exit(missing)
    os.makedirs(a.out, exist_ok=True)
    h = ws.server(directory, stats={})
    threading.Thread(target=h.serve_forever, daemon=True).start()
    root = f"http://127.0.0.1:{h.server_address[1]}/"
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    steps = [int(s) for s in a.steps.split(",")]
    rows, raw, lines, shots = [], [], [], []
    t0 = time.time()
    with sync_playwright() as pw:
        if a.browser == "webkit":
            browser = mute_browser(pw.webkit.launch())
        else:
            import shutil
            exe = shutil.which("chromium") or shutil.which("chromium-browser")
            browser = mute_browser(pw.chromium.launch(args=list(MUTE_FLAGS), executable_path=exe))
        ctx = browser.new_context(viewport={"width": 390, "height": 844}, screen={"width": 390, "height": 844},
                                  device_scale_factor=3, is_mobile=a.browser == "chromium" or None,
                                  has_touch=True, user_agent=UA)
        pg = ctx.new_page()
        pg.on("console", lambda m: lines.append(f"{time.time() - t0:7.2f} {m.type}: {m.text[:400]}"))
        pg.on("pageerror", lambda e: lines.append(f"PAGEERROR {e}"))
        crashed = []
        pg.on("crash", lambda: crashed.append(time.time() - t0))
        q = "route=hills&bots=0&touch=on&name=Ines%20Climber&gpu=webgl2&quality=low"
        pg.goto(root + "?" + q + (("&" + a.query) if a.query else ""))
        pg.wait_for_function("() => window.ocw && document.getElementById('ocw-status').hidden"
                             " && window.ocwFrames > 20", timeout=240000)
        for i, n in enumerate(steps):
            if i > 0 or n > 0:
                pg.evaluate("(c) => window.ocw.console(c)", f"event group --bots {n}")
            pg.wait_for_timeout(int(a.settle * 1000))
            m = json.loads(pg.evaluate(SAMPLE_JS))
            raw.append({"riders": n, "t": round(time.time() - t0, 1), **m})
            f = flat(m)
            rows.append((n, f))
            print(f"{n:3d} riders: live {f['live'] / MB:7.1f} MB  wasm {f['wasm'] / MB:7.1f} MB  "
                  f"GPU {f['gpu'] / MB:6.1f} MB  cpu meshes {f['cpu_meshes'] / MB:5.1f} MB  "
                  f"entities {f['entities']:6d}  meshes {f['meshes']:5d}  images {f['images']:4d}  "
                  f"materials {f['materials']:5d}  avatars {f['avatars']:3d} (full {f['full']})", flush=True)
            if a.shots and n > 0:
                for c in filter(None, (c.strip() for c in a.shot_cmds.split(";"))):
                    pg.evaluate("(c) => window.ocw.console(c)", c)
                pg.wait_for_timeout(1500)
                name = f"riders-memory-{stamp}-{a.browser}-{i}-{n}.jpg"
                pg.screenshot(path=os.path.join(a.out, name), type="jpeg", quality=88)
                shots.append((name, n))
        ctx.close()
        browser.close()
    h.shutdown()
    base = rows[0][1]
    for n, f in rows[1:]:
        if n:
            print(f"  {n} riders: heap {(f['live'] - base['live']) / n / MB:+.3f} MB per rider, "
                  f"wasm {(f['wasm'] - base['wasm']) / n / MB:+.3f}, GPU {(f['gpu'] - base['gpu']) / n / MB:+.3f}, "
                  f"entities {(f['entities'] - base['entities']) / n:+.1f}")
    ok, text = verdict(rows)
    if crashed:
        ok, text = False, text + [f"the page crashed at {crashed[0]:.0f} s"]
    for t in text:
        print(t)
    with open(os.path.join(a.out, f"riders-memory-{stamp}-{a.browser}.json"), "w") as f:
        json.dump({"rows": [{"riders": r, **n} for r, n in rows], "verdict": text, "ok": ok,
                   "samples": raw, "log": lines[-300:]}, f, indent=1)
    with open(os.path.join(a.out, "index.md"), "a") as f:
        for name, n in shots:
            f.write(f"| {name} | The ride on the Hills route with {n} other riders (in-page bots, varied looks), "
                    f"{a.browser} as an iPhone 15 (390 x 844 at 3, WebGL 2, Low): {'; '.join(text)} |\n")
    print(f"riders memory: {'ok' if ok else 'FAILED'}")
    if a.check:
        sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
