#!/usr/bin/env python3
"""The calm first screen of a ride (spec 3.2 *Calm first screen*; 11.4).

    scripts/test-web-first-screen.py [--out test-output/web-first-screen] [--dir target/web]
        [--engines chromium,webkit] [--cases first,hint,devices,slow,title] [--software]
        [--pictures LABEL [--screens laptop,full,phone,sideways]] [--python PYTHON]

Playwright (the venv of `make deps-webkit`) on target/web/ (`make web`), the
WebGL 2 build, every page a first visit (an empty profile):

  first     the Hills ride in windows of 1280 x 800 and 1920 x 1080 and on a
            phone (touch, 390 x 844 upright and 844 x 390 sideways): one short
            key line when the ride shows, gone after a few seconds, F1 brings
            every key and hides them again; no key line on the phone; the
            Devices box folded into its button, a click opens and closes it;
  hint      the sound's hint at window sizes from 320 x 568 to 2560 x 1440: over
            none of the app's boxes (the numbers, the navi, the junction
            picker, the profile, the ride's buttons) and none of the page's
            buttons; at the usual sizes it shows;
  devices   (Chromium) with a made-up Web Bluetooth: folded too, the button says
            that a trainer connects there; a remembered trainer that does not
            come back opens the box once, closed by the rider it stays closed –
            also when the heart-rate strap is back; with both back it stays
            folded; on a phone and in a small window the box never opens by
            itself: a few words at the button say it, clear of everything,
            and neither they nor the button lie where the junction picker
            comes up;
  slow      the app's download held back for 45 s: "Show log" is offered while
            it loads and goes when the ride shows, the log still opens; the
            same with a download that then fails: the offer stays, also when
            the loading screen goes later;
  title     a grid world by its address and a room by its join info: every title
            of the loading screen from the first moment, none with a build's
            name, a version or a zone.

`--pictures LABEL` only takes pictures instead (it needs the internet: the
published map of Liechtenstein, a solo ride as the home page's "Ride now"):
the loading screen's first title and the ride 2 s and 12 s after it shows, as
OUT/LABEL-ENGINE-SCREEN-{loading,ride-2s,ride-12s}.png.

Exits 0 when every check passed, 2 without Playwright.
"""

import argparse
import importlib.util
import json
import os
import re
import subprocess
import sys
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from web_browser import MUTE_FLAGS, mute_browser  # noqa: E402  (no sound: spec 11.4)

VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
CONFIG = {
    "channel": "preview", "worlds": "worlds/", "server": "", "voice": "", "signin": "",
    "build": "test-web-first-screen",
    "start": [{"title": "Hills (test route)", "text": "A test loop.", "query": "route=hills"}],
}
SCREENS = {
    "laptop": ((1280, 800), False), "full": ((1920, 1080), False),
    "phone": ((390, 844), True), "sideways": ((844, 390), True),
}
SIZES = [(320, 568), (390, 844), (600, 900), (640, 360), (844, 390), (1024, 640), (1024, 768), (1280, 720),
         (1280, 800), (1440, 900), (1920, 1080), (2560, 1440)]
# At these the hint must show (there is room beside everything).
USUAL = [(1024, 768), (1280, 720), (1280, 800), (1440, 900), (1920, 1080), (2560, 1440), (390, 844)]
# A map whose folder is named after its place, and the published earth.
MAP = "worlds/pkg/liechtenstein/15/manifest.json"
EARTH = "https://ocw-files.newk.it/worlds/earth/root.json%2347.141,9.521"
PREVIEW_ROOTS = os.path.join(HERE, "..", "crates", "ocw-worldstore", "keys", "preview-roots.json")
# (Playwright's WebKit on the Mac reports no coarse pointer: touch=on, as
# scripts/test-web-webkit.py.)
TOUCH = "&touch=on"
RIDE = "bots=3&power=200&gpu=webgl2&quality=low&name=Ada%20Rider"
# A build's name, a version, a date, an address or a zone.
TECHNICAL = re.compile(r"\d|nogl|main-|root\.json|://|grid|zone|@|world ", re.I)

