#!/usr/bin/env python3
"""Assembles the browser app's public preview site (spec §14 Phase 10 B8a).

    scripts/web-preview-site.py [--build target/web-preview]
        [--worlds target/web-preview-worlds/release] [--out target/web-preview-site]
        [--crates crates.json] [--build-id TEXT] [--max-mb 1000] [--no-materials]
        [--xr-build target/web-preview-xr]
        [--workshop-build target/web-preview-workshop] [--commit SHA] [--version X.Y.Z]

Inputs:
  --build    the preview build (`scripts/build-web.sh --preview`)
  --worlds   the preview's world assets: the GitHub pre-release
             `web-preview-worlds` downloaded (`gh release download`), or
             target/web-preview-worlds/release/ of
             scripts/publish-preview-worlds.sh. preview-worlds.json maps each
             asset to its path in the site; every file is checked against
             its SHA-256 there (and the app checks the signature chain and
             every chunk again).
  --crates   optional `cargo metadata --format-version 1 --filter-platform
             wasm32-unknown-unknown` output: the Rust crates compiled into
             the module, listed with their licences on the credits page.
  --xr-build optional: the WebXR preview build (`make web-preview-xr`:
             `WEB_GPU=webxr scripts/build-web.sh --preview`), published
             under xr/ (spec 14 Phase 14, 14I Q6 (a): VR test builds at
             /xr/ next to the normal preview, which stays as it is). Its
             page shares the site's worlds (../worlds/), its rides open
             the WebXR module (xr=1), its credits link goes to the site's.
             The normal page's config.json then says so ("vr": "xr/"): its
             start page's VR box opens the rides there.
             Skipped with a note when the directory has no WebXR module.
  --workshop-build optional: the workshop app's preview build (`make
             workshop-web-preview`: `WEB_APP=workshop scripts/build-web.sh
             --preview`), published under workshop/ (spec 14 Phase 4, 4Q:
             served beside the browser app at /workshop/). Its config.json
             names the public accounts server; no worlds.

Writes OUT/: the build (index.html, the two modules, ocw-voice.js, ocw-gpu.js, the
logo), worlds/ in the `world-builder publish` layout, config.json (the
page configuration: worlds/, the public server's join info and voice
(PUBLIC_SERVER, spec 11.5 *Join info*; --no-server: none), no sign-in, the
start page's rides), credits.html (attribution, licences, the privacy note),
licenses/ (the font's OFL), .nojekyll, version.json (version, commit), and site.txt (its first lines
`version X.Y.Z` and `commit SHA`, then every file with its size). Fails when the site is over
--max-mb (default 1000: GitHub Pages holds 1 GB; our own release site passes
1300, Makefile PREVIEW_MAX_MB). --no-materials leaves the texture set
(materials/, about 140 MB) out: the page draws flat surfaces. GitHub Pages
needs it to stay under its limit (spec 14 Phase 10 B8a).
"""

import argparse
import gzip
import hashlib
import html
import json
import os
import re
import shutil
import subprocess
import sys
import tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
REPO = "https://github.com/newkit/OCW"

# The built-in test routes (ocw_world::Route::test_hills / test_loop).
TEST_RIDES = [
    {"title": "Hills (test route)",
     "text": "A 3.9 km loop with climbs and descents from −10 % to +12 %, a gravel stretch, 5 bots.",
     "query": "route=hills"},
    {"title": "Loop (test route)",
     "text": "A rolling 4 km loop with one climb of about 30 m, 5 bots.",
     "query": "route=loop"},
]

# The public server (spec 11.5 *Join info*; since 11.6 Q1 (b) the deploy
# server, its HTTPS on port 443): the page
# fetches its join info at runtime (the WebTransport URL and the
# certificate hashes change at renewals and restarts) and joins with
# ?together=1; voice goes to its voice server over wss://. `world` is the
# package it rides (its manifest id, as the preview's worlds name it): the
# start page's ride needs it among the preview's worlds (the same package
# file, or the road graphs differ).
PUBLIC_SERVER = {
    "join": "https://ocw.newk.it/join.json",
    "voice": "wss://ocw.newk.it",
    # The accounts service (spec 9.2 H3): the page signs in there (Settings
    # -> Account; ocw_client::public::PUBLIC_ACCOUNT_SERVER, a test keeps the
    # two equal), its client ocw-web allowing this page as the redirect.
    "signin": "https://ocw.newk.it/id",
    "world": "europe/spain/tenerife",
    # The brand font for the headings (spec 3.2.7 *Brand font*): served by
    # the public server with CORS for the preview's origin, never copied
    # into the site; the page keeps Oswald when it cannot fetch it.
    "font": "https://ocw.newk.it/fonts/gobold-uplow.otf",
}

