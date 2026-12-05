#!/usr/bin/env python3
"""The e-mail sign-in from every place a rider signs in (spec 9.1.1,
9.2 H5), end to end in real Chromium (Playwright, headless, muted):

    scripts/test-email-signin.py [--out test-output/email-signin]
        [--server target/debug/ocw-server] [--web target/web]

Starts `ocw-server --auth-dev` as the public server offers sign-in –
Google and e-mail, no Strava (OCW_AUTH_DEV_STRAVA=off) – with its mail
written to files (OCW_AUTH_DEV_MAIL_DIR, nothing is sent). Then, as a
rider with a made-up address (bea.climber@example.org):

  account   the account page signed out (/account → the sign-in page):
            the e-mail form, *Forgot your password?*, *No account? Create
            one* and Google side by side; Create one → *Use e-mail* → the
            sign-up form → "Check your mail" → the mailed link → *Confirm
            my address* → "Your account is ready"; then signed out (a
            fresh browser) and signed in again with the address and
            password on the account page.
  reset     *Forgot your password?* → the mail → a new password.
  desktop   the desktop's generic *Sign in* (/authorize without provider,
            the loopback redirect): the e-mail form signs in, the code
            comes back and its tokens name Bea Climber.
  web       with --web (a built target/web, `make web`): the browser app's
            Settings → Account (one *Sign in*), the server's page, the
            e-mail form, back in the app signed in as Bea Climber.
  kiosk     the kiosk's code (/device_authorization, the code page): the
            e-mail form connects the device, the kiosk's poll gets tokens.

Every page is checked for the e-mail sign-in next to Google and saved as
a screenshot (OUT/<place>-<step>.png). Exit 0 when every check passed.
Needs Playwright (make deps-webkit) and the system Chromium. Made-up names
only; nothing leaves 127.0.0.1."""

import argparse
import base64
import email
import glob
import hashlib
import http.server
import json
import os
import re
import secrets
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from web_browser import MUTE_FLAGS, mute_browser  # noqa: E402  (no sound: spec 11.4)

VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
EMAIL = "bea.climber@example.org"
NAME = "Bea Climber"
PW = "violet tandem lighthouse"
PW2 = "copper saddle meadow"
# The forms refuse what is sent sooner than 2 s after they were shown.
FORM_TIME = 3.2


def in_venv():
    try:
        import playwright  # noqa: F401
        return True
    except ImportError:
        return False


def b64url(b):
    return base64.urlsafe_b64encode(b).rstrip(b"=").decode()


def post(url, pairs):
    data = urllib.parse.urlencode(pairs).encode()
    req = urllib.request.Request(url, data=data, headers={"Content-Type": "application/x-www-form-urlencoded"})
    try:
        with urllib.request.urlopen(req, timeout=10) as r:
            return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()


def get_json(url, bearer):
    req = urllib.request.Request(url, headers={"Authorization": f"Bearer {bearer}"})
    with urllib.request.urlopen(req, timeout=10) as r:
        return json.loads(r.read().decode())


class Mail:
    """The development backend's outbox: one .eml file per mail."""

    def __init__(self, folder):
        self.dir = folder

    def count(self):
        return len(glob.glob(os.path.join(self.dir, "*.eml")))

    def link(self, after, prefix, timeout=15):
        """The link starting with `prefix` in the first mail beyond the
        first `after` ones."""
        end = time.time() + timeout
        while time.time() < end:
            files = sorted(glob.glob(os.path.join(self.dir, "*.eml")), key=os.path.getmtime)
            if len(files) > after:
                msg = email.message_from_bytes(open(files[after], "rb").read())
                for part in msg.walk():
                    if part.get_content_type() == "text/plain":
                        text = part.get_payload(decode=True).decode()
                        m = re.search(re.escape(prefix) + r"\S+", text)
                        if m:
                            return m.group(0), msg.get("To", "")
            time.sleep(0.2)
        return None, None