# Every title of the loading screen, from the first moment.
TITLES = """window.__titles = []; new MutationObserver(() => {
  const h = document.querySelector('#ocw-status .ocw-load-head'), s = document.getElementById('ocw-status');
  const t = h && s && !s.hidden ? h.textContent : '';
  if (t && __titles[__titles.length - 1] !== t) __titles.push(t);
}).observe(document, {subtree: true, childList: true, characterData: true, attributes: true});"""
NO_BLUETOOTH = "Object.defineProperty(Navigator.prototype, 'bluetooth', {configurable: true, get: () => undefined});"
BLUETOOTH = """Object.defineProperty(Navigator.prototype, 'bluetooth', {configurable: true, get: () => ({
  getAvailability: () => Promise.resolve(true), getDevices: () => Promise.resolve([]),
  addEventListener() {}, removeEventListener() {},
  requestDevice: () => Promise.reject(new DOMException('cancelled', 'NotFoundError'))})});"""
# The sound waits for the rider's first click for good: Playwright's own
# evaluate() counts as a click in Chromium.
NO_CLICK = """for (const n of ['AudioContext', 'webkitAudioContext']) { const C = window[n]; if (!C) continue;
  Object.defineProperty(C.prototype, 'state', {configurable: true, get: () => 'suspended'});
  C.prototype.resume = () => new Promise(() => {}); }"""
REMEMBERED = "try { localStorage.setItem('ocw.devices', 'trainer\\tfake-trainer\\tKICKR TEST\\n'); } catch (e) {}"
# A trainer and a strap this browser remembers (the devices of
# web-ble-fake.js), of which the browser gives back only `permitted`.
BOTH = """try { localStorage.setItem('ocw.devices', 'trainer\\tfake-ftms-0001\\tOCW Fake FTMS\\nhr\\tfake-hr-0001\\tOCW Fake HR\\n');
  sessionStorage.setItem('ocwFakeBlePermitted', '%s'); } catch (e) {}"""
# The hint's box and every box it must not cover, [left, top, right, bottom].
HINT = """() => {
  const j = (f) => { try { return JSON.parse((window.ocw[f] && window.ocw[f]()) || '{}'); } catch (e) { return {}; } };
  const hud = j('hudLayout'), map = j('hudMap'), out = {};
  const put = (n, b) => { if (b) out[n] = [b[0], b[1], b[0] + b[2], b[1] + b[3]]; };
  for (const k of ['top_panel', 'top_right', 'profile', 'junction_fan', 'voice_panel', 'voice_box', 'touch_tip',
    'console_button', 'devices_slot']) put(k, hud[k]);
  (hud.chevrons || []).forEach((b, i) => put('chevron ' + i, b));
  (hud.buttons || []).forEach((b, i) => put('button ' + i, b));
  if (map.shown) put('navi', map.rect);
  const s = hud.ui_scale || 1, W = innerWidth, H = innerHeight;
  put('picker place', [W / 2 - 150 * s, H - 188 * s, 300 * s, 182 * s]);
  for (const q of ['#ocw-devices', '#ocw-devices-show', '#ocw-devices-note', '#ocw-preview-bar', '#ocw-log-offer',
    '#ocw-screen-tip']) {
    const e = document.querySelector(q), r = e && e.getBoundingClientRect();
    if (r && r.width > 0 && getComputedStyle(e).visibility !== 'hidden') put(q, [r.left, r.top, r.width, r.height]);
  }
  const h = document.getElementById('ocw-sound-hint'), r = h.getBoundingClientRect();
  return {hint: r.width > 0 ? [r.left, r.top, r.right, r.bottom] : null, wanted: !!j('audio').hint, text: h.textContent,
    boxes: out, size: [innerWidth, innerHeight], hud: hud.text};
}"""


def in_venv():
    try:
        import playwright  # noqa: F401
        return True
    except ImportError:
        return False


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def overlap(a, b):
    return a[0] < b[2] - 0.5 and b[0] < a[2] - 0.5 and a[1] < b[3] - 0.5 and b[1] < a[3] - 0.5


def same(a, b):
    """Two layouts alike: the same parts, no edge moved by more than 2 px."""
    if isinstance(a, dict) and isinstance(b, dict):
        return a.keys() == b.keys() and all(same(a[k], b[k]) for k in a)
    if isinstance(a, list) and isinstance(b, list):
        return len(a) == len(b) and all(map(same, a, b))
    if isinstance(a, (int, float)) and isinstance(b, (int, float)):
        return abs(a - b) <= 2
    return a == b


