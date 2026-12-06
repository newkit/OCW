#!/usr/bin/env python3
"""The account page's launch of the browser app end to end (spec 9.2
*Sign-in from the account page*): the app rides with the account signed
in on the account page – a one-time sign-in code in the launch link's
fragment – never with one it kept from before. Headless Chromium (CDP, as
`make test-web`), the locally built web app (target/web, `make web`) and a
local accounts service, `ocw-server --auth-dev` (its fake Google; nothing
leaves 127.0.0.1; `ride_app` is this page with `auth=` the backend).

    scripts/test-web-account-launch.py [--out test-output/account-launch]

Made-up riders only (Ada Rider, Bea Climber), one browser profile:

 1. the account page → *Sign in with Google* as Ada → *Ride in the
    browser* (a form: a code) → the app, signed in as Ada, the code gone
    from the address bar;
 2. *Sign out* on the page; the fake Google now signs in Bea → the page
    signed in as Bea. The app still keeps Ada's sign-in (the report);
 3. before the fix: a plain link (as the page had) opens the app with the
    kept Ada although Bea is on the page – a picture of it;
 4. *Ride in the browser* from Bea's page → Bea, not Ada; Ada's kept
    refresh token is revoked (`/token` refuses it);
 5. step 1's code again → refused in plain words, the app signed out;
 6. *Workshop & dressing room* from Bea's page → the workshop as Bea;
 7. a kiosk: *Sign in a kiosk or another device* shows the code (text and
    QR); typed into the signed-out app's Settings → Account → *Sign in
    with a code* → Bea.

Screenshots of each step (account page and app) into OUT/<time>/ with an
index.md; exit 0 when every check passed. Run it on marge (WebGPU in
headless Chromium; `--mute-audio` as every browser test).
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
import urllib.error
import urllib.parse
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
DESKTOP = {"width": 1280, "height": 720, "deviceScaleFactor": 1, "mobile": False}
ADA = ("108234567890123456789", "Ada Rider", "ada@example.org")
BEA = ("208234567890123456789", "Bea Climber", "bea@example.org")


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def post_form(url, pairs):
    data = urllib.parse.urlencode(pairs).encode()
    req = urllib.request.Request(url, data=data, method="POST",
                                 headers={"content-type": "application/x-www-form-urlencoded"})
    try:
        with urllib.request.urlopen(req, timeout=10) as r:
            return r.status, r.read().decode(errors="replace")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode(errors="replace")


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/account-launch")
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
    httpd = tw.web_serve().server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    page = f"http://127.0.0.1:{httpd.server_address[1]}/"
    work = tempfile.mkdtemp(prefix="ocw-account-launch-")
    info = os.path.join(work, "info.json")
    srv_path = os.path.join(out, "server.log")
    srv_log = open(srv_path, "w")
    env = dict(os.environ, OCW_AUTH_DEV_MAIL_DIR=os.path.join(work, "mail"))
    os.makedirs(env["OCW_AUTH_DEV_MAIL_DIR"])
    server = subprocess.Popen([a.server, "--auth-dev", "127.0.0.1:0", "--auth-dev-web", page,
                               "--auth-info-file", info, "--bots", "0"],
                              stdout=srv_log, stderr=subprocess.STDOUT, env=env)
    for _ in range(300):
        if os.path.exists(info) and os.path.getsize(info) > 0:
            break
        time.sleep(0.1)
    dev = json.load(open(info))
    issuer, google = dev["issuer"], dev["fake_google"]
    account = issuer + "/account"
    profile = tempfile.mkdtemp(prefix="ocw-chromium-")
    log = open(os.path.join(out, "browser.log"), "w")
    flags = tw.chromium_flags(profile, 1280, 720)
    if "--mute-audio" not in flags:
        flags.append("--mute-audio")
    proc, cdp = tw.start_browser(chromium, flags, log)
    lines, checks, shots = [], [], []

    def check(name, ok, detail=None):
        checks.append({"check": name, "ok": bool(ok), "detail": detail})
        lines.append(f"check {'ok ' if ok else 'FAIL'} {name}: {detail}")
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {detail}", flush=True)
        return ok

    seen = [0]

    def collect(t):
        cdp.pump(t)
        for e in cdp.events[seen[0]:]:
            if e["method"] == "Runtime.consoleAPICalled":
                lines.append(tw.console_text(e))
        seen[0] = len(cdp.events)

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

    def text():
        return cdp.eval("document.body ? document.body.innerText : ''") or ""

    def link(label):
        return cdp.eval("(() => { const a = [...document.querySelectorAll('a[href]')]"
                        f".find(a => a.textContent.trim() === {json.dumps(label)}); return a ? a.href : null; }})()")

    def shot(name, what):
        path = os.path.join(out, f"{name}.jpg")
        for _ in range(20):
            try:
                cdp.screenshot(path)
                break
            except RuntimeError as e:
                lines.append(f"screenshot {name}: {e}")
                collect(0.5)
        shots.append((os.path.basename(path), what))

    def console(line):
        cdp.eval(f"window.ocw && window.ocw.console({json.dumps(line)})")

    def menu():
        raw = cdp.eval("window.ocw && window.ocw.menu ? window.ocw.menu() : ''")
        try:
            return json.loads(raw) if raw else {}
        except ValueError:
            return {}

    def app_account(want=None, timeout=None):
        """Settings → Account's status, once the app has settled (`want`
        in it, or no longer waiting)."""
        def status():
            for line in ["menu close", "menu open"] + ["menu down"] * 5 + ["menu select", "menu select"]:
                console(line)
                collect(0.2)
            m = menu()
            if m.get("title") != "Account":
                return None
            s = m.get("status", "")
            if want is not None:
                return s if want in s else None
            return s if ("Signed in as" in s or "anonymously" in s) else None
        return wait(status, timeout or a.timeout, step=1.0) or menu().get("status")

    def kept():
        raw = cdp.eval("localStorage.getItem('ocw.account.session') || ''") or ""
        try:
            return json.loads(raw) if raw else {}
        except ValueError:
            return {}

    def app_up():
        return wait(lambda: href().startswith(page) and cdp.eval("!!(window.ocw && window.ocw.menu)"), a.timeout)

    def sign_in_google(who):
        st, _ = post_form(google + "/dev/user", {"subject": who[0], "name": who[1], "email": who[2]})
        check(f"the fake Google signs in {who[1]} from now on", st == 204, st)
        cdp.call("Page.navigate", {"url": account})
        wait(lambda: "Sign in with Google" in text(), 20)
        cdp.eval("[...document.querySelectorAll('a[href]')].find(a => /Sign in with Google/.test(a.textContent)).click()")
        wait(lambda: href().startswith(account) and "Signed in as" in text(), 30)
        t = text()
        return check(f"the account page signed in as {who[1]}", who[1] in t and "Signed in as" in t, href())

    def sign_out_page():
        cdp.call("Page.navigate", {"url": account})
        wait(lambda: "Signed in as" in text(), 20)
        cdp.eval("(() => { const f = [...document.forms].find(f => /\\/account\\/signout$/.test(f.action));"
                 " if (f) f.requestSubmit ? f.requestSubmit() : f.submit(); })()")
        wait(lambda: "Signed in as" not in text() and text(), 20)
        return check("signed out on the account page", "Signed in as" not in text(), text()[:120])

    ok = False
    try:
        targets = cdp.call("Target.getTargets", session=False)["targetInfos"]
        target = next(t for t in targets if t["type"] == "page")
        cdp.session = cdp.call("Target.attachToTarget", {"targetId": target["targetId"], "flatten": True},
                               session=False)["sessionId"]
        for m in ("Runtime.enable", "Log.enable", "Page.enable"):
            cdp.call(m)
        cdp.call("Emulation.setDeviceMetricsOverride", DESKTOP)

        cdp.call("Network.enable")

        def press(label):
            """Presses the account page's form button `label` (a one-time
            sign-in code, spec 9.2)."""
            return cdp.eval("(() => { const b = [...document.querySelectorAll('form button')]"
                            f".find(b => b.textContent.trim() === {json.dumps(label)});"
                            " if (!b) return false; b.click(); return true; })()")

        def last_code():
            """The code of the last launch, as the browser saw the
            account page's redirect (its fragment)."""
            for e in reversed(cdp.events):
                if e["method"] == "Network.requestWillBeSent":
                    frag = e["params"]["request"].get("urlFragment", "")
                    if frag.startswith("#signin="):
                        return frag[len("#signin="):]
            return None

        def launch(label, who):
            press_ok = press(label)
            check(f"{who}'s page: *{label}* is a form that makes a code", press_ok, label)
            got = wait(lambda: href().startswith(page), 30)
            app_up()
            h = href()
            check("the sign-in code left the address bar at once", got and "signin=" not in h, h)
            return h

        # 1. Ada on the account page → Ride in the browser → Ada.
        sign_in_google(ADA)
        check("no plain launch link on the signed-in page (Ride in the browser is a form)",
              link("Ride in the browser") is None and link("Play in the browser") is None,
              link("Play in the browser"))
        shot("01-account-ada", "Account page signed in as Ada Rider: Sign in an app (Ride in the browser, "
             "Open in the desktop app, Sign in a kiosk or another device)")
        launch("Ride in the browser", "Ada")
        s = app_account("Ada Rider")
        check("launched from Ada's page: the app is signed in as Ada", s and "Signed in as Ada Rider" in s, s)
        shot("02-app-ada", "The browser app launched from Ada's account page: Settings → Account, signed in as Ada Rider")
        console("menu close")
        ada_kept = kept()
        check("the app keeps Ada's sign-in", ada_kept.get("name") == "Ada Rider", ada_kept.get("name"))
        used = last_code()
        check("the launch carried a one-time code", bool(used), used)

        # 2. Ada signs out on the page, Bea signs in there.
        sign_out_page()
        sign_in_google(BEA)
        shot("03-account-bea", "Account page signed in as Bea Climber (Ada signed out there)")

        # 3. Before the fix: a plain link (as the page had) – the app's kept Ada.
        old = page + "?" + urllib.parse.urlencode({"auth": issuer}, safe=":/")
        cdp.call("Page.navigate", {"url": old})
        app_up()
        s = app_account()
        check("before the fix (a plain link, no code): the kept Ada shows although Bea is on the page",
              s and "Ada Rider" in s, s)
        shot("04-before-app-ada-on-bea-page",
             "Before the fix: the app opened by a plain link from Bea's account page still shows Ada Rider")
        console("menu close")
        ada_rt = (kept() or {}).get("refresh_token")
        check("the app still keeps Ada's sign-in (the report's case)",
              bool(ada_rt) and kept().get("name") == "Ada Rider", kept().get("name"))

        # 4. Ride in the browser from Bea's page → Bea; Ada's sign-in ended.
        cdp.call("Page.navigate", {"url": account})
        wait(lambda: "Bea Climber" in text(), 20)
        launch("Ride in the browser", "Bea")
        s = app_account("Bea Climber")
        check("after the fix: launched from Bea's page the app shows Bea, not Ada",
              s and "Signed in as Bea Climber" in s and "Ada" not in s, s)
        k = kept()
        check("the app keeps Bea's sign-in now", k.get("name") == "Bea Climber", k.get("name"))
        shot("05-after-app-bea", "After the fix: launched from Bea's account page, the app shows Bea Climber")
        console("menu close")
        st, body = post_form(issuer + "/token", {"grant_type": "refresh_token", "refresh_token": ada_rt or "-",
                                                 "client_id": "ocw-web"})
        check("Ada's kept refresh token was revoked by the app (the backend refuses it)", st == 400,
              (st, body[:120]))

        # 5. A used code (Ada's, from step 1) → refused in plain words. (A
        # new document: the same URL with another fragment does not reload.)
        cdp.call("Page.navigate", {"url": "about:blank"})
        collect(1.0)
        cdp.call("Page.navigate", {"url": page + "?" + urllib.parse.urlencode({"auth": issuer}, safe=":/")
                                   + "#signin=" + (used or "-")})
        app_up()
        s = app_account("anonymously")
        m = menu()
        said = " ".join(m.get("text", [])) if isinstance(m.get("text"), list) else str(m)
        check("a used code is refused in plain words, the app signed out",
              s and "anonymously" in s and "used already or has expired" in said, (s, said[:200]))
        shot("06-used-code-refused", "A used sign-in code: refused in plain words, the browser app signed out")
        console("menu close")

        # 6. Workshop & dressing room from Bea's page → Bea's workshop.
        cdp.call("Page.navigate", {"url": account})
        wait(lambda: "Bea Climber" in text(), 20)
        launch("Workshop & dressing room", "Bea")

        def deep():
            raw = cdp.eval("window.ocw && window.ocw.deepLink ? window.ocw.deepLink() : ''") or ""
            try:
                return json.loads(raw) if raw else {}
            except ValueError:
                return {}
        got = wait(lambda: deep().get("phase") == "open", a.timeout)
        check("Workshop from Bea's page: the workshop opens signed in", got, deep())
        check("the workshop's account is Bea's", kept().get("name") == "Bea Climber", kept().get("name"))
        collect(4.0)
        shot("07-workshop-bea", "The workshop launched from Bea's account page, signed in as Bea Climber")

        # 7. A kiosk: the page shows a code (text and QR), typed in the app.
        cdp.call("Page.navigate", {"url": page + "?" + urllib.parse.urlencode({"auth": issuer}, safe=":/")})
        app_up()
        app_account("Bea Climber", 60)
        console("account signout")
        s = app_account("anonymously", 30)
        check("the kiosk app signed out first", s and "anonymously" in s, s)
        cdp.call("Page.navigate", {"url": account})
        wait(lambda: "Bea Climber" in text(), 20)
        press("Sign in a kiosk or another device")
        wait(lambda: "<svg" in (cdp.eval("document.body.innerHTML") or ""), 20)
        shown = cdp.eval("(document.querySelector('p.code b') || {}).textContent || ''")
        check("the kiosk page shows the code as text and as a QR code",
              len(shown) == 14 and "<svg" in (cdp.eval("document.body.innerHTML") or ""), shown)
        shot("08-account-kiosk-code", "The account page's code for a kiosk or another device: text and QR code")
        cdp.call("Page.navigate", {"url": page + "?" + urllib.parse.urlencode({"auth": issuer}, safe=":/")})
        app_up()
        app_account("anonymously", 30)
        console("account code")
        collect(0.5)
        for ch in shown:
            cdp.call("Input.dispatchKeyEvent", {"type": "keyDown", "key": ch, "text": ch, "unmodifiedText": ch})
            cdp.call("Input.dispatchKeyEvent", {"type": "keyUp", "key": ch})
            collect(0.05)
        collect(0.5)
        typed = menu()
        shot("09-app-code-typed", "The kiosk's Settings → Account → Sign in with a code, the code typed")
        check("the typed code shows in the row", shown in json.dumps(typed), json.dumps(typed)[:300])
        cdp.call("Input.dispatchKeyEvent", {"type": "keyDown", "key": "Enter", "code": "Enter",
                                            "windowsVirtualKeyCode": 13, "text": "\r"})
        cdp.call("Input.dispatchKeyEvent", {"type": "keyUp", "key": "Enter", "code": "Enter",
                                            "windowsVirtualKeyCode": 13})
        s = app_account("Bea Climber")
        check("the kiosk signed in with the typed code as Bea", s and "Signed in as Bea Climber" in s, s)
        shot("10-app-kiosk-bea", "The kiosk signed in with the typed code: Bea Climber")
        console("menu close")
        ok = all(c["ok"] for c in checks)
    except Exception as e:  # noqa: BLE001 – reported
        check("the run finished", False, repr(e))
    finally:
        collect(0.5)
        with open(os.path.join(out, "run.log"), "w") as f:
            f.write("\n".join(lines) + "\n")
        with open(os.path.join(out, "checks.json"), "w") as f:
            json.dump(checks, f, indent=1)
        with open(os.path.join(out, "index.md"), "w") as f:
            f.write("# The account page's launch of the browser app (spec 9.2 *Sign-in from the account page*)\n\n")
            f.write("Headless Chromium against a local accounts service (`ocw-server --auth-dev`, fake Google), "
                    "made-up riders Ada Rider and Bea Climber.\n\n")
            for name, what in shots:
                f.write(f"- `{name}` – {what}\n")
            f.write("\n## Checks\n\n")
            for c in checks:
                f.write(f"- {'ok' if c['ok'] else 'FAIL'} – {c['check']}\n")
        for p_ in (proc, server):
            try:
                p_.terminate()
                p_.wait(timeout=10)
            except Exception:  # noqa: BLE001
                p_.kill()
        httpd.shutdown()
    print(f"{sum(c['ok'] for c in checks)}/{len(checks)} checks ok; {out}")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
