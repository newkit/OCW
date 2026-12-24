#!/usr/bin/env python3
"""Riding with others at a picked place (spec 3.2.1 *Riding with others at
a place*, 4.7.5 *A start picked in a room*), with a game server of this
checkout on an earth folder, all on 127.0.0.1:

    scripts/test-web-room-pick.py --earth EARTH_DIR [--dir target/web]
        [--server-bin target/release/ocw-server] [--bot-bin target/release/ocw-bot] [--desktop target/release/ocw-desktop]

The server rides the earth (its `latest`) near Andorra la Vella and has a
room `tuesday` near Vaduz with three `ocw-bot` riders. Chromium (Playwright, `make
deps-webkit`; WebGL 2, muted, made-up riders) at a phone's size, upright
and sideways: World -> Where to ride, a pick 1.7 km from the room's start
(*Ride here with others* first), a pick in Andorra 9 km from the main ride's start
(*Ride from here* as ever), the row pressed and the ride there, and – with
the room full – the reason with *Ride here alone*. With --desktop the same
pages in the desktop app (`drive.sh shot-wayland`, fresh folders).

Writes OUT/*.png, the logs and OUT/result.json; exit 1 if a check failed.
Never touches a deploy server: the script runs in a network namespace of its
own that has only the loopback (`unshare -n`), the world list is the local
site's and there is no accounts server.
"""
import argparse
import datetime
import importlib.util
import json
import math
import os
import subprocess
import sys
import time
import types
import urllib.parse
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
VENV = os.environ.get("PLAYWRIGHT_VENV", os.path.expanduser("~/.cache/ocw/playwright-venv"))
ROOM = (47.1560, 9.5130)
PICK = (47.1410, 9.5210)
FAR = (42.5676, 1.5976)
MAIN = "42.5078,1.5218"
ISOLATED = "OCW_LOOPBACK_ONLY"


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def loopback_only():
    """This script again where only 127.0.0.1 exists: an address of an app
    left at its default (the public server, its files site, its accounts)
    reaches nothing."""
    if os.environ.get(ISOLATED) == "1":
        return
    ns = ["unshare", "--map-current-user", "--keep-caps", "-n", "sh", "-c", 'ip link set lo up && exec "$@"', "sh"]
    if subprocess.call([*ns, "true"]) != 0:
        sys.exit("test-web-room-pick: no network namespace here (unshare -n): not run, it could reach a deploy server")
    os.environ[ISOLATED] = "1"
    os.execvp(ns[0], [*ns, sys.executable, os.path.abspath(__file__), *sys.argv[1:]])


