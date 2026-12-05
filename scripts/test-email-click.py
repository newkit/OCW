#!/usr/bin/env python3
"""A mailed link clicked in a real browser (spec 9.2 H5): Chromium opens a
"webmail" page on another site (http://localhost:PORT, the backend is on
127.0.0.1 – another site), follows the link there (a cross-site top-level
navigation, as from a webmail), and presses the page's one button at once
(< 2 s) – filling in a new password first with --password. Checks the page
it ends on and saves screenshots of both pages.

  test-email-click.py LINK EXPECT OUT_PREFIX [--password PW]

Exit 0 when the page after the button has the heading EXPECT. The bug this
guards (2026-11-30): the pages were served with Referrer-Policy:
no-referrer, so the browser sent `Origin: null` with the form and every
form was refused as "The page expired". Needs Playwright (make
deps-webkit) and the system Chromium. Made-up names only."""

import argparse
import http.server
import html
import os
import shutil
import subprocess
import sys
import threading
import time
from web_browser import MUTE_FLAGS, mute_browser  # noqa: E402  (no sound: spec 11.4)

VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")


def in_venv():
    try:
        import playwright  # noqa: F401
        return True
    except ImportError:
        return False


def webmail(link):
    """A one-page "webmail" on localhost with the link in it."""
    body = (f'<!doctype html><title>Mail</title><p>Confirm your address: '
            f'<a id="link" href="{html.escape(link)}">open the link</a></p>').encode()

    class H(http.server.BaseHTTPRequestHandler):
        def log_message(self, *a):
            pass

        def do_GET(self):
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.end_headers()
            self.wfile.write(body)

    s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
    threading.Thread(target=s.serve_forever, daemon=True).start()
    return f"http://localhost:{s.server_address[1]}/"


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("link")
    p.add_argument("expect")
    p.add_argument("out")
    p.add_argument("--password")
    a = p.parse_args()
    if not in_venv():
        py = os.path.join(VENV, "bin", "python")
        if not os.path.exists(py):
            print("test-email-click: no Playwright here – run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    from playwright.sync_api import sync_playwright

    exe = shutil.which("chromium") or shutil.which("chromium-browser") or shutil.which("google-chrome")
    mail = webmail(a.link)
    origins = []
    with sync_playwright() as pw:
        browser = mute_browser(pw.chromium.launch(executable_path=exe, args=["--no-sandbox", *MUTE_FLAGS]))
        page = browser.new_page(viewport={"width": 1280, "height": 860})
        page.on("request", lambda r: r.method == "POST" and origins.append(r.headers.get("origin")))
        page.goto(mail)
        page.click("#link")
        page.wait_for_load_state()
        page.screenshot(path=f"{a.out}-page.png")
        t0 = time.monotonic()
        if a.password:
            page.fill('input[name="password"]', a.password)
        page.click("button.primary")
        page.wait_for_load_state()
        took = time.monotonic() - t0
        page.screenshot(path=f"{a.out}-done.png")
        heading = page.inner_text("h1")
        browser.close()
    ok = heading.strip() == a.expect
    print(f"{'ok' if ok else 'FAIL'}: clicked {took:.1f} s after the page; ended on \"{heading}\"; "
          f"the form's Origin: {origins}")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
