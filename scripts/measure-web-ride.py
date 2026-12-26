#!/usr/bin/env python3
"""A phone's ride in the browser app, measured from outside (spec 14 Phase
10, 10G *The log's own cost*): what the operating system counts for
WebKit's processes, the frames, and what the page log costs.

    scripts/measure-web-ride.py --out DIR [--site https://HOST/ride/ | --dir target/web]
        --query 'world=…&route=…&quality=low&memory=minimal' [--minutes 5.5]
        [--variant as-is|no-save|no-reports] [--menu-at S --menu-for S]
        [--label NAME] [--every 10]

Playwright's WebKit as the reporting iPhone (430 x 731 at 3, touch, Firefox
for iOS's user agent; WebGL 2). Every --every seconds a row: the frames
drawn since the last one (frames per second, the 50th / 95th percentile and
the longest frame), the time spent in the log's saves (JSON.stringify of
the record and sessionStorage.setItem) with the characters written, the
app's own counters (window.ocw.heap()), and the memory of WebKit's web
content, GPU and network processes – on the Mac the physical footprint
(`footprint`, what iOS kills a page for) with its biggest categories, on
Linux the RSS.

Variants change the page from outside, so they work on a published build:
no-save drops the log's writes, no-reports the app's 2 s report lines
before they reach the log. --menu-at opens the ride's menu for --menu-for
seconds. Several runs may go in parallel (their processes are told apart
by when they start; the start is under a lock) – frame times only count
from a run that was alone.

  DIR/<label>.json   the rows and a summary
  DIR/<label>.log    the console

Needs `make deps-webkit`. Exits 0 when the ride ran to its end.
"""
import argparse
import fcntl
import json
import os
import re
import subprocess
import sys
import threading
import time

from web_browser import mute_browser  # noqa: E402  (no sound: spec 11.4)

HERE = os.path.dirname(os.path.abspath(__file__))
VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
UA = ("Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15 "
      "(KHTML, like Gecko) FxiOS/157.1 Mobile/15E148 Safari/604.1")

# The app's 2 s reports (their first words).
REPORTS = ("world streaming: ", "world ecs: ", "gpu meshes by kind: ", "draws: ", "entities: ",
           "local server running", "remote server running")

PROBE = """
(() => {
  const m = window.__m = {frames: [], last: 0, saves: 0, save_ms: 0, save_max: 0, save_chars: 0, str_ms: 0, keys: {}};
  const tick = (t) => { if (m.last) m.frames.push(t - m.last); m.last = t; requestAnimationFrame(tick); };
  requestAnimationFrame(tick);
  const variant = "%s", reports = %s;
  const set = Storage.prototype.setItem;
  Storage.prototype.setItem = function (k, v) {
    const log = String(k).indexOf("ocw.log.") === 0;
    if (variant === "no-save" && log) return;
    const t = performance.now();
    try { return set.call(this, k, v); } finally {
      if (log) {
        const d = performance.now() - t, o = m.keys[k] || (m.keys[k] = {n: 0, ms: 0, chars: 0});
        o.n++; o.ms += d; o.chars += String(v).length;
        m.saves++; m.save_ms += d; m.save_max = Math.max(m.save_max, d); m.save_chars += String(v).length;
      }
    }
  };
  const str = JSON.stringify;
  JSON.stringify = function (v, ...a) {
    const mine = v && typeof v === "object" && Array.isArray(v.lines) && v.started;
    if (!mine) return str.call(this, v, ...a);
    if (variant === "no-save") return "{}";
    const t = performance.now(), s = str.call(this, v, ...a), d = performance.now() - t;
    m.str_ms += d;
    return s;
  };
  if (variant === "no-reports") {
    for (const k of ["log", "info"]) {
      let f = console[k];
      Object.defineProperty(console, k, {configurable: true, get: () => f, set: (g) => {
        f = function (...a) { if (a.some((x) => typeof x === "string" && reports.some((r) => x.indexOf(r) >= 0))) return; return g.apply(this, a); };
      }});
    }
  }
  window.__take = () => {
    const f = m.frames.slice().sort((a, b) => a - b), n = f.length, sum = f.reduce((a, b) => a + b, 0);
    const q = (p) => n ? Math.round(f[Math.min(n - 1, Math.floor(n * p))] * 10) / 10 : null;
    const out = {rate: sum ? Math.round(n / sum * 10000) / 10 : 0, p50: q(0.5), p95: q(0.95), max: q(0.9999),
      long: f.filter((x) => x > 50).length, saves: m.saves, set_ms: m.save_ms, set_max: m.save_max, str_ms: m.str_ms,
      save_chars: m.save_chars, keys: m.keys};
    m.frames = []; m.saves = 0; m.save_ms = 0; m.save_max = 0; m.str_ms = 0; m.save_chars = 0; m.keys = {};
    try { out.heap = JSON.parse(window.ocw.heap()); } catch (e) { out.heap = null; }
    try { out.lines = window.ocwLog.lines().length; } catch (e) { out.lines = null; }
    out.app_frames = window.ocwFrames || 0;
    let chars = 0;
    try { for (let i = 0; i < sessionStorage.length; i++) { const k = sessionStorage.key(i); if (k.indexOf("ocw.log.") === 0) chars += sessionStorage.getItem(k).length; } } catch (e) {}
    out.stored_chars = chars;
    return JSON.stringify(out);
  };
})();
"""


