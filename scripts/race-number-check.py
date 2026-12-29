#!/usr/bin/env python3
"""The race number changed with real input (spec 14 Phase 4, 4C *Race
number*; the bug of 2026-12-24 "start numbers cannot be changed"): the
workshop app (`make workshop-web`) in headless Chromium (muted, loopback
only, WebGL 2), a made-up rider, the jersey's page opened, and the
number changed as a rider would, by

- `touch`: taps on the row and the on-screen keys (an upright phone),
- `mouse`: clicks on the same, ‹ › of a row, the pointer moving between,
- `keys`: ↓ to the row, digits, Backspace, Delete, ← / →, Enter.

Every step looks at the saved rider (`window.ocw.state()`), the last one
after a reload of the page. On a build without the on-screen keys (before
the fix) the touch and mouse runs tap the row and report that nothing
changes.

    scripts/race-number-check.py --input touch --size 390x844 --label after

Pictures (one per file) and `index.md` rows go to OUT/. Needs Playwright
(`make deps-webkit`) and the pinned Chromium (scripts/web_browser.py).
Exits 0 when every check passed.
"""

import argparse
import datetime
import importlib.util
import json
import os
import subprocess
import sys
import threading

HERE = os.path.dirname(os.path.abspath(__file__))
VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
# Made-up riders (CLAUDE.md: vary the looks between runs).
LOOKS = {
    "touch": ("Iris Climber", "character --seeded 17", "kit.design --jersey #1565C0 --pattern chevrons"),
    "mouse": ("Emil Rouleur", "character --seeded 42", "kit.design --jersey #AD1457 --pattern sash"),
    "keys": ("Cleo Sprinter", "character --seeded 8", "kit.design --jersey #2E7D32 --pattern band"),
}


