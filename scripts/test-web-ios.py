#!/usr/bin/env python3
"""A long ride on an emulated iPhone in WebKit (spec 14 Phase 10 B2, B7; 11.4).

    scripts/test-web-ios.py [--out test-output/web-ios] [--dir target/web]
        [--world ID --route NAME | --route hills] [--minutes 5]
        [--landscape] [--background-every 60] [--lose-context-at 90]
        [--budget-mb MB] [--query EXTRA] [--label NAME]

Why: the user's report of 2026-11-22 ("keeps restarting on my iOS"). iOS
Safari reloads a page whose WebContent process was killed – for its memory
(roughly 1 – 1.5 GB on an iPhone, less on older ones, the WebGL memory
counted too) or a crash – and our page itself reloads on a WebGPU failure
(ocw-gpu.js). This test rides the way a phone does and watches both:

  - Playwright's WebKit with the iPhone 15 device (393 × 659, pixel ratio
    3, touch, Safari's user agent; `--landscape` turned), Safari 26's
    `navigator.gpu` given (the page must take WebGL 2), no element full
    screen, as on the iPhone; the ride link the preview's start page makes
    on a phone (`gpu=webgl2&quality=low`) unless `--query` says otherwise;
  - every `--background-every` seconds the page is hidden for 5 s and shown
    again (visibilitychange with document.hidden, as when the app goes to
    the background);
  - after the ride (unless `--no-context-loss`) the WebGL context is lost
    (WEBGL_lose_context, as iOS takes the GPU from a page in the
    background) while the page is hidden: the app must stop at once (before
    the fix the wasm memory grew ~45 MB a second until the tab died) and
    load the ride again once shown; lost again right after, it must stay
    stopped with a message – one reload, never a loop;
  - every 5 s: the wasm memory, the live heap, the GPU meshes and
    textures (`window.ocw.heap()`) and the resident memory (RSS) of
    WebKit's web and GPU processes of this browser;
  - counted: navigations of the page (a reload loop), crashes of the web
    process, page errors.

Checks: rides and draws; no reload and no crash; no page error; the wasm
memory + GPU memory (what an iPhone counts against the tab: everything the
page holds in WebGL, render targets and the canvas included, plus the wasm
memory, which never shrinks) stay under `--budget-mb` at their peak and at
the end of the ride – by default the phone's targets of v5.42: 200 MB for
the test routes, 450 MB for a world; the context loss as above.

  OUT/<label>-<time>-*.png   screenshots (start, every minute, end)
  OUT/<label>-<time>.json    the checks and the memory timeline
  OUT/<label>-<time>.log     the console

Needs `make web` and, for a world, the worlds of `make web-worlds`
(target/web/worlds, the root key in target/web-keys/root.hex). Exits 0
when every check passed, 2 without Playwright (`make deps-webkit`).
"""

import argparse
import datetime
import json
import os
import re
import subprocess
import sys
import threading
import time
from web_browser import MUTE_FLAGS, mute_browser  # noqa: E402  (no sound: spec 11.4)

HERE = os.path.dirname(os.path.abspath(__file__))
VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")

FAKE_GPU = """
if (!navigator.gpu) {
  Object.defineProperty(Navigator.prototype, "gpu", {get: () => ({
    requestAdapter: async () => { window.__adapterAsked = (window.__adapterAsked || 0) + 1; return {features: new Set(), limits: {}}; },
    getPreferredCanvasFormat: () => "bgra8unorm",
  })});
}
for (const k of ["fullscreenEnabled", "webkitFullscreenEnabled"]) {
  Object.defineProperty(Document.prototype, k, {get: () => false, configurable: true});
}
// The page's visibility, switchable by the test (the app in the background).
window.__hidden = false;
Object.defineProperty(Document.prototype, "visibilityState", {get: () => window.__hidden ? "hidden" : "visible", configurable: true});
Object.defineProperty(Document.prototype, "hidden", {get: () => window.__hidden, configurable: true});
window.__setHidden = (h) => { window.__hidden = h; document.dispatchEvent(new Event("visibilitychange")); };
// Navigations of this tab (sessionStorage survives a reload).
try {
  const n = Number(sessionStorage.getItem("__loads") || 0) + 1;
  sessionStorage.setItem("__loads", String(n));
  window.__loads = n;
} catch (e) { window.__loads = -1; }
"""

# What the page holds in WebGL (spec 14 Phase 10 B7, the iPhone's memory):
# every texture, renderbuffer and buffer the app allocates through the
# WebGL 2 context, by its size – render targets (the main target, depth,
# MSAA, bloom, shadow maps) included, which the app's own GPU sum (meshes
# and images) does not see – plus the canvas' drawing buffer. iOS counts
# all of it against the tab, so this is the GPU part of the phone's total.
GL_TRACK = """
(() => {
  const P = WebGL2RenderingContext.prototype;
  const st = {tex: new Map(), rb: new Map(), buf: new Map(), bound: new Map(), unit: 0, peak: 0};
  window.__glMem = st;
  const BPP = {0x8058: 4, 0x8C43: 4, 0x881A: 8, 0x8814: 16, 0x822E: 4, 0x822D: 2, 0x8229: 1, 0x822B: 2,
    0x8230: 8, 0x822F: 4, 0x8C3A: 4, 0x8059: 4, 0x8CAC: 4, 0x88F0: 4, 0x8CAD: 8, 0x81A5: 2, 0x81A6: 4,
    0x8D48: 1, 0x8236: 4, 0x8235: 4, 0x8234: 2, 0x8233: 2, 0x8232: 1, 0x8231: 1, 0x823C: 8, 0x823B: 8,
    0x8D7C: 4, 0x8D70: 16, 0x8D76: 8, 0x8D82: 4, 0x8D88: 16, 0x8D8E: 4, 0x1908: 4, 0x1907: 3};
  const bpp = (f) => BPP[f] || 4;
  const key = (t) => (t === 0x8513 || (t >= 0x8515 && t <= 0x851A) ? 0x8513 : t) + ":" + st.unit;
  const sum = (m) => { let s = 0; for (const v of m.values()) s += (typeof v === "number" ? v : Object.values(v).reduce((a, b) => a + b, 0)); return s; };
  const total = () => sum(st.tex) + sum(st.rb) + sum(st.buf);
  const note = () => { const t = total(); if (t > st.peak) st.peak = t; };
  // The big ones (1 MB and more) with their time and shape: what makes the peak.
  st.log = [];
  const big = (what, dims, bytes) => { if (bytes >= 1 << 20) st.log.push([Math.round(performance.now()), what, dims, Math.round(bytes / 1048576 * 10) / 10, Math.round(total() / 1048576)]); };
  const wrap = (name, f) => { const o = P[name]; if (o) P[name] = function (...a) { try { f.call(this, ...a); } catch (e) {} return o.apply(this, a); }; };
  wrap("activeTexture", function (u) { st.unit = u - 0x84C0; });
  wrap("bindTexture", function (t, tex) { st.bound.set(key(t), tex); });
  wrap("texStorage2D", function (t, levels, f, w, h) {
    const tex = st.bound.get(key(t)); if (!tex) return; let s = 0;
    for (let l = 0; l < levels; l++) s += Math.max(1, w >> l) * Math.max(1, h >> l) * bpp(f);
    st.tex.set(tex, s * (t === 0x8513 ? 6 : 1)); note(); big("tex2d", [w, h, levels, f.toString(16), t === 0x8513 ? "cube" : ""], s * (t === 0x8513 ? 6 : 1)); });
  wrap("texStorage3D", function (t, levels, f, w, h, d) {
    const tex = st.bound.get(key(t)); if (!tex) return; let s = 0;
    for (let l = 0; l < levels; l++) s += Math.max(1, w >> l) * Math.max(1, h >> l) * (t === 0x806F ? Math.max(1, d >> l) : d) * bpp(f);
    st.tex.set(tex, s); note(); big("tex3d", [w, h, d, levels, f.toString(16)], s); });
  wrap("texImage2D", function (t, level, f, w, h) {
    if (typeof w !== "number" || typeof h !== "number") return;
    const tex = st.bound.get(key(t)); if (!tex) return;
    const m = (typeof st.tex.get(tex) === "object") ? st.tex.get(tex) : {};
    m[t + ":" + level] = w * h * bpp(f); st.tex.set(tex, m); note(); });
  wrap("texImage3D", function (t, level, f, w, h, d) {
    const tex = st.bound.get(key(t)); if (!tex) return;
    const m = (typeof st.tex.get(tex) === "object") ? st.tex.get(tex) : {};
    m[level] = w * h * d * bpp(f); st.tex.set(tex, m); note(); });
  wrap("deleteTexture", function (tex) { const v = st.tex.get(tex); const n = typeof v === "number" ? v : v ? Object.values(v).reduce((a, b) => a + b, 0) : 0; st.tex.delete(tex); big("deltex", [], n); });
  wrap("bindRenderbuffer", function (t, rb) { st.rbBound = rb; });
  wrap("renderbufferStorage", function (t, f, w, h) { if (st.rbBound) { st.rb.set(st.rbBound, w * h * bpp(f)); note(); } });
  wrap("renderbufferStorageMultisample", function (t, n, f, w, h) { if (st.rbBound) { st.rb.set(st.rbBound, w * h * bpp(f) * Math.max(1, n)); note(); big("rbms", [w, h, n, f.toString(16)], w * h * bpp(f) * Math.max(1, n)); } });
  wrap("deleteRenderbuffer", function (rb) { st.rb.delete(rb); });
  wrap("bindBuffer", function (t, b) { st.bound.set("b" + t, b); });
  wrap("bufferData", function (t, d) {
    const b = st.bound.get("b" + t); if (!b) return;
    const n = typeof d === "number" ? d : (d && d.byteLength) || 0; st.buf.set(b, n); note(); big("buf", [t.toString(16)], n); });
  wrap("deleteBuffer", function (b) { const n = st.buf.get(b) || 0; st.buf.delete(b); big("delbuf", [], n); });
  window.__glMemory = () => {
    const c = document.getElementById("ocw-canvas");
    const canvas = c ? c.width * c.height * 4 * 2 : 0;
    return {textures: sum(st.tex), renderbuffers: sum(st.rb), buffers: sum(st.buf), canvas,
            total: total() + canvas, peak: st.peak + canvas, count: st.tex.size + st.rb.size + st.buf.size};
  };
})();
"""

