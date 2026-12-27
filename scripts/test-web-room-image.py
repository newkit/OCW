#!/usr/bin/env python3
"""Does a room's ride show a picture? (spec 11.4, spec 6.2 *Rooms*; the
report of 2026-12-20: "the app loads and I can hear the sound running, but
I get no image").

    scripts/test-web-room-image.py --url https://ocw-test.newk.it/ride/
        [--rooms main,liechtenstein,andorra,bf-north-new]
        [--engines webkit,chromium-webgl2,chromium-webgpu]
        [--after 2,10,20] [--cover-wait 90] [--shots 10,20,40]
        [--out test-output/web-room-image]

Opens each room's join link (`?together=1&room=ID`; `main` is the plain
`?together=1`) in each engine, waits until the start cover is off (the
world loaded, the shaders warm, the frames settled; at most `--cover-wait`
seconds, a cover still on then is a failure – a heavy world such as
Tenerife on software WebGL 2 takes 40 s and more) and at `--after` seconds
after that (`--shots`: fixed seconds after the navigation instead) judges
the picture:

  - the page's screenshot (what the rider sees, HTML on top included) and
    the canvas read back inside an animation frame (drawImage into a 2D
    canvas: "blank canvas" told apart from "canvas hidden by the page");
    a picture is blank when one grey level (±6) covers 92 % of it or its
    standard deviation is under 5;
  - the page's main loop: a 100 ms interval and an animation-frame counter
    in the page – a stalled loop (the server's "client silent 30 s" while
    the sound plays on) shows as a long interval gap and no new frames;
    every read of the page is bounded (a page whose thread hangs answers
    nothing: "no answer" is a finding, not a hang of the test);
  - the console, uncaught errors, crashes, every response >= 400 and
    failed request, the wasm's content-encoding, window.ocw's start cover,
    net stats and wasm memory where the page has them.

`webkit` is Playwright's WebKit as the reporting phone: iPhone 15 Pro Max
size (430 x 932 at 3), Safari's `navigator.gpu` present, the start page's
phone link (`gpu=webgl2&quality=low&memory=saver`); `chromium-webgl2` and
`chromium-webgpu` the pinned Chromium (scripts/web_browser.py) by
Playwright. A room in a browser without WebTransport (Playwright's WebKit
on Linux) is skipped, not failed – `earth:LAT/LON[:ROUTE]` rides the
site's earth alone there (a free ride at the place, or the route by its
slug), `solo:VERSION:ZONE:X/Z` a grid world. All muted (spec 11.4: MUTE_JS, --mute-audio, a fake capture
device). Writes OUT/<time>/<engine>-<room>-<t>s.png (page) and
-canvas.png (read back), run.log and summary.json; exits 0 when every
picture shows the world and no loop stalled.

Needs Playwright (`make deps-webkit`); re-runs itself in its venv.
"""

import argparse
import asyncio
import base64
import datetime
import json
import os
import subprocess
import sys
import time

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import shot_check  # noqa: E402
import web_browser  # noqa: E402
from web_browser import mute_browser  # noqa: E402  (no sound: spec 11.4)

VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")

# A picture is blank when one grey level (± MODE_TOL) covers MODE_SHARE of
# it, or it hardly varies (STD_MIN). A world frame: sky, terrain, road,
# HUD – no level above ~40 %.
MODE_TOL = 6
MODE_SHARE = 0.92
STD_MIN = 5.0
# A main-loop gap this long (s) counts as a stall (the server drops a
# silent client after 30 s; the page sends a heartbeat every 5 s).
STALL_S = 5.0

FAKE_GPU = """
if (!navigator.gpu) {
  Object.defineProperty(Navigator.prototype, "gpu", {get: () => ({
    requestAdapter: async () => ({features: new Set(), limits: {}}),
    getPreferredCanvasFormat: () => "bgra8unorm",
  })});
}
for (const k of ["fullscreenEnabled", "webkitFullscreenEnabled"]) {
  Object.defineProperty(Document.prototype, k, {get: () => false, configurable: true});
}
"""

# The page's own loop meters: an interval every 100 ms (its largest gap is
# a blocked main thread) and an animation-frame counter.
LOOP_METER = """
(() => {
  const m = {raf: 0, gap: 0, gapAt: 0, long: [], last: performance.now(), t0: performance.now()};
  window.__loop = m;
  setInterval(() => {
    const now = performance.now(), g = now - m.last;
    if (g > m.gap) { m.gap = g; m.gapAt = now - m.t0; }
    if (g > 2000 && m.long.length < 50) m.long.push([Math.round(now - m.t0), Math.round(g)]);
    m.last = now;
  }, 100);
  const tick = () => { m.raf++; requestAnimationFrame(tick); };
  requestAnimationFrame(tick);
})();
"""

