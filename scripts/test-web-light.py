#!/usr/bin/env python3
"""The light version of phones and tablets (spec 14 Phase 10, 10G; 11.4).

    scripts/test-web-light.py [--dir target/web] [--out test-output/web-light]
                              [--cases links,closed,looks,rides] [--software]

The real page (index.html, ocw-gpu.js) in WebKit (iPhone, iPad, Safari on a
Mac) and Chromium (Android phone and tablet, Quest, a touch laptop, Chrome,
Firefox), each with that device's user agent, touch points and pointer:

  links    every way into a ride – the start page's cards, a test route, a
           world, "Ride now" (?together=1), a room's join link, Where to
           ride, the account page's workshop, a sign-in coming back – gives
           a device the same version without a parameter or a crash, the
           address stays as it was, a choice of the rider wins, and the
           start page's box and text fit the device;
  closed   the browser closes the page in the ride (no pagehide): one level
           lighter each time, remembered for the next visit, forgotten by an
           update of the app; not when the page was in the background; after
           the last level a card with a test route that starts;
  looks    a phone held sideways: nothing on the loading screen lies on
           another line of it, the last card can be scrolled;
  rides    the real app by its plain link on an iPhone and an Android phone:
           the light version runs, its quiet line stands on the loading
           screen and is gone in the ride; a closed page and a quality
           chosen in the ride reach the app and the page's memory of them;
           pictures, load time, memory.
           With --before (a build without the light version) only the
           pictures and numbers.

`links`, `closed` and `looks` load a stand-in for the app's module (the page's own
part is what they test), so they take seconds. The rules alone are also
tested as a table with Node.js (scripts/test_web_light_rules.py), with DEVICES
below. Needs `make web` and `make deps-webkit`; exits 0 when all passed.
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
sys.path.insert(0, HERE)
import web_browser  # noqa: E402
from web_browser import MUTE_FLAGS, mute_browser  # noqa: E402  (no sound: spec 11.4)

VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
APPLE, GOOGLE = "Apple Computer, Inc.", "Google Inc."
WK, KHTML = "AppleWebKit/605.1.15 (KHTML, like Gecko)", "AppleWebKit/537.36 (KHTML, like Gecko)"

# Each device: the engine its test runs in, its window (CSS px, pixel
# ratio), what its browser says (`uad`: navigator.userAgentData.mobile,
# None: no such API), and what it must get: the kind, the first level, the
# GPU API with a WebGPU adapter there, and the app's memory mode as the page
# hands it over (None: the app's own rule).
DEVICES = {
    "iphone": dict(engine="webkit", size=(393, 852, 3), ua=f"Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) {WK} Version/26.0 Mobile/15E148 Safari/604.1",
                   platform="iPhone", vendor=APPLE, touch=5, coarse=True, uad=None,
                   kind="phone", level="saver", gpu="webgl2", memory="saver"),
    "iphone-firefox": dict(engine="webkit", size=(430, 932, 3), ua=f"Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) {WK} FxiOS/145.0 Mobile/15E148 Safari/605.1.15",
                           platform="iPhone", vendor=APPLE, touch=5, coarse=True, uad=None,
                           kind="phone", level="saver", gpu="webgl2", memory="saver"),
    "ipad-as-mac": dict(engine="webkit", size=(820, 1180, 2), ua=f"Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) {WK} Version/26.0 Safari/605.1.15",
                        platform="MacIntel", vendor=APPLE, touch=5, coarse=True, uad=None,
                        kind="tablet", level="saver", gpu="webgl2", memory="saver"),
    "android-phone": dict(engine="chromium", size=(412, 915, 2.6), ua=f"Mozilla/5.0 (Linux; Android 10; K) {KHTML} Chrome/158.0.0.0 Mobile Safari/537.36",
                          platform="Linux armv81", vendor=GOOGLE, touch=5, coarse=True, uad=True,
                          kind="phone", level="phone", gpu="webgl2", memory="phone"),
    "android-firefox": dict(engine="chromium", size=(412, 915, 2.6), ua="Mozilla/5.0 (Android 15; Mobile; rv:145.0) Gecko/145.0 Firefox/145.0",
                            platform="Linux aarch64", vendor="", touch=5, coarse=True, uad=None,
                            kind="phone", level="phone", gpu="webgl2", memory="phone"),
    "android-tablet": dict(engine="chromium", size=(800, 1280, 2), ua=f"Mozilla/5.0 (Linux; Android 10; K) {KHTML} Chrome/158.0.0.0 Safari/537.36",
                           platform="Linux armv81", vendor=GOOGLE, touch=10, coarse=True, uad=False,
                           kind="tablet", level="phone", gpu="webgl2", memory="phone"),
    # A large Android tablet asks for desktop pages by itself.
    "android-tablet-desktop-site": dict(engine="chromium", size=(1280, 800, 2), ua=f"Mozilla/5.0 (X11; Linux x86_64) {KHTML} Chrome/158.0.0.0 Safari/537.36",
                                        platform="Linux armv81", vendor=GOOGLE, touch=10, coarse=True, uad=False,
                                        kind="tablet", level="phone", gpu="webgl2", memory="phone"),
    "quest": dict(engine="chromium", size=(1280, 720, 1), ua=f"Mozilla/5.0 (X11; Linux x86_64; Quest 3) {KHTML} OculusBrowser/41.0.0.0 SamsungBrowser/4.0 Chrome/158.0.0.0 VR Safari/537.36",
                  platform="Linux armv81", vendor=GOOGLE, touch=5, coarse=False, uad=False,
                  kind="headset", level="full", gpu="webgl2", memory=None),
    "quest-mobile-site": dict(engine="chromium", size=(1280, 720, 1), ua=f"Mozilla/5.0 (Linux; Android 14; Quest 3) {KHTML} OculusBrowser/41.0.0.0 SamsungBrowser/4.0 Chrome/158.0.0.0 Mobile VR Safari/537.36",
                              platform="Linux armv81", vendor=GOOGLE, touch=5, coarse=True, uad=True,
                              kind="headset", level="full", gpu="webgl2", memory=None),
    "touch-laptop-mouse": dict(engine="chromium", size=(1366, 768, 1), ua=f"Mozilla/5.0 (Windows NT 10.0; Win64; x64) {KHTML} Chrome/158.0.0.0 Safari/537.36",
                               platform="Win32", vendor=GOOGLE, touch=10, coarse=False, uad=False,
                               kind="computer", level="full", gpu="webgpu", memory=None),
    # The same laptop folded into a tablet: its main pointer is a finger.
    "touch-laptop-folded": dict(engine="chromium", size=(1366, 768, 1), ua=f"Mozilla/5.0 (Windows NT 10.0; Win64; x64) {KHTML} Chrome/158.0.0.0 Safari/537.36",
                                platform="Win32", vendor=GOOGLE, touch=10, coarse=True, uad=False,
                                kind="computer", level="full", gpu="webgpu", memory=None),
    "touch-chromebook": dict(engine="chromium", size=(1366, 768, 1), ua=f"Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) {KHTML} Chrome/158.0.0.0 Safari/537.36",
                             platform="Linux x86_64", vendor=GOOGLE, touch=10, coarse=True, uad=False,
                             kind="computer", level="full", gpu="webgpu", memory=None),
    "mac-safari": dict(engine="webkit", size=(1280, 720, 1), ua=f"Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) {WK} Version/26.0 Safari/605.1.15",
                       platform="MacIntel", vendor=APPLE, touch=0, coarse=False, uad=None,
                       kind="computer", level="full", gpu="webgl2", memory=None),
    "pc-chrome": dict(engine="chromium", size=(1280, 720, 1), ua=f"Mozilla/5.0 (X11; Linux x86_64) {KHTML} Chrome/158.0.0.0 Safari/537.36",
                      platform="Linux x86_64", vendor=GOOGLE, touch=0, coarse=False, uad=False,
                      kind="computer", level="full", gpu="webgpu", memory=None),
    "pc-firefox": dict(engine="chromium", size=(1280, 720, 1), ua="Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:145.0) Gecko/20100101 Firefox/145.0",
                       platform="Win32", vendor="", touch=0, coarse=False, uad=None,
                       kind="computer", level="full", gpu="webgpu", memory=None),
}
HANDHELDS = [n for n, d in DEVICES.items() if d["kind"] in ("phone", "tablet")]

# The start page's rides and the public server, all made up; no request
# leaves the machine.
HOST = "https://ocw.example"
START = [{"title": "Hills (test route)", "text": "A test loop.", "query": "route=hills"},
         {"title": "Liechtenstein: free ride", "text": "Real roads.", "query": "world=liechtenstein&free=1"},
         {"title": "Ride together", "text": "Everyone on the server.", "query": "together=1"}]
JOIN = {"webtransport": "https://ocw.example:47801", "cert_hashes": ["ab" * 32], "world": "liechtenstein"}
# The ways into a ride: the page's query, or a start page card's number.
WAYS = {
    "start page, test route": 0,
    "start page, world": 1,
    "start page, together": 2,
    "a test route's link": "?route=hills",
    "a world's link": "?world=liechtenstein&route=vaduz-malbun",
    "home page, Ride now": "?together=1",
    "a room's join link": "?together=1&room=ride-7",
    "Where to ride": "?world=liechtenstein&free=1&near=10,20",
    "a sign-in coming back": "?code=made-up&state=made-up",
}

# The account page's workshop link leaves for the workshop app beside the
# page (apps/workshop/web), which takes the same decision for its graphics.
WORKSHOP = "?open=workshop"
WORKSHOP_WEB = os.path.join(os.path.dirname(HERE), "apps", "workshop", "web")

# The app's stand-in: the page starts it, it shows the ride at once.
STUB = """
export default async function init(o) {
  try { const r = await o.module_or_path; if (r && r.body) await r.arrayBuffer(); } catch (e) { /* the page's */ }
  window.__started = (window.__started || 0) + 1;
  const status = document.getElementById("ocw-status");
  if (status && window.__stay) {
    status.dataset.owner = "app";
    status.innerHTML = window.ocwLoadingHtml("Loading Liechtenstein", window.__stay, 31)
      + '<div class="ocw-load-details">\u2713 manifest 0.1 MB\\n3 of 9 tiles, 4.2 MB</div>';
  } else if (status) status.hidden = true;
}
export const menu = () => "{}", hudMap = () => "{}", hudLayout = () => "{}", steer = () => "{}", audio = () => "null",
  devices = () => "null", connectDevice = () => "", addAntStick = () => "";