# PROVOKING_VERTEX_WEBGL is FIRST_VERTEX_CONVENTION_WEBGL in the app's
# context; null without the extension.
FIRST_VERTEX_JS = """() => { const gl = document.getElementById("ocw-canvas").getContext("webgl2");
    return gl && gl.getSupportedExtensions().includes("WEBGL_provoking_vertex") ? gl.getParameter(0x8E4F) === 0x8E4D : null; }"""


def measure_ride():
    """scripts/measure-web-ride.py (WebKit's processes, their footprint)."""
    import importlib.util
    spec = importlib.util.spec_from_file_location("measure_web_ride", os.path.join(HERE, "measure-web-ride.py"))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


def gpu_footprint(before):
    """The MB of the GPU processes started since `before` (None off macOS)."""
    m = measure_ride()
    if sys.platform != "darwin":
        return None
    return sum(m.footprint(p)[0] or 0 for p, kind in m.webkit_pids().items() if kind == "gpu" and p not in before)


STATE_JS = """() => JSON.stringify({gpu: window.ocwGpu || null, frames: window.ocwFrames || 0,
    gl: window.__glMemory ? window.__glMemory() : null,
    failure: window.ocwGpuFailure || null, loads: window.__loads,
    status: document.getElementById('ocw-status') && !document.getElementById('ocw-status').hidden
        ? document.getElementById('ocw-status').textContent : '',
    heap: window.ocw && window.ocw.heap ? JSON.parse(window.ocw.heap()) : null,
    context: window.ocwGpuContext ? JSON.parse(window.ocwGpuContext()) : null,
    canvas: [document.getElementById('ocw-canvas').width, document.getElementById('ocw-canvas').height],
    viewport: [innerWidth, innerHeight, devicePixelRatio], href: location.href, pixel_ratio: window.ocwPixelRatio || null})"""

# What ocw-gpu.js's WebGPU watchdog would read from this canvas (32 x 18
# through drawImage, outside the frame): on WebKit's WebGL 2 without
# preserveDrawingBuffer it may well be one colour - harmless only as long
# as the watchdog never runs on WebGL 2.
SAMPLE_JS = """() => {
  const c = document.createElement('canvas'); c.width = 32; c.height = 18;
  const g = c.getContext('2d', {willReadFrequently: true});
  g.drawImage(document.getElementById('ocw-canvas'), 0, 0, 32, 18);
  const d = g.getImageData(0, 0, 32, 18).data;
  return JSON.stringify({uniform: window.ocwGpuChoice.uniform(d), rgb: [d[0], d[1], d[2]],
    watchdog: !!window.ocwGpuWatch});
}"""

LOSE_JS = """async () => {
  const c = document.getElementById('ocw-canvas');
  const gl = c.getContext('webgl2');
  const ext = gl && gl.getExtension('WEBGL_lose_context');
  if (!ext) return 'no WEBGL_lose_context';
  window.__lostAt = performance.now();
  ext.loseContext();
  await new Promise((r) => setTimeout(r, 3000));
  ext.restoreContext();
  return 'lost and restored';
}"""


def in_venv():
    try:
        import playwright  # noqa: F401
        return True
    except ImportError:
        return False


