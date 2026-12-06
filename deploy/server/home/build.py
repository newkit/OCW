#!/usr/bin/env python3
"""The home page of the game domain (spec 9.2 H1): a static site built here
and sent to the deploy server by `scripts/deploy-server.sh home-sync
MACHINE` (DATA_ROOT/www/home, served by Caddy at the root of game_domain).

    python3 deploy/server/home/build.py OUT [--version X.Y.Z]
            [--files-url URL] [--art-url URL] [--media-cache DIR]
            [--legal FILE] [--accounts-url ISSUER]

writes OUT/: index.html, home.css, home.js, ocw.svg, media/*.jpg (the
pictures of media.toml, fetched once into the cache and checked by SHA-256),
the legal pages as templates (imprint / privacy / datenschutz .tmpl.html:
the operator's details are filled in on the server from DATA_ROOT/config/
home.toml by `ocw_site.py home-legal`, so they are kept in the server's
config, not in git – 9.2 Q7) and SHA256SUMS. `--legal FILE` (a home.toml)
fills them here too, for a local preview or screenshots. The contact e-mail
is never text on the pages, only an image (imprint-contact.png and
-dark.png, rendered here by ffmpeg's drawtext: `render_contact_png`, sent
by `deploy-server.sh home-imprint`; user, 2026-11-30).

What the page is (9.2 *The home page*): what OCW is, pictures from the
published art, the worlds, how to ride (browser, desktop downloads, VR),
the code, the releases, the build diary, the public server's riders from
/stats.json (same origin; the page works without it), "Log in" and
"Create an account" as links to the accounts service's Log in page
(ISSUER/account) and its choice of e-mail or Google (ISSUER/create; on the
game domain: same origin; spec 9.2 H6) when the machine has
`accounts = "on"`, otherwise "Create an account" as coming soon (`--accounts-url`; home-sync passes it). No cookies, no
tracking, nothing from another site: every file is this site's own, so the
policy is `default-src 'self'` (no inline script or style either).

`check(OUT)` is the build's own lint (also run by home-sync and the tests):
every local link and picture resolves, every picture is in media.toml with
an alt text, no external script, style, font or frame, no inline script or
style, no font file in the site (fonts come from the server's /fonts/).

Headings (spec 3.2.7 *Brand font*): the brand font Gobold Uplow from the
server's own /fonts/ (DATA_ROOT/www/fonts, sent by `deploy-server.sh
fonts-sync` from deb's private copy – never in git), else the open
fallback Oswald Bold from the same place, else the system's sans.
"""

from __future__ import annotations

import argparse
import hashlib
import html
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import tomllib
import urllib.request
import zlib
from html.parser import HTMLParser
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent.parent
sys.path.insert(0, str(HERE.parent / "kit"))

import ocw_site  # noqa: E402  (the server's helper: fills the legal pages, checksums)

MEDIA_TOML = HERE / "media.toml"
LOGO = REPO / "artwork" / "logos" / "ocw.svg"
REPO_URL = "https://github.com/newkit/OCW"
ART_REPO_URL = "https://github.com/newkit/OCW-ART"
# The browser app on this domain (spec 11.6 *Browser app*, 9.2 Q8 (a): the
# default since 2026-12-06; Caddy's /ride/ route) and its mirror on GitHub
# Pages.
WEB_APP = "/ride/"
WEB_XR = "/ride/xr/"
WEB_MIRROR = "https://newkit.github.io/OCW/"
FILES_URL = "https://ocw-files.newk.it:44433"
ART_URL = "https://ocw-art.newk.it:44433"
# Paths on the game domain that are not files of this site (Caddy routes
# them elsewhere: the game server's join endpoint, the status page).
ROUTES = ("/status", "/join.json", "/stats.json")
# Path prefixes served by other routes of the game domain (the browser app).
ROUTE_PREFIXES = ("/ride/",)
LEGAL = ("imprint", "privacy", "datenschutz")


def esc(s) -> str:
    return html.escape(str(s), quote=True)


# --------------------------------------------------------------------------
# Pictures
# --------------------------------------------------------------------------


def load_media(path: Path | None = None) -> dict:
    """media.toml → {"base": URL, "pictures": [{name, source, sha256, alt, use}]};
    raises ValueError on a missing field, a bad name or hash, a picture
    listed twice."""
    data = tomllib.loads((path or MEDIA_TOML).read_text(encoding="utf-8"))
    pics, seen = [], set()
    for p in data.get("picture", []):
        for k in ("name", "source", "sha256", "alt", "use"):
            if not str(p.get(k, "")).strip():
                raise ValueError("media.toml: a picture without %s" % k)
        if not re.fullmatch(r"[a-z0-9][a-z0-9-]*\.jpg", p["name"]) or p["name"] in seen:
            raise ValueError("media.toml: bad or repeated name %r" % p["name"])
        if not re.fullmatch(r"\d{4}-\d\d-\d\d/[A-Za-z0-9._+-]+\.(jpg|png)", p["source"]):
            raise ValueError("media.toml: bad source %r" % p["source"])
        if not re.fullmatch(r"[0-9a-f]{64}", p["sha256"]):
            raise ValueError("media.toml: bad sha256 for %s" % p["name"])
        seen.add(p["name"])
        pics.append(dict(p))
    return {"base": str(data.get("base", "")).rstrip("/"), "pictures": pics}


