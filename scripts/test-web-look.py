#!/usr/bin/env python3
"""*Look around with the phone* in the browser app (spec 3.2.9): the
control beside the location button, with made-up orientation events.

    scripts/test-web-look.py [--dir target/web] [--out DIR] [--engine chromium|webkit]
                             [--gl swiftshader|vulkan] [--cases android,iphone,...] [--video]

Playwright (`make deps-webkit`), muted, a made-up rider name, the location a
public square (Vaduz, the town hall). navigator.geolocation and the
orientation events are replaced before the page loads: the script holds a
phone in any direction and sends what an Android phone or an iPhone sends
then (alpha, beta, gamma; an iPhone's compass heading beside angles from any
direction). The map is read from local files (or the static test site with --site);
no game server.

The landmark is the sun: its place in the sky is known for every minute, so
where it is in the picture shows whether the view looks truly where the
phone points (declination, map grid, screen turn, up and down).

- android: 390 x 844; no control before the location is on, no sensor read
           before the tap; the sun in the morning, at noon and in the
           afternoon; the phone held in all four screen turns, tilted,
           looking past straight up; a finger corrects, the button takes it
           back; off: the ride's camera again, nothing read any more
- iphone:  the same with an iPhone's events, whose permission is asked in
           the tap
- denied, nocompass, nosensor, poor: the notes, and the finger still turns
- desktop: no control without a touch screen
- turn:    a full turn (with --video recorded), half a turn in half a second:
           nothing is loaded for it, the picture is whole
- shots:   north, east, south, west, up and down

Every case ends with the privacy check: no console line, page log line,
stored value, request or address holds a value of the sensors.

Writes OUT/<engine>-<case>-*.png, OUT/<engine>.json; exit 1 if a check failed.
"""
import argparse
import base64
import datetime
import importlib.util
import json
import math
import os
import re
import shutil
import subprocess
import sys
import threading
import time

from web_phone import (
    ANDROID, IPHONE, check_maps, close_phone_context, draw_frames, launch,
    map_site, page_values, reading_in, route_maps,
)

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
VENV = os.environ.get("PLAYWRIGHT_VENV", os.path.expanduser("~/.cache/ocw/playwright-venv"))
# Simulated open ground by Peter-Kaiser-Platz in Vaduz. At the old town
# hall fix the signed map has a wall in front of the afternoon sun.
SQUARE = (47.13742, 9.52228)
# Start on the level street beside the square. A rider coasting down the
# adjoining slope at 0 W would see another street after the camera test.
START = (47.13726, 9.52199)
# The compass's error there (WMM2025, around the turn of 2026 / 2027).
DECLINATION = 3.88
LONG_SIDE_DEG = 65.0
CASES = "controls,android,iphone,denied,nocompass,nosensor,poor,desktop,turn,shots"

INIT = """(() => {
  const g = window.__geo = {ok: null};
  Object.defineProperty(Navigator.prototype, "geolocation", {configurable: true, get: () => ({
    watchPosition(ok) { g.ok = ok; return 1; }, clearWatch() { g.ok = null; }, getCurrentPosition() {}})});
  const media = window.matchMedia.bind(window), touch = %(touch)s;
  window.matchMedia = (q) => /pointer: *coarse/.test(q) ? {matches: touch, media: q, addListener() {}, removeListener() {},
    addEventListener() {}, removeEventListener() {}} : media(q);
  if (touch) Object.defineProperty(Navigator.prototype, "maxTouchPoints", {configurable: true, get: () => 5});
  const p = window.__phone = {kind: %(kind)s, now: null, plan: [], asked: 0, listeners: 0, screen: 0};
  Object.defineProperty(window, "orientation", {configurable: true, get: () => p.screen > 180 ? p.screen - 360 : p.screen});
  delete window.ondeviceorientationabsolute;
  delete Window.prototype.ondeviceorientationabsolute;
  if (p.kind !== "iphone" && p.kind !== "denied") window.ondeviceorientationabsolute = null;
  window.DeviceOrientationEvent = function DeviceOrientationEvent() {};
  if (p.kind === "iphone" || p.kind === "denied")
    window.DeviceOrientationEvent.requestPermission = (absolute) => { p.asked++; p.absolute = absolute; p.gesture = !navigator.userActivation || navigator.userActivation.isActive;
      return Promise.resolve(p.kind === "denied" ? "denied" : "granted"); };
  const add = window.addEventListener, remove = window.removeEventListener;
  const active = new Map();
  window.addEventListener = function (t, f, o) {
    if (/^deviceorientation/.test(t)) { active.set(t, f); p.listeners = active.size; }
    return add.call(window, t, f, o);
  };
  window.removeEventListener = function (t, f, o) {
    if (active.get(t) === f) { active.delete(t); p.listeners = active.size; }
    return remove.call(window, t, f, o);
  };
  setInterval(() => {
    if (p.plan.length) p.now = p.plan.shift();
    if (!p.now || p.kind === "nosensor") return;
    const [alpha, beta, gamma, heading, accuracy] = p.now, iphone = p.kind === "iphone";
    const e = new Event(iphone || p.kind === "nocompass" ? "deviceorientation" : "deviceorientationabsolute");
    const v = {alpha, beta, gamma, absolute: e.type === "deviceorientationabsolute"};
    if (iphone) { v.webkitCompassHeading = heading; v.webkitCompassAccuracy = accuracy; }
    for (const k in v) Object.defineProperty(e, k, {value: v[k]});
    window.dispatchEvent(e);
  }, 16);
})();"""
STATE = """(() => { const at = (id) => document.getElementById(id);
  const vis = (e) => !!e && !e.hidden && getComputedStyle(e).visibility !== 'hidden' && getComputedStyle(e).display !== 'none';
  const box = (e) => { const r = e.getBoundingClientRect(); return [r.left, r.top, r.right, r.bottom]; };
  const b = at('ocw-look'), c = at('ocw-look-card'), r = at('ocw-look-reset'), h = at('ocw-here'), hc = at('ocw-here-card');
  return {here: h && h.dataset.state, hereBox: vis(h) ? box(h) : null, hereCard: vis(hc), ask: vis(hc) && !hc.querySelector('.yes').hidden,
    shown: vis(b), on: !!b && b.getAttribute('aria-pressed') === 'true', label: b && b.getAttribute('aria-label'), box: vis(b) ? box(b) : null,
    note: vis(c) ? c.querySelector('p').textContent : '', noteBox: vis(c) ? box(c) : null, reset: vis(r), resetBox: vis(r) ? box(r) : null,
    asked: window.__phone.asked, absolute: window.__phone.absolute, gesture: window.__phone.gesture, listeners: window.__phone.listeners}; })()"""
