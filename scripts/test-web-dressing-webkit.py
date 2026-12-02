#!/usr/bin/env python3
"""The dressing room on an iPhone's engine (spec 14 Phase 4, 4C *Dressing
room*, *Markers on their parts*; 9.2.1 P6; the user's iPhone, 2026-12-02:
"bug in the dressing room: when selecting something (hand/helmet/jersey,
etc) the app crashes on iphone. i cannot switch to the workshop from
there, how should that work? when the torso is rotated, the blue dots
stay in their place, but they have to rotate with the torso.").

    scripts/test-web-dressing-webkit.py [--out test-output/dressing-webkit]
                                        [--engines webkit,chromium]

Playwright (`make deps-webkit`) on target/web/ (`make web`) with
`ocw-server --auth-dev` (the accounts backend with its fake Google; the
made-up Ada Rider; nothing leaves 127.0.0.1): WebKit as an iPhone
(390 x 844 at 3, touch, the iPhone's user agent – the page takes WebGL 2
and its phone settings by itself, as on the user's iPhone) and, for
comparison, Chromium as an Android phone. In each:

 1. the account page, *Sign in with Google*, then the old *Dressing room*
    link (`?open=mirror`) → the backend's "Continue as" → the dressing
    room; the room is loaded behind it (the room's stations are there);
 2. every body marker tapped where it is drawn (head, face & eyes, torso,
    hands, legs, feet): no panic, no page error, the camera flies there
    and the picker opens with that part's items; Back closes it;
 3. the rider turned (a drag on the rider) and left standing for the
    idle animation: every drawn marker within a few px of its bone's
    projection (`window.ocw.workshop().bones`, the rendered skeleton's
    joints after the transform propagation);
 4. Back in the dressing room (a tap beside everything, Esc): the room,
    not the account page; the bike wall and the stand one tap away;
    the hint says how;
 5. `?open=workshop` → the room → a tap on the mirror's station → the
    dressing room, and its markers tapped again.

Screenshots of each step into OUT/<time>/ with an index.md; exits 0 when
every check passed.
"""

import argparse
import datetime
import importlib.util
import json
import math
import os
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
IPHONE_UA = ("Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 "
             "(KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1")
ANDROID_UA = ("Mozilla/5.0 (Linux; Android 14; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) "
              "Chrome/131.0.0.0 Mobile Safari/537.36")
