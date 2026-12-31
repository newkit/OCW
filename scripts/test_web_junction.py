#!/usr/bin/env python3
"""The choice at a junction is never covered: the browser page (spec 2.2.1).

    python3 scripts/test_web_junction.py             the page alone (seconds)
    python3 scripts/test_web_junction.py --app target/web [--shots DIR]
                                                     with the app (`make test-web-junction`)
    python3 scripts/test_web_junction.py --vr --app target/web-preview-xr [--shots DIR]
                                                     the VR page's Enter VR with the app
    options: [--engines webkit,chromium] [--software] [--shots DIR]

The page's real HTML and scripts (apps/web/web/) over the canvas in WebKit
(Safari's engine, every browser of an iPhone) and Chromium, on phones 320 to
430 px wide, one of them turned, a tablet and a desktop window. While the
arrows of a junction show, every element the page has is switched on – no
list: whatever index.html and its scripts put under the body, the log, the
crash panel, and an element made up here that no one told the page about.
Then the browser is asked, at a grid of points of the arrows' box, which
element is there (elementsFromPoint): nothing but the canvas may be drawn or
take the tap. When the choice is over all of it is back, also when the app
stops answering. The same run without ocw-junction.js must fail the check –
else the check sees nothing.

Alone, the app is a stub that says where the arrows are, as
apps/web/src/junction_box.rs does. With --app it is the app itself (the Hills
ride, `dev.junction N`): the arrows are where the app draws them, and a real
tap on each of 2 to 6 changes the choice.

The VR page (?xr=1, spec 14I *Enter VR at junctions*), on the same screens
and a headset's flat browser windows: Enter VR and the bridge's button show
and take the press all over themselves, riding, at a junction, with the log or
the Devices panel open, and touch neither the choice nor the numbers, the navi,
the elevation profile or a button of the app – alone with the HUD's boxes as
the app reported them on these screens (HUDS), with --vr --app with the app.

The page alone is part of `make test-unit` and of every merge check on its
Linux machine (merge_check.py EXTRA_A). Without Playwright (`make
deps-webkit`; GitHub's CI and the small builders have none), and where one of
the browsers cannot start for want of system libraries (leela's WebKit), it is
skipped and says so: the merge check then runs it on another machine
(OCW_SKIP_EXIT). OCW_NEED_PLAYWRIGHT=1 makes a skip a failure.
"""
import argparse
import http.server
import importlib.util
import json
import os
import re
import subprocess
import sys
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
WEB = ROOT / "apps/web/web"
VENV = Path.home() / ".cache/ocw/playwright-venv/bin/python"

# CSS size, the safe-area insets (top, right, bottom, left), touch.
SCREENS = {
    "phone-320": ((320, 568), (0, 0, 0, 0), True),
    "phone-360": ((360, 640), (0, 0, 0, 0), True),
    "phone-390": ((390, 844), (47, 0, 34, 0), True),
    "phone-430-bars": ((430, 731), (0, 0, 0, 0), True),
    "phone-430": ((430, 932), (59, 0, 34, 0), True),
    "phone-turned": ((844, 390), (0, 47, 21, 47), True),
    "tablet": ((820, 1180), (24, 0, 20, 0), True),
    "desktop": ((1280, 800), (0, 0, 0, 0), False),
}
# A headset's flat browser: its usual window, a wide and a narrow one.
VR_SCREENS = {**SCREENS,
              "quest": ((1280, 720), (0, 0, 0, 0), True),
              "quest-wide": ((1600, 720), (0, 0, 0, 0), True),
              "quest-narrow": ((680, 800), (0, 0, 0, 0), True)}
# The HUD's boxes on these screens, as the app reported them (hudLayout and
# hudMap riding and with 3 arrows, the choice's box): made by --vr --app
# --huds FILE.
HUDS = HERE / "web_vr_huds.json"
IPHONE = ("Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 "
          "(KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1")
ANDROID = ("Mozilla/5.0 (Linux; Android 14; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) "
           "Chrome/131.0.0.0 Mobile Safari/537.36")

# Whether a computed colour is transparent: by its alpha only – the last
# number of "rgb(204, 0, 0)" is its blue.
CLEAR = r"""const clear = (c) => {
    if (!c || c === "transparent") return true;
    const n = c.slice(c.indexOf("(") + 1, -1), a = n.includes("/") ? n.split("/")[1] : c.startsWith("rgba(") ? n.split(",")[3] : "1";
    return parseFloat(a) === 0;
  };"""
