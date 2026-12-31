#!/usr/bin/env python3
"""The start page's "VR" box (spec 14 Phase 10, 10G *The VR box*; Phase 14,
14I; 11.4).

    scripts/test-web-vr-box.py [--out test-output/web-vr-box] [--dir target/web]
                               [--cases pages,rides] [--software] [--python PYTHON]

Playwright (the venv of `make deps-webkit`) on target/web/ of `make web-xr`
(the page with the WebXR module beside it). These sites are served from it:

  xr      as published: the page and, under xr/, the VR page that
          scripts/web-preview-site.py's own `xr_site` makes; config.json as
          its `page_config` with "vr": "xr/";
  dev     `make web-xr` as it is built, its own config.json untouched: no
          start page and no box, ?xr=1 rides on the module beside the page;
  none    a site without a VR version (no "vr" key).

The case "pages", at 1280 x 800 and as a phone at 390 x 844: the box is under
"Open console"; unticked the ride links are the ones of before; ticked every
link leads to the VR version with xr=1, together with Open console, the kept
?bridge= and without the WebGL 2 box's part, which rests, and the rides on a real map say
that a small map is better in a headset; remembered after a
reload; disabled with its reason on a site without a VR version, in a browser
without WebXR and without a headset (the tick of before kept); ticked again
by itself when a headset is plugged in; the VR page has no box and a link
back; its Rides lead back to the normal page.

The case "rides" (a GPU, or --software): a ride opened by a click on its card
with the box ticked asks for ocw_web_webxr.js from xr/, shows Enter VR, and a click on that enters VR in the emulated Quest 3 with
a lit picture; unticked no WebXR file is asked for; ?xr=1 on a site with xr/
goes there; a sign-in coming back keeps the WebXR build.

The headset is the Immersive Web Emulation Runtime (scripts/fetch-iwer.sh),
injected as scripts/test-web-xr.py does. Pictures: OUT/web-vr-box-<time>-*.png.
"""
import argparse
import datetime
import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from web_browser import MUTE_FLAGS, mute_browser  # noqa: E402  (no sound: spec 11.4)

VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
SIZES = {"desktop": ((1280, 800), False), "phone": ((390, 844), True)}
NO_WEBXR = "Object.defineProperty(Navigator.prototype, 'xr', {configurable: true, get: () => undefined});"
# WebXR without a headset, and one plugged in later (window.plugIn()).
NO_HEADSET = """(() => { let there = false; const t = new EventTarget();
  t.isSessionSupported = () => Promise.resolve(there);
  Object.defineProperty(Navigator.prototype, 'xr', {configurable: true, get: () => t});
  window.plugIn = () => { there = true; t.dispatchEvent(new Event('devicechange')); }; })();"""
HEADSET = NO_HEADSET + "window.plugIn();"
BOX = """() => { const e = (i) => document.getElementById(i), v = e('ocw-start-vr'), c = e('ocw-start-console'),
    g = e('ocw-start-webgl2'), n = e('ocw-start-vr-note'), r = (x) => x.closest('label').getBoundingClientRect();
  return {ticked: v.checked, disabled: v.disabled, shown: v.getClientRects().length > 0, h: r(v).height,
    text: v.closest('label').textContent.trim(), note: n.hidden ? '' : n.textContent,
    under: r(v).top >= r(c).bottom - 0.5, wide: document.documentElement.scrollWidth <= innerWidth
      && n.getBoundingClientRect().right <= innerWidth && r(v).right <= innerWidth,
    webgl2: [g.checked, g.disabled],
    hints: [...document.querySelectorAll('#ocw-start a.ride')].map((a) => /smaller the map/.test(a.textContent)),
    links: [...document.querySelectorAll('#ocw-start a.ride')].map((a) => a.getAttribute('href'))}; }"""