class Run:
    def __init__(self, a, root):
        self.a, self.root, self.checks, self.lines = a, root, [], []

    def check(self, name, ok, detail=""):
        self.checks.append({"check": name, "ok": bool(ok), "detail": str(detail)[:900]})
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {str(detail)[:260]}", flush=True)

    def page(self, browser, screen, init="", config=None):
        (w, h), touch = SCREENS[screen]
        opts = {"viewport": {"width": w, "height": h}}
        if touch:
            opts.update(device_scale_factor=2, has_touch=True, is_mobile=True)
        ctx = browser.new_context(**opts)
        ctx.add_init_script(";\n".join((TITLES, NO_CLICK, init)))
        ctx.route("**/config.json", lambda r: r.fulfill(
            status=200, content_type="application/json", body=json.dumps({**CONFIG, **(config or {})})))
        pg = ctx.new_page()
        pg.on("console", lambda m: self.lines.append(f"[{screen}] {m.type}: {m.text[:300]}"))
        pg.on("pageerror", lambda e: self.lines.append(f"[{screen}] PAGEERROR {e}"))
        return ctx, pg

    def shot(self, pg, name):
        path = os.path.join(self.a.out, name + ".png")
        pg.screenshot(path=path, timeout=90000)
        return path

    def shows(self, pg, seconds=150):
        """Waits until the ride shows (the loading screen is gone)."""
        pg.wait_for_function("() => window.ocw && document.getElementById('ocw-status').hidden"
                             " && window.ocwFrames > 20", timeout=seconds * 1000, polling=100)

    def settled(self, pg, still=1.3, limit=20):
        """The layout (HINT) once it has not changed for `still` seconds in
        which the app drew again, or as it is after `limit` seconds: the checks
        then judge that."""
        t0, last, since, drawn = time.time(), None, 0, 0
        while True:
            s, frames = pg.evaluate(HINT), pg.evaluate("window.ocwFrames")
            now = [s["size"], s["wanted"], s["hint"], s["boxes"]]
            if last is None or not same(now, last):
                last, since, drawn = now, time.time(), frames
            elif time.time() - since >= still and frames - drawn >= 10:
                return s
            if time.time() - t0 >= limit:
                print(f"     the layout of {s['size']} still changes after {limit} s", flush=True)
                return s
            pg.wait_for_timeout(200)

    # ------------------------------------------------------------ cases

    def first(self, browser, engine):
        for screen, (_, touch) in SCREENS.items():
            name = f"{engine} {screen}"
            ctx, pg = self.page(browser, screen, NO_BLUETOOTH)
            pg.goto(f"{self.root}?route=hills&{RIDE}{TOUCH if touch else ''}")
            self.shows(pg)
            text = lambda: json.loads(pg.evaluate("window.ocw.hudLayout()") or "{}").get("text", "")  # noqa: E731
            panel = lambda: json.loads(pg.evaluate("window.ocwDevicesPanel()"))  # noqa: E731
            pg.wait_for_timeout(1200)
            start, dev = text(), panel()
            self.shot(pg, f"{engine}-{screen}-ride")
            self.check(f"{name}: the Devices box starts folded into its button", dev["collapsed"] and not dev["expanded"]
                       and dev["button"] == "Devices", dev)
            if touch:
                self.check(f"{name}: no key line on a phone", "faster" not in start, start)
            else:
                key = [ln for ln in start.split("\n") if "faster" in ln or "F1" in ln]
                self.check(f"{name}: one short key line when the ride shows", len(key) == 1
                           and all(k in key[0] for k in ("faster", "slower", "steer", "F1 or ?: all keys"))
                           and "autodrive" not in start and "U-turn" not in start and "console" not in start, start)
                # (By the ride's own clock: on a busy machine it runs behind the wall's.)
                def clock(t):
                    m = re.search(r"time (\d+):(\d+):(\d+)", t)
                    return int(m[1]) * 3600 + int(m[2]) * 60 + int(m[3]) if m else 0

                t0, end = clock(start), time.time() + 60
                while ("faster" in text() or "F1" in text()) and time.time() < end:
                    pg.wait_for_timeout(250)
                took = clock(text()) - t0
                self.check(f"{name}: … gone after a few seconds", "faster" not in text() and "F1" not in text()
                           and 4 <= took <= 11, [took, text()])
                pg.locator("#ocw-canvas").focus()
                pg.keyboard.press("F1", delay=120)
                pg.wait_for_timeout(600)
                every = text().replace("\n", " ")
                self.check(f"{name}: F1 shows every key", all(k in every for k in (
                    "up: faster", "A: autodrive", "C: camera reset", "P: photo")), every)
                self.shot(pg, f"{engine}-{screen}-f1")
                pg.keyboard.press("F1", delay=120)
                pg.wait_for_timeout(600)
                self.check(f"{name}: F1 hides them again", "faster" not in text(), text())
            pg.locator("#ocw-devices-show").click()
            pg.wait_for_timeout(500)
            self.check(f"{name}: a click on the button opens the box", panel()["expanded"], panel())
            pg.locator("#ocw-devices-hide").click()
            pg.wait_for_timeout(500)
            self.check(f"{name}: × folds it again", panel()["collapsed"], panel())
            ctx.close()

    def hint(self, browser, engine):
        for screen in ("laptop", "phone"):
            ctx, pg = self.page(browser, screen, NO_BLUETOOTH)
            pg.goto(f"{self.root}?route=hills&{RIDE}{TOUCH if SCREENS[screen][1] else ''}")
            self.shows(pg)
            for size in ([SCREENS["phone"][0], SCREENS["sideways"][0]] if screen == "phone" else SIZES):
                pg.set_viewport_size({"width": size[0], "height": size[1]})
                s = self.settled(pg)
                name = f"{engine} {screen} {size[0]}x{size[1]}"
                if not s["wanted"]:
                    self.check(f"{name}: the sound waits for a click", False, s)
                    continue
                on = [n for n, b in s["boxes"].items() if n != "picker place" and s["hint"] and overlap(s["hint"], b)]
                self.check(f"{name}: the sound's hint covers no number and no button", not on
                           and "top_panel" in s["boxes"], [on, s["hint"], s["boxes"]])
                inside = not s["hint"] or (s["hint"][0] >= 0 and s["hint"][1] >= 0 and s["hint"][2] <= size[0]
                                           and s["hint"][3] <= size[1])
                self.check(f"{name}: … it is whole", inside and (s["hint"] or size not in USUAL), s["hint"])
                button = s["boxes"].get("#ocw-devices-show")
                if button:
                    under = [n for n in ("navi", "junction_fan", "top_panel") if n in s["boxes"]
                             and overlap(button, s["boxes"][n])]
                    self.check(f"{name}: the Devices button is whole and covers nothing", not under and button[0] >= 0
                               and button[1] >= 0 and button[2] <= size[0] and button[3] <= size[1], [under, button])
                self.shot(pg, f"{engine}-hint-{screen}-{size[0]}x{size[1]}")
            ctx.close()

    def devices(self, browser, engine):
        if engine != "chromium":
            return
        ctx, pg = self.page(browser, "laptop", BLUETOOTH)
        panel = lambda: json.loads(pg.evaluate("window.ocwDevicesPanel()"))  # noqa: E731
        pg.goto(f"{self.root}?route=hills&{RIDE}")
        self.shows(pg)
        pg.wait_for_timeout(1000)
        dev = panel()
        self.check("Web Bluetooth: folded, the button says that a trainer connects there",
                   dev["collapsed"] and dev["bluetooth"] and "trainer" in dev["button"], dev)
        self.shot(pg, "chromium-devices-bluetooth")
        pg.wait_for_timeout(10000)
        self.check("Web Bluetooth: it stays folded without a remembered device", panel()["collapsed"], panel())
        ctx.close()
        ctx, pg = self.page(browser, "laptop", BLUETOOTH + REMEMBERED)
        pg.goto(f"{self.root}?route=hills&{RIDE}")
        self.shows(pg)
        pg.wait_for_timeout(1500)
        self.check("a remembered trainer: folded while it may still come back", panel()["collapsed"], panel())
        pg.wait_for_timeout(9000)
        said = pg.evaluate("document.getElementById('ocw-devices-list').innerText")
        self.check("a remembered trainer that does not come back opens the box", panel()["expanded"]
                   and "KICKR TEST" in said, [panel(), said])
        self.shot(pg, "chromium-devices-remembered")
        pg.locator("#ocw-devices-hide").click()
        pg.wait_for_timeout(10000)
        self.check("… closed by the rider it stays closed, the button says which device is missing",
                   panel()["collapsed"] and panel()["button"] == "Not connected: KICKR TEST", panel())
        ctx.close()
        self.devices_strap(browser)
        self.devices_small(browser)

    def devices_strap(self, browser):
        """A trainer and a strap are remembered, one of them or both come back."""
        with open(os.path.join(HERE, "web-ble-fake.js")) as f:
            fake = f.read()
        for back, permitted in (("only the strap", '["hr"]'), ("only the trainer", '["trainer"]'),
                                ("both", '["trainer","hr"]')):
            ctx, pg = self.page(browser, "laptop", BOTH % permitted + ";" + fake)
            panel = lambda: json.loads(pg.evaluate("window.ocwDevicesPanel()"))  # noqa: B023,E731
            pg.goto(f"{self.root}?route=hills&{RIDE}")
            self.shows(pg)
            pg.wait_for_timeout(14000)
            dev, said = panel(), pg.evaluate("document.getElementById('ocw-devices-list').textContent")
            self.shot(pg, f"chromium-devices-back-{back.replace(' ', '-')}")
            name = f"a remembered trainer and strap, {back} back"
            if back == "both":
                self.check(f"{name}: the box stays folded", dev["collapsed"] and not dev["lost"] and dev["connected"] == 2
                           and "●" in dev["button"], [dev, said])
            else:
                gone = "OCW Fake FTMS" if back == "only the strap" else "OCW Fake HR"
                self.check(f"{name}: the box opens, stays open and names the other", dev["expanded"] and dev["lost"]
                           and dev["connected"] == 1 and f"{gone} – not connected" in said, [dev, said])
            ctx.close()

    def devices_small(self, browser):
        """A phone and a small window: nothing opens over the road and the picker."""
        for screen, size in (("phone", None), ("sideways", None), ("laptop", (844, 390)), ("laptop", (640, 360))):
            touch = SCREENS[screen][1]
            for case, init in (("first ride", BLUETOOTH), ("remembered", BLUETOOTH + REMEMBERED)):
                if case == "first ride" and not touch:
                    continue
                ctx, pg = self.page(browser, screen, init)
                if size:
                    pg.set_viewport_size({"width": size[0], "height": size[1]})
                panel = lambda: json.loads(pg.evaluate("window.ocwDevicesPanel()"))  # noqa: B023,E731
                name = f"{screen if touch else '%dx%d' % size}, {case}"
                pg.goto(f"{self.root}?route=hills&{RIDE}{TOUCH if touch else ''}")
                self.shows(pg)
                seen, opened, on, under, t0 = {}, 0, set(), set(), time.time()
                since = {}
                while time.time() - t0 < 14:
                    s, dev = pg.evaluate(HINT), panel()
                    opened += dev["expanded"]
                    seen.setdefault(dev["note"], round(time.time() - t0, 1))
                    note, button = s["boxes"].get("#ocw-devices-note"), s["boxes"].get("#ocw-devices-show")
                    if button:
                        under |= {n for n in ("picker place", "navi", "top_panel", "profile")
                                  if n in s["boxes"] and overlap(button, s["boxes"][n])}
                    if note:
                        # The page places the words every half second: what
                        # comes up in between (the first ride photo's
                        # preview in the top-right column) may touch them
                        # until then, not longer.
                        now = {n for n, b in s["boxes"].items() if n != "#ocw-devices-note" and overlap(note, b)}
                        now |= {"hint"} if s["hint"] and overlap(note, s["hint"]) else set()
                        since = {n: since.get(n, time.time()) for n in now}
                        on |= {n for n, at in since.items() if time.time() - at > 1.2}
                        if note[0] < 0 or note[1] < 0 or note[2] > s["size"][0] or note[3] > s["size"][1]:
                            on.add("the window's edge")
                    else:
                        since = {}
                    if note and "shot" not in seen:
                        seen["shot"] = 1
                        self.shot(pg, f"chromium-devices-{name.replace(', ', '-').replace(' ', '-')}")
                    pg.wait_for_timeout(300)
                dev = panel()
                self.check(f"{name}: the box does not open by itself", not opened, [opened, dev])
                self.check(f"{name}: the button covers nothing, nor the picker's place", not under, sorted(under))
                want = "Connect a trainer" if case == "first ride" else "KICKR TEST is not connected"
                self.check(f"{name}: a few words at the button say it, clear of everything", want in seen and not on
                           and (dev["note"] == want) == (case == "remembered"), [seen, sorted(on), dev])
                if note:
                    away = max(note[0] - button[2], button[0] - note[2], note[1] - button[3], button[1] - note[3])
                    self.check(f"{name}: … beside or under the button", away < 12 or not touch, [note, button])
                if case == "remembered":
                    pg.locator("#ocw-devices-note").click()
                    pg.wait_for_timeout(500)
                    self.check(f"{name}: a tap on them opens the box", panel()["expanded"] and not panel()["note"], panel())
                ctx.close()

    def slow(self, browser, engine):
        offered = "() => !!document.querySelector('#ocw-log-offer:not([hidden])')"
        for case in ("ride", "error"):
            ctx, pg = self.page(browser, "laptop", NO_BLUETOOTH)
            held = []
            pg.route("**/*.wasm", lambda route: held.append(route))  # noqa: B023
            pg.goto(f"{self.root}?route=hills&{RIDE}")
            try:
                pg.wait_for_function(offered, timeout=60000)
            except Exception as e:  # noqa: BLE001
                self.lines.append(f"[slow {case}] {e}")
            state = json.loads(pg.evaluate("window.ocwLog.state()"))
            self.check(f"{engine} slow {case}: Show log is offered while the page still loads after 45 s",
                       pg.evaluate(offered) and "still loading" in state["offered"], state["offered"])
            self.shot(pg, f"{engine}-slow-{case}-loading")
            # Playwright's routes answer on this thread only.
            end = time.time() + 60
            s = ""
            while time.time() < end:
                while held:
                    route = held.pop()
                    route.continue_() if case == "ride" else route.abort()
                pg.wait_for_timeout(200)
                s = pg.evaluate("(() => { const s = document.getElementById('ocw-status');"
                                " return s.hidden ? 'ride' : /error/.test(s.className) ? 'error' : ''; })()")
                if s == case:
                    break
            pg.wait_for_timeout(1500)
            state = json.loads(pg.evaluate("window.ocwLog.state()"))
            if case == "ride":
                self.check(f"{engine} slow {case}: the offer goes when the ride shows", s == "ride"
                           and not pg.evaluate(offered) and not state["offered"], [s, state["offered"]])
                self.shot(pg, f"{engine}-slow-{case}")
                pg.evaluate("window.ocwLog.show()")
                pg.wait_for_timeout(500)
                text = pg.evaluate("document.getElementById('ocw-log').innerText")
                self.check(f"{engine} slow {case}: the log still opens and tells of it", "still loading after 45 s" in text
                           and "withdrawn" in text, text[-300:])
            else:
                self.check(f"{engine} slow {case}: after an error the offer stays", s == "error" and pg.evaluate(offered)
                           and "error" in state["offered"], [s, state["offered"]])
                self.shot(pg, f"{engine}-slow-{case}")
                pg.evaluate("document.getElementById('ocw-status').hidden = true")
                pg.wait_for_timeout(1000)
                self.check(f"{engine} slow {case}: … also when the loading screen goes later", pg.evaluate(offered), "")
            ctx.close()

    def title(self, browser, engine):
        join = json.dumps({
            "webtransport": "https://127.0.0.1:9", "cert_hashes": ["ab" * 32], "world": "grid/32n/black-forest-north-karlsruhe",
            "earth_version": "2026.12.21.3", "start": {"lat": 48.7606, "lon": 8.2398}})
        # (Room ids are the server's: this one says nothing about the place.)
        for case, query, want in (
                ("address", f"world={self.root}{MAP}&route=vaduz-malbun&{RIDE}", "Loading Liechtenstein"),
                ("room", f"together=1&{RIDE}", "Loading Black Forest (north)")):
            ctx, pg = self.page(browser, "laptop", NO_BLUETOOTH, {"server": "https://rides.example/join.json"})
            pg.route("**/join.json*", lambda r: r.fulfill(
                status=200, content_type="application/json", headers={"access-control-allow-origin": "*"}, body=join))
            # The map's index does not come while the title is watched.
            held = []
            pg.route(re.compile(r"^[^?]*/worlds/"), lambda r: held.append(r))  # noqa: B023
            pg.goto(f"{self.root}?{query}")
            try:
                pg.wait_for_function("() => window.ocw && document.querySelector('#ocw-status .ocw-load-details')",
                                     timeout=60000)
            except Exception as e:  # noqa: BLE001
                self.lines.append(f"[title {case}] {e}")
            pg.wait_for_timeout(2000)
            seen = pg.evaluate("window.__titles")
            # (A server's room is known once its join info is there: the app's name until then.)
            named = [t for t in seen if t != "Loading Open Cycling World …"]
            self.check(f"{engine} title {case}: no build's name, version or zone in any title", named
                       and not [t for t in named if TECHNICAL.search(t)], seen)
            first = named if case == "room" else seen
            self.check(f"{engine} title {case}: the place's name from the first moment", first and set(first) == {want}, seen)
            self.shot(pg, f"{engine}-title-{case}")
            for r in held:
                try:
                    r.abort()
                except Exception:  # noqa: BLE001
                    pass
            ctx.close()

    def pictures(self, browser, engine):
        with open(PREVIEW_ROOTS) as f:
            root = json.load(f)[0]["public_key"]
        for screen in self.a.screens.split(","):
            ctx, pg = self.page(browser, screen, NO_BLUETOOTH if engine == "webkit" else "")
            name = f"{self.a.pictures}-{engine}-{screen}"
            pg.goto(f"{self.root}?world={EARTH}&free=1&trust-root={root}&{RIDE.replace('quality=low&', '')}"
                    f"{TOUCH if SCREENS[screen][1] else ''}")
            pg.wait_for_function("() => /manifest/.test(document.getElementById('ocw-status').textContent)", timeout=90000,
                                 polling=50)
            self.shot(pg, name + "-loading")
            self.shows(pg, 240)
            t = time.time()
            pg.wait_for_timeout(2000)
            self.shot(pg, name + "-ride-2s")
            pg.wait_for_timeout(max(0, 12000 - (time.time() - t) * 1000))
            self.shot(pg, name + "-ride-12s")
            print(f"{name}: titles {pg.evaluate('window.__titles')}, hint {pg.evaluate(HINT)['hint']}", flush=True)
            ctx.close()


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/web-first-screen")
    p.add_argument("--engines", default="chromium,webkit")
    p.add_argument("--cases", default="first,hint,devices,slow,title")
    p.add_argument("--pictures", default="", help="only pictures, with this label")
    p.add_argument("--screens", default=",".join(SCREENS))
    p.add_argument("--software", action="store_true", help="Chromium's WebGL 2 on SwiftShader")
    p.add_argument("--python", default=None)
    a = p.parse_args()
    if not in_venv():
        py = a.python or os.path.join(VENV, "bin", "python")
        if not os.path.exists(py):
            print("test-web-first-screen: no Playwright here – run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    from playwright.sync_api import sync_playwright

    ws = load("web_serve", "web-serve.py")
    missing = ws.missing_build(a.dir, ["ocw-log.js", "ocw_web_webgl2_bg.wasm"])
    if missing:
        sys.exit(missing)
    os.makedirs(a.out, exist_ok=True)
    httpd = ws.server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    run = Run(a, f"http://127.0.0.1:{httpd.server_address[1]}/")
    with sync_playwright() as pw:
        for engine in a.engines.split(","):
            if engine == "webkit":
                browser = mute_browser(pw.webkit.launch())
            else:
                args = ["--ignore-gpu-blocklist", "--no-proxy-server", "--password-store=basic",
                        "--autoplay-policy=document-user-activation-required"]
                args += (["--use-angle=swiftshader", "--enable-unsafe-swiftshader"] if a.software
                         else ["--enable-features=Vulkan", "--use-angle=vulkan"])
                browser = mute_browser(pw.chromium.launch(executable_path=load("web_browser", "web_browser.py").find(),
                                                          args=[*args, *MUTE_FLAGS]))
            for case in ["pictures"] if a.pictures else a.cases.split(","):
                try:
                    getattr(run, case)(browser, engine)
                except Exception as e:  # noqa: BLE001
                    run.check(f"{engine} {case}: the run finished", False, repr(e))
            browser.close()
    httpd.shutdown()
    failed = [c for c in run.checks if not c["ok"]]
    with open(os.path.join(a.out, "first-screen.json"), "w") as f:
        json.dump({"checks": run.checks, "ok": not failed}, f, indent=2)
    with open(os.path.join(a.out, "first-screen.log"), "w") as f:
        f.write("\n".join(run.lines) + "\n")
    print(f"{len(run.checks) - len(failed)} of {len(run.checks)} checks passed")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
