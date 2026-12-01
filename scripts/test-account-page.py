#!/usr/bin/env python3
"""The account page in a real browser (spec 9.2 H6): headless Chromium
(Playwright) against a local development backend (`ocw-server --auth-dev`,
e-mail accounts on, every mail written as a .eml file – nothing is sent),
walking what a rider does from the home page:

  Log in (/account, signed out) → the Log in page → No account? Create one
  → Create an account → Use e-mail → the sign-up form → "Check your mail" →
  the mailed link → Confirm my address → the account page (signed in) →
  rename the rider → Sign out → Log in again with e-mail and password →
  the delete page.

Each page is saved as a screenshot at desktop (1280 px) and phone (390 px)
width, light and dark, the account page also in German; OUT/index.md lists
them. Exit 0 when every step ended where it should. Made-up names only
(Ada Rider, ada.rider@example.org).

  test-account-page.py [OUT_DIR]     (default test-output/account-page)

Needs Playwright (make deps-webkit), the system Chromium and a built
target/debug/ocw-server (the script builds it with cargo first). Run it on
marge."""

import email
import glob
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time

VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PW = "violet tandem lighthouse"
STEPS = []


def in_venv():
    try:
        import playwright  # noqa: F401
        return True
    except ImportError:
        return False


def check(what, ok, detail=""):
    STEPS.append((what, ok))
    print(("ok   " if ok else "FAIL ") + what + ("" if ok else f" – {detail}"))
    return ok


def last_link(mail_dir, prefix):
    files = sorted(glob.glob(os.path.join(mail_dir, "*.eml")), key=os.path.getmtime)
    msg = email.message_from_bytes(open(files[-1], "rb").read())
    for part in msg.walk():
        if part.get_content_type() == "text/plain":
            text = part.get_payload(decode=True).decode()
            m = re.search(re.escape(prefix) + r"\S+", text)
            if m:
                return m.group(0)
    return None


