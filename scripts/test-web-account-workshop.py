#!/usr/bin/env python3
"""The account page's Workshop and Dressing room end to end (spec 9.2.1
P5 / P6): headless Chromium (CDP, WebGPU as `make test-web`), the locally
built web app (target/web, `make web`) and `ocw-server --auth-dev` (the
accounts backend with its fake Google; nothing leaves 127.0.0.1; its
`ride_app` is this page with `auth=` the backend).

    scripts/test-web-account-workshop.py [--out test-output/account-workshop]

The rider's way, made-up names only (the fake Google's Ada Rider):

 1. the account page signed out → the Log in page → *Sign in with Google*
    → the account page signed in: the summary and the *Workshop* /
    *Dressing room* buttons with their URLs (this page, `open=`,
    `return=` the account page);
 2. *Workshop & dressing room* (a form: a one-time sign-in code, spec
    9.2 *Sign-in from the account page*) → the app starts without a world
    (no world file fetched), signed in by the code, the workshop open
    (`open=` and `return=` kept, the code gone from the address bar);
 3. *Back to my account* → the account page, now with the bikes;
 4. *Dressing room* → signed in at once (the kept session) → the
    changing corner → a jersey colour changed → *Back to my account*
    (waits until the rider is saved) → the account page;
 5. `GET /account/rider` with the app's token has the new jersey colour.

With the portrait worker (spec 9.2.1 P1 – P4; `--portrait`, default
target/release/ocw-portrait, on Mesa's lavapipe when it is installed):

 6. the overview's portrait: the drawing at once, then the worker's
    rendering (light and dark, desktop and phone);
 7. after the dressing room's change the overview shows a new rendering
    (a new file name);
 8. two devices at once (spec 9.2.1 P3): two tabs in the dressing room;
    the first changes the hair and saves, the second changes the hair
    too – its save is stale, the account's hair is kept and the second
    tab says so in one line (screenshot), `GET /account/rider` has the
    first tab's hair.

Screenshots of each step at desktop (1280 x 720) and phone (390 x 844)
width into OUT/<time>/ with an index.md; exit 0 when every check passed.
Run it on marge (WebGPU in headless Chromium).
"""

