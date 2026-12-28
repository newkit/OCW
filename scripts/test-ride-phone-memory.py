#!/usr/bin/env python3
"""The full ride app's memory on a phone (spec 14 Phase 10, 10G *Phone memory
budget*, decision 2026-12-19, D3 (a); 11.4).

    scripts/test-ride-phone-memory.py [--out test-output/ride-memory] [--dir target/web]
        [--seconds 25] [--every 5] [--check] [--region NAME ... [--materials on,off]]
        [--browser webkit|chromium]

Headless WebKit as an iPhone (430 x 932 CSS px at 3, touch, a Firefox-iOS
user agent, the WebGL 2 build) rides the Hills route with one bot, sampling
the wasm memory and the GPU memory the renderer allocated
(`window.ocw.wasmMemory()`, `window.ocw.gpuAllocated()`: textures, buffers,
the peak). `--check` (`make test-ride-phone-memory`) exits 1 unless the peak
stays within the budget: wasm <= 240 MB, GPU <= 80 MB (MB = 2^20 bytes). The
workshop app's budget (150 / 60 MB) is checked by diag-workshop-memory.py.
`--region` rides a place of that region on the published earth instead
(scripts/earth_place.py, at 400 W, `--seconds`; a map that did not load fails), once per
`--materials` value, within the same budget from the first sample to the
last (`make test-ride-phone-regions`: a minute each, `-long`: ten; 10G
*Where a phone's memory goes*). With `--materials on` (`make
test-ride-phone-textures`; needs the texture set in the page, `make
materials-web`) `--check` also asks for the material library (4.6 *The
browser's texture set*): its textures drawn at the end of the ride, at most
TEXTURES_MAX_MB of them. `--browser chromium` rides in headless Chromium
with the same page, screen and user agent where WebKit does not start: the
wasm memory is the same program's, the pictures are Chromium's.
Pictures (one per file) and samples.json go to --out with index.md lines.

Needs Playwright's WebKit (`make deps-webkit`; a Debian machine: marge, Fedora's
WebKit does not start); started once from the venv's Python when needed.
"""
import argparse
import datetime
import importlib.util
import json
import os
import re
import subprocess
import sys
import threading
import time
import urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
MB = 1 << 20
GPU_MAX_MB = 80
WASM_MAX_MB = 240
# The library's textures on a phone (the rest of the free room is weights).
TEXTURES_MAX_MB = 6
UA = ("Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15 "
      "(KHTML, like Gecko) FxiOS/145.0 Mobile/15E148 Safari/605.1.15")
SAMPLE_JS = """() => {
  const o = window.ocw || {};
  const j = (f) => { try { return f ? JSON.parse(f()) : null; } catch (e) { return String(e); } };
  const h = j(o.heap) || {};
  return JSON.stringify({materials: h.materials || null, guard: h.guard || null, tiles: h.tiles_meshed, live: h.live,
    kinds: h.gpu_kinds || null, textures: h.gpu_textures, net: j(o.netStats), wasm: o.wasmMemory ? o.wasmMemory() : null, gpu: j(o.gpuAllocated), gpu_largest: j(o.gpuTextures), frames: window.ocwFrames || 0});
}"""


def verdict(samples, wasm_max=WASM_MAX_MB, gpu_max=GPU_MAX_MB):
    """(ok, text): the peaks of the samples against the budget."""
    wasm = max((s.get("wasm") or 0) for s in samples) if samples else 0
    gpu = 0
    for s in samples:
        g = s.get("gpu") if isinstance(s.get("gpu"), dict) else {}
        gpu = max(gpu, g.get("peak") or 0, g.get("total") or 0)
    problems = []
    if not wasm or not gpu:
        problems.append("no memory numbers (window.ocw.wasmMemory / gpuAllocated missing?)")
    if gpu > gpu_max * MB:
        problems.append(f"GPU peak {gpu / MB:.1f} MB > {gpu_max} MB")
    if wasm > wasm_max * MB:
        problems.append(f"wasm {wasm / MB:.1f} MB > {wasm_max} MB")
    text = f"GPU peak {gpu / MB:.1f} MB (<= {GPU_MAX_MB}), wasm {wasm / MB:.1f} MB (<= {WASM_MAX_MB})"
    return not problems, text + ("" if not problems else " - " + "; ".join(problems))


