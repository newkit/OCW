"""The UI part of the headless browser test (spec §14 Phase 10, B6: UI
parity), used by scripts/test-web.py after the ride:

- drives the in-game menu with the keyboard (CDP key events → the canvas):
  the top page (no Quit, Captures), Settings → Display (a setting changed
  with →), World → Weather (the weather machine), World → Time →
  Calendar (the month grid, spec §14 Phase 9 S9a), Navi → Riders in this
  ride (the rider list);
- the HUD with weather and wind and the damage widget;
- a fake gamepad (`navigator.getGamepads`, the standard mapping) opens and
  drives the menu: Bevy's gilrs reads the browser's Gamepad API;
- Captures → Screenshot and → Download this ride (FIT): the downloads
  (saved through CDP's download behaviour) are a JPEG with EXIF and a
  FIT file; a short video (MediaRecorder) is a WebM download;
- unicorn mode (spec §14 Phase 13 G5): G flies, + climbs (by the
  `KeyboardEvent.key`), I hides / shows the inspection, B puts a pin, Esc
  opens the menu in flight (World → Unicorn mode), G lands;
- the photo key: P in the ride downloads a JPEG (as Captures → Screenshot),
  nothing with the menu open;
- the changed setting survives a reload (localStorage);
- the console's Tab completion (spec 3.40): the real Tab / Shift+Tab keys
  complete, list and cycle (`window.ocw.consoleState()`), with the shared
  value providers (weather presets, setting keys);
- the GPS line (spec 3.40; test-web.py gives the test route a geographic
  origin, `origin=`): shown in the HUD, `rider.gps`, `hud.gps off / on`;
- touch steering (spec §3.2.3; CDP's touch emulation and
  `Input.dispatchTouchEvent`, read through `window.ocw.steer()`): the
  hints with `controls.touch_steer on` (chevrons, tip), hidden on a
  desktop browser until a touch; a tap on the right half moves the line
  +0.5 m, a 1 s hold on the left about −2 m (the glow); taps in the dead
  band and the top band do not steer; a two-finger gesture across both
  halves does not steer and neither zooms nor scrolls the page; a key
  hides the hints.

Screenshots: BASE-touch-hints.jpg, -touch-hold.jpg, -menu.jpg, -settings.jpg, -weather.jpg, -calendar.jpg, -hud.jpg,
-console.jpg, -gps.jpg, -riders.jpg, -gamepad.jpg, -unicorn-flight.jpg,
-unicorn-inspect.jpg, -unicorn-menu.jpg. Each check is a (name, ok,
detail) row in the summary.
"""

import json
import math
import os
import re
import time


def gps_line_matches(gps, units):
    """The test route is north and east. The settings check changes display.units before this check."""
    suffix = {"metric": "m", "imperial": "ft"}.get(units)
    return (suffix is not None and "° N" in gps and "° E" in gps
            and re.search(r"\s-?\d+ " + suffix + r"$", gps) is not None)


KEYS = {
    "Escape": ("Escape", 27, ""),
    "Enter": ("Enter", 13, "\r"),
    "ArrowUp": ("ArrowUp", 38, ""),
    "ArrowDown": ("ArrowDown", 40, ""),
    "ArrowLeft": ("ArrowLeft", 37, ""),
    "ArrowRight": ("ArrowRight", 39, ""),
    "Tab": ("Tab", 9, ""),
    "Shift": ("ShiftLeft", 16, ""),
    "PageUp": ("PageUp", 33, ""),
    "PageDown": ("PageDown", 34, ""),
    "Delete": ("Delete", 46, ""),
    "u": ("KeyU", 85, "u"),
    # Unicorn mode (spec §14 Phase 13 G5): G, I, B by position (P: the
    # photo key), + by what
    # it types (the US `=` key typing "+": `KeyboardEvent.key`).
    "g": ("KeyG", 71, "g"),
    "a": ("KeyA", 65, "a"),
    "i": ("KeyI", 73, "i"),
    "b": ("KeyB", 66, "b"),
    "p": ("KeyP", 80, "p"),
    "+": ("Equal", 187, "+"),
}

# The standard mapping's buttons.
PAD = {"south": 0, "east": 1, "start": 9, "dpad_up": 12, "dpad_down": 13}

FAKE_PAD = """
(() => {
  const buttons = Array.from({length: 17}, () => ({pressed: false, touched: false, value: 0}));
  const pad = {id: 'OCW test pad (STANDARD GAMEPAD)', index: 0, connected: true,
               mapping: 'standard', timestamp: performance.now(), buttons, axes: [0, 0, 0, 0],
               vibrationActuator: null, hapticActuators: []};
  window.ocwTestPad = {
    set(i, on) { buttons[i].pressed = on; buttons[i].value = on ? 1 : 0; pad.timestamp = performance.now(); },
    axis(i, v) { pad.axes[i] = v; pad.timestamp = performance.now(); },
  };
  navigator.getGamepads = () => [pad, null, null, null];
  return true;
})()
"""