BUILD_FILES = ("index.html", "ocw_web.js", "ocw_web_bg.wasm", "ocw_web_webgl2.js",
               "ocw_web_webgl2_bg.wasm", "ocw-voice.js", "ocw-gpu.js", "ocw-log.js", "ocw-xr.js", "ocw-profile.js", "ocw-net-worker.js", "ocw-room-wait.js", "ocw-old-maps.js", "ocw-junction.js", "ocw-here.js", "ocw-look.js", "ocw.svg", "sizes.txt",
               # Add to Home Screen (spec 3.2.3): the manifest and its icons.
               "manifest.webmanifest", "ocw-256.png", "ocw-512.png",
               # The headings' open font (spec 3.2.7 *Brand font*; never the brand font).
               "fonts/Oswald-Bold.ttf",
               # Voice (B5) with the public server: LiveKit's JS SDK and its licence.
               "livekit-client.umd.js", "livekit-client.LICENSE.txt")


def release_info(commit="", version="", build_id=""):
    """The version and commit this site is built from (the same two values
    the apps show: the workspace version of Cargo.toml and the short commit
    of the build id, ocw-web's `build_id`), as a dict: version, commit
    (short, as the apps show it), commit_full (for the link; the short one
    when no checkout is at hand) and url. `commit` is the full or short sha
    (else `git rev-parse HEAD`; else the first word of `build_id`)."""
    if not version:
        with open(os.path.join(ROOT, "Cargo.toml"), "rb") as f:
            version = tomllib.load(f)["workspace"]["package"]["version"]
    if not commit:
        try:
            commit = subprocess.run(["git", "-C", ROOT, "rev-parse", "HEAD"], capture_output=True,
                                    text=True, check=True).stdout.strip()
        except (OSError, subprocess.CalledProcessError):
            commit = ""
    if not commit:
        commit = (build_id.split() or [""])[0]
    full = commit.removesuffix("-dirty")
    if not re.fullmatch(r"[0-9a-f]{7,40}", full):
        full = ""
    short = full[:8] if len(full) > 8 else full
    if commit.endswith("-dirty") and short:
        short += "-dirty"
    return {"version": version, "commit": short, "commit_full": full,
            "url": f"{REPO}/commit/{full}" if full else ""}


def footer_html(info):
    """A small footer line for a generated page: "Open Cycling World X.Y.Z
    (commit abcdef12)", the commit linking to GitHub."""
    e = html.escape
    text = f"Open Cycling World {e(info['version'])}"
    if info["commit"]:
        c = e(info["commit"])
        text += (f' (commit <a href="{e(info["url"])}">{c}</a>)' if info["url"] else f" (commit {c})")
    return ('<footer id="ocw-site-version" style="margin:24px auto 12px;max-width:860px;padding:0 16px;'
            'font:12px system-ui,sans-serif;color:#8892a0;text-align:center">' + text + "</footer>\n")


def with_footer(page, info):
    """`page` with the footer before </body> (appended when it has none)."""
    f = footer_html(info)
    return page.replace("</body>", f + "</body>", 1) if "</body>" in page else page + f


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for b in iter(lambda: f.read(1 << 20), b""):
            h.update(b)
    return h.hexdigest()


def place(src, dst):
    os.makedirs(os.path.dirname(dst), exist_ok=True)
    try:
        os.link(src, dst)
    except OSError:
        shutil.copyfile(src, dst)


def materials(build, out):
    """The material library's texture set of the build (spec 4.6; its
    index.json and packs) under OUT/materials/; returns the folder for
    config.json, or None (flat surfaces)."""
    src = os.path.join(build, "materials")
    if not os.path.isfile(os.path.join(src, "index.json")):
        print(f"note: {src}/index.json missing: flat surfaces (scripts/fetch-materials.sh --web)")
        return None
    names = [f["file"] for f in json.load(open(os.path.join(src, "index.json")))["files"]]
    for f in ["index.json", "CREDITS.md", *names]:
        place(os.path.join(src, f), os.path.join(out, "materials", f))
    return "materials/"