# --gl: which WebGL buffers are written how often, and the big textures.
GL_CALLS = """
(() => {
  const P = WebGL2RenderingContext.prototype, bound = new Map(), info = new Map(), tex = new Map(), calls = {};
  let ids = 0, unit = 0;
  const at = (t) => { const b = bound.get(t); if (!b) return null; if (!info.has(b)) info.set(b, {id: ++ids, size: 0, target: t, data: 0, sub: 0, bytes: 0, from: 0, into: 0}); return info.get(b); };
  const wrap = (name, f) => { const o = P[name]; P[name] = function (...a) { try { calls[name] = (calls[name] || 0) + 1; f.apply(this, a); } catch (e) {} return o.apply(this, a); }; };
  wrap("bindBuffer", (t, b) => bound.set(t, b));
  wrap("bindBufferBase", (t, i, b) => bound.set(t, b));
  wrap("bindBufferRange", (t, i, b) => bound.set(t, b));
  wrap("bufferData", (t, d) => { const i = at(t); if (i) { i.size = typeof d === "number" ? d : d ? d.byteLength : 0; i.data++; } });
  wrap("bufferSubData", (t, o, d, s, n) => { const i = at(t); if (i) { i.sub++; i.bytes += n || d.byteLength; } });
  wrap("copyBufferSubData", (r, w, ro, wo, n) => { const a = at(r), b = at(w); if (a) a.from++; if (b) { b.into++; b.bytes += n; } });
  wrap("deleteBuffer", (b) => info.delete(b));
  wrap("createBuffer", () => {}); wrap("createTexture", () => {}); wrap("deleteTexture", () => {});
  wrap("texStorage2D", (t, l, f, w, h) => { const k = f.toString(16) + " " + w + "x" + h + " l" + l; tex.set(k, (tex.get(k) || 0) + 1); });
  wrap("texStorage3D", (t, l, f, w, h, d) => { const k = f.toString(16) + " " + w + "x" + h + "x" + d + " l" + l; tex.set(k, (tex.get(k) || 0) + 1); });
  wrap("renderbufferStorage", (t, f, w, h) => { const k = "rb " + f.toString(16) + " " + w + "x" + h; tex.set(k, (tex.get(k) || 0) + 1); });
  for (const n of ["texSubImage2D", "texSubImage3D", "drawElements", "drawElementsInstanced", "drawArrays", "drawArraysInstanced", "clientWaitSync", "readPixels", "flush", "finish", "fenceSync", "bindFramebuffer", "bindVertexArray"]) wrap(n, () => {});
  window.__gl = (reset) => { const all = [...info.values()], out = {calls: Object.assign({}, calls), buffers: all.length,
      big: all.filter((i) => i.size > 1 << 19).map((i) => Object.assign({}, i)), busy: all.slice().sort((a, b) => b.sub + b.into - a.sub - a.into).slice(0, 25).map((i) => Object.assign({}, i)), tex: [...tex]};
    if (reset) { for (const k in calls) delete calls[k]; for (const i of all) i.data = i.sub = i.bytes = i.from = i.into = 0; tex.clear(); } return JSON.stringify(out); };
})();
"""


# --provoking first|last: the provoking vertex from outside (10G *The
# index slab*), whatever the page itself chooses.
PROVOKING = """
(() => {
  const first = %s, get = HTMLCanvasElement.prototype.getContext;
  HTMLCanvasElement.prototype.getContext = function (type, ...a) {
    const gl = get.call(this, type, ...a);
    if (gl && type === "webgl2" && !gl.__pv) {
      gl.__pv = true;
      const e = gl.getExtension("WEBGL_provoking_vertex");
      console.log("measure: WEBGL_provoking_vertex " + (e ? "there" : "missing"));
      if (e) { e.provokingVertexWEBGL(first ? e.FIRST_VERTEX_CONVENTION_WEBGL : e.LAST_VERTEX_CONVENTION_WEBGL);
        const o = gl.getExtension.bind(gl); gl.getExtension = (n) => n === "WEBGL_provoking_vertex" ? null : o(n); }
    }
    return gl;
  };
})();
"""