class UiTest:
    def __init__(self, cdp, base, lines, out_dir):
        self.cdp, self.base, self.lines = cdp, base, lines
        self.checks = []
        self.shots = {}
        self.seen = len(cdp.events)
        self.t0 = time.time()
        self.downloads = os.path.abspath(base + "-downloads")
        os.makedirs(self.downloads, exist_ok=True)

    # ------------------------------------------------------------ helpers

    def pump(self, seconds):
        end = time.time() + seconds
        while time.time() < end:
            self.cdp.pump(min(0.1, max(0.0, end - time.time())))
        self.collect()

    def collect(self):
        from_events = self.cdp.events[self.seen:]
        self.seen = len(self.cdp.events)
        for e in from_events:
            if e["method"] == "Runtime.consoleAPICalled":
                text = " ".join(str(a.get("value", a.get("description", "")))
                                for a in e["params"].get("args", []))
                self.lines.append(f"[ui] {time.time() - self.t0:7.2f} s  {text}")
            elif e["method"] == "Runtime.exceptionThrown":
                d = e["params"]["exceptionDetails"]
                text = d.get("exception", {}).get("description") or d.get("text", "")
                self.lines.append(f"[ui] {time.time() - self.t0:7.2f} s  EXCEPTION {text}")

    def check(self, name, ok, detail=None):
        self.checks.append({"check": name, "ok": bool(ok), "detail": detail})
        mark = "ok " if ok else "FAIL"
        self.lines.append(f"[ui] check {mark} {name}: {detail}")

    def key(self, name, times=1, shift=False):
        code, vk, text = KEYS[name]
        mods = 8 if shift else 0
        if shift:
            self.key_event("keyDown", "Shift")
        for _ in range(times):
            down = {"type": "keyDown", "key": name, "code": code, "modifiers": mods,
                    "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk}
            if text:
                down["text"] = text
            self.cdp.call("Input.dispatchKeyEvent", down)
            self.pump(0.12)
            self.cdp.call("Input.dispatchKeyEvent", {
                "type": "keyUp", "key": name, "code": code, "modifiers": mods,
                "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk})
            self.pump(0.12)
        if shift:
            self.key_event("keyUp", "Shift")

    def key_event(self, kind, name):
        code, vk, _ = KEYS[name]
        self.cdp.call("Input.dispatchKeyEvent", {
            "type": kind, "key": name, "code": code, "modifiers": 8 if kind == "keyDown" else 0,
            "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk})
        self.pump(0.08)

    def console_state(self):
        raw = self.cdp.eval("window.ocw && window.ocw.consoleState ? window.ocw.consoleState() : ''")
        try:
            return json.loads(raw) if raw else {}
        except ValueError:
            return {}

    def wait_console(self, pred, timeout=3.0):
        end = time.time() + timeout
        st = self.console_state()
        while time.time() < end and not pred(st):
            self.pump(0.1)
            st = self.console_state()
        return st

    def tab_completion(self):
        """The console's Tab completion with the real keys (spec 3.40)."""
        self.console("console input hud.")
        st = self.wait_console(lambda s: s.get("open") and s.get("input") == "hud.")
        self.check("console: `console input` opens it with the line", st.get("input") == "hud.", st.get("input"))
        self.key("Tab")
        st = self.wait_console(lambda s: s.get("candidates"))
        cands = st.get("candidates") or []
        self.check("console: Tab lists the candidates under the line",
                   "hud.gps" in cands and "hud.profile" in cands and all(c.startswith("hud.") for c in cands)
                   and st.get("input") == "hud.", (st.get("input"), cands))
        self.shot("console")
        self.key("Tab")
        st = self.wait_console(lambda s: s.get("selected") is not None)
        self.check("console: Tab again inserts the first candidate",
                   st.get("selected") == 0 and cands and st.get("input") == cands[0] + " ",
                   (st.get("input"), st.get("selected")))
        self.key("Tab", shift=True)
        st = self.wait_console(lambda s: s.get("selected") not in (None, 0))
        self.check("console: Shift+Tab goes back (wraps to the last)",
                   cands and st.get("selected") == len(cands) - 1 and st.get("input") == cands[-1] + " ",
                   (st.get("input"), st.get("selected")))
        active = self.cdp.eval("document.activeElement && document.activeElement.id")
        self.check("console: Tab stays in the app (the canvas keeps the focus)", active == "ocw-canvas", active)
        for line, want in (("weather thun", "weather thunderstorm "),
                           ("set display.gp", "set display.gps "),
                           ("time golden", "time golden-hour ")):
            self.console(f'console input "{line}"')
            self.wait_console(lambda s, line=line: s.get("input") == line)
            self.key("Tab")
            st = self.wait_console(lambda s, want=want: s.get("input") == want)
            self.check(f"console: Tab completes {line!r}", st.get("input") == want, st.get("input"))
        self.key("Escape")
        st = self.wait_console(lambda s: not s.get("open"))
        self.check("console: Esc closes it", not st.get("open"), st.get("open"))

    def damage_part(self):
        """The damage widget (spec 14 Phase 12F; the user, 2026-11-19): with
        ride.damage on the HUD always shows the rider's health and the
        bike's condition, at 100 % before any hit; staged damage (a buckled
        rear wheel, a rear puncture, a bent bar) lights those parts on the
        bike icon with their labels."""
        def log():
            return json.dumps(self.console_state().get("log") or [])
        # Earlier parts of this test may have left damage: start fresh.
        self.console("ride.damage on")
        self.console("dev.damage reset")
        self.pump(1.5)
        self.console("ride.damage")
        self.pump(0.5)
        self.check("damage: on, rider and bike at 100 % before any hit",
                   "rider 100 %" in log() and "bike 100 %" in log(), log()[-300:])
        self.shot("damage-fresh")
        for line in ("dev.damage rear_wheel 22", "dev.damage puncture_rear", "dev.damage cockpit 60"):
            self.console(line)
        self.pump(1.5)
        self.console("ride.damage")
        self.pump(0.5)
        self.check("damage: the staged parts are listed (buckled rear wheel, puncture)",
                   "rear wheel buckled" in log() and "puncture" in log(), log()[-400:])
        self.shot("damage-crash")
        self.console("dev.damage reset")
        self.console("ride.damage off")
        self.pump(0.5)

    def gps_line(self):
        """The HUD's GPS line on a route with a geographic origin (spec 3.40):
        a debug aid since the status line, shown with the HUD details only
        (spec 3.2 *The status line*, `hud.details`)."""
        st = self.wait_console(lambda s: "gps" in s)
        gps = st.get("gps") or ""
        units = self.setting("display.units")
        self.check("hud: the GPS line shows (lat, lon, altitude), the HUD details off",
                   gps_line_matches(gps, units), {"gps": gps, "units": units})
        # `rider.gps` prints the position with or without the line.
        self.console("rider.gps")
        st = self.wait_console(lambda s: any("° N" in l for l in s.get("log", [])))
        self.check("console: rider.gps prints the position",
                   any("° N" in l for l in st.get("log", [])), st.get("log", [])[-3:])
        self.console("console close")
        self.console("hud.gps off")
        st = self.wait_console(lambda s: s.get("gps") is None)
        self.check("hud: hud.gps off hides the line", st.get("gps") is None, st.get("gps"))
        self.console("hud.gps on")
        st = self.wait_console(lambda s: s.get("gps"))
        self.check("hud: hud.gps on shows it again", bool(st.get("gps")), st.get("gps"))
        self.shot("gps")

    def hold(self, name, seconds):
        """Holds a key down for `seconds` (the flight's + climbs while held)."""
        code, vk, text = KEYS[name]
        down = {"type": "keyDown", "key": name, "code": code,
                "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk}
        if text:
            down["text"] = text
        self.cdp.call("Input.dispatchKeyEvent", down)
        self.pump(seconds)
        self.cdp.call("Input.dispatchKeyEvent", {
            "type": "keyUp", "key": name, "code": code,
            "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk})
        self.pump(0.2)

    def god(self):
        raw = self.cdp.eval("window.ocw && window.ocw.god ? window.ocw.god() : ''")
        try:
            return json.loads(raw) if raw else {}
        except ValueError:
            return {}

    def wait_god(self, pred, timeout=10.0):
        end = time.time() + timeout
        g = self.god()
        while time.time() < end and not pred(g):
            self.pump(0.1)
            g = self.god()
        return g

    def menu(self):
        raw = self.cdp.eval("window.ocw && window.ocw.menu ? window.ocw.menu() : ''")
        try:
            return json.loads(raw) if raw else {}
        except ValueError:
            return {}

    def wait_menu(self, pred, timeout=3.0):
        end = time.time() + timeout
        m = self.menu()
        while time.time() < end and not pred(m):
            self.pump(0.1)
            m = self.menu()
        return m

    def focus_item(self, prefix):
        """Moves the focus down to the first item starting with `prefix`."""
        m = self.menu()
        items = m.get("items", [])
        at = next((i for i, it in enumerate(items) if it.startswith(prefix)), None)
        if at is None:
            return None
        self.key("ArrowDown", (at - m.get("focused", 0)) % len(items))
        return at

    def open_item(self, prefix, title):
        if self.focus_item(prefix) is None:
            self.check(f"menu: an item {prefix!r}", False, self.menu().get("items"))
            return False
        self.key("Enter")
        m = self.wait_menu(lambda m: m.get("title") == title)
        return m.get("title") == title

    def shot(self, label):
        self.pump(0.4)
        path = f"{self.base}-{label}.jpg"
        self.cdp.screenshot(path)
        self.shots[label] = path
        return path

    def console(self, line):
        self.cdp.eval(f"window.ocw.console({json.dumps(line)})")
        self.pump(0.3)

    def close_menu(self):
        for _ in range(6):
            if not self.menu().get("open"):
                return
            self.key("Escape")

    def devices_panel_state(self):
        """The Devices overlay (B4) on the page: shown or not, its box, its
        chooser buttons."""
        raw = self.cdp.eval("""JSON.stringify((() => {
            const p = document.getElementById('ocw-devices');
            const s = document.getElementById('ocw-devices-show');
            const shown = (el) => el && !el.hidden && getComputedStyle(el).visibility !== 'hidden'
                && getComputedStyle(el).display !== 'none';
            const r = p.getBoundingClientRect();
            return {visible: shown(p), show_button: shown(s),
                    box: [r.left, r.top, r.right, r.bottom],
                    width: innerWidth, height: innerHeight,
                    buttons: p.querySelectorAll('button[data-kind]').length};
        })())""")
        return json.loads(raw) if raw else {}

    def devices_panel_clear(self):
        """Hidden, or not overlapping the menu's panel (the centred box of
        the menu: 19 %–81 % of the width at 16:9)."""
        st = self.devices_panel_state()
        if not st:
            return False
        if not st["visible"] and not st["show_button"]:
            return True
        left = st["box"][0]
        return left >= 0.81 * st["width"]

    def setting(self, key):
        return self.cdp.eval(f"window.ocw.setting({json.dumps(key)})")

    def hud_map(self):
        raw = self.cdp.eval("window.ocw && window.ocw.hudMap ? window.ocw.hudMap() : ''")
        try:
            return json.loads(raw) if raw else {}
        except ValueError:
            return {}

    def wait_map(self, pred, timeout=5.0):
        end = time.time() + timeout
        m = self.hud_map()
        while time.time() < end and not pred(m):
            self.pump(0.1)
            m = self.hud_map()
        return m

    def devices_js(self):
        raw = self.cdp.eval("window.ocwDevicesPanel ? window.ocwDevicesPanel() : ''")
        return json.loads(raw) if raw else {}

    def click(self, selector):
        """A real mouse click on the element's centre."""
        box = self.cdp.eval(f"""(() => {{
            const r = document.querySelector({json.dumps(selector)}).getBoundingClientRect();
            return [r.x + r.width / 2, r.y + r.height / 2];
        }})()""")
        for t in ("mousePressed", "mouseReleased"):
            self.cdp.call("Input.dispatchMouseEvent", {
                "type": t, "x": box[0], "y": box[1], "button": "left", "clickCount": 1})
        self.pump(0.7)

    def devices_part(self):
        """The Devices panel (spec 3.2 Q2, 2026-11-19: "b and make it a
        transparent overlay"): a semi-transparent overlay above the map
        (window.ocw.hudMap()), × collapses it to the button, the button
        opens it again; it starts folded (spec 3.2 *Calm first screen*).
        Screenshots -devices-expanded, -devices-collapsed.
        The collapse once a device connects: test-web-ble.py."""
        self.pump(0.7)
        st, js = self.devices_panel_state(), self.devices_js()
        self.check("devices: folded into the button at the start",
                   not st.get("visible") and st.get("show_button") and js.get("collapsed"), (st, js))
        self.click("#ocw-devices-show")
        # (The page places the box every half second.)
        self.pump(0.7)
        st, js, m = self.devices_panel_state(), self.devices_js(), self.hud_map()
        self.check("devices: the button opens the box",
                   st.get("visible") and not st.get("show_button") and js.get("expanded"), (st, js))
        alpha = 1.0
        bg = js.get("background", "")
        if bg.startswith("rgba("):
            alpha = float(bg[5:-1].split(",")[3])
        self.check("devices: a transparent overlay (the ride shows through)", 0.0 < alpha <= 0.4, bg)
        through = self.cdp.eval("getComputedStyle(document.getElementById('ocw-devices')).pointerEvents")
        self.check("devices: clicks beside its buttons reach the ride", through == "none", through)
        if m.get("shown") and m.get("rect"):
            self.check("devices: above the navigation map", st["box"][3] <= m["rect"][1] + 0.5,
                       (st["box"], m["rect"]))
        self.shot("devices-expanded")
        self.click("#ocw-devices-hide")
        st, js = self.devices_panel_state(), self.devices_js()
        self.check("devices: × collapses it to the button", not st.get("visible") and st.get("show_button")
                   and js.get("collapsed"), (st, js))
        self.shot("devices-collapsed")
        self.click("#ocw-devices-show")
        st = self.devices_panel_state()
        self.check("devices: the button opens it again", st.get("visible") and not st.get("show_button"), st)
        self.cdp.eval("document.getElementById('ocw-canvas').focus()")

    def workout_map_part(self):
        """Spec 3.2 Q1: a workout beside the navigation map – the workout
        panel in the left column, the map keeps its place in the lower
        right, neither over the other. Screenshot -workout-map."""
        before = self.hud_map()
        self.console("workout start --example sweet-spot")
        m = self.wait_map(lambda m: m.get("workout"), timeout=5.0)
        w, r = m.get("workout"), m.get("rect")
        self.check("workout: the panel is shown (window.ocw.hudMap().workout)", bool(w), m)
        if w:
            self.check("workout: in the left column, under the top panel",
                       abs(w[0] - 12.0) < 1.0 and w[1] > 40.0, w)
        if w and r:
            apart = w[0] + w[2] <= r[0] or r[0] + r[2] <= w[0] or w[1] + w[3] <= r[1] or r[1] + r[3] <= w[1]
            self.check("workout: the map and the workout panel do not overlap", apart, (w, r))
        self.check("workout: the map keeps its place and size",
                   m.get("shown") and m.get("rect") == before.get("rect"), (before.get("rect"), m.get("rect")))
        self.pump(1.5)
        self.shot("workout-map")
        self.console("workout stop")
        m = self.wait_map(lambda m: not m.get("workout"), timeout=5.0)
        self.check("workout: the panel goes with the workout", not m.get("workout"), m.get("workout"))

    def page_downloads(self):
        return self.cdp.eval("JSON.stringify(window.ocwDownloads || [])")

    def wait_download(self, suffix, timeout=10.0):
        end = time.time() + timeout
        while time.time() < end:
            listed = json.loads(self.page_downloads() or "[]")
            hit = [d for d in listed if d["name"].endswith(suffix)]
            if hit:
                name = hit[-1]["name"]
                path = os.path.join(self.downloads, name)
                # The browser writes the file shortly after.
                for _ in range(50):
                    if os.path.exists(path) and os.path.getsize(path) == hit[-1]["size"]:
                        return hit[-1], path
                    self.pump(0.1)
                return hit[-1], None
            self.pump(0.2)
        return None, None

    # ------------------------------------------------------------ unicorn mode

    def wheel(self, dx, dy, times=1, ctrl=False):
        """Wheel events of the browser over the ride (CSS px, positive: the
        page scrolls right / down). 120 is a wheel's notch, small steps a
        touchpad's; `ctrl`: as a pinch arrives."""
        for _ in range(times):
            self.cdp.call("Input.dispatchMouseEvent", {
                "type": "mouseWheel", "x": 640, "y": 300, "deltaX": dx, "deltaY": dy,
                "modifiers": 2 if ctrl else 0})
            self.pump(0.03)
        self.pump(0.15)

    def swipe(self, dx, dy, times=1, ctrl=False):
        """A touchpad's scrolling as the page gets it: `WheelEvent`s on the
        canvas with `wheelDelta` = -3 x the pixels (an event injected over
        the DevTools protocol cannot say it, see `injected_wheel`)."""
        for _ in range(times):
            self.cdp.eval("document.getElementById('ocw-canvas').dispatchEvent(new WheelEvent('wheel', {"
                          "bubbles: true, cancelable: true, clientX: 640, clientY: 300, deltaMode: 0, "
                          f"deltaX: {dx}, deltaY: {dy}, wheelDeltaX: {-3 * dx}, wheelDeltaY: {-3 * dy}, "
                          f"ctrlKey: {'true' if ctrl else 'false'}}}))")
            self.pump(0.03)
        self.pump(0.15)

    def injected_wheel(self):
        """What the page reads from a small scroll injected over the DevTools
        protocol and from `swipe`: [deltaX, deltaY, wheelDeltaX, wheelDeltaY,
        ctrlKey] each, for the log."""
        self.cdp.eval("window.__wheels = []; window.addEventListener('wheel', e => window.__wheels.push("
                      "[e.deltaX, e.deltaY, e.wheelDeltaX, e.wheelDeltaY, e.ctrlKey]), true); 0")
        self.wheel(-9, 4)
        self.swipe(-9, 4)
        return self.cdp.eval("JSON.stringify(window.__wheels)")

    def mouse_look_part(self):
        """The free pointer (spec §14 Phase 13B *The pointer is never
        caught*): moving it over the page, no button, looks around; no
        Pointer Lock, also not after a click."""
        def move(x, y):
            self.cdp.call("Input.dispatchMouseEvent", {"type": "mouseMoved", "x": x, "y": y})
            self.pump(0.05)
        move(640, 300)
        a = self.god()
        for k in range(1, 11):
            move(640 + 6 * k, 300 - 8 * k)
        b = self.god()
        turn = ((b.get("yaw") or 0) - (a.get("yaw") or 0) + math.pi) % (2 * math.pi) - math.pi
        up = (b.get("pitch") or 0) - (a.get("pitch") or 0)
        self.check("unicorn: the mouse looks right and up without a button", turn < -0.15 and up > 0.2, (turn, up))
        for t in ("mousePressed", "mouseReleased"):
            self.cdp.call("Input.dispatchMouseEvent", {
                "type": t, "x": 700, "y": 220, "button": "left", "clickCount": 1})
        self.pump(0.5)
        locked = self.cdp.eval("document.pointerLockElement !== null")
        cursor = self.cdp.eval("getComputedStyle(document.getElementById('ocw-canvas')).cursor")
        self.check("unicorn: the pointer is free and visible, after a click too",
                   not locked and cursor != "none", (locked, cursor))

    def touchpad_part(self):
        """Looking around with a touchpad (spec §14 Phase 13B *Touchpad*):
        two fingers turn the view, also with a flight key held; a pinch and a
        wheel's notch change the speed and do not; the look keys turn it."""
        def turned(a, b):
            d = (b.get("yaw") or 0) - (a.get("yaw") or 0)
            return (d + math.pi) % (2 * math.pi) - math.pi, (b.get("pitch") or 0) - (a.get("pitch") or 0)
        print("wheel events, injected and from swipe:", self.injected_wheel(), flush=True)
        self.pump(0.5)
        a = self.god()
        self.swipe(-9, 4, times=10)
        b = self.god()
        yaw, pitch = turned(a, b)
        self.check("unicorn: two fingers on a touchpad turn the view (right and up)",
                   yaw < -0.2 and pitch > 0.05 and a.get("scale") == b.get("scale"),
                   (yaw, pitch, a.get("scale"), b.get("scale")))
        self.shot("unicorn-touchpad-look")
        a = self.god()
        self.key_event("keyDown", "Shift")
        self.swipe(9, 0, times=10)
        b = self.god()
        self.key_event("keyUp", "Shift")
        self.check("unicorn: … also while a flight key is held", turned(a, b)[0] > 0.2, turned(a, b))
        # TouchpadSense treats even a 120-unit delta within SWIPE_S (0.3 s)
        # as part of the swipe. Start the separate mouse gesture after it ends.
        self.pump(0.5)
        a = self.god()
        self.wheel(0, -120)
        b = self.god()
        self.check("unicorn: a wheel's notch changes the speed", (b.get("scale") or 0) > (a.get("scale") or 9),
                   (a.get("scale"), b.get("scale")))
        self.swipe(0, 12, times=8, ctrl=True)
        c = self.god()
        self.check("unicorn: a pinch changes the speed", (c.get("scale") or 9) < (b.get("scale") or 0),
                   (b.get("scale"), c.get("scale")))
        self.console("god.touchpad off")
        a = self.god()
        self.swipe(0, 9, times=4)
        b = self.god()
        self.check("unicorn: touchpad look off: scrolling is the wheel",
                   (b.get("scale") or 9) < (a.get("scale") or 0), (a.get("scale"), b.get("scale")))
        self.console("god.touchpad auto")
        a = self.god()
        self.hold("a", 0.5)
        b = self.god()
        self.check("unicorn: A looks left", turned(a, b)[0] > 0.2, turned(a, b))

    def god_part(self, height=None):
        """Unicorn mode (spec §14 Phase 13 G5): G flies, + climbs, I hides and
        shows the inspection, B puts a pin, Esc opens the
        menu with World → Unicorn mode, G lands. `height`: first put the
        unicorn that high above the ground (a dev command; the world test's
        view over the town). Screenshots -unicorn-flight, -unicorn-inspect,
        -unicorn-menu."""
        self.cdp.eval("document.getElementById('ocw-canvas').focus()")
        # The package's geographic origin reaches the browser's route ride
        # (spec 3.40): the HUD's GPS line while riding.
        st = self.wait_console(lambda s: s.get("gps"), timeout=5.0)
        gps = st.get("gps") or ""
        self.check("hud: the GPS line on the package's route (its geographic origin)",
                   "° N" in gps and "° E" in gps, gps)
        self.console("console close")
        g = self.god()
        self.check("unicorn: riding before G", g and not g.get("active"), g)
        self.key("g")
        g = self.wait_god(lambda g: g.get("flying"))
        self.check("unicorn: G flies (World → Unicorn mode's key)", g.get("flying"), g)
        if not g.get("flying"):
            return
        if height:
            self.console(f"god.pose here here {height}")
            self.pump(1.0)
        y0 = (self.god().get("pos") or [0, 0, 0])[1]
        self.hold("+", 2.5)
        g = self.god()
        y1 = (g.get("pos") or [0, 0, 0])[1]
        self.check("unicorn: + climbs (by KeyboardEvent.key)", y1 > y0 + 5.0,
                   f"{y0:.1f} → {y1:.1f} m, {g.get('height_m')} m above ground")
        self.mouse_look_part()
        self.touchpad_part()
        # The inspection: shown by default; I hides it, I shows it again.
        self.wait_god(lambda g: g.get("panel"), timeout=3.0)
        self.key("i")
        hidden = self.wait_god(lambda g: not g.get("panel"), timeout=3.0)
        self.check("unicorn: I hides the inspection", not hidden.get("panel"), hidden.get("panel"))
        # Spec 3.2 Q7: the navigation map shows in flight, north-up and
        # centred on the unicorn.
        m = self.wait_map(lambda m: m.get("shown") and m.get("flight"), timeout=3.0)
        pos = self.god().get("pos") or [0, 0, 0]
        c = m.get("centre") or [1e9, 1e9]
        self.check("unicorn: the map shows in flight, centred on the unicorn",
                   m.get("shown") and m.get("flight") and abs(c[0] - pos[0]) < 30 and abs(c[1] - pos[2]) < 30,
                   (m.get("shown"), m.get("flight"), c, pos, m.get("banner")))
        self.check("unicorn: the map's banner gives the height and the speed",
                   " up " in (m.get("banner") or "") and "° " in (m.get("banner") or ""), m.get("banner"))
        self.shot("unicorn-flight")
        self.key("i")
        g = self.wait_god(lambda g: g.get("panel"), timeout=3.0)
        panel = g.get("panel") or []
        self.check("unicorn: I opens the inspection (the panel names the middle of the view; no crosshair)",
                   any(str(l).startswith("Position x") for l in panel)
                   and any("middle of the view" in str(l) for l in panel) and "crosshair" not in g,
                   panel)
        self.check("unicorn: the inspection shows latitude / longitude (the package's origin)",
                   any("°" in str(l) and ("N" in str(l) or "S" in str(l)) for l in panel), panel)
        self.key("b")
        g = self.wait_god(lambda g: g.get("pins", 0) >= 1, timeout=3.0)
        self.check("unicorn: B puts a pin (P is the photo key)", g.get("pins", 0) >= 1, g.get("pins"))
        self.shot("unicorn-inspect")
        # The first Esc opens the menu; World → Unicorn mode.
        self.key("Escape")
        self.wait_menu(lambda m: m.get("open"), timeout=3.0)
        m = self.menu()
        self.check("unicorn: Esc opens the menu in flight", m.get("open"), m.get("title"))
        ok = self.open_item("World", "World")
        item = self.focus_item("Unicorn mode")
        m = self.menu()
        self.check("menu: World → Unicorn mode", ok and item is not None,
                   m.get("items"))
        self.shot("unicorn-menu")
        self.close_menu()
        self.key("g")
        g = self.wait_god(lambda g: not g.get("active"), timeout=15.0)
        self.check("unicorn: G lands on the road", not g.get("active") and g.get("pos") is None, g)

    # ------------------------------------------------------- touch steering

    def steer(self):
        raw = self.cdp.eval("window.ocw && window.ocw.steer ? window.ocw.steer() : ''")
        try:
            return json.loads(raw) if raw else {}
        except ValueError:
            return {}

    def touches(self, kind, points):
        self.cdp.call("Input.dispatchTouchEvent", {
            "type": kind,
            "touchPoints": [{"x": x, "y": y, "id": i} for i, (x, y) in enumerate(points)]})

    def tap(self, x, y, hold=0.06):
        self.touches("touchStart", [(x, y)])
        self.pump(hold)
        self.touches("touchEnd", [])
        self.pump(0.3)

    def touch_part(self):
        """Touch steering (spec §3.2.3) with synthetic touches."""
        cdp = self.cdp
        w, h = cdp.eval("[innerWidth, innerHeight]") or [1280, 720]
        st = self.steer()
        self.check("touch: window.ocw.steer() while riding", st.get("riding") and st.get("active"), st)
        self.check("touch: autodrive at the start (the zones move the line)", st.get("autodrive"), st)
        # The hints on demand (chevrons and the first-ride tip).
        self.console("set --temp controls.touch_steer on")
        self.pump(0.5)
        st = self.steer()
        self.check("touch: `on` shows the hints and the tip", st.get("shown") and st.get("tip"), st)
        self.shot("touch-hints")
        self.console("set --temp controls.touch_steer auto")
        self.pump(0.3)
        st = self.steer()
        self.check("touch: a desktop browser hides them until a touch (auto)", not st.get("shown"), st)
        cdp.call("Emulation.setTouchEmulationEnabled", {"enabled": True, "maxTouchPoints": 5})
        self.pump(0.3)
        line = lambda: float(self.steer().get("line_m") or 0.0)  # noqa: E731
        navi = lambda: json.loads(cdp.eval("window.ocw.hudMap()") or "{}")  # noqa: E731
        # Right of the dead band and left of the navi as drawn now (larger
        # before the first touch than after): a tap on the navi shows its
        # next screen and never steers (spec 3.2).
        right = min(w * 0.8, (navi().get("rect") or [w])[0] - 24)
        self.check("touch: the right zone has room beside the navi", right > w * 0.6, (right, navi().get("rect")))
        l0 = line()
        self.tap(right, h * 0.6)
        l1 = line()
        st = self.steer()
        self.check("touch: a tap on the right half moves the line +0.5 m", abs(l1 - l0 - 0.5) < 0.02,
                   f"{l0:.3f} → {l1:.3f}")
        self.check("touch: the first touch shows the hints", st.get("shown"), st)
        self.check("touch: a touch keeps autodrive", st.get("autodrive"), st)
        # A 1 s hold on the left: about −2 m (as ← held), the glow.
        self.touches("touchStart", [(w * 0.2, h * 0.6)])
        self.pump(0.5)
        held = self.steer()
        self.shot("touch-hold")
        end = time.time() + max(0.0, 1.0 - 0.9)
        while time.time() < end:
            self.pump(0.05)
        self.touches("touchEnd", [])
        self.pump(0.3)
        l2 = line()
        self.check("touch: holding the left half steers left while held", held.get("left_held"), held)
        self.check("touch: a hold on the left moves the line about 2 m/s", -3.6 < l2 - l1 < -0.8,
                   f"{l1:.3f} → {l2:.3f} (held ~1.3 s with the screenshot)")
        # The dead band and the top band do not steer.
        self.tap(w * 0.5, h * 0.6)
        self.tap(w * 0.2, h * 0.05)
        l3 = line()
        self.check("touch: taps in the dead band and the top band do not steer", abs(l3 - l2) < 1e-3,
                   f"{l2:.3f} → {l3:.3f}")
        # Two fingers across both halves: the camera, no steering, and
        # the page neither zooms nor scrolls.
        a, b = (w * 0.3, h * 0.6), (w * 0.7, h * 0.6)
        self.touches("touchStart", [a, b])
        self.pump(0.1)
        for k in range(1, 6):
            self.touches("touchMove", [(a[0] - 20 * k, a[1] - 10 * k), (b[0] + 20 * k, b[1] - 10 * k)])
            self.pump(0.05)
        self.touches("touchEnd", [])
        self.pump(0.3)
        l4 = line()
        page = cdp.eval("[visualViewport ? visualViewport.scale : 1, scrollX, scrollY]")
        self.check("touch: a two-finger pinch does not steer", abs(l4 - l3) < 1e-3, f"{l3:.3f} → {l4:.3f}")
        self.check("touch: the page does not zoom or scroll", page == [1, 0, 0], page)
        # A tap on the navi shows its next screen and never steers (spec 3.2),
        # though it lies in the right half between faster and slower.
        first = navi()
        rect, was = first.get("rect"), first.get("screen")
        if rect:
            at = (rect[0] + rect[2] / 2, rect[1] + 20)
            self.tap(*at)
            l5, now = line(), navi().get("screen")
            self.check("touch: a tap on the navi shows its next screen and does not steer",
                       now != was and abs(l5 - l4) < 1e-3 and w / 2 < at[0] and at[1] < h * 0.75,
                       f"{was} → {now}, line {l4:.3f} → {l5:.3f}, at {at}")
            self.console(f"hud.navi {was}")
        else:
            self.check("touch: a tap on the navi shows its next screen and does not steer", False, first)
        # A key hides the hints again.
        self.key("Shift")
        st = self.steer()
        self.check("touch: a key hides the hints", not st.get("shown"), st)
        cdp.call("Emulation.setTouchEmulationEnabled", {"enabled": False})
        self.pump(0.2)

    # ------------------------------------------------------------ the part

    def input_mapping_part(self):
        """Settings → Controls, input mapping → Input mapping (spec 3.2.5):
        the rows with keys and buttons, the capture prompt, a captured key
        another action has (the swap), saved in localStorage; back to the
        defaults. Ends on the top page."""
        m = self.wait_menu(lambda m: m.get("title") == "Open Cycling World")
        ok = (self.open_item("Settings", "Settings")
              and self.open_item("Controls, input mapping", "Controls")
              and self.open_item("Input mapping", "Input mapping"))
        items = self.menu().get("items", [])
        self.check("input mapping: the page with its groups and reset",
                   ok and any(i.startswith("Autodrive and junctions") for i in items)
                   and any(i.startswith("Reset to defaults") for i in items), items)
        self.shot("input-mapping")
        ok = self.open_item("Autodrive and junctions", "Autodrive and junctions")
        items = self.menu().get("items", [])
        exit_left = next((i for i in items if i.startswith("Junction: exit left")), "")
        self.check("input mapping: exit left on Delete / Q and the D-pad",
                   ok and "Delete / Q" in exit_left and "D-pad left" in exit_left, items)
        self.shot("input-mapping-junctions")
        self.focus_item("Junction: exit left")
        self.key("Enter")
        self.pump(0.4)
        status = str(self.menu().get("status", ""))
        self.check("input mapping: Enter waits for a key", status.startswith("Press a key or gamepad button"),
                   status)
        self.shot("input-mapping-capture")
        self.key("u")
        self.pump(0.5)
        m = self.menu()
        status = str(m.get("status", ""))
        items = m.get("items", [])
        self.check("input mapping: U moved from the U-turn, which got Delete / Q",
                   "U-turn now has Delete / Q" in status
                   and any(i.startswith("U-turn") and "Delete / Q" in i for i in items), (status, items))
        self.shot("input-mapping-swapped")
        stored = self.cdp.eval("localStorage.getItem('ocw-settings') || ''") or ""
        self.check("input mapping: saved in localStorage, only the changes",
                   "exit_left" in stored and "u_turn" in stored and "autodrive" not in stored, stored[:300])
        self.console("bind --reset")
        stored = self.cdp.eval("localStorage.getItem('ocw-settings') || ''") or ""
        self.check("input mapping: reset leaves nothing of it", "exit_left" not in stored, stored[:300])
        self.close_menu()
        self.key("Escape")

    def run(self, reload_and_wait):
        cdp = self.cdp
        cdp.call("Browser.setDownloadBehavior",
                 {"behavior": "allow", "downloadPath": self.downloads, "eventsEnabled": True},
                 session=False)
        cdp.eval(FAKE_PAD)
        cdp.eval("document.getElementById('ocw-canvas').focus()")
        self.pump(0.6)
        self.close_menu()
        # Touch steering (spec §3.2.3) on the fresh ride.
        self.touch_part()
        # The Devices panel (spec 3.2 Q2) and a workout beside the map (Q1).
        self.devices_part()
        self.workout_map_part()

        # The top page by keyboard.
        self.key("Escape")
        m = self.wait_menu(lambda m: m.get("open"))
        self.check("menu: Esc opens it", m.get("open") and m.get("title") == "Open Cycling World", m.get("title"))
        items = m.get("items", [])
        self.check("menu: the browser's top page (Captures, no Quit)",
                   "Captures" in items and "Quit" not in items and "Settings" in items, items)
        self.pump(0.7)  # the page's panels follow the menu twice a second
        self.check("page: the Devices panel steps aside while the menu is open",
                   self.devices_panel_clear(), self.devices_panel_state())
        self.shot("menu")

        # Settings → Display: a setting changed with →.
        ok = self.open_item("Settings", "Settings")
        items = self.menu().get("items", [])
        self.check("menu: Settings without the desktop's rider profiles", ok and "Riders" not in items, items)
        ok = self.open_item("Display", "Display")
        self.check("menu: Settings → Display", ok, self.menu().get("title"))
        before = self.setting("display.units")
        self.focus_item("Units")
        self.key("ArrowRight")
        self.pump(0.5)
        after = self.setting("display.units")
        self.check("settings: → changes display.units", before != after and after, f"{before} → {after}")
        fullscreen = [i for i in self.menu().get("items", []) if i.startswith("Fullscreen")]
        self.check("settings: no fullscreen row (the browser has its own)", not fullscreen, fullscreen)
        self.shot("settings")
        stored = cdp.eval("localStorage.getItem('ocw-settings') || ''") or ""
        self.check("settings: saved in localStorage", "units" in stored, stored[:200])
        self.key("Escape", 2)

        # The input mapping (spec 3.2.5).
        self.input_mapping_part()

        # Ride → Join a ride (spec 3.73): a pasted link in the field; Host
        # a ride dimmed (browsers cannot open a server port).
        m = self.wait_menu(lambda m: m.get("title") == "Open Cycling World")
        ok = self.open_item("Ride", "Ride")
        m = self.menu()
        items = m.get("items", [])
        host = items.index("Host a ride") if "Host a ride" in items else None
        self.check("menu: Ride has Join a ride and a dimmed Host a ride",
                   ok and "Join a ride" in items and host is not None
                   and (m.get("dimmed") or [False] * 9)[host], (items, m.get("dimmed")))
        self.shot("ride")
        ok = self.open_item("Join a ride", "Join a ride")
        cdp.eval("window.ocw.paste('ocw://192.0.2.10?cert=" + "ab" * 32 + "&route=hills')")
        self.pump(0.6)
        m = self.menu()
        self.check("menu: Join shows the pasted link",
                   ok and any("192.0.2.10" in i for i in m.get("items", [])), m.get("items"))
        self.focus_item("Join")
        self.key("Enter")
        self.pump(0.6)
        m = self.menu()
        self.check("menu: an ocw:// link needs the desktop app in the browser",
                   "no WebTransport" in " ".join(m.get("text", [])), m.get("text"))
        self.shot("join")
        self.key("Escape", 2)

        # World → Weather: the weather machine.
        m = self.wait_menu(lambda m: m.get("title") == "Open Cycling World")
        ok = self.open_item("World", "World")
        self.check("menu: World", ok, self.menu().get("items"))
        ok = self.open_item("Weather", "Weather machine")
        m = self.menu()
        self.check("menu: World → Weather (the weather machine)",
                   ok and str(m.get("status", "")).endswith("set by you"), m.get("status"))
        ok = self.open_item("Presets", "Weather presets")
        self.check("menu: the preset grid", ok and m is not None and self.menu().get("grid") == 5,
                   self.menu().get("grid"))
        # → ↓ ↓ Enter: hail in the transition time.
        self.key("ArrowRight")
        self.key("ArrowDown", 2)
        self.key("Enter")
        self.pump(0.5)
        self.key("Escape")
        self.shot("weather")
        self.close_menu()

        # World → Time → Calendar (spec §14 Phase 9 S9a): the month grid
        # with the days' bands, ← / ↓ move with the day's sun in the
        # status, Page Down / Up the month.
        self.key("Escape")
        m = self.wait_menu(lambda m: m.get("title") == "Open Cycling World")
        ok = self.open_item("World", "World") and self.open_item("Time", "Time machine")
        self.check("menu: World → Time (the time machine)", ok, self.menu().get("items"))
        if self.focus_item("Day") is not None:
            self.key("Enter")
        m = self.wait_menu(lambda m: m.get("calendar"))
        cal = m.get("calendar") or {}
        self.check("menu: World → Time → Calendar (42 days with their bands, the world date marked)",
                   cal.get("bands") == 42 and cal.get("selected") is not None
                   and m.get("focused") == cal.get("selected"), cal)
        self.key("ArrowRight")
        self.key("ArrowDown")
        m = self.menu()
        self.check("calendar: the focused day's sun times and leaves",
                   "sunrise" in str(m.get("status", "")) and "sunset" in str(m.get("status", "")),
                   m.get("status"))
        # The month shown after the arrows moved the focus (near a month's
        # end they cross into the next month: Page Up must come back there).
        title = (m.get("calendar") or {}).get("title") or cal.get("title")
        self.key("PageDown")
        m = self.wait_menu(lambda m: (m.get("calendar") or {}).get("title") != title)
        self.check("calendar: Page Down shows the next month",
                   (m.get("calendar") or {}).get("title") not in (None, title), m.get("calendar"))
        self.key("PageUp")
        m = self.wait_menu(lambda m: (m.get("calendar") or {}).get("title") == title)
        self.check("calendar: Page Up back", (m.get("calendar") or {}).get("title") == title,
                   m.get("calendar"))
        self.shot("calendar")
        # Select (user feedback 2026-11-17, v4.45): ↓ past the last week
        # to the row under the grid, from there over the Season button up
        # to Select; Enter sets the selected day and goes back to World →
        # Time, which shows that day.
        for _ in range(7):
            if self.menu().get("focused", 0) >= 42:
                break
            self.key("ArrowDown")
        label = lambda m: (m.get("items") or [""] * 99)[m.get("focused", 0)]
        if not label(self.menu()).startswith("Select"):
            self.key("ArrowDown")
            for _ in range(7):
                if label(self.menu()) == "Season":
                    break
                self.key("ArrowRight")
            self.key("ArrowUp")
        m = self.menu()
        sel = label(m)
        self.check("calendar: the Select button with the selected day",
                   sel.startswith("Select ") and str(m.get("status", "")).startswith(sel[7:]),
                   (sel, m.get("status")))
        self.shot("calendar-select")
        self.key("Enter")
        day = sel[len("Select "):]
        m = self.wait_menu(lambda m: m.get("title") == "Time machine"
                           and any(day in it for it in m.get("items", [])))
        self.check("calendar: Select sets the selected day and goes back to World → Time",
                   m.get("title") == "Time machine" and any(day in it for it in m.get("items", [])),
                   (day, m.get("title"), m.get("items")))
        self.close_menu()

        # The HUD: storm with wind, damage on and some damage.
        self.console("weather.transition instant")
        self.console("weather storm")
        self.console("ride.damage on")
        self.pump(0.5)
        self.console("dev.damage rider 55")
        self.console("dev.damage front_wheel 40")
        self.pump(2.5)
        self.shot("hud")
        hud_log = "\n".join(self.lines[-80:])
        self.check("hud: the damage rule is on", "error: ride.damage" not in hud_log, None)

        # The GPS line and the console's Tab completion (spec 3.40).
        self.gps_line()
        self.tab_completion()

        # Navi → Riders in this ride.
        self.key("Escape")
        self.wait_menu(lambda m: m.get("open"))
        ok = self.open_item("Navi", "Navi")
        ok = ok and self.open_item("Riders in this ride", "Riders in this ride")
        m = self.menu()
        self.check("menu: Navi → Riders in this ride", ok and "riders" in str(m.get("status", "")),
                   (m.get("status"), m.get("items")))
        self.shot("riders")
        self.close_menu()

        # The gamepad: Start opens, D-pad down moves, B goes back.
        def pad(button, on):
            cdp.eval(f"window.ocwTestPad.set({PAD[button]}, {'true' if on else 'false'})")

        def press(button):
            pad(button, True)
            self.pump(0.2)
            pad(button, False)
            self.pump(0.2)

        press("start")
        m = self.wait_menu(lambda m: m.get("open"))
        self.check("gamepad: Start opens the menu (the browser's Gamepad API)", m.get("open"), m.get("title"))
        f0 = m.get("focused")
        press("dpad_down")
        f1 = self.menu().get("focused")
        self.check("gamepad: the D-pad moves the focus", f0 is not None and f1 == f0 + 1, (f0, f1))
        press("south")
        m = self.wait_menu(lambda m: m.get("title") == "Ride")
        self.check("gamepad: A opens Ride", m.get("title") == "Ride", m.get("title"))
        self.shot("gamepad")
        press("east")
        m = self.wait_menu(lambda m: m.get("title") == "Open Cycling World")
        self.check("gamepad: B goes back", m.get("title") == "Open Cycling World", m.get("title"))
        self.close_menu()
        # Spec 3.2 Q6: D-pad down in the ride steps the navigation map's
        # zoom (auto → 1 → 2 …), as Z does.
        self.pump(0.3)
        z0 = self.hud_map()
        press("dpad_down")
        z1 = self.wait_map(lambda m: not m.get("auto"), timeout=3.0)
        press("dpad_down")
        z2 = self.wait_map(lambda m: m.get("level") == 2 and not m.get("auto"), timeout=3.0)
        self.check("gamepad: D-pad down steps the map zoom (auto → 1 → 2)",
                   z0.get("auto") and not z1.get("auto") and z1.get("level") == 1 and z2.get("level") == 2,
                   (z0.get("auto"), z0.get("level"), z1.get("auto"), z1.get("level"), z2.get("level")))
        self.console("set display.map_zoom auto")
        self.pump(0.7)
        # Spec 3.2.6 C6: the right stick (standard mapping: axes 2 / 3)
        # turns the chase camera; a before / after screenshot pair. The
        # orbit stays for the picture (Reset camera view after: never, the
        # default since 2026-12-16).
        self.console("set controls.camera_reset_after never")

        def yaw():
            self.console("camera.where")
            st = self.wait_console(lambda s: any("camera orbit yaw" in l for l in s.get("log", [])[-3:]))
            for l in reversed(st.get("log", [])):
                m = re.search(r"camera orbit yaw (-?\d+)", l)
                if m:
                    return float(m.group(1))
            return None

        y0 = yaw()
        self.shot("pad-camera-before")
        cdp.eval("window.ocwTestPad.axis(2, 1)")
        self.pump(1.0)
        cdp.eval("window.ocwTestPad.axis(2, 0)")
        self.pump(0.5)
        y1 = yaw()
        self.shot("pad-camera-after")
        turned = None if y0 is None or y1 is None else abs((y1 - y0 + 180) % 360 - 180)
        self.check("gamepad: the right stick turns the camera (spec 3.2.6)",
                   turned is not None and turned > 30, (y0, y1, turned))
        self.console("camera.orbit 0 22 7")
        self.pump(0.6)
        st = self.devices_panel_state()
        self.check("page: the Devices panel is back (its buttons open the chooser) once the menu closes",
                   st.get("visible") and st.get("buttons", 0) == 3, st)

        # Captures → Screenshot: a JPEG download with EXIF.
        self.key("Escape")
        self.wait_menu(lambda m: m.get("open"))
        ok = self.open_item("Captures", "Captures")
        self.check("menu: Captures", ok, self.menu().get("items"))
        self.focus_item("Screenshot")
        self.key("Enter")
        d, path = self.wait_download(".jpg")
        data = open(path, "rb").read() if path else b""
        self.check("captures: the screenshot is a download named OCW-<time> (no activities folder chosen)",
                   d is not None and d["name"].startswith("OCW-20"), d)
        self.check("captures: a JPEG with its time in EXIF",
                   data[:2] == b"\xff\xd8" and b"Exif" in data[:64] and b"Open Cycling World" in data[:4096],
                   f"{len(data)} bytes at {path}")
        # The HUD's photo preview (spec §3.2, v4.73): 3 s at the top right.
        self.shot("photo-preview")
        self.check("photos: the page offers the activities folder or downloads",
                   cdp.eval("typeof window.ocwActivities.save === 'function'"), None)

        # Captures → Download this ride (FIT).
        self.key("Escape")
        self.wait_menu(lambda m: m.get("open"))
        self.open_item("Captures", "Captures")
        self.focus_item("Download this ride")
        self.key("Enter")
        d, path = self.wait_download(".fit")
        data = open(path, "rb").read() if path else b""
        self.check("fit: the ride is a download", d is not None and d["name"].startswith("ocw-ride-"), d)
        self.check("fit: a FIT file", data[8:12] == b".FIT" and len(data) > 100, f"{len(data)} bytes at {path}")
        self.close_menu()

        # The photo key (spec 3.2.5, v7.46): P in the ride does what
        # Captures → Screenshot does – a JPEG download; not with the menu
        # open.
        def jpgs():
            return [d for d in json.loads(self.page_downloads() or "[]") if d["name"].endswith(".jpg")]
        self.cdp.eval("document.getElementById('ocw-canvas').focus()")
        before = len(jpgs())
        self.key("p")
        end = time.time() + 10.0
        while time.time() < end and len(jpgs()) <= before:
            self.pump(0.2)
        got = jpgs()
        self.check("photo key: P in the ride downloads a JPEG named OCW-<time>",
                   len(got) == before + 1 and got[-1]["name"].startswith("OCW-20"), got[-2:])
        self.shot("photo-key-preview")
        self.key("Escape")
        self.wait_menu(lambda m: m.get("open"))
        before = len(jpgs())
        self.key("p")
        self.pump(1.5)
        self.check("photo key: nothing while the menu is open", len(jpgs()) == before, jpgs()[-2:])
        self.close_menu()

        # The simple Strava upload (spec 2.8.1, Q6): only a ride's Strava
        # recordings go to Strava – a recording (S … S), the ride saved,
        # its page → Upload to Strava (in your browser): the recording's
        # FIT download under its recognisable name, Strava's upload page
        # in a new tab (stubbed: no network), the steps on the page.
        cdp.eval("window.ocwOpened = []; window.open = (u, t) => { window.ocwOpened.push(u); return {}; }")
        self.console("strava.record start")
        self.pump(3.0)
        self.console("strava.record stop")
        self.pump(1.0)
        self.console("ride.save")
        self.pump(1.0)
        recorded = {d["name"] for d in json.loads(self.page_downloads() or "[]")}
        self.key("Escape")
        self.wait_menu(lambda m: m.get("open"))
        ok = (self.open_item("Navi", "Navi")
              and self.open_item("Training history", "Training history")
              and self.open_item("Rides", "Rides"))
        if ok:
            self.key("Enter")
            ok = self.wait_menu(lambda m: m.get("title") == "Ride").get("title") == "Ride"
        self.check("strava: the saved ride's page", ok, self.menu().get("title"))
        self.focus_item("Upload to Strava")
        self.shot("strava-row")
        self.key("Enter")
        d, path = self.wait_download(".fit")
        self.check("strava: the recording (not the ride) is a download named for the file picker",
                   d is not None and d["name"].startswith("OCW 20") and d["name"] in recorded, d)
        opened = json.loads(cdp.eval("JSON.stringify(window.ocwOpened || [])") or "[]")
        self.check("strava: the upload page in a new tab",
                   opened == ["https://www.strava.com/upload/select"], opened)
        m = self.wait_menu(lambda m: any("Strava opens in a new tab" in t for t in m.get("text", [])))
        self.check("strava: the steps on the ride's page",
                   any("Strava opens in a new tab" in t for t in m.get("text", [])), m.get("text"))
        self.shot("strava-steps")
        self.close_menu()

        # The Strava recording in the browser (spec §2.8.1 *Where an S
        # recording is written*): S records; without an activities folder
        # its FIT file is a download named OCW <date> <time> <place>.fit;
        # with one (stubbed: the headless browser cannot pick a folder) it
        # goes into its own subfolder there, and the notice says where.
        self.key("Escape")
        self.wait_menu(lambda m: m.get("open"))
        self.open_item("Captures", "Captures")
        items = self.menu().get("items") or []
        self.check("activities: Captures offers the activities folder",
                   "Activities folder: choose" in items, items)
        self.close_menu()
        # By count: an earlier recording of the same minute has the same name.
        before = len(json.loads(self.page_downloads() or "[]"))
        self.console("strava.record start")
        self.pump(3.0)
        self.shot("strava-recording")
        self.console("strava.record stop")
        hit = None
        for _ in range(50):
            listed = json.loads(self.page_downloads() or "[]")
            new = [d for d in listed[before:] if d["name"].endswith(".fit")]
            if new:
                hit = new[-1]
                break
            self.pump(0.2)
        self.check("activities: without a folder the recording is a download named OCW <date> <time> <place>.fit",
                   hit is not None and hit["name"].startswith("OCW 20") and "/" not in hit["name"]
                   and "Strava recording" not in hit["name"], hit)
        self.shot("strava-recording-downloaded")
        cdp.eval("""window.ocwActivitiesStub = [];
            window.ocwActivities.folder = () => 'OCW';
            window.ocwActivities.save = (p, m, b) => { window.ocwActivitiesStub.push({name: p, size: b.length}); return 'folder:OCW'; };""")
        self.console("strava.record start")
        self.pump(3.0)
        self.console("strava.record stop")
        self.pump(0.5)
        saved = json.loads(cdp.eval("JSON.stringify(window.ocwActivitiesStub)") or "[]")
        # The FIT file and its GPX file (spec 3.2.4a, *the GPX file beside
        # every FIT file*), both in the recording's own subfolder.
        paths = [f["name"].split("/") for f in saved]
        self.check("activities: with a folder the FIT and GPX files go to their own subfolder <date> <place>/",
                   len(saved) == 2 and all(len(p) == 2 for p in paths)
                   and len({p[0] for p in paths}) == 1 and paths[0][0][:2] == "20"
                   and all(p[1].startswith("OCW 20") for p in paths)
                   and sorted(p[1].rsplit(".", 1)[-1] for p in paths) == ["fit", "gpx"]
                   and len({p[1].rsplit(".", 1)[0] for p in paths}) == 1
                   and all(f["size"] > 100 for f in saved), saved)
        self.shot("strava-recording-saved-to-folder")
        self.check("activities: the folder writer makes subfolders",
                   cdp.eval("typeof window.ocwActivities.choose === 'function'"), None)

        # A short video (MediaRecorder on the canvas, with the game sound).
        self.console("video start")
        self.pump(3.0)
        rec_s = cdp.eval("window.ocwVideo.state()")
        self.console("video stop")
        d, path = self.wait_download(".webm", timeout=15)
        size = os.path.getsize(path) if path else 0
        self.check("video: a WebM download named with the time",
                   d is not None and d["name"].startswith("ocw-20") and size > 1000,
                   (rec_s, d, size))

        # The damage widget (spec 14 Phase 12F).
        self.damage_part()

        # Unicorn mode (Phase 13 G5).
        self.god_part()

        # The setting survives a reload (localStorage).
        units = self.setting("display.units")
        reload_and_wait()
        self.seen = len(cdp.events)
        self.pump(1.0)
        again = self.setting("display.units")
        self.check("settings: display.units survived the reload", again == units and again, f"{units} → {again}")

        # The training history after the reload (spec 14 Phase 7, 7A).
        self.history_part()
        return all(c["ok"] for c in self.checks)

    def history_part(self):
        """The saved rides after a reload: the newest ride's page has the
        map of its track (the test route has a geographic origin) and its
        FIT file is still exported – kept in OPFS; Delete asks first
        (Cancel focused) and deletes the ride."""
        self.console("menu ride 1")
        m = self.wait_menu(lambda m: m.get("open") and m.get("title") == "Ride", timeout=5.0)
        items = m.get("items") or []
        self.check("history: the newest ride's page after the reload", m.get("title") == "Ride", items)
        self.check("history: its FIT file is kept in OPFS (not 'FIT file not kept')",
                   any(i.startswith("Export or delete") and "not kept" not in i for i in items), items)
        self.shot("history-ride-map")
        rides_before = self.rides_count()
        self.console("menu ride 1")
        self.wait_menu(lambda m: m.get("title") == "Ride")
        if not self.open_item("Export or delete", "The ride's file"):
            self.close_menu()
            return
        self.shot("history-ride-file")
        if self.focus_item("Export the FIT file") is not None:
            self.key("Enter")
            d, path = self.wait_download(".fit")
            data = open(path, "rb").read() if path else b""
            self.check("history: the FIT file read back from OPFS is a download",
                       d is not None and d["name"].startswith("ocw-ride-") and data[8:12] == b".FIT",
                       (d, len(data)))
        if self.focus_item("Delete this ride") is None:
            self.check("history: a Delete row", False, self.menu().get("items"))
            self.close_menu()
            return
        self.key("Enter")
        m = self.wait_menu(lambda m: m.get("title") == "Delete this ride?")
        items = m.get("items") or []
        self.check("history: Delete asks first, Cancel focused",
                   m.get("title") == "Delete this ride?" and len(items) > m.get("focused", 0)
                   and items[m.get("focused", 0)] == "Cancel",
                   (m.get("title"), items, m.get("focused")))
        self.check("history: the question says it cannot be undone",
                   any("cannot be undone" in t for t in m.get("text", [])), m.get("text"))
        self.shot("history-delete")
        self.focus_item("Delete the ride")
        self.key("Enter")
        self.pump(0.6)
        after = self.rides_count()
        self.check("history: the ride is deleted", rides_before is not None and after == rides_before - 1,
                   (rides_before, after))
        self.close_menu()

    def rides_count(self):
        """The number of rides the console's `history` lists."""
        self.console("history")
        st = self.wait_console(lambda s: any("training history of" in l for l in s.get("log", [])))
        lines = [l for entry in st.get("log", []) for l in entry.split("\n")]
        for line in reversed(lines):
            if line.startswith("training history of") and line.endswith(" rides"):
                try:
                    return int(line.rsplit(":", 1)[1].split()[0])
                except (ValueError, IndexError):
                    return None
        return None


def run(cdp, base, lines, out_dir, reload_and_wait):
    t = UiTest(cdp, base, lines, out_dir)
    try:
        ok = t.run(reload_and_wait)
    except Exception as e:  # noqa: BLE001 – reported
        t.check("ui part ran", False, repr(e))
        ok = False
    return {"ok": ok, "checks": t.checks, "screenshots": t.shots, "downloads": t.downloads}


def run_god(cdp, base, lines, out_dir, height=None):
    """Only the unicorn-mode part (the world test: `scripts/test-web.py
    --world … --god`, flying over the world's town)."""
    t = UiTest(cdp, base, lines, out_dir)
    try:
        t.god_part(height=height)
    except Exception as e:  # noqa: BLE001 – reported
        t.check("unicorn part ran", False, repr(e))
    ok = all(c["ok"] for c in t.checks) and bool(t.checks)
    return {"ok": ok, "checks": t.checks, "screenshots": t.shots, "downloads": t.downloads}