"""


def device_script(d):
    """What the device's browser says, before the page's scripts run."""
    uad = "undefined" if d["uad"] is None else json.dumps({"mobile": d["uad"]})
    return f"""(() => {{
      const say = {{userAgent: {json.dumps(d["ua"])}, platform: {json.dumps(d["platform"])},
        vendor: {json.dumps(d["vendor"])}, maxTouchPoints: {d["touch"]}, userAgentData: {uad}}};
      for (const [k, v] of Object.entries(say)) {{
        Object.defineProperty(Navigator.prototype, k, {{get: () => v, configurable: true}});
      }}
      const mm = window.matchMedia.bind(window);
      window.matchMedia = (q) => {{
        const m = mm(q);
        if (!/^\\(pointer: (coarse|fine)\\)$/.test(q)) return m;
        return {{matches: q.includes("coarse") === {json.dumps(d["coarse"])}, media: q, addEventListener() {{}},
          removeEventListener() {{}}, addListener() {{}}, removeListener() {{}}}};
      }};
      if (location.search.includes("state=")) {{
        try {{ sessionStorage.setItem("ocw.account.pending", JSON.stringify({{query: "?route=hills"}})); }} catch (e) {{ }}
      }}
    }})();"""


# A WebGPU adapter that answers (WebKit on Linux has none, and the page's
# choice must not hang on this machine's GPU).
FAKE_GPU = """
Object.defineProperty(Navigator.prototype, "gpu", {configurable: true, get: () => ({
  requestAdapter: async () => ({features: new Set(), limits: {}, info: {vendor: "arm", architecture: "valhall"}}),
  getPreferredCanvasFormat: () => "bgra8unorm"})});
