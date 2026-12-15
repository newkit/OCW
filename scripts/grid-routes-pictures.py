#!/usr/bin/env python3
"""Pictures of a grid's routes as the apps list them (spec 4.7.4 *The route
list in the root*): the desktop's Ride -> Host a ride route page on a grid no
ride opened, and the browser's Navi -> Routes on a grid.

    scripts/grid-routes-pictures.py --grid-src DIR --out DIR [--label after]
                                    [--version V] [--no-web] [--chromium PATH]

Copies the grid version in --grid-src (`grid.json`, `blocks/`, `tiles/`) into
OUT/site/worlds/grid/<V>/, signs its root with a throwaway test key made here
(`world-builder grid-root`: this checkout's – with the route list from v9.97,
without before; the secret keys are deleted afterwards, never committed) and
trusts that key's root in both apps. Then:

  desktop  the scene harness (fresh config, virtual trainer, no sound) on the
           Hills test route with `--streamed-world "NAME|ROOT#ZONE"`: the
           wizard's world page and its route page    -> OUT/desktop/
  web      this checkout's browser app (`make web`) serving the site, the page
           on the grid (free ride, lean): Navi -> Routes -> OUT/web-routes-*.jpg

Run it once per checkout (main: --label before; the branch: --label after)
on a build machine; every picture gets a line in OUT/index.md.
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
import urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def run(cmd, **kw):
    print("+ " + " ".join(cmd), flush=True)
    return subprocess.run(cmd, check=True, **kw)


def world_builder():
    run(["cargo", "build", "-q", "--release", "-p", "world-builder"])
    wb = os.path.join(ROOT, "target/release/world-builder")
    return wb if os.path.exists(wb) else wb + ".exe"


def prepare(wb, src, out, version):
    """The signed grid version under OUT/site; returns (root.json path, zone,
    zone name, root public key file, root public key hex)."""
    vd = os.path.join(out, "site", "worlds", "grid", version)
    shutil.rmtree(os.path.join(out, "site"), ignore_errors=True)
    os.makedirs(vd)
    shutil.copy(os.path.join(src, "grid.json"), vd)
    for d in ("blocks", "tiles"):
        if os.path.isdir(os.path.join(src, d)):
            shutil.copytree(os.path.join(src, d), os.path.join(vd, d))
    with open(os.path.join(vd, "..", "latest"), "w") as f:
        f.write(version + "\n")
    keys = tempfile.mkdtemp(prefix="ocw-grid-keys-", dir=out)
    try:
        run([wb, "keys", "init-root", "--name", "Grid route pictures test root", "--dir", keys],
            stdout=subprocess.DEVNULL)
        run([wb, "keys", "new-signing", "--name", "grid-pictures", "--root",
             os.path.join(keys, "root.key"), "--days", "2", "--out",
             os.path.join(keys, "grid.key")], stdout=subprocess.DEVNULL)
        run([wb, "grid-root", vd, "--key", os.path.join(keys, "grid.key"), "--version", version])
        pub = os.path.join(out, "test-root.pub.json")
        shutil.copy(os.path.join(keys, "root.pub.json"), pub)
    finally:
        # The throwaway secret keys never outlive the run.
        shutil.rmtree(keys, ignore_errors=True)
    with open(pub) as f:
        hexkey = json.load(f)["public_key"]
    with open(os.path.join(vd, "root.json")) as f:
        signed = json.load(f)["signed"]
    z = signed["zones"][0]
    print(f"root: zone {z['zone']} ({z['name']}), {len(z.get('routes', []))} route(s) listed",
          flush=True)
    return os.path.join(vd, "root.json"), z["zone"], z["name"], pub, hexkey


RIDER = """
active = "Bea Climber"