def webkit_pids():
    """{pid: kind} of every Playwright WebKit process of this user."""
    out = {}
    for line in subprocess.run(["ps", "-axo", "pid=,command="], capture_output=True, text=True).stdout.splitlines():
        pid, _, cmd = line.strip().partition(" ")
        if "webkit" not in cmd.lower() or "ms-playwright" not in cmd:
            continue
        kind = ("web" if "WebContent" in cmd or "WebProcess" in cmd else
                "gpu" if re.search(r"WebKit\.GPU|GPUProcess", cmd) else
                "network" if "Networking" in cmd or "NetworkProcess" in cmd else None)
        if kind:
            out[int(pid)] = kind
    return out


UNIT = {"B": 1 / 1048576, "KB": 1 / 1024, "MB": 1, "GB": 1024}


def footprint(pid):
    """(MB, {category: dirty MB}) of one process (macOS `footprint`)."""
    r = subprocess.run(["footprint", str(pid)], capture_output=True, text=True).stdout
    m = re.search(r"Footprint: ([\d.]+) ([KMG]?B)", r)
    if not m:
        return None, {}
    cats = {}
    for line in r.splitlines():
        c = re.match(r"\s*([\d.]+) ([KMG]?B)\s+[\d.]+ [KMG]?B\s+[\d.]+ [KMG]?B\s+\d+\s+(.+?)\s*$", line)
        if c and c[3] != "TOTAL":
            cats[c[3]] = round(float(c[1]) * UNIT[c[2]], 1)
    return round(float(m[1]) * UNIT[m[2]], 1), {k: v for k, v in cats.items() if v >= 1}