def main():
    out = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else os.path.join(REPO, "test-output", "account-page"))
    if not in_venv():
        py = os.path.join(VENV, "bin", "python")
        if not os.path.exists(py):
            print("test-account-page: no Playwright here – run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), out]))
    from playwright.sync_api import sync_playwright

    os.makedirs(out, exist_ok=True)
    subprocess.check_call(["cargo", "build", "-q", "-p", "ocw-server"], cwd=REPO)
    work = tempfile.mkdtemp(prefix="ocw-account-page-")
    mail = os.path.join(work, "mail")
    os.makedirs(mail)
    info = os.path.join(work, "info.json")
    env = dict(os.environ, OCW_AUTH_DEV_MAIL_DIR=mail)
    log = open(os.path.join(out, "server.log"), "w")
    server = subprocess.Popen([os.path.join(REPO, "target", "debug", "ocw-server"), "--auth-dev", "127.0.0.1:0",
                               "--auth-info-file", info, "--bots", "0"], env=env, stdout=log, stderr=log)
    shots = []
    try:
        for _ in range(150):
            if os.path.exists(info) and os.path.getsize(info) > 0:
                break
            time.sleep(0.2)
        issuer = json.load(open(info))["issuer"]
        print("accounts backend (development, mails to files):", issuer)
        exe = shutil.which("chromium") or shutil.which("chromium-browser") or shutil.which("google-chrome")
        with sync_playwright() as pw:
            browser = pw.chromium.launch(executable_path=exe, args=["--no-sandbox"])
            ctx = browser.new_context(viewport={"width": 1280, "height": 900}, locale="en-GB")
            page = ctx.new_page()

            def shot(name, what, html_only=False):
                """The page now shown, desktop and phone, light and dark (its
                HTML rendered again in fresh contexts with this one's cookies:
                the same page, no second request)."""
                html = page.content()
                for scheme in ("light", "dark"):
                    for label, size in (("desktop", (1280, 900)), ("phone", (390, 844))):
                        c = browser.new_context(viewport={"width": size[0], "height": size[1]},
                                                color_scheme=scheme, device_scale_factor=2 if label == "phone" else 1)
                        p = c.new_page()
                        p.set_content(html)
                        path = os.path.join(out, f"{name}-{label}-{scheme}.png")
                        p.screenshot(path=path, full_page=True)
                        shots.append((os.path.basename(path), f"{what} ({label}, {scheme})"))
                        c.close()

            # The home page's Log in.
            page.goto(issuer + "/account")
            check("signed out, /account shows the Log in page", page.title().startswith("Log in"), page.title())
            check("e-mail first, then Create, then Google",
                  page.locator('input[name="email"]').count() == 1
                  and page.get_by_text("No account? Create one").count() == 1
                  and page.get_by_text("Sign in with Google").count() == 1)
            shot("01-login", "Log in page (/account signed out → /authorize)")
            page.get_by_text("No account? Create one").click()
            check("Create an account offers e-mail and Google",
                  page.get_by_text("Use e-mail").count() == 1 and page.get_by_text("Use Google").count() == 1)
            shot("02-create", "Create an account: Use e-mail / Use Google")
            page.get_by_text("Use e-mail").click()
            page.fill('input[name="email"]', "ada.rider@example.org")
            page.fill('input[name="password"]', PW)
            page.fill('input[name="name"]', "Ada Rider")
            page.check('input[name="age"]')
            shot("03-signup", "Sign-up form from the Log in page")
            page.wait_for_timeout(2500)
            page.click("button.primary")
            check("check your mail", "Check your mail" in page.inner_text("h1"), page.inner_text("h1"))
            for _ in range(50):
                if glob.glob(os.path.join(mail, "*.eml")):
                    break
                time.sleep(0.2)
            link = last_link(mail, issuer + "/confirm?token=")
            page.goto(link)
            page.click("button.primary")
            page.wait_for_load_state()
            check("the link signs in: the account page", page.title().startswith("Your account")
                  and "Welcome!" in page.content(), page.url)
            shot("04-account", "Account page after the sign-up's link (welcome notice)")
            page.fill('input[name="name"]', "Ada Climber")
            page.get_by_role("button", name="Save the name").click()
            check("renamed", "Your rider name is saved" in page.content() and "Ada Climber" in page.content())
            shot("05-renamed", "Account page: rider renamed")
            # German.
            de = browser.new_context(viewport={"width": 1280, "height": 900}, locale="de-DE",
                                     storage_state=ctx.storage_state())
            dp = de.new_page()
            dp.goto(issuer + "/account")
            check("German account page", dp.title().startswith("Dein Konto"), dp.title())
            for scheme in ("light", "dark"):
                for label, size in (("desktop", (1280, 900)), ("phone", (390, 844))):
                    c = browser.new_context(viewport={"width": size[0], "height": size[1]}, color_scheme=scheme,
                                            device_scale_factor=2 if label == "phone" else 1)
                    p = c.new_page()
                    p.set_content(dp.content())
                    path = os.path.join(out, f"06-account-de-{label}-{scheme}.png")
                    p.screenshot(path=path, full_page=True)
                    shots.append((os.path.basename(path), f"Account page in German ({label}, {scheme})"))
                    c.close()
            de.close()
            page.goto(issuer + "/account/delete")
            check("delete page", page.title().startswith("Delete the account"))
            shot("07-delete", "Delete the account (recent sign-in: the tick only)")
            page.goto(issuer + "/account")
            page.get_by_role("button", name="Sign out", exact=True).first.click()
            check("signed out", "You are signed out" in page.inner_text("h1"), page.inner_text("h1"))
            shot("08-signed-out", "Signed out")
            page.goto(issuer + "/account")
            page.fill('input[name="email"]', "ada.rider@example.org")
            page.fill('input[name="password"]', PW)
            page.wait_for_timeout(2500)
            page.click("button.primary")
            page.wait_for_load_state()
            check("signed in again with e-mail and password",
                  page.title().startswith("Your account") and "Ada Climber" in page.content(), page.url)
            cookies = {c["name"]: c for c in ctx.cookies()}
            s = cookies.get("ocw_session", {})
            check("the session cookie is HttpOnly and SameSite=Lax",
                  s.get("httpOnly") is True and s.get("sameSite") == "Lax", s)
            browser.close()
        # The kiosk's device page (the Log in page's parts).
        import urllib.request
        req = urllib.request.Request(issuer + "/device_authorization", data=b"client_id=ocw-kiosk&scope=openid")
        uri = json.load(urllib.request.urlopen(req))["verification_uri_complete"]
        with sync_playwright() as pw:
            browser = pw.chromium.launch(executable_path=exe, args=["--no-sandbox"])
            ctx = browser.new_context(viewport={"width": 1280, "height": 900})
            page = ctx.new_page()
            page.goto(uri)
            check("device page with the Log in parts", page.get_by_text("No account? Create one").count() == 1)
            shot("09-device", "Kiosk device page: code, e-mail Log in, Create, Google")
            browser.close()
    finally:
        server.terminate()
        server.wait()
        shutil.rmtree(work, ignore_errors=True)
    with open(os.path.join(out, "index.md"), "w") as f:
        f.write("# The account page (spec 9.2 H6)\n\n")
        f.write("Real Chromium (Playwright) against `ocw-server --auth-dev` (fake Google, mails as files), "
                "made-up rider Ada Rider / ada.rider@example.org. `scripts/test-account-page.py`.\n\n")
        for name, what in shots:
            f.write(f"- `{name}` – {what}\n")
        f.write("\nSteps: " + ", ".join(("ok " if ok else "FAIL ") + w for w, ok in STEPS) + "\n")
    bad = [w for w, ok in STEPS if not ok]
    print(f"{len(STEPS) - len(bad)}/{len(STEPS)} steps ok; {len(shots)} screenshots in {out}")
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
