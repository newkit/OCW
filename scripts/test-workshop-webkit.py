#!/usr/bin/env python3
"""The dressing room in Safari's engine, watched for a minute (spec 14
Phase 10, 10G *Safari and small SIMD functions*): `make test-workshop-webkit`
on a Mac with Apple silicon (after `make workshop-web`; the fault lies in
WebKit's compiler for ARM, a Linux machine does not have it).

Each run opens the workshop app at an iPhone's size (WebGL 2) in a fresh
browser, goes to the mirror and compares the drawn picture and the number of
draws twice a second with those after the first seconds: the rider stands
still there, so a picture that changes in large parts, or a fifth of the
draws gone, and stays so has lost something (in 0.2.18 after 6 to 30 s the
rider's head, arms and legs and the floor; in a desktop window the rider in
the mirror and the floor there: `--desktop`).

`--soon` lets WebKit optimise the app's code ten times sooner: the fault
shows within seconds. `make` does all: `--runs` plain runs of a minute, one
such run and one such run in a desktop window. Pictures, the numbers (`summary.json`) and `index.md` rows go
to OUT/. Exits 0 when every run's rider stayed whole.
"""

import argparse
import datetime
import importlib.util
import json
import math
import os
import platform
import subprocess
import sys
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
# The share of the picture's points that may differ from the reference for
# this many looks in a row (the rider breathes and sways a little: under
# 5 %; without limbs and floor: 30 % and more).
LOST_SHARE, LOST_LOOKS = 0.15, 4
# The share of the first draws that must stay (0.2.18: 187 -> 135 on the
# phone, 225 -> 121 in a desktop window; whole: 233 to 235).
DRAWS_LEFT = 0.8
# Also catch parts missing before the first sample. The Clothes panel
# replaced the hotspot mirror. Four intact phone runs on WebKit 26.4 each
# drew 118 calls per frame (desktop 191). Keep 90% on the phone and the
# existing desktop minimum, in addition to the picture and floor checks.
DRAWS_MIN = (math.ceil(118 * 0.9), 180)
# How bright the lowest fifth is (0 - 255, the lit floor: 70, black: 25).
FLOOR = 45
DESKTOP = {"viewport": {"width": 1440, "height": 900}}
# Per run another made-up rider (CLAUDE.md: vary the riders).
RIDERS = [
    ("Ada Rider", "road", "chevrons", "a", "#1565C0"), ("Bea Climber", "tt", "sash", "b", "#AD1457"),
    ("Cleo Sprinter", "road", "plain", "c", "#2E7D32"), ("Dana Rouleur", "tt", "chevrons", "a", "#F9A825"),
    ("Eli Puncheur", "road", "sash", "b", "#6A1B9A"), ("Fay Grimpeur", "tt", "plain", "c", "#00838F"),
]
# The drawn picture as a coarse grid, read in the frame that drew it, and
# how long a frame's work takes.
WATCH = """(() => {
  const w = window.ocwWatch = {frames: 0, grid: null, ms: [], draws: 0};
  const P = WebGL2RenderingContext.prototype;
  let n = 0, most = 0, last = 0;
  for (const k of ["drawElementsInstanced", "drawArraysInstanced", "drawElements", "drawArrays"]) {
    const draw = P[k];
    P[k] = function (...a) { w.gl = this; n++; return draw.apply(this, a); };
  }
  const raf = window.requestAnimationFrame;
  window.requestAnimationFrame = (f) => raf.call(window, (t) => {
    n = 0;
    const t0 = performance.now(), r = f(t);
    // Other scripts and Playwright have callbacks too. Only count and
    // read a frame in which the app actually drew the scene.
    if (!n) return r;
    most = Math.max(most, n);
    w.ms.push(performance.now() - t0); if (w.ms.length > 600) w.ms.shift();
    w.frames++;
    if (t0 - last >= 450) {
      last = t0;
      const gl = w.gl, W = gl.drawingBufferWidth, H = gl.drawingBufferHeight;
      const was = gl.getParameter(gl.READ_FRAMEBUFFER_BINDING), all = new Uint8Array(4 * W * H), grid = [];
      gl.bindFramebuffer(gl.READ_FRAMEBUFFER, null);
      gl.readPixels(0, 0, W, H, gl.RGBA, gl.UNSIGNED_BYTE, all);
      gl.bindFramebuffer(gl.READ_FRAMEBUFFER, was);
      for (let y = 0; y < 50; y++) for (let x = 0; x < 30; x++) {
        const i = 4 * (Math.floor((49.5 - y) / 50 * H) * W + Math.floor((x + 0.5) / 30 * W));
        grid.push(Math.round((all[i] + all[i + 1] + all[i + 2]) / 3));
      }
      w.grid = grid; w.at = w.frames; w.draws = most; most = 0;
    }
    return r;
  });
})();"""


