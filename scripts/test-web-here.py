#!/usr/bin/env python3
"""*Where I am* in the browser app (spec 3.2.9): the location button of the
button row, with a made-up location.

    scripts/test-web-here.py [--dir target/web] [--out DIR] [--engine chromium|webkit]
                             [--gl swiftshader|vulkan] [--cases ride,small,...] [--server-bin PATH]
                             [--video]

The site's map is signed by the preview's root, so the app is built with it:
WEB_GPU=webgl2 WEB_FEATURES=preview make web

Playwright (`make deps-webkit`), muted, made-up rider names. The browser's
navigator.geolocation is replaced before the page loads, so a case says when
which place comes; the places are public squares and harbours. The map is
read from the test site's static files (`--site`; read only); no game server
but the one the case `shared` starts on this machine.

- ride:    a phone (390 x 844) at Vaduz: nothing is asked before the tap;
           off, searching, on; the cathedral's square; the place moves, the
           rider stays; off; then the harbour of Puerto de la Cruz, another
           region: the map there, in the same page
- small:   320 x 568, 844 x 390, 820 x 1180 and a desktop window: the button
           is there, covers no neighbour and is inside the window
- refused, nofix, insecure, poor: the notes (a refusal, no answer, a page
           without https, a location to 3 km)
- outside: a place without a map: the nearest region is offered, nothing is
           loaded by itself
- shared:  a ride with others on a server of this machine (Chromium only;
           needs --server-bin): asked first, "Stay here" stays, "Go there"
           leaves

Every case ends with the privacy check: no request, no console line, no page
log line, no stored value and no address holds the location.

Writes OUT/<engine>-<case>-*.png, OUT/<engine>.json; exit 1 if a check failed.
"""
import argparse
import datetime
import importlib.util
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
VENV = os.environ.get("PLAYWRIGHT_VENV", os.path.expanduser("~/.cache/ocw/playwright-venv"))
# Public places.
START = (47.1410, 9.5210)
# (Not the town hall square: a published route starts there, so the list of
# maps holds its place.)
SQUARE = (47.13726, 9.52199)       # Vaduz, the street before the cathedral
SQUARE_2 = (47.13762, 9.52194)     # a few steps on
HARBOUR = (28.41745, -16.54935)     # Puerto de la Cruz, by the old harbour
OUTSIDE = (48.85837, 2.29448)      # Paris, the Eiffel Tower
CASES = "ride,small,refused,nofix,insecure,poor,outside,shared"

IPHONE = ("Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 "
          "(KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1")
ANDROID = ("Mozilla/5.0 (Linux; Android 14; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) "
           "Chrome/140.0.0.0 Mobile Safari/537.36")

GEO = """(() => {
  const g = window.__geo = {asked: 0, cleared: 0, ok: null, no: null, options: null};
  const geolocation = {
    watchPosition(ok, no, options) { g.asked++; g.ok = ok; g.no = no; g.options = options; return g.asked; },
    clearWatch() { g.cleared++; g.ok = g.no = null; },
    getCurrentPosition() { g.asked += 100; },
  };
  Object.defineProperty(Navigator.prototype, "geolocation", {get: () => geolocation, configurable: true});
  g.fix = (latitude, longitude, accuracy) => g.ok && g.ok({coords: {latitude, longitude, accuracy}, timestamp: Date.now()});
  g.fail = (code) => g.no && g.no({code, message: "made up"});
})();"""
INSECURE = "Object.defineProperty(window, 'isSecureContext', {get: () => false, configurable: true});"
STATE = """(() => { const b = document.getElementById('ocw-here'), c = document.getElementById('ocw-here-card');
  const vis = (e) => !!e && !e.hidden && getComputedStyle(e).visibility !== 'hidden' && getComputedStyle(e).display !== 'none';
  const box = (e) => { const r = e.getBoundingClientRect(); return [r.left, r.top, r.right, r.bottom]; };
  return {shown: vis(b), state: b && b.dataset.state, label: b && b.getAttribute('aria-label'), title: b && b.title,
    box: b && box(b), row: !!b && b.classList.contains('in-row'), card: vis(c), text: c ? c.querySelector('p').textContent : '',
    cardBox: c && box(c), ask: vis(c) && !c.querySelector('.yes').hidden, asked: window.__geo.asked, cleared: window.__geo.cleared}; })()"""
