#!/usr/bin/env python3
"""Screenshots of the OCW Build Diary's site on the deploy server (spec 11.6,
OCW-ART ART-PROJECT 6.4) in the browser of the web tests (scripts/
web_browser.py, headless Chromium): the home page, a day page and both on a
phone-sized window; checks that each page answers 200, that its pictures
and videos come only from the site or the files domain, and that a sample
of the full-size files answers.

    scripts/art-site-shots.py [--site URL] [--files URL] [--day YYYY-MM-DD] [--out DIR]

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
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import web_browser  # noqa: E402

PHONE_UA = ("Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 "
            "(KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1")


def get(url, method="GET", rng=None):
    req = urllib.request.Request(url, method=method, headers={"Range": rng} if rng else {})
    with urllib.request.urlopen(req, timeout=60) as r:
        return r.status, dict(r.headers), r.read() if method == "GET" else b""


def shot(exe, url, out, size, phone=False):
    with tempfile.TemporaryDirectory(prefix="art-site-shot-") as prof:
        cmd = [exe, "--headless=new", "--no-sandbox", "--disable-gpu", "--hide-scrollbars", "--mute-audio",
               "--user-data-dir=" + prof, "--window-size=%d,%d" % size, "--virtual-time-budget=8000",
               "--screenshot=" + out]
        if phone:
            cmd += ["--user-agent=" + PHONE_UA, "--force-device-scale-factor=2"]
        r = subprocess.run(cmd + [url], capture_output=True, text=True, timeout=120)
    return r.returncode == 0 and os.path.isfile(out) and os.path.getsize(out) > 0


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--site", default="https://ocw-art.newk.it:44433/")
    ap.add_argument("--files", default="https://ocw-files.newk.it:44433/art/")
    ap.add_argument("--day", default=None, help="the day page (default: the newest on the home page)")
    ap.add_argument("--out", default=None)
    a = ap.parse_args(argv)
    out = a.out or os.path.join("test-output", "art-site-" + datetime.datetime.now().strftime("%Y-%m-%d-%H%M%S"))
    os.makedirs(out, exist_ok=True)
    exe = web_browser.find()
    checks, ok = [], True

    def check(name, cond, note=""):
        nonlocal ok
        checks.append({"check": name, "ok": bool(cond), "note": note})
        ok &= bool(cond)

    st, hd, home = get(a.site)
    home = home.decode()
    check("home 200", st == 200)
    check("home CSP", "default-src 'self'" in hd.get("Content-Security-Policy", ""))
    days = re.findall(r'href="days/(\d{4}-\d{2}-\d{2})/"', home)
    day = a.day or (days[0] if days else None)
    check("home lists days", bool(days), "%d days" % len(set(days)))
    pages = {"home": a.site}
    if day:
        pages["day"] = a.site + "days/%s/" % day
        st, _, dp = get(pages["day"])
        dp = dp.decode()
        check("day 200", st == 200, day)
        srcs = re.findall(r'(?:src|poster)="([^"]+)"', home + dp)
        foreign = [u for u in srcs if u.startswith(("http:", "https:", "//")) and not u.startswith(a.files)]
        check("only the site and the files domain", not foreign, ", ".join(foreign[:3]))
        data = json.loads(dp.split('type="application/json">')[1].split("</script>")[0].replace("<\\/", "</"))
        full = [i["u"] for i in data["items"] if i.get("u")]
        check("items link full size", bool(full), "%d of %d" % (len(full), len(data["items"])))
        for u in full[:3] + [x for x in full if x.endswith((".mp4", ".webm"))][:1]:
            st, hd2, _ = get(u, rng="bytes=0-99")
            check("full size answers", st in (200, 206), u.rsplit("/", 1)[-1])
        vids = re.findall(r'<video[^>]* src="([^"]+)"', dp)
        for v in vids[:1]:
            st, _, _ = get(v, rng="bytes=0-99")
            check("day video answers", st in (200, 206), v.rsplit("/", 1)[-1])
    n = 0
    for name, url in pages.items():
        for label, size, phone in (("desktop", (1440, 1000), False), ("phone", (390, 844), True)):
            n += 1
            path = os.path.join(out, "%02d-%s-%s.png" % (n, name, label))
            check("screenshot %s %s" % (name, label), shot(exe, url, path, size, phone), path)
    with open(os.path.join(out, "verdict.json"), "w") as f:
        json.dump({"ok": ok, "site": a.site, "day": day, "checks": checks}, f, indent=1)
    for c in checks:
        print("%s %s %s" % ("ok  " if c["ok"] else "FAIL", c["check"], c["note"]))
    print("art-site-shots: %s → %s" % ("ok" if ok else "FAILED", out))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