def km(a, b):
    x = math.radians(b[1] - a[1]) * math.cos(math.radians((a[0] + b[0]) / 2))
    return 6371.0 * math.hypot(math.radians(b[0] - a[0]), x)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--earth", required=True)
    p.add_argument("--dir", default=os.path.join(ROOT, "target", "web"))
    p.add_argument("--server-bin", default=os.path.join(ROOT, "target", "release", "ocw-server"))
    p.add_argument("--bot-bin", default=os.path.join(ROOT, "target", "release", "ocw-bot"))
    p.add_argument("--desktop", default=None, metavar="APP")
    p.add_argument("--no-web", action="store_true")
    p.add_argument("--out", default=os.path.join(ROOT, "test-output", datetime.date.today().isoformat(),
                                                 "room-pick"))
    p.add_argument("--timeout", type=float, default=300.0)
    a = p.parse_args()
    loopback_only()
    with open(os.path.join(a.earth, "root.json")) as f:
        signer = json.load(f)["key"]["signed"]["root_key_id"]
    with open(os.path.join(ROOT, "crates", "ocw-worldstore", "keys", "preview-roots.json")) as f:
        trust = next((k["public_key"] for k in json.load(f) if k["key_id"] == signer), None)
    page = (f"world=/worlds/earth/root.json%23{MAIN}&free=1&auth=off&gpu=webgl2&quality=low"
            + (f"&trust-root={trust}" if trust else ""))
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        py = os.path.join(VENV, "bin", "python")
        if sys.executable == py or not os.path.exists(py):
            print("test-web-room-pick: no Playwright here - run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    sys.path.insert(0, HERE)
    lean, tw, wb = load("lean", "web-lean-grid.py"), load("test_web", "test-web.py"), load("web_browser", "web_browser.py")
    os.makedirs(a.out, exist_ok=True)
    results = []

    def check(name, ok, detail=""):
        results.append({"name": name, "ok": bool(ok), "detail": str(detail)[:600]})
        print(("PASS " if ok else "FAIL ") + f"{name}  {detail}", flush=True)

    def serve(label, max_riders):
        """The server and its site; (https URL, http origin, stop)."""
        o = types.SimpleNamespace(
            local_server=a.earth, dir=a.dir, earth_start=MAIN, zone="32N", bots=0, label=label,
            seconds=2400, server_bin=a.server_bin, query="", max_riders=max_riders,
            rooms=[f"tuesday=#{ROOM[0]},{ROOM[1]},Vaduz"])
        url, httpd, server, flags = lean.local_server(o, tw, a.out)
        plain = lean.serve_plain(httpd)
        origin = f"http://127.0.0.1:{plain.server_address[1]}"
        info = {}
        for _ in range(600):
            with urllib.request.urlopen(origin + "/join.json", timeout=5) as r:
                info = json.load(r)
            if any(r.get("state") == "open" for r in info.get("rooms", [])):
                break
            time.sleep(1)
        # Riders in the room, on its roads.
        link = urllib.parse.urlsplit(info["join"])
        blog = open(os.path.join(a.out, f"{label}-bots.log"), "w")
        bots = subprocess.Popen(
            [a.bot_bin, "--server", link.netloc, "--insecure-dev", "--room", "tuesday", "--riders",
             str(max_riders or 3), "--name-prefix", "Made-up-Rider", "--power", "120", "--seconds", "0",
             "--world", os.path.join(os.path.abspath(a.earth), "root.json") + f"#{ROOM[0]},{ROOM[1]}"],
            stdout=blog, stderr=subprocess.STDOUT)
        want = max_riders or 3
        for _ in range(60):
            with urllib.request.urlopen(origin + "/join.json", timeout=5) as r:
                info = json.load(r)
            if info["rooms"][0].get("riders") == want:
                break
            time.sleep(1)
        with open(os.path.join(a.out, f"{label}-join.json"), "w") as f:
            json.dump(info, f, indent=1)
        check(f"{label}: the room lists its riders", info["rooms"][0].get("riders") == want, info.get("rooms"))

        def stop():
            bots.terminate()
            bots.wait(timeout=30)
            server.terminate()
            server.wait(timeout=30)
            httpd.shutdown()
            plain.shutdown()

        return url.split("?")[0], origin, flags, stop

    def web(pw, base, flags, label, size, name, ride, full):
        browser = wb.mute_browser(pw.chromium.launch(executable_path=wb.find(), args=[
            "--mute-audio", "--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream",
            "--use-angle=swiftshader", "--enable-unsafe-swiftshader", *flags]))
        ctx = browser.new_context(viewport={"width": size[0], "height": size[1]}, has_touch=True,
                                  device_scale_factor=2, ignore_https_errors=True)
        pg = ctx.new_page()
        log = open(os.path.join(a.out, f"{label}.log"), "w")
        pg.on("console", lambda m: print(m.text, file=log, flush=True))
        pg.on("pageerror", lambda e: print(f"pageerror {e}", file=log, flush=True))

        def shot(what):
            pg.screenshot(path=os.path.join(a.out, f"{label}-{what}.png"), timeout=180000)

        def rides():
            pg.wait_for_function(
                "(() => { try { return window.ocwFrames > 20 && JSON.parse(window.ocw.steer() || '{}').riding; }"
                " catch (e) { return false; } })()", timeout=a.timeout * 1000)
            # The loading screen is gone.
            pg.wait_for_function("(e => !e || e.hidden || !e.classList.contains('loading'))"
                                 "(document.getElementById('ocw-status'))", timeout=a.timeout * 1000)

        def menu():
            return json.loads(pg.evaluate("window.ocw.menu()") or "{}")

        def wait_menu(pred, timeout=60.0):
            end = time.time() + timeout
            m = menu()
            while time.time() < end and not pred(m):
                pg.wait_for_timeout(200)
                m = menu()
            return m

        def console(line):
            pg.evaluate(f"window.ocw.console({json.dumps(line)})")
            pg.wait_for_timeout(700)

        def row(m, start):
            return next((i for i, t in enumerate(m.get("items") or []) if t.strip().startswith(start)), None)

        def tap(start):
            last = None
            for _ in range(60):
                pg.wait_for_timeout(200)
                m = menu()
                i = row(m, start)
                if i is not None and len(m["rows"]) == len(m["items"]) and m["rows"] == last:
                    break
                last = m["rows"]
            r = m["rows"][i]
            pg.touchscreen.tap(r[0] + r[2] / 2, r[1] + r[3] / 2)

        def pick(at):
            console("menu worlds")
            wait_menu(lambda m: m.get("title", "").startswith("Where"))
            pg.wait_for_timeout(6000)
            console(f"globe goto {at[0]} {at[1]} 12")
            pg.wait_for_timeout(4000)
            # The world list may still be coming (software rendering).
            for _ in range(20):
                console(f"world.pick {at[0]} {at[1]}")
                pg.wait_for_timeout(5000)
                m = menu()
                if row(m, "Ride") is not None:
                    break
            return m

        try:
            pg.goto(f"{base}?{page}&name={name}")
            rides()
            m = pick(FAR)
            check(f"{label}: far from a room only Ride from here",
                  row(m, "Ride from here") is not None and row(m, "Ride here with others") is None, m.get("items"))
            shot("pick-without-room")
            m = pick(PICK)
            if full:
                check(f"{label}: a full room is not offered", row(m, "Ride here with others") is None, m.get("items"))
                # It filled up after the list came: the line of the row.
                console("menu close")
                console(f"room.join tuesday {PICK[0]} {PICK[1]}")
                m = wait_menu(lambda m: row(m, "Ride here with others") is not None, 20)
                check(f"{label}: full is said, the ride alone beside it",
                      "full" in " ".join(m.get("items") or []) and row(m, "Ride here alone") is not None, m.get("items"))
                pg.wait_for_timeout(1000)
                shot("room-full")
                # The page of a room that is gone.
                pg.goto(f"{base}?together=1&room=wednesday&pick={PICK[0]},{PICK[1]}&auth=off&gpu=webgl2"
                        f"&quality=low&alone=world%3D%2Fworlds%2Fearth%2Froot.json%2523{PICK[0]}%2C{PICK[1]}%26free%3D1")
                pg.wait_for_selector(".ocw-wait-links a", timeout=60000)
                texts = pg.eval_on_selector_all(".ocw-wait-links a", "e => e.map(a => a.textContent)")
                check(f"{label}: the page of a room that is gone offers the ride alone",
                      "Ride here alone" in texts, texts)
                shot("room-gone")
                return
            first, second = row(m, "Ride here with others"), row(m, "Ride here alone")
            if second is None and size[1] < 500:
                # Two rows a page on a phone held sideways: the ride alone
                # is the first of the next.
                shot("pick-with-room")
                tap("Next")
                second = row(wait_menu(lambda m: row(m, "Ride here alone") is not None, 20), "Ride here alone")
                shot("pick-with-room-next")
                check(f"{label}: with others first, alone on the next page", first is not None and second == 0,
                      m.get("items"))
                return
            check(f"{label}: with others first, alone second",
                  first is not None and second == first + 1, m.get("items"))
            shot("pick-with-room")
            if not ride or first is None:
                return
            before = pg.url
            tap("Ride here with others")
            wait_menu(lambda m: row(m, "Ride now") is not None, 10)
            pg.wait_for_timeout(500)
            shot("ask")
            tap("Ride now")
            for _ in range(80):
                if pg.url != before and "room=tuesday" in pg.url:
                    break
                pg.wait_for_timeout(250)
            check(f"{label}: the page of the room", "room=tuesday" in pg.url and "pick=" in pg.url, pg.url[:300])
            pg.wait_for_function("!!(window.ocw && window.ocw.menu)", timeout=60000)
            rides()
            pg.wait_for_timeout(15000)
            shot("ride")
            console("menu place-info")
            here = " | ".join(wait_menu(lambda m: m.get("title", "").startswith("About")).get("items") or [])
            import re
            at = re.search(r"(-?\d+\.\d+)°? ?([NS]?),? *(-?\d+\.\d+)°? ?([EW]?)", here)
            d = km(PICK, (float(at[1]), float(at[3]))) if at else None
            check(f"{label}: the ride is at the picked place, not at the room's start",
                  d is not None and d < 0.6, f"{d} km; {here[:200]}")
        except Exception as e:  # noqa: BLE001 - reported as a failed check
            shot("error")
            check(f"{label}: no error", False, repr(e))
        finally:
            log.close()
            browser.close()

    def desktop(origin, label, jersey, name, cmds, seconds):
        t = lean.scratch("ocw-room-pick-")
        for d in ("cfg", "data", "cache", "activities"):
            os.makedirs(os.path.join(t, d))
        with open(os.path.join(t, "cfg", "riders.toml"), "w") as f:
            f.write(f'active = "{name}"\n\n[[rider]]\nname = "{name}"\nweight_kg = 63.0\nheight_cm = 171.0\n'
                    f'bike = "road"\njersey_color = "{jersey}"\n')
        env = dict(os.environ, OCW_CONFIG_DIR=t + "/cfg", OCW_DATA_DIR=t + "/data", OCW_WORLD_CACHE=t + "/cache",
                   OCW_ACTIVITIES_DIR=t + "/activities",
                   OCW_WORLD_CATALOGUE=f"{origin}/worlds/catalogue.json", OCW_ACCOUNT_SERVER="off",
                   OCW_AUDIO="off", OCW_APP=os.path.abspath(a.desktop), OCW_TEST_OUTPUT="off", OCW_SIZE="1600x900")
        args = [".claude/skills/run-ocw/drive.sh", "shot-wayland", os.path.join(a.out, f"{label}.png"), str(seconds),
                "--", "--no-args-file", "--virtual", "--bots", "0", "--no-audio", "--route", "hills", "--record",
                "false", "--cmd", "set display.quality low", "--cmd", f"set net.public_server {origin}/join.json"]
        for c in cmds:
            args += ["--at", c]
        with open(os.path.join(a.out, f"{label}.log"), "w") as f:
            code = subprocess.call(args, cwd=ROOT, env=env, stdout=f, stderr=subprocess.STDOUT)
        check(f"{label}: a picture", code == 0 and os.path.exists(os.path.join(a.out, f"{label}.png")), code)

    def globe(at):
        return ["6=menu worlds", f"16=globe goto {at[0]} {at[1]} 12", f"26=world.pick {at[0]} {at[1]}"]

    for label, limit in (("open", None), ("full", 2)):
        base, origin, flags, stop = serve(label, limit)
        try:
            if not a.no_web:
                with sync_playwright() as pw:
                    if limit is None:
                        web(pw, base, flags, "phone-390x844", (390, 844), "Ada%20Rider", True, False)
                        web(pw, base, flags, "phone-844x390", (844, 390), "Bea%20Climber", False, False)
                    else:
                        web(pw, base, flags, "phone-390x844-full", (390, 844), "Cem%20Rouleur", False, True)
            if a.desktop:
                go = f"room.join tuesday {PICK[0]} {PICK[1]}"
                if limit is None:
                    desktop(origin, "desktop-pick-with-room", "#1E88E5", "Dora Downhill", globe(PICK), 36)
                    desktop(origin, "desktop-pick-without-room", "#8E24AA", "Ella Tempo", globe(FAR), 36)
                    desktop(origin, "desktop-ride-with-others", "#F4511E", "Finn Sprinter",
                            [*globe(PICK), "30=menu close", f"31={go}"], 100)
                else:
                    desktop(origin, "desktop-room-full", "#43A047", "Gita Gravel",
                            [*globe(PICK), "30=menu close", f"31={go}"], 40)
        finally:
            stop()
    with open(os.path.join(a.out, "result.json"), "w") as f:
        json.dump(results, f, indent=1)
    sys.exit(0 if all(r["ok"] for r in results) else 1)


if __name__ == "__main__":
    main()