def in_venv():
    try:
        import playwright  # noqa: F401
        return True
    except ImportError:
        return False


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web-workshop")
    p.add_argument("--out", default="test-output/race-number")
    p.add_argument("--label", default="after", help="before / after: part of the file names")
    p.add_argument("--input", default="touch", choices=sorted(LOOKS))
    p.add_argument("--size", default=None, help="390x844 for touch, 1280x800 else")
    p.add_argument("--angle", default="swiftshader", help="ANGLE backend: swiftshader or vulkan")
    p.add_argument("--no-pictures", action="store_true", help="the checks only (a machine without a GPU)")
    p.add_argument("--python", default=None)
    a = p.parse_args()
    if not in_venv():
        py = a.python or os.path.join(VENV, "bin", "python")
        if not os.path.exists(py):
            print("race-number-check: no Playwright here – run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    from playwright.sync_api import sync_playwright
    sys.path.insert(0, HERE)
    import shot_check  # noqa: E402
    import workshop_scene_check as scene_check  # noqa: E402
    from web_browser import MUTE_FLAGS, mute_browser  # noqa: E402  (no sound: spec 11.4)

    ws = load("web_serve", "web-serve.py")
    missing = ws.missing_build(a.dir, ["ocw-gpu.js", "ocw_workshop_webgl2_bg.wasm"])
    if missing:
        sys.exit(missing)
    os.makedirs(a.out, exist_ok=True)
    stamp = datetime.datetime.now().strftime("%H%M%S")
    touch = a.input == "touch"
    size = a.size or ("390x844" if touch else "1280x800")
    w, h = (int(v) for v in size.split("x"))
    base = os.path.join(a.out, f"{stamp}-{a.label}-{a.input}-{size}")
    httpd = ws.server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    root = f"http://127.0.0.1:{httpd.server_address[1]}/"
    rows, lines, errors, checks = [], [], [], []
    web_browser = load("web_browser", "web_browser.py")
    args = ["--disable-features=WebGPU,WebGPUService", "--disable-blink-features=WebGPU",
            "--enable-features=Vulkan", f"--use-angle={a.angle}", "--enable-unsafe-swiftshader",
            "--ignore-gpu-blocklist",
            "--no-proxy-server", "--password-store=basic", "--use-fake-device-for-media-stream"]
    rider, character, kit = LOOKS[a.input]

    def check(name, ok, detail=""):
        checks.append((name, bool(ok)))
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {str(detail)[:300]}", flush=True)

    try:
        with sync_playwright() as pw:
            browser = mute_browser(pw.chromium.launch(executable_path=web_browser.find(), args=[*args, *MUTE_FLAGS]))
            ctx = browser.new_context(viewport={"width": w, "height": h}, is_mobile=touch, has_touch=touch)
            pg = ctx.new_page()
            pg.on("console", lambda m: lines.append(f"{m.type}: {m.text}"))
            pg.on("pageerror", lambda e: errors.append(str(e)))
            cdp = ctx.new_cdp_session(pg)

            def state():
                try:
                    return json.loads(pg.evaluate("() => window.ocw && window.ocw.state ? window.ocw.state() : '{}'") or "{}")
                except Exception:  # noqa: BLE001  (navigating)
                    return {}

            def wait(pred, seconds=6):
                for _ in range(int(seconds * 5)):
                    s = state()
                    try:
                        if pred(s):
                            return s
                    except (KeyError, TypeError):
                        pass
                    pg.wait_for_timeout(200)
                return state()

            def frames(n):
                """`n` frames of the page: software rendering makes one or two a second."""
                pg.evaluate("(n) => new Promise(r => { const f = () => n-- > 0 ? requestAnimationFrame(f) : r(); f(); })", n)

            def key(k):
                # (A typed number is kept once it rests for 3 s, which is a
                # few frames here.)
                pg.keyboard.press(k)
                frames(1)

            def console(line, settle=800):
                pg.evaluate("(l) => window.ocw.console(l)", line)
                frames(4)
                pg.wait_for_timeout(settle)

            def shot(what, caption):
                if a.no_pictures:
                    return
                f = f"{base}-{what}.jpg"
                pg.screenshot(path=f, type="jpeg", quality=88, timeout=180000)
                rows.append((os.path.basename(f), caption))
                print("picture:", f, flush=True)

            def saved():
                return (state().get("rider") or {}).get("race_number") or 0

            def press(name):
                """A tap or a click in the middle of the target `name`."""
                at = spot(name)
                if not at:
                    return False
                press_at(*at)
                return True

            def spot(name):
                targets = state().get("targets") or {}
                t = targets.get(name)
                if not t:
                    return None
                g = name.split(":")[1] if name.startswith("value:") else None
                less, more = targets.get(f"step:{g}:prev"), targets.get(f"step:{g}:next")
                if less and more:
                    # A value's row holds − and + too, and on a phone − is in
                    # its middle: the number stands between the two.
                    return ((less[0] + less[2] + more[0]) / 2, t[1] + t[3] / 2)
                return (t[0] + t[2] / 2, t[1] + t[3] / 2)

            def press_at(x, y):
                if touch:
                    # A finger: 120 ms on the glass, as on a phone.
                    cdp.send("Input.dispatchTouchEvent", {"type": "touchStart", "touchPoints": [{"x": x, "y": y}]})
                    pg.wait_for_timeout(120)
                    frames(3)
                    cdp.send("Input.dispatchTouchEvent", {"type": "touchEnd", "touchPoints": []})
                else:
                    # The pointer glides there over what lies between.
                    pg.mouse.move(x, y, steps=8)
                    frames(4)
                    pg.mouse.down()
                    frames(3)
                    pg.mouse.up()
                frames(8)

            def number_value(s):
                """The name of the race number's value ("value:4"), or None:
                the jersey page's targets with what they say."""
                page = s.get("page") or {}
                if page.get("title") != "Jersey":
                    return None
                names = page.get("targets") or {}
                # (The page's only value: the other is behind "More".)
                return next((n for n in names if n.startswith("value:")), None)

            def open_designer():
                for _ in range(300):
                    if str(state().get("view") or "").startswith(("Dress", "Mirror", "List", "Page")):
                        break
                    pg.wait_for_timeout(500)
                console("menu close", 300)
                console("workshop.dress torso jersey-designer", 1500)
                s = wait(lambda s: number_value(s) in s["targets"], 60)
                pg.wait_for_timeout(1500)
                return number_value(s)

            pg.goto(f"{root}?gpu=webgl2&auth=off&open=mirror")
            wait(lambda s: s.get("open"), 120)
            frames(5)
            console(f'riders.add "{rider}"')
            console(f'riders.select "{rider}"', 1500)
            console(character, 1000)
            console(kit, 1000)
            # A build before the fix takes no input for a rider made with
            # the workshop open until the page is loaded again.
            wait(lambda s: s["rider"]["name"] == rider and s["rider"].get("kit") in kit, 60)
            pg.wait_for_timeout(2000)
            pg.reload()
            wait(lambda s: s.get("open") and s["rider"]["name"] == rider, 120)
            i = open_designer()
            check("the jersey's page has the race number", bool(i), state().get("page"))
            if not i:
                sys.exit("race-number-check: the jersey's page did not open")
            if not a.no_pictures:
                # The page shows something at all, not only answers presses.
                empty = ["none seen"]
                for _ in range(40):
                    t = state().get("targets")
                    g = shot_check.decode_gray(pg.screenshot(type="jpeg", quality=92, timeout=180000))
                    if g and scene_check.cards(t):
                        empty = scene_check.empty_cards(g, t)
                        if not empty:
                            break
                    pg.wait_for_timeout(1500)
                check("every small picture shows something", not empty, empty)
            shot("1-open", f"{a.label}: the jersey's page as it opens, {rider}, no race number ({a.input}, {size})")

            if a.input == "keys":
                for k in ("4", "2", "7", "Backspace"):
                    key(k)
                s = state()
                check("4 2 7 Backspace previews 42", s.get("shown_number") == 42 and saved() == 0,
                      f"shown {s.get('shown_number')} saved {saved()}")
                shot("2-typed", f"{a.label}: 42 typed on the keyboard, a preview on the rider until Enter")
                key("Enter")
                wait(lambda s: s["rider"].get("race_number") == 42)
                check("Enter saves 42", saved() == 42, saved())
                key("ArrowRight")
                key("Enter")
                wait(lambda s: s["rider"].get("race_number") == 43)
                check("→ Enter saves 43", saved() == 43, saved())
                want = 43
            else:
                g = i.split(":")[1]
                press(i)
                has_keys = "key:4" in (state().get("targets") or {})
                if not has_keys:
                    # Before the fix: everything a pointer can press.
                    for _ in range(3):
                        press(i)
                    check(f"{a.input}: the race number can be changed", False,
                          f"no on-screen keys or steps; saved {saved()}, shown {state().get('shown_number')}")
                    shot("2-pressed", f"{a.label}: the race number row pressed four times ({a.input}): nothing changes")
                press("key:4")
                press("key:2")
                s = state()
                check("4 2 previews 42", s.get("shown_number") == 42 and saved() == 0,
                      f"shown {s.get('shown_number')} saved {saved()}")
                if has_keys:
                    shot("2-typed", f"{a.label}: 42 pressed on the on-screen keys ({a.input}), a preview until OK")
                press("key:ok")
                wait(lambda s: s["rider"].get("race_number") == 42)
                check("OK saves 42", saved() == 42, saved())
                # + shows the next one and keeps it once it rests.
                press(f"step:{g}:next")
                check("+ shows 43", state().get("shown_number") == 43,
                      f"shown {state().get('shown_number')} saved {saved()}")
                wait(lambda s: s["rider"].get("race_number") == 43)
                check("43 is kept", saved() == 43, saved())
                # One spot pressed again and again, as a rider does: + runs
                # on, a key types its digit twice – nothing moved away.
                at = spot(f"step:{g}:next")
                for _ in range(3):
                    if at:
                        press_at(*at)
                check("+ pressed three times on one spot shows 46", state().get("shown_number") == 46,
                      f"shown {state().get('shown_number')} saved {saved()}")
                shot("2b-stepped", f"{a.label}: + pressed three times on one spot ({a.input}): 46")
                wait(lambda s: s["rider"].get("race_number") == 46)
                press(i)
                at = spot("key:7")
                for _ in range(2):
                    if at:
                        press_at(*at)
                check("7 pressed twice on one spot shows 77",
                      state().get("shown_number") == 77 and saved() == 46,
                      f"shown {state().get('shown_number')} saved {saved()}")
                press("key:ok")
                wait(lambda s: s["rider"].get("race_number") == 77)
                check("OK saves 77", saved() == 77, saved())
                want = 77
            shot("3-saved", f"{a.label}: the jersey's page after the change, race number {saved() or 'none'}")
            console("workshop back", 600)
            pg.wait_for_timeout(2500)
            shot("4-back", f"{a.label}: {rider}'s back with race number {saved() or 'none'}")
            pg.reload()
            wait(lambda s: s.get("open") and s.get("rider"), 120)
            check("kept over a reload", saved() == want, saved())
            # Removed again.
            i = open_designer()
            if a.input == "keys":
                key("Delete")
                key("Enter")
            else:
                press(i)
                press("key:none")
                press("key:ok")
            wait(lambda s: not s["rider"].get("race_number"))
            check("none removes it", saved() == 0 and want != 0 and len([c for c in checks if not c[1]]) == 0, saved())
            check("no page errors", not errors, errors[:5])
            bad = scene_check.shader_errors(lines)
            check("no shader failed", not bad, bad[:3])
            browser.close()
    finally:
        httpd.shutdown()
    failed = [c for c, ok in checks if not ok]
    with open(base + ".log", "w") as f:
        f.write("\n".join(f"{'ok' if ok else 'FAIL'} {c}" for c, ok in checks) + "\n\n" + "\n".join(lines) + "\n")
    if a.no_pictures:
        print(f"{len(checks) - len(failed)} of {len(checks)} checks passed")
        sys.exit(0 if not failed else 1)
    index = os.path.join(a.out, "index.md")
    new = not os.path.exists(index)
    with open(index, "a") as f:
        if new:
            f.write("# The race number on the jersey's page (spec 14 Phase 4, 4C)\n\n"
                    "| Picture | What it shows |\n|---|---|\n")
        for pic, what in rows:
            f.write(f"| [{pic}]({pic}) | {what}; scripts/race-number-check.py |\n")
    print(f"{len(checks) - len(failed)} of {len(checks)} checks passed")
    sys.exit(0 if not failed else 1)


if __name__ == "__main__":
    main()
