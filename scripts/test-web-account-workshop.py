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
 2. *Workshop* → the app starts without a world (no world file fetched),
    sends the rider to the backend's sign-in, which offers "Continue as
    Ada Rider" (the web session, 9.2 H6) → one click → back in the app,
    signed in, the workshop open (`open=` and `return=` kept);
 3. *Back to my account* → the account page, now with the bikes;
 4. *Dressing room* → signed in at once (the kept session) → the
    changing corner → a jersey colour changed → *Back to my account*
    (waits until the rider is saved) → the account page;
 5. `GET /account/rider` with the app's token has the new jersey colour.

Screenshots of each step at desktop (1280 x 720) and phone (390 x 844)
width into OUT/<time>/ with an index.md; exit 0 when every check passed.
Run it on marge (WebGPU in headless Chromium).
"""

import argparse
import datetime
import importlib.util
import json
import os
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
PHONE = {"width": 390, "height": 844, "deviceScaleFactor": 2, "mobile": True}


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
    env = dict(os.environ, OCW_AUTH_DEV_MAIL_DIR=os.path.join(work, "mail"))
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
        workshop, mirror = link("Workshop"), link("Dressing room")
        ret = urllib.parse.quote(account, safe="")
        check("the Workshop button opens this app with open=workshop and return= the account page",
              workshop == f"{page}?auth={issuer}&open=workshop&return={ret}", workshop)
        check("the Dressing room button: open=mirror", mirror == f"{page}?auth={issuer}&open=mirror&return={ret}", mirror)
        check("the summary: the hearts", "Hearts" in text, None)
        shot("02-account", "Account page signed in: the rider, the hearts, Workshop and Dressing room", reload=True)
        # 2. Workshop: no world, the sign-in at the backend, Continue as …
        cdp.call("Page.navigate", {"url": workshop})
        at = wait(lambda: (href().startswith(issuer + "/authorize") or href().startswith(issuer + "/login")) and href(),
                  a.timeout)
        check("the app went to the backend's sign-in by itself", bool(at), href())
        wait(lambda: "Continue as" in account_page_text(), 20)
        check("the backend offers Continue as Ada Rider (the web session)",
              "Continue as Ada Rider" in account_page_text(), account_page_text()[:200])
        shot("03-continue", "The backend's sign-in: Continue as Ada Rider (one click)", phone_too=False)
        click("button.primary")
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
        # v7.95): the jerseys with their colour row. The torso stands at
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
        x, y = DESKTOP["width"] * 0.44, DESKTOP["height"] * 0.80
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
        token = (cdp.eval("sessionStorage.getItem('ocw.account.access') || ''") or "").split(" ", 1)[-1]
        press_back()
        saw = wait(lambda: deep().get("phase") in ("saving", "leave") or href().startswith(account), 5, 0.1)
        lines.append(f"after Back: {deep()} {href()}")
        wait(lambda: href().startswith(account) and "Signed in as" in account_page_text(), 30)
        check("Back to my account after the change: the account page", href().startswith(account) and bool(saw), href())
        shot("08-account-after", "Account page after the dressing room", reload=True)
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
        httpd.shutdown()
    log.write("\n".join(lines) + "\n" + json.dumps(checks, indent=2) + "\n")
    log.close()
    with open(os.path.join(out, "index.md"), "w") as f:
        f.write("# Account page → Workshop / Dressing room (spec 9.2.1 P5 / P6)\n\n"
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