def changed(a, b, by=18):
    """The share of the points whose brightness differs by more than `by`."""
    return sum(abs(x - y) > by for x, y in zip(a, b)) / len(a)


def scene_grid(grid, desktop):
    """In portrait the 3D view occupies the top 38% (workshop_page::UPRIGHT_TOP).

    The rest of the 30 by 50 grid shows the controls. Including those rows
    measures the panel background as the floor and dilutes changes to the rider.
    """
    return grid if desktop else grid[:30 * 19]


def floor(grid):
    """The median brightness of the picture's lowest fifth."""
    low = sorted(grid[len(grid) * 4 // 5:])
    return low[len(low) // 2]


class Watcher:
    """Tells from the looks whether the scene lost something."""

    def __init__(self, reference, draws):
        self.reference, self.row, self.shares = reference, 0, []
        self.draws = [draws]

    def look(self, grid, draws):
        """True once the picture has been another one, or drawn with far
        fewer draws, for LOST_LOOKS."""
        self.shares.append(changed(self.reference, grid))
        self.draws.append(draws)
        less = draws < DRAWS_LEFT * self.draws[0]
        self.row = self.row + 1 if less or self.shares[-1] > LOST_SHARE else 0
        return self.row >= LOST_LOOKS

    def enough(self):
        """A stalled browser can leave one perfect picture on screen."""
        return len(self.shares) >= LOST_LOOKS


def run(pw, mute_browser, url, seconds, soon, desktop, rider, picture):
    env = dict(os.environ)
    if soon:
        for prefix in ("JSC_", "__XPC_JSC_"):
            env[prefix + "thresholdForOMGOptimizeAfterWarmUp"] = "5000"
    browser = mute_browser(pw.webkit.launch(env=env))
    try:
        ctx = browser.new_context(**(DESKTOP if desktop else pw.devices["iPhone 15"]))
        ctx.route("**/*", lambda r: r.continue_() if r.request.url.startswith(url.split("?")[0]) else r.abort())
        ctx.add_init_script(WATCH)
        pg = ctx.new_page()
        errors = []
        pg.on("pageerror", lambda e: errors.append(str(e)))
        pg.goto(url)
        # (`state` fails until the module has started.)
        pg.wait_for_function("() => { try { return JSON.parse(window.ocw.state()).open; } catch (e) { return false; } }",
                             timeout=300000)

        def console(line, settle):
            pg.evaluate("(l) => window.ocw.console(l)", line)
            pg.wait_for_timeout(settle)

        name, bike, kit, body, jersey = rider
        console(f'riders.add "{name}" --bike {bike} --kit {kit}', 300)
        console(f'riders.select "{name}"', 500)
        console(f"character --body {body}", 300)
        console(f"kit.design --jersey {jersey} --pattern {kit}", 300)
        console("workshop mirror", 3500)
        # A mirror may show the Clothes list or an open page of that tab.
        # Wait for the rider view and its parts before sampling the scene.
        pg.wait_for_function("""name => {
          const s = JSON.parse(window.ocw.state());
          return s.rider?.name === name && ["List(Body)", "Page(Body)"].includes(s.view)
              && s.page?.tab === "Clothes" && s.parts?.length > 0;
        }""", arg=name, timeout=60000)
        # A fresh sample from the mirror, even on a slow software renderer.
        pg.wait_for_function("frame => window.ocwWatch.at > frame",
                             arg=pg.evaluate("window.ocwWatch.frames"), timeout=60000)
        looks = "() => ({grid: window.ocwWatch.grid, at: window.ocwWatch.at, draws: window.ocwWatch.draws, frames: window.ocwWatch.frames})"

        def sample():
            frame = pg.evaluate(looks)
            frame["grid"] = scene_grid(frame["grid"], desktop)
            return frame

        first = sample()
        out = {"rider": name, "soon": soon, "desktop": desktop, "webkit": browser.version, "floor": floor(first["grid"])}
        watcher, at, lost = Watcher(first["grid"], first["draws"]), first["at"], None
        t0 = last = time.monotonic()
        now = first
        while time.monotonic() - t0 < seconds and lost is None:
            pg.wait_for_timeout(500)
            now = sample()
            if now["at"] != at:
                at = now["at"]
                last = time.monotonic()
                if watcher.look(now["grid"], now["draws"]):
                    lost = {"after_s": round(last - t0, 1), "frame": at}
        ms = sorted(pg.evaluate("() => window.ocwWatch.ms"))
        out.update(lost=lost, frames=now["frames"], most_changed=round(max(watcher.shares, default=0), 3),
                   draws=[watcher.draws[0], min(watcher.draws), max(watcher.draws)], floor_at_end=floor(now["grid"]), frame_ms=round(ms[len(ms) // 2], 2), errors=errors[:5])
        # (In a desktop window the lowest fifth is mostly not the floor.)
        dark = not desktop and min(out["floor"], out["floor_at_end"]) < FLOOR
        few = min(watcher.draws) < DRAWS_MIN[desktop]
        out["samples"] = len(watcher.shares)
        out["stalled"] = not watcher.enough() or time.monotonic() - last > 5
        out["ok"] = lost is None and not dark and not few and not errors and not out["stalled"]
        pg.screenshot(path=picture + ".jpg", type="jpeg", quality=88)
        console("workshop.dress character", 4000)
        pg.screenshot(path=picture + "-tiles.jpg", type="jpeg", quality=88)
        return out
    finally:
        browser.close()


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web-workshop")
    p.add_argument("--out", default="test-output/workshop-webkit")
    p.add_argument("--runs", type=int, default=6, help="plain runs")
    p.add_argument("--soon", type=int, default=1, help="runs in which WebKit optimises sooner")
    p.add_argument("--desktop", type=int, default=1, help="such runs in a desktop window")
    p.add_argument("--seconds", type=float, default=60)
    p.add_argument("--label", default="")
    a = p.parse_args()
    if min(a.runs, a.soon, a.desktop) < 0 or a.runs + a.soon + a.desktop == 0:
        p.error("choose non-negative run counts and at least one run")
    if not math.isfinite(a.seconds) or a.seconds < LOST_LOOKS * 0.5:
        p.error(f"the watch needs at least {LOST_LOOKS * 0.5:g} seconds")
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        py = os.path.join(VENV, "bin", "python")
        if not os.path.exists(py) or os.path.realpath(sys.prefix) == os.path.realpath(VENV):
            print("test-workshop-webkit: no Playwright here – run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    from web_browser import mute_browser

    if (platform.system(), platform.machine()) != ("Darwin", "arm64"):
        print("note: not a Mac with Apple silicon – WebKit's fault does not show here", flush=True)
    spec = importlib.util.spec_from_file_location("web_serve", os.path.join(HERE, "web-serve.py"))
    ws = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(ws)
    missing = ws.missing_build(a.dir, ["ocw-gpu.js", "ocw_workshop_webgl2_bg.wasm"])
    if missing:
        sys.exit(missing)
    os.makedirs(a.out, exist_ok=True)
    httpd = ws.server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{httpd.server_address[1]}/?gpu=webgl2&auth=off"
    base = os.path.join(a.out, "-".join(x for x in ("webkit", a.label, datetime.datetime.now().strftime("%Y%m%d-%H%M%S")) if x))
    results = []
    with sync_playwright() as pw, open(os.path.join(a.out, "index.md"), "a") as index:
        for k in range(a.runs + a.soon + a.desktop):
            soon, desktop = k >= a.runs, k >= a.runs + a.soon
            picture = f"{base}-{k + 1}{'-soon' if soon else ''}{'-desktop' if desktop else ''}"
            r = run(pw, mute_browser, url, a.seconds, soon, desktop, RIDERS[k % len(RIDERS)], picture)
            results.append(r)
            size = "a desktop window" if desktop else "iPhone 15's size"
            what = ("whole" if r["ok"] else "not enough fresh frames" if r["stalled"]
                    else f"LOST {r['lost'] or 'before the watch'}")
            print(f"{'ok  ' if r['ok'] else 'FAIL'} run {k + 1}: {json.dumps(r)}", flush=True)
            for f, where in ((picture + ".jpg", "at the mirror"), (picture + "-tiles.jpg", "the small pictures of the bodies")):
                index.write(f"| {os.path.basename(f)} | WebKit {r['webkit']}, {size}, WebGL 2: {r['rider']} {where}, "
                            f"after {a.seconds:.0f} s or when lost: {what} |\n")
    httpd.shutdown()
    httpd.server_close()
    with open(base + "-summary.json", "w") as f:
        json.dump(results, f, indent=1)
    bad = sum(not r["ok"] for r in results)
    print(f"test-workshop-webkit: {len(results) - bad} of {len(results)} runs kept the rider whole", flush=True)
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