# Everything the page has, on: what is hidden shows, what is empty says
# something. A screen of its own (painted over the whole window: loading,
# the start page) is no part of the ride and goes off again.
EVERYTHING_ON = """() => {
  """ + CLEAR + """
  if (window.ocwLog) { ocwLog.show(); ocwLog.offer(); }
  const all = [...document.body.children].filter((e) => !/^(SCRIPT|STYLE|CANVAS)$/.test(e.tagName));
  for (const e of all) {
    e.hidden = false;
    if (e.classList.contains("made-up")) continue;
    // The development page leaves this bar empty. When the test reveals it,
    // placePreviewBar still needs the lead it hides on a narrow phone.
    if (e.id === "ocw-preview-bar" && !e.hasChildNodes()) {
      const lead = document.createElement("span");
      lead.className = "lead";
      lead.textContent = "Browser preview · ";
      e.append(lead, "Rides · Credits");
    }
    if (!e.innerText.trim() && !e.querySelector("input")) e.append("Something to say about this ride");
    const r = e.getBoundingClientRect(), c = getComputedStyle(e);
    if (r.width >= innerWidth * 0.98 && r.height >= innerHeight * 0.98
        && !clear(c.backgroundColor)) e.hidden = true;
    if (e.id === "ocw-start" || e.id === "ocw-status") e.hidden = true;
  }
  if (!document.querySelector(".made-up")) {
    // Nobody told the page about these: notices that let the finger
    // through, with the words in a child (a box whose colour ends in 0, a
    // frame, a line, a shadow, a mark of the style sheet), and an invisible
    // layer that only takes the taps.
    const add = (name, css) => {
      const e = document.createElement("div");
      e.className = "made-up " + name;
      e.style.cssText = "position:fixed;left:5%;right:5%;bottom:40px;height:60px;z-index:99999;" + css;
      document.body.append(e);
      return e;
    };
    for (const [name, css] of [["red", "background:#c00"], ["black", "background:#000"], ["frame", "border:9px solid #fc0"],
        ["line", "outline:9px solid #fc0;outline-offset:-9px"], ["shadow", "box-shadow:inset 0 0 9px 9px #000"], ["mark", ""]]) {
      add(name, "pointer-events:none;" + css).innerHTML = "<b>A new notice</b>";
    }
    const s = document.createElement("style");
    s.textContent = ".made-up.mark::before{content:'';position:absolute;inset:0;background:#c00}";
    document.head.append(s);
    add("layer", "bottom:0;height:45%;z-index:99998");
  }
  return all.length;
}"""
# What is over the box: at a grid of points, whatever is drawn (also what
# lets the finger through) and whatever would take the tap.
OVER = """(b) => {
  const bad = new Set(), name = (e) => e.tagName.toLowerCase() + (e.id ? "#" + e.id : "") + (e.className && e.className.baseVal === undefined ? "." + e.className : "");
  """ + CLEAR + """
  const paints = (e) => {
    const c = getComputedStyle(e);
    return !clear(c.backgroundColor) || c.backgroundImage !== "none" || parseFloat(c.borderTopWidth) > 0 && !clear(c.borderTopColor)
      || c.outlineStyle !== "none" && parseFloat(c.outlineWidth) > 0 && !clear(c.outlineColor) || c.boxShadow !== "none"
      || !/^(none|normal|)$/.test(getComputedStyle(e, "::before").content) || !/^(none|normal|)$/.test(getComputedStyle(e, "::after").content)
      || /^(IMG|SVG|INPUT|BUTTON|TEXTAREA|PATH|CANVAS)$/i.test(e.tagName) || [...e.childNodes].some((n) => n.nodeType === 3 && n.data.trim());
  };
  const seen = (e) => { for (; e; e = e.parentElement) if (parseFloat(getComputedStyle(e).opacity) === 0) return false; return true; };
  const ours = (e) => e.id === "ocw-canvas" || e === document.body || e === document.documentElement;
  const points = [];
  for (let i = 0; i <= 12; i++) for (let j = 0; j <= 12; j++) {
    const x = b[0] + 1 + (b[2] - b[0] - 2) * i / 12, y = b[1] + 1 + (b[3] - b[1] - 2) * j / 12;
    if (x >= 0 && y >= 0 && x < innerWidth && y < innerHeight) points.push([x, y]);
  }
  for (const [x, y] of points) {
    const e = document.elementFromPoint(x, y);
    if (e && !ours(e)) bad.add("takes the tap: " + name(e));
  }
  const s = document.createElement("style");
  s.textContent = "*{pointer-events:auto!important}";
  document.head.append(s);
  for (const [x, y] of points) for (const e of document.elementsFromPoint(x, y)) {
    if (!ours(e) && paints(e) && seen(e)) bad.add("drawn: " + name(e));
  }
  s.remove();
  return {bad: [...bad], points: points.length};
}"""

# An element's visibility and box: left, top, right, bottom.
BOX = """(s) => { const e = document.querySelector(s); if (!e) return null;
  const r = e.getBoundingClientRect(); return [getComputedStyle(e).visibility, r.left, r.top, r.right, r.bottom]; }"""


# Enter VR on the VR page (spec 14I *Enter VR at junctions*): what is
# wrong with it now ([]: it can be pressed all over and touches nothing of
# the ride), its box and the bridge's button's. `more`: boxes to keep off.
ENTER = """(more) => {
  const at = (s) => { const e = document.querySelector(s); if (!e || e.hidden) return null;
    const r = e.getBoundingClientRect(); return r.width ? [r.left, r.top, r.width, r.height] : null; };
  const app = (n) => { try { return JSON.parse(window.ocw[n]() || "{}") || {}; } catch (e) { return {}; } };
  const bad = [], hud = app("hudLayout"), map = app("hudMap"), j = window.ocwJunction && window.ocwJunction.box;
  const boxes = {choice: j && [j[0], j[1], j[2] - j[0], j[3] - j[1]], fan: hud.junction_fan, numbers: hud.top_panel,
    profile: hud.profile, gps: hud.gps, navi: map.shown && map.rect, "navi bar": map.bar, "log text": at("#ocw-log .box"),
    "log buttons": at("#ocw-log .bar"), ...(more || {})};
  (hud.buttons || []).forEach((b, i) => { boxes["button " + i] = b; });
  const out = {bad, junction: !!j};
  for (const [name, s] of [["enter", "#ocw-xr-enter"], ["pair", "#ocw-xr-pair-show"], ["panel", "#ocw-xr-pair"]]) {
    const b = at(s), e = document.querySelector(s);
    if (!b) { if (name === "enter") bad.push("no Enter VR"); continue; }
    out[name] = b.map(Math.round);
    if (getComputedStyle(e).visibility !== "visible") bad.push(name + " is not drawn");
    if (b[0] < 0 || b[1] < 0 || b[0] + b[2] > innerWidth || b[1] + b[3] > innerHeight) bad.push(name + " leaves the screen");
    for (const [n, o] of Object.entries(boxes)) {
      // (The panel is opened on purpose: it keeps off the choice and the numbers.)
      if (name === "panel" && !["choice", "fan", "numbers"].includes(n)) continue;
      if (o && b[0] < o[0] + o[2] - 0.5 && o[0] < b[0] + b[2] - 0.5 && b[1] < o[1] + o[3] - 0.5 && o[1] < b[1] + b[3] - 0.5) bad.push(name + " touches the " + n);
    }
    for (const [u, v] of [[0.5, 0.5], [0.05, 0.2], [0.95, 0.2], [0.05, 0.8], [0.95, 0.8]]) {
      const t = document.elementFromPoint(b[0] + u * b[2], b[1] + v * b[3]);
      if (!t || !e.contains(t)) { bad.push(name + " is covered by " + (t ? t.tagName + "#" + t.id : "nothing")); break; }
    }
  }
  if (out.enter && document.querySelector("#ocw-xr-enter").disabled) out.preparing = true;
  return out;
}"""