def in_venv():
    try:
        import playwright  # noqa: F401
        return True
    except ImportError:
        return False


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def make_sites(build, top):
    """The sites (see the top) under TOP, hard-linked from the build.
    Returns the normal page's rides."""
    site = load("web_preview_site", "web-preview-site.py")
    rides = site.start_rides([], site.app_bytes(build))
    rides.insert(0, {"title": "Ride together", "text": "Everyone on the test server.", "query": "together=1"})
    rides.append({"title": "Made-up valley: free ride", "text": "A real map.", "query": "world=made-up&free=1"})
    shutil.copytree(build, os.path.join(top, "dev"), copy_function=os.link, ignore=shutil.ignore_patterns("worlds"))
    # A debug build skips Safari's release step. Give the preview fixture
    # its own copy so it passes the same check as the real site without
    # touching the developer's module or the dev fixture's hard link.
    xr_wasm = "ocw_web_webxr_bg.wasm"
    sizes = os.path.join(build, "sizes.txt")
    dev = False
    if os.path.isfile(sizes):
        with open(sizes) as f:
            dev = f.readline().split()[:2] == ["profile:", "dev"]
    for name in ("xr", "none"):
        d = os.path.join(top, name)
        ignore = ["worlds", "config.json"]
        if name == "xr" and dev:
            ignore.append(xr_wasm)
        shutil.copytree(build, d, copy_function=os.link, ignore=shutil.ignore_patterns(*ignore))
        config = site.page_config([], None, "test-web-vr-box", rides)
        # No request leaves the machine: no sign-in, no brand font, a server
        # of this test's own.
        config.update(signin="", brand_font="", server="https://localhost:1/join.json")
        if name == "xr":
            if dev and os.path.isfile(os.path.join(build, xr_wasm)):
                module = shutil.copyfile(os.path.join(build, xr_wasm), os.path.join(d, xr_wasm))
                subprocess.run([sys.executable, "-I", os.path.join(HERE, "wasm_simd_calls.py"), module], check=True)
            if not site.xr_site(d, [], d, "test-web-vr-box", {"version": "0", "commit": "", "commit_full": "",
                                                            "url": ""}):
                sys.exit("no WebXR module for xr/")
            path = os.path.join(d, "xr", "config.json")
            with open(path) as f:
                vr = json.load(f)
            vr.update(signin="", brand_font="", server=config["server"])
            with open(path, "w") as f:
                json.dump(vr, f)
            for f in ("ocw_web_webxr.js", "ocw_web_webxr_bg.wasm"):
                os.unlink(os.path.join(d, f))
            config["vr"] = "xr/"
        with open(os.path.join(d, "config.json"), "w") as f:
            json.dump(config, f)
    return [r["query"] for r in rides]


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/web-vr-box")
    p.add_argument("--cases", default="pages,rides")
    p.add_argument("--software", action="store_true", help="Chromium's WebGL 2 on SwiftShader")
    p.add_argument("--python", default=None)
    a = p.parse_args()
    if not in_venv():
        py = a.python or os.path.join(VENV, "bin", "python")
        if not os.path.exists(py):
            print("test-web-vr-box: no Playwright here – run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    from playwright.sync_api import sync_playwright

    ws = load("web_serve", "web-serve.py")
    missing = ws.missing_build(a.dir, ["ocw-xr.js", "ocw_web_webxr.js", "ocw_web_webxr_bg.wasm"])
    if missing:
        sys.exit(missing + "\n  (the WebXR build: make web-xr)")
    iwer = subprocess.run([os.path.join(HERE, "fetch-iwer.sh")], check=True,
                          capture_output=True, text=True).stdout.strip().splitlines()[-1]
    quest = load("test_web_xr", "test-web-xr.py").emulator_script(iwer, 1.45, "metaQuest3")
    web_browser = load("web_browser", "web_browser.py")
    os.makedirs(a.out, exist_ok=True)
    base = os.path.join(a.out, "web-vr-box-" + datetime.datetime.now().strftime("%Y%m%d-%H%M%S"))
    checks, lines, shots, t0 = [], [], [], time.time()
    summary = {"ok": False, "checks": checks, "shots": shots}

    def check(name, ok, detail=""):
        checks.append({"check": name, "ok": bool(ok), "detail": str(detail)[:800]})
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {str(detail)[:240]}", flush=True)

    # A developer's build has no start page, so it promises no VR box.
    with open(os.path.join(a.dir, "config.json")) as f:
        dev = json.load(f)
    check("make web-xr has no start page and its config.json names no VR page",
          dev.get("channel") == "dev" and "start" not in dev and "vr" not in dev, dev)

    # Next to the build: hard links need the same file system.
    top = tempfile.mkdtemp(prefix="vr-box-", dir=os.path.dirname(os.path.abspath(a.dir)))
    try:
        rides = make_sites(a.dir, top)
        check("the published site has the WebXR build under xr/ only",
              os.path.isfile(os.path.join(top, "xr", "xr", "ocw_web_webxr_bg.wasm"))
              and not os.path.exists(os.path.join(top, "xr", "ocw_web_webxr.js")))
        httpd = ws.server(top, stats={})
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        root = f"http://127.0.0.1:{httpd.server_address[1]}/"
        with sync_playwright() as pw:
            args = ["--ignore-gpu-blocklist", "--no-proxy-server", "--password-store=basic",
                    "--disable-features=WebGPU,WebGPUService", "--disable-blink-features=WebGPU"]
            args += (["--use-angle=swiftshader", "--enable-unsafe-swiftshader"] if a.software
                     else ["--enable-features=Vulkan", "--use-angle=vulkan"])
            browser = mute_browser(pw.chromium.launch(executable_path=web_browser.find(), args=[*args, *MUTE_FLAGS]))
            summary["browser"] = browser.version

            def open_page(size, script):
                (w, h), mobile = SIZES[size]
                ctx = browser.new_context(viewport={"width": w, "height": h}, device_scale_factor=1,
                                          is_mobile=mobile, has_touch=mobile)
                ctx.add_init_script(script)
                pg = ctx.new_page()
                pg.asked = []
                pg.on("request", lambda q: pg.asked.append(q.url))
                pg.on("console", lambda m: lines.append(f"[{size}] {time.time() - t0:7.2f} s  {m.type}: {m.text[:400]}"))
                pg.on("pageerror", lambda e: lines.append(f"[{size}] PAGEERROR {e}"))
                return pg

            def start(pg, url):
                pg.goto(url)
                pg.wait_for_selector("#ocw-start:not([hidden])", timeout=30000)
                pg.wait_for_function("() => !document.getElementById('ocw-start-vr-note').textContent.startsWith('Looking')")
                return pg.evaluate(BOX)

            def shot(pg, name):
                pg.evaluate("document.getElementById('ocw-start-vr').scrollIntoView({block: 'center'})")
                path = f"{base}-{name}.png"
                pg.screenshot(path=path)
                shots.append(path)

            def pages(size):
                pg = open_page(size, HEADSET)
                b = start(pg, root + "xr/")
                # The graphics box: "WebGL 2 with low graphics", on phones
                # "Full version" (the light one runs by itself).
                phone = SIZES[size][1]
                low = "&light=off" if phone else "&gpu=webgl2&quality=low"
                plain = ["?" + q for q in rides]
                check(f"{size}: the VR box is under Open console, off at first, finger-sized, inside the window",
                      b["shown"] and b["under"] and b["wide"] and not b["ticked"] and not b["disabled"]
                      and b["h"] >= 44 and b["text"].startswith("VR (") and not b["note"] and not any(b["hints"]), b)
                check(f"{size}: unticked, the ride links are the ones of before", b["links"] == plain, b["links"])
                shot(pg, f"{size}-unticked")
                pg.click("#ocw-start-vr")
                b = pg.evaluate(BOX)
                check(f"{size}: ticked, every ride link opens the VR page with xr=1",
                      b["links"] == ["xr/?" + q + "&xr=1" for q in rides], b["links"])
                check(f"{size}: … the graphics box rests and the note says why",
                      b["webgl2"] == [False, True] and ("the Full version box above" if phone else "the WebGL 2 box above") in b["note"] and "always draws with WebGL 2" in b["note"] and b["wide"], b)
                on_map = ["world=" in q or "together=" in q for q in rides]
                check(f"{size}: … the note and the rides on a real map say: start small in a headset",
                      b["note"].startswith("In a headset, start with a test route or a small map") and b["hints"] == on_map
                      and True in on_map and False in on_map, [b["note"], b["hints"]])
                shot(pg, f"{size}-ticked")
                pg.evaluate("document.querySelector('#ocw-start h2').scrollIntoView()")
                pg.screenshot(path=f"{base}-{size}-ticked-rides.png")
                shots.append(f"{base}-{size}-ticked-rides.png")
                pg.click("#ocw-start-vr")
                pg.click("#ocw-start-webgl2")
                b = pg.evaluate(BOX)
                check(f"{size}: unticked again, the graphics box counts again",
                      b["webgl2"] == [True, False] and b["links"] == ["?" + q + low for q in rides] and not b["note"]
                      and not any(b["hints"]), b)
                pg.click("#ocw-start-vr")
                pg.click("#ocw-start-console")
                b = pg.evaluate(BOX)
                check(f"{size}: with Open console: xr=1 and log=1",
                      b["links"] == ["xr/?" + q + "&xr=1&log=1" for q in rides], b["links"])
                b = start(pg, root + "xr/")
                check(f"{size}: both ticks stay after a reload",
                      b["ticked"] and b["links"] == ["xr/?" + q + "&xr=1&log=1" for q in rides], b)
                b = start(pg, root + "xr/?bridge=TEST-CODE")
                check(f"{size}: the kept query goes along", all(x.endswith("&xr=1&bridge=TEST-CODE&log=1") for x in b["links"]),
                      b["links"])
                b = start(pg, root + "none/")
                check(f"{size}: a site without a VR version: disabled, says why, today's links",
                      b["disabled"] and not b["ticked"] and b["note"] == "Not available: this site has no VR version."
                      and b["links"] == [x + "&log=1" for x in plain] and b["webgl2"] == [False, False] and b["wide"], b)
                # The VR page itself.
                b = start(pg, root + "xr/xr/")
                back = pg.evaluate("(() => { const p = document.getElementById('ocw-start-vr-site');"
                                   " return p.hidden ? null : p.querySelector('a').href; })()")
                check(f"{size}: the VR page has no box and a link to the normal page",
                      not b["shown"] and back == root + "xr/", [b["shown"], back])
                shot_page = f"{base}-{size}-vr-page.png"
                pg.evaluate("document.getElementById('ocw-start-vr-site').scrollIntoView({block: 'center'})")
                pg.screenshot(path=shot_page)
                shots.append(shot_page)
                # Ride together there asks the server; its Rides lead back.
                pg.goto(root + "xr/xr/?together=1&xr=1")
                pg.wait_for_selector(".ocw-wait.unreachable", timeout=30000)
                links = pg.evaluate("[...document.querySelectorAll('.ocw-wait-links a')].map((x) => [x.textContent, x.href])")
                check(f"{size}: Ride together asks the VR page's server; its Rides lead back to the normal page",
                      any(u.startswith("https://localhost:1/join.json") for u in pg.asked)
                      and [h for t, h in links if t.startswith("Rides")] == [root + "xr/"], links)
                pg.context.close()

                pg = open_page(size, NO_WEBXR)
                b = start(pg, root + "xr/")
                check(f"{size}: a browser without WebXR: disabled, says why, today's links",
                      b["disabled"] and b["note"] == "Not available: this browser has no VR (WebXR)."
                      and b["links"] == plain, b)
                pg.click("#ocw-start-vr", force=True)
                check(f"{size}: … a click does not tick it", not pg.evaluate(BOX)["ticked"])
                shot(pg, f"{size}-disabled-no-webxr")
                pg.context.close()

                pg = open_page(size, NO_HEADSET)
                pg.goto(root + "xr/")
                pg.evaluate("localStorage.setItem('ocw.start.vr', '1')")
                b = start(pg, root + "xr/")
                check(f"{size}: no headset: disabled, says why, today's links, though ticked before",
                      b["disabled"] and not b["ticked"] and b["note"] == "Not available: this browser finds no VR headset."
                      and b["links"] == plain and b["wide"], b)
                shot(pg, f"{size}-disabled-no-headset")
                pg.evaluate("window.plugIn()")
                pg.wait_for_function("() => document.getElementById('ocw-start-vr').checked", timeout=5000)
                b = pg.evaluate(BOX)
                check(f"{size}: a headset plugged in: the tick of before is back",
                      not b["disabled"] and b["links"][0].startswith("xr/?"), b)
                pg.context.close()

            def ride_through(site, want):
                """A ride opened by its card with the box ticked, into VR."""
                pg = open_page("desktop", quest)
                b = start(pg, root + site + "/")
                check(f"ride {site}: the emulated headset's browser may tick the box", not b["disabled"], b["note"])
                pg.click("#ocw-start-vr")
                pg.click("#ocw-start a.ride:has-text('Hills')")
                pg.wait_for_function("() => window.ocwXr && window.ocwXr.state().state === 'offered'", timeout=240000)
                mine = [u[len(root):].split("?")[0] for u in pg.asked if "ocw_web" in u]
                check(f"ride {site}: it loads the WebXR build and no other",
                      want in mine and want.replace(".js", "_bg.wasm") in mine
                      and all("webxr" in u for u in mine), mine)
                for line in ("weather.transition instant", "weather clear", "time 2026-06-21 12:00", "time pause"):
                    pg.evaluate("(l) => window.ocw.console(l)", line)
                bar = pg.evaluate("document.querySelector('#ocw-preview-bar a').href")
                check(f"ride {site}: Rides leads back to the normal page", bar == root + site + "/", bar)
                button = pg.wait_for_selector("#ocw-xr-enter:not([hidden]):not([disabled])", timeout=240000)
                pg.wait_for_timeout(2000)
                pg.screenshot(path=f"{base}-ride-{site}-offered.png")
                shots.append(f"{base}-ride-{site}-offered.png")
                button.click()
                pg.wait_for_function("() => { const s = window.ocwXr.state(); return s.state === 'running' && s.frames > 30"
                                     " && s.health && s.health.judged; }", timeout=240000)
                s = pg.evaluate("window.ocwXr.state()")
                check(f"ride {site}: Enter VR shows the ride in the headset",
                      s["health"].get("picture") == "ok" and (s["health"].get("lit") or 0) > 0.2 and not s.get("failed"),
                      {k: s.get(k) for k in ("state", "frames", "health", "failed")})
                pg.screenshot(path=f"{base}-ride-{site}-in-vr.png")
                shots.append(f"{base}-ride-{site}-in-vr.png")
                pg.context.close()

            def asks(site, script, query, before=""):
                """The app's files a page asks for (the first module)."""
                pg = open_page("desktop", script)
                if before:
                    pg.goto(root + site + "/credits-none")  # the origin's storage, no page of ours
                    pg.evaluate(before)
                pg.goto(root + site + "/" + query)
                end = time.time() + 60
                while time.time() < end and not any("ocw_web" in u for u in pg.asked):
                    pg.wait_for_timeout(100)
                pg.wait_for_timeout(500)
                got = [u[len(root):].split("?")[0] for u in pg.asked if "ocw_web" in u]
                pg.context.close()
                return got

            def rides_case():
                ride_through("xr", "xr/xr/ocw_web_webxr.js")
                got = asks("xr", quest, "?route=hills&gpu=webgl2&quality=low")
                check("ride: unticked, the WebGL 2 build as before", got and all("webgl2" in u for u in got), got)
                got = asks("xr", quest, "?route=hills&xr=1")
                check("ride: ?xr=1 on a site with xr/ goes there", "xr/xr/ocw_web_webxr.js" in got
                      and not any("webgl2" in u for u in got), got)
                got = asks("dev", quest, "?route=hills&xr=1")
                check("ride: ?xr=1 on a page of make web-xr loads the WebXR build beside it", "dev/ocw_web_webxr.js" in got
                      and not any("webgl2" in u for u in got), got)
                got = asks("dev", quest, "?code=made-up&state=made-up",
                           "sessionStorage.setItem('ocw.account.pending', JSON.stringify({query: '?route=hills&xr=1'}))")
                check("ride: a sign-in coming back keeps the WebXR build", "dev/ocw_web_webxr.js" in got
                      and not any("webgl2" in u for u in got), got)

            for case in a.cases.split(","):
                for name, run in ([(f"pages {s}", lambda s=s: pages(s)) for s in SIZES] if case == "pages"
                                  else [("rides", rides_case)]):
                    try:
                        run()
                    except Exception as e:  # noqa: BLE001
                        check(f"{name}: the run finished", False, repr(e))
            browser.close()
        httpd.shutdown()
    finally:
        shutil.rmtree(top, ignore_errors=True)
    bad = [t for t in lines if "PAGEERROR" in t and "control flow" not in t]
    check("no uncaught page errors", not bad, bad)
    summary["ok"] = all(c["ok"] for c in checks)
    with open(base + ".json", "w") as f:
        json.dump(summary, f, indent=1)
    with open(base + ".log", "w") as f:
        f.write("\n".join(lines) + "\n")
    print(f"{sum(c['ok'] for c in checks)} of {len(checks)} checks passed; {len(shots)} pictures; {base}.json")
    sys.exit(0 if summary["ok"] else 1)


if __name__ == "__main__":
    main()