def worlds(index_dir, out):
    """Places the world assets; returns the worlds of preview-worlds.json
    with their manifests."""
    path = os.path.join(index_dir, "preview-worlds.json")
    if not os.path.isfile(path):
        sys.exit(f"{path} missing: download the release (gh release download web-preview-worlds)"
                 " or run scripts/publish-preview-worlds.sh")
    index = json.load(open(path))
    found = []
    for w in index["worlds"]:
        for site_path, asset in w["files"].items():
            src = os.path.join(index_dir, asset)
            if not site_path.startswith("worlds/") or ".." in site_path.split("/"):
                sys.exit(f"{asset}: bad site path {site_path}")
            got = sha256(src)
            if got != w["sha256"][asset]:
                sys.exit(f"{asset}: SHA-256 {got} is not the one in preview-worlds.json")
            place(src, os.path.join(out, site_path))
        manifest = next(p for p in w["files"] if p.endswith("/manifest.json"))
        w["manifest"] = json.load(open(os.path.join(out, manifest)))["signed"]
        w["package_path"] = next(p for p in w["files"] if p.endswith(".ocwpkg"))
        w["release"] = index.get("release", "web-preview-worlds")
        found.append(w)
    return found


# The line speed the start page's load times are given for (a typical
# home connection; the time scales linearly).
LINE_MBIT = 50


def load_time(nbytes, mbit=LINE_MBIT):
    """How long a download takes at `mbit` Mbit/s, rounded for people."""
    s = nbytes * 8 / (mbit * 1e6)
    if s < 1:
        return "under 1 s"
    if s < 90:
        return f"about {s:.0f} s"
    return f"about {s / 60:.0f} min"


def built_with_simd(build):
    """Q10 (a): the live page serves the SIMD builds – scripts/build-web.sh
    checked cargo's modules (scripts/wasm_features.py) and says so in
    sizes.txt."""
    sizes = os.path.join(build, "sizes.txt")
    if not os.path.isfile(sizes):
        return False
    with open(sizes) as f:
        return "wasm features: +simd128" in f.read()


def check_modules(build, make, files=BUILD_FILES):
    """Check the modules the site actually copies. Reading them again
    catches a file replaced or truncated after the build wrote sizes.txt."""
    if not built_with_simd(build):
        sys.exit(f"{build}: not built with WebAssembly SIMD (sizes.txt): rebuild with {make}")
    for name in files:
        path = os.path.join(build, name)
        if not name.endswith("_bg.wasm") or not os.path.isfile(path):
            continue
        r = subprocess.run([sys.executable, "-I", os.path.join(ROOT, "scripts", "wasm_simd_calls.py"),
                            path, "--check"], capture_output=True, text=True)
        if r.returncode:
            reason = (r.stdout + r.stderr).strip() or f"check exited with {r.returncode}"
            sys.exit(f"{build}: not padded for Safari ({name}: {reason}): rebuild with {make}")


MODULES = (("ocw_web_bg.wasm", "ocw_web.js"), ("ocw_web_webgl2_bg.wasm", "ocw_web_webgl2.js"))
# The WebXR build's files (14I W1; ocw-web's features webgl2,webxr) and the
# page files it needs beside them.
XR_MODULES = (("ocw_web_webxr_bg.wasm", "ocw_web_webxr.js"),)
XR_FILES = ("index.html", "ocw_web_webxr.js", "ocw_web_webxr_bg.wasm", "ocw-voice.js", "ocw-gpu.js", "ocw-log.js",
            "ocw-xr.js", "ocw-profile.js", "ocw-net-worker.js", "ocw-room-wait.js", "ocw-old-maps.js", "ocw-junction.js", "ocw-here.js", "ocw-look.js", "ocw.svg", "sizes.txt", "manifest.webmanifest", "ocw-256.png", "ocw-512.png",
            "fonts/Oswald-Bold.ttf")


def app_bytes(build, modules=MODULES):
    """The app's first download: both wasm modules are built, the page loads
    one, served gzip-compressed by GitHub Pages (B8a) – so the larger
    gzipped module plus its JS glue."""
    best = 0
    for wasm, js in modules:
        w = os.path.join(build, wasm)
        if not os.path.isfile(w):
            continue
        with open(w, "rb") as f:
            n = len(gzip.compress(f.read(), 6))
        j = os.path.join(build, js)
        n += os.path.getsize(j) if os.path.isfile(j) else 0
        best = max(best, n)
    return best


