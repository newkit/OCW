#!/usr/bin/env python3
"""The browser's material library on a phone's screen, flat and textured
(spec 4.6 *The browser's texture set*).

    make materials-web web && scripts/material-web-shots.py
        [--engine webkit|chromium] [--only GLOB,...] [--materials on]
        [--size 402x874] [--out DIR] [--frames SECONDS] [--memory phone]
        [--no-landscape] [--dir target/web] [--gpu webgl2] [--table FILE.ktx2]

Rides every scene of scripts/material-web-shots.json twice at Low
in the phone's memory mode: with `materials=off` (the flat colours of
before) and with `--materials`; saves SCENE-{flat,textured}[-land].jpg from
the same place, camera, time and rider, and OUT/report.json: the format
that was chosen, its MB, the page's memory, the texture units of its shader programs, and with `--frames` the frame
times (requestAnimationFrame; Chromium without its frame rate limit).

With --table the pair is another one: "Vivid color mode" at 0 % and the same
with a graded tonemapper table (`look.table`; `--table vivid`: the game's own, spec 11.4.5 *Looks in the app*),
SCENE-{today,table}.jpg, both with `--materials`.

webkit: Playwright's WebKit as an iPhone (`make deps-webkit`; on a Mac with
Apple's GPU, whose ASTC an iPhone has too). chromium: the pinned headless
Chromium on the machine's GPU. Exits 1 when a page reported an error or the
textures did not come. The places are on the published
earth (scripts/earth_place.py).
"""
import argparse
import fnmatch
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import threading
import time
import urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import earth_place  # noqa: E402
import web_browser  # noqa: E402

VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
ROOTS = os.path.join(HERE, "../crates/ocw-worldstore/keys/preview-roots.json")
# The texture units each shader program uses (WebGL 2 guarantees 16 per
# fragment shader): its active samplers, by their names in the shader.
PROGRAMS_JS = """
(() => {
  const P = WebGL2RenderingContext.prototype, link = P.linkProgram, seen = window.__programs = [];
  P.linkProgram = function (p) { seen.push([this, p]); return link.call(this, p); };
  window.__samplers = () => {
    const T = new Set([0x8B5E, 0x8B5F, 0x8B60, 0x8B62, 0x8DC1, 0x8DC4, 0x8DC5, 0x8DCA, 0x8DCB, 0x8DCC, 0x8DCF, 0x8DD2, 0x8DD3, 0x8DD4, 0x8DD7]);
    const out = {}; let limit = 0;
    for (const [gl, p] of seen) {
      if (!gl.isProgram(p) || !gl.getProgramParameter(p, gl.LINK_STATUS)) continue;
      limit = gl.getParameter(gl.MAX_TEXTURE_IMAGE_UNITS);
      const names = [];
      for (let i = 0; i < gl.getProgramParameter(p, gl.ACTIVE_UNIFORMS); i++) {
        const u = gl.getActiveUniform(p, i);
        if (T.has(u.type)) for (let k = 0; k < u.size; k++) names.push(u.name);
      }
      if (names.length) out[names.sort().join(" ")] = names.length;
    }
    return {limit, programs: Object.entries(out).sort((a, b) => b[1] - a[1]).slice(0, 12)};
  };
})();"""
# Made-up riders (names only: signed out, the browser app gives every rider
# the plain default look, spec 14 Phase 10 Q5).
RIDERS = {"ada": "Ada Rider", "bea": "Bea Climber", "cy": "Cy Paceline", "dee": "Dee Sprinter"}
FRAMES_JS = """(s) => new Promise((done) => {
  const t = []; let last = performance.now(); const end = last + s * 1000;
  const f = () => { const n = performance.now(); t.push(n - last); last = n;
    if (n < end) requestAnimationFrame(f); else { t.sort((a, b) => a - b);
      const at = (q) => Math.round(t[Math.floor(q * (t.length - 1))] * 100) / 100;
      done({n: t.length, mean: Math.round(t.reduce((a, b) => a + b, 0) / t.length * 100) / 100,
            p50: at(0.5), p95: at(0.95), p99: at(0.99)}); } };
  requestAnimationFrame(f); })"""


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def playwright():
    try:
        from playwright.sync_api import sync_playwright
        return sync_playwright
    except ImportError:
        py = os.path.join(VENV, "bin", "python")
        if os.environ.get("OCW_PLAYWRIGHT_REEXEC") or not os.path.exists(py):
            sys.exit("material-web-shots: no Playwright here – run `make deps-webkit` first")
        env = dict(os.environ, OCW_PLAYWRIGHT_REEXEC="1")
        sys.exit(subprocess.call([py, os.path.abspath(sys.argv[0]), *sys.argv[1:]], env=env))


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--engine", default="webkit", choices=["webkit", "chromium"])
    p.add_argument("--only", default="*")
    p.add_argument("--materials", default="on", help="the page option of the textured run")
    p.add_argument("--size", default="402x874")
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/material-web")
    p.add_argument("--frames", type=float, default=0.0)
    p.add_argument("--memory", default="phone")
    p.add_argument("--gpu", default="webgl2", choices=["webgl2", "webgpu"], help="webgpu: chromium only")
    p.add_argument("--quality", default="low")
    p.add_argument("--no-landscape", action="store_true")
    p.add_argument("--settle", type=float, default=15.0)
    p.add_argument("--table", metavar="FILE.ktx2|vivid", help="\"Vivid color mode\" at 0 %% against this colour table (vivid: the game's own)")
    a = p.parse_args()
    states = [("flat", "off"), ("textured", a.materials)]
    if a.table:
        states = [("today", a.materials), ("table", a.materials)]
    if a.table and a.table != "vivid":
        os.makedirs(os.path.join(a.dir, "looks"), exist_ok=True)
        shutil.copy(a.table, os.path.join(a.dir, "looks", "table.ktx2"))
    sync_playwright = playwright()
    ios = load("test_web_ios", "test-web-ios.py")
    with open(os.path.join(HERE, "material-web-shots.json")) as f:
        conf = json.load(f)
    with open(ROOTS) as f:
        root_key = re.search(r'"public_key"\s*:\s*"([0-9a-fA-F]{64})"', f.read()).group(1)
    scenes = [s for s in conf["scenes"] if any(fnmatch.fnmatch(s["name"], g) for g in a.only.split(","))]
    os.makedirs(a.out, exist_ok=True)
    httpd = ios.web_serve().server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    root = f"http://127.0.0.1:{httpd.server_address[1]}/"
    w, h = (int(v) for v in a.size.split("x"))
    report, failed = [], False
    with sync_playwright() as pw:
        if a.engine == "webkit":
            browser = web_browser.mute_browser(pw.webkit.launch())
        else:
            browser = web_browser.mute_browser(pw.chromium.launch(
                executable_path=web_browser.find(), env=web_browser.browser_env(),
                args=["--ignore-gpu-blocklist", "--enable-gpu-rasterization", "--use-angle=vulkan",
                      "--enable-features=Vulkan", "--enable-unsafe-webgpu", "--disable-frame-rate-limit", "--disable-gpu-vsync",
                      *web_browser.MUTE_FLAGS]))
        device = {k: v for k, v in pw.devices["iPhone 15"].items() if k != "default_browser_type"}
        device.update(viewport={"width": w, "height": h}, screen={"width": w, "height": h})
        for s in scenes:
            for state, option in states:
                ctx = browser.new_context(**device)
                ctx.add_init_script(ios.GL_TRACK)
                ctx.add_init_script(PROGRAMS_JS)
                pg = ctx.new_page()
                lines = []
                pg.on("console", lambda m, lines=lines: lines.append(f"{m.type}: {m.text[:600]}"))
                pg.on("pageerror", lambda e, lines=lines: lines.append(f"PAGEERROR {e}"))
                q = {"gpu": a.gpu, "quality": a.quality, "memory": a.memory, "bots": 0, "power": 0,
                     "world": earth_place.world(s["world"], s.get("near"), s.get("route")), "trust-root": root_key, "materials": option,
                     "name": RIDERS[s["rider"]]}
                q.update({"route": s["route"]} if "route" in s else {"free": 1, "near": s["near"]})
                pg.goto(root + "?" + urllib.parse.urlencode(q))

                def read():
                    try:
                        return {"heap": None, "gl": None, "canvas": None, **json.loads(pg.evaluate(ios.STATE_JS))}
                    except Exception:  # noqa: BLE001  (the module is still loading)
                        return {"heap": None, "gl": None, "canvas": None, "status": "loading"}

                def until(ok, longest):
                    end = time.time() + longest
                    while time.time() < end:
                        pg.wait_for_timeout(500)
                        if ok(read()):
                            return True
                    return False

                def commands(cmds):
                    for c in cmds:
                        pg.evaluate("(c) => window.ocw.console(c)", c)

                riding = until(lambda st: (st.get("frames") or 0) > 30 and not st.get("status"), 240)
                commands(["view auto off", "traffic road off", "traffic air off", "hud off", "weather clear",
                          *s["commands"], "time pause"])
                # The road, the ground, the houses and the gear.
                want = 4 if option != "off" else 0
                have = until(lambda st: len(((st["heap"] or {}).get("materials") or {}).get("packs") or []) >= want, 120)
                until(lambda st: not (st["heap"] or {}).get("tiles_in_flight"), 60)
                if state == "today":
                    commands(["look.vivid 0"])
                if state == "table" and a.table != "vivid":
                    commands(["look.table looks/table.ktx2"])
                # (A key: the sound hint goes.) Back to the start of the ride,
                # whatever the bike rolled while the page was loading.
                pg.keyboard.press("Shift")
                pg.wait_for_timeout(int(a.settle * 1000))
                def place():
                    """Brakes to a stop (a teleport keeps the speed), then
                    back to the start; where the rider is then (m)."""
                    commands(["key.hold Down on"])
                    last, end = None, time.time() + 15
                    while time.time() < end:
                        pg.wait_for_timeout(300)
                        now = json.loads(pg.evaluate("window.ocw.netStats()")).get("distance_m") or 0
                        if last is not None and now - last < 0.02:
                            break
                        last = now
                    commands(["key.hold Down off", "teleport 0.02"])
                    pg.wait_for_timeout(700)
                    return round(json.loads(pg.evaluate("window.ocw.netStats()")).get("distance_m") or 0, 1)

                at = [place()]
                st = read()
                heap = st["heap"] or {}
                r = {"scene": s["name"], "state": state, "riding": riding, "textures": have,
                     "materials": heap.get("materials"), "guard": heap.get("guard"), "canvas": st["canvas"],
                     "mb": {k: round((heap.get(k) or 0) / 1e6, 1) for k in
                            ("wasm", "live", "gpu_buffers", "gpu_textures")}, "gl": st["gl"],
                     "distance_m": at,
                     "errors": [x for x in lines if re.search(r"PAGEERROR|panicked|wgpu error|Validation|INVALID_", x) and "openid-configuration" not in x][:5]}
                r["samplers"] = pg.evaluate("window.__samplers()")
                if r["samplers"]["programs"] and r["samplers"]["programs"][0][1] > 16:
                    r["errors"].append("a shader program uses more than 16 texture units")
                pg.screenshot(path=os.path.join(a.out, f"{s['name']}-{state}.jpg"), type="jpeg", quality=92)
                if a.frames:
                    r["frames"] = pg.evaluate(FRAMES_JS, a.frames)
                if not a.no_landscape:
                    pg.set_viewport_size({"width": h, "height": w})
                    pg.wait_for_timeout(2000)
                    r["distance_m"].append(place())
                    pg.screenshot(path=os.path.join(a.out, f"{s['name']}-{state}-land.jpg"), type="jpeg", quality=92)
                with open(os.path.join(a.out, f"{s['name']}-{state}.log"), "w") as f:
                    f.write("\n".join(lines) + "\n")
                if state == "table" and not any("table looks/table.ktx2 at 100 %" in x for x in lines):
                    r["errors"].append("the colour table did not load")
                if state == states[0][0]:
                    flat_at = r["distance_m"]
                elif any(abs(x - y) > 1.0 for x, y in zip(flat_at, r["distance_m"])):
                    r["errors"].append(f"not the same place: {flat_at} and {r['distance_m']} m")
                failed |= bool(r["errors"]) or not riding or not have
                report.append(r)
                print(json.dumps(r), flush=True)
                ctx.close()
        browser.close()
    httpd.shutdown()
    with open(os.path.join(a.out, "report.json"), "w") as f:
        json.dump(report, f, indent=1)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
