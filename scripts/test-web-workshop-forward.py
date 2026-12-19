#!/usr/bin/env python3
"""The ride app's workshop deep link goes to the workshop app (spec 14 Phase 4,
4Q, decision 2026-12-19, D1 (a); 11.4).

    scripts/test-web-workshop-forward.py [--out test-output/web-workshop-forward]

The page layer only: apps/web/web/index.html is served under /ride/ (no wasm
build needed, everything but the page is answered empty) and /ride/workshop/
by a stub page. Checks, in headless Chromium (muted):
  - /ride/?open=workshop, open=mirror and open=dressing-room land on
    /ride/workshop/ with the same query (return=, auth=) and the #signin=
    fragment intact;
  - a plain /ride/, /ride/?route=hills and /ride/?open=other stay on /ride/.
Needs Playwright (`make deps-webkit` makes its venv; started once from there).
"""
import argparse
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
PAGE = os.path.join(ROOT, "apps", "web", "web", "index.html")
STUB = "<!doctype html><title>workshop app stub</title><body id=stub>"
RET = "https%3A%2F%2Fexample.test%2Faccount%3Fa%3D1"

# (url path + query + fragment, expected final path, expected query, expected fragment)
CASES = [
    ("/ride/?open=workshop", "/ride/workshop/", "?open=workshop", ""),
    ("/ride/?open=mirror", "/ride/workshop/", "?open=mirror", ""),
    ("/ride/?open=dressing-room", "/ride/workshop/", "?open=dressing-room", ""),
    (f"/ride/?open=workshop&return={RET}#signin=ABC123", "/ride/workshop/", f"?open=workshop&return={RET}", "#signin=ABC123"),
    (f"/ride/?open=mirror&return={RET}&auth=off", "/ride/workshop/", f"?open=mirror&return={RET}&auth=off", ""),
    ("/ride/", "/ride/", "", ""),
    ("/ride/?route=hills&bots=1", "/ride/", "?route=hills&bots=1", ""),
    ("/ride/?open=other", "/ride/", "?open=other", ""),
]


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", default="test-output/web-workshop-forward")
    a = ap.parse_args()
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        py = os.path.join(VENV, "bin", "python")
        if os.environ.get("OCW_FWD_REEXEC") or not os.path.exists(py):
            sys.exit("test-web-workshop-forward: Playwright cannot be imported (make deps-webkit)")
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]], env=dict(os.environ, OCW_FWD_REEXEC="1")))
    sys.path.insert(0, HERE)
    import web_browser
    from web_browser import MUTE_FLAGS
    page_html = open(PAGE, encoding="utf-8").read()
    failures = []
    with sync_playwright() as pw:
        browser = web_browser.mute_browser(pw.chromium.launch(executable_path=web_browser.find(), args=[*MUTE_FLAGS]))
        for url, path, query, frag in CASES:
            pg = browser.new_context().new_page()
            seen = []

            def handle(route, request):
                u = request.url.split("://", 1)[1].split("/", 1)[1].split("?")[0]
                seen.append("/" + u)
                if "/" + u == "/ride/" or "/" + u == "/ride/index.html":
                    route.fulfill(status=200, content_type="text/html", body=page_html)
                elif "/" + u == "/ride/workshop/":
                    route.fulfill(status=200, content_type="text/html", body=STUB)
                else:
                    route.fulfill(status=200, content_type="text/plain", body="")

            pg.route("**/*", handle)
            pg.goto("http://ocw.test" + url)
            pg.wait_for_timeout(1500)
            loc = pg.evaluate("[location.pathname, location.search, location.hash]")
            # the signin script strips #signin= from the address bar on the ride page only
            ok = loc[0] == path and loc[1] == query and loc[2] == frag
            if path == "/ride/workshop/":
                ok = ok and pg.evaluate("!!document.getElementById('stub')")
            print(f"{'ok  ' if ok else 'FAIL'} {url} -> {''.join(loc)}", flush=True)
            if not ok:
                failures.append(url)
            pg.context.close()
        browser.close()
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