STORED = """(() => { const o = {url: location.href, state: JSON.stringify(history.state), cookie: document.cookie};
  for (const s of ['localStorage', 'sessionStorage']) for (let i = 0; i < window[s].length; i++) {
    const k = window[s].key(i); o[s + ':' + k] = window[s].getItem(k); }
  if (window.ocwLog) o.log = window.ocwLog.lines().join('\\n');
  if (window.ocw && window.ocw.heap) try { o.heap = window.ocw.heap(); } catch (e) {}
  return o; })()"""


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def free_udp_port():
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--dir", default=os.path.join(ROOT, "target", "web"))
    p.add_argument("--out", default=os.path.join(ROOT, "test-output", datetime.date.today().isoformat(), "web-my-location"))
    p.add_argument("--engine", default="chromium", choices=["chromium", "webkit"])
    p.add_argument("--gl", default="swiftshader", choices=["swiftshader", "vulkan"])
    p.add_argument("--cases", default=CASES)
    p.add_argument("--site", default="https://ocw-test.newk.it", help="the site whose worlds/ are read")
    p.add_argument("--server-bin", default=os.path.join(ROOT, "target", "release", "ocw-server"))
    p.add_argument("--video", action="store_true", help="record the case ride")
    p.add_argument("--timeout", type=float, default=300.0)
    a = p.parse_args()
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        py = os.path.join(VENV, "bin", "python")
        if sys.executable == py or not os.path.exists(py):
            print("test-web-here: no Playwright here - run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    serve, wb = load("web_serve", "web-serve.py"), load("web_browser", "web_browser.py")
    os.makedirs(a.out, exist_ok=True)
    httpd = serve.server(os.path.abspath(a.dir))
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{httpd.server_address[1]}/"
    earth = f"{a.site}/worlds/earth/root.json"
    results = []

    pages = []

    def check(name, ok, detail=""):
        results.append({"name": name, "ok": bool(ok), "detail": str(detail)[:900]})
        print(("PASS " if ok else "FAIL ") + f"{a.engine} {name}  {str(detail)[:400]}", flush=True)

    class Page:
        """One page of a case, with everything it said and asked for."""

        def __init__(self, browser, case, size, touch=True, init="", video=False):
            self.case, self.said, self.asked, self.places, self.menu = case, [], [], [], False
            more = {"record_video_dir": os.path.join(a.out, "video-tmp"), "record_video_size": size} if video else {}
            if touch:
                more.update(is_mobile=True, user_agent=IPHONE if a.engine == "webkit" else ANDROID)
            # (Chromium at 1: scripts/test-web-touch.py says why.)
            self.ctx = browser.new_context(viewport=size, screen=size, has_touch=touch,
                                           device_scale_factor=2 if touch and a.engine == "webkit" else 1, **more)
            pages.append(self)
            self.ctx.add_init_script(GEO + init)
            # The public server's list: the test site's files stand in.
            self.ctx.route(re.compile(r"^https://ocw-files\.newk\.it/worlds/"), self.instead)
            self.pg = self.ctx.new_page()
            self.touch = touch
            self.pg.on("console", lambda m: self.said.append(m.text))
            self.pg.on("pageerror", lambda e: self.said.append(f"pageerror {e}"))
            self.pg.on("request", lambda r: self.asked.append(r.url + " " + (r.post_data or "" if r.method == "POST" else "")))
            self.pg.on("websocket", lambda w: self.asked.append(w.url))

        def instead(self, route):
            url = route.request.url.replace("https://ocw-files.newk.it", a.site)
            try:
                route.fulfill(response=route.fetch(url=url))
            except Exception:  # noqa: BLE001 - the page went
                pass

        def open(self, query):
            self.pg.goto(f"{base}?{query}&bots=0{'&touch=on' if self.touch else ''}&auth=off&gpu=webgl2&quality=low")
            self.rides()

        def rides(self):
            self.pg.wait_for_function(
                "(() => { try { return window.ocwFrames > 20 && document.getElementById('ocw-status').hidden"
                " && JSON.parse(window.ocw.steer() || '{}').riding; } catch (e) { return false; } })()",
                timeout=a.timeout * 1000)
            self.pg.wait_for_timeout(2500)

        def state(self):
            return self.pg.evaluate(STATE)

        def until(self, pred, timeout=60.0):
            end = time.time() + timeout
            s = self.state()
            while time.time() < end and not pred(s):
                self.pg.wait_for_timeout(200)
                s = self.state()
            return s

        def tap(self, sel="#ocw-here"):
            self.pg.tap(sel) if self.touch else self.pg.click(sel)

        def fix(self, at, accuracy=8.0):
            self.places.append(at)
            self.pg.evaluate("(p) => window.__geo.fix(p[0], p[1], p[2])", [at[0], at[1], accuracy])

        def shot(self, what):
            path = os.path.join(a.out, f"{a.engine}-{self.case}-{what}.png")
            self.pg.screenshot(path=path)
            return path

        def where(self):
            """The ride's own place, as About this place says it (the menu)."""
            self.menu = True
            self.pg.evaluate("window.ocw.console('menu place-info')")
            text = ""
            for _ in range(40):
                self.pg.wait_for_timeout(200)
                m = json.loads(self.pg.evaluate("window.ocw.menu()") or "{}")
                text = " | ".join(m.get("items") or [])
                if m.get("title", "").startswith("About") and re.search(r"\d+\.\d+", text):
                    break
            self.pg.evaluate("window.ocw.console('menu close')")
            self.pg.wait_for_timeout(600)
            at = re.search(r"(-?\d+\.\d+)°? ?([NS]?),? *(-?\d+\.\d+)°? ?([EW]?)", text)
            return at and (float(at[1]) * (-1 if at[2] == "S" else 1), float(at[3]) * (-1 if at[4] == "W" else 1))

        def end(self):
            """The privacy check, the page errors."""
            kept = self.pg.evaluate(STORED)
            leaks = []

            def listed(text):
                return '"track"' in text and '"climbs"' in text

            for at in self.places:
                # Cut or rounded to about a hundred metres; the longitude to
                # ten (a time in seconds looks like a shorter one).
                for v, n in ((abs(at[0]), 3), (abs(at[1]), 4)):
                    for t in {f"{v:.{n}f}", f"{int(v * 10 ** n) / 10 ** n:.{n}f}"}:
                        find = re.compile(r"(?<![\d.])" + re.escape(t))
                        for what, texts in (("request", self.asked), ("console", self.said), ("stored", [f"{k}={x}" for k, x in kept.items()])):
                            leaks += [f"{what}: {x[max(0, m.start() - 60):][:140]}" for x in texts if not listed(x)
                                      for m in [find.search(x)] if m]
                # The kept list of maps has its routes' own points, some in
                # the same street: only the place itself counts there.
                leaks += [f"stored: {k}" for k, x in kept.items() if listed(x) and any(f"{abs(v):.5f}" in x for v in at)]
            check(f"{self.case}: the location is in no request, line, stored value or address", not leaks, leaks[:4] or
                  f"{len(self.asked)} requests, {len(self.said)} lines, {len(kept)} values")
            hosts = {re.sub(r"^\w+://([^/:]+).*", r"\1", u, flags=re.S) for u in self.asked if "://" in u}
            # (The menu's place page, which where() opens, asks the public
            # server for its open rooms, as it does for every rider.)
            other = {h for h in hosts if h not in ("127.0.0.1", "ocw-files.newk.it", *(["ocw.newk.it"] if self.menu else []), re.sub(r"^https?://", "", a.site))}
            check(f"{self.case}: no other site is asked", not other, (sorted(hosts), [u[:120] for u in self.asked if "//ocw.newk.it" in u][:3]))
            errors = [s for s in self.said if s.startswith("pageerror") or "panicked" in s]
            check(f"{self.case}: no page error", not errors, errors[:3])
            with open(os.path.join(a.out, f"{a.engine}-{self.case}.log"), "w") as f:
                f.write("\n".join(self.said))
            video = self.pg.video if a.video and self.case == "ride" else None
            self.ctx.close()
            pages.remove(self)
            if video:
                shutil.move(video.path(), os.path.join(a.out, f"{a.engine}-ride.webm"))
                shutil.rmtree(os.path.join(a.out, "video-tmp"), ignore_errors=True)

    def km(p, q):
        import math
        x = math.radians(q[1] - p[1]) * math.cos(math.radians((p[0] + q[0]) / 2))
        return 6371.0 * math.hypot(math.radians(q[0] - p[0]), x)

    def near(name, page, at, limit):
        w = page.where()
        # (No place in the detail: this file's output is kept.)
        check(name, w is not None and km(w, at) < limit, None if w is None else f"{km(w, at):.2f} km from it")

    phone = {"width": 390, "height": 844}
    vaduz = f"world={earth}%23{START[0]},{START[1]}&free=1"

    def case_ride(browser):
        g = Page(browser, "ride", phone, video=a.video)
        g.open(vaduz + "&name=Ada%20Rider")
        s = g.until(lambda s: s["shown"])
        check("ride: the button is in the row, off, nothing asked", s["shown"] and s["row"] and s["state"] == "off" and s["asked"] == 0, s)
        g.shot("1-off")
        g.tap()
        s = g.until(lambda s: s["state"] == "searching", 10)
        check("ride: a tap asks the browser and searches", s["state"] == "searching" and s["asked"] == 1, s)
        g.shot("2-searching")
        g.fix(SQUARE)
        s = g.until(lambda s: s["state"] == "on" or s["ask"], 90)
        if s["ask"]:
            g.tap("#ocw-here-card .yes")
            s = g.until(lambda s: s["state"] == "on", 90)
        check("ride: the location is on", s["state"] == "on", s)
        g.pg.wait_for_timeout(1000)
        g.rides()
        g.shot("3-on")
        if g.state()["card"]:
            g.tap("#ocw-here-card .no")
        g.pg.wait_for_timeout(500)
        g.shot("3b-pin-ahead")
        near("ride: the rider is on the road there", g, SQUARE, 0.35)
        g.pg.wait_for_timeout(7000)
        g.shot("4-there")
        g.fix(SQUARE_2, 5.0)
        g.pg.wait_for_timeout(4000)
        g.shot("5-moved")
        near("ride: the rider is not dragged along", g, SQUARE, 0.35)
        g.tap()
        s = g.until(lambda s: s["state"] == "off", 10)
        check("ride: a second tap ends it", s["state"] == "off" and s["cleared"] == 1 and not s["card"], s)
        g.pg.wait_for_timeout(1500)
        g.shot("6-off-again")
        # Another region, in the same page.
        g.pg.evaluate("window.__same = 1")
        g.tap()
        g.fix(HARBOUR, 12.0)
        s = g.until(lambda s: s["state"] == "on" or s["ask"], 90)
        if s["ask"]:
            g.shot("7-asked")
            g.tap("#ocw-here-card .yes")
        g.pg.wait_for_timeout(3000)
        g.shot("8-loading")
        g.rides()
        s = g.until(lambda s: s["state"] == "on", 60)
        check("ride: the harbour's map, in the same page", s["state"] == "on" and g.pg.evaluate("window.__same") == 1, s)
        if g.state()["card"]:
            g.tap("#ocw-here-card .no")
        g.pg.wait_for_timeout(500)
        g.shot("9-harbour")
        near("ride: the rider is on the road at the harbour", g, HARBOUR, 0.6)
        frames = g.pg.evaluate("window.ocwFrames")
        g.pg.wait_for_timeout(3000)
        check("ride: it goes on drawing", g.pg.evaluate("window.ocwFrames") > frames + 5)
        g.end()

    def case_small(browser):
        sizes = {"320x568": (320, 568, True), "844x390": (844, 390, True), "820x1180": (820, 1180, True), "1280x720": (1280, 720, False)}
        for name, (w, h, touch) in sizes.items():
            g = Page(browser, f"small-{name}", {"width": w, "height": h}, touch=touch)
            g.open("route=hills&name=Bea%20Climber")
            s = g.until(lambda s: s["shown"], 15)
            boxes = g.pg.evaluate("""(() => { const h = JSON.parse(window.ocw.hudLayout() || '{}'), o = {};
              for (const k of ['top_panel', 'top_right', 'console_button']) if (h[k]) o[k] = h[k];
              (h.buttons || []).forEach((b, i) => o['button' + i] = b);
              const d = document.getElementById('ocw-devices-show'), r = d.getBoundingClientRect();
              if (!d.hidden && r.width) o.devices = [r.left, r.top, r.width, r.height];
              return o; })()""")
            b = s["box"]
            hit = [k for k, r in boxes.items() if b[0] < r[0] + r[2] - 0.5 and r[0] < b[2] - 0.5 and b[1] < r[1] + r[3] - 0.5 and r[1] < b[3] - 0.5]
            inside = b[0] >= 0 and b[1] >= 0 and b[2] <= w and b[3] <= h
            check(f"small: {name}: there, inside the window, over nothing", s["shown"] and inside and not hit, (b, hit, boxes))
            g.shot("row")
            g.tap()
            g.pg.evaluate("window.__geo.fail(1)")
            s = g.until(lambda s: s["card"], 15)
            c = s["cardBox"]
            check(f"small: {name}: the note is inside the window", s["card"] and c[0] >= 0 and c[1] >= 0 and c[2] <= w + 0.5 and c[3] <= h + 0.5, c)
            g.shot("note")
            g.end()

    def note(browser, case, words, act, init="", wait=20, state="refused"):
        g = Page(browser, case, phone, init=init)
        g.open("route=hills&name=Bea%20Climber")
        g.until(lambda s: s["shown"])
        g.tap()
        act(g)
        s = g.until(lambda s: s["card"], wait)
        check(f"{case}: the note says it", s["state"] == state and all(w in s["text"] for w in words), s)
        g.shot("note")
        g.tap("#ocw-here-card .no")
        s = g.until(lambda s: not s["card"], 5)
        check(f"{case}: OK closes it", not s["card"], s)
        # The next tap asks again.
        n = s["asked"]
        if case in ("refused", "nofix"):
            g.tap()
            s = g.until(lambda s: s["state"] == "searching", 5)
            check(f"{case}: the next tap asks again", s["asked"] == n + 1 and s["state"] == "searching", s)
        g.end()

    def case_refused(browser):
        note(browser, "refused", ["not allowed"], lambda g: g.pg.evaluate("window.__geo.fail(1)"))

    def case_nofix(browser):
        note(browser, "nofix", ["found no location"], lambda g: g.pg.evaluate("window.__geo.fail(3)"), wait=40)

    def case_insecure(browser):
        g = Page(browser, "insecure", phone)
        g.open("route=hills&name=Bea%20Climber")
        g.until(lambda s: s["shown"])
        # (Only now: the page itself needs a secure one to start.)
        g.pg.evaluate(INSECURE)
        g.tap()
        s = g.until(lambda s: s["card"], 15)
        check("insecure: says https, asks nothing", "https" in s["text"] and s["asked"] == 0 and s["state"] == "refused", s)
        g.shot("note")
        g.end()

    def case_poor(browser):
        g = Page(browser, "poor", phone)
        g.open(vaduz + "&name=Cy%20Sprinter")
        g.until(lambda s: s["shown"])
        g.tap()
        g.fix(SQUARE, 3000.0)
        s = g.until(lambda s: s["card"], 60)
        if s["ask"]:
            g.tap("#ocw-here-card .yes")
        check("poor: says how poor", "only to about" in s["text"], s)
        g.shot("note")
        g.pg.wait_for_timeout(3000)
        if g.state()["card"]:
            g.tap("#ocw-here-card .no")
        g.pg.wait_for_timeout(500)
        g.shot("circle")
        g.end()

    def case_outside(browser):
        g = Page(browser, "outside", phone)
        g.open("route=hills&name=Dee%20Tourer")
        g.until(lambda s: s["shown"])
        g.tap()
        g.fix(OUTSIDE)
        s = g.until(lambda s: s["ask"] or s["state"] == "refused", 90)
        check("outside: the nearest region is offered", s["ask"], s)
        g.shot("asked")
        g.pg.wait_for_timeout(2000)
        riding = json.loads(g.pg.evaluate("window.ocw.steer()") or "{}").get("riding")
        check("outside: nothing is loaded by itself", riding, riding)
        g.tap("#ocw-here-card .no")
        s = g.until(lambda s: not s["ask"], 5)
        check("outside: no is no", not s["ask"] and s["state"] == "off", s)
        g.end()

    def case_shared(browser):
        if a.engine != "chromium" or not os.path.exists(a.server_bin):
            print(f"{a.engine} shared: SKIPPED (Chromium and --server-bin needed)")
            return
        info_file = os.path.join(a.out, "server-info.json")
        with open(os.path.join(a.out, "server.log"), "w") as log:
            server = subprocess.Popen(
                [a.server_bin, "--listen", f"127.0.0.1:{free_udp_port()}", "--webtransport", f"127.0.0.1:{free_udp_port()}",
                 "--web-info-file", info_file, "--test-route", "hills", "--bots", "2"], stdout=log, stderr=subprocess.STDOUT)
            try:
                for _ in range(100):
                    if os.path.exists(info_file):
                        break
                    time.sleep(0.2)
                time.sleep(0.5)
                with open(info_file) as f:
                    info = json.load(f)
                os.remove(info_file)
                g = Page(browser, "shared", phone)
                g.open(info["query"].lstrip("?") + "&route=hills&name=Eve%20Pedaller")
                g.until(lambda s: s["shown"])
                g.tap()
                g.fix(SQUARE)
                s = g.until(lambda s: s["ask"], 90)
                check("shared: asks before leaving the others", s["ask"] and "with the others" in s["text"], s)
                g.shot("asked")
                g.tap("#ocw-here-card .no")
                g.pg.wait_for_timeout(1500)
                check("shared: Stay here stays", "server=" in g.pg.url and not g.state()["ask"], g.state())
                if g.state()["state"] != "off":
                    g.tap()
                    g.pg.wait_for_timeout(500)
                g.tap()
                g.fix(SQUARE)
                g.until(lambda s: s["ask"], 90)
                g.tap("#ocw-here-card .yes")
                g.pg.wait_for_timeout(3000)
                g.rides()
                near("shared: Go there rides alone there", g, SQUARE, 0.35)
                check("shared: the address names the room no more", "server=" not in g.pg.url)
                g.shot("alone")
                g.end()
            finally:
                server.terminate()
                server.wait(10)
        with open(os.path.join(a.out, "server.log")) as f:
            text = f.read()
        check("shared: the server's log says nothing of it", not any(f"{v:.3f}" in text for v in SQUARE))

    cases = {k[5:]: v for k, v in locals().items() if k.startswith("case_")}
    with sync_playwright() as pw:
        if a.engine == "webkit":
            browser = wb.mute_browser(pw.webkit.launch())
        else:
            gl = (["--use-angle=swiftshader", "--enable-unsafe-swiftshader"] if a.gl == "swiftshader"
                  else ["--enable-features=Vulkan", "--use-angle=vulkan"])
            browser = wb.mute_browser(pw.chromium.launch(executable_path=wb.find(), args=[
                "--ignore-gpu-blocklist", "--no-proxy-server", "--password-store=basic", *gl, *wb.MUTE_FLAGS]))
        for case in [c.strip() for c in a.cases.split(",") if c.strip()]:
            try:
                cases[case](browser)
            except Exception as e:  # noqa: BLE001
                check(f"{case}: run", False, repr(e))
            for g in pages:
                with open(os.path.join(a.out, f"{a.engine}-{g.case}.log"), "w") as f:
                    f.write("\n".join(g.said))
                try:
                    g.shot("failed")
                    g.ctx.close()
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