def size_line(app, world=0):
    """The ride card's download line: what is fetched on the first visit and
    how long it takes at LINE_MBIT; everything is cached for the next one."""
    if not world:
        return (f"Download: {app / 1e6:.0f} MB (the app), {load_time(app)} at {LINE_MBIT} Mbit/s;"
                " no world data.")
    return (f"Download: {app / 1e6:.0f} MB app + up to {world / 1e6:.0f} MB world, streamed while you ride"
            f" (all of it: {load_time(app + world)} at {LINE_MBIT} Mbit/s); cached for the next visit.")


def xr_site(xr_build, found, out, build_id="", info=None, server=None):
    """The WebXR preview under OUT/xr/ (14I Q6 (a)): the XR build's page and
    module, a config.json with the site's worlds (../worlds/) and the rides
    with xr=1, a credits.html that leads to the site's. Returns the number
    of files placed (0: no WebXR module in xr_build, skipped)."""
    if not os.path.isfile(os.path.join(xr_build, "ocw_web_webxr_bg.wasm")):
        print(f"note: {xr_build}/ocw_web_webxr_bg.wasm missing: no /xr/ (make web-preview-xr)")
        return 0
    # Q10 (a): /xr/ serves a SIMD build too.
    check_modules(xr_build, "make web-preview-xr", XR_FILES)
    xr = os.path.join(out, "xr")
    os.makedirs(xr, exist_ok=True)
    n = 0
    for f in XR_FILES:
        src = os.path.join(xr_build, f)
        if os.path.isfile(src):
            place(src, os.path.join(xr, f))
            n += 1
    rides = [dict(r, query=r["query"] + "&xr=1") for r in start_rides(found, app_bytes(xr_build, XR_MODULES))]
    config = {
        "channel": "preview",
        "worlds": "../worlds/",
        # The normal page's VR box opens every ride here, Ride together too:
        # the same server, its voice with the site's copy of LiveKit's SDK.
        "server": PUBLIC_SERVER["join"] if server else "", "voice": PUBLIC_SERVER["voice"] if server else "",
        "voice_sdk": "../livekit-client.umd.js",
        "signin": PUBLIC_SERVER["signin"], "brand_font": PUBLIC_SERVER["font"],
        # The normal ride page (the way back).
        "home": "../",
        "build": (build_id + " · WebXR").strip(" ·"),
        "start": rides,
    }
    # The site's texture set, if it has one.
    if os.path.isfile(os.path.join(out, "materials", "index.json")):
        config["materials"] = "../materials/"
    with open(os.path.join(xr, "config.json"), "w") as f:
        json.dump(config, f, indent=2, ensure_ascii=False)
        f.write("\n")
    with open(os.path.join(xr, "credits.html"), "w") as f:
        f.write(with_footer('<!doctype html><meta charset="utf-8"><title>Credits</title>'
                            '<meta http-equiv="refresh" content="0; url=../credits.html">'
                            '<a href="../credits.html">Credits</a>\n', info or release_info(build_id=build_id)))
    return n + 2


# The workshop app's files (4Q; `WEB_APP=workshop scripts/build-web.sh`).
WORKSHOP_FILES = ("index.html", "ocw_workshop.js", "ocw_workshop_bg.wasm", "ocw_workshop_webgl2.js",
                  "ocw_workshop_webgl2_bg.wasm", "ocw-gpu.js", "ocw-workshop.svg", "ocw-workshop-256.png",
                  "manifest.webmanifest", "sizes.txt")


def workshop_site(build, out, build_id="", info=None):
    """The workshop app under OUT/workshop/ (spec 14 Phase 4, 4Q): its page,
    both modules, a config.json with the public accounts server and a
    credits.html that leads to the site's. Returns the number of files
    placed (0: no workshop module in `build`, skipped)."""
    if not os.path.isfile(os.path.join(build, "ocw_workshop_bg.wasm")):
        print(f"note: {build}/ocw_workshop_bg.wasm missing: no /workshop/ (make workshop-web-preview)")
        return 0
    check_modules(build, "make workshop-web-preview", WORKSHOP_FILES)
    dst = os.path.join(out, "workshop")
    os.makedirs(dst, exist_ok=True)
    n = 0
    for f in WORKSHOP_FILES:
        src = os.path.join(build, f)
        if os.path.isfile(src):
            place(src, os.path.join(dst, f))
            n += 1
    config = {
        "channel": "preview",
        "signin": PUBLIC_SERVER["signin"],
        "build": (build_id + " · Workshop").strip(" ·"),
    }
    with open(os.path.join(dst, "config.json"), "w") as f:
        json.dump(config, f, indent=2, ensure_ascii=False)
        f.write("\n")
    with open(os.path.join(dst, "credits.html"), "w") as f:
        f.write(with_footer('<!doctype html><meta charset="utf-8"><title>Credits</title>'
                            '<meta http-equiv="refresh" content="0; url=../credits.html">'
                            '<a href="../credits.html">Credits</a>\n', info or release_info(build_id=build_id)))
    return n + 2