# Compare the rider and the road pixel by pixel. Trees in the top half
# may still be loading when the first picture is taken.
RIDER = """async ([before, after]) => {
  async function pixels(b64) {
    const i = new Image(); i.src = 'data:image/png;base64,' + b64; await i.decode();
    const c = document.createElement('canvas'); c.width = i.width; c.height = i.height;
    const ctx = c.getContext('2d'); ctx.drawImage(i, 0, 0);
    return ctx.getImageData(i.width / 4, i.height / 2, i.width / 2, i.height * .4).data;
  }
  const a = await pixels(before), b = await pixels(after);
  let diff = 0, dark = 0, bright = 0;
  for (let k = 0; k < a.length; k += 4) {
    dark += a[k] < 60; bright += a[k] > 220;
    for (let j = k; j < k + 3; j++) diff += Math.abs(a[j] - b[j]);
  }
  return {present: dark > 100 && bright > 100, change: 4 * diff / (3 * a.length)};
}"""
# The brightest spot of a picture: the middle of the white pixels round the
# place with the most of them.
SPOT = """async (b64) => { const i = new Image(); i.src = 'data:image/png;base64,' + b64; await i.decode();
  const c = document.createElement('canvas'); c.width = i.width; c.height = i.height;
  const x = c.getContext('2d'); x.drawImage(i, 0, 0); const d = x.getImageData(0, 0, c.width, c.height).data, w = c.width, h = c.height;
  const S = 16, W = Math.ceil(w / S), n = new Float64Array(W * Math.ceil(h / S)); let top = 0;
  const light = (k) => d[k] + d[k + 1] + d[k + 2];
  for (let k = 0; k < d.length; k += 4) top = Math.max(top, light(k));
  for (let y = 0; y < h; y++) for (let q = 0; q < w; q++) if (light((y * w + q) * 4) >= top - 6) n[(y / S | 0) * W + (q / S | 0)]++;
  let b = 0; for (let k = 0; k < n.length; k++) if (n[k] > n[b]) b = k;
  const cx = (b %% W + .5) * S, cy = ((b / W | 0) + .5) * S; let sx = 0, sy = 0, m = 0, all = 0;
  for (let y = 0; y < h; y++) for (let q = 0; q < w; q++) if (light((y * w + q) * 4) >= top - 6) { all++;
    if (Math.hypot(q - cx, y - cy) < 40) { sx += q; sy += y; m++; } }
  let sum = 0, sq = 0; for (let k = 0; k < d.length; k += 4) { const l = light(k) / 3; sum += l; sq += l * l; }
  const px = d.length / 4; return {x: sx / m, y: sy / m, n: m, all, top, mean: sum / px, dev: Math.sqrt(Math.max(0, sq / px - (sum / px) ** 2)), w, h}; }""".replace("%%", "%")


def mul(a, b):
    return [[sum(a[i][k] * b[k][j] for k in range(3)) for j in range(3)] for i in range(3)]


def rx(d):
    c, s = math.cos(math.radians(d)), math.sin(math.radians(d))
    return [[1, 0, 0], [0, c, -s], [0, s, c]]


def rz(d):
    c, s = math.cos(math.radians(d)), math.sin(math.radians(d))
    return [[c, -s, 0], [s, c, 0], [0, 0, 1]]


def held(az, el, roll=0.0, screen=0.0):
    """The phone's axes on the ground (east, north, up): its back looks to
    azimuth az and elevation el, the picture upright."""
    return mul(rz(-az), mul(rx(90 + el), rz(screen - roll)))


def angles(m):
    """alpha, beta, gamma of the browsers' events."""
    if abs(m[2][1]) > 1 - 1e-12:  # exactly upright: alpha and gamma turn about the same axis
        return math.degrees(math.atan2(m[1][0], m[0][0])) % 360, math.copysign(90, m[2][1]), 0.0
    beta = math.asin(max(-1.0, min(1.0, m[2][1])))
    gamma, alpha = math.atan2(-m[2][0], m[2][2]), math.atan2(-m[0][1], m[1][1])
    if abs(gamma) > math.pi / 2:
        beta = math.pi - beta if beta >= 0 else -math.pi - beta
        gamma -= math.copysign(math.pi, gamma)
        alpha += math.pi
    return math.degrees(alpha) % 360, math.degrees(beta), math.degrees(gamma)