"""


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def in_venv():
    try:
        import playwright  # noqa: F401
        return True
    except ImportError:
        return False


class Tester:
    def __init__(self, a, pw, root, base):
        self.a, self.root, self.base = a, root, base
        self.checks, self.lines, self.shots, self.numbers = [], [], [], {}
        self.t0 = time.time()
        chromium = ["--ignore-gpu-blocklist", "--no-proxy-server", "--password-store=basic", *MUTE_FLAGS]
        chromium += (["--use-angle=swiftshader", "--enable-unsafe-swiftshader"] if a.software
                     else ["--enable-unsafe-webgpu", "--enable-features=Vulkan,WebGPUService", "--use-angle=vulkan"]
                     if sys.platform == "linux" else [])
        self.webkit, self.contexts = pw.webkit, 0
        self.browsers = {
            "webkit": mute_browser(pw.webkit.launch()),
            "chromium": mute_browser(pw.chromium.launch(executable_path=web_browser.find(), args=chromium,
                                                        env=web_browser.browser_env())),
        }

    def check(self, name, ok, detail=""):
        self.checks.append({"check": name, "ok": bool(ok), "detail": str(detail)[:900]})
        print(f"{'ok  ' if ok else 'FAIL'} {name}{'' if ok else ': ' + str(detail)[:600]}", flush=True)
        return ok

    def context(self, name, stub=True, build="1.0.0", fake_gpu=True):
        d = DEVICES[name]
        w, h, dpr = d["size"]
        kw = {"is_mobile": True} if d["kind"] in ("phone", "tablet") else {}
        # Playwright's WebKit on macOS loads nothing any more in its 64th
        # context, not even a plain page: a fresh one in time.
        self.contexts += d["engine"] == "webkit"
        if self.contexts > 25 and not self.browsers["webkit"].contexts:
            self.browsers["webkit"].close()
            self.browsers["webkit"] = mute_browser(self.webkit.launch())
            self.contexts = 1
        ctx = self.browsers[d["engine"]].new_context(viewport={"width": w, "height": h}, device_scale_factor=dpr,
                                                     has_touch=d["touch"] > 0, user_agent=d["ua"], **kw)
        ctx.add_init_script(device_script(d))
        if fake_gpu:
            ctx.add_init_script(FAKE_GPU)
        ctx.config = {"channel": "preview", "version": build, "build": build, "worlds": "worlds/", "voice": "",
                      "signin": "", "brand_font": "", "start": START, "server": HOST + "/join.json"}
        ctx.asked = []

        def fulfil(route, body, kind="application/json"):
            route.fulfill(status=200, content_type=kind, body=body,
                          headers={"Access-Control-Allow-Origin": "*"})
        ctx.route("**/config.json", lambda r: fulfil(r, json.dumps(ctx.config)))
        ctx.route(HOST + "/**", lambda r: fulfil(r, json.dumps(JOIN)))
        if stub:
            ctx.route("**/ocw_web*.js", lambda r: (ctx.asked.append(r.request.url.split("/")[-1]),
                                                   fulfil(r, STUB, "text/javascript"))[1])
            ctx.route("**/ocw_web*.wasm", lambda r: fulfil(r, "stand-in", "application/wasm"))
            ctx.route("**/ocw_workshop*.js", lambda r: (ctx.asked.append(r.request.url.split("/")[-1]),
                                                        fulfil(r, STUB, "text/javascript"))[1])
            ctx.route("**/ocw_workshop*.wasm", lambda r: fulfil(r, "stand-in", "application/wasm"))
            ctx.route("**/workshop/?open=*", lambda r: fulfil(r, open(os.path.join(WORKSHOP_WEB, "index.html")).read(), "text/html"))
            ctx.route("**/workshop/ocw-gpu.js", lambda r: fulfil(
                r, open(os.path.join(self.a.dir, "ocw-gpu.js")).read(), "text/javascript"))
        return ctx

    def page(self, ctx, label):
        pg = ctx.new_page()
        pg.said = []

        def said(m):
            pg.said.append(m.text)
            self.lines.append(f"[{label}] {time.time() - self.t0:7.2f} s  {m.type}: {m.text[:600]}")
        pg.on("console", said)
        pg.on("pageerror", lambda e: self.lines.append(f"[{label}] PAGEERROR {e}"))
        return pg

    def answers(self):
        """After a page that did not load: who hangs, the server here or the
        browser (a fresh one asks too)."""
        import urllib.request
        for what, ask in (("this script", lambda: urllib.request.urlopen(self.root, timeout=5).status),
                          ("the same WebKit", lambda: self.ask(self.browsers["webkit"])),
                          ("a fresh WebKit", lambda: self.ask(None))):
            try:
                print(f"  the page's server answers {what}: {ask()}", flush=True)
            except Exception as e:  # noqa: BLE001
                print(f"  the page's server does not answer {what}: {str(e)[:120]}", flush=True)

    def ask(self, browser):
        fresh = browser or mute_browser(self.webkit.launch())
        try:
            pg = fresh.new_context().new_page()
            return pg.goto(self.root + "ocw-gpu.js", timeout=8000).status
        finally:
            if not browser:
                fresh.close()

    def shot(self, pg, name):
        path = f"{self.base}-{name}.png"
        pg.screenshot(path=path)
        self.shots.append(path)
        return path

    # The ride started (or the page stopped): what the page decided.
    def state(self, pg):
        pg.wait_for_function("() => window.__started || (window.ocwLightState && window.ocwLightState.stop)", timeout=30000)
        return pg.evaluate("""() => ({light: window.ocwLightState, level: JSON.parse(window.ocwRideLevel || "null"),
          gpu: (window.ocwGpu || {}).api, search: location.search, started: window.__started || 0,
          info: JSON.parse(window.ocwDeviceInfo),
          line: "closed" in document.getElementById("ocw-status").dataset ? "" : document.getElementById("ocw-status").dataset.light || "",
          note: "closed" in document.getElementById("ocw-status").dataset ? document.getElementById("ocw-status").dataset.light : "",
          over_the_ride: !document.getElementById("ocw-gpu-note").hidden, status: document.getElementById("ocw-status").hidden
            ? "" : document.getElementById("ocw-status").innerText, pixels: window.ocwPixelRatio})""")

    def go(self, pg, way):
        if isinstance(way, int):
            pg.goto(self.root)
            pg.wait_for_selector("#ocw-start:not([hidden])", timeout=30000)
            pg.click(f"#ocw-start a.ride >> nth={way}")
        else:
            pg.goto(self.root + way)
        return self.state(pg)

    def links(self):
        for name, d in DEVICES.items():
            got = {}
            for way, q in WAYS.items():
                ctx = self.context(name)
                s = self.go(self.page(ctx, f"{name}, {way}"), q)
                light = s["light"]
                # The start page's card for a computer without WebGPU use
                # names the build itself; everything else stays as it was.
                named = [k for k in ("light=", "memory=", "quality=", "gpu=") if k in s["search"]]
                ok = (light["device"] == d["kind"] and light["level"] == d["level"] and s["gpu"] == d["gpu"]
                      and s["level"]["memory"] == d["memory"] and s["started"] == 1
                      and ctx.asked[-1] == ("ocw_web_webgl2.js" if d["gpu"] == "webgl2" else "ocw_web.js")
                      and light["light"] == (name in HANDHELDS) and bool(s["line"]) == (name in HANDHELDS)
                      and (not named or (name not in HANDHELDS and isinstance(q, int))))
                got[way] = [ok, light["level"], s["gpu"], s["level"], named, s["line"]]
                ctx.close()
            ctx = self.context(name)
            pg = self.page(ctx, f"{name}, the account page's workshop")
            pg.goto(self.root + WORKSHOP)
            pg.wait_for_function("() => window.__started", timeout=30000)
            w = pg.evaluate("() => [window.ocwGpu.api, JSON.parse(window.ocwDeviceInfo).kind]")
            got["the account page's workshop"] = [w == [d["gpu"], d["kind"]] and ctx.asked[-1].startswith("ocw_workshop"), *w, None]
            ctx.close()
            self.numbers.setdefault("links", {})[name] = {w: v[1:4] for w, v in got.items()}
            self.check(f"{name}: a {d['kind']} rides at {d['level']} on {d['gpu']} by every one of {len(got)} ways",
                       all(v[0] for v in got.values()), {w: v for w, v in got.items() if not v[0]})
        for name in ("iphone", "ipad-as-mac", "android-phone", "android-tablet"):
            self.start_page(name)
            self.choices(name)
        for name in ("mac-safari", "pc-chrome", "quest", "touch-laptop-folded"):
            ctx = self.context(name)
            pg = self.page(ctx, f"{name}, start")
            pg.goto(self.root)
            pg.wait_for_selector("#ocw-start:not([hidden])")
            s = pg.evaluate("""() => [document.getElementById("ocw-start-phone").hidden,
              document.getElementById("ocw-start-webgl2-text").textContent, document.getElementById("ocw-start-webgl2").checked]""")
            self.check(f"{name}: the start page keeps the WebGL 2 box and says nothing of a light version",
                       s == [True, "WebGL 2 with low graphics (Safari, older GPUs)", DEVICES[name]["gpu"] == "webgl2"], s)
            ctx.close()

    def start_page(self, name):
        ctx = self.context(name)
        pg = self.page(ctx, f"{name}, start")
        pg.goto(self.root)
        pg.wait_for_selector("#ocw-start:not([hidden])")
        read = """() => { const r = document.getElementById("ocw-start-webgl2").closest("label").getBoundingClientRect();
          return {text: document.getElementById("ocw-start-phone").innerText, box: document.getElementById("ocw-start-webgl2-text").textContent,
          ticked: document.getElementById("ocw-start-webgl2").checked, h: r.height, right: r.right, w: innerWidth,
          closed: !document.getElementById("ocw-start-closed").hidden,
          links: [...document.querySelectorAll("#ocw-start a.ride")].map((a) => a.getAttribute("href"))}; }"""
        s = pg.evaluate(read)
        self.check(f"{name}: the start page says that the light version runs and where more detail is, nothing to tick",
                   "light version" in s["text"] and "Settings → Display → Graphics" in s["text"] and not s["ticked"]
                   and s["box"].startswith("Full version") and s["h"] >= 44 and s["right"] <= s["w"] and not s["closed"]
                   and s["links"] == ["?" + r["query"] for r in START], s)
        if name in ("iphone", "android-tablet"):
            self.shot(pg, f"start-{name}")
        pg.click("#ocw-start-webgl2")
        s = pg.evaluate(read)
        self.check(f"{name}: the Full version box asks for it in the address",
                   s["links"] == ["?" + r["query"] + "&light=off" for r in START], s["links"])
        pg.click("#ocw-start a.ride >> nth=0")
        s = self.state(pg)
        self.check(f"{name}: the full version: a computer's memory and rules, no line about a light one",
                   s["light"]["level"] == "full" and s["level"] == {"memory": "normal", "quality": None}
                   and s["info"]["kind"] == "computer" and not s["line"]
                   and s["gpu"] == ("webgl2" if DEVICES[name]["engine"] == "webkit" else "webgpu"), s)
        ctx.close()

    def choices(self, name):
        """What the rider chose wins."""
        d = DEVICES[name]
        ctx = self.context(name)
        pg = self.page(ctx, f"{name}, choices")
        s = self.go(pg, "?route=hills&memory=minimal&quality=medium")
        self.check(f"{name}: memory= and quality= in the address win", s["level"] == {"memory": "minimal", "quality": None}
                   and s["light"]["level"] == "minimal" and not s["line"], s)
        if d["engine"] == "chromium":
            s = self.go(pg, "?route=hills&gpu=webgpu")
            self.check(f"{name}: gpu=webgpu in the address wins", s["gpu"] == "webgpu" and s["light"]["level"] == d["level"], s)
        s = self.go(pg, "?route=hills&gpu=webgl2&quality=low")
        self.check(f"{name}: an old link of the start page gives the light version too",
                   s["light"]["light"] and s["level"]["memory"] == d["memory"] and s["gpu"] == "webgl2", s)
        pg.evaluate("localStorage.setItem('ocw-settings', '[display]\\nfps = true\\nquality = \"medium\"\\n')")
        s = self.go(pg, "?route=hills")
        self.check(f"{name}: a saved quality is kept (its memory level stays), no line about the light version",
                   s["level"] == {"memory": d["memory"], "quality": None} and not s["line"], s)
        ctx.close()

    # The browser closes the page: no pagehide (and no visibilitychange, as
    # a reload of the test sends) reaches it, it loads again.
    DIE = "() => { window.ocwRideMemory.close = () => {}; window.ocwRideMemory.hidden = () => {}; }"

    def die(self, pg, before=""):
        pg.evaluate(self.DIE)
        if before:
            pg.evaluate(before)
        pg.reload()
        return self.state(pg)

    # The tab's ride as the page noted it.
    MARK = """() => Object.values((JSON.parse(localStorage.getItem("ocw.light.open")) || {rides: {}}).rides)
      .find((r) => r.level === window.ocwLightState.level)"""
    BEHIND = "Object.defineProperty(document, 'visibilityState', {get: () => 'hidden', configurable: true});"

    def leave(self, pg):
        """The rider goes away and closes the tab (Playwright's close()
        alone sends no pagehide)."""
        pg.goto("about:blank")
        pg.close()

    def closed(self):
        ladder = {"iphone": ["saver", "minimal"], "android-phone": ["phone", "saver", "minimal"],
                  "ipad-as-mac": ["saver", "minimal"], "android-tablet": ["phone", "saver", "minimal"]}
        world = "?world=liechtenstein&free=1"
        for name, levels in ladder.items():
            ctx = self.context(name)
            pg = self.page(ctx, f"{name}, closed")
            s = self.go(pg, world)
            seen, notes = [s["light"]["level"]], []
            for _ in levels[1:]:
                s = self.die(pg)
                seen.append(s["light"]["level"])
                notes.append(s["note"])
            self.check(f"{name}: each closed page rides on one level lighter and says so in words",
                       seen == levels and all(n.startswith("The browser closed the last ride") and "shows less" in n for n in notes)
                       and s["search"] == world, [seen, notes, s["search"]])
            self.check(f"{name}: the note lies on nothing of the ride", not s["over_the_ride"] and not s["status"], s)
            if name == "iphone":
                self.check("iphone: nothing is promised about shadows, which are off there", "shadow" not in notes[0], notes)
            # A new visit (another tab) starts where a ride may hold.
            self.leave(pg)
            pg = self.page(ctx, f"{name}, closed, later")
            s = self.go(pg, "?together=1")
            self.check(f"{name}: the next visit starts at {levels[-1]} at once, with the quiet line",
                       s["light"]["level"] == levels[-1] and s["started"] == 1 and s["line"].startswith("Light version"), s)
            s2 = self.go(pg, "?route=hills")
            self.check(f"{name}: a test route is remembered for itself", s2["light"]["level"] == levels[0], s2["light"])
            pg.goto(self.root)
            pg.wait_for_selector("#ocw-start:not([hidden])")
            self.check(f"{name}: the start page says that rides start with less detail",
                       pg.is_visible("#ocw-start-closed"), "")
            if name == "iphone":
                self.shot(pg, "start-iphone-after-closed")
            # The last level closes too.
            self.go(pg, world)
            s = self.die(pg)
            self.check(f"{name}: after the last level the page stops with a card that offers what works",
                       s["light"]["stop"] and not s["started"] and "needs more memory" in s["status"]
                       and "Ride a small test route" in s["status"] and "Copy the link for a computer" in s["status"]
                       and "Try again" in s["status"], s)
            if name in ("iphone", "android-tablet"):
                self.shot(pg, f"stopped-{name}")
            pg.click(".ocw-stop-links a:has-text('Try again')")
            pg.wait_for_function("() => window.__started")
            s = self.state(pg)
            self.check(f"{name}: Try again rides at the lightest level", s["light"]["level"] == "minimal" and s["started"] == 1, s["light"])
            s = self.go(self.page(ctx, f"{name}, card later"), world)
            self.check(f"{name}: a later visit gets the card at once instead of a ride that dies",
                       s["light"]["stop"] and not s["started"], s["light"])
            pg2 = ctx.pages[-1]
            pg2.click(".ocw-stop-links a.main")
            pg2.wait_for_function("() => window.__started")
            s = self.state(pg2)
            self.check(f"{name}: the card's test route rides, at the lightest level",
                       s["light"]["level"] == "minimal" and "route=loop" in s["search"] and s["started"] == 1, s)
            # An update of the app tries more detail again.
            ctx.config.update(version="1.0.1", build="1.0.1")
            s = self.go(pg2, world)
            self.check(f"{name}: after an update of the app the first level is tried again",
                       s["light"]["level"] == levels[0] and s["started"] == 1, s["light"])
            ctx.close()

        ctx = self.context("iphone")
        pg = self.page(ctx, "iphone, background")
        self.go(pg, world)
        pg.wait_for_timeout(11500)
        m = pg.evaluate(self.MARK)
        self.check("the page says every few seconds that the ride goes on",
                   4 < m["rode"] <= (m["seen"] - m["at"]) / 1000 + 0.1 and time.time() * 1000 - m["seen"] < 7000 and not m["hidden"], m)
        pg.evaluate(self.BEHIND + "document.dispatchEvent(new Event('visibilitychange')); window.ocwRideMemory.close = () => {};")
        m = pg.evaluate(self.MARK)
        pg.reload()
        s = self.state(pg)
        self.check("a page closed in the background (the phone took the browser away) changes nothing",
                   m["hidden"] and s["light"]["level"] == "saver" and s["light"]["after"]["what"] == "background" and not s["note"], [m, s])
        pg.reload()
        s = self.state(pg)
        self.check("a normal reload is no closed ride", s["light"]["after"] is None and s["light"]["level"] == "saver", s["light"])
        self.leave(pg)
        # Opened in a new tab behind, closed there, never looked at.
        pg = self.page(ctx, "iphone, opened behind")
        pg.add_init_script(f"if (location.search.includes('behind=1')) {{ {self.BEHIND} }}")
        self.go(pg, world + "&behind=1")
        m = pg.evaluate(self.MARK)
        pg.evaluate("window.ocwRideMemory.close = () => {}")
        s = self.go(pg, world)
        self.check("a ride opened behind and closed there is none either", m["hidden"] and s["light"]["level"] == "saver"
                   and s["light"]["after"]["what"] == "background" and not s["note"], [m, s])
        # Safari closed, the tab gone: the next tab knows at once by the
        # browser's locks, and without them after a while.
        pg.wait_for_function("() => Object.values(JSON.parse(localStorage.getItem('ocw.light.open')).rides).every((r) => r.locked)")
        pg.evaluate(self.DIE)
        pg.close()
        pg = self.page(ctx, "iphone, next tab")
        s = self.go(pg, world)
        self.check("a ride whose tab died is noticed by the next tab at once", s["light"]["level"] == "minimal", s["light"])
        s = self.go(self.page(ctx, "iphone, two tabs"), world)
        self.check("a ride that goes on in another tab is none", s["light"]["after"] is None and s["light"]["level"] == "minimal", s["light"])
        ctx.close()

        ctx = self.context("iphone")
        ctx.add_init_script("Object.defineProperty(Navigator.prototype, 'locks', {get: () => undefined, configurable: true})")
        pg = self.page(ctx, "iphone, no locks")
        self.go(pg, world)
        pg.evaluate(self.DIE)
        pg.close()
        pg = self.page(ctx, "iphone, no locks, at once")
        first = self.go(pg, world)["light"]
        pg.evaluate("""() => { const o = JSON.parse(localStorage.getItem("ocw.light.open"));
          for (const r of Object.values(o.rides)) r.seen -= 25000; localStorage.setItem("ocw.light.open", JSON.stringify(o)); }""")
        s = self.go(self.page(ctx, "iphone, no locks, later"), world)
        self.check("without the browser's locks the closed ride is not lost: noticed once it is old enough",
                   first["level"] == "saver" and s["light"]["level"] == "minimal", [first, s["light"]])
        ctx.close()

        # The page's process really ends (Chromium only).
        ctx = self.context("android-phone")
        pg = self.page(ctx, "android, crash")
        self.go(pg, world)
        crashed = []
        pg.on("crash", lambda _p: crashed.append(1))
        try:
            pg.goto("chrome://crash", timeout=2000)
        except Exception:  # noqa: BLE001 – it never answers
            pass
        pg = self.page(ctx, "android, crash, next tab")
        for _ in range(100):  # the dump takes the dying process a moment
            if crashed:
                break
            pg.wait_for_timeout(100)
        s = self.go(pg, world)
        self.check("Chromium's page crashes and the link is opened again in a new tab: one level lighter, said in words",
                   s["light"]["level"] == "saver" and s["note"].startswith("The browser closed"), s)
        # An old WebGPU failure says nothing on a phone, least of all in
        # place of the note.
        pg.evaluate("""() => localStorage.setItem("ocw.gpu.webgpu-failed",
          JSON.stringify({ua: navigator.userAgent, reason: "device lost", at: "2026-12-01"}))""")
        s = self.die(pg)
        self.check("an old WebGPU failure does not hide the note", s["light"]["level"] == "minimal" and "coarser picture" in s["note"]
                   and not s["over_the_ride"], s)
        ctx.close()

        ctx = self.context("iphone")
        pg = self.page(ctx, "iphone, long ride")
        self.go(pg, world)
        self.die(pg)
        s = self.die(pg, """() => { const o = JSON.parse(localStorage.getItem("ocw.light.open"));
          Object.values(o.rides)[0].rode = 1500; localStorage.setItem("ocw.light.open", JSON.stringify(o)); }""")
        self.check("a long ride closed at the lightest level goes on there", s["light"]["level"] == "minimal" and s["started"] == 1
                   and "after 25 minutes" in s["note"], s)
        # "Try more detail again" on the start page.
        pg.goto(self.root)
        pg.wait_for_selector("#ocw-start-closed:not([hidden])")
        pg.click("#ocw-start-forget")
        s = self.go(pg, world)
        self.check("Try more detail again starts over", s["light"]["level"] == "saver", s["light"])
        # A chosen quality that was too much.
        pg.evaluate("localStorage.setItem('ocw-settings', '[display]\\nquality = \"high\"\\n')")
        s = self.go(pg, world)
        first = s["level"]
        s = self.die(pg)
        self.check("a chosen quality that closed the page: low instead, at the same level, said in words",
                   first == {"memory": "saver", "quality": None} and s["level"] == {"memory": "saver", "quality": "low"}
                   and "low graphics quality instead of high" in s["note"], [first, s])
        ctx.close()

        ctx = self.context("pc-chrome")
        pg = self.page(ctx, "pc, closed")
        self.go(pg, world)
        s = self.die(pg)
        self.check("a computer's closed page rides on with less in this tab",
                   s["level"] == {"memory": "saver", "quality": "low"} and s["gpu"] == "webgpu" and not s["light"]["light"], s)
        s = self.go(self.page(ctx, "pc, new tab"), world)
        self.check("… and a new tab rides the full version again", s["light"]["level"] == "full", s["light"])
        ctx.close()

    # A phone held sideways, Safari's bars on: the real loading text after
    # 30 s, and the last card.
    def looks(self):
        for name, sizes in {"iphone": [(393, 740), (844, 340), (667, 298), (568, 256)], "android-phone": [(412, 780), (915, 340)]}.items():
            for w, h in sizes:
                ctx = self.context(name)
                pg = self.page(ctx, f"{name}, {w} x {h}")
                pg.set_viewport_size({"width": w, "height": h})
                pg.add_init_script("window.__stay = ['World base: 12.4 of 38.0 MB', 'Tiles around the start: 3 of 9'];")
                pg.goto(self.root + "?world=liechtenstein&free=1")
                fits = """() => { const tip = document.getElementById("ocw-screen-tip");
                  tip.hidden = false;  // as on a first ride
                  if (!tip.textContent) tip.textContent = "Full screen: Share → Add to Home Screen";
                  const s = document.getElementById("ocw-status"), top = s.children[0].getBoundingClientRect().top;
                  const spin = parseFloat(getComputedStyle(s, "::before").height) + parseFloat(getComputedStyle(s).rowGap);
                  // The column's box: in the middle, as wide as its widest line.
                  const c = s.getBoundingClientRect(), half = c.height / 2 - (top - spin);
                  const wide = Math.max(parseFloat(getComputedStyle(s, "::after").width), ...[...s.children].map((x) => x.offsetWidth)) / 2;
                  const on = ["ocw-preview-bar", "ocw-devices-show", "ocw-sound-hint", "ocw-gpu-note", "ocw-screen-tip"].filter((id) => {
                    const e = document.getElementById(id), r = e.getBoundingClientRect();
                    return !e.hidden && getComputedStyle(e).visibility === "visible" && r.width > 0
                      && r.bottom > c.height / 2 - half && r.top < c.height / 2 + half
                      && r.right > c.width / 2 - wide && r.left < c.width / 2 + wide; });
                  return {top: top - spin, on, half, wide, over: s.scrollHeight - s.clientHeight, rows: s.children.length,
                    said: getComputedStyle(s, "::after").content, position: getComputedStyle(s, "::after").position,
                    // (The map's small print comes after the line, spec 3.2.)
                    last: +getComputedStyle(s.lastElementChild).order > +getComputedStyle(s, "::after").order}; }"""
                got = []
                for closed in (False, True):
                    if closed:
                        self.state(pg)
                        pg.evaluate(self.DIE)
                        pg.reload()
                    self.state(pg)
                    pg.wait_for_function("() => document.querySelector('#ocw-status .ocw-load-note')")
                    got.append(pg.evaluate(fits))
                    self.shot(pg, f"loading-{name}-{w}x{h}{'-closed' if closed else ''}")
                self.check(f"{name} {w} x {h}: the loading screen's lines fit, one below the other, nothing on them",
                           all(g["top"] >= 0 and not g["on"] and g["over"] <= 0 and g["rows"] == 5 and g["last"] and g["position"] == "static" for g in got)
                           and "Light version" in got[0]["said"] and "shows less" in got[1]["said"], got)
                # The last card, all of it within reach.
                for _ in range(3):
                    if pg.evaluate("window.ocwLightState.stop"):
                        break
                    self.die(pg)
                card = pg.evaluate("""() => { const s = document.getElementById("ocw-status"), a = [...s.querySelectorAll("a")];
                  s.scrollTop = 0;
                  const top = s.querySelector(".ocw-wait-head").getBoundingClientRect().top;
                  s.scrollTop = 1e6;
                  const bottom = Math.max(...a.map((x) => x.getBoundingClientRect().bottom)), n = a.length;
                  s.scrollTop = 0;
                  return {top, bottom, n, h: innerHeight, low: Math.min(...a.map((x) => x.getBoundingClientRect().height))}; }""")
                self.check(f"{name} {w} x {h}: the last card can be read and pressed from top to bottom",
                           card["top"] >= 0 and card["bottom"] <= card["h"] and card["n"] == 4 and card["low"] >= 44, card)
                self.shot(pg, f"card-{name}-{w}x{h}")
                ctx.close()

    # The real app by the plain link. Different riders on the two phones.
    READY = "() => window.ocw && window.ocwFrames > 20 && document.getElementById('ocw-status').hidden"

    def real_closed(self, pg, name):
        """The app itself after closed pages: what it says it runs."""
        def again():
            pg.evaluate(self.DIE)
            pg.said.clear()
            pg.reload()
            pg.wait_for_function("() => document.getElementById('ocw-status').dataset.light", timeout=120000)
            pg.wait_for_timeout(1500)
            note = pg.evaluate("document.getElementById('ocw-status').dataset.light")
            self.shot(pg, f"{name}-closed-loading")
            pg.wait_for_function(self.READY, timeout=300000)
            pg.wait_for_timeout(500)
            self.check(f"{name}: nothing of the note lies over the ride", pg.evaluate("document.getElementById('ocw-gpu-note').hidden"))
            return note, " ".join(x for x in pg.said if "quality: " in x or "world memory" in x)

        def remembered():
            return pg.evaluate("() => (JSON.parse(localStorage.getItem('ocw.light')) || {}).quality || []")

        def chosen(q):
            """A quality chosen in the ride reaches the page's mark of it
            (a frame later: slow on a busy machine)."""
            pg.evaluate("(q) => window.ocw.console('set display.quality ' + q)", q)
            try:
                pg.wait_for_function(f"(q) => (({self.MARK})() || {{}}).quality === q", arg=q, timeout=60000)
            except Exception:  # noqa: BLE001 – the check says what is there
                pass
            return pg.evaluate(self.MARK)["quality"]
        q = chosen("high")
        note, said = again()
        level = DEVICES[name]["level"]
        self.check(f"{name}: High chosen in the ride closed the page: the app runs Low at the same level",
                   q == "high" and f"world memory: {level}" in said and "quality: low" in said and "instead of high" in note, [q, note, said])
        self.shot(pg, f"{name}-closed-ride")
        before = remembered()
        self.check(f"{name}: High chosen again is tried again", before == ["high"] and chosen("high") == "high" and remembered() == [], before)
        chosen("auto")
        note, said = again()
        want = {"saver": "minimal", "phone": "saver"}[level]
        self.check(f"{name}: a closed page: the app itself runs one level lighter",
                   f"world memory: {want}" in said and "shows less" in note, [note, said])

    LOOKS = {"iphone": "Ada Rider", "android-phone": "Bea Climber"}

    def rides(self):
        for name, rider in self.LOOKS.items():
            d = DEVICES[name]
            tag = "before" if self.a.before else "after"
            for way, q in (("start", ""), ("ride", f"?{self.a.ride}&name={rider.replace(' ', '%20')}{self.a.query and '&' + self.a.query}")):
                ctx = self.context(name, stub=False, fake_gpu=d["engine"] == "webkit")
                pg = self.page(ctx, f"{name}, real {way}")
                t = time.time()
                pg.goto(self.root + q)
                if way == "start":
                    pg.wait_for_selector("#ocw-start:not([hidden])")
                    self.shot(pg, f"{name}-start-{tag}")
                    ctx.close()
                    continue
                if not self.a.before and not self.a.query:
                    pg.wait_for_function("() => document.getElementById('ocw-status').dataset.light", timeout=120000)
                self.shot(pg, f"{name}-loading-{tag}")
                pg.wait_for_function("() => window.ocw && window.ocwFrames > 20 && document.getElementById('ocw-status').hidden",
                                     timeout=300000)
                ready = time.time() - t
                pg.evaluate("(c) => window.ocw.console(c)", "time 2026-06-21 13:00")
                pg.wait_for_timeout(3000)
                self.shot(pg, f"{name}-ride-{tag}")
                pg.wait_for_timeout(self.a.seconds * 1000)
                heap = json.loads(pg.evaluate("window.ocw.heap()") or "{}")
                n = {"ready_s": round(ready, 1), "gpu": pg.evaluate("window.ocwGpu.api"),
                     "wasm_mb": round(pg.evaluate("window.ocw.wasmMemory()") / 1048576, 1),
                     "guard": heap.get("guard"), "heap": {k: v for k, v in heap.items() if isinstance(v, (int, float))},
                     "pixels": pg.evaluate("window.ocwPixelRatio"),
                     "canvas": pg.evaluate("[document.getElementById('ocw-canvas').width, document.getElementById('ocw-canvas').height]"),
                     "frames": pg.evaluate("window.ocwFrames"),
                     "textures": json.loads(pg.evaluate("window.ocw.gpuTextures()") or "[]"),
                     "said": [x for x in pg.said if "quality: " in x or "world memory" in x or "GPU API" in x or "version, level" in x]}
                self.numbers.setdefault("rides", {})[f"{name}-{tag}"] = n
                print(json.dumps({name: n}), flush=True)
                if not self.a.before and not self.a.query:
                    said = " ".join(n["said"])
                    self.check(f"{name}: the plain link rides the light version ({d['level']}, WebGL 2, Low)",
                               n["gpu"] == "webgl2" and f"world memory: {d['level']}" in said and "quality: low" in said, said)
                    self.check(f"{name}: the quiet line is gone with the loading screen",
                               pg.evaluate("document.getElementById('ocw-status').hidden && document.getElementById('ocw-gpu-note').hidden"))
                    self.real_closed(pg, name)
                ctx.close()


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/web-light")
    p.add_argument("--cases", default="links,closed,looks,rides")
    p.add_argument("--before", action="store_true", help="a build without the light version: pictures and numbers only")
    p.add_argument("--ride", default="route=hills", help="the real rides' link, e.g. world=liechtenstein&route=vaduz-malbun")
    p.add_argument("--query", default="", help="more page options for the real rides (numbers only: a phone's link has none)")
    p.add_argument("--seconds", type=float, default=15.0, help="riding before the memory is read")
    p.add_argument("--software", action="store_true", help="Chromium's WebGL 2 on SwiftShader")
    p.add_argument("--python", default=None)
    a = p.parse_args()
    if not in_venv():
        py = a.python or os.path.join(VENV, "bin", "python")
        if not os.path.exists(py) or os.environ.get("OCW_PLAYWRIGHT_REEXEC"):
            print("test-web-light: no Playwright here – run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]],
                                 env=dict(os.environ, OCW_PLAYWRIGHT_REEXEC="1")))
    from playwright.sync_api import sync_playwright

    ws = load("web_serve", "web-serve.py")
    cases = a.cases.split(",")
    missing = ws.missing_build(a.dir, ["ocw-gpu.js"] + (["ocw_web_webgl2_bg.wasm"] if "rides" in cases else []))
    if missing:
        sys.exit(missing)
    os.makedirs(a.out, exist_ok=True)
    base = os.path.join(a.out, "web-light-" + datetime.datetime.now().strftime("%Y%m%d-%H%M%S"))
    httpd = ws.server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    with sync_playwright() as pw:
        t = Tester(a, pw, f"http://127.0.0.1:{httpd.server_address[1]}/", base)
        for case in cases:
            try:
                getattr(t, case)()
            except Exception as e:  # noqa: BLE001
                t.check(f"{case}: the run finished", False, repr(e) + " | " + " | ".join(t.lines[-12:]))
                t.answers()
        for b in t.browsers.values():
            b.close()
    httpd.shutdown()
    bad = [x for x in t.lines if "PAGEERROR" in x and "control flow" not in x]
    t.check("no uncaught page errors", not bad, bad[:5])
    summary = {"ok": all(c["ok"] for c in t.checks), "checks": t.checks, "shots": t.shots, "numbers": t.numbers}
    with open(base + ".json", "w") as f:
        json.dump(summary, f, indent=1)
    with open(base + ".log", "w") as f:
        f.write("\n".join(t.lines) + "\n")
    print(f"{sum(c['ok'] for c in t.checks)} of {len(t.checks)} checks passed; {len(t.shots)} pictures; {base}.json")
    sys.exit(0 if summary["ok"] else 1)


if __name__ == "__main__":
    main()