def public_server(found, enabled=True):
    """The public server's world among the preview's (None: no riding
    together on this site)."""
    if not enabled:
        return None
    w = next((w for w in found if w["id"] == PUBLIC_SERVER["world"]), None)
    if w is None:
        print(f"warning: world {PUBLIC_SERVER['world']} (the public server's) is not among the"
              " preview's worlds: no riding together", file=sys.stderr)
    return w


def together_ride(w, app=0):
    """The start page's ride on the public server (index.html fetches its
    join info for ?together=1)."""
    return {
        "title": f"Ride together: {w['name']} (public server)",
        "text": "Free ride with everyone on the public server, with voice chat (your voice starts off: M).",
        "size": size_line(app, w["bytes"]),
        "query": "together=1",
    }


def page_config(found, server, build_id, start, worlds="worlds/"):
    """config.json: the worlds, the public server's join info and voice
    when it rides one of them, the accounts service (sign-in, 9.2 H3)."""
    return {
        "channel": "preview",
        "worlds": worlds,
        "server": PUBLIC_SERVER["join"] if server else "",
        "voice": PUBLIC_SERVER["voice"] if server else "",
        "signin": PUBLIC_SERVER["signin"],
        "brand_font": PUBLIC_SERVER["font"],
        "build": build_id,
        "start": start,
    }


def start_rides(found, app=0, server=None):
    rides = [dict(r, size=size_line(app)) for r in TEST_RIDES]
    if server:
        rides.insert(0, together_ride(server, app))
    for w in found:
        for r in w["routes"]:
            rides.append({
                "title": f"{w['name']}: {r['name']}",
                "text": f"{r['km']:.1f} km on real roads.",
                "size": size_line(app, w["bytes"]),
                "query": f"world={w['id']}&route={r['slug']}",
            })
        rides.append({
            "title": f"{w['name']}: free ride",
            "text": "Ride wherever the roads go; junctions take their default exit.",
            "size": size_line(app, w["bytes"]),
            "query": f"world={w['id']}&free=1",
        })
    return rides


def crates_table(path):
    """The Rust crates in ocw-web's build for wasm32 (normal dependencies),
    with their licences."""
    meta = json.load(open(path))
    pkgs = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    start = next(p["id"] for p in meta["packages"] if p["name"] == "ocw-web")
    seen, todo = set(), [start]
    while todo:
        i = todo.pop()
        if i in seen:
            continue
        seen.add(i)
        for d in nodes[i].get("deps", []):
            if any(k.get("kind") is None for k in d.get("dep_kinds", [])):
                todo.append(d["pkg"])
    rows = []
    for i in seen:
        p = pkgs[i]
        if p.get("source") is None:  # our own crates
            continue
        rows.append((p["name"], p["version"], p.get("license") or "see the crate",
                     p.get("repository") or f"https://crates.io/crates/{p['name']}"))
    return sorted(rows)