[[rider]]
name = "Bea Climber"
weight_kg = 61.0
ftp_w = 245
bike = "road"
frame_color = "#00897B"
jersey_color = "#FDD835"
helmet_color = "#263238"
kit = "band"
"""

NAV = ["0.6=character --seeded 11", "2=menu open", "2.4=menu down", "2.8=menu select",
       "3.2=menu down", "3.4=menu down", "3.6=menu down", "3.8=menu select"]


def desktop(root_url, zone, name, pub, out, label):
    # --streamed-world takes a URL: the site is served on this computer
    # (loopback is always a permitted files host).
    spec = f"{root_url}#{zone}"
    args = ["--route", "hills", "--bots", "3", "--streamed-world", f"{name}|{spec}",
            "--trust-root", pub]

    def scene(sname, desc, at, shot):
        return "\n".join([
            "[[scene]]",
            f"name = {json.dumps(sname)}",
            f"description = {json.dumps(desc)}",
            f"args = {json.dumps(args)}",
            f'riders = """{RIDER}"""',
            f"at = {json.dumps(at)}",
            f"shot = {shot}",
            "",
        ])

    toml = "\n".join([
        "[defaults]",
        'args = ["--virtual", "--window", "1920x1080"]',
        "",
        scene(f"host-grid-world-{label}",
              f"Ride -> Host a ride, world page ({label}): the grid named by --streamed-world, "
              "no ride opened it", NAV, 5),
        scene(f"host-grid-routes-{label}",
              f"Ride -> Host a ride, route page of a grid no ride opened ({label}): "
              "free ride and the routes the root lists", NAV + ["4.4=menu select"], 6.5),
    ])
    f = os.path.join(out, f"scenes-{label}.toml")
    with open(f, "w") as fh:
        fh.write(toml)
    d = os.path.join(out, "desktop")
    run([sys.executable, os.path.join(HERE, "render_scenes.py"), "--scenes", f, "--out", d])
    return d


def web(root_url_path, zone, hexkey, site, out, label, chromium, size):
    tw = load("test_web", "test-web.py")
    ws = load("web_serve", "web-serve.py")
    sys.path.insert(0, HERE)
    import web_browser  # noqa: E402
    import web_ui_test  # noqa: E402
    run(["make", "web"], cwd=ROOT)
    web_dir = os.path.join(ROOT, "target", "web")
    dest = os.path.join(web_dir, "worlds", "grid")
    shutil.rmtree(dest, ignore_errors=True)
    shutil.copytree(os.path.join(site, "worlds", "grid"), dest)
    chromium = chromium or web_browser.find()
    httpd = ws.server(web_dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    origin = f"http://127.0.0.1:{httpd.server_address[1]}"
    world = urllib.parse.quote(f"{origin}/{root_url_path}#{zone}", safe="")
    url = (f"{origin}/?world={world}&free=1&trust=dev&trust-root={hexkey}"
           f"&name=Bea+Climber&bots=2&routes=off")
    w, h = size.split("x")
    profile = tempfile.mkdtemp(prefix="ocw-chromium-", dir=out)
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    base = os.path.join(out, f"web-routes-{label}-{stamp}")
    log = open(base + ".log", "w")
    proc, cdp = tw.start_browser(chromium, tw.chromium_flags(profile, w, h), log)
    lines, shots = [], []
    try:
        targets = cdp.call("Target.getTargets", session=False)["targetInfos"]
        page = next(t for t in targets if t["type"] == "page")
        cdp.session = cdp.call("Target.attachToTarget",
                               {"targetId": page["targetId"], "flatten": True},
                               session=False)["sessionId"]
        for m in ("Runtime.enable", "Log.enable", "Page.enable", "Network.enable"):
            cdp.call(m)
        cdp.call("Emulation.setDeviceMetricsOverride",
                 {"width": int(w), "height": int(h), "deviceScaleFactor": 1, "mobile": False})
        ui = web_ui_test.UiTest(cdp, base, lines, out)
        mark = len(cdp.events)
        cdp.call("Page.navigate", {"url": url})
        end = time.time() + 180
        while time.time() < end:
            if any(e["method"] == "Runtime.consoleAPICalled"
                   and "local server running" in tw.console_text(e) for e in cdp.events[mark:]):
                break
            ui.pump(0.5)
        ui.pump(4.0)
        # The menu opens once the page is past "Getting ready": try again
        # until Navi -> Routes is open (as test-web-routes.py does).
        end = time.time() + 120
        while True:
            ui.close_menu()
            ui.console("menu open")
            ok = ui.open_item("Navi", "Navi") and ui.open_item("Routes", "Routes")
            ui.pump(1.0)
            m = ui.menu()
            if ok or time.time() > end:
                break
            ui.close_menu()
            ui.pump(3.0)
        lines.append(f"Navi -> Routes ({'opened' if ok else 'not opened'}): {m.get('items')}")
        print(lines[-1], flush=True)
        shots.append(cdp.screenshot(base + ".jpg"))
    finally:
        try:
            cdp.send("Browser.close", session=False)
            proc.wait(timeout=10)
        except Exception:  # noqa: BLE001
            proc.kill()
        shutil.rmtree(profile, ignore_errors=True)
        httpd.shutdown()
        log.write("\n".join(lines) + "\n")
        log.close()
    return shots, lines


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--grid-src", required=True, help="a grid version's folder (grid.json, blocks/, tiles/)")
    p.add_argument("--out", required=True)
    p.add_argument("--label", default="after")
    p.add_argument("--version", default="2026.12.15")
    p.add_argument("--no-web", action="store_true")
    p.add_argument("--chromium", default=None)
    p.add_argument("--size", default="1280x720")
    a = p.parse_args()
    out = os.path.abspath(a.out)
    os.makedirs(out, exist_ok=True)
    os.environ.setdefault("OCW_AUDIO", "off")
    wb = world_builder()
    root, zone, name, pub, hexkey = prepare(wb, os.path.abspath(a.grid_src), out, a.version)
    rows = []
    ws = load("web_serve", "web-serve.py")
    httpd = ws.server(os.path.join(out, "site"), stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    root_url = f"http://127.0.0.1:{httpd.server_address[1]}/worlds/grid/{a.version}/root.json"
    try:
        d = desktop(root_url, zone, name, pub, out, a.label)
    finally:
        httpd.shutdown()
    for f in sorted(os.listdir(d)):
        if f.endswith((".png", ".jpg")):
            rows.append(f"| {a.label} | desktop | {os.path.relpath(os.path.join(d, f), out)} |")
    if not a.no_web:
        shots, lines = web(f"worlds/grid/{a.version}/root.json", zone, hexkey,
                           os.path.join(out, "site"), out, a.label, a.chromium, a.size)
        for s in shots:
            rows.append(f"| {a.label} | browser | {os.path.relpath(s, out)} ({'; '.join(lines)}) |")
    with open(os.path.join(out, "index.md"), "a") as f:
        f.write("\n".join(rows) + "\n")
    print("\n".join(rows))


if __name__ == "__main__":
    main()