# The body markers in `picker::Region::ALL` order.
REGIONS = ["Head", "Face & eyes", "Torso", "Hands", "Legs", "Feet"]
# What each region's picker may be titled (its first slot's items).
# A touch pointer on the canvas; a move carries itself as its coalesced
# event (winit reads those).
DRAG_JS = """([type, x, y]) => {
  const c = document.getElementById('ocw-canvas');
  const up = type === 'pointerup';
  const init = {pointerId: 7, pointerType: 'touch', isPrimary: true, clientX: x, clientY: y,
    screenX: x, screenY: y, bubbles: true, cancelable: true, composed: true,
    pressure: up ? 0 : 0.5, buttons: up ? 0 : 1, button: up || type === 'pointerdown' ? 0 : -1,
    width: 20, height: 20};
  if (type === 'pointermove') init.coalescedEvents = [new PointerEvent(type, init)];
  c.dispatchEvent(new PointerEvent(type, init));
}"""
PANIC = ("panicked at", "RuntimeError: unreachable", "unreachable executed", "Unreachable code")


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
    p.add_argument("--out", default="test-output/dressing-webkit")
    p.add_argument("--server", default="target/debug/ocw-server")
    p.add_argument("--engines", default="webkit")
    p.add_argument("--timeout", type=float, default=150.0)
    p.add_argument("--python", default=None)
    a = p.parse_args()
    if not in_venv():
        py = a.python or os.path.join(VENV, "bin", "python")
        if not os.path.exists(py):
            print("test-web-dressing-webkit: no Playwright here – run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    from playwright.sync_api import sync_playwright

    ws = load("web_serve", "web-serve.py")
    missing = ws.missing_build(a.dir, ["ocw-gpu.js", "ocw_web_webgl2_bg.wasm"])
    if missing:
        sys.exit(missing)
    out = os.path.join(a.out, datetime.datetime.now().strftime("%Y%m%d-%H%M%S"))
    os.makedirs(out, exist_ok=True)
    httpd = ws.server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    page_url = f"http://127.0.0.1:{httpd.server_address[1]}/"
    work = tempfile.mkdtemp(prefix="ocw-dressing-webkit-")
    info = os.path.join(work, "info.json")
    env = dict(os.environ, OCW_AUTH_DEV_MAIL_DIR=os.path.join(work, "mail"))
    os.makedirs(env["OCW_AUTH_DEV_MAIL_DIR"])
    srv_log = open(os.path.join(out, "server.log"), "w")
    server = subprocess.Popen([a.server, "--auth-dev", "127.0.0.1:0", "--auth-dev-web", page_url,
                               "--auth-info-file", info, "--bots", "0"],
                              stdout=srv_log, stderr=subprocess.STDOUT, env=env)
    for _ in range(300):
        if os.path.exists(info) and os.path.getsize(info) > 0:
            break
        time.sleep(0.1)
    issuer = json.load(open(info))["issuer"]
    account = issuer + "/account"
    ret = urllib.parse.quote(account, safe="")
    checks, lines, shots = [], [], []
    t0 = time.time()

    def check(name, ok, detail=""):
        checks.append({"check": name, "ok": bool(ok), "detail": str(detail)[:900]})
        lines.append(f"check {'ok ' if ok else 'FAIL'} {name}: {str(detail)[:400]}")
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {str(detail)[:260]}", flush=True)
        return ok

    def run(engine, browser):
        label = engine
        ua = IPHONE_UA if engine == "webkit" else ANDROID_UA
        dpr = 3 if engine == "webkit" else 1
        ctx = browser.new_context(viewport={"width": 390, "height": 844}, screen={"width": 390, "height": 844},
                                  device_scale_factor=dpr, is_mobile=True, has_touch=True, user_agent=ua)
        pg = ctx.new_page()
        errors, panics, gl_errors = [], [], []

        def on_console(m):
            text = m.text
            lines.append(f"[{label}] {time.time() - t0:7.2f} s  {m.type}: {text[:1500]}")
            # WebGL errors and the renderer's light limit (the BGRA targets
            # and the thumbnails' own lights of v8.06).
            if "WebGL: INVALID" in text or "directional lights of" in text:
                gl_errors.append(text[:300])
            if any(k in text for k in PANIC):
                panics.append(text[:1500])

        def on_error(e):
            lines.append(f"[{label}] PAGEERROR {e}")
            errors.append(str(e)[:600])
            if any(k in str(e) for k in PANIC):
                panics.append(str(e)[:1500])
        pg.on("console", on_console)
        pg.on("pageerror", on_error)
        pg.on("crash", lambda: panics.append("the page crashed (WebContent process)"))

        def text():
            try:
                return pg.evaluate("document.body ? document.body.innerText : ''") or ""
            except Exception:  # noqa: BLE001 – between documents
                return ""

        def wait(cond, timeout, step=300):
            end = time.time() + timeout
            while time.time() < end:
                try:
                    v = cond()
                except Exception:  # noqa: BLE001 – a navigation
                    v = None
                if v:
                    return v
                pg.wait_for_timeout(step)
            try:
                return cond()
            except Exception:  # noqa: BLE001
                return None

        def ws_json():
            try:
                raw = pg.evaluate("window.ocw && window.ocw.workshop ? window.ocw.workshop() : ''") or ""
                return json.loads(raw) if raw else {}
            except Exception:  # noqa: BLE001
                return {}

        def deep():
            try:
                raw = pg.evaluate("window.ocw && window.ocw.deepLink ? window.ocw.deepLink() : ''") or ""
                return json.loads(raw) if raw else {}
            except Exception:  # noqa: BLE001
                return {}

        def shot(name, what):
            path = os.path.join(out, f"{engine}-{name}.png")
            try:
                pg.screenshot(path=path)
                shots.append((os.path.basename(path), what))
            except Exception as e:  # noqa: BLE001
                lines.append(f"[{label}] screenshot {name}: {e!r}")

        def tap(x, y, wait_ms=400):
            pg.touchscreen.tap(x, y)
            pg.wait_for_timeout(wait_ms)

        def settled(timeout=8):
            """The camera at rest (the flight over)."""
            return wait(lambda: (lambda w: w.get("open") and not w.get("moving") and w)(ws_json()), timeout)

        def drawn(w):
            return {d["i"]: d["at"] for d in (w.get("drawn") or [])}

        def sign_in_and_open(url, what):
            pg.goto(url)
            at = wait(lambda: "Continue as" in text(), a.timeout)
            if at:
                try:
                    pg.click("button.primary", timeout=10000)
                except Exception as e:  # noqa: BLE001
                    lines.append(f"[{label}] continue: {e!r}")
            ok_ = wait(lambda: pg.url.startswith(page_url) and deep().get("phase") == "open"
                       and ws_json().get("open"), a.timeout)
            check(f"{label}: {what} opens signed in", ok_, deep())
            pg.wait_for_timeout(2500)
            settled(12)

        memory = []

        def wasm_mb():
            try:
                return round((pg.evaluate("window.ocw && window.ocw.wasmMemory ? window.ocw.wasmMemory() : 0")
                              or 0) / 1e6, 1)
            except Exception:  # noqa: BLE001
                return None

        def no_crash(what):
            return check(f"{label}: {what}: no panic, no page error", not panics and not errors,
                         (panics or errors)[:3])

        def select_regions(prefix):
            """Every body marker tapped where it is drawn: the picker opens
            with that part's items, no panic; Back closes it."""
            for i, region in enumerate(REGIONS):
                w = settled(8) or ws_json()
                d = drawn(w)
                if i not in d:
                    check(f"{label}: {prefix} {region}: its marker is drawn", False, {"drawn": d, "tabs": w.get("tabs")})
                    continue
                x, y = d[i]
                tap(x, y, 200)
                got = wait(lambda: (lambda w2: w2.get("picker") and not w2.get("moving") and w2)(ws_json()), 10)
                pg.wait_for_timeout(1200)
                w2 = ws_json()
                if not check(f"{label}: {prefix} {region}: a tap on its marker opens its picker",
                             bool(got) and w2.get("picker"),
                             {"tap": [round(x), round(y)], "picker": (w2.get("picker") or {}).get("title"),
                              "slot": (w2.get("tabs") or {}).get("slot"), "last_tap": w2.get("last_tap")}):
                    shot(f"{prefix}-{i}-{region.split()[0].lower()}-failed", f"{region}: the tap did not open")
                else:
                    shot(f"{prefix}-{i}-{region.split()[0].lower()}",
                         f"{region} selected on the phone ({engine}): the close-up and its picker, no crash")
                mem = wasm_mb()
                memory.append((f"{prefix} {region}", mem))
                lines.append(f"[{label}] memory after {prefix} {region}: wasm {mem} MB")
                if not no_crash(f"{prefix} {region} selected"):
                    return False
                # Back closes the picker (Esc: the keyboard's Back).
                pg.keyboard.press("Escape")
                closed = wait(lambda: (lambda w3: w3.get("open") and not w3.get("picker") and w3)(ws_json()), 6)
                check(f"{label}: {prefix} {region}: Back closes the picker, still in the dressing room",
                      closed and (closed.get("tabs") is not None), {"picker": (ws_json().get("picker") or {})})
                settled(8)
            return True

        try:
            # 1. Signed in with the fake Google (Ada Rider).
            pg.goto(account)
            wait(lambda: "Sign in with Google" in text(), 30)
            pg.evaluate("[...document.querySelectorAll('a[href]')].find(a => /Sign in with Google/.test(a.textContent)).click()")
            check(f"{label}: signed in on the account page", wait(lambda: "Signed in as" in text(), 30), pg.url)
            # The old Dressing room link (the live account page's, v8.05).
            sign_in_and_open(f"{page_url}?auth={issuer}&open=mirror&return={ret}", "the Dressing room link (?open=mirror)")
            w = ws_json()
            check(f"{label}: ?open=mirror lands in the dressing room", w.get("tabs") is not None and w.get("rider"),
                  {"hint": w.get("hint"), "arrival": w.get("arrival")})
            gpu = pg.evaluate("JSON.stringify(window.ocwGpu || null)")
            lines.append(f"[{label}] gpu: {gpu}")
            check(f"{label}: the renderer (as on the iPhone)", True, gpu)
            check(f"{label}: the touch hint says how to go back to the workshop",
                  "workshop" in (w.get("hint") or "").lower(), w.get("hint"))
            shot("01-dressing-room", "?open=mirror on the phone: the dressing room with its body markers")
            no_crash("the dressing room opened")
            # 2. Every body region selected by a tap on its marker.
            select_regions("mirror")
            # 3. The rider turned: the markers stay on their bones.
            w = settled(8) or ws_json()
            d = drawn(w)
            torso = d.get(2)
            if torso:
                x, y = torso
                # A drag across the rider turns it (the orbit): touch
                # pointers on the canvas, each move with itself as its
                # coalesced event (winit reads those).

                x0 = x - 60
                pg.evaluate(DRAG_JS, ["pointerdown", x0, y])
                for k in range(1, 15):
                    pg.wait_for_timeout(40)
                    pg.evaluate(DRAG_JS, ["pointermove", x0 + k * 10, y])
                pg.evaluate(DRAG_JS, ["pointerup", x0 + 140, y])
            pg.wait_for_timeout(2500)
            worst, samples = 0.0, 0
            for _ in range(6):
                w = ws_json()
                d = drawn(w)
                bones = w.get("bones") or []
                for i, at in d.items():
                    if i < len(bones) and bones[i]:
                        worst = max(worst, math.dist(at, bones[i]))
                        samples += 1
                pg.wait_for_timeout(500)
            check(f"{label}: the rider turned: the rider's yaw changed", abs(float(w.get("rider_yaw") or 0.0)) > 0.2,
                  w.get("rider_yaw"))
            check(f"{label}: the rider turned and idling: every marker within 6 px of its bone",
                  samples >= 12 and worst <= 6.0, {"worst_px": round(worst, 2), "samples": samples})
            shot("02-turned", "The rider turned in the dressing room: the markers on their body parts")
            select_regions("turned")
            # 4. From the dressing room to the room (not the account page):
            # the "‹ Workshop" at the left edge, Esc, a tap beside.
            def in_room():
                return wait(lambda: (lambda w4: w4.get("open") and w4.get("tabs") is None and not w4.get("moving")
                                     and w4)(ws_json()), 10)

            def slow_drag(x0, y0, dx):
                pg.evaluate(DRAG_JS, ["pointerdown", x0, y0])
                for k in range(1, 26):
                    pg.wait_for_timeout(40)
                    pg.evaluate(DRAG_JS, ["pointermove", x0 + k * dx / 25, y0])
                pg.evaluate(DRAG_JS, ["pointerup", x0 + dx, y0])
                pg.wait_for_timeout(600)

            def to_mirror(how):
                w = ws_json()
                st = next((s for s in (w.get("stations") or []) if (s.get("name") or "") == "Mirror"), None)
                # Upright, the overview may not show the mirror: the room
                # turned by a slow drag until it does.
                for dx in (-150, -150, -150, 300, 300, 300, 300):
                    if st and st.get("at"):
                        break
                    slow_drag(195 - dx / 2, 420, dx)
                    w = ws_json()
                    st = next((s for s in (w.get("stations") or []) if (s.get("name") or "") == "Mirror"), None)
                if st and st.get("at"):
                    tap(st["at"][0], st["at"][1], 300)
                else:
                    # Not in view: the keys' focus onto the mirror, Enter
                    # (the room's other way to choose a station).
                    lines.append(f"[{label}] {how}: the mirror not in view {w.get('stations')}: by the keys")
                    pg.evaluate("document.getElementById('ocw-canvas').focus()")
                    for k in ["ArrowRight"] * 6 + ["ArrowLeft"] * 8 + ["ArrowUp", "ArrowDown"]:
                        if ((ws_json().get("focus") or {}).get("name") or "") == "Mirror":
                            break
                        pg.keyboard.press(k)
                        pg.wait_for_timeout(250)
                    if not check(f"{label}: {how}: the mirror chosen in the room (a tap, else the keys)",
                                 ((ws_json().get("focus") or {}).get("name") or "") == "Mirror", ws_json().get("focus")):
                        return False
                    pg.keyboard.press("Enter")
                    pg.wait_for_timeout(300)
                # At the mirror's station a second tap dresses the rider.
                wait(lambda: not ws_json().get("moving"), 8)
                w = ws_json()
                if w.get("tabs") is None:
                    st = next((s for s in (w.get("stations") or []) if (s.get("name") or "") == "Mirror"), None)
                    if st and st.get("at"):
                        tap(st["at"][0], st["at"][1], 300)
                    else:
                        pg.keyboard.press("Enter")
                back = wait(lambda: (lambda w5: w5.get("tabs") is not None and not w5.get("moving") and w5)(ws_json()), 10)
                return check(f"{label}: {how}: a tap on the mirror: the dressing room again", back,
                             ws_json().get("arrival"))

            w = settled(8) or ws_json()
            button = next((t for t in (w.get("targets") or []) if t.get("name") == "workshop"), None)
            ok_button = check(f"{label}: ‹ Workshop shows at the left edge, vertically centred, 44 pt or taller",
                              button and button["rect"][0] <= 12 and 300 < button["rect"][1] + button["rect"][3] / 2 < 544
                              and button["rect"][3] >= 44, button)
            shot("03a-workshop-button", "The dressing room on the phone: ‹ Workshop at the left edge")
            if ok_button:
                r = button["rect"]
                tap(r[0] + r[2] / 2, r[1] + r[3] / 2, 300)
                room = in_room()
                check(f"{label}: a tap on ‹ Workshop: the room, the app stays",
                      room and pg.url.startswith(page_url), {"url": pg.url[:80]})
                shot("03b-workshop-tapped", "After a tap on ‹ Workshop: the workshop room, the bike wall and the stand")
                to_mirror("after ‹ Workshop")
            pg.keyboard.press("Escape")
            pg.wait_for_timeout(300)
            room = in_room()
            check(f"{label}: Esc in the dressing room goes to the room, the app stays",
                  room and pg.url.startswith(page_url), {"arrival": (room or {}).get("arrival"), "url": pg.url[:80]})
            shot("03-back-to-room", "Back from the dressing room: the workshop room, the bike wall and the stand")
            no_crash("back to the room")
            if to_mirror("after Esc"):
                # A tap beside the rider (the hint says so): the room.
                for x, y in ((360, 120), (370, 400), (30, 150), (200, 60)):
                    tap(x, y, 300)
                    if in_room():
                        break
                check(f"{label}: a tap beside the rider: the room", in_room(), ws_json().get("hint"))
                to_mirror("after a tap beside")
            # 5. ?open=workshop → the mirror → every region.
            pg.goto(f"{page_url}?auth={issuer}&open=workshop&return={ret}")
            ok_ = wait(lambda: deep().get("phase") == "open" and ws_json().get("open"), a.timeout)
            check(f"{label}: ?open=workshop opens the room", ok_, deep())
            pg.wait_for_timeout(2500)
            settled(12)
            w = ws_json()
            st = next((s for s in (w.get("stations") or [])
                       if "dress" in (s.get("name") or "").lower() or "mirror" in (s.get("name") or "").lower()), None)
            if st and st.get("at"):
                tap(st["at"][0], st["at"][1], 300)
            else:
                pg.evaluate("window.ocw.console && window.ocw.console('workshop mirror')")
            got = wait(lambda: (lambda w6: w6.get("tabs") is not None and not w6.get("moving") and w6)(ws_json()), 12)
            check(f"{label}: room → dressing room", got, (ws_json().get("arrival"), st))
            pg.wait_for_timeout(1500)
            shot("04-room-to-mirror", "From the room to the dressing room on the phone")
            select_regions("room")
            no_crash("the whole run")
            check(f"{label}: no WebGL error and no light over the WebGL 2 limit in the dressing room",
                  not gl_errors, {"count": len(gl_errors), "first": gl_errors[:3]})
            mems = [m for _, m in memory if m]
            check(f"{label}: the wasm memory over the selections stays under 400 MB (an iPhone's page)",
                  mems and max(mems) < 400, memory)
        except Exception as e:  # noqa: BLE001
            check(f"{label}: the run finished", False, repr(e))
            shot("zz-exception", "where the run stopped")
        ctx.close()

    engines = [e.strip() for e in a.engines.split(",") if e.strip()]
    try:
        with sync_playwright() as pw:
            for engine in engines:
                try:
                    if engine == "webkit":
                        browser = pw.webkit.launch()
                    else:
                        web_browser = load("web_browser", "web_browser.py")
                        browser = pw.chromium.launch(
                            executable_path=web_browser.find(),
                            args=["--ignore-gpu-blocklist", "--enable-features=Vulkan", "--use-angle=vulkan",
                                  "--disable-features=WebGPU,WebGPUService", "--no-proxy-server"])
                    lines.append(f"{engine}: {browser.version}")
                except Exception as e:  # noqa: BLE001
                    check(f"{engine}: the browser starts", False, repr(e))
                    continue
                run(engine, browser)
                browser.close()
    finally:
        httpd.shutdown()
        server.terminate()
        try:
            server.wait(10)
        except subprocess.TimeoutExpired:
            server.kill()
    ok = bool(checks) and all(c["ok"] for c in checks)
    with open(os.path.join(out, "run.log"), "w") as f:
        f.write("\n".join(lines) + "\n")
    with open(os.path.join(out, "checks.json"), "w") as f:
        json.dump(checks, f, indent=2)
    with open(os.path.join(out, "index.md"), "w") as f:
        f.write(f"# Dressing room on an iPhone's engine – {os.path.basename(out)}\n\n")
        f.write("Playwright WebKit as an iPhone (390 × 844 at 3, touch), signed in as the made-up Ada Rider "
                "(`scripts/test-web-dressing-webkit.py`, spec 4C).\n\n")
        for name, what in shots:
            f.write(f"- [{name}]({name}) – {what}\n")
        f.write(f"\n{sum(c['ok'] for c in checks)} of {len(checks)} checks passed.\n")
    failed = [c for c in checks if not c["ok"]]
    print(f"{len(checks) - len(failed)} of {len(checks)} checks passed; {out}")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