# Where the regions' free rides start: roads the pictures show too.
REGION_START = {"liechtenstein": "-2430,2220", "blackforest": "9922,-5069", "tenerife": None,
                # A start in a dense village: the fullest start of the three maps.
                "blackforest-village": "2001,45648"}
# Rides that still pass the budget, with what they may take at most (wasm, GPU
# in MB): --check says so and fails when they get worse. Two dense town tiles
# are there at once, 26 MB of roads and 27 MB of houses (spec 10G *Where a
# phone's memory goes*, what is left).
KNOWN_OVER = {"blackforest-village": (270, 106)}
REGION_ROUTE = {"tenerife": "Las Cañadas (TF-21)"}


def region_query(name, materials):
    """The page options of a phone's ride on a streamed region."""
    sys.path.insert(0, HERE)
    import earth_place
    world = earth_place.world(name.split("-")[0], REGION_START[name], REGION_ROUTE.get(name))
    with open(os.path.join(ROOT, "crates/ocw-worldstore/keys/preview-roots.json")) as f:
        root = re.search(r'"public_key"\s*:\s*"([0-9a-fA-F]{64})"', f.read()).group(1)
    q = {"world": world, "trust-root": root, "gpu": "webgl2", "quality": "low", "bots": 1, "power": 400,
         "touch": "on", "name": "Ines Climber", "materials": materials}
    q.update({"free": 1, "near": REGION_START[name]} if REGION_START[name] else {"route": REGION_ROUTE[name]})
    return urllib.parse.urlencode(q)


def map_verdict(samples, waited=None):
    """(ok, text): the region's map was there. Without it the page shows a
    message or rides without ground, and its memory says nothing."""
    if waited:
        return False, f"the ride never showed ({waited})"
    tiles = max((s.get("tiles") or 0 for s in samples), default=0)
    return (True, f"{tiles} tiles") if tiles else (False, "the map was not loaded (no tile drawn)")


def textures_verdict(samples):
    """(ok, text): the textures are drawn at the end of the ride and the
    memory guard let the ride be."""
    end = next((s for s in reversed(samples) if s.get("materials") or s.get("guard")), {})
    m, g = end.get("materials") or {}, end.get("guard") or {}
    problems = []
    if m.get("stopped"):
        problems.append(f"the textures went: {m['stopped']}")
    if len(m.get("packs") or []) < 4:
        problems.append(f"only {m.get('packs')} drawn")
    if (m.get("bytes") or 0) > TEXTURES_MAX_MB * MB:
        problems.append(f"more than {TEXTURES_MAX_MB} MB of textures")
    over = [s for s in samples if ((s.get("materials") or {}).get("bytes") or 0) and
            ((s.get("gpu") or {}).get("total") or 0) > GPU_MAX_MB * MB]
    if over:
        problems.append(f"{len(over)} samples over {GPU_MAX_MB} MB of graphics memory with textures drawn")
    text = (f"textures {m.get('family')} {(m.get('bytes') or 0) / MB:.1f} MB, guard at "
            f"{(g.get('used') or 0) / MB:.0f} of {(g.get('budget') or 0) / MB:.0f} MB")
    return not problems, text + ("" if not problems else " - " + "; ".join(problems))


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", default="test-output/ride-memory")
    ap.add_argument("--dir", default="target/web")
    ap.add_argument("--seconds", type=float, default=25)
    ap.add_argument("--every", type=float, default=5, help="seconds between two samples")
    ap.add_argument("--browser", default="webkit", choices=["webkit", "chromium"])
    ap.add_argument("--check", action="store_true")
    ap.add_argument("--region", action="append", choices=sorted(REGION_START))
    ap.add_argument("--materials", default="on", help="page option values, one ride each")
    a = ap.parse_args()
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        py = os.path.join(VENV, "bin", "python")
        if os.environ.get("OCW_RIDE_MEM_REEXEC") or not os.path.exists(py):
            sys.exit("test-ride-phone-memory: Playwright cannot be imported (make deps-webkit makes its venv)")
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]], env=dict(os.environ, OCW_RIDE_MEM_REEXEC="1")))
    sys.path.insert(0, HERE)
    from web_browser import mute_browser  # noqa: E402  (no sound: spec 11.4)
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
    rides = [("", "route=hills&bots=1&touch=on&name=Ines%20Climber")]
    if a.region:
        rides = [(f"{r}-{m}", region_query(r, m)) for r in a.region for m in a.materials.split(",")]
    good = True
    for label, query in rides:
        good &= ride(sync_playwright, mute_browser, root, label, query, a)
    h.shutdown()
    if a.check:
        sys.exit(0 if good else 1)


