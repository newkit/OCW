#!/usr/bin/env python3
"""The console button and the start page's "Open console" box (spec 14
Phase 10, 10G *The page log*, v10.89; 11.4).

    scripts/test-web-console.py [--out test-output/web-console] [--dir target/web]
                                [--cases phone,desktop,row] [--software] [--python PYTHON]

Playwright (the venv of `make deps-webkit`) on target/web/ (`make web`),
the pinned Chromium with the WebGL 2 build, at 390 x 844 (a phone, touch)
and 1280 x 800 (desktop, touch forced on). For each size:

  ride      the top-left row has the third button (right of the menu and the
            eye, 44 px or more, in the safe area); a real touch on it opens
            the page's log, its text starts below the row, a second touch on
            the button closes it;
  start     the preview's start page has the "Open console" box (finger-sized
            label, off by default); ticking it puts log=1 in the ride links and
            is kept over a reload (localStorage); a ride opened from the link
            shows the log from the first moment, with a close button of its
            own until the app draws its row.

The case "row" (phones, Chromium with touch, pixel ratio 2 and 3): the log's
buttons stand in the app's row – measured against window.ocw.steer() – at
320 to 430 px width, upright and sideways, for both hands, at HUD sizes 75
to 150 %, with a notch and without: one line, right of (left of) the console
button, the row's height, line width and corners, inside the safe area, over
none of the HUD's boxes, the row at the same place open and closed; each
button does its work by touch; the text hidden leaves only the row; the open
menu; the hidden controls; an app that stops answering; a crash. The page's
Devices button (spec 3.2.3 *The Devices button in the row*) has the slot after
the console button while the log is closed: the same size and lines, a name,
over none of the HUD's boxes – the status box, the chevrons, the junction's
arrows, the navi; a touch opens and closes its panel, and the panel's
+ Trainer asks for the Bluetooth chooser inside the rider's touch (a made-up
navigator.bluetooth looks at navigator.userActivation).

Pictures: OUT/web-console-<time>-<case>-{row,panel,start}.png.
Exits 0 when every check passed, 2 without Playwright.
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
from web_browser import MUTE_FLAGS, mute_browser  # noqa: E402  (no sound: spec 11.4)

VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
CONFIG = json.dumps({
    "channel": "preview", "worlds": "worlds/", "server": "", "voice": "", "signin": "",
    "build": "test-web-console",
    "start": [{"title": "Hills (test route)", "text": "A test loop.", "query": "route=hills"}],
})
CASES = {
    "phone": ((390, 844), True, "Ada Rider"),
    "desktop": ((1280, 800), False, "Bea Climber"),
}
NOTCH, SIDE, NONE = (59, 0, 34, 0), (0, 59, 21, 59), (0, 0, 0, 0)
# The case "row": (insets, pixel ratio, [(size, HUD %, hand)]).
ROWS = [
    (NONE, 2, [((320, 568), 100, "right"), ((360, 640), 100, "right"), ((375, 667), 100, "right"),
               ((402, 700), 100, "right"), ((402, 700), 75, "right"), ((402, 700), 150, "right"),
               ((402, 700), 100, "left"), ((360, 640), 100, "left"), ((667, 375), 100, "right"),
               ((667, 375), 100, "left"), ((568, 320), 100, "right")]),
    (NOTCH, 3, [((390, 844), 100, "right"), ((402, 874), 100, "right"), ((430, 932), 100, "right"),
                ((430, 932), 100, "left")]),
    (SIDE, 3, [((874, 402), 100, "right"), ((874, 402), 150, "right"), ((932, 430), 100, "left")]),
]
# The page's line over the ride: its box, and whether the map's credit is all
# there: its text inside the line's box and the window, on one line.
PREVIEW_LINE = """() => { const bar = document.getElementById('ocw-preview-bar'), osm = bar.querySelector('.osm');
  osm.hidden = false;
  const rect = (e) => { const r = e.getBoundingClientRect(); return [r.left, r.top, r.right, r.bottom]; };
  const range = document.createRange(); range.selectNodeContents(osm.querySelector('span'));
  return {box: rect(bar), credit: rect(range), text: osm.querySelector('span').textContent,
    lead: !bar.querySelector('.lead').hidden, cut: bar.scrollWidth > bar.clientWidth || bar.scrollHeight > bar.clientHeight}; }"""
# The page's Devices button, its panel, and a made-up Web Bluetooth that
# notes whether the chooser was asked for inside a touch or a click.
DEVICES_BUTTON = """() => { const b = document.getElementById('ocw-devices-show'), c = getComputedStyle(b);
  if (b.hidden || c.display === 'none' || c.visibility === 'hidden') return null;
  const r = b.getBoundingClientRect(), e = document.elementFromPoint((r.left + r.right) / 2, (r.top + r.bottom) / 2);
  return {at: [r.left, r.top, r.right, r.bottom], label: b.getAttribute('aria-label'), text: b.innerText.trim(),
    icon: b.querySelector('svg').getClientRects().length > 0, hit: !!e && b.contains(e), opacity: c.opacity,
    expanded: b.getAttribute('aria-expanded'), border: parseFloat((c.boxShadow.match(/([\\d.]+)px inset/) || [])[1]),
    radius: parseFloat(c.borderTopLeftRadius)}; }"""
FAKE_BLUETOOTH = """window.__chooser = []; Object.defineProperty(navigator, 'bluetooth', {configurable: true, value: {
  getAvailability: () => Promise.resolve(true), addEventListener() {}, removeEventListener() {},
  requestDevice: () => { __chooser.push(navigator.userActivation.isActive);
    return Promise.reject(new DOMException('User cancelled the requestDevice() chooser.', 'NotFoundError')); }}});"""
# The log's buttons as the page draws them.
LOG_BUTTONS = """() => { const p = document.getElementById('ocw-log');
  const box = (e) => { const r = e.getBoundingClientRect(); return [r.left, r.top, r.right, r.bottom]; };
  const shown = (e) => !!e && e.getClientRects().length > 0;
  const bs = [...p.querySelectorAll('.bar button')].filter(shown);
  const t = p.querySelector('.box'), c = getComputedStyle(t);
  return {names: bs.map((b) => b.dataset.log), at: bs.map(box), labels: bs.map((b) => b.getAttribute('aria-label')),
    titles: bs.map((b) => b.title), text: bs.map((b) => b.textContent.trim()).join(''),
    border: bs.map((b) => parseFloat(getComputedStyle(b).boxShadow.match(/([\\d.]+)px inset/)[1])),
    radius: bs.map((b) => parseFloat(getComputedStyle(b).borderTopLeftRadius)),
    hit: bs.map((b) => { const r = b.getBoundingClientRect();
      const e = document.elementFromPoint((r.left + r.right) / 2, (r.top + r.bottom) / 2); return !!e && b.contains(e); }),
    box: box(t), band: c.backgroundColor, body: shown(p.querySelector('.body')),
    note: p.querySelector('.note').textContent, size: [innerWidth, innerHeight]}; }"""


def overlap(a, b):
    """Two boxes [x0, y0, x1, y1] share more than half a pixel."""
    return (min(a[2], b[2]) - max(a[0], b[0]) > 0.5 and min(a[3], b[3]) - max(a[1], b[1]) > 0.5)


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


def corners(r):
    """[left, top, width, height] as [left, top, right, bottom]."""
    return r and [r[0], r[1], r[0] + r[2], r[1] + r[3]]


def row_case(browser, root, base, check, lines, shots):
    """The log's buttons in the app's row (see the top)."""
    for insets, ratio, sizes in ROWS:
        (w, h), _, _ = sizes[0]
        ctx = browser.new_context(viewport={"width": w, "height": h}, device_scale_factor=ratio,
                                  is_mobile=True, has_touch=True, accept_downloads=True)
        try:
            ctx.grant_permissions(["clipboard-read", "clipboard-write"], origin=root.rstrip("/"))
            ctx.route("**/config.json", lambda route: route.fulfill(
                status=200, content_type="application/json", body=CONFIG))
            # Headless Chromium has no share sheet: a made-up one.
            ctx.add_init_script("window.__shared = []; Object.defineProperty(navigator, 'share', {configurable: true,"
                                " value: (d) => { __shared.push(d.title); return Promise.resolve(); }});"
                                " try { for (const k of ['fullscreen', 'turn']) localStorage.setItem('ocw.tip.' + k, '1'); }"
                                " catch (e) {}")
            ctx.add_init_script(FAKE_BLUETOOTH)
            pg = ctx.new_page()
            pg.on("console", lambda m: lines.append(f"[row] {m.type}: {m.text[:300]}"))
            pg.on("pageerror", lambda e: lines.append(f"[row] PAGEERROR {e}"))
            cdp = ctx.new_cdp_session(pg)
            safe = "&safe-insets=" + ",".join(map(str, insets)) if any(insets) else ""
            pg.goto(f"{root}?route=hills&bots=1&touch=on&gpu=webgl2&quality=low&name=Cleo%20Pedal{safe}")
            pg.wait_for_function("() => window.ocwGpu && document.getElementById('ocw-status').hidden"
                                 " && window.ocwFrames > 20 && window.ocw && window.ocw.steer"
                                 " && JSON.parse(window.ocw.steer() || '{}').riding", timeout=180000)
            pg.wait_for_timeout(2500)
            pg.evaluate("(() => { const p = document.getElementById('ocw-devices');"
                        " if (p && !p.hidden) document.getElementById('ocw-devices-hide').click(); })()")

            def ask(what, pg=pg):
                return json.loads(pg.evaluate(f"window.ocw.{what}()") or "{}")

            def state(pg=pg):
                return json.loads(pg.evaluate("window.ocwLog.state()"))

            def tap(r, wait=500, pg=pg, cdp=cdp):
                pt = [{"x": (r[0] + r[2]) / 2, "y": (r[1] + r[3]) / 2, "id": 1}]
                cdp.send("Input.dispatchTouchEvent", {"type": "touchStart", "touchPoints": pt})
                pg.wait_for_timeout(60)
                cdp.send("Input.dispatchTouchEvent", {"type": "touchEnd", "touchPoints": []})
                pg.wait_for_timeout(wait)

            def row(pg=pg):
                st = ask("steer")
                return [st.get(k) for k in ("menu_button", "hide_button", "console_button")]

            def button(name, pg=pg):
                b = pg.evaluate(LOG_BUTTONS)
                return b["at"][b["names"].index(name)]

            pg.evaluate("window.ocw.console('dev.hud_credit Weather: DWD, MET Norway, CC BY 4.0')")
            pg.evaluate("window.ocw.console('voice.echo on')")
            pg.evaluate(PREVIEW_LINE)
            for (w, h), hud, hand in sizes:
                case = f"{w}x{h}@{ratio} HUD {hud} % {hand}"
                pg.set_viewport_size({"width": w, "height": h})
                pg.evaluate(f"window.ocw.console('ui.scale {hud}'); window.ocw.console('set controls.touch_hand {hand}')")
                pg.wait_for_timeout(1500)
                before = row()
                if None in before:
                    check(f"{case}: the row shows", False, before)
                    continue
                boxes = ask("hudLayout")
                bar, echo = pg.evaluate(PREVIEW_LINE), corners(boxes.get("voice_box"))
                b, c = bar["box"], bar["credit"]
                check(f"{case}: the map's credit is there in full", bar["text"] == "© OpenStreetMap contributors"
                      and not bar["cut"] and c[0] >= b[0] and c[2] <= b[2] and c[1] >= b[1] and c[3] <= b[3]
                      and b[0] >= insets[3] and b[2] <= w - insets[1] and 0 < c[3] - c[1] < 24 and b[3] - b[1] < 30, bar)
                others = {"page's line": b, "navi": corners(ask("hudMap").get("rect")), "profile": corners(boxes.get("profile"))}
                check(f"{case}: the echo test's box is clear of the page's line, the navi and the profile",
                      echo and echo[0] >= 0 and echo[2] <= w and not [n for n, x in others.items() if x and overlap(echo, x)],
                      [echo, others])
                on = [k for k in ("top_panel", "top_right") if boxes.get(k) and any(
                    overlap(r, [boxes[k][0], boxes[k][1], boxes[k][0] + boxes[k][2], boxes[k][1] + boxes[k][3]])
                    for r in before)]
                check(f"{case}: the closed row is clear of the HUD", not on, [on, before, boxes.get("top_panel")])
                # The page's Devices button in the row's next slot.
                dev, con, k = pg.evaluate(DEVICES_BUTTON), before[2], boxes["ui_scale"]
                check(f"{case}: the Devices button shows in the row, an icon with a name",
                      dev and dev["icon"] and not dev["text"] and dev["label"] == "Devices: connect a trainer" and dev["hit"]
                      and dev["expanded"] == "false", dev)
                if dev:
                    d = dev["at"]
                    gap = con[0] - d[2] if hand == "left" else d[0] - con[2]
                    check(f"{case}: … the console button's size and lines, 8 px on",
                          abs(gap - 8) < 0.6 and all(abs(d[i] - con[i]) < 0.6 for i in (1, 3))
                          and abs((d[2] - d[0]) - (con[2] - con[0])) < 0.6 and abs(dev["border"] - 2 * k) < 0.1
                          and abs(dev["radius"] - 10 * k) < 0.1, [con, dev, k])
                    check(f"{case}: … inside the safe area", d[0] >= insets[3] + 11.5 and d[2] <= w - insets[1] - 11.5
                          and d[1] >= insets[0] and d[3] <= h - insets[2], d)
                    every = {n: corners(boxes.get(n)) for n in ("top_panel", "top_right", "touch_tip", "credit", "profile",
                                                                "junction_fan", "voice_box", "voice_panel")}
                    every.update({f"chevron {i}": corners(c) for i, c in enumerate(boxes.get("chevrons") or [])})
                    every["navi"] = corners(ask("hudMap").get("rect"))
                    # (At 150 % sideways the echo test's box reaches the row's
                    # own buttons too: not this button's fault.)
                    if every["voice_box"] and any(overlap(r, every["voice_box"]) for r in before):
                        del every["voice_box"]
                    on = [n for n, x in every.items() if x and overlap(d, x)]
                    check(f"{case}: … over none of the HUD's boxes", not on, [on, d, every])
                tap(before[2])
                pg.wait_for_timeout(600)
                check(f"{case}: the row stays where it is when the log opens", state()["shown"] and row() == before,
                      [before, row()])
                check(f"{case}: with the log open its buttons have the Devices button's place",
                      pg.evaluate(DEVICES_BUTTON) is None)
                b, hl = pg.evaluate(LOG_BUTTONS), ask("hudLayout")
                con, at, k = before[2], b["at"], hl["ui_scale"]
                left = hand == "left"
                want = ["copy", "share", "download", "clear", "size"]
                if w < 390 and h > w:
                    want.remove("download")
                if w < 360:
                    want.remove("copy")
                check(f"{case}: the buttons, in order", b["names"] == want, b["names"])
                check(f"{case}: one line with the row, as high as it", all(
                    abs(r[1] - con[1]) < 0.6 and abs(r[3] - con[3]) < 0.6 for r in at), [con, at[0]])
                gap = con[0] - at[0][2] if left else at[0][0] - con[2]
                gaps = [(at[i][0] - at[i + 1][2]) if left else (at[i + 1][0] - at[i][2]) for i in range(len(at) - 1)]
                check(f"{case}: beside the console button, 8 px on", abs(gap - 8) < 0.6, gap)
                check(f"{case}: 4 to 8 px apart, 36 to 48 px wide", all(3.9 <= g <= 8.1 for g in gaps)
                      and all(35.9 <= r[2] - r[0] <= 48.1 for r in at), [gaps, at[0][2] - at[0][0]])
                check(f"{case}: inside the safe area", all(
                    r[0] >= insets[3] + 11.5 and r[2] <= w - insets[1] - 11.5 and r[1] >= insets[0]
                    and r[3] <= h - insets[2] for r in at), at)
                check(f"{case}: the row's lines and corners", all(abs(x - 2 * k) < 0.1 for x in b["border"])
                      and all(abs(x - 10 * k) < 0.1 for x in b["radius"]), [k, b["border"], b["radius"]])
                on = []
                every = [(n, hl.get(n)) for n in ("top_panel", "top_right", "touch_tip", "credit")]
                every += [(f"chevron {i}", c) for i, c in enumerate(hl.get("chevrons") or [])]
                every += [(f"line {i}", c) for i, c in enumerate(hl.get("top_right_lines") or [])]
                for n, x in every:
                    if x and n != "top_right" and any(overlap(r, [x[0], x[1], x[0] + x[2], x[1] + x[3]]) for r in at):
                        on.append(n)
                check(f"{case}: over none of the HUD's boxes", not on, [on, every])
                check(f"{case}: every button takes the touch, has a name and a tooltip, no words", all(b["hit"])
                      and all(b["labels"]) and b["labels"] == b["titles"] and not b["text"], b["labels"])
                panel = hl.get("top_panel")
                check(f"{case}: the text starts below the row and leaves the bike computer in sight",
                      b["body"] and b["box"][1] >= con[3] and not (panel and overlap(b["box"], [
                          panel[0], panel[1], panel[0] + panel[2], panel[1] + panel[3]])) and b["box"][3] <= h, [b["box"], panel])
                if panel and hl.get("credit"):
                    c = hl["credit"]
                    check(f"{case}: the weather's credit is inside the top panel",
                          c[1] + c[3] <= panel[1] + panel[3] + 0.5, [c, panel])
                tap(button("size"))
                b = pg.evaluate(LOG_BUTTONS)
                check(f"{case}: the text hidden, only the row is left", not b["body"] and b["band"] == "rgba(0, 0, 0, 0)"
                      and b["names"] == want and state()["size"] == "bar" and b["at"] == at, b)
                tap(button("size"))
                tap(before[2])
                check(f"{case}: the console button closes the log", not state()["shown"] and row() == before, row())
                back = pg.evaluate(DEVICES_BUTTON)
                check(f"{case}: … and the Devices button is back", bool(dev and back) and back["at"] == dev["at"], back)
            # Every button by touch, on the last size.
            case = f"{w}x{h}"

            def panel(pg=pg):
                return json.loads(pg.evaluate("window.ocwDevicesPanel()"))

            line = ask("steer").get("line_m")
            tap(pg.evaluate(DEVICES_BUTTON)["at"], 700)
            dev = pg.evaluate(DEVICES_BUTTON)
            check(f"{case}: a touch on the Devices button opens its panel and does not steer", panel()["expanded"]
                  and dev and dev["expanded"] == "true" and ask("steer").get("line_m") == line, [panel(), dev])
            path = f"{base}-{case}-devices.png"
            pg.screenshot(path=path)
            shots.append(path)
            n = pg.evaluate("__chooser.length")
            tap(pg.evaluate("(() => { const r = document.querySelector('#ocw-devices button[data-kind=trainer]')"
                            ".getBoundingClientRect(); return [r.left, r.top, r.right, r.bottom]; })()"), 700)
            asked = pg.evaluate("__chooser")
            check(f"{case}: + Trainer asks for the Bluetooth chooser inside the rider's touch",
                  len(asked) == n + 1 and asked[-1] is True, asked)
            tap(pg.evaluate(DEVICES_BUTTON)["at"], 700)
            check(f"{case}: a second touch closes the panel, the button stays", panel()["collapsed"]
                  and pg.evaluate(DEVICES_BUTTON)["at"] == dev["at"], panel())
            tap(row()[2])
            tap(button("copy"), 900)
            clip = pg.evaluate("navigator.clipboard.readText()")
            check(f"{case}: copy copies and says so", "user agent:" in clip
                  and pg.evaluate(LOG_BUTTONS)["note"].startswith("Copied"), pg.evaluate(LOG_BUTTONS)["note"])
            tap(button("share"), 900)
            check(f"{case}: share opens the share sheet and says so", pg.evaluate("__shared.length") == 1
                  and pg.evaluate(LOG_BUTTONS)["note"] == "Shared.", pg.evaluate(LOG_BUTTONS)["note"])
            if "download" in pg.evaluate(LOG_BUTTONS)["names"]:
                with pg.expect_download(predicate=lambda d: d.suggested_filename.endswith(".txt"), timeout=15000) as dl:
                    tap(button("download"))
                check(f"{case}: download gives a file", dl.value.suggested_filename.startswith("ocw-log-"))
            n = state()["lines"]
            tap(button("clear"))
            check(f"{case}: clear empties the log and says so", state()["lines"] < n
                  and pg.evaluate(LOG_BUTTONS)["note"] == "Cleared.", [n, state()["lines"]])
            # A touch between two buttons does not reach the ride.
            line = ask("steer").get("line_m")
            r = pg.evaluate(LOG_BUTTONS)["at"]
            a, z = sorted((r[0], r[1]))
            tap([a[2], a[1], z[0], a[3]])
            check(f"{case}: a touch between two buttons does not steer", ask("steer").get("line_m") == line)
            # The ride's menu: only its button; the log comes back after it.
            menu = row()[0]
            tap(menu, 1200)
            check(f"{case}: over the open menu the log steps aside", ask("menu").get("open") and not pg.evaluate(
                LOG_BUTTONS)["names"] and state()["shown"], state())
            check(f"{case}: … and there is no Devices button either", pg.evaluate(DEVICES_BUTTON) is None)
            path = f"{base}-{case}-menu.png"
            pg.screenshot(path=path)
            shots.append(path)
            tap(menu, 1200)
            check(f"{case}: … and is back after it", not ask("menu").get("open") and pg.evaluate(LOG_BUTTONS)["body"])
            # The eye: the controls hidden, the row and the log stay.
            tap(row()[1], 900)
            check(f"{case}: with the controls hidden the log stays", ask("steer").get("controls_hidden")
                  and len(pg.evaluate(LOG_BUTTONS)["names"]) >= 4)
            tap(row()[1], 900)
            # … so does the Devices button, with the log closed.
            tap(row()[2])
            tap(row()[1], 900)
            dev, con = pg.evaluate(DEVICES_BUTTON), row()[2]
            check(f"{case}: with the controls hidden the Devices button stays in the row", ask("steer").get(
                "controls_hidden") and dev and dev["opacity"] == "1" and abs(dev["at"][1] - con[1]) < 0.6, [dev, con])
            tap(row()[1], 900)
            tap(row()[2])
            # Turned while it is open: the buttons go with the row.
            pg.set_viewport_size({"width": h, "height": w})
            pg.wait_for_timeout(1500)
            b, con = pg.evaluate(LOG_BUTTONS), row()[2]
            check(f"{case}: turned with the log open", state()["in_row"] and abs(b["at"][0][1] - con[1]) < 0.6
                  and min(abs(b["at"][0][0] - con[2]), abs(con[0] - b["at"][0][2])) < 8.6, [con, b["at"]])
            pg.set_viewport_size({"width": w, "height": h})
            pg.wait_for_timeout(1500)
            # The app stops answering: the row stays, with a close button.
            pg.evaluate("(() => { const l = window.ocwLog; window.__was = [l.alive, l.reserve];"
                        " l.alive = l.reserve = () => {}; })()")
            pg.wait_for_timeout(5000)
            b = pg.evaluate(LOG_BUTTONS)
            check(f"{case}: an app that hangs: a close button in the row", "close" in b["names"] and "size" in b["names"]
                  and state()["app_gone"] and all(b["hit"]) and abs(b["at"][0][1] - row()[2][1]) < 0.6
                  and all(insets[3] <= r[0] and r[2] <= w - insets[1] for r in b["at"]), b)
            path = f"{base}-{case}-hangs.png"
            pg.screenshot(path=path)
            shots.append(path)
            tap(button("close"))
            check(f"{case}: it closes the log", not state()["shown"])
            pg.evaluate("(() => { [window.ocwLog.alive, window.ocwLog.reserve] = window.__was; })()")
            pg.wait_for_timeout(700)
            # A crash: the panel's "Show log" puts the log in its place.
            pg.evaluate("console.error('panicked at made-up/test.rs:1: a made-up crash')")
            pg.wait_for_selector("#ocw-crash:not([hidden])", timeout=5000)
            pg.click("#ocw-crash button[data-crash=show-log]")
            pg.wait_for_timeout(300)
            check(f"{case}: the crash panel's log: its buttons are free", all(pg.evaluate(LOG_BUTTONS)["hit"])
                  and pg.evaluate("document.getElementById('ocw-crash').hidden"))
            pg.evaluate("window.ocwLog.hide()")
            check(f"{case}: closed, the crash panel is back", pg.evaluate("!document.getElementById('ocw-crash').hidden"))
        finally:
            ctx.close()


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/web-console")
    p.add_argument("--cases", default=",".join([*CASES, "row"]))
    p.add_argument("--software", action="store_true", help="Chromium's WebGL 2 on SwiftShader")
    p.add_argument("--python", default=None)
    a = p.parse_args()
    if not in_venv():
        py = a.python or os.path.join(VENV, "bin", "python")
        if not os.path.exists(py):
            print("test-web-console: no Playwright here – run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    from playwright.sync_api import sync_playwright

    ws = load("web_serve", "web-serve.py")
    missing = ws.missing_build(a.dir, ["ocw-log.js", "ocw-gpu.js", "ocw_web_webgl2_bg.wasm"])
    if missing:
        sys.exit(missing)
    os.makedirs(a.out, exist_ok=True)
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    base = os.path.join(a.out, "web-console-" + stamp)
    httpd = ws.server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    root = f"http://127.0.0.1:{httpd.server_address[1]}/"
    checks, lines, shots = [], [], []
    t0 = time.time()
    summary = {"ok": False}

    def check(name, ok, detail=""):
        checks.append({"check": name, "ok": bool(ok), "detail": str(detail)[:600]})
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {str(detail)[:200]}", flush=True)

    web_browser = load("web_browser", "web_browser.py")
    with sync_playwright() as pw:
        exe = web_browser.find()
        args = ["--ignore-gpu-blocklist", "--disable-features=WebGPU,WebGPUService",
                "--disable-blink-features=WebGPU", "--no-proxy-server", "--password-store=basic"]
        args += (["--use-angle=swiftshader", "--enable-unsafe-swiftshader"] if a.software
                 else ["--enable-features=Vulkan", "--use-angle=vulkan"])
        browser = mute_browser(pw.chromium.launch(executable_path=exe, args=[*args, *MUTE_FLAGS]))
        summary["browser"] = browser.version
        for case in a.cases.split(","):
            if case == "row":
                try:
                    row_case(browser, root, base, check, lines, shots)
                except Exception as e:  # noqa: BLE001
                    summary.setdefault("errors", []).append(f"{case}: {e!r}")
                    check(f"{case}: the run finished", False, repr(e))
                continue
            (w, h), mobile, name = CASES[case]
            try:
                ctx = browser.new_context(viewport={"width": w, "height": h}, device_scale_factor=1,
                                          is_mobile=mobile, has_touch=True)
                ctx.route("**/config.json", lambda route: route.fulfill(
                    status=200, content_type="application/json", body=CONFIG))
                pg = ctx.new_page()
                pg.on("console", lambda m, case=case: lines.append(f"[{case}] {time.time() - t0:7.2f} s  {m.type}: {m.text[:400]}"))
                pg.on("pageerror", lambda e, case=case: lines.append(f"[{case}] PAGEERROR {e}"))
                cdp = ctx.new_cdp_session(pg)

                def shot(what, pg=pg, case=case):
                    path = f"{base}-{case}-{what}.png"
                    pg.screenshot(path=path)
                    shots.append(path)

                def tap(x, y, pg=pg, cdp=cdp):
                    pt = [{"x": x, "y": y, "id": 1}]
                    cdp.send("Input.dispatchTouchEvent", {"type": "touchStart", "touchPoints": pt})
                    pg.wait_for_timeout(60)
                    cdp.send("Input.dispatchTouchEvent", {"type": "touchEnd", "touchPoints": []})
                    pg.wait_for_timeout(500)

                def log_state(pg=pg):
                    return json.loads(pg.evaluate("window.ocwLog.state()"))

                def steer(pg=pg):
                    return json.loads(pg.evaluate("window.ocw.steer()") or "{}")

                def wait_ride(pg=pg):
                    pg.wait_for_function("() => window.ocwGpu && document.getElementById('ocw-status').hidden"
                                         " && window.ocwFrames > 20 && window.ocw && window.ocw.steer"
                                         " && JSON.parse(window.ocw.steer() || '{}').riding", timeout=180000)
                    pg.wait_for_timeout(2500)

                # The start page and its box.
                pg.goto(root)
                pg.wait_for_selector("#ocw-start:not([hidden])", timeout=30000)
                box = pg.evaluate("(() => { const i = document.getElementById('ocw-start-console');"
                                  " const r = i.closest('label').getBoundingClientRect();"
                                  " return {ticked: i.checked, h: r.height, text: i.closest('label').textContent.trim()}; })()")
                check(f"{case}: the start page has an 'Open console' box, off at first, finger-sized",
                      box["text"].startswith("Open console") and not box["ticked"] and box["h"] >= 44, box)
                href = pg.evaluate("document.querySelector('#ocw-start a.ride').getAttribute('href')")
                check(f"{case}: unticked, the ride link has no log=1", "log=1" not in href, href)
                pg.click("#ocw-start-console")
                href = pg.evaluate("document.querySelector('#ocw-start a.ride').getAttribute('href')")
                check(f"{case}: ticked, the ride link carries log=1", "log=1" in href, href)
                shot("start")
                pg.reload()
                pg.wait_for_selector("#ocw-start:not([hidden])", timeout=30000)
                check(f"{case}: the box stays ticked after a reload (localStorage)",
                      pg.evaluate("document.getElementById('ocw-start-console').checked") is True)

                # A ride opened with it ticked: the panel from the first moment.
                ride = (f"?route=hills&bots=1&touch=on&gpu=webgl2&quality=low&log=1&name={name.replace(' ', '%20')}")
                pg.goto(root + ride)
                pg.wait_for_selector("#ocw-log:not([hidden])", timeout=15000)
                early = log_state()
                check(f"{case}: the ride opened with the box ticked shows the log before the app started",
                      early["shown"] and early["built"], early)
                b = pg.evaluate(LOG_BUTTONS)
                if not log_state()["in_row"]:
                    check(f"{case}: before the app's row the buttons are at the page's edge, with a close button",
                          "close" in b["names"] and all(b["hit"]) and b["at"][0][0] == 12 and b["at"][0][1] == 12
                          and b["at"][-1][2] <= w - 12 + 0.5 and all(r[3] - r[1] == 48 for r in b["at"]), b)
                    pg.click("#ocw-log button[data-log=size]")
                    check(f"{case}: … and they work", not pg.evaluate(LOG_BUTTONS)["body"])
                    # (Not a mouse click: the app starts meanwhile and
                    # takes the buttons into its row, away from the click.)
                    pg.evaluate("document.querySelector('#ocw-log button[data-log=size]').click()")
                    shot("early")
                else:
                    check(f"{case}: the log was seen before the app's row", False, "the app was faster than the test")
                wait_ride()
                check(f"{case}: the log is still open in the ride, in the app's row, without a close button",
                      log_state()["shown"] and log_state()["in_row"]
                      and "close" not in pg.evaluate(LOG_BUTTONS)["names"], log_state())
                pg.evaluate("window.ocwLog.hide()")
                pg.wait_for_timeout(600)
                pg.evaluate("sessionStorage.clear()")

                # A ride without it: the button row.
                pg.goto(root + ride.replace("&log=1", ""))
                wait_ride()
                st = steer()
                menu, eye, con = st.get("menu_button"), st.get("hide_button"), st.get("console_button")
                check(f"{case}: the row has a console button", con is not None, st.get("buttons"))
                if con is None:
                    shot("row")
                    ctx.close()
                    continue
                size = (con[2] - con[0], con[3] - con[1])
                check(f"{case}: it is right of the menu and the eye, on their row, 44 px or more",
                      con[0] > eye[2] > eye[0] > menu[2] > menu[0] and con[1] == eye[1] == menu[1]
                      and size[0] >= 44 and size[1] >= 44, [menu, eye, con])
                check(f"{case}: it is inside the window", con[2] <= w and con[3] <= h, con)
                check(f"{case}: the panel is not open at first", not log_state()["shown"])
                shot("row")
                cx, cy = (con[0] + con[2]) / 2, (con[1] + con[3]) / 2
                tap(cx, cy)
                s = log_state()
                check(f"{case}: a touch on it opens the log panel", s["shown"] and s["built"], s)
                pg.wait_for_timeout(600)
                top = pg.evaluate(LOG_BUTTONS)["box"][1]
                check(f"{case}: the log's text starts below the button row", top >= con[3] - 0.5, [top, con])
                shot("panel")
                st2 = steer()
                check(f"{case}: the button row stays where it was", st2.get("console_button") == con, st2.get("console_button"))
                tap(cx, cy)
                check(f"{case}: a second touch closes the panel", not log_state()["shown"], log_state())
                # Closed by the page (five taps on the version stamp): the
                # button knows.
                tap(cx, cy)
                pg.evaluate("window.ocwLog.hide()")
                pg.wait_for_timeout(600)
                tap(cx, cy)
                check(f"{case}: after the page closed it the button opens it again", log_state()["shown"], log_state())
                ctx.close()
            except Exception as e:  # noqa: BLE001
                summary.setdefault("errors", []).append(f"{case}: {e!r}")
                check(f"{case}: the run finished", False, repr(e))
        browser.close()
    summary["ok"] = bool(checks) and all(c["ok"] for c in checks)
    httpd.shutdown()
    summary["checks"] = checks
    summary["screenshots"] = shots
    with open(base + ".log", "w") as f:
        f.write("\n".join(lines) + "\n\n--- summary ---\n" + json.dumps(summary, indent=2) + "\n")
    with open(base + ".json", "w") as f:
        json.dump(summary, f, indent=2)
    failed = [c for c in checks if not c["ok"]]
    print(f"{len(checks) - len(failed)} of {len(checks)} checks passed; log: {base}.log")
    sys.exit(0 if summary["ok"] else 1)


if __name__ == "__main__":
    main()