def default_cache() -> Path:
    return Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache") / "ocw" / "home-media"


def fetch_media(media: dict, cache: Path, fetch=None) -> dict:
    """Each picture into the cache (fetched once from the art site's web
    copy, BASE/DAY/w/FILE.jpg), checked by SHA-256 → {name: path}. A file
    that does not match is deleted and raises ValueError."""
    cache.mkdir(parents=True, exist_ok=True)
    out = {}
    for p in media["pictures"]:
        dest = cache / p["name"]
        if not dest.is_file() or ocw_site.sha256_file(dest) != p["sha256"]:
            day, file = p["source"].split("/", 1)
            url = "%s/%s/w/%s.jpg" % (media["base"], day, file)
            if fetch is None and os.environ.get("OCW_HOME_FETCH") == "off":
                raise ValueError("%s is not in the cache %s (OCW_HOME_FETCH=off)" % (p["name"], cache))
            data = fetch(url) if fetch else _get(url)
            tmp = dest.with_suffix(".part")
            tmp.write_bytes(data)
            if hashlib.sha256(data).hexdigest() != p["sha256"]:
                tmp.unlink()
                raise ValueError("%s: the art site's copy does not match media.toml's sha256" % p["name"])
            os.replace(tmp, dest)
        out[p["name"]] = dest
    return out


def _get(url: str) -> bytes:
    req = urllib.request.Request(url, headers={"User-Agent": "ocw-home-build"})
    with urllib.request.urlopen(req, timeout=60) as r:
        return r.read()


def release_version(readme: Path = REPO / "README.md") -> str | None:
    """The README's "latest release (X.Y.Z)" (every release moves it)."""
    try:
        m = re.search(r"latest release \((\d+\.\d+\.\d+)\)", readme.read_text(encoding="utf-8"))
    except OSError:
        return None
    return m.group(1) if m else None


# --------------------------------------------------------------------------
# The pages
# --------------------------------------------------------------------------

# The fonts the stylesheet may name (spec 3.2.7 *Brand font*): the server's
# /fonts/ only (same origin; fonts-sync). A missing brand font file is
# skipped by the browser: the headings take the next family.
FONT_URLS = ("/fonts/gobold-uplow.woff2", "/fonts/gobold-uplow-italic.woff2", "/fonts/Oswald-Bold.ttf")
HEADING_FAMILIES = '"Gobold Uplow","OCW Heading",system-ui,-apple-system,"Segoe UI",Roboto,sans-serif'