def launch(pw, name, mute_browser):
    if name == "webkit":
        return mute_browser(pw.webkit.launch())
    import web_browser
    return mute_browser(pw.chromium.launch(
        executable_path=web_browser.find(), env=web_browser.browser_env(),
        args=[*web_browser.MUTE_FLAGS, "--ignore-gpu-blocklist", "--no-proxy-server", "--password-store=basic",
              "--use-fake-device-for-media-stream", "--use-angle=vulkan", "--enable-features=Vulkan"]))


def ride(sync_playwright, mute_browser, root, label, query, a):
    """One ride: samples, the picture, the verdict (True: within budget)."""
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S") + (f"-{label}" if label else "")
    samples, lines, waited = [], [], None
    t0 = time.time()
    with sync_playwright() as pw:
        browser = launch(pw, a.browser, mute_browser)
        ctx = browser.new_context(viewport={"width": 430, "height": 932}, screen={"width": 430, "height": 932},
                                  device_scale_factor=3, is_mobile=True, has_touch=True, user_agent=UA)
        pg = ctx.new_page()
        pg.on("console", lambda m: lines.append(f"{time.time() - t0:7.2f} {m.type}: {m.text[:400]}"))
        pg.on("pageerror", lambda e: lines.append(f"PAGEERROR {e}"))

        def sample(step):
            try:
                m = json.loads(pg.evaluate(SAMPLE_JS))
            except Exception as e:  # noqa: BLE001
                m = {"error": repr(e)}
            m["step"] = step
            samples.append(m)
            g = m.get("gpu") if isinstance(m.get("gpu"), dict) else {}
            print(f"{step}: wasm {(m.get('wasm') or 0) / MB:.1f} MB gpu {g.get('total', 0) / MB:.1f} MB "
                  f"(peak {g.get('peak', 0) / MB:.1f}) frames {m.get('frames')} tiles {m.get('tiles')} "
                  f"textures {((m.get('materials') or {}).get('bytes') or 0) / MB:.1f} MB guard "
                  f"{((m.get('guard') or {}).get('used') or 0) / MB:.0f} MB stage {(m.get('guard') or {}).get('stage')} "
                  f"at {(m.get('net') or {}).get('distance_m')} m", flush=True)

        pg.goto(root + "?" + query)
        try:
            pg.wait_for_function("() => window.ocwGpu && document.getElementById('ocw-status').hidden"
                                 " && window.ocwFrames > 20", timeout=180000)
        except Exception as e:  # noqa: BLE001
            lines.append(f"wait: {e}")
            waited = " ".join((pg.text_content("#ocw-status") or "no status").split())[:200]
        sample("ride shows")
        end = time.time() + (0 if waited else a.seconds)
        while time.time() < end:
            pg.wait_for_timeout(a.every * 1000)
            sample(f"ride +{round(a.seconds - (end - time.time()))} s")
        name = f"ride-memory-{stamp}-iphone.jpg"
        pg.screenshot(path=os.path.join(a.out, name), type="jpeg", quality=88)
        ctx.close()
        browser.close()
    ok, text = verdict(samples)
    region = (label or "").rsplit("-", 1)[0]
    if not ok and region in KNOWN_OVER:
        ok = verdict(samples, *KNOWN_OVER[region])[0]
        text += "; OVER THE BUDGET, known (at most %d / %d MB until the roads are made near the rider only)" % KNOWN_OVER[region]
    if label and not label.endswith("-off"):
        there, more = textures_verdict(samples)
        text = f"{text}; {more}"
        ok = ok and there
    if label or waited:
        there, more = map_verdict(samples, waited)
        text = f"{text}; {more}"
        ok = ok and there
    if label:
        text = f"{label}: {text}"
    with open(os.path.join(a.out, f"ride-memory-{stamp}-samples.json"), "w") as f:
        json.dump({"samples": samples, "verdict": text, "ok": ok, "log": lines[-200:]}, f, indent=1)
    with open(os.path.join(a.out, "index.md"), "a") as f:
        f.write(f"| {name} | The full ride app on {label or 'the Hills route'}, {'WebKit' if a.browser == 'webkit' else 'Chromium'} as an iPhone (430 x 932 at 3, WebGL 2): {text} |\n")
    print(f"phone budget: {'ok' if ok else 'FAILED'} - {text}")
    return ok


if __name__ == "__main__":
    main()