def credits(found, crates, out, info=None):
    e = html.escape
    sec = []
    for w in found:
        m = w["manifest"]
        items = "".join(
            f"<li><b>{e(a['source'])}</b> – {e(a['notice'])}<br><span class=dim>Licence: {e(a['licence'])}"
            + (f" · <a href=\"{e(a['url'])}\">{e(a['url'])}</a>" if a.get("url") else "")
            + "</span></li>"
            for a in m.get("attribution", []))
        pkg_url = w["package_path"]
        asset = w["files"][pkg_url]
        rel = f"{REPO}/releases/download/{w['release']}/{asset}"
        sec.append(f"""
<h3>{e(w['name'])} (world package {e(w['id'])}, version {w['version']})</h3>
<ul>{items}</ul>
<p><b>The road graph (ODbL).</b> The package's road graph – section <code>GRPH</code> of
<code>{e(os.path.basename(pkg_url))}</code>: roads, junctions, names, widths and elevation profiles derived from
OpenStreetMap – is a Derivative Database under the
<a href="https://opendatacommons.org/licenses/odbl/1-0/">Open Database License 1.0</a> and is offered
under that licence. Download it with the package: <a href="{e(pkg_url)}">from this site</a> or
<a href="{e(rel)}">from the GitHub release</a> (the manifest next to it has its SHA-256). The format is
described in <a href="{REPO}/blob/main/SPECIFICATION.md">SPECIFICATION.md</a> §4.7; the code that writes
and reads it (<code>world-builder</code>, <code>ocw-world</code>) is in the repository.</p>""")
    manifest = tomllib.load(open(os.path.join(ROOT, "assets/materials.toml"), "rb"))
    mats = "".join(
        f"<tr><td>{e(m.get('name', m['id']))}</td><td>{e(m.get('title', ''))}</td>"
        f"<td>{e(m.get('author', ''))}</td><td>{e(m.get('license', ''))}</td>"
        f"<td><a href=\"{e(m['source'])}\">source</a></td></tr>"
        for m in manifest.get("material", []) if m.get("source"))
    models = tomllib.load(open(os.path.join(ROOT, "artwork/3dmodels/manifest.toml"), "rb"))
    model_licences = sorted({a["license"] for a in models.get("asset", [])})
    os.makedirs(os.path.join(out, "licenses"), exist_ok=True)
    shutil.copyfile(os.path.join(ROOT, "crates/ocw-render/assets/fonts/OFL.txt"),
                    os.path.join(out, "licenses/FiraMono-OFL.txt"))
    shutil.copyfile(os.path.join(ROOT, "crates/ocw-render/assets/fonts/OFL-Oswald.txt"),
                    os.path.join(out, "licenses/Oswald-OFL.txt"))
    crate_rows = ""
    if crates:
        crate_rows = (f"<p>{len(crates)} Rust crates are compiled into the module, each under its own licence:</p>"
                      "<details><summary>The crates and their licences</summary><table><tr><th>Crate</th>"
                      "<th>Version</th><th>Licence</th></tr>"
                      + "".join(f"<tr><td><a href=\"{e(r)}\">{e(n)}</a></td><td>{e(v)}</td><td>{e(l)}</td></tr>"
                                for n, v, l, r in crates)
                      + "</table></details>")
    page = f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Credits and privacy – Open Cycling World</title>