CSS = """@font-face{font-family:"Gobold Uplow";src:url(/fonts/gobold-uplow.woff2) format("woff2");
font-weight:400 900;font-display:swap}
@font-face{font-family:"Gobold Uplow";font-style:italic;src:url(/fonts/gobold-uplow-italic.woff2) format("woff2");
font-weight:400 900;font-display:swap}
@font-face{font-family:"OCW Heading";src:url(/fonts/Oswald-Bold.ttf) format("truetype");
font-weight:400 900;font-display:swap}
:root{--bg:#fbfaf7;--fg:#1d1a24;--muted:#5d5670;--card:#fff;--line:#e4e0ea;--accent:#c2185b;
--accent-fg:#fff;--soft:#f3eff8;--todo:#8a4b00;--todo-bg:#fff3dc}
@media (prefers-color-scheme:dark){:root{--bg:#15121d;--fg:#ece8f4;--muted:#a99fbd;--card:#1f1a2b;
--line:#3a3150;--accent:#ff5c9d;--accent-fg:#15121d;--soft:#2a2338;--todo:#ffc46b;--todo-bg:#3a2c12}}
*{box-sizing:border-box}
html{-webkit-text-size-adjust:100%}
body{margin:0;background:var(--bg);color:var(--fg);font:16px/1.55 system-ui,-apple-system,"Segoe UI",Roboto,sans-serif}
a{color:var(--accent)}
img{max-width:100%;height:auto;display:block}
.wrap{max-width:1100px;margin:0 auto;padding:0 16px}
header.top{padding:20px 0 8px}
.brand{display:flex;align-items:center;gap:12px;text-decoration:none;color:var(--fg)}
.brand img{width:44px;height:44px}
.brand b{font-size:24px;letter-spacing:.01em}
h1,h2,h3,.brand b,.now .big{font-family:""" + HEADING_FAMILIES + """;font-weight:700}
.hero{display:grid;gap:20px;padding:12px 0 28px}
@media (min-width:860px){.hero{grid-template-columns:5fr 6fr;align-items:center}}
h1{font-size:clamp(28px,5vw,44px);line-height:1.12;margin:0 0 12px}
h2{font-size:clamp(22px,3.4vw,30px);margin:0 0 12px}
h3{font-size:18px;margin:10px 0 4px}
.lead{font-size:18px;color:var(--muted);margin:0 0 18px}
.btns{display:flex;flex-wrap:wrap;gap:10px}
.btn{display:inline-block;padding:11px 18px;border-radius:10px;border:2px solid var(--accent);
text-decoration:none;font-weight:600;color:var(--accent)}
.btn.main{background:var(--accent);color:var(--accent-fg)}
.btn.soon{border-color:var(--line);color:var(--muted);cursor:default}
.btn.soon small{font-weight:400}
.shot{border-radius:12px;overflow:hidden;border:1px solid var(--line);background:var(--soft)}
section{padding:28px 0;border-top:1px solid var(--line)}
.now{display:flex;flex-wrap:wrap;gap:8px 20px;align-items:baseline}
.now .big{font-size:26px;font-weight:700}
.grid{display:grid;gap:18px;grid-template-columns:repeat(auto-fill,minmax(260px,1fr))}
.card{background:var(--card);border:1px solid var(--line);border-radius:12px;overflow:hidden}
.card .txt{padding:4px 14px 14px}
.card p{margin:6px 0;color:var(--muted);font-size:15px}
.steps{display:grid;gap:16px;grid-template-columns:repeat(auto-fill,minmax(250px,1fr))}
.steps>div{background:var(--soft);border-radius:12px;padding:14px 16px}
.steps p{margin:6px 0;font-size:15px}
ul.links{padding-left:20px}
ul.links li{margin:6px 0}
footer{border-top:1px solid var(--line);padding:22px 0 40px;color:var(--muted);font-size:14px}
footer nav{display:flex;flex-wrap:wrap;gap:8px 18px;margin-bottom:10px}
.small{font-size:13px;color:var(--muted)}
.legal{max-width:760px}
.legal h1{font-size:30px}
.legal h2{font-size:21px;margin-top:26px}
.legal address{font-style:normal}
.draft{background:var(--todo-bg);color:var(--todo);border-radius:8px;padding:10px 14px}
.todo{background:var(--todo-bg);color:var(--todo);padding:0 3px;border-radius:3px}
.mail img{display:inline-block;vertical-align:-6.5px}
"""

JS = """// The public server's riders right now (spec 9.2 H1): /stats.json of this
// site, every 30 s. The page works without it (the status page has it all).
"use strict";
(function () {
  var box = document.getElementById("now-text");
  if (!box || !window.fetch) { return; }
  function n(x) { return typeof x === "number" ? x : 0; }
  function show(s) {
    var r = s.riders || {}, w = s.world || {}, t = s.today || {};
    var humans = n(r.humans);
    var where = w.name ? (" in " + w.name + (w.route ? " (" + w.route + ")" : "")) : "";
    var who = humans === 0 ? "Nobody is riding on the public server right now" :
      (humans === 1 ? "1 rider is on the public server right now" :
        humans + " riders are on the public server right now");
    box.textContent = who + where + ".";
    var today = document.getElementById("now-today");
    if (today) {
      today.textContent = "Today: " + n(t.rides_humans) + " rides, " +
        n(t.km_humans).toFixed(1) + " km" + (n(r.voice) > 0 ? " · " + n(r.voice) + " in voice chat" : "");
    }
  }
  function poll() {
    fetch("/stats.json", { cache: "no-store" })
      .then(function (r) { if (!r.ok) { throw new Error(r.status); } return r.json(); })
      .then(show)
      .catch(function () { box.textContent = "The server's numbers are not available just now."; });
  }
  poll();
  setInterval(poll, 30000);
})();
"""

WORLDS = (
    ("tenerife", "Tenerife", "Spain, Canary Islands",
     "The whole island: from the coast up to the Teide (42 km, 2,350 m up), the Masca hairpins, Anaga's "
     "laurel forest, banana plantations and the sea. The public server rides here.",
     "world=europe/spain/tenerife&route=puerto-de-la-cruz-teide"),
    ("liechtenstein", "Liechtenstein", "the Alps, the Rhine valley",
     "Vaduz to Malbun (13.3 km, 1,148 m up), the Stegertunnel, vineyards and orchards above the Rhine.",
     "world=liechtenstein&route=vaduz-malbun"),
    ("andorra", "Andorra", "the Pyrenees",
     "The whole country: Andorra la Vella to the Port d'Envalira (27.9 km, up to 2,408 m, the highest "
     "paved pass of the Pyrenees), Arcalís, the Coll d'Ordino, the Coll de la Gallina.",
     "world=europe/andorra&route=andorra-la-vella-port-d-envalira"),
    ("blackforest", "Black Forest", "Germany",
     "Three connected packages: Freiburg – Schauinsland, Titisee – Feldberg, Triberg and Baden-Baden – "
     "Mummelsee over the Schwarzwaldhochstraße. In the desktop app.",
     None),
)