# The canvas read back inside an animation frame, after the app's own
# callback of that frame (registered earlier), before the compositor takes
# the drawing buffer: grey stats on a 160 px wide copy.
CANVAS_JS = """
() => new Promise((done) => requestAnimationFrame(() => {
  try {
    const c = document.querySelector('canvas#ocw-canvas') || document.querySelector('canvas');
    if (!c) return done({error: 'no canvas'});
    const r = c.getBoundingClientRect();
    const cs = getComputedStyle(c);
    const w = 160, h = Math.max(1, Math.round(160 * c.height / Math.max(1, c.width)));
    const o = document.createElement('canvas'); o.width = w; o.height = h;
    const g = o.getContext('2d'); g.drawImage(c, 0, 0, w, h);
    const d = g.getImageData(0, 0, w, h).data;
    const hist = new Array(256).fill(0); let s = 0, s2 = 0, n = w * h, alpha0 = 0;
    for (let i = 0; i < d.length; i += 4) {
      const y = Math.round(0.299 * d[i] + 0.587 * d[i + 1] + 0.114 * d[i + 2]);
      hist[y]++; s += y; s2 += y * y; if (d[i + 3] === 0) alpha0++;
    }
    let best = 0, at = 0;
    for (let v = 0; v < 256; v++) { let k = 0; for (let u = Math.max(0, v - %(tol)d); u <= Math.min(255, v + %(tol)d); u++) k += hist[u]; if (k > best) { best = k; at = v; } }
    const mean = s / n;
    // Elements on top of the canvas' middle (an overlay hiding it).
    const top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
    done({w: c.width, h: c.height, css: [Math.round(r.width), Math.round(r.height)],
          visible: cs.visibility, display: cs.display, opacity: cs.opacity,
          mode: at, mode_share: best / n, std: Math.sqrt(Math.max(0, s2 / n - mean * mean)), mean,
          transparent: alpha0 / n, png: o.toDataURL('image/png'),
          on_top: top ? (top.id || top.tagName) + (top === c ? ' (the canvas)' : '') : null});
  } catch (e) { done({error: String(e)}); }
}))
""" % {"tol": MODE_TOL}

STATE_JS = """
() => {
  const q = (f) => { try { const v = f(); return typeof v === 'string' && v.length < 4000 ? (()=>{try{return JSON.parse(v)}catch(e){return v}})() : (typeof v === 'string' ? v.slice(0, 400) : v); } catch (e) { return 'error: ' + e; } };
  const o = window.ocw || {};
  const st = document.getElementById('ocw-status');
  // The start cover's state without its long lists (compiles, samples).
  const cover = () => { try { const c = JSON.parse(o.startCover()); const out = {};
    for (const [k, v] of Object.entries(c)) if (v === null || typeof v !== 'object') out[k] = v;
    return out; } catch (e) { return 'error: ' + e; } };
  return {loop: Object.assign({}, window.__loop || {}),
          now: performance.now(),
          ocw: !!window.ocw,
          start_cover: o.startCover ? cover() : null,
          net: o.netStats ? q(() => o.netStats()) : null,
          wasm_mb: o.wasmMemory ? q(() => o.wasmMemory()) : null,
          gpu: window.ocwGpu || null,
          status: st && !st.hidden ? (st.textContent || '').slice(0, 300) : ''};
}
"""


COVER_JS = """
() => { try { const o = window.ocw;
  if (!o || !o.startCover) return {covered: null};
  return {covered: JSON.parse(o.startCover()).covered}; } catch (e) { return {covered: null, error: String(e)}; } }
"""

# The console's words when the browser has no WebTransport (Playwright's
# WebKit on Linux): a room cannot be joined there – skipped, not failed.
NO_WEBTRANSPORT = ("Can't find variable: WebTransport", "WebTransport is not defined", "no WebTransport")


def gray_stats(data):
    """Grey numbers of an encoded picture: mode, its share (± MODE_TOL),
    standard deviation, mean; None without a decoder."""
    g = shot_check.decode_gray(data)
    if not g:
        return None
    w, h, px = g
    hist = [0] * 256
    for v in px:
        hist[v] += 1
    n = len(px)
    best, at = 0, 0
    for v in range(256):
        k = sum(hist[max(0, v - MODE_TOL):min(255, v + MODE_TOL) + 1])
        if k > best:
            best, at = k, v
    mean = sum(i * c for i, c in enumerate(hist)) / n
    var = sum(c * (i - mean) ** 2 for i, c in enumerate(hist)) / n
    return {"w": w, "h": h, "mode": at, "mode_share": round(best / n, 3), "std": round(var ** 0.5, 1),
            "mean": round(mean, 1)}


