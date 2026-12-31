#!/usr/bin/env python3
"""The on-screen touch controls of the browser app (spec 3.2.3 *The on-screen controls*; 11.4).

    scripts/test-web-touch.py [--out test-output/web-touch] [--dir target/web]
                              [--engines webkit,chromium] [--cases phone,phone-landscape,tablet,tablet-landscape]
                              [--software] [--python PYTHON]

Playwright (`make deps-webkit`) on target/web/ (`make web`), with touch
emulation, the Hills ride on WebGL 2 at Low on the virtual trainer:

  webkit    Safari's engine as an iPhone (430 x 932 at 3, the notch's
            insets through ?safe-insets=) and an iPad (820 x 1180 at 2);
  chromium  the pinned Chromium as an Android phone and tablet of the same
            sizes.

Each engine rides the cases

  phone             430 x 932, insets 59 / 0 / 34 / 0 (the full run, with
                    a screen video of the touch session);
  phone-landscape   932 x 430, insets 0 / 59 / 21 / 59;
  tablet            820 x 1180, insets 24 / 0 / 20 / 0;
  tablet-landscape  1180 x 820, insets 24 / 0 / 20 / 0;

and checks in each (Chromium: every touch is a real one through the
DevTools protocol; WebKit: taps are Playwright's touchscreen, holds and
drags touch pointers on the canvas):

- the layout: the menu button and the hide button (the eye) show, 44 px or
  more, inside the safe area, on no HUD box, chevron or page button; no
  stop / - / + button anywhere; the faster / slower zones are the top and
  the bottom quarter of the safe area;
- a tap at the top is faster (+25 W, "▲ … W" at the top edge), a tap at
  the bottom slower (−10 W, "▼ … W"), neither steers; held, the top ramps
  the power up and the bottom down (to 0, without the brake); with no
  extra power left a tap at the bottom lowers the virtual trainer's power,
  never a stop (spec 3.2 *Power source and the power keys*, 2026-12-12),
  the top adds again; a tap in the half between steers and changes no
  power;
- no accidental steps: a drag across the top, two fingers (a pinch), taps
  behind the notch and on the home indicator;
- left-handed (`controls.touch_hand left`): the two buttons mirrored at
  the top right (☰ in the corner), clear of the HUD's boxes, the sides
  unchanged; back with *right*;
- the hide button: the chevrons, the zone marks and the tips are not drawn
  (the page's Devices button neither), a note says "Controls hidden – they
  still work" the first time, and every touch area still works – faster,
  slower, steering; the state survives a reload; a second tap shows them;
- the menu by touch: ☰ opens the menu the Esc key opens, the zones are off
  under it, a tap on *Settings* opens it, on into *Controls* and *Touch
  and unicorn mode*, the › / ‹ of *Touch controls* hides and shows the
  controls, *Back* goes up page by page, World → Traffic and Settings →
  Devices → Heart rate by taps (spec 3.4.2), ☰
  closes the menu;
- (phone) a text field: Ride → Join's link field starts typing, the page's
  text bar shows, a tap into it and typed text reach the field (the
  on-screen keyboard's path), Backspace and Done work;
- (phone) the page log's panel open: the zones are off, steering stays;
- (phone) the page's full-screen and turn tips wait for the workshop
  to close and the ride to resume, with a controlled clock;
- no page error.

  OUT/web-touch-<time>-<engine>-<case>-<what>.png   screenshots: controls
        shown, the faster and slower feedback, controls hidden (with the
        note and without), the menu opened by the button, Settings
  OUT/web-touch-<time>-<engine>-phone-session.webm  the phone's touch session
  OUT/web-touch-<time>.json / .log                  checks and the console

Without Playwright (no `make deps-webkit`) it says so and exits 2.
Exits 0 when every check passed.
"""

import argparse
import datetime
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import threading
import time
from web_browser import MUTE_FLAGS, mute_browser  # noqa: E402  (no sound: spec 11.4)

HERE = os.path.dirname(os.path.abspath(__file__))
VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
CONFIG = json.dumps({"worlds": "worlds/", "server": "", "voice": "", "signin": "", "build": "test-web-touch"})
IPHONE_UA = ("Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 "
             "(KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1")
IPAD_UA = ("Mozilla/5.0 (iPad; CPU OS 18_0 like Mac OS X) AppleWebKit/605.1.15 "
           "(KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1")
ANDROID_UA = ("Mozilla/5.0 (Linux; Android 14; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) "
              "Chrome/131.0.0.0 Mobile Safari/537.36")
ANDROID_TABLET_UA = ("Mozilla/5.0 (Linux; Android 14; Pixel Tablet) AppleWebKit/537.36 (KHTML, like Gecko) "
                     "Chrome/131.0.0.0 Safari/537.36")
# Safari 26's navigator.gpu (WebKit on Linux has none): the page takes WebGL 2.
FAKE_GPU = """
if (!navigator.gpu) {
  Object.defineProperty(Navigator.prototype, "gpu", {get: () => ({
    requestAdapter: async () => ({features: new Set(), limits: {}}),
    getPreferredCanvasFormat: () => "bgra8unorm",
  }), configurable: true});
}
"""
# The iPhone's Safari has no element full screen and no Web Bluetooth.
NO_FULLSCREEN = """
for (const k of ["fullscreenEnabled", "webkitFullscreenEnabled"]) {
  Object.defineProperty(Document.prototype, k, {get: () => false, configurable: true});
}
"""
# The cases: CSS size, the safe-area insets (top, right, bottom, left),
# the device pixel ratio, a phone or a tablet, the rider's (made-up) name,
# the bots and the hour of the pictures. The browser's rider without an
# account is the plain one (the mirror is locked, spec 4C), so the
# pictures differ by the group around them and the light.
CASES = {
    "phone": ((430, 932), (59, 0, 34, 0), 3, "phone", "Ada Rider", (3, "time 2026-06-20 10:30")),
    "phone-landscape": ((932, 430), (0, 59, 21, 59), 3, "phone", "Bea Climber", (5, "time 2026-07-01 19:40")),
    "tablet": ((820, 1180), (24, 0, 20, 0), 2, "tablet", "Cleo Sprinter", (2, "time 2026-09-10 08:10")),
    "tablet-landscape": ((1180, 820), (24, 0, 20, 0), 2, "tablet", "Dana Rouleur", (6, "time 2026-04-12 15:00")),
}
# A touch pointer on the canvas (winit reads pointer events; Playwright's
# touchscreen can only tap).
POINTER_JS = """([type, x, y, id]) => {
  const c = document.getElementById('ocw-canvas');
  const up = type === 'pointerup' || type === 'pointercancel';
  const init = {pointerId: id || 41, pointerType: 'touch', isPrimary: (id || 41) === 41,
    clientX: x, clientY: y, screenX: x, screenY: y, bubbles: true, cancelable: true, composed: true,
    pressure: up ? 0 : 0.5, buttons: up ? 0 : 1, button: up || type === 'pointerdown' ? 0 : -1,
    width: 20, height: 20};
  // A move carries itself as its coalesced event (winit reads those).
  if (type === 'pointermove') init.coalescedEvents = [new PointerEvent(type, init)];
  c.dispatchEvent(new PointerEvent(type, init));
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


def quarter_zones(size, insets):
    """Where the faster zone ends and the slower zone starts (CSS px from
    the top): a quarter of the safe area's height from its top and bottom."""
    (_, h), (top, _, bottom, _) = size, insets
    zone = (h - top - bottom) / 4
    return top + zone, h - bottom - zone