FEATURES = (
    ("together", "Ride together, talk together",
     "One server runs the ride for everyone: other riders draft, pass and wait at the top. Voice chat rides "
     "along (off when a ride starts)."),
    ("workshop", "The workshop",
     "Bikes, frames, wheels, parts and paint on the stand; kit and helmets at the mirror – earned with the "
     "hearts of your rides. Looks never change the physics."),
    ("character", "Your rider",
     "The character editor: body, face, hair, glasses and kit, so every rider on the road looks like "
     "somebody."),
    ("weather", "Weather",
     "Rain, fog, wind, thunderstorms and snow, with wet roads and spray – set it in the menu or let it "
     "change on its own."),
    ("time", "Time and light",
     "The real sun for the place and the day: dawn, dusk, night rides with bike lights and lit windows."),
    ("seasons", "Seasons",
     "Leaves turn and fall, crops grow and are harvested, snow comes and goes with the altitude."),
    ("vr", "VR",
     "Ride in a headset: the WebXR build in the Meta Quest's browser, with the bike computer on the bars."),
)


def page(title: str, body: str, desc: str, lang: str = "en", robots: str | None = None) -> str:
    return ("<!doctype html>\n<html lang=\"%s\">\n<head>\n<meta charset=\"utf-8\">\n"
            "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n"
            "<title>%s</title>\n<meta name=\"description\" content=\"%s\">\n%s"
            "<meta name=\"color-scheme\" content=\"light dark\">\n"
            "<link rel=\"icon\" href=\"/ocw.svg\" type=\"image/svg+xml\">\n"
            "<link rel=\"stylesheet\" href=\"/home.css\">\n</head>\n<body>\n%s</body>\n</html>\n"
            % (lang, esc(title), esc(desc),
               ("<meta name=\"robots\" content=\"%s\">\n" % robots) if robots else "", body))


def top() -> str:
    return ("<header class=\"top wrap\"><a class=\"brand\" href=\"/\"><img src=\"/ocw.svg\" alt=\"\" width=\"44\" "
            "height=\"44\"><b>Open Cycling World</b></a></header>\n")


def footer(version: str | None) -> str:
    return ("<footer><div class=\"wrap\"><nav>"
            "<a href=\"/imprint\">Imprint (Impressum)</a>"
            "<a href=\"/privacy\">Privacy</a>"
            "<a href=\"/datenschutz\">Datenschutz</a>"
            "<a href=\"/status\">Server status</a>"
            "<a href=\"%s\">Code</a>"
            "<a href=\"%s/tree/main/deploy/server/home\">The source of this page</a>"
            "</nav><p>Open Cycling World is free software: the code under MIT or Apache-2.0%s. World data © "
            "OpenStreetMap contributors (ODbL). Elevation: swissALTI3D © swisstopo; DGM1 © LGL, www.lgl-bw.de "
            "(dl-de/by-2.0); MDT05 © Instituto Geográfico Nacional (CC BY 4.0); SRTM (NASA / USGS). Pictures: "
            "rendered by the game, from the <a href=\"%s/\">OCW Build Diary</a>.</p>"
            "<p>No cookies, no tracking: this site loads nothing from other sites.</p></div></footer>\n"
            % (REPO_URL, REPO_URL, (", latest release " + esc(version)) if version else "", ART_URL))


def img(pic: dict, lazy: bool = True) -> str:
    return ("<img src=\"/media/%s\" alt=\"%s\" width=\"1280\" height=\"720\"%s>"
            % (esc(pic["name"]), esc(pic["alt"]), " loading=\"lazy\" decoding=\"async\"" if lazy else ""))


def account_html(accounts_url: str | None) -> str:
    """The hero's account buttons when the accounts service is on (spec 9.2
    H6, the user's decision of 2026-12-01: "Login -> new formular: enter
    email and password. button there: no account? create. new dialog: use
    email, use google"): *Log in* → ISSUER/account (the Log in page when
    signed out, else the account page) and *Create an account* → ISSUER/create
    (the choice: e-mail or Google); otherwise coming soon."""
    if not accounts_url:
        return ("<span class=\"btn soon\" title=\"Accounts open soon\">Create an account "
                "<small>(coming soon)</small></span>")
    base = esc(accounts_url.rstrip("/"))
    return ("<a class=\"btn\" href=\"%s/account\">Log in</a>"
            "<a class=\"btn\" href=\"%s/create\">Create an account</a>" % (base, base))