def event(kind, az, el, roll=0.0, screen=0.0, accuracy=10.0, off=137.0):
    """What the phone says when its back looks there."""
    m = mul(rz(DECLINATION), held(az, el, roll, screen))  # from magnetic north
    heading = 0.0
    if kind in ("iphone", "nocompass"):
        axis = [r[1] for r in m] if abs(m[2][1]) < math.sqrt(0.5) else [-r[2] for r in m]
        heading = math.degrees(math.atan2(axis[0], axis[1])) % 360
        m = mul(rz(-off), m)
    return [*angles(m), heading, accuracy]


def sun(utc, lat, lon):
    """Azimuth and elevation of the sun (degrees; NOAA's short formulas,
    good to a few hundredths)."""
    t = (utc - datetime.datetime(2000, 1, 1, 12)).total_seconds() / 86400.0 / 36525.0
    rad, deg = math.radians, math.degrees
    l0 = (280.46646 + t * (36000.76983 + t * 0.0003032)) % 360
    m = 357.52911 + t * (35999.05029 - 0.0001537 * t)
    c = (math.sin(rad(m)) * (1.914602 - t * 0.004817) + math.sin(rad(2 * m)) * 0.019993 + math.sin(rad(3 * m)) * 0.000289)
    lam = l0 + c - 0.00569 - 0.00478 * math.sin(rad(125.04 - 1934.136 * t))
    eps = 23.4393 - 0.01300 * t
    ra = deg(math.atan2(math.cos(rad(eps)) * math.sin(rad(lam)), math.cos(rad(lam))))
    dec = math.asin(math.sin(rad(eps)) * math.sin(rad(lam)))
    gmst = (280.46061837 + 360.98564736629 * t * 36525.0) % 360
    ha, la = rad(gmst + lon - ra), rad(lat)
    el = math.asin(math.sin(la) * math.sin(dec) + math.cos(la) * math.cos(dec) * math.cos(ha))
    az = math.atan2(-math.sin(ha), math.tan(dec) * math.cos(la) - math.sin(la) * math.cos(ha))
    return deg(az) % 360, deg(el)