def workshop_tips(browser, engine, directory, check):
    """Use the built phone page and a controlled clock for the ride's two tips.
    The app sends workshop(False) on the first frame with the menu up to date.
    """
    with open(os.path.join(directory, "index.html"), encoding="utf-8") as f:
        html = f.read()
    start = html.index("window.ocwScreen =")
    screen = html[start:html.index("</script>", start)]
    bare = re.sub(r"<script\b[^>]*>.*?</script>", "", html, flags=re.S)
    phone, turned = (dict(width=w, height=h) for w, h in ((390, 844), (844, 390)))
    ctx = browser.new_context(viewport=phone, screen=phone, is_mobile=True, has_touch=True,
                              user_agent=IPHONE_UA if engine == "webkit" else ANDROID_UA)
    ctx.route("**/*", lambda r: r.fulfill(content_type="text/html", body=bare)
              if r.request.resource_type == "document" else r.fulfill(status=204, body=""))
    pg = ctx.new_page()
    errors = []
    pg.on("pageerror", lambda e: errors.append(str(e)))

    def start_ride():
        pg.goto("http://127.0.0.1/")
        pg.evaluate("""() => {
          document.getElementById("ocw-status").hidden = true;
          const bar = document.getElementById("ocw-preview-bar");
          if (bar) bar.hidden = true;
          if (!navigator.maxTouchPoints) Object.defineProperty(navigator, "maxTouchPoints", {value: 5});
          window.now = 1000;
          Object.defineProperty(performance, "now", {value: () => now});
          window.setInterval = (f, ms) => { if (ms === 500) window.tick = f; };
          window.step = (ms = 0) => { now += ms; tick(); };
          window.menu = {};
          window.controls = {};
          window.ocw = {menu: () => JSON.stringify(menu), steer: () => JSON.stringify(controls)};
        }""")
        pg.add_script_tag(content=screen)
        pg.evaluate("ocwScreen.ride()")

    def expect(name, action, kind="", seen=False):
        pg.evaluate("() => {" + action + "}")
        state = pg.evaluate("""() => {
          const tip = document.getElementById("ocw-screen-tip");
          const buttons = Array.from(tip.querySelectorAll("button")).some(b => b.getClientRects().length);
          return [JSON.parse(ocwScreen.state()).tip, !!tip.getClientRects().length,
                  buttons, !!localStorage.getItem("ocw.tip.turn")];
        }""")
        check(f"{engine} workshop: {name}", state == [kind, bool(kind), kind == "fullscreen", seen], state)

    try:
        start_ride()
        expect("visible before entering", "step()", "turn")
        expect("first catalogue frame", "step(1250); ocwScreen.workshop(true)")
        expect("choosing takes no hint time", "step(18500)")
        expect("a quick return to the catalogue", "ocwScreen.workshop(false); ocwScreen.workshop(true)")
        expect("Back also opens the menu", "ocwScreen.workshop(false); menu.open = true")
        expect("menu leaves the hint paused", "step(12000)")
        expect("Resume", "menu.open = false; step(500)", "turn")
        expect("6750 ms left", "step(6749)", "turn")
        expect("expires once", "step(1)", seen=True)
        expect("full screen has buttons", "controls.tip = true; step()", "fullscreen", True)
        expect("choosing hides those buttons", "ocwScreen.workshop(true); step(9000)", seen=True)
        expect("Go Ride! restores them", "ocwScreen.workshop(false)", "fullscreen", True)

        start_ride()
        expect("workshop before first hint", "localStorage.clear(); ocwScreen.workshop(true); step()")
        pg.set_viewport_size(turned)
        expect("turn before first hint", "step(15000); ocwScreen.workshop(false)")
        pg.set_viewport_size(phone)
        expect("still gets that first hint", "step()", "turn")
        expect("back in workshop", "ocwScreen.workshop(true)")
        pg.set_viewport_size(turned)
        expect("turn ends a seen hint", "step(15000); ocwScreen.workshop(false)", seen=True)
        pg.set_viewport_size(phone)
        expect("no repeat in portrait", "step(500)", seen=True)
        start_ride()
        expect("no repeat on a fresh ride", "step()", seen=True)
    finally:
        ctx.close()
        check(f"{engine} workshop: no page errors", not errors, errors[:5])


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/web-touch")
    p.add_argument("--engines", default="webkit,chromium")
    p.add_argument("--cases", default=",".join(CASES))
    p.add_argument("--software", action="store_true", help="Chromium's WebGL 2 on SwiftShader")
    p.add_argument("--python", default=None)
    a = p.parse_args()
    if not in_venv():
        py = a.python or os.path.join(VENV, "bin", "python")
        if not os.path.exists(py):
            print("test-web-touch: no Playwright here – run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    from playwright.sync_api import sync_playwright

    ws = load("web_serve", "web-serve.py")
    missing = ws.missing_build(a.dir, ["ocw-gpu.js", "ocw_web_webgl2_bg.wasm"])
    if missing:
        sys.exit(missing)
    os.makedirs(a.out, exist_ok=True)
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    base = os.path.join(a.out, "web-touch-" + stamp)
    httpd = ws.server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    root = f"http://127.0.0.1:{httpd.server_address[1]}/"
    checks, lines, shots, videos = [], [], [], []
    t0 = time.time()
    summary = {"ok": False}

    def check(name, ok, detail=""):
        checks.append({"check": name, "ok": bool(ok), "detail": str(detail)[:700]})
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {str(detail)[:220]}", flush=True)

    def run(engine, case, browser):
        size, insets, dpr, kind, name, (bots, scene) = CASES[case]
        w, h = size
        it, ir, ib, il = insets
        label = f"{engine} {case}"
        full = case == "phone"
        if engine == "webkit":
            ua = IPHONE_UA if kind == "phone" else IPAD_UA
        else:
            ua = ANDROID_UA if kind == "phone" else ANDROID_TABLET_UA
        if engine == "chromium":
            # Chromium at pixel ratio 1: with a higher ratio the Low preset's
            # pixel-ratio cap (a scale factor override) is on, and the app
            # then reads pointer positions ratio times too large – a bug of
            # its own (spec 3.2.3 *Found*), not this test's subject.
            dpr = 1
        video_dir = os.path.join(a.out, f".video-{stamp}-{engine}-{case}") if full else None
        ctx = browser.new_context(viewport={"width": w, "height": h}, screen={"width": w, "height": h},
                                  device_scale_factor=dpr, is_mobile=True, has_touch=True, user_agent=ua,
                                  **({"record_video_dir": video_dir, "record_video_size": {"width": w, "height": h}}
                                     if video_dir else {}))
        ctx.add_init_script(FAKE_GPU + (NO_FULLSCREEN if engine == "webkit" and kind == "phone" else ""))
        # What the page saw of the test's touches (for a failed check).
        ctx.add_init_script("""window.__ptr = [];
            for (const t of ["pointerdown", "pointercancel", "touchstart"]) addEventListener(t, (e) => {
              window.__ptr.push([t, e.pointerType || "", (e.target && e.target.id) || String(e.target && e.target.tagName),
                Math.round(e.clientX || 0), Math.round(e.clientY || 0)]);
              if (window.__ptr.length > 40) window.__ptr.shift();
            }, true);""")
        # The Vibration API's calls (spec 3.2.3 Haptics), where the engine
        # has one (Chromium as Android; WebKit as iOS has none).
        ctx.add_init_script("""window.__vib = [];
            if (typeof navigator.vibrate === "function")
              navigator.vibrate = (p) => { window.__vib.push(p); return true; };""")
        ctx.route("**/config.json", lambda route: route.fulfill(status=200, content_type="application/json", body=CONFIG))
        pg = ctx.new_page()
        errors = []
        pg.on("console", lambda m: lines.append(f"[{label}] {time.time() - t0:7.2f} s  {m.type}: {m.text[:400]}"))
        pg.on("pageerror", lambda e: (lines.append(f"[{label}] PAGEERROR {e}"), errors.append(str(e)[:300])))
        url = (root + f"?route=hills&bots={bots}&touch=on&gpu=webgl2&quality=low&name={name.replace(' ', '%20')}"
               + "&safe-insets=" + ",".join(str(v) for v in insets))

        def steer():
            return json.loads(pg.evaluate("window.ocw.steer()") or "{}")

        def menu_now():
            return json.loads(pg.evaluate("window.ocw.menu()") or "{}")

        def menu():
            """The menu once its page is laid out (every row and every
            value row's two arrows have their boxes)."""
            m = menu_now()
            for _ in range(30):
                items = m.get("items") or []
                values = sum(1 for t in items if ":  < " in t and t.rstrip().endswith(">"))
                if not m.get("open") or (len(m.get("rows") or []) == len(items) and all(m.get("rows") or [])
                                         and len(m.get("arrows") or []) >= 2 * values):
                    break
                pg.wait_for_timeout(100)
                m = menu_now()
            return m

        def hud():
            return json.loads(pg.evaluate("window.ocw.hudLayout()") or "{}")

        def screen():
            return json.loads(pg.evaluate("window.ocwScreen.state()") or "{}")

        def watts():
            return float(steer().get("key_power_w") or 0)

        def line():
            v = steer().get("line_m")
            return float(v) if v is not None else float("nan")

        # Chromium: real touches through the DevTools protocol (taps, holds,
        # drags, several fingers). WebKit: Playwright's touchscreen taps;
        # holds and drags as touch pointers on the canvas.
        cdp = ctx.new_cdp_session(pg) if engine == "chromium" else None
        fingers = {}

        def pointer(kind_, x, y, pid=41):
            if not cdp:
                pg.evaluate(POINTER_JS, [kind_, x, y, pid])
                return
            if kind_ == "pointerup":
                fingers.pop(pid, None)
            else:
                fingers[pid] = (x, y)
            cdp.send("Input.dispatchTouchEvent", {
                "type": {"pointerdown": "touchStart", "pointermove": "touchMove", "pointerup": "touchEnd"}[kind_],
                "touchPoints": [{"x": fx, "y": fy, "id": i} for i, (fx, fy) in sorted(fingers.items())]})

        def tap(x, y, wait=350):
            if cdp:
                pointer("pointerdown", x, y)
                pg.wait_for_timeout(60)
                pointer("pointerup", x, y)
            else:
                pg.touchscreen.tap(x, y)
            pg.wait_for_timeout(wait)

        def hold(x, y, seconds):
            """A finger held at (x, y); returns the state while it is held."""
            pointer("pointerdown", x, y)
            for _ in range(int(seconds / 0.1)):
                pg.wait_for_timeout(100)
                pointer("pointermove", x, y)
            st = steer()
            pointer("pointerup", x, y)
            pg.wait_for_timeout(300)
            return st

        def shot(what):
            path = f"{base}-{engine}-{case}-{what}.png"
            pg.screenshot(path=path)
            shots.append(path)
            return path

        def wait_ride():
            try:
                pg.wait_for_function("() => window.ocwGpu && document.getElementById('ocw-status').hidden"
                                     " && window.ocwFrames > 20 && window.ocw && window.ocw.steer"
                                     " && JSON.parse(window.ocw.steer() || '{}').riding", timeout=180000)
            except Exception as e:  # noqa: BLE001
                lines.append(f"[{label}] wait: {e}")
            pg.wait_for_timeout(2500)

        def clear_of_navi(x, y):
            """(x, y), moved off the navi if it is there: a tap on the navi
            shows its next screen and never steers (spec 3.2), and it is
            taller on some of its screens and with the controls hidden."""
            r = json.loads(pg.evaluate("window.ocw.hudMap()") or "{}").get("rect")
            if r and r[0] - 8 <= x <= r[0] + r[2] + 8 and r[1] - 8 <= y <= r[1] + r[3] + 8:
                if r[1] - 16 > quarter_zones(size, insets)[0] + 8:
                    return x, r[1] - 16
                return max(r[0] - 24, w / 2 + max(w * 0.06, 24) + 8), y
            return x, y

        def centre(r):
            return ((r[0] + r[2]) / 2, (r[1] + r[3]) / 2)

        def inside_safe(b):
            return (b[0] >= il - 0.5 and b[1] >= it - 0.5 and b[0] + b[2] <= w - ir + 0.5
                    and b[1] + b[3] <= h - ib + 0.5)

        def overlap(x, y):
            return (x[0] < y[0] + y[2] - 0.5 and y[0] < x[0] + x[2] - 0.5
                    and x[1] < y[1] + y[3] - 0.5 and y[1] < x[1] + x[3] - 0.5)

        def dom_box(sel):
            return pg.evaluate(f"""(() => {{ const e = document.querySelector('{sel}');
              if (!e || e.hidden || getComputedStyle(e).display === 'none') return null;
              const r = e.getBoundingClientRect(); return [r.left, r.top, r.width, r.height]; }})()""")

        def press(x, y, wait=500):
            """A finger down for a moment (the menu's rows take a press and
            a release in different frames, as every real finger gives)."""
            pointer("pointerdown", x, y)
            pg.wait_for_timeout(90)
            pointer("pointerup", x, y)
            pg.wait_for_timeout(wait)

        def show_item(prefix):
            """Turns the pages of a list paged in touch mode (spec 3.2.2)
            until the item whose label starts with `prefix` is shown."""
            m = menu()
            items = m.get("items") or []
            i = next((i for i, t in enumerate(items) if t.strip().startswith(prefix)), None)
            for _ in range(8):
                if i is not None:
                    break
                nxt = next((k for k, t in enumerate(items) if t.strip().startswith("Next (")), None)
                rows = m.get("rows") or []
                if nxt is None or nxt >= len(rows) or not rows[nxt]:
                    break
                r = rows[nxt]
                press(r[0] + r[2] / 2, r[1] + r[3] / 2)
                m = menu()
                items = m.get("items") or []
                i = next((i for i, t in enumerate(items) if t.strip().startswith(prefix)), None)
            return i, m

        def tap_item(prefix, what="row"):
            """Taps the menu item whose label starts with `prefix` (on the
            page of a paged list that shows it)."""
            i, m = show_item(prefix)
            rows = m.get("rows") or []
            if i is None or i >= len(rows) or not rows[i]:
                return None, m
            r = rows[i]
            press(r[0] + r[2] / 2, r[1] + r[3] / 2)
            return r, menu()

        pg.goto(url)
        wait_ride()
        # The Devices panel starts folded into its button (spec 3.2 *Calm
        # first screen*); should it be open, its buttons would take taps.
        pg.evaluate("(() => { const p = document.getElementById('ocw-devices');"
                    " if (p && !p.hidden) document.getElementById('ocw-devices-hide').click(); })()")
        pg.evaluate(f"window.ocw.console({json.dumps(scene)})")
        pg.wait_for_timeout(1200)
        st, lay, sc = steer(), hud(), screen()
        summary[label] = {"steer": st, "hud": {k: lay.get(k) for k in ("ui_scale", "top_panel", "buttons", "chevrons")}}

        # ---- the layout --------------------------------------------------
        btn = lay.get("buttons") or []
        check(f"{label}: the menu and hide buttons show, 44 px or more, inside the safe area",
              st.get("buttons") and len(btn) == 2 and all(b[2] >= 44 and b[3] >= 44 and inside_safe(b) for b in btn),
              {"buttons": btn, "insets": insets})
        boxes = {"top panel": lay.get("top_panel"), "top-right column": lay.get("top_right"),
                 "profile": lay.get("profile"), "first-ride tip": lay.get("touch_tip"),
                 "screen tip": sc.get("tip_rect"), "Devices button": dom_box("#ocw-devices-show")}
        for i, c in enumerate(lay.get("chevrons") or []):
            boxes[f"chevron {i}"] = c
        boxes = {k: v for k, v in boxes.items() if v}
        on_buttons = [(k, n) for k, v in boxes.items() for n, b in zip(("menu", "hide"), btn) if overlap(v, b)]
        check(f"{label}: the two buttons cover no HUD box, chevron, tip or page button", len(btn) == 2 and not on_buttons,
              {"overlaps": on_buttons, "boxes": boxes, "buttons": btn})
        centre_road = [w * 0.35, h * 0.4, w * 0.3, h * 0.35]
        check(f"{label}: … and leave the road in the middle free", not any(overlap(b, centre_road) for b in btn), btn)
        texts = pg.evaluate("Array.from(document.querySelectorAll('button')).filter((b) => !b.hidden"
                            " && getComputedStyle(b).display !== 'none').map((b) => b.textContent.trim())")
        check(f"{label}: no stop / − / + button (the app's or the page's)",
              not st.get("power_buttons") and not any(t in ("stop", "+", "−", "-") for t in texts), texts)
        want = quarter_zones(size, insets)
        zones = st.get("power_zones") or [0, 0]
        check(f"{label}: faster is the top quarter of the safe area, slower the bottom quarter",
              st.get("power") and abs(zones[0] - want[0]) < 1 and abs(zones[1] - want[1]) < 1,
              {"zones": zones, "want": want})
        check(f"{label}: the hints are drawn (chevrons, zone marks)", st.get("shown") and st.get("hints_drawn")
              and len(lay.get("chevrons") or []) == 2, st)
        shot("controls-shown")

        # ---- left-handed (controls.touch_hand left, spec 3.2.3 Handedness)
        pg.evaluate("window.ocw.console('set controls.touch_hand left')")
        pg.wait_for_timeout(700)
        st_l, lay_l = steer(), hud()
        btn_l = lay_l.get("buttons") or []
        check(f"{label}: left-handed: the two buttons sit mirrored at the top right, ☰ in the corner",
              st_l.get("hand") == "left" and len(btn_l) == 2 and all(inside_safe(b) and b[0] > w / 2 for b in btn_l)
              and btn_l[0][0] > btn_l[1][0], {"buttons": btn_l, "hand": st_l.get("hand")})
        boxes_l = {k: v for k, v in {"top panel": lay_l.get("top_panel"), "top-right column": lay_l.get("top_right"),
                                     "first-ride tip": lay_l.get("touch_tip"), "Devices button": dom_box("#ocw-devices-show"),
                                     **{f"chevron {i}": c for i, c in enumerate(lay_l.get("chevrons") or [])}}.items() if v}
        on_l = [(k, n) for k, v in boxes_l.items() for n, b in zip(("menu", "hide"), btn_l) if overlap(v, b)]
        check(f"{label}: … covering no HUD box, chevron, tip or page button", len(btn_l) == 2 and not on_l,
              {"overlaps": on_l, "boxes": boxes_l, "buttons": btn_l})
        shot("left-handed")
        l_before = line()
        tap(*clear_of_navi(w * 0.78, h * 0.55))
        check(f"{label}: … and the right half still steers right", line() - l_before > 0.3, f"{l_before:.3f} → {line():.3f}")
        tap(w * 0.22, h * 0.55)
        pg.evaluate("window.ocw.console('set controls.touch_hand right')")
        pg.wait_for_timeout(700)
        check(f"{label}: right-handed again: the buttons back at the top left",
              (steer().get("hand") == "right") and (hud().get("buttons") or [[w]])[0][0] < w / 2, hud().get("buttons"))

        # Clear of the two buttons, the Devices button and the tips.
        top = (w * 0.62, it + (want[0] - it) * 0.72)
        bottom = (w * 0.3, want[1] + (h - ib - want[1]) * 0.45)
        mid_right = (w * 0.78, h * 0.55)
        mid_left = (w * 0.22, h * 0.55)

        # ---- faster / slower ---------------------------------------------
        l0, p0 = line(), watts()
        tap(*top, wait=250)
        st1 = steer()
        shot("faster")
        p1, l1 = watts(), line()
        seen = pg.evaluate("([x, y]) => [window.__ptr.slice(-4), (document.elementFromPoint(x, y) || {}).id || '?']",
                           [top[0], top[1]])
        check(f"{label}: a tap at the top is one step faster (+25 W) and does not steer",
              abs(p1 - p0 - 25) < 0.6 and abs(l1 - l0) < 1e-3,
              f"{p0} → {p1} W, line {l0:.3f} → {l1:.3f}; the page saw {seen}")
        flash = st1.get("power_flash") or ""
        check(f"{label}: … with its feedback at the top edge (▲ … W)", flash.startswith("▲") and flash.endswith(" W"), flash)
        pg.wait_for_timeout(1200)
        check(f"{label}: … which fades", not steer().get("power_flash"), steer().get("power_flash"))
        tap(*bottom, wait=250)
        st2 = steer()
        shot("slower")
        p2 = watts()
        check(f"{label}: a tap at the bottom is one step slower (−10 W) and does not steer",
              abs(p1 - p2 - 10) < 0.6 and abs(line() - l0) < 1e-3, f"{p1} → {p2} W")
        flash = st2.get("power_flash") or ""
        check(f"{label}: … with its feedback at the bottom edge (▼ … W)", flash.startswith("▼") and flash.endswith(" W"), flash)
        # Held: the ramp (250 W/s up, down to 0 without the brake).
        held = hold(top[0], top[1], 1.2)
        p3 = watts()
        check(f"{label}: holding the top repeats: the power ramps up", p3 - p2 > 120 and held.get("power_held") == "faster",
              f"{p2} → {p3} W, held {held.get('power_held')}")
        held = hold(bottom[0], bottom[1], 0.7)
        p4 = watts()
        check(f"{label}: holding the bottom repeats: the power ramps down", p3 - p4 > 60 and held.get("power_held") == "slower",
              f"{p3} → {p4} W, held {held.get('power_held')}")
        hold(bottom[0], bottom[1], 2.2)
        st5 = steer()
        check(f"{label}: … to 0, and a hold never brakes", watts() == 0.0 and not st5.get("braking"), st5)
        # The half between: steering, no power.
        tap(*clear_of_navi(*mid_right))
        l2 = line()
        if l2 - l0 > 0.53:
            # A loaded test machine can stretch a tap past 250 ms (a short
            # hold of the same side): back to the line, once more.
            lines.append(f"[{label}] the tap on the right was no tap (a slow frame: {l0:.3f} → {l2:.3f}): again")
            tap(*mid_left)
            l0 = line()
            tap(*clear_of_navi(*mid_right))
            l2 = line()
        check(f"{label}: a tap in the half between steers (+0.5 m) and changes no power",
              abs(l2 - l0 - 0.5) < 0.03 and watts() == 0.0, f"line {l0:.3f} → {l2:.3f}, {watts()} W")
        tap(*mid_left)
        check(f"{label}: … and back on the left", abs(line() - l0) < 0.03, f"{line():.3f}")

        # ---- haptics (spec 3.2.3 Haptics, TS6) ----------------------------
        can_vibrate = pg.evaluate("typeof navigator.vibrate === 'function'")
        v0, h0 = pg.evaluate("window.__vib.length"), steer().get("haptic_pulses") or 0
        tap(*clear_of_navi(*mid_right))
        v1, st_h = pg.evaluate("window.__vib.slice()"), steer()
        check(f"{label}: a steering tap is a 10 ms pulse", (st_h.get("haptic_pulses") or 0) > h0
              and st_h.get("haptic_last_ms") == 10, {k: st_h.get(k) for k in ("haptics", "haptic_pulses", "haptic_last_ms")})
        if can_vibrate:
            check(f"{label}: … played by navigator.vibrate(10)", len(v1) > v0 and v1[-1] == 10, v1[-4:])
        else:
            check(f"{label}: … no Vibration API here (iOS): nothing played, nothing thrown", not errors, errors[-2:])
        pg.evaluate("window.ocw.console('set controls.haptics off')")
        pg.wait_for_timeout(500)
        v2, h2 = pg.evaluate("window.__vib.length"), steer().get("haptic_pulses") or 0
        tap(*mid_left)
        check(f"{label}: controls.haptics off: no pulse", steer().get("haptics") is False
              and (steer().get("haptic_pulses") or 0) == h2 and pg.evaluate("window.__vib.length") == v2,
              {"pulses": [h2, steer().get("haptic_pulses")], "vibrate": pg.evaluate("window.__vib.length") - v2})
        pg.evaluate("window.ocw.console('set controls.haptics on')")
        pg.wait_for_timeout(300)
        summary[label]["haptics"] = {"vibrate_api": can_vibrate, "calls": pg.evaluate("window.__vib.slice()")}
        if full:
            # The soft lock at 0 W (spec 3.2 *Soft lock at 0 W*): with no
            # extra power, slower takes the virtual trainer's power down
            # without braking; held, it stops at 0 W; pressed again while
            # moving it brakes; the top adds again.
            total = lambda: float(steer().get("power_w") or 0)  # noqa: E731
            pg.evaluate("window.ocw.console('sim.power 200')")
            pg.wait_for_timeout(4000)
            r5 = total()
            tap(*bottom)
            st6 = steer()
            r6 = total()
            check(f"{label}: slower with no extra power left lowers the virtual power, no brake",
                  not st6.get("braking") and watts() == 0.0 and r6 < r5 and "stop" not in (st6.get("power_flash") or ""),
                  f"{r5} → {r6} W, {st6}")
            shot("slower-virtual")
            hold(bottom[0], bottom[1], 1.6)
            st_lock = steer()
            check(f"{label}: … held, it stops at 0 W and does not brake",
                  total() == 0.0 and watts() == 0.0 and not st_lock.get("braking"), st_lock)
            st_brake = hold(bottom[0], bottom[1], 0.6)
            check(f"{label}: … pressed again while moving it brakes, at 0 W",
                  st_brake.get("braking") and float(st_brake.get("power_w") or 0) == 0.0, st_brake)
            tap(*top)
            st7 = steer()
            check(f"{label}: the top adds again", not st7.get("braking") and total() > 0, st7)
            # Virtual power again for the steps below (never down to the
            # brake or the reverse).
            pg.evaluate("window.ocw.console('sim.power 200')")
            tap(*bottom)
            tap(*bottom)
            tap(*bottom)
            pg.wait_for_timeout(600)

            # ---- no accidental steps ---------------------------------------
            pa, la = watts(), line()
            x, y = top
            pointer("pointerdown", x, y)
            for k in range(1, 9):
                pg.wait_for_timeout(40)
                pointer("pointermove", x - 12 * k, y)
            pointer("pointerup", x - 96, y)
            pg.wait_for_timeout(300)
            check(f"{label}: a drag across the top is no step", watts() == pa, f"{pa} → {watts()} W")
            # Two fingers (a pinch): one at the top, one at the bottom.
            cam0 = steer().get("camera_distance")
            pointer("pointerdown", top[0], top[1], 41)
            pg.wait_for_timeout(60)
            pointer("pointerdown", bottom[0], bottom[1], 42)
            for k in range(1, 9):
                pg.wait_for_timeout(40)
                pointer("pointermove", top[0], top[1] + 6 * k, 41)
                pointer("pointermove", bottom[0], bottom[1] - 6 * k, 42)
            pg.wait_for_timeout(400)
            # … zooms the chase camera (the user, 2026-12-01: "touch
            # gestures: implement pinch and zoom"): together = farther.
            cam1 = steer().get("camera_distance")
            check(f"{label}: the pinch zooms the chase camera (fingers together: farther)",
                  cam0 is not None and cam1 is not None and cam1 > cam0 + 0.1, f"{cam0} → {cam1} m")
            pointer("pointerup", top[0], top[1] + 48, 41)
            pointer("pointerup", bottom[0], bottom[1] - 48, 42)
            pg.wait_for_timeout(300)
            page = pg.evaluate("[window.visualViewport ? visualViewport.scale : 1, scrollX, scrollY]")
            check(f"{label}: two fingers (a pinch) are no step, no steer, and the page does not move",
                  watts() == pa and abs(line() - la) < 1e-3 and page == [1, 0, 0],
                  f"{pa} → {watts()} W, line {la:.3f} → {line():.3f}, page {page}")
            tap(w * 0.5, it * 0.5)
            tap(w * 0.5, h - ib * 0.4)
            check(f"{label}: taps behind the notch and on the home indicator do nothing",
                  watts() == pa and abs(line() - la) < 1e-3, f"{watts()} W")

        # ---- the hide button ---------------------------------------------
        st = steer()
        hide_at = centre(st["hide_button"])
        tap(*hide_at, wait=700)
        st, sc = steer(), screen()
        check(f"{label}: the hide button hides the controls: nothing but the two buttons is drawn",
              st.get("controls_hidden") and not st.get("hints_drawn") and st.get("buttons")
              and not (hud().get("chevrons") or []) and sc.get("controls_hidden"),
              {k: st.get(k) for k in ("controls_hidden", "hints_drawn", "buttons", "shown")})
        check(f"{label}: … with the note the first time", st.get("toast") == "Controls hidden – they still work", st.get("toast"))
        # The page's Devices button is one of the row's now: it stays, like
        # the console button (spec 3.2.3 *The Devices button in the row*).
        dev, con = dom_box("#ocw-devices-show"), st.get("console_button")
        check(f"{label}: … the page's Devices button stays in the row, no screen tip",
              dev and con and abs(dev[1] - con[1]) < 0.6 and pg.evaluate(
                  "getComputedStyle(document.getElementById('ocw-devices-show')).opacity") == "1"
              and not sc.get("tip"), {"devices": dev, "console": con, "tip": sc.get("tip")})
        check(f"{label}: … and the zones are still on", st.get("power") and st.get("active"), st)
        shot("controls-hidden-note")
        pg.wait_for_timeout(4300)
        check(f"{label}: the note goes after a few seconds", not steer().get("toast"), steer().get("toast"))
        shot("controls-hidden")
        pb, lb = watts(), line()
        tap(*top, wait=250)
        stf = steer()
        shot("controls-hidden-faster")
        check(f"{label}: hidden controls still work: the top is faster (with its feedback)",
              abs(watts() - pb - 25) < 0.6 and (stf.get("power_flash") or "").startswith("▲"),
              f"{pb} → {watts()} W, {stf.get('power_flash')}")
        tap(*bottom)
        if abs(watts() - pb - 25) < 0.6:
            # A loaded test machine can stretch a tap past 250 ms (no step:
            # that is a hold's start): once more.
            lines.append(f"[{label}] the tap at the bottom was no tap (a slow frame): again")
            tap(*bottom)
        check(f"{label}: … the bottom slower", abs(watts() - pb - 15) < 0.6, f"{watts()} W")
        tap(*clear_of_navi(*mid_right))
        # (A tap is +0.5 m; stretched past 250 ms by a slow frame it is a
        # short hold of the same side.)
        check(f"{label}: … the right side steers", 0.1 < line() - lb < 0.6, f"{lb:.3f} → {line():.3f}")
        tap(*mid_left)
        if full:
            # Remembered: a reload starts hidden.
            pg.reload()
            wait_ride()
            st = steer()
            check(f"{label}: the hidden state is remembered over a reload", st.get("controls_hidden")
                  and not st.get("hints_drawn") and st.get("buttons") and not st.get("toast"), st)
            hide_at = centre(st["hide_button"])
        tap(*hide_at, wait=700)
        st = steer()
        check(f"{label}: a second tap shows the controls again", not st.get("controls_hidden") and st.get("hints_drawn"), st)
        if full:
            tap(*hide_at, wait=700)
            check(f"{label}: hidden again: no second note", steer().get("controls_hidden") and not steer().get("toast"),
                  steer().get("toast"))
            tap(*hide_at, wait=700)

        # ---- the menu by touch -------------------------------------------
        st = steer()
        menu_at = centre(st["menu_button"])
        pm = watts()
        tap(*menu_at, wait=900)
        m = menu()
        check(f"{label}: a tap on the menu button opens the menu", m.get("open") and any(
            t.strip().startswith(("Settings", "Next (")) for t in m.get("items") or []), m.get("items"))
        top_title, top_items = m.get("title"), m.get("items")
        shot("menu")
        # Touch mode (spec 3.2.2): on by itself on a touch device; off, the
        # rows follow the window's height again (the before / after pair).
        st_t = steer()
        check(f"{label}: touch mode is on by itself on a touch device", st_t.get("menu_touch") is True,
              {k: st_t.get(k) for k in ("menu_touch", "menu_room")})
        summary[label]["menu_room"] = st_t.get("menu_room")
        pg.evaluate("window.ocw.console('set controls.touch off')")
        pg.wait_for_timeout(700)
        m_off = menu()
        low_off = min((r[3] for r in (m_off.get("rows") or []) if r), default=0)
        summary[label]["menu_row_px_touch_off"] = round(low_off, 1)
        shot("menu-touch-off")
        pg.evaluate("window.ocw.console('set controls.touch auto')")
        pg.wait_for_timeout(700)
        m = menu()
        rows = [r for r in (m.get("rows") or []) if r]
        # The menu is sized by the window's height (spec 3.2): its rows
        # are about 7 % of it, and a narrow screen gets the whole layout
        # scaled to its width – 24 px on a phone in portrait, 29 px turned
        # before touch mode. In touch mode (spec 3.2.2; a touch device)
        # every row is at least a finger's 48 px high, lists paged earlier
        # where the window is short.
        low = min((r[3] for r in rows), default=0)
        summary[label]["menu_row_px"] = round(low, 1)
        check(f"{label}: every row is a finger-sized touch target on the screen ({low:.0f} px high)",
              len(rows) == len(m.get("items") or []) and low >= 47.5 and all(
                  r[0] >= -0.5 and r[1] >= -0.5 and r[0] + r[2] <= w + 0.5 and r[1] + r[3] <= h + 0.5
                  for r in rows), [[round(v) for v in r] for r in rows])
        # A tap in the top zone beside the menu's rows.
        free = next((c for c in ((w * 0.62, top[1]), (w * 0.93, it + 24), (w * 0.5, it + 20), (w * 0.93, want[0] - 6))
                     if not any(r[0] - 4 <= c[0] <= r[0] + r[2] + 4 and r[1] - 4 <= c[1] <= r[1] + r[3] + 4 for r in rows)),
                    (w * 0.93, it + 24))
        tap(*free)
        check(f"{label}: under the menu the zones are off", watts() == pm and menu().get("open")
              and menu().get("title") == top_title, f"{pm} → {watts()} W at {free}")
        r, m = tap_item("Settings")
        check(f"{label}: a tap on Settings opens it", r and m.get("open") and m.get("title") != top_title
              and "Settings" in (m.get("title") or ""), {"title": m.get("title"), "items": m.get("items")})
        shot("menu-settings")
        r, m = tap_item("Controls")
        check(f"{label}: … on into Controls", r and "Controls" in (m.get("title") or ""),
              {"title": m.get("title"), "items": m.get("items")})
        # (A phone turned has room for five finger-high items: Controls'
        # six rows are paged, spec 3.2.2.)
        shot("menu-controls")
        r, m = tap_item("Touch and unicorn")
        check(f"{label}: … and Touch and unicorn mode", r and "Touch" in (m.get("title") or ""),
              {"title": m.get("title"), "items": m.get("items")})
        i, m = show_item("Touch controls")
        items = m.get("items") or []
        arrows = {(x[0], x[1]): x[2:] for x in m.get("arrows") or []}
        check(f"{label}: the Touch controls row has its ‹ › arrows", i is not None and (i, 1) in arrows and (i, -1) in arrows,
              {"items": items, "arrows": m.get("arrows")})
        if i is not None and (i, 1) in arrows:
            x = arrows[(i, 1)]
            press(x[0] + x[2] / 2, x[1] + x[3] / 2, wait=600)
            m2 = menu()
            check(f"{label}: a tap on › changes the value: the controls are hidden",
                  steer().get("controls_hidden") and "hidden" in (m2.get("items") or [""] * (i + 1))[i],
                  (m2.get("items") or [])[i:i + 1])
            shot("menu-touch-controls")
            x = {(y[0], y[1]): y[2:] for y in m2.get("arrows") or []}.get((i, -1)) or arrows[(i, -1)]
            press(x[0] + x[2] / 2, x[1] + x[3] / 2, wait=600)
            check(f"{label}: … and ‹ shows them again", not steer().get("controls_hidden"), steer().get("controls_hidden"))
        # Back, page by page, to the top.
        trail = []
        for _ in range(4):
            m = menu()
            if m.get("title") == top_title or not m.get("open"):
                break
            pg.wait_for_timeout(300)
            r, m = tap_item("Back")
            trail.append(m.get("title"))
            if not r:
                break
        m = menu()
        check(f"{label}: Back goes up page by page to the top of the menu", m.get("open") and m.get("title") == top_title
              and (m.get("items") == top_items or any(t.startswith(("Next (", "Previous (")) for t in m.get("items") or [])) and len(trail) == 3, trail)
        if full:
            # A text field: the page's text bar (the on-screen keyboard).
            r, m = tap_item("Ride")
            r2, m = tap_item("Join")
            entered = bool(r and r2)
            if entered:
                items = m.get("items") or []
                link = next((t.strip().split(":")[0] for t in items if t.strip().lower().startswith(("link", "join link", "address"))), None)
                r3, m = tap_item(link) if link else (None, m)
            if not entered or not r3 or not steer().get("typing"):
                # The same field through its command (the page is the same).
                pg.evaluate("window.ocw.console('join.edit link')")
            pg.wait_for_timeout(900)
            sc = screen()
            check(f"{label}: typing into a text field shows the page's text bar", steer().get("typing") and sc.get("type_bar"),
                  {"typing": steer().get("typing"), "bar": sc.get("type_bar"), "by menu": entered, "items": m.get("items")})
            bar = dom_box("#ocw-type-input")
            check(f"{label}: … a field of 44 px inside the safe area", bar and bar[3] >= 44 and inside_safe(bar), bar)
            if bar:
                tap(bar[0] + bar[2] / 2, bar[1] + bar[3] / 2)
                focused = pg.evaluate("document.activeElement && document.activeElement.id")
                pg.keyboard.type("ocw.example/r1x", delay=30)
                pg.wait_for_timeout(500)
                m = menu()
                check(f"{label}: … a tap focuses it (the keyboard's field) and the typed text reaches the menu's field",
                      focused == "ocw-type-input" and any("ocw.example/r1x" in t for t in m.get("items") or []),
                      {"focused": focused, "items": m.get("items"), "typed": screen().get("typed")})
                shot("menu-text-field")
                pg.keyboard.press("Backspace")
                pg.keyboard.press("Backspace")
                pg.wait_for_timeout(400)
                m = menu()
                check(f"{label}: … Backspace deletes", any("ocw.example/r" in t and "r1x" not in t for t in m.get("items") or []),
                      m.get("items"))
                check(f"{label}: … and the zones' page check sees the text field", screen().get("overlay") == "text",
                      screen().get("overlay"))
                done = dom_box("#ocw-type-done")
                tap(done[0] + done[2] / 2, done[1] + done[3] / 2, wait=900)
                check(f"{label}: Done ends the typing and the bar goes", not steer().get("typing") and not screen().get("type_bar"),
                      {"typing": steer().get("typing"), "bar": screen().get("type_bar")})
            pg.evaluate("window.ocw.console('menu close')")
            pg.wait_for_timeout(500)
            tap(*menu_at, wait=900)
        # World -> Traffic and Settings -> Devices -> Heart rate by touch
        # (spec 3.4.2; one Devices menu, 2026-12-11), and back to the top.
        for path, want, name in ((["World", "Traffic"], "Traffic", "menu-world-traffic"),
                                 (["Settings", "Devices", "Heart rate"], "Heart rate",
                                  "menu-devices-hr")):
            went = []
            # The top page may show its last page (a phone turned pages it):
            # back to its first.
            for _ in range(4):
                if not any(t.strip().startswith("Previous (") for t in menu().get("items") or []):
                    break
                pg.wait_for_timeout(300)
                tap_item("Previous (")
            for p in path:
                pg.wait_for_timeout(400)
                r, m = tap_item(p)
                if not r:
                    break
                went.append(p)
            m = menu()
            check(f"{label}: {' -> '.join(path)} by touch", went == path and m.get("title") == want,
                  {"went": went, "title": m.get("title"), "items": m.get("items")})
            shot(name)
            for _ in went:
                pg.wait_for_timeout(300)
                if not tap_item("Back")[0]:
                    break
        st = steer()
        check(f"{label}: the menu button stays over the open menu, at its place", st.get("buttons") and menu().get("open")
              and max(abs(a - b) for a, b in zip(centre(st["menu_button"]), menu_at)) < 1.5,
              {"buttons": st.get("buttons"), "now": st.get("menu_button"), "before": menu_at})
        tap(*centre(st["menu_button"]), wait=900)
        st = steer()
        check(f"{label}: a tap on the menu button closes the menu", not menu().get("open") and st.get("active"),
              {"open": menu().get("open"), "taps": st.get("menu_taps"), "active": st.get("active"), "buttons": st.get("buttons"),
               "shown": st.get("shown"), "button": st.get("menu_button"), "page": pg.evaluate("window.__ptr.slice(-3)")})
        check(f"{label}: nothing in the menu changed the power or stopped the ride", watts() == pm and not steer().get("braking"),
              f"{pm} → {watts()} W")

        if full:
            # ---- the page log's panel --------------------------------------
            pg.evaluate("window.ocwLog && window.ocwLog.show()")
            pg.wait_for_timeout(600)
            st, sc = steer(), screen()
            check(f"{label}: with the page log open the zones are off (steering stays)",
                  sc.get("overlay") == "log" and not st.get("power") and st.get("active"),
                  {"overlay": sc.get("overlay"), "power": st.get("power")})
            pg.evaluate("window.ocwLog.hide()")
            pg.wait_for_timeout(600)
            check(f"{label}: … and on again when it closes", steer().get("power") and screen().get("overlay") == "",
                  steer().get("power"))
            pl = watts()
            tap(*top)
            check(f"{label}: … the top is faster again", abs(watts() - pl - 25) < 0.6, f"{pl} → {watts()} W")
            # A last look at the ride for the video: steer, faster, slower.
            hold(mid_right[0], mid_right[1], 0.8)
            hold(top[0], top[1], 0.9)
            hold(mid_left[0], mid_left[1], 0.8)
            hold(bottom[0], bottom[1], 0.6)
            pg.wait_for_timeout(1200)
        shot("end")
        check(f"{label}: no page errors", not errors, errors[:5])
        video = pg.video
        ctx.close()
        if video_dir and video:
            try:
                out = f"{base}-{engine}-{case}-session.webm"
                shutil.move(video.path(), out)
                shutil.rmtree(video_dir, ignore_errors=True)
                videos.append(out)
                check(f"{label}: the touch session's video", os.path.getsize(out) > 20000, f"{out} ({os.path.getsize(out)} bytes)")
            except Exception as e:  # noqa: BLE001
                check(f"{label}: the touch session's video", False, repr(e))

    engines = [e.strip() for e in a.engines.split(",") if e.strip()]
    cases = [c.strip() for c in a.cases.split(",") if c.strip()]
    with sync_playwright() as pw:
        for engine in engines:
            try:
                if engine == "webkit":
                    browser = mute_browser(pw.webkit.launch())
                else:
                    web_browser = load("web_browser", "web_browser.py")
                    exe = web_browser.find()
                    args = ["--ignore-gpu-blocklist", "--disable-features=WebGPU,WebGPUService",
                            "--disable-blink-features=WebGPU", "--no-proxy-server", "--password-store=basic"]
                    args += (["--use-angle=swiftshader", "--enable-unsafe-swiftshader"] if a.software
                             else ["--enable-features=Vulkan", "--use-angle=vulkan"])
                    browser = mute_browser(pw.chromium.launch(executable_path=exe, args=[*args, *MUTE_FLAGS]))
                summary[engine] = browser.version
            except Exception as e:  # noqa: BLE001
                summary.setdefault("errors", []).append(f"{engine}: {e!r}")
                check(f"{engine}: the browser starts", False, repr(e))
                continue
            if "phone" in cases:
                try:
                    workshop_tips(browser, engine, a.dir, check)
                except Exception as e:  # noqa: BLE001
                    check(f"{engine} workshop: screen tips checked", False, repr(e))
            for case in cases:
                try:
                    run(engine, case, browser)
                except Exception as e:  # noqa: BLE001
                    summary.setdefault("errors", []).append(f"{engine} {case}: {e!r}")
                    check(f"{engine} {case}: the run finished", False, repr(e))
            browser.close()
        summary["ok"] = bool(checks) and all(c["ok"] for c in checks)
    httpd.shutdown()
    summary["checks"] = checks
    summary["screenshots"] = shots
    summary["videos"] = videos
    with open(base + ".log", "w") as f:
        f.write("\n".join(lines) + "\n\n--- summary ---\n" + json.dumps(summary, indent=2) + "\n")
    with open(base + ".json", "w") as f:
        json.dump(summary, f, indent=2)
    failed = [c for c in checks if not c["ok"]]
    print(f"{len(checks) - len(failed)} of {len(checks)} checks passed; log: {base}.log")
    sys.exit(0 if summary["ok"] else 1)


if __name__ == "__main__":
    main()
