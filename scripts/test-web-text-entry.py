#!/usr/bin/env python3
"""The menu's text fields on a phone (spec 3.2.1 *Text fields*; 11.4).

    scripts/test-web-text-entry.py [--out test-output/web-text-entry] [--dir target/web]
                                   [--engine webkit|chromium] [--python PYTHON]

Playwright (`make deps-webkit`) on target/web/ (`make web`) as an iPhone in
portrait (390 x 844 at 3, touch emulation; WebKit, or Chromium as an
Android phone), the Hills ride on WebGL 2 at Low on the virtual trainer:

- World -> Where to ride: a tap on *Search places* starts typing and – in
  the same touch – focuses the page's text input (the phone raises its
  on-screen keyboard only then): its keyboard is a search keyboard
  (`inputmode=search`, `enterkeyhint=search`), the typed text reaches the
  field and searches;
- never stuck: a tap on *Back* while the field is typed into leaves it and
  goes back, the text kept (the iPhone report of 2026-12-19);
- in-place letters (the arrow keys, as a pad): ↑ / ↓ turn the cursor
  letter, → moves on – the half-typed place in its row with the hint
  under it –, Enter searches and the results show;
- no page error.

  OUT/web-text-entry-<time>-<engine>-<what>.png   the screenshots
  OUT/web-text-entry-<time>.json                  checks and console lines
Exit 0 only if every check passed.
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
from web_browser import MUTE_FLAGS, mute_browser  # noqa: E402  (no sound: spec 11.4)

HERE = os.path.dirname(os.path.abspath(__file__))
VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
CONFIG = json.dumps({"server": "", "voice": "", "signin": "", "build": "test-web-text-entry"})
IPHONE_UA = ("Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 "
             "(KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1")
ANDROID_UA = ("Mozilla/5.0 (Linux; Android 14; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) "
              "Chrome/131.0.0.0 Mobile Safari/537.36")
FAKE_GPU = """
if (!navigator.gpu) {
  Object.defineProperty(Navigator.prototype, "gpu", {get: () => ({
    requestAdapter: async () => ({features: new Set(), limits: {}}),
    getPreferredCanvasFormat: () => "bgra8unorm",
  }), configurable: true});
}
"""
# A finger on the canvas: pointer events (winit reads those; the menu's
# rows take a press and a release in different frames); the page focuses
# its text input on the touch pointer's lift (the on-screen keyboard's
# path; WebKit on Linux makes no TouchEvent).
POINTER_JS = """([type, x, y]) => {
  const c = document.getElementById('ocw-canvas');
  const up = type === 'pointerup';
  c.dispatchEvent(new PointerEvent(type, {pointerId: 41, pointerType: 'touch', isPrimary: true,
    clientX: x, clientY: y, screenX: x, screenY: y, bubbles: true, cancelable: true, composed: true,
    pressure: up ? 0 : 0.5, buttons: up ? 0 : 1, button: 0, width: 20, height: 20}));
  return '';
}"""
SIZE = (390, 844)
INSETS = (47, 0, 34, 0)
# A made-up rider; the bots around vary the looks in the picture.
NAME = "Fia Roller"


# The in-place alphabet (ocw_client::menu::inplace::TEXT).
TEXT = " abcdefghijklmnopqrstuvwxyz0123456789äöüßéèêëàâáçñóòôøíìîúùûåæœ-.,'/&@_:?=%#+!()~;"


def inplace_keys(word):
    """The key taps that type `word` (small letters and digits) in place:
    per letter one ↑ for the new letter (it starts at the previous letter,
    `a` at first), then the shorter way round to it, then →."""
    out, prev = [], "a"
    for ch in word.lower():
        d = (TEXT.index(ch) - TEXT.index(prev)) % len(TEXT)
        turn = ["Up"] * d if d <= len(TEXT) - d else ["Down"] * (len(TEXT) - d)
        out.append(["Up", *turn, "Right"])
        prev = ch
    return out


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


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/web-text-entry")
    p.add_argument("--engine", default="webkit", choices=["webkit", "chromium"])
    p.add_argument("--query", default="baden", help="what the search types")
    p.add_argument("--python", default=None)
    a = p.parse_args()
    if not in_venv():
        py = a.python or os.path.join(VENV, "bin", "python")
        if not os.path.exists(py):
            print("test-web-text-entry: no Playwright here – run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    from playwright.sync_api import sync_playwright

    ws = load("web_serve", "web-serve.py")
    missing = ws.missing_build(a.dir, ["ocw-gpu.js", "ocw_web_webgl2_bg.wasm"])
    if missing:
        sys.exit(missing)
    os.makedirs(a.out, exist_ok=True)
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    base = os.path.join(a.out, "web-text-entry-" + stamp)
    httpd = ws.server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    root = f"http://127.0.0.1:{httpd.server_address[1]}/"
    checks, lines, shots = [], [], []
    t0 = time.time()

    def check(name, ok, detail=""):
        checks.append({"check": name, "ok": bool(ok), "detail": str(detail)[:700]})
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {str(detail)[:220]}", flush=True)

    with sync_playwright() as pw:
        if a.engine == "webkit":
            browser = mute_browser(pw.webkit.launch())
            ua, dpr = IPHONE_UA, 3
        else:
            exe = load("web_browser", "web_browser.py").find()
            args = ["--ignore-gpu-blocklist", "--disable-features=WebGPU,WebGPUService",
                    "--disable-blink-features=WebGPU", "--no-proxy-server", "--password-store=basic",
                    "--use-angle=swiftshader", "--enable-unsafe-swiftshader"]
            browser = mute_browser(pw.chromium.launch(executable_path=exe, args=[*args, *MUTE_FLAGS]))
            ua, dpr = ANDROID_UA, 1
        w, h = SIZE
        ctx = browser.new_context(viewport={"width": w, "height": h}, screen={"width": w, "height": h},
                                  device_scale_factor=dpr, is_mobile=True, has_touch=True, user_agent=ua)
        ctx.add_init_script(FAKE_GPU)
        ctx.route("**/config.json", lambda route: route.fulfill(status=200, content_type="application/json", body=CONFIG))
        pg = ctx.new_page()
        errors = []
        pg.on("console", lambda m: lines.append(f"{time.time() - t0:7.2f} s  {m.type}: {m.text[:400]}"))
        pg.on("pageerror", lambda e: (lines.append(f"PAGEERROR {e}"), errors.append(str(e)[:300])))
        url = (root + f"?route=hills&bots=3&touch=on&gpu=webgl2&quality=low&name={NAME.replace(' ', '%20')}"
               + "&safe-insets=" + ",".join(str(v) for v in INSETS))

        def js(name):
            return json.loads(pg.evaluate(f"window.ocw.{name}()") or "{}")

        def console(line):
            pg.evaluate(f"window.ocw.console({json.dumps(line)})")

        def shot(what):
            path = f"{base}-{a.engine}-{what}.png"
            pg.screenshot(path=path)
            shots.append(path)

        def wait(cond, secs=20.0):
            end = time.time() + secs
            while time.time() < end:
                try:
                    v = cond()
                    if v:
                        return v
                except Exception:  # noqa: BLE001 - the page is still starting
                    pass
                pg.wait_for_timeout(200)
            return None

        def settled():
            """The menu once its boxes stay put (a search's results or the
            touch mode's rows can move them for a moment)."""
            m = js("menu")
            for _ in range(15):
                pg.wait_for_timeout(250)
                n = js("menu")
                if n.get("rows") == m.get("rows") and n.get("text") == m.get("text"):
                    return n
                m = n
            return m

        def tap_item(i):
            m = settled()
            r = (m.get("rows") or [None] * (i + 1))[i]
            if not r:
                return False
            x, y = r[0] + r[2] / 2, r[1] + r[3] / 2
            pg.evaluate(POINTER_JS, ["pointerdown", x, y])
            pg.wait_for_timeout(250)
            note = pg.evaluate(POINTER_JS, ["pointerup", x, y])
            if note:
                lines.append(note)
            pg.wait_for_timeout(500)
            return True

        def item(label):
            m = js("menu")
            return next((k for k, t in enumerate(m.get("items") or []) if t.strip().startswith(label)), None)

        pg.goto(url)
        rode = wait(lambda: js("steer").get("riding"), 120)
        check("the ride starts", rode)
        # Past the start cover (it takes the first touches).
        wait(lambda: any("start cover off" in l for l in lines), 30)
        pg.wait_for_timeout(1500)
        console("menu worlds")
        m = wait(lambda: (lambda m: m if m.get("open") and m.get("text_rows") and all(
            (m.get("rows") or [None])[i] for i in m["text_rows"]) else None)(js("menu")))
        check("Where to ride lists its search row as a text field", m and 0 in m.get("text_rows", []),
              m and {"items": m.get("items"), "text_rows": m.get("text_rows")})
        # A touch on the search row: typing and the page's input focused in
        # the touch's own handler (the on-screen keyboard's path). A first
        # touch on the page beside the menu (a page's first touch is its
        # touch mode's start).
        r0 = ((m or {}).get("rows") or [[0, 300, 0, 0]])[0]
        pg.evaluate(POINTER_JS, ["pointerdown", 8, r0[1] - 60])
        pg.wait_for_timeout(250)
        pg.evaluate(POINTER_JS, ["pointerup", 8, r0[1] - 60])
        pg.wait_for_timeout(800)
        tap_item((m or {}).get("text_rows", [0])[0])
        if not js("steer").get("typing"):
            lines.append("the first tap on the search row was lost: once more")
            tap_item((m or {}).get("text_rows", [0])[0])
        focused = pg.evaluate("document.activeElement && document.activeElement.id")
        st = js("steer")
        attrs = pg.evaluate("""(() => { const f = document.getElementById('ocw-type-input');
            return [f.getAttribute('inputmode'), f.getAttribute('enterkeyhint'), f.getAttribute('autocorrect'),
                    f.getAttribute('autocapitalize'), f.placeholder]; })()""")
        check("a tap on the search row starts typing and focuses the page's input at once",
              st.get("typing") and focused == "ocw-type-input" and not st.get("touch_arrows"),
              {"typing": st.get("typing"), "focused": focused, "arrows": st.get("touch_arrows")})
        check("… a search keyboard without autocorrect or capitals",
              attrs[0] == "search" and attrs[1] == "search" and attrs[2] == "off" and attrs[3] == "off"
              and "Search places" in attrs[4], attrs)
        pg.keyboard.type(a.query[:3], delay=60)
        pg.wait_for_timeout(800)
        m = js("menu")
        check("… the typed text reaches the field", any(f"{a.query[:3]}_" in t for t in m.get("items") or []),
              m.get("items"))
        shot("search-keyboard")
        # Never stuck: Back while typing goes back, the text kept.
        back = item("Back")
        tap_item(back if back is not None else len(m.get("items") or [1]) - 1)
        pg.wait_for_timeout(600)
        st, m = js("steer"), js("menu")
        check("a tap on Back while typing leaves the field and goes back",
              not st.get("typing") and m.get("title") != "Where to ride", {"typing": st.get("typing"), "title": m.get("title")})
        shot("after-back")
        # In-place letters (the arrows, as a pad or a keyboard without the
        # phone's keyboard): ↑ / ↓ turn the cursor letter, → moves on,
        # Enter searches.
        console("menu worlds")
        pg.wait_for_timeout(600)
        console("place.search")
        console("place.type")
        wait(lambda: js("steer").get("typing"))
        want = a.query[:1].upper() + a.query[1:]
        for n, keys in enumerate(inplace_keys(a.query)):
            for k in keys:
                console(f"key.tap {k}")
                pg.wait_for_timeout(120)
            if n == 2:
                pg.wait_for_timeout(500)
                m = js("menu")
                check("the arrows type in place: the half-typed name in the row, the hint under it",
                      any(t.endswith(f"Search places:  {want[:3]}_") for t in m.get("items") or [])
                      and "↑↓ letter" in (m.get("hint") or "") and not m.get("grid"),
                      {"items": (m.get("items") or [])[:3], "hint": m.get("hint")})
                shot("inplace-half-typed")
        pg.wait_for_timeout(1500)
        m = js("menu")
        check("… the whole place typed in place",
              any(t.endswith(f"Search places:  {want}_") for t in m.get("items") or []), m.get("items"))
        console("key.tap Enter")
        pg.wait_for_timeout(2500)
        st, m = js("steer"), js("menu")
        check("Enter ends the typing: the search kept, the results under it",
              not st.get("typing") and any(want in t for t in m.get("items") or []),
              {"typing": st.get("typing"), "items": m.get("items")})
        lines.append(f"results page: {m.get('items')} {m.get('text')}")
        shot("search-results")
        check("no page error", not errors, errors[:3])
        browser.close()
    summary = {"ok": all(c["ok"] for c in checks), "checks": checks, "shots": shots, "lines": lines[-300:]}
    with open(base + ".json", "w") as f:
        json.dump(summary, f, indent=1)
    print(json.dumps({"ok": summary["ok"], "shots": shots}, indent=1))
    sys.exit(0 if summary["ok"] else 1)


if __name__ == "__main__":
    main()