def is_blank(st):
    return bool(st) and (st["mode_share"] >= MODE_SHARE or st["std"] < STD_MIN)


async def bounded(coro, seconds):
    """`coro` or the string "no answer" after `seconds`."""
    try:
        return await asyncio.wait_for(coro, seconds)
    except asyncio.TimeoutError:
        return "no answer"
    except Exception as e:  # noqa: BLE001 – a closed or crashed page
        return f"error: {e!r}"[:300]


FALLBACK_ROOMS = ["main", "liechtenstein", "andorra", "bf-north-new", "tenerife"]


def rooms_of_start_list(config):
    """The rooms of a site's start list (config.json `start[].query`): each
    ride-together entry's `room=` (`main` without one), in order, once."""
    import urllib.parse
    out = []
    for ride in (config or {}).get("start") or []:
        q = urllib.parse.parse_qs(str(ride.get("query") or ""))
        if q.get("together", [""])[0] != "1":
            continue
        room = q.get("room", ["main"])[0] or "main"
        if room not in out:
            out.append(room)
    return out


def live_rooms(url):
    """The rooms the site's start list offers now, else FALLBACK_ROOMS."""
    import urllib.request
    try:
        with urllib.request.urlopen(url.rstrip("/") + "/config.json", timeout=20) as r:
            rooms = rooms_of_start_list(json.load(r))
    except Exception as e:  # noqa: BLE001 – reported, the fallback list rides
        print(f"test-web-room-image: no start list ({e}); the default rooms", file=sys.stderr)
        rooms = []
    return rooms or list(FALLBACK_ROOMS)


def rider_name(seed):
    """A made-up rider name per visit (spec 11.4): the server keeps a name
    for a while after its rider left (the next visit came seconds later
    and was refused, 2026-12-21), so each visit rides under its own."""
    return f"Ada%20Rider%20{seed}"


def is_solo(room):
    """A ride without a game server."""
    return room.startswith(("solo:", "earth:"))


def room_query(room, engine, extra, name="Ada%20Rider"):
    if room.startswith("earth:"):
        # A solo ride on the site's earth: earth:LAT/LON[:ROUTE].
        _, place, *route = room.split(":")
        q = [f"world=/worlds/earth/root.json%23{place.replace('/', ',')}",
             f"route={route[0]}" if route else "free=1"]
    elif room.startswith("solo:"):
        # A solo ride on a grid world of the site: solo:VERSION:ZONE[:X/Z]
        # (no game server: WebKit on Linux has no WebTransport).
        _, version, zone, *near = room.split(":")
        q = [f"world=/worlds/grid/{version}/root.json%23{zone}", "free=1"]
        if near:
            q.append(f"near={near[0].replace('/', ',')}")
    else:
        q = ["together=1"]
        if room != "main":
            q.append(f"room={room}")
    q.append(f"name={name}")
    if engine == "webkit":
        q += ["gpu=webgl2", "quality=low", "memory=saver", "touch=on"]
    elif engine == "chromium-webgl2":
        q.append("gpu=webgl2")
    elif engine == "chromium-webgpu":
        q.append("gpu=webgpu")
    if extra:
        q.append(extra)
    return "&".join(q)


