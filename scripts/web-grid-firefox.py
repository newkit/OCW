#!/usr/bin/env python3
"""A solo free ride on a grid version in Playwright's Firefox (WebGL 2:
Firefox has no WebGPU here), as `scripts/web-lean-grid.py --grid` does in
Chromium (spec 14 Phase 10, 10G *Draws by kind*; the stutter report of
2026-12-16 came from Firefox on Linux):

    scripts/web-grid-firefox.py --dir target/web-preview --grid GRID_DIR \\
        --label before [--ride 150] [--size 2007x1118] [--query vrprofile=sweep]

Serves the page with the grid under worlds/grid/VERSION/, opens
`?world=/worlds/grid/VERSION/root.json#32N&free=1&gpu=webgl2&…`, rides
--ride seconds after the ride started and writes OUT/LABEL-console.log,
OUT/LABEL.json (the frame recorder's summary, the last draws and mesh
lines, the speed lines) and OUT/LABEL-riding-10s.jpg / LABEL-end.jpg.
Muted (spec 11.4). Needs the Playwright venv with its Firefox
(`make deps-webkit` installs the venv; `playwright install firefox`).
"""
import argparse
import datetime
import importlib.util
import json
import os
import re
import shutil
import sys
import tempfile
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
RIDING = re.compile(r"world load: scene rebuilt: riding|world ready:", re.I)
SPEED = re.compile(r"distance_m=([0-9.]+) speed_kmh=([0-9.]+)")


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web-preview")
    p.add_argument("--grid", required=True)
    p.add_argument("--zone", default="32N")
    p.add_argument("--query", default="")
    p.add_argument("--label", default="firefox")
    p.add_argument("--out", default=None)
    p.add_argument("--ride", type=float, default=150.0)
    p.add_argument("--seconds", type=float, default=500.0)
    p.add_argument("--size", default="2007x1118")
    a = p.parse_args()
    if sys.prefix != VENV and os.path.exists(os.path.join(VENV, "bin", "python")):
        os.execv(os.path.join(VENV, "bin", "python"), [os.path.join(VENV, "bin", "python")] + sys.argv)
    from playwright.sync_api import sync_playwright
    sys.path.insert(0, HERE)
    from web_browser import mute_browser
    serve = load("web_serve", "web-serve.py")
    out = a.out or os.path.join("test-output", datetime.date.today().isoformat(), "web-webgl2-stutter")
    os.makedirs(out, exist_ok=True)
    site = tempfile.mkdtemp(prefix="ocw-ff-site-")
    site_dir = os.path.join(site, "web")
    shutil.copytree(a.dir, site_dir, symlinks=True, ignore=shutil.ignore_patterns("worlds"))
    grid = os.path.abspath(a.grid)
    version = json.load(open(os.path.join(grid, "root.json")))["signed"]["version"]
    os.makedirs(os.path.join(site_dir, "worlds", "grid"))
    os.symlink(grid, os.path.join(site_dir, "worlds", "grid", version))
    httpd = serve.server(site_dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    q = f"world=/worlds/grid/{version}/root.json%23{a.zone}&free=1&gpu=webgl2&reports=1&name=Ada%20Rider"
    if a.query:
        q += "&" + a.query
    url = f"http://127.0.0.1:{httpd.server_address[1]}/?{q}"
    w, h = (int(x) for x in a.size.split("x"))
    lines = []
    times = {}
    shots = []
    summaries = []
    t0 = time.time()

    def on_console(msg):
        now = time.time() - t0
        text = msg.text
        lines.append((round(now, 2), text))
        if "riding" not in times and RIDING.search(text):
            times["riding"] = now

    with sync_playwright() as pw:
        browser = mute_browser(pw.firefox.launch(headless=True, firefox_user_prefs={
            "media.volume_scale": "0.0", "webgl.force-enabled": True,
            "layout.frame_rate": -1}))
        page = browser.new_page(viewport={"width": w, "height": h})
        page.on("console", on_console)
        page.goto(url)
        last = 0.0
        while True:
            page.wait_for_timeout(500)
            now = time.time() - t0
            if "riding" in times and "shot10" not in times and now - times["riding"] >= 10:
                times["shot10"] = now
                f = os.path.join(out, f"{a.label}-riding-10s.jpg")
                page.screenshot(path=f, type="jpeg", quality=85)
                shots.append(f)
            if "riding" in times and now - last >= 10:
                last = now
                got = page.evaluate("window.ocw && window.ocw.frames ? window.ocw.frames() : ''") or ""
                try:
                    s = json.loads(got).get("summary") or {}
                    if s.get("frames"):
                        summaries.append(s)
                except ValueError:
                    pass
            if "riding" in times and now - times["riding"] >= a.ride:
                break
            if now >= a.seconds:
                break
        f = os.path.join(out, f"{a.label}-end.jpg")
        page.screenshot(path=f, type="jpeg", quality=85)
        shots.append(f)
        gl = page.evaluate("""(() => { const c = document.createElement('canvas').getContext('webgl2');
            if (!c) return 'no webgl2'; const e = c.getExtension('WEBGL_debug_renderer_info');
            return e ? c.getParameter(e.UNMASKED_RENDERER_WEBGL) : c.getParameter(c.RENDERER); })()""")
        browser.close()
    httpd.shutdown()
    with open(os.path.join(out, f"{a.label}-console.log"), "w") as f:
        for t, text in lines:
            f.write(f"{t:8.2f} {text}\n")
    fps = summaries[-1] if summaries else {}
    summary = {
        "label": a.label,
        "renderer": gl,
        "riding_s": round(times["riding"], 1) if "riding" in times else None,
        "fps": {k: fps.get(k) for k in ("mean_fps", "low1_fps", "p50_ms", "p95_ms", "p99_ms", "max_ms",
                                         "hitches_per_min")},
        "last_draws": next((t[t.index("draws:"):] for _, t in reversed(lines) if "draws:" in t), None),
        "last_meshes": next((t[t.index("gpu meshes by kind"):] for _, t in reversed(lines)
                             if "gpu meshes by kind" in t), None),
        "speeds": [(t, m.group(1), m.group(2)) for t, text in lines for m in [SPEED.search(text)] if m][-60:],
        "shots": shots,
    }
    with open(os.path.join(out, f"{a.label}.json"), "w") as f:
        json.dump(summary, f, indent=1)
    print(json.dumps(summary))


if __name__ == "__main__":
    main()