class Loopback:
    """The desktop app's loopback redirect: keeps the query it is sent."""

    def __init__(self):
        got = self.got = []

        class H(http.server.BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def do_GET(self):
                got.append(self.path)
                self.send_response(200)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.end_headers()
                self.wfile.write(b"<!doctype html><title>OCW</title><h1>Signed in - back to the app</h1>")

        self.httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()
        self.uri = f"http://127.0.0.1:{self.httpd.server_address[1]}/callback"


class Run:
    def __init__(self, out):
        self.out = out
        self.checks = []

    def check(self, name, ok, detail=None):
        self.checks.append({"check": name, "ok": bool(ok), "detail": detail})
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {detail}", flush=True)
        return ok

    def shot(self, page, name):
        path = os.path.join(self.out, name + ".png")
        page.screenshot(path=path, full_page=True)
        return path

    def offers_email(self, page, where):
        """The page shows the e-mail sign-in, the sign-up, the reset and
        Google side by side."""
        body = page.content()
        missing = [what for what, needle in [
            ("the e-mail field", 'name="email"'),
            ("the password field", 'type="password"'),
            ("Forgot your password?", "Forgot your password?"),
            ("No account? Create one", "No account? Create one"),
            ("Google", "Sign in with Google"),
        ] if needle not in body]
        self.check(f"{where}: e-mail sign-in, sign-up and reset beside Google", not missing,
                   "missing " + ", ".join(missing) if missing else page.url.split("?")[0])
        self.check(f"{where}: no Strava (as on the public server)", "Strava" not in body, None)


def fill_and_send(page, fields, button="button[type=submit]", form=None):
    """Fills the form's fields and presses its button after the form time."""
    scope = page.locator(form) if form else page
    for name, value in fields.items():
        if value is True:
            scope.locator(f'input[name="{name}"]').check()
        else:
            scope.locator(f'input[name="{name}"]').fill(value)
    time.sleep(FORM_TIME)
    with page.expect_navigation():
        scope.locator(button).first.click()


def email_form(page):
    """The e-mail form of a sign-in page (the one with a password field)."""
    return 'form:has(input[type="password"])'


def account(run, browser, issuer, mail):
    ctx = browser.new_context(viewport={"width": 1280, "height": 860}, locale="en-GB")
    page = ctx.new_page()
    page.goto(issuer + "/account")
    run.offers_email(page, "account page signed out")
    run.shot(page, "account-1-sign-in")
    page.get_by_text("No account? Create one").click()
    page.wait_for_load_state()
    run.check("Create an account: Use e-mail and Use Google",
              page.get_by_text("Use e-mail").count() == 1 and page.get_by_text("Use Google").count() == 1,
              page.url.split("?")[0])
    run.shot(page, "account-2-create")
    page.get_by_text("Use e-mail").click()
    page.wait_for_load_state()
    run.shot(page, "account-3-signup")
    before = mail.count()
    fill_and_send(page, {"email": EMAIL, "password": PW, "name": NAME, "age": True},
                  form='form:has(input[name="name"])')
    run.check("sign-up: check your mail", "Check your mail" in page.content(), page.inner_text("h1"))
    run.shot(page, "account-4-sent")
    link, to = mail.link(before, issuer + "/confirm?token=")
    run.check("the confirmation mail to the address", link is not None and EMAIL in (to or ""), to)
    page.goto(link)
    run.shot(page, "account-5-confirm")
    time.sleep(FORM_TIME)
    with page.expect_navigation():
        page.locator("button.primary").first.click()
    run.check("confirmed: the account is ready", "Your account is ready" in page.content(), page.inner_text("h1"))
    run.shot(page, "account-6-ready")
    ctx.close()
    # A fresh browser (signed out): the account page's sign-in with e-mail.
    ctx = browser.new_context(viewport={"width": 1280, "height": 860}, locale="en-GB")
    page = ctx.new_page()
    page.goto(issuer + "/account")
    fill_and_send(page, {"email": EMAIL, "password": PW}, form=email_form(page))
    page.wait_for_load_state()
    run.check("account page: signed in with e-mail", NAME in page.content() and "/account" in page.url,
              page.url.split("?")[0])
    run.shot(page, "account-7-signed-in")
    ctx.close()


def reset(run, browser, issuer, mail):
    ctx = browser.new_context(viewport={"width": 1280, "height": 860}, locale="en-GB")
    page = ctx.new_page()
    page.goto(issuer + "/account")
    page.get_by_text("Forgot your password?").click()
    page.wait_for_load_state()
    run.shot(page, "reset-1-ask")
    before = mail.count()
    fill_and_send(page, {"email": EMAIL})
    link, _ = mail.link(before, issuer + "/reset/new?token=")
    run.check("the reset mail", link is not None, link and link.split("?")[0])
    page.goto(link)
    run.shot(page, "reset-2-new")
    fill_and_send(page, {"password": PW2}, button="button.primary")
    run.check("a new password", "Your password is changed" in page.content(), page.inner_text("h1"))
    run.shot(page, "reset-3-done")
    ctx.close()


def desktop(run, browser, issuer, pw):
    loop = Loopback()
    verifier = b64url(secrets.token_bytes(48))
    challenge = b64url(hashlib.sha256(verifier.encode()).digest())
    state = b64url(secrets.token_bytes(16))
    q = urllib.parse.urlencode({
        "response_type": "code", "client_id": "ocw-desktop", "redirect_uri": loop.uri,
        "scope": "openid profile offline_access", "state": state, "nonce": b64url(secrets.token_bytes(16)),
        "code_challenge": challenge, "code_challenge_method": "S256",
    })
    ctx = browser.new_context(viewport={"width": 1280, "height": 860}, locale="en-GB")
    page = ctx.new_page()
    page.goto(f"{issuer}/authorize?{q}")
    run.check("desktop: the server's own page (no provider)", "provider=" not in page.url, None)
    run.offers_email(page, "desktop's Sign in")
    run.shot(page, "desktop-1-sign-in")
    fill_and_send(page, {"email": EMAIL, "password": pw}, form=email_form(page))
    page.wait_for_load_state()
    back = urllib.parse.parse_qs(loop.got[-1].split("?", 1)[1]) if loop.got else {}
    run.check("desktop: back at the loopback with a code", "code" in back and back.get("state") == [state],
              sorted(back))
    run.shot(page, "desktop-2-back")
    if "code" in back:
        st, body = post(issuer + "/token", {
            "grant_type": "authorization_code", "code": back["code"][0], "redirect_uri": loop.uri,
            "client_id": "ocw-desktop", "code_verifier": verifier})
        ok = st == 200
        info = get_json(issuer + "/userinfo", json.loads(body)["access_token"]) if ok else {}
        run.check("desktop: tokens for Bea Climber's e-mail account",
                  ok and info.get("name") == NAME, info.get("name"))
    ctx.close()
    loop.httpd.shutdown()


def kiosk(run, browser, issuer, pw):
    st, body = post(issuer + "/device_authorization", {"client_id": "ocw-kiosk", "scope": "openid"})
    if not run.check("kiosk: a code", st == 200, st):
        return
    d = json.loads(body)
    ctx = browser.new_context(viewport={"width": 1280, "height": 860}, locale="en-GB")
    page = ctx.new_page()
    page.goto(issuer + "/device")
    run.shot(page, "kiosk-1-code")
    page.locator('input[name="user_code"]').fill(d["user_code"])
    with page.expect_navigation():
        page.locator("button.primary").click()
    run.offers_email(page, "kiosk's code page")
    run.shot(page, "kiosk-2-sign-in")
    fill_and_send(page, {"email": EMAIL, "password": pw}, form=email_form(page))
    run.check("kiosk: device connected", "Device connected" in page.content(), page.inner_text("h1"))
    run.shot(page, "kiosk-3-connected")
    st = None
    for _ in range(20):
        st, _ = post(issuer + "/token", {"grant_type": "urn:ietf:params:oauth:grant-type:device_code",
                                          "device_code": d["device_code"], "client_id": "ocw-kiosk"})
        if st == 200:
            break
        time.sleep(1)
    run.check("kiosk: its poll gets tokens", st == 200, st)
    ctx.close()


def web(run, pw_mod, issuer, page_url, pw, flags):
    """The browser app: Settings → Account → Sign in → the server's page →
    the e-mail form → back in the app."""
    browser = mute_browser(pw_mod.chromium.launch(executable_path=chromium(), args=flags))
    ctx = browser.new_context(viewport={"width": 1280, "height": 720})
    page = ctx.new_page()
    said = []
    page.on("console", lambda m: said.append(m.text))

    def wait_said(text, timeout):
        end = time.time() + timeout
        while time.time() < end:
            if any(text in s for s in said):
                return next(s for s in said if text in s)
            page.wait_for_timeout(200)
        return None

    def console(line):
        page.evaluate(f"window.ocw && window.ocw.console({json.dumps(line)})")

    def menu():
        raw = page.evaluate("window.ocw && window.ocw.menu ? window.ocw.menu() : ''")
        return json.loads(raw) if raw else {}

    def account_page():
        for line in ["menu close", "menu open"] + ["menu down"] * 5 + ["menu select", "menu select"]:
            console(line)
            page.wait_for_timeout(250)
        end = time.time() + 5
        m = menu()
        while time.time() < end and m.get("title") != "Account":
            page.wait_for_timeout(200)
            m = menu()
        return m

    page.goto(f"{page_url}?auth={issuer}&bots=0&name=Web")
    if not run.check("web: the app runs", wait_said("local server running", 120) is not None, None):
        browser.close()
        return
    m = account_page()
    run.check("web: Settings → Account has one Sign in", "Sign in" in m.get("items", []), m.get("items"))
    run.shot(page, "web-1-account-menu")
    console("menu close")
    console("account signin")
    page.wait_for_url(lambda u: u.startswith(issuer + "/authorize"), timeout=30000)
    page.wait_for_load_state()
    run.offers_email(page, "browser app's Sign in")
    run.shot(page, "web-2-sign-in")
    fill_and_send(page, {"email": EMAIL, "password": pw}, form=email_form(page))
    t = wait_said("signed in as", 60)
    run.check("web: back in the app signed in as Bea Climber", t is not None and NAME in t, t)
    wait_said("local server running", 30)
    page.wait_for_timeout(1500)
    m = account_page()
    run.check("web: Account page signed in (E-mail)", NAME in m.get("status", ""), m.get("status"))
    run.shot(page, "web-3-signed-in")
    browser.close()


def web_menu_only(run, pw_mod, issuer, page_url, flags, name):
    """An older browser app (a release's web zip, e.g. 0.2.9): only what
    its Settings → Account offers signed out and where its first row
    leads – the pictures of what a rider saw then."""
    browser = mute_browser(pw_mod.chromium.launch(executable_path=chromium(), args=flags))
    page = browser.new_context(viewport={"width": 1280, "height": 720}).new_page()
    said, went = [], []
    page.on("console", lambda m: said.append(m.text))
    page.on("framenavigated", lambda f: f == page.main_frame and went.append(f.url))
    page.goto(f"{page_url}?auth={issuer}&bots=0&name=Web")
    end = time.time() + 120
    while time.time() < end and not any("local server running" in t for t in said):
        page.wait_for_timeout(300)
    console = lambda line: page.evaluate(f"window.ocw && window.ocw.console({json.dumps(line)})")  # noqa: E731
    for line in ["menu close", "menu open"] + ["menu down"] * 5 + ["menu select", "menu select"]:
        console(line)
        page.wait_for_timeout(250)
    page.wait_for_timeout(1500)
    raw = page.evaluate("window.ocw && window.ocw.menu ? window.ocw.menu() : ''")
    m = json.loads(raw) if raw else {}
    run.check(f"{name}: Settings → Account signed out", m.get("title") == "Account", m.get("items"))
    run.shot(page, f"{name}-1-account-menu")
    went.clear()
    console("menu select")
    page.wait_for_timeout(8000)
    pages = [u.split("&")[0] if "/authorize" in u else u.split("?")[0] for u in went]
    choice = any(u.startswith(issuer + "/authorize") and "provider=" not in u for u in went)
    straight = [u for u in went if "provider=google" in u]
    run.check(f"{name}: the first row's way", True,
              {"the server's sign-in page": choice, "straight to Google": bool(straight), "pages": pages})
    run.shot(page, f"{name}-2-after-first-row")
    browser.close()


def chromium():
    return shutil.which("chromium") or shutil.which("chromium-browser") or shutil.which("google-chrome")


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--out", default="test-output/email-signin")
    p.add_argument("--server", default="target/debug/ocw-server")
    p.add_argument("--web", default=None, help="a built browser app (target/web) for the app's sign-in")
    p.add_argument("--web-menu-only", metavar="NAME", default=None,
                   help="with --web: an older app (a release's web zip) – only its Account page and its first row")
    a = p.parse_args()
    if not in_venv():
        py = os.path.join(VENV, "bin", "python")
        if not os.path.exists(py):
            print("test-email-signin: no Playwright here – run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    from playwright.sync_api import sync_playwright

    os.makedirs(a.out, exist_ok=True)
    work = tempfile.mkdtemp(prefix="ocw-email-signin-")
    mail = Mail(os.path.join(work, "mail"))
    os.makedirs(mail.dir)
    info = os.path.join(work, "info.json")
    httpd = page_url = None
    extra = []
    if a.web:
        import importlib.util
        spec = importlib.util.spec_from_file_location("test_web", os.path.join(HERE, "test-web.py"))
        tw = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(tw)
        httpd = tw.web_serve().server(a.web, stats={})
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        page_url = f"http://127.0.0.1:{httpd.server_address[1]}/"
        extra = ["--auth-dev-web", page_url]
    env = dict(os.environ, OCW_AUTH_DEV_MAIL_DIR=mail.dir, OCW_AUTH_DEV_STRAVA="off")
    log = open(os.path.join(a.out, "server.log"), "w")
    server = subprocess.Popen([a.server, "--auth-dev", "127.0.0.1:0", *extra, "--auth-info-file", info,
                               "--bots", "0"], stdout=log, stderr=subprocess.STDOUT, env=env)
    run = Run(a.out)
    try:
        for _ in range(300):
            if os.path.exists(info) and os.path.getsize(info) > 0:
                break
            time.sleep(0.1)
        issuer = json.load(open(info))["issuer"]
        d = json.loads(urllib.request.urlopen(issuer + "/.well-known/openid-configuration").read())
        run.check("discovery: Google and e-mail, as the public server", d.get("ocw_providers") == ["google", "password"],
                  d.get("ocw_providers"))
        with sync_playwright() as pw_mod:
            browser = mute_browser(pw_mod.chromium.launch(executable_path=chromium(),
                                                          args=["--no-sandbox", *MUTE_FLAGS]))
            if not a.web_menu_only:
                account(run, browser, issuer, mail)
                reset(run, browser, issuer, mail)
                desktop(run, browser, issuer, PW2)
                kiosk(run, browser, issuer, PW2)
            browser.close()
            if a.web:
                flags = ["--no-sandbox", *MUTE_FLAGS] + [
                    f for f in tw.chromium_flags(work, 1280, 720)
                    if not f.startswith(("--headless", "--remote-debugging", "--user-data-dir"))]
                if a.web_menu_only:
                    web_menu_only(run, pw_mod, issuer, page_url, flags, a.web_menu_only)
                else:
                    web(run, pw_mod, issuer, page_url, PW2, flags)
    except Exception as e:  # noqa: BLE001 – reported
        run.check("no exception", False, repr(e))
    finally:
        server.kill()
        if httpd:
            httpd.shutdown()
        shutil.rmtree(work, ignore_errors=True)
    json.dump(run.checks, open(os.path.join(a.out, "checks.json"), "w"), indent=2)
    ok = run.checks and all(c["ok"] for c in run.checks)
    print(f"{'all checks passed' if ok else 'FAILED'}; screenshots in {a.out}")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