def index_html(media: dict, version: str | None, files_url: str, art_url: str,
               accounts_url: str | None = None) -> str:
    by_use = {p["use"]: p for p in media["pictures"]}
    hero = by_use.get("hero")
    rel = ("<a href=\"%s/releases/tag/v%s\">OCW %s on GitHub</a> · <a href=\"%s/releases/v%s/\">the same files "
           "on our download mirror</a>" % (REPO_URL, esc(version), esc(version), esc(files_url), esc(version))
           if version else "<a href=\"%s/releases/latest\">the latest release on GitHub</a> · "
           "<a href=\"%s/releases/\">the download mirror</a>" % (REPO_URL, esc(files_url)))
    b = [top(), "<main>\n<div class=\"wrap\">\n<div class=\"hero\">\n<div>\n"
         "<h1>Ride real places on your indoor trainer – free and open source.</h1>\n"
         "<p class=\"lead\">Open Cycling World is an indoor cycling game in real places from OpenStreetMap, "
         "with real gradients. Connect a smart trainer, ride alone or with everyone on the public server, and "
         "talk while you ride. It runs in your browser, on Linux, Windows and macOS, and in a VR headset.</p>\n"
         "<div class=\"btns\"><a class=\"btn main\" href=\"%s\">Ride now in your browser</a>"
         "<a class=\"btn\" href=\"#ride\">Download</a>%s</div>\n%s</div>\n"
         % (WEB_APP, account_html(accounts_url),
            "<p class=\"small\">One account for the website and every app: your rider, bikes and hearts go with you.</p>\n"
            if accounts_url else "")]
    if hero:
        b.append("<div class=\"shot\">%s</div>\n" % img(hero, lazy=False))
    b.append("</div>\n</div>\n")
    # Right now
    b.append("<section id=\"now\"><div class=\"wrap\"><h2>Right now</h2><div class=\"now\">"
             "<span class=\"big\" id=\"now-text\">The public server: see its status page.</span>"
             "<span id=\"now-today\"></span></div>"
             "<p class=\"small\">Live from the public server (<a href=\"/status\">status page</a> · "
             "<a href=\"/stats.json\">stats.json</a>). Join it from the browser app's first choice, "
             "<em>Ride together</em>, or from the desktop app.</p></div></section>\n")
    # Worlds
    b.append("<section id=\"worlds\"><div class=\"wrap\"><h2>The worlds</h2>"
             "<p>Built from OpenStreetMap and official open elevation models, with the trees, crops and "
             "houses of each landscape.</p><div class=\"grid\">")
    for wid, name, region, text, query in WORLDS:
        pic = by_use.get("world:" + wid)
        b.append("<article class=\"card\">%s<div class=\"txt\"><h3>%s</h3><p><b>%s</b></p><p>%s</p>%s</div>"
                 "</article>" % (img(pic) if pic else "", esc(name), esc(region), esc(text),
                                 ("<p><a href=\"%s?%s\">Ride it in the browser</a></p>" % (WEB_APP, esc(query)))
                                 if query else ""))
    b.append("</div></div></section>\n")
    # Features
    b.append("<section id=\"features\"><div class=\"wrap\"><h2>What you can do</h2><div class=\"grid\">")
    for fid, title, text in FEATURES:
        pic = by_use.get("feature:" + fid)
        b.append("<article class=\"card\">%s<div class=\"txt\"><h3>%s</h3><p>%s</p></div></article>"
                 % (img(pic) if pic else "", esc(title), esc(text)))
    b.append("</div><p>More in the <a href=\"%s#readme\">README</a>.</p></div></section>\n" % REPO_URL)
    # How to ride
    b.append("<section id=\"ride\"><div class=\"wrap\"><h2>How to ride</h2><div class=\"steps\">"
             "<div><h3>In the browser</h3><p><a href=\"%s\">Ride in the browser</a>, right here – nothing to "
             "install. Chrome or Edge connect a smart trainer over Bluetooth; every other browser rides with "
             "virtual power. (The same app is mirrored on <a href=\"%s\">GitHub Pages</a>.)</p></div>"
             "<div><h3>On your computer</h3><p>Linux, Windows and macOS: %s. Unpack it and start the app; the "
             "worlds are separate downloads in the same release.</p></div>"
             "<div><h3>In VR</h3><p>Open <a href=\"%s\">the VR page</a> (ocw.newk.it/ride/xr) in the Meta Quest's browser "
             "and press <em>Enter VR</em> (a test build).</p></div>"
             "<div><h3>What you need</h3><p>A smart trainer with Bluetooth (FTMS, e.g. a Wahoo KICKR), or a "
             "power meter, or nothing at all: the keyboard and virtual power work too. Heart rate over "
             "Bluetooth.</p></div>"
             "</div></div></section>\n" % (WEB_APP, WEB_MIRROR, rel, WEB_XR))
    # Built in the open
    b.append("<section id=\"open\"><div class=\"wrap\"><h2>Built in the open</h2>"
             "<p>OCW is built by a human and a crowd of AI agents, in the open: every decision is in the "
             "specification, every day of work in the build diary.</p><ul class=\"links\">"
             "<li><a href=\"%s\">The code on GitHub</a> – Rust and Bevy, MIT or Apache-2.0</li>"
             "<li><a href=\"%s/blob/main/SPECIFICATION.md\">The specification</a> – what OCW is and will be, "
             "with every decision</li>"
             "<li><a href=\"%s/releases\">The releases</a> and <a href=\"%s/releases/\">their mirror</a>, "
             "<a href=\"%s/worlds/\">the worlds</a></li>"
             "<li><a href=\"%s/\">The OCW Build Diary</a> – a video and a gallery for every build day "
             "(<a href=\"%s/art/videos/ocw-build-diary.mp4\">the whole diary</a>, "
             "<a href=\"%s\">its tool</a>)</li>"
             "</ul></div></section>\n</main>\n"
             % (REPO_URL, REPO_URL, REPO_URL, esc(files_url), esc(files_url), esc(art_url), esc(files_url),
                ART_REPO_URL))
    b.append(footer(version))
    b.append("<script src=\"/home.js\"></script>\n")
    return page("Open Cycling World – ride real places on your indoor trainer", "".join(b),
                "A free, open-source indoor cycling game in real places from OpenStreetMap: smart trainers, "
                "riding together with voice, in the browser, on the desktop and in VR.")