<link rel="icon" href="ocw.svg" type="image/svg+xml">
<style>
  :root {{ color-scheme: dark; }}
  body {{ margin: 0; background: #10141a; color: #d8dee9; font: 16px/1.55 system-ui, sans-serif; }}
  main {{ max-width: 860px; margin: 0 auto; padding: 32px 16px 48px; }}
  h1 {{ font-size: 26px; margin: 0 0 8px; }} h2 {{ font-size: 20px; margin: 32px 0 8px; }}
  h3 {{ font-size: 17px; margin: 20px 0 6px; }}
  a {{ color: #88c0d0; }} code {{ font-size: 14px; }}
  .dim {{ color: #aab4c3; font-size: 14px; }}
  li {{ margin-bottom: 6px; }}
  table {{ border-collapse: collapse; font-size: 14px; width: 100%; display: block; overflow-x: auto; }}
  td, th {{ text-align: left; padding: 3px 10px 3px 0; border-bottom: 1px solid #2c3644; vertical-align: top; }}
  details {{ margin: 8px 0; }} summary {{ cursor: pointer; color: #88c0d0; }}
</style>
</head>
<body>
<main>
<p><a href="./">← Open Cycling World browser preview</a></p>
<h1>Credits, licences and privacy</h1>
<p>Open Cycling World is open source: the code is dual-licensed MIT / Apache-2.0
(<a href="{REPO}">{REPO}</a>). This page lists the data and assets in the browser preview.</p>

<h2>Map and world data</h2>
<p>Map data © <a href="https://www.openstreetmap.org/copyright">OpenStreetMap contributors</a>, available under the
<a href="https://opendatacommons.org/licenses/odbl/1-0/">Open Database License (ODbL) 1.0</a>. The worlds are built
from OpenStreetMap and open elevation, imagery and forest data by OCW's <code>world-builder</code>; no map
images or tile servers are used. Each world names its sources:</p>
{''.join(sec)}
<p>The built-in test routes (Hills, Loop) are generated by the app.</p>
<p>The compass correction in Look around uses the
<a href="https://www.ncei.noaa.gov/products/world-magnetic-model">World Magnetic Model 2025</a>
(NOAA NCEI and the British Geological Survey, public domain).</p>

<h2>Models, fonts and textures</h2>
<ul>
<li><b>Bikes, riders and props:</b> model files made by OCW (<code>artwork/3dmodels/</code>, exported by <code>crates/ocw-assets</code>), own work, licence
{e(' / '.join(model_licences))}.</li>
<li><b>Fonts:</b> Fira Mono (Mozilla, Carrois Apostrophe), SIL Open Font License 1.1 –
<a href="licenses/FiraMono-OFL.txt">licence text</a>; the headings in Oswald Bold (The Oswald Project
Authors), SIL Open Font License 1.1 – <a href="licenses/Oswald-OFL.txt">licence text</a>. Where the
brand font Gobold Uplow (Situjuh Nazara, commercial licence) is served by the public server, the headings use it
instead; it is not part of this site or of the code.</li>
<li><b>Textures</b> of the ground, roads, houses, bikes and clothes: CC0 (ambientCG, Poly Haven), converted by
OCW:
<details><summary>The textures</summary><table>
<tr><th>Material</th><th>Title</th><th>Author</th><th>Licence</th><th></th></tr>{mats}</table></details></li>
<li><b>Voice chat:</b> LiveKit's JavaScript SDK (<code>livekit-client</code>, LiveKit, Inc., Apache-2.0) –
<a href="livekit-client.LICENSE.txt">licence text</a>.</li>
</ul>

<h2>Software</h2>
<p>The app is written in Rust with the <a href="https://bevyengine.org">Bevy</a> engine (MIT / Apache-2.0)
and compiled to WebAssembly with <code>wasm-bindgen</code> and binaryen's <code>wasm-opt</code>.</p>
{crate_rows}

<h2 id="privacy">Privacy</h2>
<ul>
<li><b>No tracking:</b> no analytics, no cookies, no advertising; an account only if you sign in. The page loads only from
this site; riding alone it does not call other servers.</li>
<li><b>Riding together</b> (the rides on the public server): the page connects to OCW's game and voice
server at <code>ocw.newk.it</code> (a server run by the project). Everyone on it sees the name you
ride with, your rider and where you ride; the server gets your power, cadence and steering to run the
ride; its log notes when a rider joins and leaves, with the name and IP address. While you ride
there, the name you ride with is also shown to anyone on the server's public status page
(<a href="https://ocw.newk.it/status">ocw.newk.it/status</a>), with how long and how far you have ridden this
time – never your IP address or where you ride. Your voice is off when a ride starts; when you turn it on (M), it
goes through the voice server to the riders who hear you, and is not recorded.</li>
<li><b>Your settings</b> (graphics, audio, controls, the trainer's mode, remembered Bluetooth devices) are kept
in your browser's <code>localStorage</code> for this site, and never leave your browser.</li>
<li><b>Worlds</b> are downloaded from this site and cached in your browser's storage (the Origin Private File
System), so the next visit loads them from there. Clear them with the browser's site data settings.</li>
<li><b>Bluetooth:</b> trainers and sensors connect only after you choose them in the browser's own chooser;
their data stays in the page.</li>
<li><b>Your location</b> is used only when you tap the location button and give permission.
Your exact position stays on your device until you turn the button off or leave the page.
The map files you download reveal the rough area (squares of 1 to 8 km). Your recorded ride can
show the nearby road where you started. Check the route and any pictures before sharing them.
<b>Look around</b> reads motion sensors only after a separate tap and discards the direction when
you stop. Your camera stays off.</li>
<li><b>Rides</b> are not uploaded anywhere; screenshots, videos and FIT files are downloads to your computer.</li>
<li><b>Hosting:</b> the app is served by OCW's own server at <code>ocw.newk.it/ride/</code>, whose access
log keeps visitors' addresses shortened (the last part of an IPv4 address dropped); its privacy page:
<a href="https://ocw.newk.it/privacy">ocw.newk.it/privacy</a>. The same site is mirrored on GitHub Pages
(<code>newkit.github.io/OCW/</code>), which logs visitors' IP addresses for security
(<a href="https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement">GitHub's privacy statement</a>).</li>
<li><b>Signing in</b> (Settings → Account) is optional and goes to OCW's account server at
<code>ocw.newk.it/id</code>; see its privacy page for what an account keeps.</li>
</ul>
</main>
</body>
</html>
"""
    with open(os.path.join(out, "credits.html"), "w") as f:
        f.write(with_footer(page, info or release_info()))


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--build", default="target/web-preview")
    p.add_argument("--worlds", default="target/web-preview-worlds/release")
    p.add_argument("--out", default="target/web-preview-site")
    p.add_argument("--no-server", action="store_true",
                   help="no riding together (config.json without the public server)")
    p.add_argument("--crates", default=None)
    p.add_argument("--build-id", default="")
    p.add_argument("--commit", default=os.environ.get("OCW_COMMIT_FULL", ""),
                   help="the full commit sha for the footer's link (default: git rev-parse HEAD)")
    p.add_argument("--version", default="", help="the version (default: Cargo.toml's workspace version)")
    p.add_argument("--max-mb", type=float, default=1000.0)
    p.add_argument("--no-materials", action="store_true", help="leave the texture set out (flat surfaces)")
    p.add_argument("--xr-build", default=None)
    p.add_argument("--workshop-build", default=None)
    a = p.parse_args()
    for f in ("index.html", "ocw_web_bg.wasm", "ocw_web_webgl2_bg.wasm"):
        if not os.path.isfile(os.path.join(a.build, f)):
            sys.exit(f"{a.build}/{f} missing: build the preview first (make web-preview)")
    check_modules(a.build, "make web-preview")
    shutil.rmtree(a.out, ignore_errors=True)
    os.makedirs(a.out)
    for f in BUILD_FILES:
        src = os.path.join(a.build, f)
        if os.path.isfile(src):
            place(src, os.path.join(a.out, f))
    found = worlds(a.worlds, a.out)
    server = public_server(found, not a.no_server)
    if server and not os.path.isfile(os.path.join(a.out, "livekit-client.umd.js")):
        sys.exit(f"{a.build}/livekit-client.umd.js missing: the voice of the public server needs it"
                 " (scripts/build-web.sh --preview fetches it)")
    info = release_info(a.commit, a.version, a.build_id)
    config = page_config(found, server, a.build_id, start_rides(found, app_bytes(a.build), server))
    textures = None if a.no_materials else materials(a.build, a.out)
    if textures:
        config["materials"] = textures
    config["version"] = info["version"]
    config["commit"] = info["commit"]
    config["commit_full"] = info["commit_full"]
    xr_files = xr_site(a.xr_build, found, a.out, a.build_id, info, server) if a.xr_build else 0
    if xr_files:
        config["vr"] = "xr/"
    with open(os.path.join(a.out, "config.json"), "w") as f:
        json.dump(config, f, indent=2, ensure_ascii=False)
        f.write("\n")
    credits(found, crates_table(a.crates) if a.crates else [], a.out, info)
    workshop_files = workshop_site(a.workshop_build, a.out, a.build_id, info) if a.workshop_build else 0
    open(os.path.join(a.out, ".nojekyll"), "w").close()
    # version.json: what the site is built from, for pages elsewhere (the
    # home page of the hosting reads it).
    with open(os.path.join(a.out, "version.json"), "w") as f:
        json.dump(info, f, indent=2)
        f.write("\n")
    total, lines = 0, []
    for d, _, files in os.walk(a.out):
        for f in sorted(files):
            path = os.path.join(d, f)
            size = os.path.getsize(path)
            total += size
            lines.append(f"{size:>12}  {os.path.relpath(path, a.out)}")
    lines.append(f"{total:>12}  total ({total / 1e6:.1f} MB)")
    with open(os.path.join(a.out, "site.txt"), "w") as f:
        f.write(f"version {info['version']}\ncommit {info['commit_full'] or info['commit']}\n")
        f.write("\n".join(sorted(lines[:-1], key=lambda l: l.split()[-1])) + "\n" + lines[-1] + "\n")
    print("\n".join(lines[-1:]))
    print(f"site: {a.out}/ ({len(lines) - 1} files, {len(found)} worlds, {len(config['start'])} rides"
          + (f"; WebXR at xr/: {xr_files} files" if xr_files else "")
          + (f"; the workshop app at workshop/: {workshop_files} files" if workshop_files else "") + ")")
    if total > a.max_mb * 1e6:
        sys.exit(f"the site is {total / 1e6:.0f} MB, over {a.max_mb:.0f} MB (--max-mb; GitHub Pages: 1 GB)")


if __name__ == "__main__":
    main()