def web_serve():
    import importlib.util
    spec = importlib.util.spec_from_file_location("web_serve", os.path.join(HERE, "web-serve.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def children(pid):
    """All descendants of `pid` (Linux /proc; none elsewhere, where the
    processes' memory is the footprint at the end, `gpu_footprint`)."""
    if not os.path.isdir("/proc"):
        return []
    kids = {}
    for d in os.listdir("/proc"):
        if not d.isdigit():
            continue
        try:
            with open(f"/proc/{d}/stat") as f:
                parts = f.read().rsplit(")", 1)[1].split()
            kids.setdefault(int(parts[1]), []).append(int(d))
        except OSError:
            continue
    out, todo = [], [pid]
    while todo:
        p = todo.pop()
        for k in kids.get(p, []):
            out.append(k)
            todo.append(k)
    return out


def webkit_rss(field="VmRSS:"):
    """The RSS (MB) of this test's WebKit web and GPU processes (`field`
    "VmHWM:": their highest RSS so far)."""
    rss = {"web": 0.0, "gpu": 0.0, "network": 0.0, "other": 0.0}
    for p in children(os.getpid()):
        try:
            name = open(f"/proc/{p}/comm").read().strip()
            with open(f"/proc/{p}/status") as f:
                kb = next((int(line.split()[1]) for line in f if line.startswith(field)), 0)
        except (OSError, StopIteration, ValueError):
            continue
        key = ("web" if "WebProcess" in name or "WebKitWebProces" in name else
               "gpu" if "GPUProcess" in name or "GPUProces" in name else
               "network" if "Network" in name else "other")
        rss[key] += kb / 1024.0
    return rss


# "world load: base: section LUSE (3.20 MB) decoded – wasm 212 MB, heap 160 MB (peak 171 MB)"
STAGE_RE = re.compile(r"world load: (.*?) – (?:wasm (\d+) MB, )?heap (\d+) MB \(peak (\d+) MB\)")


def stage_rows(stage_lines, rss_samples):
    """The world load's stages (10G) with the WebKit web process's highest
    RSS since the stage before: [{t, stage, wasm_mb, heap_mb, heap_peak_mb,
    rss_web_mb}]. `stage_lines`: [(t, text)], `rss_samples`: [(t, web MB)]."""
    rows, prev_t = [], -1.0
    for t, text in stage_lines:
        m = STAGE_RE.search(text)
        if not m:
            continue
        rss = max((r for (ts, r) in rss_samples if prev_t < ts <= t + 0.05), default=None)
        rows.append({"t": round(t, 2), "stage": m.group(1), "wasm_mb": int(m.group(2)) if m.group(2) else None,
                     "heap_mb": int(m.group(3)), "heap_peak_mb": int(m.group(4)),
                     "rss_web_mb": round(rss, 1) if rss is not None else None})
        prev_t = t
    return rows


def image_drawn(path):
    try:
        from PIL import Image, ImageStat
    except ImportError:
        return os.path.getsize(path) > 60000, "no PIL"
    st = ImageStat.Stat(Image.open(path).convert("RGB"))
    return max(st.stddev) > 8.0, f"stddev {max(st.stddev):.1f}"


def console_log(pg):
    try:
        return json.loads(pg.evaluate("window.ocw.consoleState()") or "{}").get("log") or []
    except Exception:  # noqa: BLE001
        return []


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/web-ios")
    p.add_argument("--world", default=None)
    p.add_argument("--route", default="hills")
    p.add_argument("--free", action="store_true", help="a free ride (no route)")
    p.add_argument("--minutes", type=float, default=5.0)
    p.add_argument("--landscape", action="store_true")
    p.add_argument("--power", type=int, default=250)
    p.add_argument("--background-every", type=float, default=60.0, help="seconds; 0: never")
    p.add_argument("--no-context-loss", action="store_true", help="skip the lost WebGL context at the end")
    p.add_argument("--teleport-every", type=float, default=0.0,
                   help="seconds; a teleport 3 km further along the route each time (new tiles; 0: never)")
    p.add_argument("--lamp-bump", action="store_true",
                   help="after the start: collisions on, wild mode (W), dev.lamp – the rider bumps into a street "
                        "lamp's pole of a streamed tile (spec 14 Phase 12 K3); screenshots")
    p.add_argument("--deaths", action="store_true",
                   help="at the end: the page dies in the ride twice (as iOS kills a tab for memory)")
    p.add_argument("--budget-mb", type=float, default=None,
                   help="wasm + GPU memory the phone may use (MB; 0: no check; default 200 for a test route, "
                        "450 for a world: the iPhone 15 targets of v5.42)")
    p.add_argument("--query", default="gpu=webgl2&quality=low", help="the start page's phone options")
    p.add_argument("--label", default=None)
    p.add_argument("--site", default=None,
                   help="ride a deployed site instead of --dir (e.g. https://newkit.github.io/OCW/)")
    p.add_argument("--trust-root", default=None)
    p.add_argument("--viewport", default=None,
                   help="WxH of the phone instead of the iPhone 15's (the reporting iPhone of 10G: 430x932)")
    p.add_argument("--stage-budget-mb", type=float, default=0.0,
                   help="the wasm memory a world's load may reach up to the ride's start (MB; 0: no check)")
    p.add_argument("--console", action="append", default=[],
                   help="a console command to run once the ride runs (repeatable; e.g. 'time 13:00')")
    p.add_argument("--gpu-budget-mb", type=float, default=0.0,
                   help="the mesh buffers a world may hold on the GPU at the ride's end (MB; 0: no check)")
    p.add_argument("--local-server", default=None, metavar="GRID_DIR",
                   help="ride together on a game server of this checkout on the grid version GRID_DIR (its "
                        "root.json, zone --zone), the page and the grid served over https:// on 127.0.0.1 as "
                        "the test server's site serves them (scripts/web-lean-grid.py's local server)")
    p.add_argument("--grid", default=None, metavar="GRID_DIR",
                   help="a free ride alone on the grid version GRID_DIR (the page's own server; WebKit on "
                        "Linux has no WebTransport, so --local-server cannot connect there): the grid served "
                        "under worlds/grid/VERSION/, starting near --start")
    p.add_argument("--server-bin", default="target/release/ocw-server")
    p.add_argument("--zone", default="32N")
    p.add_argument("--start", default=None, metavar="X,Z",
                   help="with --local-server: the free ride's start (the server's --start, package metres)")
    p.add_argument("--growth-mb", type=float, default=0.0,
                   help="the wasm memory at the end may exceed the value 30 s after the ride's start by at "
                        "most this much (MB; 0: no check) – a ride's memory is flat after its start")
    p.add_argument("--guard-budget-mb", type=float, default=0.0,
                   help="the memory guard's budget (MB; saver 400): what the guard counts (the live heap + "
                        "the app's GPU memory) stays under it, and the log names every time it would not "
                        "(0: no check)")
    p.add_argument("--bots", type=int, default=None,
                   help="with --grid: this many in-page bots ride along (the page option bots=N; the iPhone of "
                        "2026-12-20 rode with 41 others)")
    p.add_argument("--gpu-process-mb", type=float, default=450.0,
                   help="the most WebKit's GPU process may hold at the ride's end (macOS `footprint`)")
    p.add_argument("--sample-every", type=float, default=5.0,
                   help="seconds between two memory samples (1 to see a tile crossing's burst)")
    p.add_argument("--tile-m", type=float, default=1000.0, help="the grid's tile size (m), for the crossings")
    p.add_argument("--crossing-window", type=float, default=6.0,
                   help="seconds after a tile crossing in which its added memory is counted")
    p.add_argument("--crossing-budget-mb", type=float, default=0.0,
                   help="the most memory (live heap + the app's GPU memory) one tile crossing may add within "
                        "--crossing-window over the value before it (MB; 0: no check; the biggest burst of any "
                        "window is reported: the rider's own tile is always built) – the iPhone of 2026-12-20 died ~2 s after a crossing "
                        "added 40 MB at once (spec 14 Phase 10 B7 *A tile crossing on a phone*)")
    p.add_argument("--far-plants-max", type=int, default=0,
                   help="the far plants' meshes never exceed this many (0: no check; the iPhone of 2026-12-20: "
                        "50 -> 93 at one crossing; a phone's cap is 40)")
    p.add_argument("--crossing-shots", type=int, default=0,
                   help="screenshots this many seconds after each of the first three crossings (0: none)")
    p.add_argument("--python", default=None)
    a = p.parse_args()
    if not in_venv():
        py = a.python or os.path.join(VENV, "bin", "python")
        # Started again by itself and still no Playwright (the venv's Python
        # was upgraded under it: leela's 3.14 venv on 3.15, 2026-12-19 – the
        # script started itself without end until the machine ran out of
        # memory): stop instead.
        if os.environ.get("OCW_PLAYWRIGHT_REEXEC"):
            print(f"test-web-ios: the Playwright venv is broken ({py} cannot import playwright) – "
                  "rebuild it with `make deps-webkit`", file=sys.stderr)
            sys.exit(2)
        if not os.path.exists(py):
            print("test-web-ios: no Playwright here – run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        env = dict(os.environ, OCW_PLAYWRIGHT_REEXEC="1")
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]], env=env))
    from playwright.sync_api import sync_playwright

    ws = web_serve()
    if not a.site:
        missing = ws.missing_build(a.dir, ["ocw-gpu.js", "ocw_web_webgl2_bg.wasm"])
        if missing:
            sys.exit(missing)
    os.makedirs(a.out, exist_ok=True)
    label = a.label or ((os.path.basename(a.world) if a.world else a.route) + ("-landscape" if a.landscape else ""))
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    base = os.path.join(a.out, f"{label}-{stamp}")
    httpd = None
    server = None
    if a.local_server:
        # The local game server and its https:// site (web-lean-grid.py).
        import importlib.util
        import types
        spec = importlib.util.spec_from_file_location("web_lean_grid", os.path.join(HERE, "web-lean-grid.py"))
        lean = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(lean)
        ns = types.SimpleNamespace(local_server=a.local_server, dir=a.dir, label=label,
                                   seconds=a.minutes * 60 + 900, server_bin=a.server_bin, zone=a.zone,
                                   query="", start=a.start)
        root, httpd, server, _flags = lean.local_server(ns, types.SimpleNamespace(web_serve=web_serve), a.out)
        root = root.split("?")[0]
    elif a.grid:
        import shutil
        import tempfile
        grid = os.path.abspath(os.path.expanduser(a.grid))
        version = json.load(open(os.path.join(grid, "root.json")))["signed"]["version"]
        site = tempfile.mkdtemp(prefix="ocw-ios-grid-")
        site_dir = os.path.join(site, "web")
        shutil.copytree(a.dir, site_dir, symlinks=True, ignore=shutil.ignore_patterns("worlds"))
        os.makedirs(os.path.join(site_dir, "worlds", "grid"))
        os.symlink(grid, os.path.join(site_dir, "worlds", "grid", version))
        grid_world = f"/worlds/grid/{version}/root.json%23{a.zone}"
        httpd = ws.server(site_dir, stats={})
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        root = f"http://127.0.0.1:{httpd.server_address[1]}/"
    elif a.site:
        root = a.site.rstrip("/") + "/"
    else:
        httpd = ws.server(a.dir, stats={})
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        root = f"http://127.0.0.1:{httpd.server_address[1]}/"
    opts = [f"power={a.power}", "touch=on", "bots=2", "safe-insets=" + ("0,59,21,59" if a.landscape else "59,0,34,0")]
    if a.local_server:
        opts = [f"power={a.power}", "touch=on", "name=Ada%20Rider", "together=1",
                "safe-insets=" + ("0,59,21,59" if a.landscape else "59,0,34,0")]
    elif a.grid:
        opts = [f"world={grid_world}", "free=1", f"power={a.power}", "touch=on", "name=Ada%20Rider",
                "safe-insets=" + ("0,59,21,59" if a.landscape else "59,0,34,0")]
        if a.start:
            opts.append(f"near={a.start}")
        if a.bots is not None:
            opts.append(f"bots={a.bots}")
    elif a.world:
        opts.insert(0, f"world={a.world}")
        if a.free:
            opts.append("free=1")
        elif a.route:
            opts.append(f"route={a.route}")
        trust = a.trust_root
        if trust is None and os.path.isfile("target/web-keys/root.hex"):
            trust = open("target/web-keys/root.hex").read().strip()
        if not a.site:
            opts.append(f"trust-root={trust}" if trust else "allow-unsigned=1")
    else:
        opts.insert(0, f"route={a.route}")
    if a.query:
        opts.append(a.query)
    url = root + "?" + "&".join(opts)

    checks, lines, timeline, errors = [], [], [], []
    navigations, crashes = [], []
    t0 = time.time()

    def check(name, ok, detail=""):
        checks.append({"check": name, "ok": bool(ok), "detail": str(detail)[:800]})
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {str(detail)[:240]}", flush=True)

    summary = {"ok": False, "url": url, "label": label}
    with sync_playwright() as pw:
        webkit_before = set(measure_ride().webkit_pids())
        browser = mute_browser(pw.webkit.launch())
        summary["webkit"] = browser.version
        dev = dict(pw.devices["iPhone 15 landscape" if a.landscape else "iPhone 15"])
        if a.viewport:
            w, h = (int(v) for v in a.viewport.lower().split("x"))
            dev["viewport"] = {"width": w, "height": h} if not a.landscape else {"width": h, "height": w}
            dev["screen"] = dict(dev["viewport"])
        ctx = browser.new_context(**dev, ignore_https_errors=bool(a.local_server))
        ctx.add_init_script(FAKE_GPU)
        ctx.add_init_script(GL_TRACK)
        pg = ctx.new_page()
        stage_lines, rss_samples = [], []

        def on_console(m):
            t = time.time() - t0
            lines.append(f"{t:8.2f} s  {m.type}: {m.text[:700]}")
            if "world load: " in m.text:
                stage_lines.append((t, m.text))

        pg.on("console", on_console)
        # The web process's RSS every 50 ms while the world loads (WebKit
        # has no performance.memory: this is the page's whole footprint, JS
        # heap included).
        sampling = {"on": True}

        def rss_loop():
            while sampling["on"]:
                rss_samples.append((time.time() - t0, webkit_rss()["web"]))
                time.sleep(0.05)

        threading.Thread(target=rss_loop, daemon=True).start()
        pg.on("pageerror", lambda e: (lines.append(f"{time.time() - t0:8.2f} s  PAGEERROR {e}"),
                                      errors.append(str(e)[:400])))
        pg.on("crash", lambda _p: (crashes.append(time.time() - t0), lines.append(f"{time.time() - t0:8.2f} s  CRASH")))
        pg.on("framenavigated", lambda f: navigations.append((time.time() - t0, f.url))
              if f == pg.main_frame else None)

        def state():
            try:
                return json.loads(pg.evaluate(STATE_JS))
            except Exception as e:  # noqa: BLE001
                return {"error": str(e)[:300]}

        def sample(tag=""):
            st = state()
            h = st.get("heap") or {}
            mbs = lambda k: round((h.get(k) or 0) / 1048576, 1)  # noqa: E731
            rss = webkit_rss()
            s = {"t": round(time.time() - t0, 1), "tag": tag, "frames": st.get("frames"),
                 "wasm_mb": mbs("wasm"), "heap_mb": mbs("live"), "heap_peak_mb": mbs("peak"),
                 "gpu_meshes_mb": mbs("gpu_meshes"), "gpu_buffers_mb": mbs("gpu_buffers"), "gpu_textures_mb": mbs("gpu_textures"),
                 "cpu_images_mb": mbs("cpu_images"), "cpu_meshes_mb": mbs("cpu_meshes"), "pixel_ratio": st.get("pixel_ratio"),
                 "rss_web_mb": round(rss["web"], 1), "rss_gpu_mb": round(rss["gpu"], 1),
                 "loads": st.get("loads"), "status": (st.get("status") or "")[:160],
                 "context": st.get("context")}
            try:
                s["distance_m"] = round(float(json.loads(pg.evaluate("window.ocw && window.ocw.netStats ? window.ocw.netStats() : '{}'") or "{}").get("distance_m") or 0))
            except Exception:  # noqa: BLE001
                s["distance_m"] = None
            # (The ride as on a phone, without `reports=1`: the line comes
            # within 10 s of a change.)
            tiles = [x for x in lines if "world streaming:" in x]
            m = re.search(r"world streaming: (\d+) of \d+ tiles resident \(([0-9.]+) MB", tiles[-1]) if tiles else None
            s["tiles_resident"] = int(m.group(1)) if m else None
            s["guard"] = h.get("guard")
            # The tile crossings (spec 14 Phase 10 B7 *A tile crossing on a
            # phone*): the rider's tile, the meshed tiles and what the
            # crossing brings – far and near plants, ground detail, entities.
            s["rider"] = h.get("rider")
            s["tile"] = ([int(s["rider"][0] // a.tile_m), int(s["rider"][1] // a.tile_m)]
                         if s["rider"] else None)
            s["tiles_meshed"] = h.get("tiles_meshed")
            s["tiles_in_flight"] = h.get("tiles_in_flight")
            kinds = {k["kind"]: k for k in (h.get("gpu_kinds") or [])}
            for name, key in (("plants far", "far"), ("plants near", "near"), ("ground detail", "ground"),
                              ("terrain", "terrain"), ("roads", "roads")):
                k = kinds.get(name) or {}
                s[f"{key}_mb"] = round(((k.get("vertex_bytes") or 0) + (k.get("index_bytes") or 0)) / 1048576, 2)
                s[f"{key}_meshes"] = k.get("meshes") or 0
            ecs = h.get("ecs") or {}
            s["entities"] = ecs.get("entities")
            s["avatars"] = ecs.get("avatars")
            s["net_by_stage"] = h.get("net_by_stage")
            s["probes"] = h.get("probes")
            gl = st.get("gl") or {}
            glm = lambda k: round((gl.get(k) or 0) / 1048576, 1)  # noqa: E731
            s.update({"gl_mb": glm("total"), "gl_peak_mb": glm("peak"), "gl_textures_mb": glm("textures"),
                      "gl_renderbuffers_mb": glm("renderbuffers"), "gl_buffers_mb": glm("buffers"),
                      "gl_canvas_mb": glm("canvas"), "canvas": st.get("canvas")})
            # What the phone counts against the tab: the wasm memory (it
            # never shrinks) and everything the page holds in WebGL (render
            # targets included; before v5.42 only the app's meshes and
            # images were summed: `app_gpu_mb`).
            s["app_gpu_mb"] = round(max(s["gpu_meshes_mb"], s["gpu_buffers_mb"]) + s["gpu_textures_mb"], 1)
            s["phone_mb"] = round(s["wasm_mb"] + max(s["gl_mb"], s["app_gpu_mb"]), 1)
            # … and at the GPU's highest mark so far (the start's targets).
            s["phone_peak_mb"] = round(s["wasm_mb"] + max(s["gl_peak_mb"], s["gl_mb"], s["app_gpu_mb"]), 1)
            timeline.append(s)
            print(f"  {s['t']:7.1f} s {tag:10s} wasm {s['wasm_mb']:7.1f}  heap {s['heap_mb']:7.1f}  "
                  f"gpu {s['gpu_buffers_mb']:6.1f}+{s['gpu_textures_mb']:6.1f}  gl {s['gl_mb']:6.1f} (rt {s['gl_renderbuffers_mb']:.0f} tex {s['gl_textures_mb']:.0f} buf {s['gl_buffers_mb']:.0f})  phone {s['phone_mb']:7.1f}  rss web {s['rss_web_mb']:7.1f} "
                  f"gpu {s['rss_gpu_mb']:6.1f}  frames {s['frames']}  loads {s['loads']}  {s.get('distance_m')} m  "
                  f"tiles {s.get('tiles_resident')}  {s['status'][:60]}",
                  flush=True)
            return st

        def wasm_mb():
            return round(pg.evaluate("window.ocw && window.ocw.wasmMemory ? window.ocw.wasmMemory() : 0") / 1048576, 1)

        def context_loss():
            """iOS takes the GPU from a page in the background: lost while
            hidden, the app stops (the memory stays) and the page loads the
            ride again once it is shown; lost again soon after, it stays
            stopped and says so (no reload loop, no memory growth)."""
            out = {}
            pg.evaluate("window.__setHidden(true)")
            w0 = wasm_mb()
            out["lose_1"] = pg.evaluate(LOSE_JS)
            pg.wait_for_timeout(10000)
            w1, st = wasm_mb(), state()
            sample("lost-hidden")
            out["hidden"] = {"wasm": [w0, w1], "loads": st.get("loads"), "context": st.get("context")}
            check("lost while hidden: the app stops (wasm memory flat over 13 s) and nothing reloads",
                  w1 - w0 < 30 and st.get("loads") == 1, out["hidden"])
            pg.evaluate("window.__setHidden(false)")
            try:
                pg.wait_for_function("() => window.__loads === 2 && window.ocwGpu && window.ocwFrames > 20"
                                     " && document.getElementById('ocw-status').hidden", timeout=240000)
                ok = True
            except Exception as e:  # noqa: BLE001
                ok, out["wait"] = False, str(e)[:300]
            pg.wait_for_timeout(5000)
            st = sample("reloaded")
            pg.screenshot(path=f"{base}-context-reloaded.png")
            drawn, how = image_drawn(f"{base}-context-reloaded.png")
            check("shown again: the page loads the ride once and it rides and draws",
                  ok and st.get("loads") == 2 and drawn and not st.get("status"), f"{how}; {st.get('loads')} loads")
            pg.evaluate(LOSE_JS)
            pg.wait_for_timeout(1000)
            w0 = wasm_mb()
            pg.wait_for_timeout(15000)
            w1, st = wasm_mb(), state()
            sample("lost-again")
            pg.screenshot(path=f"{base}-context-lost-again.png")
            out["again"] = {"wasm": [w0, w1], "loads": st.get("loads"), "context": st.get("context"),
                            "status": st.get("status")}
            check("lost again within ten minutes: no second reload, a message, the memory flat",
                  st.get("loads") == 2 and (st.get("context") or {}).get("action") == "message"
                  and "again" in (st.get("status") or "") and w1 - w0 < 20, out["again"])
            out["navigations"] = list(navigations)
            return out

        def deaths():
            """iOS kills a tab that uses too much memory and Safari loads it
            again – without a pagehide. Emulated: the page's pagehide mark
            switched off, then a reload. The first time the ride goes on
            with memory=saver, the second time the page stops with the
            reason instead of loading the ride again (no restart loop)."""
            out = {}
            n0 = state().get("loads")
            pg.evaluate("window.ocwGpuChoice.rideClosed = () => {}")
            pg.reload()
            try:
                pg.wait_for_function("() => window.ocwGpu && window.ocwFrames > 20"
                                     " && document.getElementById('ocw-status').hidden", timeout=240000)
            except Exception as e:  # noqa: BLE001
                out["wait"] = str(e)[:300]
            st = state()
            note = pg.evaluate("document.getElementById('ocw-gpu-note').textContent")
            out["first"] = {"href": st.get("href"), "loads": st.get("loads"), "note": note}
            pg.screenshot(path=f"{base}-died-once.png")
            check("died in the ride once: it rides on with memory=saver and says so",
                  "memory=saver" in (st.get("href") or "") and "less detail" in note
                  and st.get("loads") == n0 + 1 and not st.get("status"), out["first"])
            pg.evaluate("window.ocwGpuChoice.rideClosed = () => {}")
            pg.reload()
            try:
                pg.wait_for_function("() => window.ocwGpu && window.ocwFrames > 20"
                                     " && document.getElementById('ocw-status').hidden", timeout=240000)
            except Exception as e:  # noqa: BLE001
                out["wait2"] = str(e)[:300]
            st = state()
            note = pg.evaluate("document.getElementById('ocw-gpu-note').textContent")
            out["second"] = {"href": st.get("href"), "loads": st.get("loads"), "note": note}
            pg.screenshot(path=f"{base}-died-twice.png")
            check("died again in the saver mode: it rides on with memory=minimal and says so",
                  "memory=minimal" in (st.get("href") or "") and "least detail" in note
                  and st.get("loads") == n0 + 2 and not st.get("status"), out["second"])
            pg.evaluate("window.ocwGpuChoice.rideClosed = () => {}")
            pg.reload()
            pg.wait_for_timeout(8000)
            st = state()
            started = pg.evaluate("!!window.ocw")
            out["third"] = {"loads": st.get("loads"), "status": st.get("status"), "module": started}
            pg.screenshot(path=f"{base}-died-three-times.png")
            check("died in the minimal mode too: the page stops with the reason and loads no ride (no restart loop)",
                  "stopped 3 times" in (st.get("status") or "") and not started and st.get("loads") == n0 + 3,
                  out["third"])
            return out

        try:
            pg.goto(url)
            try:
                pg.wait_for_function("() => window.ocwGpu && document.getElementById('ocw-status').hidden"
                                     " && window.ocwFrames > 20", timeout=300000)
            except Exception as e:  # noqa: BLE001
                lines.append(f"wait: {e}")
            ready_t = time.time()
            for cmd in a.console:
                # Console commands once the ride runs (e.g. `time 13:00` for
                # daylight screenshots).
                pg.evaluate("c => window.ocw && window.ocw.console && window.ocw.console(c)", cmd)
            sampling["on"] = False
            st = sample("ready")
            if a.world:
                rows = stage_rows(stage_lines, rss_samples)
                hwm = webkit_rss("VmHWM:")
                summary["stages"] = rows
                summary["load_rss_hwm_mb"] = round(hwm["web"], 1)
                print("  world load stages (wasm / heap / heap peak / web process RSS, MB):")
                for r in rows:
                    print(f"    {r['t']:7.2f} s  {r['wasm_mb'] or '-':>5}  {r['heap_mb']:>5}  {r['heap_peak_mb']:>5}  "
                          f"{r['rss_web_mb'] or '-':>7}  {r['stage']}", flush=True)
                print(f"  web process RSS high-water mark at the start: {hwm['web']:.0f} MB", flush=True)
                check("the world load logs its stages with the memory (base, sections, ride, first tiles)",
                      any(r["stage"].startswith("base: section ") for r in rows)
                      and any(r["stage"] == "base decoded" for r in rows)
                      and any(r["stage"].startswith("ride prepared") for r in rows)
                      and any(r["stage"].startswith("scene rebuilt") for r in rows),
                      [r["stage"] for r in rows][:40])
                check("the browser leaves the road traffic's section (TRFC) out of the base",
                      not any("section TRFC" in r["stage"] and "decoded" in r["stage"] for r in rows),
                      [r["stage"] for r in rows if "TRFC" in r["stage"] or "left out" in r["stage"]])
                if a.stage_budget_mb > 0:
                    load_wasm = max((r["wasm_mb"] or 0 for r in rows), default=0)
                    check(f"the world's load stays under {a.stage_budget_mb:g} MB of wasm memory up to the ride's start",
                          0 < load_wasm <= a.stage_budget_mb, f"{load_wasm} MB")

            def lamp_bump(pg):
                """A bump into a streamed tile's lamp pole (K3): the server's
                obstacles have the poles of the tiles the page holds."""
                pg.wait_for_timeout(3000)
                pg.evaluate("window.ocw.console('ride.collisions on')")
                pg.focus("#ocw-canvas")
                pg.keyboard.press("w")
                # No pedalling: the staged speed coasts into the pole (with
                # power the rider slides round the thin pole and rides on).
                pg.evaluate("window.ocw.console('sim.power 0')")
                pg.wait_for_timeout(1000)

                def bumps():
                    try:
                        s = json.loads(pg.evaluate("window.ocw.netStats()") or "{}")
                    except Exception:  # noqa: BLE001
                        s = {}
                    return s.get("collisions") or {}

                b0 = bumps()
                pg.evaluate("window.ocw.console('dev.lamp')")
                pg.wait_for_timeout(700)
                log = console_log(pg)
                said = [x for x in log if "street lamp" in str(x)]
                check("dev.lamp finds a street lamp's pole of a streamed tile beside the road", said and
                      "riding at a street lamp" in str(said[-1]), log[-6:])
                pg.screenshot(path=f"{base}-lamp-approach.png")
                pg.wait_for_timeout(2300)
                pg.screenshot(path=f"{base}-lamp-bump.png")
                pg.wait_for_timeout(2000)
                pg.screenshot(path=f"{base}-lamp-after.png")
                b1 = bumps()
                check("the rider bumps into the pole (the local server counts a contact)",
                      b1.get("contacts", 0) > b0.get("contacts", 0), {"before": b0, "after": b1})
                summary["lamp_log"] = console_log(pg)[-8:]
                pg.evaluate("window.ocw.console('sim.power 250')")

            summary["ready_s"] = round(ready_t - t0, 1)
            check("the ride shows on WebGL 2 (Safari with WebGPU)", (st.get("gpu") or {}).get("api") == "webgl2"
                  and not st.get("status"), {"gpu": st.get("gpu"), "status": st.get("status")})
            pg.screenshot(path=f"{base}-start.png")
            try:
                smp = json.loads(pg.evaluate(SAMPLE_JS))
            except Exception as e:  # noqa: BLE001
                smp = {"error": str(e)[:200]}
            summary["canvas_sample"] = smp
            check("the WebGPU watchdog is not installed on WebGL 2 (its one-colour check never runs here)",
                  not smp.get("watchdog"), smp)
            if a.lamp_bump:
                lamp_bump(pg)
            end = ready_t + a.minutes * 60
            next_bg = ready_t + a.background_every if a.background_every > 0 else float("inf")
            next_shot = ready_t + 60
            next_jump = ready_t + a.teleport_every if a.teleport_every > 0 else float("inf")
            jumps = 0
            crossing_shots = 0
            while time.time() < end and not crashes:
                pg.wait_for_timeout(int(a.sample_every * 1000))
                now = time.time()
                tag = ""
                if now >= next_bg:
                    pg.evaluate("window.__setHidden(true)")
                    pg.wait_for_timeout(5000)
                    pg.evaluate("window.__setHidden(false)")
                    next_bg = now + a.background_every
                    tag = "background"
                if now >= next_jump:
                    jumps += 1
                    pg.evaluate(f"window.ocw && window.ocw.console('teleport {3 * jumps}')")
                    next_jump = now + a.teleport_every
                    tag = f"teleport {3 * jumps}"
                sample(tag)
                if (a.crossing_shots > 0 and crossing_shots < 3 and len(timeline) > 1
                        and timeline[-1].get("tile") and timeline[-2].get("tile")
                        and timeline[-1]["tile"] != timeline[-2]["tile"]):
                    crossing_shots += 1
                    pg.wait_for_timeout(a.crossing_shots * 1000)
                    pg.screenshot(path=f"{base}-crossing{crossing_shots}.png")
                if now >= next_shot:
                    pg.screenshot(path=f"{base}-{int((now - ready_t) / 60)}min.png")
                    next_shot += 60
            first_vertex = None if crashes else pg.evaluate(FIRST_VERTEX_JS)
            gpu_process = gpu_footprint(webkit_before)
            st = sample("end")
            summary["heap_end"] = st.get("heap")
            # Where the heap that stayed was taken: per frame stage (1:
            # between frames – the page's tasks) and per probed step.
            he = st.get("heap") or {}
            if he.get("net_by_stage"):
                print("  heap moved per stage since the start (MB): " + ", ".join(
                    f"{i}: {v / 1048576:+.1f}" for i, v in enumerate(he["net_by_stage"])), flush=True)
            for label, moved, calls in he.get("probes") or []:
                print(f"  heap probe {label:<28} {moved / 1048576:+8.1f} MB in {calls} calls", flush=True)
            # The meshes on the GPU by kind (10G *The first tiles' GPU
            # memory*: terrain, roads, houses, plants, …).
            kinds = (st.get("heap") or {}).get("gpu_kinds") or []
            if kinds:
                print("  gpu meshes by kind at the end (MB, vertices, bytes a vertex, meshes):")
                for k in kinds:
                    b = k["vertex_bytes"] + k["index_bytes"]
                    if b >= 100_000:
                        print(f"    {b / 1e6:7.1f}  {k['vertices']:>9}  {k['vertex_bytes'] // max(k['vertices'], 1):>3} B  "
                              f"{k['meshes']:>5}  {k['kind']}", flush=True)
            steady_gpu = round(max((st.get("heap") or {}).get("gpu_buffers") or 0,
                                             (st.get("heap") or {}).get("gpu_meshes") or 0) / 1048576, 1)
            summary["end_gpu_meshes_mb"] = steady_gpu
            if a.gpu_budget_mb > 0:
                check(f"the world's mesh buffers stay under {a.gpu_budget_mb:g} MB of GPU memory at the end",
                      0 < steady_gpu <= a.gpu_budget_mb, f"{steady_gpu} MB")
            summary["gl_log"] = pg.evaluate("window.__glMem ? window.__glMem.log.slice(0, 200) : null")
            steady = timeline[-1]
            ride_peak = max((s["phone_peak_mb"] for s in timeline), default=0)
            shot = f"{base}-end.png"
            if not crashes:
                pg.screenshot(path=shot)
                drawn, how = image_drawn(shot)
            else:
                drawn, how = False, "crashed"
            check(f"rides {a.minutes:g} min and draws", drawn and st.get("frames", 0) > 100 and not st.get("status"),
                  f"{how}; frames {st.get('frames')}; status {st.get('status')!r}")
            check("no reload of the page while riding (no loop)", len(navigations) == 1 and st.get("loads") == 1,
                  {"navigations": navigations[:6], "loads": st.get("loads")})
            check("no crash of the web process", not crashes, crashes)
            check("no page errors", not errors, errors[:5])
            # The iPhone's death of 2026-12-26 (10G *The index copies*):
            # WebKit's GPU process held 1.2 GB of rewritten indices that no
            # counter of ours saw – so ask the system, and the context.
            summary["gpu_process_mb"] = gpu_process
            if first_vertex is None and sys.platform != "darwin":
                # WebKit on Linux has no such extension (and no Metal).
                print("NOT CHECKED: the first vertex provokes – no WEBGL_provoking_vertex in this WebKit", flush=True)
                summary["first_vertex"] = "not checked: no WEBGL_provoking_vertex"
            else:
                check("the first vertex provokes in the ride's WebGL context (no index copies)", first_vertex is True, first_vertex)
            if gpu_process is None:
                print("  (the GPU process's footprint: macOS only)", flush=True)
            else:
                check(f"WebKit's GPU process holds at most {a.gpu_process_mb:g} MB (macOS footprint)",
                      gpu_process <= a.gpu_process_mb, f"{gpu_process:.0f} MB")
            if not a.no_context_loss and not crashes:
                summary["context_loss"] = context_loss()
            if a.deaths and not crashes:
                summary["deaths"] = deaths()
            phone = max((s["phone_mb"] for s in timeline), default=0)
            wasm = max((s["wasm_mb"] for s in timeline), default=0)
            rss = max((s["rss_web_mb"] + s["rss_gpu_mb"] for s in timeline), default=0)
            summary.update({"peak_phone_mb": phone, "peak_wasm_mb": wasm, "peak_rss_mb": round(rss, 1),
                            "ride_peak_mb": ride_peak, "steady_mb": steady["phone_mb"],
                            "steady_wasm_mb": steady["wasm_mb"], "steady_gl_mb": steady["gl_mb"],
                            "steady_rss_mb": round(steady["rss_web_mb"] + steady["rss_gpu_mb"], 1)})
            budget = a.budget_mb if a.budget_mb is not None else (450.0 if a.world else 200.0)
            summary["budget_mb"] = budget
            if budget > 0:
                check(f"the ride's peak (wasm + GPU at its highest mark) stays under the phone budget of {budget:g} MB",
                      ride_peak <= budget,
                      f"peak {ride_peak} MB (wasm {steady['wasm_mb']} MB; WebKit RSS peak {rss:.0f} MB)")
                check(f"the steady state (end of the ride) stays under the phone budget of {budget:g} MB",
                      steady["phone_mb"] <= budget,
                      f"{steady['phone_mb']} MB (wasm {steady['wasm_mb']}, GL {steady['gl_mb']} MB)")
            # The ride's memory is flat after its start (the iPhone of
            # 2026-12-18: 330 → 432 MB of wasm memory in 85 s of riding on
            # the Black Forest north grid, the tab killed at ~100 s).
            ride = [s for s in timeline if s["tag"] not in ("lost-hidden", "reloaded", "lost-again")]
            after30 = [s for s in ride if s["t"] >= ready_t - t0 + 30]
            if after30:
                base30, last = after30[0], ride[-1]
                summary["growth"] = {"wasm_30s_mb": base30["wasm_mb"], "wasm_end_mb": last["wasm_mb"],
                                     "heap_30s_mb": base30["heap_mb"], "heap_end_mb": last["heap_mb"],
                                     "distance_30s_m": base30.get("distance_m"), "distance_end_m": last.get("distance_m")}
                n0, n1 = base30.get("net_by_stage"), last.get("net_by_stage")
                if n0 and n1:
                    summary["growth"]["heap_by_stage_mb"] = [round((b - c) / 1048576, 1) for b, c in zip(n1, n0)]
                    print("  heap moved per stage while riding (MB): " + ", ".join(
                        f"{i}: {v:+.1f}" for i, v in enumerate(summary["growth"]["heap_by_stage_mb"])), flush=True)
            if a.growth_mb > 0:
                g = summary.get("growth") or {}
                check("the rider rode on after the first 30 s (else the memory checks say nothing)",
                      g and (g.get("distance_end_m") or 0) - (g.get("distance_30s_m") or 0) > 200, g)
                check(f"the wasm memory after {a.minutes:g} min exceeds the value 30 s into the ride by at most "
                      f"{a.growth_mb:g} MB", g and g["wasm_end_mb"] - g["wasm_30s_mb"] <= a.growth_mb, g)
                # The live heap too: what the tiles' derived data (details,
                # obstacles, ground, plants, meshes kept on the CPU) holds,
                # also over a fast ride with many tiles coming and going.
                check(f"the live heap after {a.minutes:g} min exceeds the value 30 s into the ride by at most "
                      f"{a.growth_mb:g} MB", g and g["heap_end_mb"] - g["heap_30s_mb"] <= a.growth_mb, g)
                tiles = [s.get("tiles_resident") for s in after30 if s.get("tiles_resident") is not None]
                summary["growth"]["tiles_resident_max"] = max(tiles) if tiles else None
            # What each tile crossing added (spec 14 Phase 10 B7 *A tile
            # crossing on a phone*) and the biggest burst of the ride.
            ride_t0 = ready_t - t0 + 10
            rows = [s for s in ride if s["t"] >= ride_t0 and s.get("tile")]
            used = lambda s: s["heap_mb"] + s["app_gpu_mb"]  # noqa: E731
            crossings = []
            # A crossing: the rider's tile changes, or the renderer meshes
            # one more tile (the next one comes within the near reach of
            # 300 m or on the road 600 m ahead – that is when the memory
            # comes; one event per window).
            last_event = -1e9
            for i in range(1, len(rows)):
                moved = rows[i]["tile"] != rows[i - 1]["tile"]
                more = (rows[i]["tiles_meshed"] or 0) > (rows[i - 1]["tiles_meshed"] or 0)
                if not (moved or more) or rows[i]["t"] - last_event < a.crossing_window:
                    continue
                last_event = rows[i]["t"]
                b = rows[i - 1]
                win = [s for s in rows[i:] if s["t"] <= rows[i]["t"] + a.crossing_window]
                before = [s for s in rows[:i] if s["t"] >= b["t"] - 10]
                c = {"t": rows[i]["t"], "from": b["tile"], "to": rows[i]["tile"],
                     "used_mb": round(max(used(s) for s in win) - used(b), 1),
                     "wasm_mb": round(max(s["wasm_mb"] for s in win) - b["wasm_mb"], 1),
                     "heap_mb": round(max(s["heap_mb"] for s in win) - b["heap_mb"], 1),
                     "heap_peak_mb": round(max(s["heap_peak_mb"] for s in win) - b["heap_peak_mb"], 1),
                     "gpu_mb": round(max(s["app_gpu_mb"] for s in win) - b["app_gpu_mb"], 1),
                     "far_meshes": [max(s["far_meshes"] for s in before), max(s["far_meshes"] for s in win)],
                     "far_mb": [b["far_mb"], max(s["far_mb"] for s in win)],
                     "near_mb": [b["near_mb"], max(s["near_mb"] for s in win)],
                     "ground_mb": [b["ground_mb"], max(s["ground_mb"] for s in win)],
                     "entities": [b["entities"], max((s["entities"] or 0) for s in win)],
                     "tiles_meshed": [b["tiles_meshed"], max((s["tiles_meshed"] or 0) for s in win)]}
                crossings.append(c)
            burst = 0.0
            for i, s0 in enumerate(rows):
                for s1 in rows[i + 1:]:
                    if s1["t"] - s0["t"] > a.crossing_window:
                        break
                    burst = max(burst, used(s1) - used(s0))
            summary["crossings"] = crossings
            summary["burst_mb"] = round(burst, 1)
            print(f"  tile crossings ({len(crossings)}), added within {a.crossing_window:g} s "
                  "(used = live heap + app GPU, MB; far plants meshes before -> after):", flush=True)
            for c in crossings:
                print(f"    {c['t']:7.1f} s  {c['from']} -> {c['to']}  used {c['used_mb']:+6.1f}  wasm {c['wasm_mb']:+6.1f}  "
                      f"heap {c['heap_mb']:+6.1f} (peak {c['heap_peak_mb']:+6.1f})  gpu {c['gpu_mb']:+6.1f}  "
                      f"far {c['far_meshes'][0]} -> {c['far_meshes'][1]} ({c['far_mb'][0]} -> {c['far_mb'][1]} MB)  "
                      f"near {c['near_mb'][0]} -> {c['near_mb'][1]}  ground {c['ground_mb'][0]} -> {c['ground_mb'][1]}  "
                      f"entities {c['entities'][0]} -> {c['entities'][1]}  meshed tiles {c['tiles_meshed'][0]} -> "
                      f"{c['tiles_meshed'][1]}", flush=True)
            print(f"  the biggest burst within {a.crossing_window:g} s: {burst:+.1f} MB", flush=True)
            if a.crossing_budget_mb > 0:
                check("the ride crossed tile borders (else the crossing checks say nothing)", len(crossings) >= 2,
                      len(crossings))
                worst = max((c["used_mb"] for c in crossings), default=0)
                check(f"no tile crossing adds more than {a.crossing_budget_mb:g} MB (live heap + GPU) within "
                      f"{a.crossing_window:g} s", worst <= a.crossing_budget_mb,
                      [(c["t"], c["used_mb"]) for c in crossings][:12])
            if a.far_plants_max > 0:
                most = max((s["far_meshes"] for s in rows), default=0)
                check(f"the far plants never pass {a.far_plants_max} meshes (a crossing swaps, never adds)",
                      most <= a.far_plants_max, [(c["t"], c["far_meshes"]) for c in crossings][:12])
            if a.guard_budget_mb > 0:
                over = [s for s in ride if s["heap_mb"] + s["app_gpu_mb"] > a.guard_budget_mb]
                said = [x for x in lines if "memory guard:" in x]
                check(f"the memory guard holds its budget of {a.guard_budget_mb:g} MB (live heap + GPU), "
                      "and says so whenever it would not",
                      not over or any("over its budget" in x or "no tiles ahead" in x for x in said),
                      {"over": [(s["t"], s["heap_mb"], s["app_gpu_mb"]) for s in over][:10], "guard": said[-6:]})
                summary["guard_lines"] = said
            summary["ok"] = all(c["ok"] for c in checks)
        except Exception as e:  # noqa: BLE001
            summary["error"] = repr(e)
            print("ERROR", repr(e))
        finally:
            try:
                browser.close()
            except Exception:  # noqa: BLE001
                pass
            if httpd:
                httpd.shutdown()
            if server:
                server.kill()
    summary.update({"checks": checks, "timeline": timeline, "navigations": navigations, "crashes": crashes})
    with open(base + ".log", "w") as f:
        f.write("\n".join(lines) + "\n")
    with open(base + ".json", "w") as f:
        json.dump(summary, f, indent=2)
    failed = [c for c in checks if not c["ok"]]
    print(f"{len(checks) - len(failed)} of {len(checks)} checks passed; {base}.json")
    sys.exit(0 if summary["ok"] and checks else 1)


if __name__ == "__main__":
    main()