def legal_html(name: str, version: str | None) -> str:
    """A legal page's template (deploy/server/home/NAME.html.in, with its
    {{key}} placeholders) wrapped in the site's header and footer."""
    src = (HERE / ("%s.html.in" % name)).read_text(encoding="utf-8")
    m = re.match(r"<!--\s*title:\s*(.*?)\s*\|\s*lang:\s*(\w+)\s*-->\n", src)
    if not m:
        raise ValueError("%s.html.in: no title / lang line" % name)
    body = src[m.end():]
    return page(m.group(1), top() + "<main class=\"wrap legal\">\n" + body + "</main>\n" + footer(version),
                m.group(1), lang=m.group(2), robots="noindex")


# --------------------------------------------------------------------------
# The contact e-mail as an image (user, 2026-11-30: "do not embed it as text
# but as image"): rendered here with ffmpeg's drawtext, never on the server.
# The address goes to ffmpeg in a private temp file (not on a command line)
# and ends up only in the pixels: no PNG text chunks, no alt, no link.
# --------------------------------------------------------------------------

CONTACT_FONT = Path("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf")
# (text, background) of the page (CSS --fg / --bg), light and dark.
CONTACT_COLOURS = {"light": ("1d1a24", "fbfaf7"), "dark": ("ece8f4", "15121d")}
CONTACT_SCALE = 2          # 2x pixels for sharp text
CONTACT_FONT_PX = 16       # the legal pages' text size (CSS px)
CONTACT_HEIGHT_PX = 24     # one line (CSS px); baseline at 17.5 px (CSS: vertical-align -6.5px)


class ContactImageError(RuntimeError):
    pass


def _ffmpeg() -> str:
    exe = os.environ.get("OCW_FFMPEG") or shutil.which("ffmpeg")
    why = "the contact e-mail is shown only as an image (no text fallback): not set, nothing sent"
    if not exe:
        raise ContactImageError("ffmpeg is not installed here: %s; install ffmpeg (with drawtext)" % why)
    try:
        filters = subprocess.run([exe, "-hide_banner", "-filters"], capture_output=True, text=True).stdout
    except OSError as e:
        raise ContactImageError("ffmpeg does not run (%s): %s" % (e, why)) from None
    if not re.search(r"\bdrawtext\b", filters or ""):
        raise ContactImageError("this ffmpeg has no drawtext filter (built without libfreetype): %s" % why)
    if not CONTACT_FONT.is_file():
        raise ContactImageError("the font %s is missing (fonts-dejavu-core): %s" % (CONTACT_FONT, why))
    return exe


def png_rgb(width: int, height: int, rgb: bytes) -> bytes:
    """A plain RGB PNG (no text chunks, no time: the same pixels give the
    same file)."""
    rows = b"".join(b"\x00" + rgb[y * width * 3:(y + 1) * width * 3] for y in range(height))

    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b""))


