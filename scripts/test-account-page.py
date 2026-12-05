#!/usr/bin/env python3
"""The account pages in a real browser (spec 9.2 H6): headless Chromium
(Playwright) against a local development backend (`ocw-server --auth-dev`,
e-mail accounts on, every mail written as a .eml file – nothing is sent;
a made-up releases/latest.json for *Download OCW*), walking what a rider
does from the home page:

  Log in (/account, signed out) → the Log in page → No account? Create one
  → Create an account → Use e-mail → the sign-up form → "Check your mail" →
  the mailed link → Confirm my address → Overview (signed in, Download
  OCW) → Profile: rider name and language, one *Save changes* → Sign-in &
  security → Your data → the delete page → Sign out → Log in again with
  e-mail and password.

Each page is saved as a screenshot at desktop (1280 px) and phone (390 px)
width, light and dark, the overview and the profile also in German;
OUT/index.md lists them. Exit 0 when every step ended where it should. Made-up names only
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
from web_browser import MUTE_FLAGS, mute_browser  # noqa: E402  (no sound: spec 11.4)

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
    # Download OCW: a made-up release in the files site's latest.json shape.
    latest = os.path.join(work, "latest.json")
    base = "https://files.example.org/releases/v0.2.9/OpenCyclingWorld-0.2.9-5cf5ea02-"
    json.dump({"area": "releases", "version": "v0.2.9", "updated_unix": 1764547200,
               "files": [{"name": "OpenCyclingWorld-0.2.9-5cf5ea02-" + n, "sha256": "0" * 64, "size": size,
                          "url": base + n}
                         for n, size in (("linux-x86_64.tar.xz", 156301316), ("macos-arm64.dmg", 144862681),
                                         ("windows-x86_64.zip", 203228696), ("x86_64.AppImage", 150161912))]},
              open(latest, "w"))
    env = dict(os.environ, OCW_AUTH_DEV_MAIL_DIR=mail, OCW_AUTH_DEV_LATEST=latest)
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
            browser = mute_browser(pw.chromium.launch(executable_path=exe, args=["--no-sandbox", *MUTE_FLAGS]))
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
            check("the link signs in: the overview", page.title().startswith("Your account")
                  and "Welcome!" in page.content(), page.url)
            check("the tabs: Overview, Profile, Sign-in & security, Your data",
                  page.locator("nav.tabs a").all_inner_texts()
                  == ["Overview", "Profile", "Sign-in & security", "Your data"],
                  page.locator("nav.tabs a").all_inner_texts())
            check("Download OCW: 0.2.9, Linux first (a Linux browser), Play in the browser",
                  "0.2.9" in page.inner_text("#h-download + p")
                  and page.locator("ul.downloads li").first.get_attribute("data-platform") == "linux"
                  and page.get_by_text("Play in the browser").count() == 1
                  and page.get_by_text("All files and release notes").count() == 1)
            shot("04-overview", "Overview after the sign-up's link: rider, Download OCW (welcome notice)")
            page.get_by_role("link", name="Profile", exact=True).click()
            check("Profile: one form, one Save changes",
                  page.locator("form.profile").count() == 1
                  and page.locator("form.profile button").count() == 1
                  and page.get_by_role("button", name="Save changes").count() == 1)
            shot("05-profile", "Profile: rider name and the mails' language, one Save changes")
            page.fill('input[name="name"]', "x")
            page.select_option('select[name="lang"]', "de")
            page.get_by_role("button", name="Save changes").click()
            check("a wrong name saves nothing", page.locator("#name-error").count() == 1
                  and "Saved" not in page.content())
            shot("06-profile-error", "Profile: a wrong name, its error next to it, nothing saved")
            page.fill('input[name="name"]', "Ada Climber")
            page.select_option('select[name="lang"]', "de")
            page.get_by_role("button", name="Save changes").click()
            check("name and language saved together",
                  "Saved: rider name, language of our mails." in page.content()
                  and "Ada Climber" in page.content(), page.url)
            shot("07-profile-saved", "Profile: name and language saved with one button")
            page.get_by_role("link", name="Sign-in & security").click()
            check("Sign-in & security", page.get_by_role("button", name="Sign out everywhere").count() == 1
                  and page.get_by_role("button", name="Change the password").count() == 1)
            shot("08-security", "Sign-in & security: sign-ins, password, e-mail address, sessions")
            page.get_by_role("link", name="Your data").click()
            check("Your data", page.get_by_role("button", name="Download my data (JSON)").count() == 1)
            shot("09-data", "Your data: export, delete")
            # German.
            de = browser.new_context(viewport={"width": 1280, "height": 900}, locale="de-DE",
                                     storage_state=ctx.storage_state())
            dp = de.new_page()
            for path, name, what in (("/account", "10-overview-de", "Overview in German"),
                                     ("/account/profile", "11-profile-de", "Profile in German")):
                dp.goto(issuer + path)
                check(what, "lang=\"de\"" in dp.content(), dp.title())
                for scheme in ("light", "dark"):
                    for label, size in (("desktop", (1280, 900)), ("phone", (390, 844))):
                        c = browser.new_context(viewport={"width": size[0], "height": size[1]}, color_scheme=scheme,
                                                device_scale_factor=2 if label == "phone" else 1)
                        p = c.new_page()
                        p.set_content(dp.content())
                        f = os.path.join(out, f"{name}-{label}-{scheme}.png")
                        p.screenshot(path=f, full_page=True)
                        shots.append((os.path.basename(f), f"{what} ({label}, {scheme})"))
                        c.close()
            de.close()
            page.goto(issuer + "/account/delete")
            check("delete page", page.title().startswith("Delete the account"))
            shot("12-delete", "Delete the account (under Your data; recent sign-in: the tick only)")
            page.goto(issuer + "/account")
            page.get_by_role("button", name="Sign out", exact=True).first.click()
            check("signed out", "You are signed out" in page.inner_text("h1"), page.inner_text("h1"))
            shot("13-signed-out", "Signed out")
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
            browser = mute_browser(pw.chromium.launch(executable_path=exe, args=["--no-sandbox", *MUTE_FLAGS]))
            ctx = browser.new_context(viewport={"width": 1280, "height": 900})
            page = ctx.new_page()
            page.goto(uri)
            check("device page with the Log in parts", page.get_by_text("No account? Create one").count() == 1)
            shot("14-device", "Kiosk device page: code, e-mail Log in, Create, Google")
            browser.close()
    finally:
        server.terminate()
        server.wait()
        shutil.rmtree(work, ignore_errors=True)
    with open(os.path.join(out, "index.md"), "w") as f:
        f.write("# The account pages (spec 9.2 H6): Overview, Profile, Sign-in & security, Your data\n\n")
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
