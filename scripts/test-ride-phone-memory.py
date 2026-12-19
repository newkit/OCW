#!/usr/bin/env python3
"""The full ride app's memory on a phone (spec 14 Phase 10, 10G *Phone memory
budget*, decision 2026-12-19, D3 (a); 11.4).

    scripts/test-ride-phone-memory.py [--out test-output/ride-memory] [--dir target/web]
        [--seconds 25] [--check]

Headless WebKit as an iPhone (430 x 932 CSS px at 3, touch, a Firefox-iOS
user agent, the WebGL 2 build) rides the Hills route with one bot, sampling
the wasm memory and the GPU memory the renderer allocated
(`window.ocw.wasmMemory()`, `window.ocw.gpuAllocated()`: textures, buffers,
the peak). `--check` (`make test-ride-phone-memory`) exits 1 unless the peak
stays within the budget: wasm <= 240 MB, GPU <= 80 MB (MB = 2^20 bytes). The
workshop app's budget (150 / 60 MB) is checked by diag-workshop-memory.py.
Pictures (one per file) and samples.json go to --out with index.md lines.

Needs Playwright's WebKit (`make deps-webkit`; a Debian machine: marge, Fedora's
WebKit does not start); started once from the venv's Python when needed.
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
GPU_MAX_MB = 80
WASM_MAX_MB = 240
UA = ("Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15 "
      "(KHTML, like Gecko) FxiOS/145.0 Mobile/15E148 Safari/605.1.15")
SAMPLE_JS = """() => {
  const o = window.ocw || {};
  const j = (f) => { try { return f ? JSON.parse(f()) : null; } catch (e) { return String(e); } };
  return JSON.stringify({wasm: o.wasmMemory ? o.wasmMemory() : null, gpu: j(o.gpuAllocated), frames: window.ocwFrames || 0});
}"""


def verdict(samples):
    """(ok, text): the peaks of the samples against the budget."""
    wasm = max((s.get("wasm") or 0) for s in samples) if samples else 0
    gpu = 0
    for s in samples:
        g = s.get("gpu") if isinstance(s.get("gpu"), dict) else {}
        gpu = max(gpu, g.get("peak") or 0, g.get("total") or 0)
    problems = []
    if not wasm or not gpu:
        problems.append("no memory numbers (window.ocw.wasmMemory / gpuAllocated missing?)")
    if gpu > GPU_MAX_MB * MB:
        problems.append(f"GPU peak {gpu / MB:.1f} MB > {GPU_MAX_MB} MB")
    if wasm > WASM_MAX_MB * MB:
        problems.append(f"wasm {wasm / MB:.1f} MB > {WASM_MAX_MB} MB")
    text = f"GPU peak {gpu / MB:.1f} MB (<= {GPU_MAX_MB}), wasm {wasm / MB:.1f} MB (<= {WASM_MAX_MB})"
    return not problems, text + ("" if not problems else " - " + "; ".join(problems))


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", default="test-output/ride-memory")
    ap.add_argument("--dir", default="target/web")
    ap.add_argument("--seconds", type=float, default=25)
    ap.add_argument("--check", action="store_true")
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
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    samples, lines = [], []
    t0 = time.time()
    with sync_playwright() as pw:
        browser = mute_browser(pw.webkit.launch())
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
                  f"(peak {g.get('peak', 0) / MB:.1f}) frames {m.get('frames')}", flush=True)

        pg.goto(root + "?route=hills&bots=1&touch=on&name=Ines%20Climber")
        try:
            pg.wait_for_function("() => window.ocwGpu && document.getElementById('ocw-status').hidden"
                                 " && window.ocwFrames > 20", timeout=180000)
        except Exception as e:  # noqa: BLE001
            lines.append(f"wait: {e}")
        sample("ride shows")
        end = time.time() + a.seconds
        while time.time() < end:
            pg.wait_for_timeout(5000)
            sample(f"ride +{round(a.seconds - (end - time.time()))} s")
        name = f"ride-memory-{stamp}-iphone.jpg"
        pg.screenshot(path=os.path.join(a.out, name), type="jpeg", quality=88)
        ctx.close()
        browser.close()
    h.shutdown()
    ok, text = verdict(samples)
    with open(os.path.join(a.out, f"ride-memory-{stamp}-samples.json"), "w") as f:
        json.dump({"samples": samples, "verdict": text, "ok": ok, "log": lines[-200:]}, f, indent=1)
    with open(os.path.join(a.out, "index.md"), "a") as f:
        f.write(f"| {name} | The full ride app on the Hills route, WebKit as an iPhone (430 x 932 at 3, WebGL 2): {text} |\n")
    print(f"phone budget: {'ok' if ok else 'FAILED'} - {text}")
    if a.check:
        sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