async def one(pw, a, engine, room, outdir, log):
    a.seed += 1
    url = a.url.rstrip("/") + "/?" + room_query(room, engine, a.query, rider_name(a.seed))
    label = f"{engine}-{room}".replace(":", "-").replace("/", "_")
    rec = {"engine": engine, "room": room, "url": url, "shots": [], "console": [], "errors": [],
           "bad_responses": [], "crashed": False}
    t0 = time.time()
    if engine == "webkit":
        browser = mute_browser(await pw.webkit.launch())
        dev = dict(pw.devices["iPhone 15 Pro Max"]) if "iPhone 15 Pro Max" in pw.devices \
            else dict(pw.devices["iPhone 15"], viewport={"width": 430, "height": 932})
        ctx = await browser.new_context(**dev)
        await ctx.add_init_script(FAKE_GPU)
    else:
        args = ["--mute-audio", "--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream",
                "--enable-unsafe-webgpu", "--enable-features=Vulkan,WebGPU", "--ignore-gpu-blocklist",
                "--use-angle=vulkan"]
        browser = mute_browser(await pw.chromium.launch(executable_path=a.chromium, args=args, env=web_browser.browser_env()))
        ctx = await browser.new_context(viewport={"width": 1280, "height": 720})
    await ctx.add_init_script(LOOP_METER)
    pg = await ctx.new_page()

    def say(kind, text):
        line = f"[{label}] {time.time() - t0:7.2f} s  {kind}: {text[:600]}"
        log.append(line)
        rec["console"].append(line)

    pg.on("console", lambda m: say(m.type, m.text))
    pg.on("pageerror", lambda e: (rec["errors"].append(str(e)[:400]), say("pageerror", str(e))))
    pg.on("crash", lambda *_: (rec.__setitem__("crashed", True), say("crash", "the page crashed")))

    def on_response(r):
        if r.status >= 400:
            rec["bad_responses"].append(f"{r.status} {r.url}")
            say("http", f"{r.status} {r.url}")
        if r.url.split("?")[0].endswith(".wasm"):
            enc = r.headers.get("content-encoding", "none")
            rec.setdefault("wasm", []).append({"url": r.url.split("/")[-1], "status": r.status, "encoding": enc})
    pg.on("response", on_response)
    pg.on("requestfailed", lambda r: (rec["bad_responses"].append(f"failed {r.failure} {r.url}"),
                                      say("failed", f"{r.failure} {r.url}")))
    try:
        await bounded(pg.goto(url, wait_until="commit"), 30)
        times = a.shots
        if times is None:
            # Adaptive: the pictures are judged once the start cover is off
            # (the world loaded, the shaders warm, the frames settled) – a
            # heavy world on software WebGL 2 takes 40 s and more – at
            # --after seconds after that; a cover still on after
            # --cover-wait is a failure of its own.
            off = None
            while time.time() - t0 < a.cover_wait:
                if not is_solo(room) and any(w in line for line in rec["console"] for w in NO_WEBTRANSPORT):
                    rec["skipped"] = "no WebTransport in this browser: a room cannot be joined here"
                    break
                c = await bounded(pg.evaluate(COVER_JS), 5)
                if isinstance(c, dict) and c.get("covered") is False:
                    off = round(time.time() - t0, 1)
                    break
                await asyncio.sleep(1.0)
            rec["cover_off_s"] = off
            if "skipped" in rec:
                times = []
            else:
                base_t = off if off is not None else round(time.time() - t0, 1)
                times = [round(base_t + d, 1) for d in a.after]
        last_raf = -1
        for t in times:
            wait = t0 + t - time.time()
            if wait > 0:
                await asyncio.sleep(wait)
            shot = {"t": t}
            png = await bounded(pg.screenshot(timeout=15000), 20)
            if isinstance(png, bytes):
                path = os.path.join(outdir, f"{label}-{t}s.png")
                with open(path, "wb") as f:
                    f.write(png)
                shot["page_png"] = path
                shot["page"] = gray_stats(png)
                shot["page_blank"] = is_blank(shot["page"])
            else:
                shot["page"] = png
                shot["page_blank"] = None
            cv = await bounded(pg.evaluate(CANVAS_JS), 10)
            if isinstance(cv, dict):
                data = cv.pop("png", None)
                if data and data.startswith("data:image/png;base64,"):
                    path = os.path.join(outdir, f"{label}-{t}s-canvas.png")
                    with open(path, "wb") as f:
                        f.write(base64.b64decode(data.split(",", 1)[1]))
                    shot["canvas_png"] = path
                if "mode_share" in cv:
                    cv["mode_share"] = round(cv["mode_share"], 3)
                    cv["std"] = round(cv["std"], 1)
                    shot["canvas_blank"] = cv["mode_share"] >= MODE_SHARE or cv["std"] < STD_MIN
            shot["canvas"] = cv
            st = await bounded(pg.evaluate(STATE_JS), 10)
            shot["state"] = st
            if isinstance(st, dict):
                loop = st.get("loop") or {}
                shot["raf"] = loop.get("raf")
                shot["max_gap_s"] = round((loop.get("gap") or 0) / 1000, 2)
                shot["max_gap_at_s"] = round((loop.get("gapAt") or 0) / 1000, 1)
                shot["long_gaps"] = loop.get("long") or []
                shot["new_frames"] = (loop.get("raf") or 0) - max(0, last_raf)
                last_raf = loop.get("raf") or 0
            rec["shots"].append(shot)
            say("shot", json.dumps({k: v for k, v in shot.items() if k not in ("state",)})[:600])
    finally:
        await bounded(browser.close(), 15)
    last = rec["shots"][-1] if rec["shots"] else {}
    # A stall counts once the picture showed (a long gap while the world
    # loads and the shaders compile is the loading, shown by the cover).
    shown = next((s["t"] for s in rec["shots"] if s.get("page_blank") is False), None)
    stalled = any(s.get("state") == "no answer" for s in rec["shots"]) \
        or bool(rec["shots"]) and last.get("new_frames", 1) == 0 \
        or (shown is not None and any(g >= STALL_S * 1000 and at / 1000 > shown
                                      for at, g in last.get("long_gaps", [])))
    rec["stalled"] = stalled
    rec["blank_at_end"] = bool(last.get("page_blank")) or last.get("page_blank") is None
    refused = next((line.split("reason = ", 1)[1][:200] for line in rec["console"]
                    if "server rejected us" in line and "reason = " in line), None)
    if refused:
        rec["refused"] = refused
    cover_on = a.shots is None and rec.get("cover_off_s") is None
    rec["cover_still_on"] = cover_on
    rec["ok"] = not rec["crashed"] and not stalled and not rec["blank_at_end"] and not rec["bad_responses"] \
        and not cover_on and not refused
    if "skipped" in rec:
        rec["ok"] = None
    return rec


