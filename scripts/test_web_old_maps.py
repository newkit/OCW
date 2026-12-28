#!/usr/bin/env python3
"""Links to maps that are gone, in the page (spec 4.7.5 *The earth is the
only published map*).

    python3 scripts/test_web_old_maps.py [--shots DIR]

The page's real HTML and scripts (apps/web/web/, no app) in Chromium, opened
by links to a published per-region grid, with a made-up earth, a site without
one and one that does not answer: the address the page rides on with, and what
its card says and links. The rules themselves are tested in Node
(test_web_scripts.py); this is the page around them. Part of `make test-unit`
and of every merge check; without Playwright (`make deps-webkit`) it is
skipped and says so, like without a Chromium that starts; the merge check then
runs it on another machine (OCW_NEED_PLAYWRIGHT=1 makes that a failure).
"""
import argparse
import functools
import http.server
import json
import os
import re
import subprocess
import sys
import threading
from pathlib import Path

HERE = Path(__file__).resolve().parent
WEB = HERE.parent / "apps/web/web"
VENV = Path.home() / ".cache/ocw/playwright-venv/bin/python"

EARTH = {"signed": {"regions": [
    {"name": "black-forest-north", "version": "bf-north-1"},
    {"name": "hills", "version": "hills-main-1", "routes": [
        {"name": "Fictional Cañada (F-1)", "slug": "fictional-canada-f-1", "start": [28.2, -16.7]}]}]}}


def grid(version, rest):
    return f"?world=https%3A%2F%2Ffiles.invalid%2Fworlds%2Fgrid%2F{version}%2Froot.json%2328N{rest}"


AT = "https://files.invalid/worlds/earth/root.json#"
# name, query, what the site answers, the world and route ridden (or None),
# the card's heading and links.
GONE, SILENT = "This map is no longer available", "The map server does not answer"
CASES = [
    ("route-by-slug", grid("hills-main-1", "&route=fictional-canada-f-1"), EARTH,
     (AT + "28.200000,-16.700000", "Fictional Cañada (F-1)"), None, []),
    ("free-ride", grid("bf-north-1", "&free=1"), EARTH, (AT + "48.760600,8.239800", None), None, []),
    ("unknown-place", grid("hills-main-1", "&free=1&near=1380,300"), EARTH, None, GONE, ["Open the map", "Rides"]),
    ("no-earth", grid("hills-main-1", "&free=1"), 404, None, GONE, ["Rides"]),
    ("no-answer", grid("hills-main-1", "&route=fictional-canada-f-1"), None, None, SILENT, ["Try again", "Rides"]),
]
CARD = """() => {
  const head = document.querySelector(".ocw-wait-head");
  return head && {head: head.textContent, links: [...document.querySelectorAll(".ocw-wait-links a")].map((a) => a.textContent)};
}"""
RIDDEN = """() => { const q = new URLSearchParams(location.search); return [q.get("world"), q.get("route")]; }"""


class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *a):
        pass


def answer(site, route):
    """What the made-up site says: its earth, an HTTP status, or nothing."""
    cors = {"access-control-allow-origin": "*"}
    if route.request.url != AT[:-1] or site is None:
        route.abort()
    elif isinstance(site, int):
        route.fulfill(status=site, headers=cors)
    else:
        route.fulfill(status=200, headers=cors, content_type="application/json", body=json.dumps(site))


def run(shots):
    sys.path.insert(0, str(HERE))
    from playwright.sync_api import sync_playwright
    from web_browser import MUTE_FLAGS, find, mute_browser, not_here, skipped
    httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(WEB)))
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{httpd.server_address[1]}/"
    config = json.dumps({"channel": "preview", "server": "", "signin": "",
                         "start": [{"title": "An old ride", "query": CASES[0][1][1:]}]})
    bad = 0
    with sync_playwright() as pw:
        try:
            browser = mute_browser(pw.chromium.launch(executable_path=find(), args=["--no-proxy-server", *MUTE_FLAGS]))
        except Exception as e:  # noqa: BLE001
            if not not_here(e):
                raise
            return skipped("test_web_old_maps", f"chromium cannot start here ({not_here(e)})")
        for name, query, site, rides, head, links in CASES:
            pg = browser.new_page(viewport={"width": 1280, "height": 800})
            errors = []
            pg.on("pageerror", functools.partial(lambda to, e: to.append(str(e)), errors))

            pg.route(re.compile("^https:"), functools.partial(answer, site))
            pg.route(re.compile(r"/config\.json$"), lambda r: r.fulfill(status=200, content_type="application/json", body=config))
            pg.goto(base + query)
            try:
                if head:
                    pg.wait_for_function("() => document.querySelector('.ocw-wait-head')", timeout=15000)
                    got, want = pg.evaluate(CARD), {"head": head, "links": links}
                else:
                    pg.wait_for_function("() => location.search.includes('earth')", timeout=15000)
                    got, want = pg.evaluate(RIDDEN), list(rides)
                if shots:
                    pg.screenshot(path=os.path.join(shots, f"{name}.jpg"), type="jpeg")
                ok = got == want
                if ok and "Open the map" in links:
                    # A ride on the earth, not this page or the start page.
                    pg.click(".ocw-wait-links a:text-is('Open the map')")
                    pg.wait_for_function("() => location.search.includes('earth')", timeout=15000)
                    got = pg.evaluate(RIDDEN)
                    ok = got == [AT + "28.200000,-16.700000", None] and pg.evaluate(CARD) is None
            except Exception as e:  # noqa: BLE001
                ok, got = False, repr(e)
            ok = ok and not [e for e in errors if "before initialization" in e]
            bad += not ok
            print(f"{'ok  ' if ok else 'FAIL'} {name}" + ("" if ok else f": {got} {errors}"))
            pg.close()
        browser.close()
    print(f"test_web_old_maps: {len(CASES)} links, {bad} failed")
    return 1 if bad else 0


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--shots", default="")
    a = p.parse_args()
    try:
        import playwright  # noqa: F401
    except ImportError:
        if VENV.exists() and not os.environ.get("OCW_IN_VENV"):
            sys.exit(subprocess.call([str(VENV), str(Path(__file__).resolve()), *sys.argv[1:]],
                                     env={**os.environ, "OCW_IN_VENV": "1"}))
        sys.path.insert(0, str(HERE))
        from web_browser import skipped
        sys.exit(skipped("test_web_old_maps", "no Playwright here (make deps-webkit)"))
    if a.shots:
        os.makedirs(a.shots, exist_ok=True)
    sys.exit(run(a.shots))


if __name__ == "__main__":
    main()