def picture_at(d_az, d_el, az, el, w, h, roll=0.0):
    """Where a direction is in the picture (pixels) of a view to (az, el)."""
    m = held(az, el, roll)
    a, e = math.radians(d_az), math.radians(d_el)
    v = [math.sin(a) * math.cos(e), math.cos(a) * math.cos(e), math.sin(e)]
    x, y, z = (sum(m[i][j] * v[i] for i in range(3)) for j in range(3))
    f = max(w, h) / 2 / math.tan(math.radians(LONG_SIDE_DEG / 2))
    return None if z >= 0 else (w / 2 + f * x / -z, h / 2 - f * y / -z)


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def ride_picture(page, capture, timeout):
    """Compare the camera only when the road behind the rider is ready."""
    ready = """() => {
        const m = JSON.parse(window.ocw.heap()).materials;
        return !m || !m.family || !!m.stopped || m.packs.includes("road");
    }"""
    # On a phone the temporary buffers during a location change can evict
    # the asphalt even after its first upload. Let it draw, then check on
    # both sides of the screenshot. Flat renderers have no stream to wait for.
    for _ in range(3):
        page.wait_for_function(ready, polling=250, timeout=timeout * 1000)
        draw_frames(page, 30, timeout)
        if page.evaluate(ready):
            image = capture()
            if page.evaluate(ready):
                return image
    raise RuntimeError("The road texture kept unloading during the camera check")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--dir", default=os.path.join(ROOT, "target", "web"))
    p.add_argument("--out", default=os.path.join(ROOT, "test-output", datetime.date.today().isoformat(), "web-location-ar"))
    p.add_argument("--engine", default="chromium", choices=["chromium", "webkit"])
    p.add_argument("--gl", default="swiftshader", choices=["swiftshader", "vulkan"])
    p.add_argument("--cases", default=CASES)
    p.add_argument("--quality", default="low")
    p.add_argument("--site", help="map server with worlds/ (default: alongside the local app)")
    p.add_argument("--video", action="store_true", help="record the case turn")
    p.add_argument("--timeout", type=float, default=300.0)
    a = p.parse_args()
    check_maps(a, set(CASES.split(",")) - {"controls"})
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        py = os.path.join(VENV, "bin", "python")
        if sys.executable == py or not os.path.exists(py):
            print("test-web-look: no Playwright here - run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    serve, wb = load("web_serve", "web-serve.py"), load("web_browser", "web_browser.py")
    os.makedirs(a.out, exist_ok=True)
    httpd = serve.server(os.path.abspath(a.dir))
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{httpd.server_address[1]}/"
    a.site = map_site(a.site, base)
    earth = f"{a.site}/worlds/earth/root.json"
    results, pages = [], []

    def check(name, ok, detail=""):
        results.append({"name": name, "ok": bool(ok), "detail": str(detail)[:900]})
        print(("PASS " if ok else "FAIL ") + f"{a.engine} {name}  {str(detail)[:400]}", flush=True)

    class Phone:
        """One page of a case, held in the hand."""

        def __init__(self, browser, case, kind, size=(390, 844), touch=True, video=False, scale=1):
            self.case, self.kind, self.said, self.asked, self.sent = case, kind, [], [], []
            self.exposed = {}
            self.az = self.el = self.screen = 0.0
            view = {"width": size[0], "height": size[1]}
            more = {"record_video_dir": os.path.join(a.out, "video-tmp"), "record_video_size": view} if video else {}
            if touch:
                more.update(is_mobile=True, user_agent=IPHONE if kind in ("iphone", "denied") else ANDROID)
            self.ctx = browser.new_context(viewport=view, screen=view, has_touch=touch, device_scale_factor=scale,
                                           service_workers="block", **more)
            self.ctx.set_default_timeout(min(a.timeout, 120.0) * 1000)
            pages.append(self)
            self.ctx.add_init_script(INIT % {"touch": json.dumps(touch), "kind": json.dumps(kind)})
            route_maps(self.ctx, base, a.site)
            self.pg = self.ctx.new_page()
            self.touch, self.video = touch, video
            self.pg.on("console", lambda m: self.said.append(m.text))
            self.pg.on("pageerror", lambda e: self.said.append(f"pageerror {e}"))
            self.pg.on("request", lambda r: self.asked.append(r.url + " " + (r.post_data or "" if r.method == "POST" else "")))

        def open(self):
            self.pg.goto(f"{base}?world={earth}%23{START[0]},{START[1]}&free=1&name=Ada%20Rider&bots=0&auth=off&novoice=1&power=0&tiles=1&keep=2&gpu=webgl2&quality={a.quality}")
            self.rides()

        def rides(self):
            self.pg.wait_for_function(
                "(() => { try { return window.ocwFrames > 20 && document.getElementById('ocw-status').hidden"
                " && JSON.parse(window.ocw.steer() || '{}').riding; } catch (e) { return false; } })()",
                timeout=a.timeout * 1000)
            self.pg.wait_for_timeout(2500)

        def console(self, *lines):
            for line in lines:
                self.pg.evaluate("(l) => window.ocw.console(l)", line)
            self.pg.wait_for_timeout(400)

        def state(self):
            return self.pg.evaluate(STATE)

        def until(self, pred, timeout=60.0):
            end = time.monotonic() + timeout * max(1.0, a.timeout / 300.0)
            s = self.state()
            while time.monotonic() < end and not pred(s):
                self.pg.wait_for_timeout(200)
                s = self.state()
            return s

        def tap(self, sel):
            self.pg.tap(sel) if self.touch else self.pg.click(sel)

        def there(self):
            """The location on, at the square."""
            self.until(lambda s: s["hereBox"])
            self.tap("#ocw-here")
            self.pg.evaluate("(p) => window.__geo.ok(p)", {"coords": {"latitude": SQUARE[0], "longitude": SQUARE[1], "accuracy": 6.0}})
            s = self.until(lambda s: s["here"] == "on" or s["ask"], 90)
            if s["ask"]:
                self.tap("#ocw-here-card .yes")
            self.pg.wait_for_timeout(1500)
            self.rides()
            s = self.until(lambda s: s["here"] == "on", 60)
            if s["hereCard"]:
                self.tap("#ocw-here-card .no")
            return self.until(lambda s: s["shown"] == self.touch and not s["hereCard"], 15)

        def hold(self, az, el, roll=0.0, accuracy=10.0, wait=2500):
            """The phone's back to (az, el), and time for the picture."""
            self.az, self.el = az, el
            e = event(self.kind, az, el, roll, self.screen, accuracy)
            self.sent.append(e)
            self.pg.evaluate("(e) => { window.__phone.plan = []; window.__phone.now = e; }", e)
            self.pg.wait_for_timeout(wait)
            if wait >= 1000:
                draw_frames(self.pg, 2, a.timeout)

        def turn_screen(self, deg, size):
            self.screen = deg
            self.pg.evaluate("(d) => { window.__phone.screen = d; }", deg)
            self.pg.set_viewport_size({"width": size[0], "height": size[1]})

        def quiet(self):
            """The notes closed."""
            for _ in range(4):
                note = self.state()["note"]
                if not note:
                    return
                self.tap("#ocw-look-card button")
                # The game processes "read" on its next frame. A second
                # tap before then can time out waiting for a closed button.
                self.until(lambda s: s["note"] != note, 10)

        def shot(self, what):
            path = os.path.join(a.out, f"{a.engine}-{self.case}-{what}.png")
            self.pg.screenshot(path=path)
            return path

        def picture(self, what):
            """The game's picture, without the page's buttons."""
            # Keep the layout anchors visible to the controls as the HUD
            # changes. The screenshot alone should omit the buttons.
            path = os.path.join(a.out, f"{a.engine}-{self.case}-{what}.png")
            self.pg.screenshot(path=path, style="body > :not(canvas):not(script):not(style){opacity:0!important}")
            with open(path, "rb") as f:
                return base64.b64encode(f.read()).decode()

        def spot(self, what):
            return self.pg.evaluate(SPOT, self.picture(what))

        def sun_is(self, name, at, d_az=0.0, d_el=0.0, roll=0.0, correct=0.0):
            """Holds the phone beside the sun; the picture must show it so."""
            self.hold(at[0] + d_az, at[1] + d_el, roll)
            s = self.spot(name)
            want = picture_at(at[0], at[1], at[0] + d_az + correct, at[1] + d_el, s["w"], s["h"], roll)
            per_deg = max(s["w"], s["h"]) / LONG_SIDE_DEG
            off = math.hypot(s["x"] - want[0], s["y"] - want[1]) / per_deg
            check(f"{self.case}: {name}: the sun is where it must be", off < 1.5, f"{off:.2f} degrees off")
            return off

        def drag(self, dx):
            """One finger sideways over the middle of the picture (Chromium)."""
            cdp = self.ctx.new_cdp_session(self.pg)
            size = self.pg.viewport_size
            x, y = size["width"] / 2 - dx / 2, size["height"] * 0.5
            cdp.send("Input.dispatchTouchEvent", {"type": "touchStart", "touchPoints": [{"x": x, "y": y}]})
            self.pg.wait_for_timeout(300)
            for i in range(1, 11):
                cdp.send("Input.dispatchTouchEvent", {"type": "touchMove", "touchPoints": [{"x": x + dx * i / 10, "y": y}]})
                self.pg.wait_for_timeout(120)
            self.pg.wait_for_timeout(500)
            cdp.send("Input.dispatchTouchEvent", {"type": "touchEnd", "touchPoints": []})
            self.pg.wait_for_timeout(500)

        def end(self):
            """The privacy check, the page errors."""
            kept = {**self.exposed, **page_values(self.pg, "end")}
            check(f"{self.case}: no camera request", not self.pg.evaluate("window.__askedForCamera"))
            values = {round(v, 3) for e in self.sent for v in e[:4] if abs(v) > 1 and abs(v - round(v)) > 0.05}
            leaks = []
            for what, lines in (("request", self.asked), ("console", self.said), ("stored", [f"{k}={x}" for k, x in kept.items()])):
                if any(reading_in(x, values) for x in lines):
                    leaks.append(what)
            words = [x[:140] for x in [*self.said, *map(str, kept.values()), *self.asked]
                     if re.search(r"webkitCompass|deviceorientation|alpha.*beta.*gamma", x, re.I)]
            check(f"{self.case}: no direction in requests, logs, storage, addresses or links", not leaks and not words,
                  (leaks + words)[:4] or f"{len(self.asked)} requests, {len(self.said)} lines, {len(kept)} values")
            errors = [s for s in self.said if s.startswith("pageerror") or "panicked" in s]
            check(f"{self.case}: no page error", not errors, errors[:3])
            with open(os.path.join(a.out, f"{a.engine}-{self.case}.log"), "w") as f:
                f.write("\n".join(self.said))
            video = self.pg.video if self.video else None
            close_phone_context(self.ctx)
            pages.remove(self)
            if video:
                shutil.move(video.path(), os.path.join(a.out, f"{a.engine}-{self.case}.webm"))
                shutil.rmtree(os.path.join(a.out, "video-tmp"), ignore_errors=True)

    def local(hour, minute):
        """That summer day's time in Vaduz: the console's line and the sun."""
        utc = datetime.datetime(2026, 6, 21, hour - 2, minute)
        return f"time 2026-06-21 {hour:02}:{minute:02}", sun(utc, *SQUARE)

    def still(g):
        g.console("weather.transition instant", "weather clear", "hud off", "hud.profile off", "view auto off", local(13, 30)[0], "time pause")
        # Compare two daylight frames even when the ride started at night.
        draw_frames(g.pg, 10, a.timeout)

    def sensors(browser, case, kind):
        """A phone with a compass, everything it can do."""
        g = Phone(browser, case, kind)
        g.open()
        s = g.state()
        check(f"{case}: no control before the location is on", not s["shown"] and s["listeners"] == 0, s)
        s = g.there()
        check(f"{case}: the control comes with the location, nothing is read yet", s["shown"] and not s["on"] and s["listeners"] == 0 and s["asked"] == 0, s)
        b, h = s["box"], s["hereBox"]
        check(f"{case}: a finger's size, below the location button, inside the window",
              b and b[2] - b[0] >= 44 and b[3] - b[1] >= 44 and b[1] >= h[3] and b[0] >= 0 and b[2] <= 390, (b, h))
        g.shot("1-offered")
        still(g)
        before = ride_picture(g.pg, lambda: g.picture("2-ride-before"), a.timeout)
        g.hold(90, 0, wait=100)
        g.tap("#ocw-look")
        s = g.until(lambda s: s["on"] and s["note"], 10)
        check(f"{case}: on, with the safety line", s["on"] and "standing still" in s["note"] and s["listeners"] == 1, s)
        if kind == "iphone":
            check(f"{case}: motion and compass are requested once, in the tap", s["asked"] == 1 and s["gesture"] and s["absolute"], s)
        g.pg.wait_for_timeout(1500)
        g.shot("3-on")
        check(f"{case}: no eye position in diagnostics", g.pg.evaluate("JSON.parse(window.ocw.heap()).rider === null"))
        g.quiet()
        # The sun over the day: east, south, west.
        for hour, minute in ((9, 30), (13, 30), (17, 30)):
            line, at = local(hour, minute)
            g.console(line)
            g.sun_is(f"sun-{hour:02}{minute:02}", at)
        line, at = local(17, 30)
        g.sun_is("sun-right-of-the-middle", at, d_az=-9.0, d_el=-6.0)
        g.sun_is("sun-tilted", at, d_az=5.0, roll=25.0)
        # Past straight up: the sun in the back, over the head.
        g.console(local(13, 30)[0])
        noon = local(13, 30)[1]
        g.sun_is("sun-over-the-head", (noon[0], noon[1]), d_el=30.0)
        # All screen turns.
        for deg, size in ((90, (844, 390)), (180, (390, 844)), (270, (844, 390)), (0, (390, 844))):
            g.turn_screen(deg, size)
            g.sun_is(f"sun-screen-{deg}", noon, d_az=4.0, d_el=-5.0)
        if a.engine == "chromium":
            # A quarter of the picture to the right: the view turns left.
            fov = 2 * math.degrees(math.atan(math.tan(math.radians(LONG_SIDE_DEG / 2)) * 390 / 844))
            g.hold(*noon)
            g.drag(390 / 4)
            s = g.until(lambda s: s["reset"], 5)
            check(f"{case}: a finger's correction can be taken back", s["reset"], s)
            g.sun_is("sun-corrected", noon, correct=-fov / 4)
            g.shot("4-corrected")
            g.tap("#ocw-look-reset")
            s = g.until(lambda s: not s["reset"], 5)
            check(f"{case}: taken back", not s["reset"], s)
            g.sun_is("sun-not-corrected", noon)
        g.exposed = page_values(g.pg, "looking")
        g.tap("#ocw-look")
        s = g.until(lambda s: not s["on"], 10)
        check(f"{case}: off: nothing is read any more, the location stays", not s["on"] and s["listeners"] == 0 and s["here"] == "on", s)
        g.pg.wait_for_timeout(4000)
        after = ride_picture(g.pg, lambda: g.picture("5-ride-after"), a.timeout)
        rider = g.pg.evaluate(RIDER, [before, after])
        check(f"{case}: the ride's camera is back", rider["present"] and rider["change"] < 3, rider)
        # The location off takes the view with it.
        g.tap("#ocw-look")
        g.until(lambda s: s["on"], 10)
        g.tap("#ocw-here")
        s = g.until(lambda s: not s["shown"], 10)
        check(f"{case}: it ends with the location", not s["shown"] and s["listeners"] == 0, s)
        g.end()

    def case_android(browser):
        sensors(browser, "android", "android")

    def case_iphone(browser):
        sensors(browser, "iphone", "iphone")

    def noted(browser, case, kind, words, accuracy=10.0, turns=True):
        g = Phone(browser, case, kind)
        g.open()
        g.there()
        still(g)
        g.hold(120, 0, accuracy=accuracy, wait=100)
        g.tap("#ocw-look")
        s = g.until(lambda s: s["on"] and s["note"], 10)
        if "standing still" in s["note"]:
            g.tap("#ocw-look-card button")
        s = g.until(lambda s: words in s["note"])
        check(f"{case}: the note says it", words in s["note"], s)
        n = s["noteBox"]
        check(f"{case}: the note is inside the window", n and n[0] >= 0 and n[2] <= 390 and n[3] <= 844, n)
        g.shot("note")
        g.quiet()
        if turns and a.engine == "chromium":
            was = g.spot("before-the-finger")
            g.drag(-150)
            now = g.spot("after-the-finger")
            check(f"{case}: the finger turns the picture", g.state()["reset"] and (was["mean"], was["dev"]) != (now["mean"], now["dev"]), (was, now))
        g.end()

    def case_denied(browser):
        noted(browser, "denied", "denied", "Motion access is off")

    def case_nocompass(browser):
        noted(browser, "nocompass", "nocompass", "no compass")

    def case_nosensor(browser):
        noted(browser, "nosensor", "nosensor", "No motion data")

    def case_poor(browser):
        noted(browser, "poor", "iphone", "figure of eight", accuracy=50.0, turns=False)

    def case_desktop(browser):
        g = Phone(browser, "desktop", "android", size=(1280, 720), touch=False)
        g.open()
        g.there()
        s = g.state()
        check("desktop: the location, but no control", s["here"] == "on" and not s["shown"] and s["listeners"] == 0, s)
        g.end()

    def case_controls(browser):
        """The page controls alone. Also works with --dir apps/web/web."""
        g = Phone(browser, "controls", "iphone")
        pg = g.pg
        pg.route(base + "buttons*", lambda r: r.fulfill(content_type="text/html", body="""
          <!DOCTYPE html><meta name="viewport" content="width=device-width, initial-scale=1">
          <div id="ocw-status" hidden></div><canvas id="ocw-canvas"></canvas>
          <div id="ocw-screen-tip">Full screen</div>
          <button id="ocw-devices-show" style="position:fixed;right:10px;bottom:30px;width:80px;height:40px">Devices</button>
          <div id="ocw-type-bar"></div><div id="ocw-safe-probe"></div><script>
            window.heard = []; window.looked = []; window.pending = [];
            window.ocw = {hereEvent(k){heard.push(k)}, lookEvent(k){heard.push(k); looked.push(k)}};
            DeviceOrientationEvent.requestPermission = () => new Promise(resolve => pending.push(resolve));
            if (location.search === "?insecure") {
              Object.defineProperty(window, "isSecureContext", {value: false});
              delete Navigator.prototype.geolocation;
            }
          </script>
          <script src="ocw-junction.js"></script><script src="ocw-here.js"></script><script src="ocw-look.js"></script>"""))
        pg.goto(base + "buttons")
        # Outside a HUD row, the location button follows Devices. Both
        # buttons have resize observers at the same DOM depth. Updating
        # one during the other's notification could bring up the crash
        # panel before the first tap on WebKit.
        status = pg.evaluate("""async () => {
          const devices = document.getElementById("ocw-devices-show"), here = document.getElementById("ocw-here");
          const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
          const result = [];
          for (const hidden of [false, true, false]) {
            devices.hidden = hidden;
            await frame(); await frame(); await frame();
            result.push(here.hidden);
          }
          return result;
        }""")
        check("controls: the location button follows Devices on resize", status == [False, True, False], status)
        pg.evaluate('document.documentElement.classList.add("ocw-controls-hidden"); document.getElementById("ocw-here").click()')
        check("controls: hidden controls cannot ask for a location", pg.evaluate(
            """getComputedStyle(document.getElementById("ocw-here")).pointerEvents === "none" && !__geo.ok"""))
        pg.evaluate('document.documentElement.classList.remove("ocw-controls-hidden")')
        pg.evaluate('ocwHereRow(JSON.stringify({here:[236,12,284,60],scale:1}))')
        check("controls: no watch or sensor until tapped", pg.evaluate(
            "!__geo.ok && !pending.length && !__phone.listeners && !heard.length") and not g.state()["shown"])
        g.tap("#ocw-here")
        pg.evaluate("() => { window.old = __geo.ok; }")
        g.tap("#ocw-here")
        g.tap("#ocw-here")
        pg.evaluate("__geo.ok({coords:null})")
        pg.evaluate("for (const f of [old, __geo.ok]) f({coords:{latitude:0,longitude:0,accuracy:3}})")
        check("controls: only the current watch is heard and a missing fix is never zero",
              pg.evaluate("heard.join()") == "on,off,on,none,fix")
        check("controls: the fullscreen tip makes room for a notice or pin", pg.evaluate("""() => {
          function tip(state, note) {
            ocwHereShow(JSON.stringify({state, note}));
            return getComputedStyle(document.getElementById("ocw-screen-tip")).visibility === "visible";
          }
          return tip("off") && !tip("refused", "Permission denied") && !tip("on") && tip("off");
        }"""))
        pg.evaluate('ocwHereShow(JSON.stringify({state:"on"})); ocwLookShow(JSON.stringify({offered:true}))')
        pg.evaluate('document.getElementById("ocw-look").click()')
        check("controls: a scripted click cannot start sensors", pg.evaluate("!pending.length"))
        for _ in range(3):
            g.tap("#ocw-look")
        pg.evaluate('pending[0]("granted")')
        check("controls: a late permission does nothing", not g.state()["listeners"])
        pg.evaluate('pending[1]("granted")')
        check("controls: the new permission starts the sensors", g.state()["listeners"] == 1)
        pg.evaluate('ocwLookShow(JSON.stringify({offered:true,on:true,corrected:true,note:"Look around"}))')
        pg.evaluate("""() => {
          window.ocw.hudLayout = () => JSON.stringify({top_panel:[230,9,142,68]});
          ocwHereShow(JSON.stringify({state:"on",note:"Your location is shown."}));
        }""")
        pg.wait_for_function("""() => document.getElementById("ocw-look").getBoundingClientRect().top >
            document.getElementById("ocw-here-card").getBoundingClientRect().bottom""", timeout=5000)
        check("controls: the location note clears a tall ride panel", pg.evaluate(
            'document.getElementById("ocw-here-card").getBoundingClientRect().top > 77'))
        pg.evaluate('ocwHereShow(JSON.stringify({state:"on"})); ocwLookShow(JSON.stringify({offered:true,on:true,corrected:true,note:"Look around"}))')
        check("controls: reset clears a tall ride panel", g.state()["resetBox"][1] > 77)
        for row in (True, False):
            if not row:
                pg.evaluate('ocwHereRow("null"); document.documentElement.classList.add("ocw-controls-hidden")')
                check("controls: a watch can always be stopped", pg.evaluate(
                    """getComputedStyle(document.getElementById("ocw-here")).opacity === "1" """))
                pg.evaluate('document.documentElement.classList.remove("ocw-controls-hidden")')
            s = g.state()
            check(f"controls: everything on screen (row {row})", all(
                b and b[0] >= 0 and b[1] >= 0 and b[2] <= 390 and b[3] <= 844
                for b in (s["hereBox"], s["box"], s["noteBox"], s["resetBox"])), s)
        pg.evaluate("ocwJunction('[80,675,330,840]')")
        check("controls: the junction stays free", not g.state()["shown"])
        pg.evaluate("ocwJunction('null')")
        check("controls: back after the junction", g.state()["shown"])
        g.tap("#ocw-here")
        check("controls: the second tap stops both sensors and clears the bridge", pg.evaluate(
            "!__geo.ok && !__phone.listeners && looked.at(-1) === 'off'"))
        g.tap("#ocw-here")
        pg.evaluate("window.ondeviceorientationabsolute = null; delete DeviceOrientationEvent.requestPermission")
        g.tap("#ocw-look")
        pg.wait_for_function("__phone.listeners === 2", timeout=5000)
        pg.evaluate("""() => {
          for (const t of ["deviceorientation", "deviceorientationabsolute", "deviceorientation"])
            dispatchEvent(Object.assign(new Event(t), {alpha: 123, beta: 80, gamma: 0}));
        }""")
        check("controls: a late compass takes over from relative turns", pg.evaluate(
            "__phone.listeners === 1 && heard.filter(k => k === 'turn').length === 2"))
        pg.evaluate('window.dispatchEvent(new Event("pagehide"))')
        check("controls: leaving the page stops both watches and clears the bridge", pg.evaluate(
            "!__geo.ok && !__phone.listeners && looked.slice(-2).join() === 'turn,off'"))
        pg.goto(base + "buttons?insecure")
        pg.evaluate('ocwHereRow(JSON.stringify({here:[236,12,284,60],scale:1}))')
        g.tap("#ocw-here")
        check("controls: an insecure page without the API explains HTTPS", pg.evaluate(
            "!navigator.geolocation && heard.join() === 'on,insecure'"))
        g.end()

    def case_turn(browser):
        g = Phone(browser, "turn", "iphone", video=a.video)
        g.open()
        g.there()
        still(g)
        g.hold(0, 4, wait=100)
        g.tap("#ocw-look")
        g.pg.wait_for_timeout(1500)
        g.quiet()
        g.pg.wait_for_timeout(15000)  # the tiles around are in
        ahead = g.spot("north")
        n = len(g.asked)
        # Half a turn in half a second, and look at once.
        plan = [event("iphone", 180 * i / 31, 4) for i in range(32)]
        g.hold(0, 4, wait=800)
        g.pg.evaluate("(p) => { window.__phone.plan = p; }", plan)
        g.pg.wait_for_timeout(1200)
        # A software renderer may hold up the simulated phone timer. Wait
        # only for the last reading and the first frame that can show it.
        g.pg.wait_for_function("() => !window.__phone.plan.length")
        draw_frames(g.pg, 1, a.timeout)
        behind = g.spot("south-at-once")
        g.pg.wait_for_timeout(8000)
        later = g.spot("south-later")
        whole = abs(behind["mean"] - later["mean"]) < 4 and abs(behind["dev"] - later["dev"]) < 4
        check("turn: what lies behind is there at once", whole, (behind, later))
        check("turn: nothing is loaded for it", len(g.asked) == n, g.asked[n:][:5])
        check("turn: it is another picture", abs(ahead["mean"] - behind["mean"]) + abs(ahead["dev"] - behind["dev"]) > 1, (ahead, behind))
        # A calm full turn, for the video.
        plan = [event("iphone", 180 + 360 * i / 1250, 4 + 5 * math.sin(i / 200)) for i in range(1251)]
        g.pg.evaluate("(p) => { window.__phone.plan = p; }", plan)
        g.pg.wait_for_timeout(23000)
        g.end()

    def case_shots(browser):
        # On WebKit keep the same 1x viewport as test-web-here.py.
        g = Phone(browser, "shots", "android", scale=2 if a.engine == "chromium" else 1)
        g.open()
        g.there()
        still(g)
        g.console("hud on")
        # Close the first-ride fullscreen hint as a rider can.
        close = "#ocw-screen-tip button.close"
        if g.pg.locator(close).is_visible():
            g.tap(close)
        g.hold(0, 0, wait=100)
        g.tap("#ocw-look")
        s = g.until(lambda s: s["on"] and s["note"], 15)
        check("shots: phone view is on", s["on"] and s["listeners"] == 1, s)
        draw_frames(g.pg, 4, a.timeout)
        check("shots: no steering tip over the phone view", g.pg.evaluate(
            "JSON.parse(window.ocw.steer()).tip === false"))
        g.shot("safety")
        g.quiet()
        g.pg.wait_for_timeout(12000)
        for name, az, el in (("north", 0, 4), ("east", 90, 4), ("south", 180, 4), ("west", 270, 4), ("up", 0, 75), ("down", 0, -65)):
            g.hold(az, el, wait=4000)
            g.shot(name)
        g.end()

    cases = {k[5:]: v for k, v in locals().items() if k.startswith("case_")}
    with sync_playwright() as pw:
        browser = launch(pw, wb, a)
        for case in [c.strip() for c in a.cases.split(",") if c.strip()]:
            try:
                cases[case](browser)
            except Exception as e:  # noqa: BLE001
                check(f"{case}: run", False, repr(e))
            for g in pages:
                with open(os.path.join(a.out, f"{a.engine}-{g.case}.log"), "w") as f:
                    f.write("\n".join(g.said))
                try:
                    try:
                        g.shot("failed")
                    finally:
                        close_phone_context(g.ctx)
                except Exception:  # noqa: BLE001 - the page is gone
                    pass
            pages.clear()
        browser.close()
    httpd.shutdown()
    with open(os.path.join(a.out, f"{a.engine}.json"), "w") as f:
        json.dump(results, f, indent=1)
    failed = sum(not r["ok"] for r in results)
    print(f"{len(results) - failed} of {len(results)} checks passed")
    sys.exit(1 if failed or not results else 0)


if __name__ == "__main__":
    main()