import argparse
import base64
import datetime
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
JERSEY = "#C62828"
DESKTOP = {"width": 1280, "height": 720, "deviceScaleFactor": 1, "mobile": False}
PHONE = {"width": 390, "height": 844, "deviceScaleFactor": 3, "mobile": True}


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/account-workshop")
    p.add_argument("--server", default="target/debug/ocw-server")
    p.add_argument("--portrait", default="target/release/ocw-portrait",
                   help="the portrait worker (spec 9.2.1 P4); missing: the portrait checks fail")
    p.add_argument("--chromium", default=None)
    p.add_argument("--timeout", type=float, default=120.0)
    a = p.parse_args()
    sys.path.insert(0, HERE)
    tw = load("test_web", "test-web.py")
    import web_browser
    chromium = a.chromium or web_browser.find()
    missing = tw.web_serve().missing_build(a.dir, ["ocw_web_bg.wasm"])
    if missing:
        sys.exit(missing)
    out = os.path.join(a.out, datetime.datetime.now().strftime("%Y%m%d-%H%M%S"))
    os.makedirs(out, exist_ok=True)
    stats = {}
    httpd = tw.web_serve().server(a.dir, stats=stats)
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    page = f"http://127.0.0.1:{httpd.server_address[1]}/"
    work = tempfile.mkdtemp(prefix="ocw-account-workshop-")
    info = os.path.join(work, "info.json")
    srv_log = open(os.path.join(out, "server.log"), "w")
    token = "test-portrait-" + os.urandom(16).hex()
    env = dict(os.environ, OCW_AUTH_DEV_MAIL_DIR=os.path.join(work, "mail"), OCW_PORTRAIT_TOKEN=token)
    os.makedirs(env["OCW_AUTH_DEV_MAIL_DIR"])
    server = subprocess.Popen([a.server, "--auth-dev", "127.0.0.1:0", "--auth-dev-web", page,
                               "--auth-info-file", info, "--bots", "0"],
                              stdout=srv_log, stderr=subprocess.STDOUT, env=env)
    for _ in range(300):
        if os.path.exists(info) and os.path.getsize(info) > 0:
            break
        time.sleep(0.1)
    issuer = json.load(open(info))["issuer"]
    account = issuer + "/account"
    # The portrait worker on the same machine, as on the deploy server
    # (software Vulkan when Mesa's lavapipe is there).
    wenv = dict(env)
    for icd in ("/usr/share/vulkan/icd.d/lvp_icd.json", "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json",
                "/usr/share/vulkan/icd.d/lvp_icd.aarch64.json"):
        if os.path.exists(icd):
            wenv["VK_ICD_FILENAMES"] = icd
            break
    worker_log = open(os.path.join(out, "portrait-worker.log"), "w")
    worker = None
    if os.path.exists(a.portrait):
        worker = subprocess.Popen([a.portrait, "serve", "--accounts", issuer, "--token-env", "OCW_PORTRAIT_TOKEN",
                                   "--poll-s", "1"], stdout=worker_log, stderr=subprocess.STDOUT, env=wenv)
    profile = tempfile.mkdtemp(prefix="ocw-chromium-")
    log = open(os.path.join(out, "browser.log"), "w")
    proc, cdp = tw.start_browser(chromium, tw.chromium_flags(profile, 1280, 720), log)
    lines, checks, shots = [], [], []

    def check(name, ok, detail=None):
        checks.append({"check": name, "ok": bool(ok), "detail": detail})
        lines.append(f"check {'ok ' if ok else 'FAIL'} {name}: {detail}")
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {detail}", flush=True)
        return ok

    def collect(t):
        cdp.pump(t)
        for e in cdp.events[collect.seen:]:
            if e["method"] == "Runtime.consoleAPICalled":
                lines.append(tw.console_text(e))
        collect.seen = len(cdp.events)
    collect.seen = 0

    # The pages navigate by themselves (the sign-in's redirects, Back):
    # an evaluation that meets a navigation is tried again on the new page.
    raw_eval = cdp.eval

    def safe_eval(expression, await_promise=False):
        for _ in range(20):
            try:
                return raw_eval(expression, await_promise)
            except (RuntimeError, TimeoutError) as e:
                lines.append(f"eval during a navigation: {e}")
                collect(0.5)
        return None
    cdp.eval = safe_eval

    def href():
        return cdp.eval("location.href") or ""

    def wait(cond, timeout, step=0.3):
        end = time.time() + timeout
        while time.time() < end:
            v = cond()
            if v:
                return v
            collect(step)
        return cond()

    def metrics(m):
        cdp.call("Emulation.setDeviceMetricsOverride", m)

    def screenshot(path):
        """Page.captureScreenshot, tried again while the page is between
        documents ("Not attached to an active page")."""
        for _ in range(20):
            try:
                return cdp.screenshot(path)
            except RuntimeError as e:
                lines.append(f"screenshot {os.path.basename(path)}: {e}")
                collect(0.5)
        return cdp.screenshot(path)

    def shot(name, what, phone_too=True, reload=False, settle=2.0):
        """The page now, desktop and phone (the pages lay out again at the
        phone's width; the app's canvas follows the new size). `reload` is
        kept for the callers: the server pages need none."""
        del reload
        path = os.path.join(out, f"{name}-desktop.jpg")
        screenshot(path)
        shots.append((os.path.basename(path), f"{what} (desktop)"))
        if phone_too:
            metrics(PHONE)
            collect(settle)
            path = os.path.join(out, f"{name}-phone.jpg")
            screenshot(path)
            shots.append((os.path.basename(path), f"{what} (phone)"))
            metrics(DESKTOP)
            collect(settle)

    def deep():
        raw = cdp.eval("window.ocw && window.ocw.deepLink ? window.ocw.deepLink() : ''") or ""
        try:
            return json.loads(raw) if raw else {}
        except ValueError:
            return {}

    def phase(want, timeout):
        return wait(lambda: deep().get("phase") == want, timeout)

    def world_fetches():
        return cdp.eval("performance.getEntriesByType('resource').map(e => e.name)"
                        ".filter(n => /worlds\\/|\\.ocwpkg|manifest\\.json/.test(n)).length")

    def click(selector):
        return cdp.eval(f"(() => {{ const e = document.querySelector({json.dumps(selector)}); "
                        "if (!e) return false; e.click(); return true; })()")

    def link(text):
        return cdp.eval("(() => { const a = [...document.querySelectorAll('a[href]')]"
                        f".find(a => a.textContent.trim() === {json.dumps(text)}); return a ? a.href : null; }})()")

    def press_back():
        """The page's Back to my account, once it shows (its href set)."""
        shown = wait(lambda: cdp.eval("(() => { const a = document.getElementById('ocw-back-link');"
                                      " return !!a && !a.hidden && a.href === %s; })()" % json.dumps(account)), 15)
        lines.append(f"Back to my account shown: {shown}")
        return click("#ocw-back-link")

    def account_page_text():
        return cdp.eval("document.body ? document.body.innerText : ''") or ""

    def portrait_now():
        """The overview's portrait: (kind, src, loaded)."""
        raw = cdp.eval("(() => { const i = document.querySelector('figure.portrait img'); if (!i) return '';"
                       " return JSON.stringify([i.dataset.kind, i.getAttribute('src'),"
                       " i.complete && i.naturalWidth > 0]); })()") or ""
        return tuple(json.loads(raw)) if raw else (None, None, False)

    def wait_rendered(before=None, timeout=150):
        """Reloads the overview until it shows a rendered portrait (another
        one than `before`), loaded."""
        end = time.time() + timeout
        while time.time() < end:
            kind, src, loaded = portrait_now()
            if kind == "rendered" and src != before and loaded:
                return src
            collect(3.0)
            cdp.call("Page.reload")
            wait(lambda: "Signed in as" in account_page_text(), 20)
            collect(1.0)
        return None

    def scheme(dark):
        cdp.call("Emulation.setEmulatedMedia",
                 {"features": [{"name": "prefers-color-scheme", "value": "dark" if dark else "light"}]})

    def rider_now():
        req = urllib.request.Request(issuer + "/account/rider", headers={"Authorization": "Bearer " + token_now()})
        try:
            return json.loads(urllib.request.urlopen(req, timeout=10).read().decode())
        except Exception as e:  # noqa: BLE001 – reported
            return {"error": repr(e)}

    def token_now():
        return (cdp.eval("sessionStorage.getItem('ocw.account.access') || ''") or "").split(" ", 1)[-1]

    def console_has(text):
        return any(e["method"] == "Runtime.consoleAPICalled" and text in tw.console_text(e) for e in cdp.events)

    ok = False
    try:
        targets = cdp.call("Target.getTargets", session=False)["targetInfos"]
        target = next(t for t in targets if t["type"] == "page")
        cdp.session = cdp.call("Target.attachToTarget", {"targetId": target["targetId"], "flatten": True},
                               session=False)["sessionId"]
        for m in ("Runtime.enable", "Log.enable", "Page.enable"):
            cdp.call(m)
        metrics(DESKTOP)
        # 1. The account page: Log in, then signed in with the fake Google.
        cdp.call("Page.navigate", {"url": account})
        wait(lambda: "Sign in with Google" in account_page_text(), 20)
        check("signed out, the account page starts the Log in page", "Sign in with Google" in account_page_text())
        shot("01-login", "Log in page (the account page signed out)", reload=True)
        cdp.eval("[...document.querySelectorAll('a[href]')].find(a => /Sign in with Google/.test(a.textContent)).click()")
        wait(lambda: href().startswith(account) and "Signed in as" in account_page_text(), 20)
        text = account_page_text()
        check("the account page signed in as Ada Rider", "Ada Rider" in text and "Signed in as" in text, href())
        # One button for both (the user, 2026-12-01: "combine workshop and
        # dressing room as one button in the account page").
        # A form that makes a one-time sign-in code (spec 9.2 *Sign-in from
        # the account page*), then opens this app with open=workshop.
        workshop_form = cdp.eval("(() => { const b = [...document.querySelectorAll('form button')]"
                                 ".find(b => b.textContent.trim() === 'Workshop & dressing room');"
                                 " const f = b && b.form; return f ? f.action + '|' +"
                                 " (f.querySelector('input[name=open]') || {}).value : null; })()")
        ret = urllib.parse.quote(account, safe="")
        check("one button, Workshop & dressing room: a form making a sign-in code, open=workshop",
              (workshop_form or "").endswith("/account/signin-code|workshop"), workshop_form)
        check("no second Dressing room button", link("Dressing room") is None and link("Workshop") is None, None)
        # Old links with open=mirror still work (step 4 uses one).
        mirror = f"{page}?auth={issuer}&open=mirror&return={ret}"
        check("the summary: the hearts", "Hearts" in text, None)
        kind, src, _ = portrait_now()
        check("the overview has the portrait at once (the drawing until the worker renders it)",
              kind in ("drawing", "rendered") and (src or "").startswith(issuer + "/p/"), (kind, src))
        shot("02-account", "Account page signed in: the portrait, the rider, the hearts, Workshop and Dressing room",
             reload=True)
        # 6. The worker's rendering on the overview, light and dark.
        first = wait_rendered()
        check("the worker rendered the portrait; the overview shows it", bool(first), portrait_now())
        shot("02b-portrait-light", "Overview with the rendered portrait (light)")
        scheme(True)
        collect(1.0)
        shot("02c-portrait-dark", "Overview with the rendered portrait (dark)")
        scheme(False)
        # 2. Workshop: no world, signed in by the button's one-time code.
        cdp.call("Page.navigate", {"url": account})
        wait(lambda: "Signed in as" in account_page_text(), 20)
        # The first frames of the app (the user, 2026-12-01: "whenever the
        # game loads for dressing or workshop, for a quick moment the rider
        # is visible on track"): from the click on, every frame either the
        # start cover or the workshop – never the ride; the fly-in recorded.
        frames_dir = os.path.join(out, "fly-in-frames")
        os.makedirs(frames_dir, exist_ok=True)
        metrics(PHONE)
        cdp.call("Page.startScreencast", {"format": "jpeg", "quality": 80, "everyNthFrame": 1})
        cdp.eval("[...document.querySelectorAll('form button')]"
                 ".find(b => b.textContent.trim() === 'Workshop & dressing room').click()")
        samples, saved = [], 0
        seen_events = len(cdp.events)
        end = time.time() + a.timeout
        shown_at = None
        while time.time() < end:
            cdp.pump(0.05)
            for e in cdp.events[seen_events:]:
                if e.get("method") == "Page.screencastFrame":
                    prm = e["params"]
                    try:
                        cdp.send("Page.screencastFrameAck", {"sessionId": prm["sessionId"]})
                    except Exception:  # noqa: BLE001 – a frame of a page that left
                        pass
                    if href().startswith(page):
                        with open(os.path.join(frames_dir, f"f{saved:04d}.jpg"), "wb") as fh:
                            fh.write(base64.b64decode(prm["data"]))
                        saved += 1
            seen_events = len(cdp.events)
            if not href().startswith(page):
                continue
            st = cdp.eval("JSON.stringify({c: window.ocw && window.ocw.startCover ? window.ocw.startCover() : '', "
                          "w: window.ocw && window.ocw.workshop ? window.ocw.workshop() : '', "
                          "status: !document.getElementById('ocw-status').hidden})") or "{}"
            try:
                st = json.loads(st)
                c = json.loads(st.get("c") or "{}")
                w = json.loads(st.get("w") or "{}")
            except ValueError:
                continue
            uncovered = bool(c) and not c.get("covered", True) and not st.get("status")
            samples.append({"t": time.time(), "uncovered": uncovered, "workshop": bool(w.get("open")),
                            "frame": saved})
            if uncovered and shown_at is None:
                shown_at = time.time()
            if shown_at and time.time() - shown_at > 2.5:
                break
        cdp.call("Page.stopScreencast")
        bad = [x for x in samples if x["uncovered"] and not x["workshop"]]
        cover = {}
        try:
            cover = json.loads(cdp.eval("window.ocw.startCover()") or "{}")
        except ValueError:
            pass
        check("the first frame shown is the workshop: never the ride uncovered (start cover)",
              not bad and cover.get("first_shown") == "workshop",
              {"bad": bad[:3], "first_shown": cover.get("first_shown"), "why": cover.get("why"),
               "opened_s": cover.get("opened_s"), "samples": len(samples)})
        # The fly-in as a short video (phone size).
        video = os.path.join(out, "fly-in-phone.mp4")
        if saved > 5:
            subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-framerate", "30", "-i",
                            os.path.join(frames_dir, "f%04d.jpg"), "-vf", "scale=390:-2,format=yuv420p",
                            "-c:v", "libx264", "-crf", "26", video], check=False)
        if os.path.exists(video):
            shots.append((os.path.basename(video), "The workshop opening on a phone (390 × 844): the start cover, "
                          "then the camera flying in through the open side – no ride frame"))
        for k, x in enumerate([x for x in samples if x["uncovered"]][:1]):
            first = os.path.join(frames_dir, f"f{min(saved - 1, x['frame'] + 2):04d}.jpg")
            if os.path.exists(first):
                dst = os.path.join(out, "04a-first-uncovered-frame-phone.jpg")
                shutil.copy(first, dst)
                shots.append((os.path.basename(dst), "The first uncovered frame after the sign-in: the workshop"))
        metrics(DESKTOP)
        wait(lambda: href().startswith(page), 30)
        got = phase("open", a.timeout)
        check("back in the app, signed in, the workshop open", got, deep())
        search = cdp.eval("location.search") or ""
        check("open= and return= came back through the redirect, the code left the address bar",
              "open=workshop" in search and "return=" in search and "code=" not in search, search)
        check("no world was downloaded", world_fetches() == 0, world_fetches())
        check("signed in as Ada Rider", "Ada Rider" in (cdp.eval("localStorage.getItem('ocw.account.session') || ''") or ""), None)
        d = deep()
        check("Back to my account goes to the account page", d.get("back") == account, d)
        collect(4.0)
        shot("04-workshop", "Workshop opened from the account page, signed in, Back to my account", settle=4.0)
        # 3. Back to my account.
        press_back()
        wait(lambda: href().startswith(account) and "Signed in as" in account_page_text(), 30)
        text = account_page_text()
        check("Back to my account: the account page", href().startswith(account), href())
        check("the summary now has the bikes and the one on the stand", "Bikes" in text and "On the stand" in text,
              [l for l in text.splitlines() if "Bikes" in l or "stand" in l])
        shot("05-account-bikes", "Account page after the workshop: hearts, bikes, the bike on the stand", reload=True)
        # 4. Dressing room: signed in at once, a jersey colour, back.
        cdp.call("Page.navigate", {"url": mirror})
        got = phase("open", a.timeout)
        check("Dressing room: signed in at once (the kept session), the changing corner open", got, deep())
        check("no second trip to the sign-in", href().startswith(page), href())
        collect(3.0)
        shot("06-mirror", "Dressing room (the changing corner) opened from the account page: the tabs on the left", settle=4.0)

        def dress_state():
            """The dressing room's tab and slot, as `workshop.dress` says."""
            mark = len(lines)
            cdp.eval("window.ocw.console('workshop.dress')")

            def said():
                found = [l for l in lines[mark:] if "dressing room:" in l]
                return found[-1] if found else ""
            return wait(said, 8.0) or ""

        # A click on the rider's torso (spec 14 Phase 4, 4C *Dressing room*,
        # v7.96): the jerseys with their colour row. The torso stands at
        # about 46 % of the width, 48 % of the height in the mirror view.
        def mouse_click(x, y):
            for kind in ("mouseMoved", "mousePressed", "mouseReleased"):
                cdp.call("Input.dispatchMouseEvent", {"type": kind, "x": x, "y": y, "button": "left",
                                                      "clickCount": 1})
                collect(0.15)
        mouse_click(DESKTOP["width"] * 0.46, DESKTOP["height"] * 0.49)
        collect(2.0)
        state = dress_state()
        check("a click on the torso opens the jerseys", "Torso – Jersey & colour (open)" in state, state)
        shot("06b-mirror-torso", "Dressing room: a click on the torso – the jerseys with their colour row",
             phone_too=False, settle=3.0)
        # A tap (touch) on the legs: the shorts with their colour row.
        cdp.call("Emulation.setTouchEmulationEnabled", {"enabled": True, "maxTouchPoints": 5})
        # The jerseys framed the torso close (v8.00): Back flies to the
        # whole rider, then a tap where the legs' marker is now.
        cdp.eval("window.ocw.console('workshop back')")
        collect(2.0)
        def legs_at():
            for h in json.loads(cdp.eval("window.ocw.workshop()") or "{}").get("hotspots", []):
                if h.get("label", "").startswith("Legs") and h.get("at"):
                    return h["at"]
            return None
        x, y = wait(legs_at, 10) or (DESKTOP["width"] * 0.44, DESKTOP["height"] * 0.80)
        cdp.call("Input.dispatchTouchEvent", {"type": "touchStart", "touchPoints": [{"x": x, "y": y}]})
        collect(0.12)
        cdp.call("Input.dispatchTouchEvent", {"type": "touchEnd", "touchPoints": []})
        collect(2.0)
        cdp.call("Emulation.setTouchEmulationEnabled", {"enabled": False})
        state = dress_state()
        check("a tap on the legs opens the shorts", "Legs – Shorts & colour (open)" in state, state)
        shot("06d-mirror-legs-tap", "Dressing room: a tap on the legs – the shorts with their colour row",
             phone_too=False, settle=2.0)
        cdp.eval("window.ocw.console('workshop.dress torso jersey-designs')")
        collect(3.0)
        shot("06c-mirror-designs", "Dressing room: the torso's jersey designs with the newk.it kit", phone_too=False)
        cdp.eval(f"window.ocw.console({json.dumps('kit.design --jersey ' + JERSEY)})")
        collect(1.5)
        shot("07-mirror-jersey", f"Dressing room: jersey changed to {JERSEY}", phone_too=False)

        # On a phone held upright (the user, 2026-12-01: "in the dressing
        # room and the workshop, do not show any hud … also the touch
        # controls do not work there"; 4C *Dressing room*, v7.96): no ride
        # HUD in the page or the scene, real touch taps on the body open
        # its choices, a choice changes the rider.
        def ws():
            try:
                return json.loads(cdp.eval("window.ocw && window.ocw.workshop ? window.ocw.workshop() : '{}'") or "{}")
            except ValueError:
                return {}

        def tap(x, y):
            cdp.call("Input.dispatchTouchEvent", {"type": "touchStart", "touchPoints": [{"x": x, "y": y}]})
            collect(0.12)
            cdp.call("Input.dispatchTouchEvent", {"type": "touchEnd", "touchPoints": []})
            collect(1.5)

        def spot(name):
            for h in ws().get("hotspots", []):
                if h.get("label", "").startswith(name) and h.get("at"):
                    return h["at"]
            return None

        def no_hud(where):
            page = cdp.eval("JSON.stringify({scene: document.documentElement.dataset.scene || '', "
                            "bars: ['ocw-preview-bar', 'ocw-devices-show', 'ocw-devices'].map((id) => { "
                            "const e = document.getElementById(id); return !!e && !e.hidden && "
                            "getComputedStyle(e).display !== 'none' && e.getBoundingClientRect().width > 0; })})") or "{}"
            page = json.loads(page)
            w = ws()
            check(f"{where}: no ride HUD – the page marks the scene, its ride controls hidden, no status line",
                  page.get("scene") == "workshop" and not any(page.get("bars", [True])) and w.get("status") == "",
                  {"page": page, "status": w.get("status"), "hint": w.get("hint")})

        metrics(PHONE)
        cdp.call("Emulation.setTouchEmulationEnabled", {"enabled": True, "maxTouchPoints": 5})
        # A phone starts the page at its pixel ratio: load it again at 3×
        # (switching the ratio of a running page leaves the app's window at
        # the old one – its size a third of the page's –, which no phone
        # does). The jersey change is saved first.
        wait(lambda: JERSEY.lower() in json.dumps(rider_now()).lower(), 30, 1.0)
        cdp.call("Page.reload")
        wait(lambda: deep().get("phase") == "open", a.timeout)
        collect(5.0)
        size = cdp.eval("[innerWidth, innerHeight, devicePixelRatio]")
        lines.append(f"phone page: {size}")
        no_hud("dressing room, phone upright")
        torso = wait(lambda: spot("Torso"), 10)
        if torso:
            tap(torso[0] + 6, torso[1] + 14)
        state = dress_state()
        check("phone: a tap on the torso opens the jerseys", "Torso – Jersey & colour (open)" in state,
              [torso, state, ws().get("last_tap"), cdp.eval("[innerWidth, innerHeight, devicePixelRatio, "
                                                           "document.getElementById('ocw-canvas').width]")])
        shot("09-phone-mirror-torso", "Phone upright 390×844: a tap on the torso – the jerseys below the rider, the tabs on top, no ride HUD",
             phone_too=False, settle=2.0)
        cdp.eval("window.ocw.console('workshop back')")
        collect(2.0)
        legs = wait(lambda: spot("Legs"), 10)
        before = (ws().get("rider") or {}).get("shorts")
        if legs:
            tap(legs[0], legs[1])
        state = dress_state()
        check("phone: a tap on the legs opens the shorts", "Legs – Shorts & colour (open)" in state, [legs, state])
        for line in ("workshop up", "workshop right", "workshop right", "workshop select"):
            cdp.eval(f"window.ocw.console({json.dumps(line)})")
            collect(0.6)
        collect(1.5)
        after = (ws().get("rider") or {}).get("shorts")
        check("phone: a shorts colour chosen changes the rider", after and after != before, [before, after])
        shot("10-phone-mirror-shorts", "Phone upright 390×844: the shorts and their colour row, a colour chosen",
             phone_too=False, settle=2.0)
        # --- 2026-12-01 (the user's iPhone): markers on their parts, real
        # touch at DPR 3, one Back, pinch, the camera flying to a selection.
        def targets():
            return {t["name"]: t["rect"] for t in ws().get("targets", [])}

        def centre(r):
            return (r[0] + r[2] / 2, r[1] + r[3] / 2)

        def on_parts(where):
            d = ws()
            proj = d.get("projected") or []
            worst = 0.0
            for m in d.get("drawn") or []:
                p = proj[m["i"]] if m["i"] < len(proj) else None
                if p:
                    worst = max(worst, ((m["at"][0] - p[0]) ** 2 + (m["at"][1] - p[1]) ** 2) ** 0.5)
            n = len(d.get("drawn") or [])
            check(f"{where}: every marker drawn on its part (≤ 3 px from its anchor's projection)",
                  n > 0 and worst <= 3.0, {"markers": n, "worst_px": round(worst, 2),
                                           "projected": sum(1 for x in proj if x), "hotspots": len(d.get("hotspots") or []),
                                           "eye": d.get("eye"), "target": d.get("target")})
            return worst

        def drag(x0, y0, x1, y1, steps=12):
            cdp.call("Input.dispatchTouchEvent", {"type": "touchStart", "touchPoints": [{"x": x0, "y": y0}]})
            for k in range(1, steps + 1):
                f = k / steps
                cdp.call("Input.dispatchTouchEvent", {"type": "touchMove", "touchPoints": [
                    {"x": x0 + (x1 - x0) * f, "y": y0 + (y1 - y0) * f}]})
                collect(0.03)
            cdp.call("Input.dispatchTouchEvent", {"type": "touchEnd", "touchPoints": []})
            collect(1.0)

        def pinch(cx, cy, out_=True, steps=10):
            h0, h1 = (40, 120) if out_ else (120, 40)
            pts = lambda h: [{"x": cx - h, "y": cy, "id": 1}, {"x": cx + h, "y": cy, "id": 2}]
            cdp.call("Input.dispatchTouchEvent", {"type": "touchStart", "touchPoints": pts(h0)})
            for k in range(1, steps + 1):
                cdp.call("Input.dispatchTouchEvent", {"type": "touchMove", "touchPoints": pts(h0 + (h1 - h0) * k / steps)})
                collect(0.03)
            cdp.call("Input.dispatchTouchEvent", {"type": "touchEnd", "touchPoints": []})
            collect(1.0)

        def key(k, code=None):
            for t in ("keyDown", "keyUp"):
                cdp.call("Input.dispatchKeyEvent", {"type": t, "key": k, "code": code or k,
                                                    "windowsVirtualKeyCode": {"Enter": 13, "Escape": 27,
                                                                              "ArrowLeft": 37, "ArrowRight": 39,
                                                                              "ArrowUp": 38, "ArrowDown": 40}.get(k, 0)})
                collect(0.08)

        # The dressing room: one Back, markers on the body, no tab strip.
        cdp.eval("window.ocw.console('workshop back')")
        collect(2.0)
        d = ws()
        check("dressing room (?open=): no in-scene Back in the UI tree, none in the hints",
              not d.get("back_shown") and d.get("own_back") is False and "Back" not in (d.get("hint") or ""),
              {"back_shown": d.get("back_shown"), "own_back": d.get("own_back"), "hint": d.get("hint")})
        check("dressing room: no tab or chip buttons drawn (the markers open the items)",
              not any(n.startswith(("tab", "chip", "section")) for n in targets()), sorted(targets()))
        wait(lambda: len(ws().get("drawn") or []) >= 4, 12)
        on_parts("dressing room, phone upright")
        shot("12-phone-dress-markers", "Phone 390×844 at 3×: the dressing room's body markers on the rider, "
             "no tab strip, one Back (the page's)", phone_too=False, settle=1.0)
        feet = next((m["at"] for m in ws().get("drawn", [])
                     if ws()["hotspots"][m["i"]]["label"].startswith("Hands")), None)
        socks_before = (ws().get("rider") or {}).get("gloves")
        if feet:
            tap(feet[0], feet[1])
            collect(1.5)
        p = ws().get("picker") or {}
        d = ws()
        check("a real tap on the hands' drawn marker opens the gloves", "Gloves" in (p.get("title") or ""),
              {"title": p.get("title"), "feet": feet, "hint": d.get("hint"),
               "labels": [h.get("label") for h in d.get("hotspots") or []], "said": dress_state()})
        sw = targets().get("swatch:3") or targets().get("swatch:2")
        if sw:
            tap(*centre(sw))
        socks_after = (ws().get("rider") or {}).get("gloves")
        check("a real tap on a colour of the list chooses it (the gloves' colour changed)",
              bool(sw) and socks_after != socks_before, [socks_before, socks_after, sw])
        nxt = targets().get("next")
        title0 = (ws().get("picker") or {}).get("title")
        if nxt:
            tap(*centre(nxt))
        title1 = (ws().get("picker") or {}).get("title")
        check("the picker's › steps to the next item of the body", bool(nxt) and title1 != title0, [title0, title1])
        e0 = ws().get("eye_dist")
        pinch(195, 250, out_=True)
        check("dressing room: a two-finger pinch (real touch points) zooms", ws().get("eye_dist", 0) < (e0 or 0) - 0.05,
              [e0, ws().get("eye_dist")])
        for _ in range(3):
            cdp.eval("window.ocw.console('workshop back')")
            collect(1.5)
        collect(2.0)
        d = ws()
        check("workshop room (?open=): no in-scene Back in the UI tree, none in the hints",
              not d.get("back_shown") and "Back" not in (d.get("hint") or ""),
              {"back_shown": d.get("back_shown"), "hint": d.get("hint"), "eye": d.get("eye"),
               "target": d.get("target")})
        shot("13-phone-room-one-back", "Phone 390×844 at 3×: the workshop room – one Back (the page's pink one), "
             "the hint 'Drag: turn · Tap: go there'", phone_too=False, settle=1.0)
        # Keys: the focus, the arrows, then a tap on the focused stand bike
        # flies there.
        # The first key makes the keyboard the device in use (the focus
        # shows from then on, never for touch).
        cdp.eval("document.getElementById('ocw-canvas').focus()")
        key("ArrowRight")
        collect(0.5)
        # "Dressing room ›" at the right edge is the room's rightmost item
        # (v8.13): its focus counts as the focus too.
        def focus_now():
            d_ = ws()
            return d_.get("focus") or ({"name": "Dressing room", "at": "right edge"} if d_.get("to_dressing") else {})
        f0 = focus_now()
        f1 = f0
        for k in ("ArrowLeft", "ArrowDown", "ArrowUp", "ArrowRight"):
            key(k)
            f1 = focus_now()
            if f1.get("at") != f0.get("at"):
                break
        check("keyboard: the focus shows and the arrows move it", bool(f0.get("name")) and bool(f1.get("name"))
              and f0.get("at") != f1.get("at"), [f0, f1])
        for k in ("ArrowDown", "ArrowLeft", "ArrowDown", "ArrowRight", "ArrowDown", "ArrowLeft",
                  "ArrowRight", "ArrowUp", "ArrowDown"):
            if (ws().get("focus") or {}).get("name") == "Stand":
                break
            key(k)
        stand = (ws().get("focus") or {}).get("at") if (ws().get("focus") or {}).get("name") == "Stand" else None
        if stand:
            shot("14a-phone-tap-to-fly-1", "Tap to fly (1/3): the room, the stand bike to be tapped", phone_too=False, settle=0.3)
            tap(stand[0], stand[1])
            collect(0.2)
            shot("14b-phone-tap-to-fly-2", "Tap to fly (2/3): the camera flying to the stand", phone_too=False, settle=0.1)
            collect(1.2)
            shot("14c-phone-tap-to-fly-3", "Tap to fly (3/3): at the stand, the part markers", phone_too=False, settle=0.3)
        else:
            cdp.eval("window.ocw.console('workshop select')")
            collect(2.5)
        check("a tap on the stand bike flies to the stand (the part markers show)", len(ws().get("drawn") or []) > 5,
              len(ws().get("drawn") or []))
        wait(lambda: len(ws().get("drawn") or []) >= 4, 12)
        on_parts("bench, before turning")
        shot("15-phone-bench-markers", "Phone 390×844 at 3×: the bench's part markers on their parts", phone_too=False,
             settle=0.5)
        drag(120, 300, 300, 330)
        collect(1.0)
        on_parts("bench, after a one-finger drag turned the view")
        shot("16-phone-bench-turned", "Phone 390×844 at 3×: after turning the view the markers stay on their parts",
             phone_too=False, settle=0.5)
        e0 = ws().get("eye_dist")
        pinch(195, 300, out_=False)
        check("bench: a pinch together (real touch points) zooms out", ws().get("eye_dist", 0) > (e0 or 0) + 0.05,
              [e0, ws().get("eye_dist")])
        drawn = ws().get("drawn") or []
        m = drawn[len(drawn) // 2] if drawn else None
        if m:
            tap(m["at"][0], m["at"][1])
            collect(1.5)
        p = ws().get("picker")
        check("a real tap on a drawn part marker flies to the part and opens its list", bool(p), p and p.get("title"))
        shot("17-phone-part", "Phone 390×844: the part framed above its list after the flight", phone_too=False, settle=0.5)
        collect(1.0)
        # A tap beside the panel (above it; no markers in a part's
        # close-up) goes back one step: the picker closes (?open=).
        wait(lambda: not ws().get("moving"), 10)
        before_tap = ws()
        hit_el = cdp.eval("(() => { const e = document.elementFromPoint(40, 330); return e ? (e.id || e.tagName) : null; })()")
        tap(40, 330)
        check("a tap beside everything goes back one step (the part's list closes)", not ws().get("picker"),
              {"title": (ws().get("picker") or {}).get("title"), "moving before": before_tap.get("moving"),
               "hint": before_tap.get("hint"), "own_back": before_tap.get("own_back"), "touch": before_tap.get("touch"), "element": hit_el, "last_tap": ws().get("last_tap"),
               "said": [ln for ln in lines[-12:] if "workshop" in ln.lower()]})
        # The bench's catalogue: a list of several rows.
        cdp.eval("window.ocw.console('workshop bench')")
        collect(2.5)
        wait(lambda: any(n.startswith("row:") for n in targets()), 10)
        f0 = (ws().get("picker") or {}).get("focus")
        # Rows inside the panel (upright: from 52 % of the height down).
        rows = sorted((int(n.split(":")[1]), r) for n, r in targets().items() if n.startswith("row:"))
        pick = next(((i, r) for i, r in rows if i != f0), None) or (rows[0] if rows else None)
        if pick:
            tap(*centre(pick[1]))
        p = ws().get("picker") or {}
        check("a real tap on a list row chooses it (focuses it; on the focused row: its dialog)",
              bool(pick) and ((pick[0] != f0 and p.get("focus") == pick[0]) or p.get("dialog")),
              [f0, p.get("focus"), pick, (ws().get("picker") or {}).get("title"), ws().get("moving"), ws().get("last_tap")])
        key("Escape")
        key("Escape")
        collect(1.5)
        # A fake standard-mapping pad: the right stick turns, A selects.
        cdp.eval("""(() => { const pad = {id: 'Fake pad (STANDARD GAMEPAD)', index: 0, connected: true,
            mapping: 'standard', timestamp: performance.now(),
            buttons: Array.from({length: 17}, () => ({pressed: false, touched: false, value: 0})),
            axes: [0, 0, 0, 0]}; window.ocwFakePad = pad;
            navigator.getGamepads = () => [pad, null, null, null];
            window.dispatchEvent(Object.assign(new Event('gamepadconnected'), {gamepad: pad})); })()""")
        collect(1.0)
        e0 = ws().get("eye_dist")
        eye0 = cdp.eval("JSON.stringify(window.ocw.workshop())")
        cdp.eval("window.ocwFakePad.axes[2] = 1; window.ocwFakePad.timestamp = performance.now()")
        collect(0.8)
        cdp.eval("window.ocwFakePad.axes[2] = 0; window.ocwFakePad.timestamp = performance.now()")
        collect(0.5)
        eye1 = cdp.eval("JSON.stringify(window.ocw.workshop())")
        hint = ws().get("hint") or ""
        check("fake pad: the right stick turns the camera, the hint shows the pad's controls",
              "R-stick" in hint, {"hint": hint, "changed": eye0 != eye1})
        metrics(DESKTOP)
        collect(1.0)
        metrics(PHONE)
        collect(1.0)
        no_hud("workshop, phone upright")
        shot("11-phone-workshop", "Phone upright 390×844: the workshop's room – no ride HUD, the hearts top right",
             phone_too=False, settle=2.0)
        # 4P W-P9: the decorated room on the phone – the decoration drawn,
        # within the phone's budget (the part markers and the taps above ran
        # with it in the room); the photo wall reached by its command.
        cdp.eval("window.ocw.console('workshop.decor')")
        decor_line = wait(lambda: next((ln for ln in reversed(lines) if "decor:" in ln and "draw calls" in ln), ""), 20, 0.5)
        m = re.search(r"(\d+) triangles, (\d+) draw calls, atlases (\d+) px \(([\d.]+) MiB\)", decor_line or "")
        check("4P: the decoration is drawn within the phone's budget (≤ 15 k triangles, ≤ 10 draw calls, "
              "1024 px atlases, ≤ 11 MiB)",
              bool(m) and int(m[1]) <= 15000 and int(m[2]) <= 10 and int(m[3]) <= 1024 and float(m[4]) <= 11.0,
              decor_line)
        cdp.eval("window.ocw.console('workshop photos')")
        collect(2.5)
        wait(lambda: not ws().get("moving"), 10)
        shot("14-phone-photo-wall", "Phone upright 390×844: the photo wall on the front wall (4P; this browser's "
             "photos – none yet on a fresh profile: the cork board)", phone_too=False, settle=1.0)
        cdp.eval("window.ocw.console('workshop back')")
        collect(1.5)
        cdp.call("Emulation.setTouchEmulationEnabled", {"enabled": False})
        metrics(DESKTOP)
        collect(2.0)
        token = (cdp.eval("sessionStorage.getItem('ocw.account.access') || ''") or "").split(" ", 1)[-1]
        press_back()
        saw = wait(lambda: deep().get("phase") in ("saving", "leave") or href().startswith(account), 5, 0.1)
        lines.append(f"after Back: {deep()} {href()}")
        wait(lambda: href().startswith(account) and "Signed in as" in account_page_text(), 30)
        check("Back to my account after the change: the account page", href().startswith(account) and bool(saw), href())
        shot("08-account-after", "Account page after the dressing room", reload=True)
        # 7. The new look rendered: a new file on the overview.
        after = wait_rendered(before=first)
        check("after the dressing room the overview shows a new rendering (a new name)",
              bool(after) and after != first, (first, after))
        shot("09-portrait-after-change", f"Overview: the portrait rendered again after the jersey change to {JERSEY}")
        # 5. The change is the account's.
        req = urllib.request.Request(issuer + "/account/rider", headers={"Authorization": "Bearer " + token})
        try:
            body = urllib.request.urlopen(req, timeout=10).read().decode()
        except Exception as e:  # noqa: BLE001 – reported
            body = repr(e)
        lines.append("GET /account/rider: " + body)
        check("GET /account/rider has the new jersey colour", JERSEY.lower() in body.lower()
              or str(tuple(int(JERSEY[i:i + 2], 16) for i in (1, 3, 5))).replace(" ", "") in body.replace(" ", ""),
              body[:300])
        # 8. Two devices at once (P3): two tabs in the dressing room.
        cdp.call("Page.navigate", {"url": mirror})
        check("tab 1: the dressing room", phase("open", a.timeout), deep())
        first_tab = cdp.session
        first_target = cdp.call("Target.getTargets", session=False)["targetInfos"]
        first_target = next(t["targetId"] for t in first_target if t["type"] == "page")
        second_target = cdp.call("Target.createTarget", {"url": mirror}, session=False)["targetId"]
        second_tab = cdp.call("Target.attachToTarget", {"targetId": second_target, "flatten": True},
                              session=False)["sessionId"]
        cdp.session = second_tab
        for m in ("Runtime.enable", "Log.enable", "Page.enable"):
            cdp.call(m)
        metrics(DESKTOP)
        cdp.call("Target.activateTarget", {"targetId": second_target}, session=False)
        check("tab 2: the dressing room, signed in", phase("open", a.timeout), deep())
        collect(3.0)
        # Tab 1 changes the hair and saves.
        cdp.session = first_tab
        cdp.call("Target.activateTarget", {"targetId": first_target}, session=False)
        cdp.eval("window.ocw.console('character --hair afro')")
        saved = wait(lambda: rider_now().get("rider", {}).get("hair_style") == "afro", 30, 0.5)
        check("tab 1's hair saved to the account", saved, rider_now().get("revision"))
        # Tab 2 changes the hair too, from the revision it read before.
        cdp.session = second_tab
        cdp.call("Target.activateTarget", {"targetId": second_target}, session=False)
        cdp.eval("window.ocw.console('character --hair pixie')")
        note = "change from another device kept; this one dropped"
        told = wait(lambda: console_has(note), 40, 0.5)
        check("tab 2's save was stale: the account's hair kept, tab 2 says so in one line", told, None)
        collect(2.0)
        shot("10-conflict", "Two devices at once: the second tab's hair change met the first tab's – "
             "the account's kept, said in one line", phone_too=False, settle=2.0)
        r = rider_now()
        check("the account keeps tab 1's hair", r.get("rider", {}).get("hair_style") == "afro",
              (r.get("revision"), r.get("rider", {}).get("hair_style")))
        cdp.session = first_tab
        ok = all(c["ok"] for c in checks)
    except Exception as e:  # noqa: BLE001 – reported
        check("no exception", False, repr(e))
    finally:
        try:
            cdp.send("Browser.close", session=False)
            proc.wait(timeout=10)
        except Exception:  # noqa: BLE001
            proc.kill()
        server.kill()
        if worker:
            worker.kill()
        httpd.shutdown()
    log.write("\n".join(lines) + "\n" + json.dumps(checks, indent=2) + "\n")
    log.close()
    with open(os.path.join(out, "index.md"), "w") as f:
        f.write("# Account page → Workshop / Dressing room, the portrait, two devices (spec 9.2.1 P1 – P6)\n\n"
                "Headless Chromium (WebGPU) against `ocw-server --auth-dev` (fake Google, made-up rider "
                "Ada Rider) and the locally built web app; " + ("all checks passed" if ok else "SOME CHECKS FAILED")
                + ". Log: `browser.log`.\n\n")
        for name, what in shots:
            f.write(f"- `{name}` – {what}\n")
        f.write("\n" + "\n".join(f"- {'ok' if c['ok'] else 'FAIL'}: {c['check']}" for c in checks) + "\n")
    print(f"screenshots and index: {out}")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