# A headset that is there and grants no session: it counts who asks.
HEADSET = """(() => {
  window.__asked = 0;
  const xr = {isSessionSupported: async () => true, addEventListener() {},
    requestSession: () => { window.__asked++; return Promise.reject(new Error("a made-up headset")); }};
  Object.defineProperty(Navigator.prototype, "xr", {configurable: true, get: () => xr});
  window.XRWebGLLayer = window.XRWebGLLayer || class {};
})();"""


def arrows_box(size, insets, shift=0):
    """Where the HUD draws the arrows (ocw_render::junction::fan_box) in the
    middle, or `shift` px beside it (next to the elevation profile)."""
    (w, h), (t, r, b, l) = size, insets
    k = max(0.75, min(1, min(w - l - r, h - t - b) / 540))
    mid = (l + w - r) / 2 + shift
    return [round(v, 1) for v in (mid - 150 * k, h - b - 188 * k, mid + 150 * k, h - b - 6 * k)]


def stub_module():
    """The app's module without an app: every function the page may call."""
    src = "".join(p.read_text(encoding="utf-8") for p in (ROOT / "apps/web/src").glob("*.rs"))
    names = sorted(set(re.findall(r"js_name\s*=\s*\"?(\w+)", src)) - {"default"})
    return ("export default async (o) => { await (await o.module_or_path).arrayBuffer();"
            " document.getElementById('ocw-status').hidden = true; };\n"
            + "".join(f"export const {n} = () => '';\n" for n in names))


class Page(http.server.SimpleHTTPRequestHandler):
    """apps/web/web/ with the stub in the place of the app."""
    stub = ""

    def __init__(self, *a, **k):
        super().__init__(*a, directory=str(WEB), **k)

    def do_GET(self):
        name = self.path.split("?")[0].lstrip("/")
        body = None
        if re.fullmatch(r"ocw_web\w*\.js", name):
            body, kind = self.stub, "text/javascript"
        elif name.endswith(".wasm"):
            body, kind = "", "application/wasm"
        elif name == "config.json":
            body, kind = '{"channel": "dev", "server": "", "signin": ""}', "application/json"
        if body is None:
            return super().do_GET()
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body.encode())))
        self.end_headers()
        self.wfile.write(body.encode())
        return None

    def log_message(self, *a):
        pass


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, HERE / file)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def wait_app(pg, read, seconds=60):
    """Keep the first matching frame. A second read may see a later frame."""
    end = time.monotonic() + seconds
    while True:
        value = read()
        if value or time.monotonic() >= end:
            return value
        pg.wait_for_timeout(100)