def render_contact_png(text: str, mode: str = "light") -> bytes:
    """The address as a PNG in the page's colours (`mode` light / dark), 2x,
    cropped to the text; raises ContactImageError without ffmpeg's drawtext
    (never a text fallback)."""
    text = text.strip()
    if not text or "\n" in text or "\r" in text or len(text) > 300:
        raise ContactImageError("the contact e-mail must be one line of at most 300 characters")
    exe = _ffmpeg()
    fg, bg = CONTACT_COLOURS[mode]
    s = CONTACT_SCALE
    h = CONTACT_HEIGHT_PX * s
    w = (len(text) + 2) * CONTACT_FONT_PX * s  # wider than any text; cropped below
    fd, tf = tempfile.mkstemp(prefix="ocw-contact-", suffix=".txt")
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            f.write(text)
        vf = ("drawtext=fontfile='%s':textfile='%s':expansion=none:fontsize=%d:fontcolor=0x%s:x=%d:y=%d-ascent"
              % (CONTACT_FONT, tf, CONTACT_FONT_PX * s, fg, s, int(17.5 * s)))
        r = subprocess.run([exe, "-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i",
                            "color=c=0x%s:s=%dx%d:d=1,format=rgb24" % (bg, w, h), "-vf", vf, "-frames:v", "1",
                            "-f", "rawvideo", "-pix_fmt", "rgb24", "-"], capture_output=True)
    finally:
        os.unlink(tf)
    if r.returncode != 0 or len(r.stdout) != w * h * 3:
        # ffmpeg's own message could quote the text: not shown.
        raise ContactImageError("ffmpeg could not render the contact image (exit %d)" % r.returncode)
    raw = r.stdout
    bgc = raw[(w - 1) * 3:w * 3]  # the canvas as rendered (the right end never has text)
    right = 0
    for y in range(h):
        row = raw[y * w * 3:(y + 1) * w * 3]
        for x in range(w - 1, right, -1):
            if max(abs(row[x * 3 + i] - bgc[i]) for i in range(3)) > 6:
                right = x
                break
    cw = min(w, right + 1 + 2 * s)
    cw = min(w, cw + cw % s)  # a whole number of CSS pixels
    return png_rgb(cw, h, b"".join(raw[y * w * 3:y * w * 3 + cw * 3] for y in range(h)))


def write_contact_images(text: str, out_dir: Path) -> dict:
    """Both contact images (light, dark) into out_dir → {name: sha256}."""
    res = {}
    for mode, name in ocw_site.CONTACT_IMAGES.items():
        data = render_contact_png(text, mode)
        (out_dir / name).write_bytes(data)
        res[name] = hashlib.sha256(data).hexdigest()
    return res


# --------------------------------------------------------------------------
# Build and check
# --------------------------------------------------------------------------


def build(out: Path, version: str | None = None, files_url: str = FILES_URL, art_url: str = ART_URL,
          media_cache: Path | None = None, media_path: Path | None = None, legal: Path | None = None,
          fetch=None, accounts_url: str | None = None) -> dict:
    """Writes the site into `out` (emptied first); returns {name: sha256}.
    `accounts_url`: the accounts service's issuer (https://GAME_DOMAIN[:PORT]/id)
    when it is on: the page links to its sign-up page."""
    media = load_media(media_path)
    pics = fetch_media(media, media_cache or default_cache(), fetch=fetch)
    if out.exists():
        shutil.rmtree(out)
    (out / "media").mkdir(parents=True)
    files = {
        "index.html": index_html(media, version, files_url.rstrip("/"), art_url.rstrip("/"), accounts_url),
        "home.css": CSS,
        "home.js": JS,
    }
    for name in LEGAL:
        files["%s.tmpl.html" % name] = legal_html(name, version)
    for name, text in files.items():
        (out / name).write_text(text, encoding="utf-8")
    shutil.copyfile(LOGO, out / "ocw.svg")
    for name, path in pics.items():
        shutil.copyfile(path, out / "media" / name)
    if legal is not None:
        values = ocw_site.home_values_file(legal)
        if values.get("email"):
            write_contact_images(values["email"], out)
        ocw_site.home_legal_dir(out, values)
    sums = {str(p.relative_to(out)): ocw_site.sha256_file(p) for p in sorted(out.rglob("*"))
            if p.is_file() and not (p.name.endswith(".html") and (p.name[:-5] in LEGAL))}
    (out / "SHA256SUMS").write_text(ocw_site.format_sums(sums), encoding="utf-8")
    return sums