def cpu_s(pid):
    """The processor seconds a process has used (`ps`, [[dd-]hh:]mm:ss)."""
    t = subprocess.run(["ps", "-o", "time=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    days, _, t = t.rpartition("-")
    s = 0.0
    for x in t.split(":") if t else []:
        s = s * 60 + float(x)
    return s + 86400 * int(days or 0)


def rss(pid):
    try:
        with open(f"/proc/{pid}/status") as f:
            return round(next(int(x.split()[1]) for x in f if x.startswith("VmRSS:")) / 1024, 1), {}
    except (OSError, StopIteration):
        return None, {}


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--out", required=True)
    p.add_argument("--site", default=None)
    p.add_argument("--dir", default="target/web")
    p.add_argument("--query", required=True)
    p.add_argument("--minutes", type=float, default=5.5)
    p.add_argument("--variant", choices=("as-is", "no-save", "no-reports"), default="as-is")
    p.add_argument("--menu-at", type=float, default=0)
    p.add_argument("--menu-for", type=float, default=30)
    p.add_argument("--label", default="ride")
    p.add_argument("--regions", action="store_true", help="macOS: vmmap of the processes at the end (<label>-<process>.vmmap)")
    p.add_argument("--gl", action="store_true", help="count the WebGL calls (<label>-gl.json: at the start, and of the last interval)")
    p.add_argument("--provoking", choices=("first", "last"), default=None, help="set WebGL's provoking vertex from outside")
    p.add_argument("--every", type=float, default=10)
    a = p.parse_args()
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        py = os.path.join(VENV, "bin", "python")
        if os.environ.get("OCW_PLAYWRIGHT_REEXEC") or not os.path.exists(py):
            print("measure-web-ride: no Playwright here – run `make deps-webkit`", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]],
                                 env=dict(os.environ, OCW_PLAYWRIGHT_REEXEC="1")))
    os.makedirs(a.out, exist_ok=True)
    if a.site:
        root = a.site.rstrip("/") + "/"
    else:
        import importlib.util
        spec = importlib.util.spec_from_file_location("web_serve", os.path.join(HERE, "web-serve.py"))
        ws = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(ws)
        httpd = ws.server(a.dir, stats={})
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        root = f"http://127.0.0.1:{httpd.server_address[1]}/"
    mac = sys.platform == "darwin"
    size = footprint if mac else rss
    rows, lines, dead = [], [], []
    with sync_playwright() as pw:
        lock = open(os.path.join(a.out, ".start.lock"), "w")
        fcntl.flock(lock, fcntl.LOCK_EX)
        before = set(webkit_pids())
        browser = mute_browser(pw.webkit.launch())
        ctx = browser.new_context(viewport={"width": 430, "height": 731}, screen={"width": 430, "height": 932},
                                  device_scale_factor=3, is_mobile=True, has_touch=True, user_agent=UA, locale="en-GB")
        ctx.add_init_script(PROBE % (a.variant, json.dumps(REPORTS)))
        if a.gl:
            ctx.add_init_script(GL_CALLS)
        if a.provoking:
            ctx.add_init_script(PROVOKING % json.dumps(a.provoking == "first"))
        pg = ctx.new_page()
        t0 = time.time()
        pg.on("console", lambda m: lines.append(f"{time.time() - t0:8.2f} {m.text[:4000]}"))
        pg.on("crash", lambda _p: dead.append(time.time() - t0))
        pg.goto(root + "?" + a.query)
        time.sleep(3)
        mine = {k: v for k, v in webkit_pids().items() if k not in before}
        fcntl.flock(lock, fcntl.LOCK_UN)
        pg.wait_for_function("() => window.ocw && window.ocwFrames > 20 && document.getElementById('ocw-status').hidden",
                             timeout=240000)
        ready = time.time()
        print(f"{a.label}: riding after {ready - t0:.1f} s, processes {mine}", flush=True)
        pg.evaluate("window.__take()")
        cpu = {pid: (time.time(), cpu_s(pid)) for pid in mine}
        gl = [json.loads(pg.evaluate("window.__gl(true)"))] if a.gl else []
        menu = 0
        while time.time() - ready < a.minutes * 60 and not dead:
            pg.wait_for_timeout(int(a.every * 1000))
            t = time.time() - ready
            if a.menu_at and menu == 0 and t >= a.menu_at:
                pg.evaluate("window.ocw.console('menu')")
                menu = 1
            elif menu == 1 and t >= a.menu_at + a.menu_for:
                pg.evaluate("window.ocw.console('menu')")
                menu = 2
            s = json.loads(pg.evaluate("window.__take()"))
            if a.gl:
                gl = gl[:1] + [dict(json.loads(pg.evaluate("window.__gl(true)")), seconds=a.every, rate=s["rate"])]
            h = s.pop("heap") or {}
            mb = lambda k: round((h.get(k) or 0) / 1048576, 1)  # noqa: E731
            row = dict(t=round(t, 1), menu=menu == 1, wasm=mb("wasm"), live=mb("live"), gpu_buffers=mb("gpu_buffers"),
                       gpu_textures=mb("gpu_textures"), rider=h.get("rider"), **s)
            for pid, kind in mine.items():
                total, cats = size(pid)
                at, used = time.time(), cpu_s(pid)
                share = 100 * (used - cpu[pid][1]) / max(at - cpu[pid][0], 0.1)
                cpu[pid] = (at, used)
                row.setdefault("cpu", {})[kind] = round(row.get("cpu", {}).get(kind, 0) + share)
                if total is not None:
                    row[kind] = round(row.get(kind, 0) + total, 1)
                    row.setdefault("cats", {})[kind] = cats
            rows.append(row)
            print(f"{a.label:14s} {row['t']:6.1f} s  {s['rate']:5.1f}/s p50 {s['p50']} p95 {s['p95']} max {s['max']}  "
                  f"save {s['set_ms'] + s['str_ms']:.1f} ms/{s['saves']} {s['save_chars'] // 1000}k stored {s['stored_chars'] // 1000}k  "
                  f"wasm {row['wasm']} live {row['live']} gpu {row['gpu_buffers']}+{row['gpu_textures']}  "
                  f"OS web {row.get('web')} gpu {row.get('gpu')} net {row.get('network')}  "
                  f"cpu {row.get('cpu')}", flush=True)
        if a.gl:
            with open(os.path.join(a.out, f"{a.label}-gl.json"), "w") as f:
                json.dump(gl, f, indent=1)
        if a.regions and not dead:
            # The GPU process's memory regions (macOS vmmap): what sizes the
            # driver holds.
            for pid, kind in mine.items():
                with open(os.path.join(a.out, f"{a.label}-{kind}.vmmap"), "w") as f:
                    f.write(subprocess.run(["vmmap", str(pid)], capture_output=True, text=True).stdout)
        if not dead:
            pg.screenshot(path=os.path.join(a.out, f"{a.label}-end.png"))
        browser.close()
    with open(os.path.join(a.out, f"{a.label}.json"), "w") as f:
        json.dump({"query": a.query, "root": root, "variant": a.variant, "dead": dead, "rows": rows}, f, indent=1)
    with open(os.path.join(a.out, f"{a.label}.log"), "w") as f:
        f.write("\n".join(lines) + "\n")
    print(f"{a.label}: {'DIED at %.0f s' % dead[0] if dead else 'rode to the end'}")
    sys.exit(1 if dead else 0)


if __name__ == "__main__":
    main()