async def run(a):
    from playwright.async_api import async_playwright
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    outdir = os.path.join(a.out, stamp)
    os.makedirs(outdir, exist_ok=True)
    log, results = [], []
    async with async_playwright() as pw:
        for engine in a.engines:
            for room in a.rooms:
                try:
                    r = await one(pw, a, engine, room, outdir, log)
                except Exception as e:  # noqa: BLE001 – reported
                    r = {"engine": engine, "room": room, "ok": False, "error": repr(e)[:400]}
                results.append(r)
                last = (r.get("shots") or [{}])[-1]
                if r.get("skipped"):
                    print(f"skip {engine:16} {room:14} {r['skipped']}", flush=True)
                    continue
                print(f"{'ok  ' if r.get('ok') else 'FAIL'} {engine:16} {room:14} "
                      f"cover off {r.get('cover_off_s')} s "
                      f"page blank {[s.get('page_blank') for s in r.get('shots', [])]} "
                      f"canvas blank {[s.get('canvas_blank') for s in r.get('shots', [])]} "
                      f"stalled {r.get('stalled')} crashed {r.get('crashed')} gap {last.get('max_gap_s')} s "
                      f"bad {r.get('bad_responses', [])[:3]} {r.get('error', '')}"
                      + (f" refused: {r['refused']}" if r.get("refused") else ""), flush=True)
    with open(os.path.join(outdir, "run.log"), "w") as f:
        f.write("\n".join(log) + "\n")
    summary = {"url": a.url, "results": results,
               "ok": any(r.get("ok") for r in results) and all(r.get("ok") is not False for r in results)}
    with open(os.path.join(outdir, "summary.json"), "w") as f:
        json.dump(summary, f, indent=1)
    print(f"out: {outdir}")
    return summary["ok"]


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--url", required=True, help="the site's ride page, e.g. https://ocw-test.newk.it/ride/")
    p.add_argument("--rooms", default="auto",
                   help="comma-separated rooms; auto: the ride-together entries of the site's start list")
    p.add_argument("--engines", default="webkit,chromium-webgl2,chromium-webgpu")
    p.add_argument("--shots", default=None,
                   help="fixed seconds after the navigation (default: adaptive, --after the start cover went)")
    p.add_argument("--after", default="2,10,20", help="seconds after the start cover went (adaptive)")
    p.add_argument("--cover-wait", type=float, default=90.0,
                   help="the longest wait for the start cover to go (s); still on: a failure")
    p.add_argument("--query", default="", help="more page options")
    p.add_argument("--out", default="test-output/web-room-image")
    p.add_argument("--chromium", default=None)
    a = p.parse_args()
    a.rooms = live_rooms(a.url) if a.rooms == "auto" else [r for r in a.rooms.split(",") if r]
    a.seed = (os.getpid() % 90) * 100 + 100
    a.engines = [e for e in a.engines.split(",") if e]
    a.shots = sorted(float(s) for s in a.shots.split(",")) if a.shots else None
    a.after = sorted(float(s) for s in a.after.split(","))
    try:
        import playwright  # noqa: F401
    except ImportError:
        py = os.path.join(VENV, "bin", "python")
        if os.environ.get("OCW_PLAYWRIGHT_REEXEC") or not os.path.exists(py):
            print("test-web-room-image: no Playwright here – run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        env = dict(os.environ, OCW_PLAYWRIGHT_REEXEC="1")
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]], env=env))
    if any(e.startswith("chromium") for e in a.engines):
        a.chromium = a.chromium or web_browser.find()
    sys.exit(0 if asyncio.run(run(a)) else 1)


if __name__ == "__main__":
    main()