class _Refs(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.refs, self.imgs, self.problems = [], [], []

    def handle_starttag(self, tag, attrs):
        a = dict(attrs)
        if "style" in a:
            self.problems.append("inline style on <%s>" % tag)
        if any(k.startswith("on") for k in a):
            self.problems.append("inline event handler on <%s>" % tag)
        if tag == "script":
            if not a.get("src"):
                self.problems.append("inline <script>")
            self.refs.append(("script", a.get("src") or ""))
        elif tag == "style":
            self.problems.append("<style> element")
        elif tag in ("iframe", "frame", "embed", "object"):
            self.problems.append("<%s>" % tag)
        elif tag == "link":
            self.refs.append(("link", a.get("href") or ""))
        elif tag == "img":
            self.imgs.append(a)
            self.refs.append(("img", a.get("src") or ""))
        elif tag in ("video", "audio", "source"):
            # <picture><source srcset="URL"> (one URL, no size list here).
            self.refs.append((tag, a.get("src") or (a.get("srcset") or "").split(" ")[0]))
        elif tag == "a":
            self.refs.append(("a", a.get("href") or ""))


def check(out: Path, media_path: Path | None = None) -> list:
    """The site's lint (9.2 H1 *Tests*): returns a list of problems (empty: ok)."""
    media = load_media(media_path)
    alts = {p["name"]: p["alt"] for p in media["pictures"]}
    problems = []
    pages = sorted(p for p in out.glob("*.html"))
    if not (out / "index.html").is_file():
        problems.append("no index.html")
    for f in pages:
        parser = _Refs()
        parser.feed(f.read_text(encoding="utf-8"))
        problems += ["%s: %s" % (f.name, p) for p in parser.problems]
        for im in parser.imgs:
            src = im.get("src") or ""
            if "alt" not in im:
                problems.append("%s: <img %s> without alt" % (f.name, src))
            if src.startswith("/media/"):
                n = src[len("/media/"):]
                if n not in alts:
                    problems.append("%s: picture %s is not in media.toml" % (f.name, n))
                elif not im.get("alt"):
                    problems.append("%s: picture %s has an empty alt" % (f.name, n))
        for kind, ref in parser.refs:
            if kind != "a" and re.match(r"(?i)^(https?:)?//", ref):
                problems.append("%s: external %s %s" % (f.name, kind, ref))
                continue
            if kind == "a" and (re.match(r"(?i)^(https?:|mailto:)", ref) or ref.startswith("#")):
                continue
            if not ref.startswith("/"):
                problems.append("%s: %s %r is not an absolute local path" % (f.name, kind, ref))
                continue
            path = ref.split("#")[0].split("?")[0]
            if path in ROUTES or path == "/" or path.startswith(ROUTE_PREFIXES):
                continue
            if path.lstrip("/") in LEGAL:
                if not (out / ("%s.tmpl.html" % path.lstrip("/"))).is_file():
                    problems.append("%s: %s has no page" % (f.name, path))
                continue
            if not (out / path.lstrip("/")).is_file():
                problems.append("%s: %s %s does not resolve" % (f.name, kind, path))
    for n in alts:
        if not (out / "media" / n).is_file():
            problems.append("media/%s missing" % n)
    for f in out.glob("*.css"):
        css = f.read_text(encoding="utf-8")
        if re.search(r"(?i)@import|url\(\s*['\"]?(https?:)?//", css):
            problems.append("%s: external font or import" % f.name)
        for face in re.findall(r"(?is)@font-face\s*\{(.*?)\}", css):
            for url in re.findall(r"url\(\s*['\"]?([^'\")]+)", face):
                if url not in FONT_URLS:
                    problems.append("%s: font %s is not one of the server's /fonts/" % (f.name, url))
    for f in out.rglob("*"):
        if f.is_file() and (f.suffix.lower() in (".otf", ".ttf", ".ttc", ".woff", ".woff2", ".eot")
                            or "gobold" in f.name.lower()):
            problems.append("%s: a font file in the site (fonts come from /fonts/, fonts-sync)" % f.relative_to(out))
    return problems


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("out")
    ap.add_argument("--version", help="the release the downloads name (default: the README's latest release)")
    ap.add_argument("--files-url", default=FILES_URL)
    ap.add_argument("--art-url", default=ART_URL)
    ap.add_argument("--media-cache", help="default ~/.cache/ocw/home-media")
    ap.add_argument("--legal", help="a home.toml to fill the legal pages here (preview)")
    ap.add_argument("--accounts-url", help="the accounts service's issuer (https://GAME_DOMAIN[:PORT]/id) when it "
                    "is on: links Log in and Create an account to it (default: coming soon)")
    a = ap.parse_args(argv)
    out = Path(a.out)
    sums = build(out, a.version or release_version(), a.files_url, a.art_url,
                 Path(a.media_cache) if a.media_cache else None, legal=Path(a.legal) if a.legal else None,
                 accounts_url=a.accounts_url)
    problems = check(out)
    for p in problems:
        print("problem: " + p, file=sys.stderr)
    print("home: %d files in %s%s" % (len(sums), out, "" if not problems else ", %d problem(s)" % len(problems)))
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
