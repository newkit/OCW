#!/usr/bin/env python3
"""Checks and screenshots of the home page on the game domain (spec 9.2 H1)
in the browser of the web tests (scripts/web_browser.py, headless
Chromium): the home page at desktop and phone width, the imprint, the
privacy policy and the Datenschutzerklärung. Checks that each page answers
200 with the policy headers and no cookie, that every picture and script is
the site's own, that the legal pages exist under their short names while
their templates and SHA256SUMS are hidden, and that the game server's paths
still answer: /status (the status page), /join.json and /stats.json.

    scripts/home-shots.py [--site URL] [--out DIR]

Writes OUT/NN-<name>.png and verdict.json; exits 0 when every check passed.
Run it on a build machine (marge), never on the deploy server.
"""

import argparse
import datetime
import json
import os
import re
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import web_browser  # noqa: E402

PHONE_UA = ("Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 "
            "(KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1")


def get(url):
    try:
        with urllib.request.urlopen(urllib.request.Request(url), timeout=60) as r:
            return r.status, dict(r.headers), r.read()
    except urllib.error.HTTPError as e:
        return e.code, dict(e.headers), b""


def shot(exe, url, out, size, phone=False):
    with tempfile.TemporaryDirectory(prefix="home-shot-") as prof:
        cmd = [exe, "--headless=new", "--no-sandbox", "--disable-gpu", "--hide-scrollbars", "--mute-audio",
               "--user-data-dir=" + prof, "--window-size=%d,%d" % size, "--virtual-time-budget=8000",
               "--screenshot=" + out]
        if phone:
            cmd += ["--user-agent=" + PHONE_UA, "--force-device-scale-factor=2"]
        r = subprocess.run(cmd + [url], capture_output=True, text=True, timeout=120)
    return r.returncode == 0 and os.path.isfile(out) and os.path.getsize(out) > 0


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--site", default="https://ocw.newk.it:44433/")
    ap.add_argument("--out", default=None)
    a = ap.parse_args(argv)
    site = a.site.rstrip("/") + "/"
    out = a.out or os.path.join("test-output", "home-" + datetime.datetime.now().strftime("%Y-%m-%d-%H%M%S"))
    os.makedirs(out, exist_ok=True)
    checks, ok = [], True

    def check(name, cond, note=""):
        nonlocal ok
        checks.append({"check": name, "ok": bool(cond), "note": note})
        ok &= bool(cond)

    for name in ("", "imprint", "privacy", "datenschutz"):
        st, hd, body = get(site + name)
        label = name or "home"
        h = {k.lower(): v for k, v in hd.items()}
        check("%s 200" % label, st == 200)
        csp = h.get("content-security-policy", "")
        check("%s CSP default-src 'self'" % label, "default-src 'self'" in csp and "unsafe-inline" not in csp
              and not re.search(r"https?://", csp), csp[:60])
        check("%s no cookie" % label, "set-cookie" not in h)
        check("%s nosniff, referrer policy" % label, h.get("x-content-type-options") == "nosniff"
              and "strict-origin" in h.get("referrer-policy", ""))
        page = body.decode("utf-8", "replace")
        srcs = re.findall(r'(?:src|href)="([^"]+)"', " ".join(re.findall(r"<(?:img|script|link)[^>]*>", page)))
        foreign = [u for u in srcs if re.match(r"(?i)^(https?:)?//", u)]
        check("%s loads only its own files" % label, not foreign, ", ".join(foreign[:3]))
        if name in ("imprint", "datenschutz", "privacy"):
            check("%s filled in" % label, "{{" not in page)
    _, _, home = get(site)
    for pic in re.findall(r'<img src="(/media/[^"]+)"', home.decode())[:3]:
        st, hd, _ = get(site.rstrip("/") + pic)
        check("picture answers", st == 200 and hd.get("Content-Type", "").startswith("image/"), pic)
    for hidden in ("imprint.tmpl.html", "SHA256SUMS"):
        st, _, _ = get(site + hidden)
        check("%s hidden" % hidden, st == 404, str(st))
    st, hd, body = get(site + "status")
    check("/status is the status page", st == 200 and b"/stats.json" in body, str(st))
    for j in ("join.json", "stats.json"):
        st, _, body = get(site + j)
        try:
            json.loads(body)
            good = st == 200
        except ValueError:
            good = False
        check("/%s answers JSON" % j, good, str(st))

    exe = web_browser.find()
    n = 0
    for name, url, size, phone in (("home-desktop", site, (1440, 3200), False),
                                   ("home-phone", site, (390, 2400), True),
                                   ("imprint-desktop", site + "imprint", (1280, 1800), False),
                                   ("privacy-desktop", site + "privacy", (1280, 2400), False),
                                   ("datenschutz-phone", site + "datenschutz", (390, 2400), True),
                                   ("status-desktop", site + "status", (1280, 1000), False)):
        n += 1
        path = os.path.join(out, "%02d-%s.png" % (n, name))
        check("screenshot %s" % name, shot(exe, url, path, size, phone), path)
    with open(os.path.join(out, "verdict.json"), "w") as f:
        json.dump({"ok": ok, "site": site, "checks": checks}, f, indent=1)
    for c in checks:
        print("%s %s %s" % ("ok  " if c["ok"] else "FAIL", c["check"], c["note"]))
    print("home-shots: %s → %s" % ("ok" if ok else "FAILED", out))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