class Run:
    def __init__(self, a):
        self.a, self.bad, self.n = a, [], 0

    def check(self, name, ok, detail=""):
        self.n += 1
        if not ok:
            self.bad.append(name)
        if not ok or self.a.app:
            print(f"{'ok  ' if ok else 'FAIL'} {name}: {str(detail)[:600]}", flush=True)

    def page(self, browser, engine, screen, block=False, vr=False):
        size, insets, touch = VR_SCREENS[screen]
        ctx = browser.new_context(
            viewport={"width": size[0], "height": size[1]}, screen={"width": size[0], "height": size[1]},
            device_scale_factor=1, is_mobile=touch, has_touch=touch,
            **({"user_agent": IPHONE if engine == "webkit" else ANDROID} if touch else {}))
        ctx.set_default_timeout(120000 if self.a.app else 20000)
        # A local, signed-out ride, even with a preview build's config.
        ctx.route("**/*", lambda r: r.continue_() if r.request.url.startswith(self.root) else r.abort())
        if block:
            ctx.route("**/ocw-junction.js", lambda r: r.fulfill(status=200, content_type="text/javascript", body=""))
        pg = ctx.new_page()
        if vr:
            pg.add_init_script(HEADSET)
        self.said = []
        # A failed timer can make an otherwise valid layout check pass with
        # some controls no longer updating. Report it once per page, including
        # errors delivered while the context closes. The deliberate panic
        # message in all_on is a console message only.
        errors = []
        pg.on("pageerror", lambda e: errors.append(str(e)[:300]))
        pg.on("close", lambda _: self.check(f"{engine} {screen}: no uncaught page error",
                                           not errors, errors[:1]))
        pg.on("console", lambda m: self.said.append(m.text[:300]))
        q = "route=hills&bots=2&gpu=webgl2&quality=low&auth=off&touch=" + ("on" if touch else "auto") + ("&xr=1&xrwarm=0" if vr else "")
        pg.goto(f"{self.root}?{q}&safe-insets=" + ",".join(map(str, insets)))
        try:
            # A software renderer may still be compiling the initial shaders
            # at 120 s. Allow it the same start limit as test-web-xr.py.
            pg.wait_for_function("window.ocw && document.getElementById('ocw-status').hidden",
                                 timeout=300000 if self.a.app and self.a.software else None)
        except Exception:
            text = pg.evaluate("document.getElementById('ocw-status').innerText")
            print(f"{engine} {screen}: the page did not start: {text}", *self.said[-12:], sep="\n")
            ctx.close()
            raise
        return ctx, pg

    def all_on(self, pg):
        n = pg.evaluate(EVERYTHING_ON)
        # (The crash panel: it can stand over a ride too.)
        pg.evaluate("console.error('panicked at made-up.rs:1 (a test)')")
        pg.wait_for_timeout(350)
        return n

    @staticmethod
    def until(pg, js, arg=None):
        """Waits for the state itself: a loaded machine draws no frame for a
        second now and then (the check after it says what is wrong)."""
        try:
            pg.wait_for_function(js, arg=arg, polling=50, timeout=20000)
        except Exception:  # noqa: BLE001 (a timeout: the check fails)
            pass

    def alone(self, browser, engine, screen):
        size, insets, _ = SCREENS[screen]
        what = f"{engine} {screen}"
        ctx, pg = self.page(browser, engine, screen)
        # The app says every frame where the arrows are.
        pg.evaluate("""() => { window.__box = "null"; window.__app = true;
          (function f() { if (window.__app) window.ocwJunction && ocwJunction(window.__box); requestAnimationFrame(f); })(); }""")
        shift = 88 if screen == "phone-430-bars" else 0
        b = arrows_box(size, insets, min(shift, size[0] / 2 - 113))
        pg.evaluate("(b) => { window.__box = JSON.stringify(b); }", b)
        self.until(pg, "(b) => ocwJunction.top === b[1]", b)
        n = self.all_on(pg)
        self.check(f"{what}: the page's elements are there", n >= 10, n)
        for turn in range(2):
            got = pg.evaluate(OVER, b)
            self.check(f"{what}: nothing is over the arrows ({turn})", not got["bad"] and got["points"] > 80, got)
            # Something new while the choice shows.
            pg.evaluate("""() => { const e = document.createElement("button"); e.textContent = "Late"; e.className = "late";
              e.style.cssText = "position:fixed;left:40%;bottom:50px;width:90px;height:40px"; document.body.append(e); }""")
            pg.wait_for_timeout(60)
        if self.a.shots:
            pg.screenshot(path=f"{self.a.shots}/alone-{engine}-{screen}.png")
        # A panel the rider opened moves instead: the log's where there is
        # room, the Devices panel always, whole on the screen.
        if size[1] >= 700:
            v = pg.evaluate(BOX, "#ocw-log .box")
            self.check(f"{what}: the log panel stands above the arrows",
                       v and v[0] == "visible" and v[4] <= b[1] + 0.5, (v, b))
        moved = pg.evaluate(BOX, "#ocw-devices")
        self.devices_panel(pg, what, moved, insets)
        # The choice is over: all of it is back.
        pg.evaluate("() => { window.__box = 'null'; }")
        self.until(pg, "() => ocwJunction.top === null")
        back = pg.evaluate("""() => ({left: document.querySelectorAll("[data-junction-aside]").length,
            seen: getComputedStyle(document.querySelector(".made-up")).visibility})""")
        self.check(f"{what}: all is back after it", back == {"left": 0, "seen": "visible"}, back)
        # Only a panel that would touch the arrows moved.
        rest = pg.evaluate(BOX, "#ocw-devices")
        if rest[1] < b[2] + 8 and rest[3] > b[0] - 8:
            self.check(f"{what}: the Devices panel stands above the arrows", moved[4] <= b[1] + 0.5 < rest[4], (moved, rest, b))
        else:
            self.check(f"{what}: the Devices panel beside the arrows stays where it is", moved == rest, (moved, rest, b))
        # An app that stops answering holds nothing back.
        pg.evaluate("(b) => { window.__box = JSON.stringify(b); }", b)
        self.until(pg, "(b) => ocwJunction.top === b[1]", b)
        held = pg.evaluate("document.querySelectorAll('[data-junction-aside]').length")
        pg.evaluate("() => { window.__app = false; }")
        self.until(pg, "() => ocwJunction.top === null")
        left = pg.evaluate("document.querySelectorAll('[data-junction-aside]').length")
        self.check(f"{what}: a silent app holds nothing back", held > 0 and left == 0, (held, left))
        # A long frame can delay the timer by several seconds too. Replay
        # its first overdue tick just before the app reports the next frame.
        slow = pg.evaluate("""async b => {
          const interval = window.setInterval, old = performance.now() - 2000;
          let tick;
          try {
            window.setInterval = (f, ms) => { tick ||= f; return interval(f, ms); };
            performance.now = () => old;
            ocwJunction(JSON.stringify(b));
          } finally {
            window.setInterval = interval;
            delete performance.now;
          }
          tick();
          const during = ocwJunction.top;
          ocwJunction(JSON.stringify(b));
          await new Promise(resolve => requestAnimationFrame(resolve));
          const after = ocwJunction.top;
          try {
            Object.defineProperty(document, "hidden", {configurable: true, value: true});
            performance.now = () => old;
            ocwJunction(JSON.stringify(b));
            delete performance.now;
            tick();
            return [during, after, ocwJunction.top];
          } finally {
            delete document.hidden;
            delete performance.now;
          }
        }""", b)
        self.check(f"{what}: a slow frame keeps the choice clear", slow[:2] == [b[1], b[1]], slow)
        self.check(f"{what}: a hidden app releases the choice without another frame", slow[2] is None, slow)
        ctx.close()

    def devices_panel(self, pg, what, v, insets):
        """The open panel is whole on the screen: its title and its × can
        be reached, and by scrolling its last line."""
        self.check(f"{what}: the Devices panel is on the screen",
                   v and v[0] == "visible" and v[2] >= insets[0] and v[4] <= pg.viewport_size["height"], v)
        got = pg.evaluate("""() => {
          const p = document.getElementById("ocw-devices"), r = p.getBoundingClientRect(), at = (e) => e.getBoundingClientRect();
          const close = at(document.getElementById("ocw-devices-hide")), scrolls = p.scrollHeight > p.clientHeight + 1;
          p.scrollTop = 1e6;
          const last = Math.max(...[...p.children].map((e) => at(e).bottom));
          p.scrollTop = 0;
          return {close: close.top >= r.top && close.bottom <= r.bottom, last: last <= r.bottom + 0.5,
            finger: !scrolls || getComputedStyle(p).pointerEvents === "auto", scrolls};
        }""")
        self.check(f"{what}: all of the Devices panel can be reached", got["close"] and got["last"] and got["finger"], got)

    def enter(self, pg, what, more=None, panel=False):
        """Enter VR is there, whole, clear of everything, and so is the
        bridge's button; `panel`: its panel too."""
        got = pg.evaluate(ENTER, more)
        self.check(f"{what}: Enter VR can be pressed and touches nothing",
                   not got["bad"] and "pair" in got and ("panel" in got) == panel, got)
        return got

    def press(self, pg, what, screen):
        """A real press or tap on it asks the headset."""
        before, b = pg.evaluate("window.__asked"), pg.evaluate(ENTER)["enter"]
        x, y = b[0] + b[2] / 2, b[1] + b[3] / 2
        (pg.touchscreen.tap if VR_SCREENS[screen][2] else pg.mouse.click)(x, y)
        self.until(pg, "(n) => window.__asked > n", before)
        self.check(f"{what}: a press on Enter VR asks the headset", pg.evaluate("window.__asked") == before + 1)

    def vr_overlays(self, pg, what, size):
        """A narrow display during warm-up, then the rider's own overlays.
        No room beside a menu: the two buttons may wait until it closes."""
        pg.evaluate("""() => {
          const b = document.getElementById("ocw-xr-enter");
          b.disabled = true;
          b.textContent = "Preparing the headset view … (128)";
          window.dispatchEvent(new Event("resize"));
        }""")
        warming = pg.evaluate(ENTER)
        self.check(f"{what}: the warm-up message fits beside the ride",
                   warming.get("preparing") and not warming["bad"] and "pair" in warming, warming)
        pg.evaluate("""() => {
          const b = document.getElementById("ocw-xr-enter");
          b.disabled = false;
          b.textContent = "Enter VR";
          window.dispatchEvent(new Event("resize"));
        }""")
        home = pg.evaluate(ENTER)["enter"]
        width, height = size
        menu_w = min(560, width - 28)
        row = [(width - menu_w) // 2, 40, menu_w, height - 80]
        for name, rect in [("menu", row), ("console", [0, 0, width, 324]), ("Devices panel", None)]:
            box = pg.evaluate("""([name, row]) => {
              window.ocw = {...window.ocw,
                menu: () => JSON.stringify({open: name === "menu", rows: [row]}),
                consoleState: () => JSON.stringify({open: name === "console"})};
              const devices = document.getElementById("ocw-devices");
              if (name === "Devices panel") document.getElementById("ocw-devices-show").click();
              window.dispatchEvent(new Event("resize"));
              const r = devices.getBoundingClientRect();
              return [r.left, r.top, r.width, r.height];
            }""", [name, row])
            got = pg.evaluate(ENTER, {name: rect or box})
            hidden = pg.evaluate("""() => ["ocw-xr-enter", "ocw-xr-pair-show"].every(
              id => getComputedStyle(document.getElementById(id)).visibility === "hidden")""")
            if rect is None:
                self.check(f"{what}: the Devices panel opened", box[2] > 0 and box[3] > 0, box)
            self.check(f"{what}: no VR button covers the {name}",
                       (hidden and width < 1000) or (not got["bad"] and "pair" in got), got)
            pg.evaluate("""() => {
              window.ocw = {...window.ocw, menu: () => "{}", consoleState: () => "{}"};
              document.getElementById("ocw-devices-hide").click();
              window.dispatchEvent(new Event("resize"));
            }""")
            back = self.enter(pg, f"{what}, after the {name}")
            self.check(f"{what}: Enter VR returns to its place after the {name}", back["enter"] == home, (home, back))
        if width == 320:
            # A phone control, its note and another button under it. A
            # tight fit must never put Enter VR on a button of the page.
            controls = {"control": [236, 85, 48, 48], "note": [12, 141, 296, 120],
                        "toggle": [236, 269, 48, 48], "reset": [119, 269, 109, 48]}
            pg.evaluate("""(controls) => {
              for (const [name, [x, y, w, h]] of Object.entries(controls)) {
                const e = document.createElement("button");
                e.setAttribute("data-ride-control", "");
                e.className = "mock-control";
                e.textContent = name;
                Object.assign(e.style, {position: "fixed", left: x+"px", top: y+"px", width: w+"px", height: h+"px"});
                document.body.append(e);
              }
              window.dispatchEvent(new Event("resize"));
            }""", controls)
            self.enter(pg, f"{what}, phone controls open", controls)
            pg.evaluate("""() => {
              document.querySelectorAll(".mock-control").forEach(e => e.remove());
              window.dispatchEvent(new Event("resize"));
            }""")

    def vr_trainer(self, pg, what):
        """Type a code in the real form. A made-up bridge reports four
        digits of power to exercise the button's width on a small phone."""
        pg.evaluate("""async () => {
          window.__bridge = {supported: true, code: null, paired: false};
          await ocwXr.offer({...window.ocw,
            devices: () => JSON.stringify({bridge: __bridge, rider_power_w: 1050}),
            console: (line) => {
              if (line === "bridge.pair TEST") Object.assign(__bridge, {code: "TEST", paired: true});
            }});
        }""")
        pg.click("#ocw-xr-pair-show")
        pg.fill("#ocw-xr-code", "TEST")
        pg.click("#ocw-xr-pair button[type=submit]")
        self.until(pg, "() => document.getElementById('ocw-xr-pair').hidden")
        self.check(f"{what}: a new connection closes the panel and shows the power",
                   pg.evaluate("""() => document.getElementById("ocw-xr-pair-show").textContent === "Trainer ● 1050 W"
                     && document.getElementById("ocw-xr-pair-show").getAttribute("aria-expanded") === 'false'"""))
        self.enter(pg, f"{what}, with a trainer")
        pg.evaluate("() => Object.assign(__bridge, {code: null, paired: false})")
        self.until(pg, """() => document.getElementById("ocw-xr-pair-show").textContent === 'Pair trainer'""")
        self.check(f"{what}: stopping clears the power",
                   pg.text_content("#ocw-xr-pair-show") == "Pair trainer" and "TEST" not in pg.text_content("#ocw-xr-pair-state"))

    def vr_keyboard(self, pg, what):
        """A keyboard shortens the viewport with the code field focused.
        Move the junction up by the same amount as the bottom edge."""
        pg.click("#ocw-xr-pair-show")
        for height in (430, 300):
            dy = height - pg.viewport_size["height"]
            pg.set_viewport_size({"width": 320, "height": height})
            pg.evaluate("""(dy) => {
              const b = JSON.parse(__box);
              b[1] += dy; b[3] += dy; __box = JSON.stringify(b);
              for (const k of ["junction_fan", "profile"]) if (__hud.hud[k]) __hud.hud[k][1] += dy;
              ocwJunction(__box); window.dispatchEvent(new Event("resize"));
            }""", dy)
            pg.wait_for_timeout(400)
            if height == 430:
                self.enter(pg, f"{what}, keyboard open", panel=True)
                self.check(f"{what}: the code field still takes input", pg.evaluate("""() => {
                  const e = document.getElementById("ocw-xr-code"), r = e.getBoundingClientRect();
                  return document.activeElement === e && document.elementFromPoint(r.x + 8, r.y + r.height / 2) === e;
                }"""))
            else:
                self.check(f"{what}: no focus in a hidden form when even the buttons cannot fit",
                           pg.evaluate("""() => !document.getElementById("ocw-xr-pair").contains(document.activeElement)"""))

    def vr_alone(self, browser, engine, screen):
        size = VR_SCREENS[screen][0]
        what = f"{engine} {screen} VR page"
        ctx, pg = self.page(browser, engine, screen, vr=True)
        self.until(pg, "() => { const b = document.getElementById('ocw-xr-enter'); return b && !b.hidden && !b.disabled; }")
        hud = json.loads(HUDS.read_text())[screen]
        pg.evaluate("""(h) => { window.__box = "null"; window.__hud = h;
          window.ocw = {...window.ocw, hudLayout: () => JSON.stringify(window.__hud.hud), hudMap: () => JSON.stringify(window.__hud.map)};
          window.dispatchEvent(new Event("resize"));
          (function f() { ocwJunction(window.__box); requestAnimationFrame(f); })(); }""", hud["ride"])
        pg.wait_for_timeout(700)
        rides = self.enter(pg, f"{what}, riding")
        # The choice comes up, with the HUD as it is beside it.
        b = [hud["choice"][i] for i in range(4)]
        # In the first moment already, before the page looks again.
        first = pg.evaluate("""([h, b]) => { window.__hud = h; window.__box = JSON.stringify(b); ocwJunction(window.__box);
          return document.querySelector("#ocw-xr-enter").hasAttribute("data-junction-aside"); }""", [hud["junction"], b])
        self.check(f"{what}: Enter VR does not make way for the choice", not first)
        pg.wait_for_timeout(400)
        at = self.enter(pg, f"{what}, at a junction")
        self.check(f"{what}: Enter VR stays in its place at a junction", at["enter"] == rides["enter"], (rides, at))
        if self.a.shots:
            pg.screenshot(path=f"{self.a.shots}/vr-alone-{engine}-{screen}.png")
        self.vr_overlays(pg, what, size)
        self.press(pg, f"{what}, at a junction", screen)
        # It was refused: the reason shows, clear of the choice too.
        self.until(pg, "() => !document.getElementById('ocw-xr-note').hidden")
        pg.wait_for_timeout(300)
        self.enter(pg, f"{what}, with a note")
        note = pg.evaluate(BOX, "#ocw-xr-note")
        self.check(f"{what}: the headset's answer is visible", note and note[0] == "visible"
                   and 0 <= note[1] < note[3] <= size[0] and 0 <= note[2] < note[4] <= size[1], note)
        got = pg.evaluate(OVER, b)
        self.check(f"{what}: nothing is over the arrows", not got["bad"] and got["points"] > 80, got)
        # The bridge's panel: opened by its button, whole, closed again.
        pg.click("#ocw-xr-pair-show")
        pg.wait_for_timeout(300)
        self.enter(pg, f"{what}, the trainer's panel open", panel=True)
        got = pg.evaluate(OVER, b)
        self.check(f"{what}: the trainer's panel is not over the arrows", not got["bad"], got)
        pg.click("#ocw-xr-pair-hide")
        self.enter(pg, f"{what}, the trainer's panel closed")
        pg.click("#ocw-xr-pair-show")
        pg.keyboard.press("Escape")
        self.check(f"{what}: Escape closes the trainer's panel",
                   pg.evaluate("""() => document.getElementById('ocw-xr-pair').hidden
                     && document.getElementById('ocw-xr-pair-show').getAttribute('aria-expanded') === 'false'"""))
        if screen in ("phone-320", "desktop"):
            self.vr_trainer(pg, what)
        if screen == "phone-320":
            self.vr_keyboard(pg, what)
        # What the rider opens over the ride. (On a low or narrow screen
        # the log's text takes all of it.)
        if size[1] >= 700 and size[0] >= 600:
            pg.evaluate("window.ocwLog.show()")
            pg.wait_for_timeout(700)
            self.enter(pg, f"{what}, the log open")
        ctx.close()

    def vr_with_app(self, browser, engine, screen):
        what = f"{engine} {screen} VR page"
        ctx, pg = self.page(browser, engine, screen, vr=True)
        ask = lambda n: json.loads(pg.evaluate(f"window.ocw.{n}()") or "{}")  # noqa: E731

        self.check(f"{what}: the ride draws", wait_app(pg, lambda: ask("hudLayout").get("top_panel"), 180))
        # (The first-ride tip has its seconds.)
        pg.wait_for_timeout(12000)
        keep = lambda: {"hud": {k: v for k, v in ask("hudLayout").items() if isinstance(v, (list, float, int)) and k != "top_right_lines"}, "map": {k: v for k, v in ask("hudMap").items()  # noqa: E731
                                                          if k in ("shown", "rect", "bar", "workout")}}
        record = {"ride": keep()}
        self.enter(pg, f"{what}, riding")
        if self.a.shots:
            pg.screenshot(path=f"{self.a.shots}/vr-{engine}-{screen}-ride.png")
        for n in (3, 2, 6):
            pg.evaluate("(n) => window.ocw.console(`dev.junction ${n}`)", n)
            shown = wait_app(pg, lambda: len(ask("hudLayout").get("junction_taps") or []) == n
                             and pg.evaluate("window.ocwJunction.top !== null"))
            self.check(f"{what}: {n} arrows show", shown, ask("hudLayout").get("junction_taps"))
            if not shown:
                continue
            pg.wait_for_timeout(600)
            if n == 3:
                record.update(junction=keep(), choice=pg.evaluate("window.ocwJunction.box"))
                if self.a.shots:
                    pg.screenshot(path=f"{self.a.shots}/vr-{engine}-{screen}-junction.png")
            self.enter(pg, f"{what}, {n} arrows")
            for i, (x, y) in enumerate(ask("hudLayout")["junction_taps"]):
                if VR_SCREENS[screen][2]:
                    pg.touchscreen.tap(x, y)
                    self.check(f"{what}: a tap on arrow {i + 1} of {n} chooses it",
                               wait_app(pg, lambda: ask("hudLayout").get("junction_selected") == i, 20))
        if self.a.huds:
            f = Path(self.a.huds)
            f.write_text(json.dumps({**(json.loads(f.read_text()) if f.exists() else {}), screen: record}) + "\n")
        self.press(pg, f"{what}, at a junction", screen)
        pg.click("#ocw-xr-pair-show")
        pg.wait_for_timeout(600)
        self.enter(pg, f"{what}, the trainer's panel open", panel=True)
        if self.a.shots:
            pg.screenshot(path=f"{self.a.shots}/vr-{engine}-{screen}-panel.png")
        ctx.close()

    def wired(self):
        """The page ships the rule's script, and this check is run."""
        line = "python3 scripts/test_web_junction.py"
        unit = (ROOT / "Makefile").read_text().split("\ntest-unit:", 1)[1].split("\n\n", 1)[0]
        extra = (HERE / "merge_check.py").read_text().split("EXTRA_A = [", 1)[1].split("EXTRA_B", 1)[0]
        self.check("part of make test-unit and of the merge check", "\t" + line in unit and line in extra)
        self.check("index.html loads ocw-junction.js", '<script src="ocw-junction.js"' in (WEB / "index.html").read_text())
        for f in ("build-web.sh", "web-remote.sh", "web-preview-site.py"):
            self.check(f"{f} ships ocw-junction.js", "ocw-junction.js" in (HERE / f).read_text())

    def blind(self, browser, engine):
        """Without the page's rule the check must find something."""
        screen = "phone-430-bars"
        ctx, pg = self.page(browser, engine, screen, block=True)
        self.all_on(pg)
        got = pg.evaluate(OVER, arrows_box(*SCREENS[screen][:2]))
        self.check(f"{engine}: the check finds a covered choice", len(got["bad"]) >= 3, got)
        for name in ("red", "black", "frame", "line", "shadow", "mark"):
            self.check(f"{engine}: the check finds the made-up {name}", f"drawn: div.made-up {name}" in got["bad"], got)
        ctx.close()

    def with_app(self, browser, engine, screen):
        what = f"{engine} {screen}"
        ctx, pg = self.page(browser, engine, screen)

        def hud():
            return json.loads(pg.evaluate("window.ocw.hudLayout()") or "{}")

        self.check(f"{what}: the ride draws", wait_app(pg, lambda: hud().get("top_panel"), 180), hud())
        for n in (3, 2, 4, 5, 6):
            pg.evaluate("(n) => window.ocw.console(`dev.junction ${n}`)", n)
            ok = wait_app(pg, lambda: len(hud().get("junction_taps") or []) == n
                          and pg.evaluate("window.ocwJunction.top !== null"))
            self.check(f"{what}: {n} arrows show", ok, hud().get("junction_taps"))
            if n == 3 and self.a.shots:
                pg.wait_for_timeout(1500)
                pg.screenshot(path=f"{self.a.shots}/app-{engine}-{screen}-ride.png")
            self.all_on(pg)
            for i, (x, y) in enumerate(hud()["junction_taps"]):
                if pg.evaluate("matchMedia('(pointer: coarse)').matches") or SCREENS[screen][2]:
                    pg.touchscreen.tap(x, y)
                    took = wait_app(pg, lambda: hud().get("junction_selected") == i, 20)
                    self.check(f"{what}: a tap on arrow {i + 1} of {n} chooses it", took,
                               (x, y, hud().get("junction_selected")))
            if n == 3:
                pg.evaluate("window.dispatchEvent(new Event('ocw-junction'))")
                self.devices_panel(pg, what, pg.evaluate(BOX, "#ocw-devices"), SCREENS[screen][1])
            f = hud()["junction_fan"]
            got = pg.evaluate(OVER, [f[0], f[1], f[0] + f[2], f[1] + f[3]])
            self.check(f"{what}: nothing is over the {n} arrows", not got["bad"] and got["points"] > 80, got)
            if n == 3 and self.a.shots:
                pg.screenshot(path=f"{self.a.shots}/app-{engine}-{screen}-everything.png")
        pg.evaluate("window.ocw.console('dev.junction off')")
        self.check(f"{what}: all is back after it", wait_app(pg,
            lambda: pg.evaluate("document.querySelectorAll('[data-junction-aside]').length") == 0))
        ctx.close()

    def go(self):
        from playwright.sync_api import sync_playwright
        sys.path.insert(0, str(HERE))
        from web_browser import MUTE_FLAGS, find, mute_browser, not_here, skipped
        missing_here = []
        if self.a.app:
            ws = load("web_serve", "web-serve.py")
            missing = ws.missing_build(self.a.app, ["ocw-gpu.js", "ocw_web_webxr_bg.wasm" if self.a.vr else "ocw_web_webgl2_bg.wasm"])
            if missing:
                sys.exit(missing)
            httpd = ws.server(self.a.app, stats={})
        else:
            self.wired()
            Page.stub = stub_module()
            httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Page)
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        self.root = f"http://127.0.0.1:{httpd.server_address[1]}/"
        with sync_playwright() as pw:
            def launch(engine):
                if engine == "webkit":
                    return mute_browser(pw.webkit.launch())
                soft = self.a.software or not self.a.app
                gl = (["--use-angle=swiftshader", "--enable-unsafe-swiftshader"] if soft
                      else ["--enable-features=Vulkan", "--use-angle=vulkan"])
                return mute_browser(pw.chromium.launch(executable_path=find(), args=[
                    "--ignore-gpu-blocklist", "--disable-features=WebGPU,WebGPUService",
                    "--disable-blink-features=WebGPU", "--no-proxy-server", "--password-store=basic",
                    *gl, *MUTE_FLAGS]))

            for engine in self.a.engines.split(","):
                try:
                    browser = launch(engine)
                except Exception as e:  # noqa: BLE001
                    why = not_here(e)
                    if not why:
                        raise
                    missing_here.append(f"{engine} cannot start here ({why})")
                    print(f"test_web_junction: {missing_here[-1]}")
                    continue
                if not self.a.app and not self.a.vr:
                    self.blind(browser, engine)
                runs = [] if self.a.vr else [(self.with_app if self.a.app else self.alone, x) for x in SCREENS]
                if self.a.vr or not self.a.app:
                    runs += [(self.vr_with_app if self.a.app else self.vr_alone, x) for x in VR_SCREENS]
                for run, screen in runs:
                    if self.a.screens and screen not in self.a.screens.split(","):
                        continue
                    try:
                        run(browser, engine, screen)
                    except Exception as e:  # noqa: BLE001
                        self.check(f"{engine} {screen}: the run finished", False, f"{e!r}\n" + "\n".join(self.said[-12:]))
                browser.close()
        print(f"test_web_junction: {self.n} checks, {len(self.bad)} failed")
        if missing_here and not self.bad:
            return skipped("test_web_junction", "; ".join(missing_here))
        return 1 if self.bad else 0


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--app", default="", help="target/web: the page with the app")
    p.add_argument("--engines", default="webkit,chromium")
    p.add_argument("--screens", default="", help="only these, by name")
    p.add_argument("--vr", action="store_true", help="only the VR page (with --app: a build with the WebXR module)")
    p.add_argument("--software", action="store_true")
    p.add_argument("--shots", default="")
    p.add_argument("--huds", default="", help="with --vr --app: writes the HUD's boxes there (scripts/web_vr_huds.json)")
    a = p.parse_args()
    screens = SCREENS if a.app and not a.vr else VR_SCREENS
    unknown = set(a.screens.split(",")) - screens.keys() if a.screens else set()
    if unknown:
        p.error("unknown screen(s): " + ", ".join(sorted(unknown)))
    try:
        import playwright  # noqa: F401
    except ImportError:
        if VENV.exists() and not os.environ.get("OCW_IN_VENV"):
            sys.exit(subprocess.call([str(VENV), str(Path(__file__).resolve()), *sys.argv[1:]],
                                     env={**os.environ, "OCW_IN_VENV": "1"}))
        sys.path.insert(0, str(HERE))
        from web_browser import skipped
        sys.exit(skipped("test_web_junction", "no Playwright here (make deps-webkit)"))
    if a.shots:
        os.makedirs(a.shots, exist_ok=True)
    sys.exit(Run(a).go())


if __name__ == "__main__":
    main()
