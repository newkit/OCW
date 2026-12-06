#!/usr/bin/env python3
"""Tests of the home page on the game domain (spec 9.2 H1), without a server
or network: the Caddy routes of the game domain (each path to the right
place), the site build and its check (links and pictures resolve, alt texts,
nothing from another site, no inline script or style), the legal pages
filled from the server's config/home.toml, and home-sync / home-imprint end
to end against a local directory with test_deploy_server's fake ssh and
rsync. Test data uses made-up names only.

    python3 deploy/server/test_home.py      (scripts/test-deploy-server.sh)
"""

from __future__ import annotations

import argparse
import fnmatch
import hashlib
import io
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE / "kit"))
import deploy_server as ds  # noqa: E402
import ocw_site  # noqa: E402
import test_deploy_server as tds  # noqa: E402

hb = ds._home_build()

FAKE_JPG = b"\xff\xd8\xff\xe0" + b"made-up picture " * 40 + b"\xff\xd9"

MAIL = "ada.rider@example.test"  # a made-up contact address: never as text on a page

VALUES = {"name": "Example Cycling GmbH", "street": "Musterweg 1", "postcode_city": "12345 Beispielstadt",
          "country": "Germany"}


def media_toml(path: Path, uses=("hero", "world:tenerife", "world:liechtenstein", "world:andorra",
                                 "world:blackforest", "feature:together")) -> dict:
    """A media list of made-up pictures; returns {name: bytes}."""
    lines, pics = ['base = "https://art.example.test/days"'], {}
    for i, use in enumerate(uses):
        data = FAKE_JPG + bytes([i])
        name = "pic-%d.jpg" % i
        pics[name] = data
        lines += ["[[picture]]", 'name = "%s"' % name, 'source = "2026-11-2%d/1200%02d-scene.jpg"' % (i % 9, i),
                  'sha256 = "%s"' % hashlib.sha256(data).hexdigest(), 'alt = "Made-up picture %d"' % i,
                  'use = "%s"' % use]
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    return pics


def fake_png(text: str, mode: str = "light") -> bytes:
    """Stands in for ffmpeg in the tests: a small PNG whose pixels do not
    hold the text (382 x 48, like a rendered address)."""
    return hb.png_rgb(382, 48, bytes.fromhex(hb.CONTACT_COLOURS[mode][1]) * (382 * 48))


def has_drawtext() -> bool:
    try:
        hb._ffmpeg()
        return True
    except hb.ContactImageError:
        return False


class Tmp(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="ocw-home-test-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.media = self.tmp / "media.toml"
        self.pics = media_toml(self.media)
        self.fetched = []
        old = hb.MEDIA_TOML
        hb.MEDIA_TOML = self.media
        self.addCleanup(setattr, hb, "MEDIA_TOML", old)

    def fetch(self, url):
        """The made-up art site: picture i is source …/1200ii-scene.jpg."""
        self.fetched.append(url)
        return self.pics["pic-%d.jpg" % int(re.search(r"1200(\d\d)-scene", url).group(1))]

    def build(self, out=None, **kw):
        out = out or self.tmp / "site"
        sums = hb.build(out, kw.pop("version", "0.2.8"), "https://files.example.test:44433",
                        "https://art.example.test:44433", media_cache=self.tmp / "cache", fetch=self.fetch, **kw)
        return out, sums


def caddy_site(c: str, domain: str) -> str:
    """The body of one site block of a rendered Caddyfile."""
    start = c.index("https://%s:443 {" % domain) if ("https://%s:443 {" % domain) in c else c.index("%s {" % domain)
    depth, i = 0, c.index("{", start)
    for j in range(i, len(c)):
        depth += {"{": 1, "}": -1}.get(c[j], 0)
        if depth == 0:
            return c[i + 1:j]
    raise ValueError("unbalanced")


def route(body: str, path: str, headers: dict | None = None) -> str:
    """Which handle of the site block serves `path` (Caddy: handle blocks are
    mutually exclusive; matchers named, path-only, or none last)."""
    headers = headers or {}
    named = dict(re.findall(r"^\t@(\w+) (.+)$", body, re.M))
    blocks = re.findall(r"^\thandle ?([^{]*?) ?\{\n(.*?)^\t\}$", body, re.M | re.S)

    def matches(m: str) -> bool:
        if not m:
            return True
        if m.startswith("@"):
            kind, *args = named[m[1:]].split()
            if kind == "path":
                return any(fnmatch.fnmatchcase(path, a) for a in args)
            if kind == "header":
                return args[0] in headers and (args[1] == "*" or headers[args[0]] == args[1])
            raise AssertionError(kind)
        return any(fnmatch.fnmatchcase(path, a) for a in m.split())
    # Caddy sorts handle blocks with a matcher before the one without.
    for m, inner in sorted(blocks, key=lambda b: b[0] == ""):
        if matches(m.strip()):
            if "reverse_proxy 127.0.0.1:8080" in inner:
                return "status-page" if "rewrite * /" in inner else "join-endpoint"
            if "file_server" in inner:
                return "fonts" if re.search(r"^\t\troot \* \S+/www$", inner, re.M) else "home"
            return inner.strip()
    return "none"


class CaddyTests(unittest.TestCase):
    def deploy(self, **kw):
        c = Path(tempfile.mkdtemp(prefix="ocw-home-caddy-"))
        self.addCleanup(shutil.rmtree, c, True)
        (c / "ssh").mkdir()
        e = tds.ENTRY.replace("@ROOT@", "/srv/ocw")
        for k, v in kw.items():
            e = e.replace('acme_email = "admin@example.test"', 'acme_email = "admin@example.test"\n%s = %s' % (k, v))
        (c / "machines.toml").write_text(e)
        return ds.load("pub", c)

    def test_each_path_goes_to_the_right_place(self):
        for d in (self.deploy(), self.deploy(acme_challenge='"dns-netcup"', public_https_port="44433")):
            body = caddy_site(ds.caddyfile(d), "play.example.test")
            want = {"/": "home", "/index.html": "home", "/imprint": "home", "/privacy": "home",
                    "/media/x.jpg": "home", "/status": "status-page", "/join.json": "join-endpoint",
                    "/stats.json": "join-endpoint", "/_ocw/icon.svg": "join-endpoint", "/rtc": "join-endpoint",
                    "/rtc/validate": "join-endpoint", "/twirp/livekit.RoomService/ListRooms": "join-endpoint",
                    "/status/x": "home"}
            for path, target in want.items():
                self.assertEqual(route(body, path), target, path)
            # Voice: every WebSocket upgrade, whatever its path, as before.
            self.assertEqual(route(body, "/", {"Upgrade": "websocket"}), "join-endpoint")
            self.assertIn("root * /srv/ocw/www/home", body)
            self.assertIn("try_files {path} {path}.html", body)

    def test_the_fonts_are_served_from_their_own_folder(self):
        # Spec 3.2.7 *Brand font*: /fonts/ is DATA_ROOT/www/fonts (fonts-sync),
        # with the right types, a week's cache, CORS for the preview only.
        for d in (self.deploy(), self.deploy(acme_challenge='"dns-netcup"', public_https_port="44433")):
            body = caddy_site(ds.caddyfile(d), "play.example.test")
            for path in ("/fonts/gobold-uplow.woff2", "/fonts/Oswald-Bold.ttf", "/fonts/gobold-uplow.otf"):
                self.assertEqual(route(body, path), "fonts", path)
            self.assertEqual(route(body, "/fontsx"), "home")
            block = body[body.index("\thandle /fonts/* {"):]
            block = block[:block.index("\n\t}\n")]
            self.assertIn("root * /srv/ocw/www\n", block)
            for ext, mime in (("woff2", "font/woff2"), ("otf", "font/otf"), ("ttf", "font/ttf")):
                self.assertIn("@%s path *.%s\n\t\theader @%s Content-Type %s" % (ext, ext, ext, mime), block)
            self.assertIn('Cache-Control "public, max-age=604800"', block)
            self.assertIn("@preview header Origin https://newkit.github.io\n"
                          "\t\theader @preview Access-Control-Allow-Origin https://newkit.github.io", block)
            self.assertNotIn("Access-Control-Allow-Origin *", block)
            self.assertIn("respond @hidden 404", block)
            # Before the accounts' route and the home page's catch-all.
            self.assertLess(body.index("handle /fonts/*"), body.index("\thandle {"))

    def test_the_csp_allows_fonts_only_from_the_site(self):
        c = ds.caddyfile(self.deploy())
        for dom in ("play.example.test",):
            csp = [l for l in caddy_site(c, dom).splitlines() if "Content-Security-Policy" in l][0]
            self.assertIn("font-src 'self';", csp)
        art = [l for l in c.splitlines() if "Content-Security-Policy" in l and "media-src" in l]
        self.assertTrue(art and all("font-src 'self';" in l for l in art))

    def test_templates_and_sums_are_not_served(self):
        body = caddy_site(ds.caddyfile(self.deploy()), "play.example.test")
        self.assertIn("@hidden path *.tmpl.html /SHA256SUMS /.ocw-verified.json /.rsync-partial/*", body)
        self.assertIn("respond @hidden 404", body)

    def test_the_accounts_path_is_left_to_h2(self):
        # /id/* is added by the accounts service's step (9.2 H2), not here.
        self.assertNotIn("/id", caddy_site(ds.caddyfile(self.deploy()), "play.example.test"))

    def test_home_headers_no_third_party_no_cookies(self):
        c = ds.caddyfile(self.deploy())
        body = caddy_site(c, "play.example.test")
        csp = [l for l in body.splitlines() if "Content-Security-Policy" in l][0]
        self.assertIn("default-src 'self'", csp)
        self.assertNotIn("unsafe-inline", csp)
        self.assertNotRegex(csp, r"https?://")
        for h in ("Referrer-Policy strict-origin-when-cross-origin", "X-Content-Type-Options nosniff",
                  "Permissions-Policy"):
            self.assertIn(h, body)
        self.assertNotIn("Set-Cookie", c)
        self.assertEqual(c.count("{"), c.count("}"))

    def test_the_access_log_masks_addresses_and_tokens(self):
        body = caddy_site(ds.caddyfile(self.deploy()), "play.example.test")
        self.assertIn("output file /var/log/caddy/game.log", body)
        self.assertIn("request>remote_ip ip_mask {\n\t\t\t\t\tipv4 24\n\t\t\t\t\tipv6 48", body)
        self.assertIn("delete access_token", body)


class BuildTests(Tmp):
    def test_the_real_media_list(self):
        m = hb.load_media(HERE / "home" / "media.toml")
        uses = {p["use"] for p in m["pictures"]}
        self.assertIn("hero", uses)
        for w in ("tenerife", "liechtenstein", "andorra", "blackforest"):
            self.assertIn("world:" + w, uses)
        for p in m["pictures"]:
            self.assertGreater(len(p["alt"]), 20, p["name"])
        self.assertTrue(m["base"].startswith("https://"))

    def test_build_and_check(self):
        out, sums = self.build()
        self.assertEqual(hb.check(out), [])
        for n in ("index.html", "home.css", "home.js", "ocw.svg", "imprint.tmpl.html", "privacy.tmpl.html",
                  "datenschutz.tmpl.html") + tuple("media/" + n for n in self.pics):
            self.assertIn(n, sums)
        self.assertEqual(ocw_site.parse_sums((out / "SHA256SUMS").read_text()), sums)
        self.assertEqual(len(self.fetched), len(self.pics))
        self.assertTrue(all(u.startswith("https://art.example.test/days/") and "/w/" in u for u in self.fetched))
        self.build()  # the second build takes the pictures from the cache
        self.assertEqual(len(self.fetched), len(self.pics))

    def test_the_page(self):
        out, _ = self.build()
        page = (out / "index.html").read_text()
        # The browser app on this domain (spec 11.6 *Browser app*), GitHub Pages as its mirror.
        for want in ('class="btn main" href="/ride/"', "Ride now in your browser", "Create an account",
                     'href="https://newkit.github.io/OCW/"', 'href="/ride/?world=',
                     "coming soon", 'href="/ride/xr/"', "github.com/newkit/OCW/releases/tag/v0.2.8",
                     "https://files.example.test:44433/releases/v0.2.8/", "https://art.example.test:44433/",
                     'href="/imprint"', 'href="/privacy"', 'href="/datenschutz"', 'href="/status"',
                     'src="/home.js"', "OpenStreetMap contributors", "SPECIFICATION.md", "OCW-ART"):
            self.assertIn(want, page)
        self.assertNotIn("/id/signup", page)  # no accounts service: coming soon
        self.assertNotIn("Settings → Account", page)
        self.assertIn('fetch("/stats.json"', (out / "home.js").read_text())
        # Every picture's alt text from media.toml; the first one not lazy.
        for i in range(len(self.pics)):
            self.assertIn('alt="Made-up picture %d"' % i, page)
        self.assertNotIn('loading="lazy"', page.split("pic-0.jpg")[1].split(">")[0])

    def test_create_an_account_with_accounts_on(self):
        out, _ = self.build(accounts_url="https://play.example.test:44433/id")
        self.assertEqual(hb.check(out), [])
        page = (out / "index.html").read_text()
        # 9.2 H6 (2026-12-01): Log in → the account page (the Log in page when
        # signed out), Create an account → the choice (e-mail or Google).
        self.assertIn('<a class="btn" href="https://play.example.test:44433/id/account">Log in</a>', page)
        self.assertIn('<a class="btn" href="https://play.example.test:44433/id/create">Create an account</a>', page)
        self.assertIn("One account for the website and every app", page)
        self.assertNotIn("Google there", page, "the line names no provider")
        self.assertNotIn("coming soon", page)
        # Nothing from another site: the link is on the game domain, and the
        # page still loads only its own files.
        self.assertNotIn("google.com", page)
        self.assertNotIn("accounts.google", page)
        for kind in ("src", "srcset"):
            for ref in re.findall(r'\b%s="([^"]*)"' % kind, page):
                self.assertTrue(ref.startswith("/"), ref)

    def test_check_finds_problems(self):
        out, _ = self.build()
        p = out / "index.html"
        good = p.read_text()
        for bad, word in (('<script>alert(1)</script>', "inline <script>"),
                          ('<script src="https://cdn.example.test/x.js"></script>', "external script"),
                          ('<link rel="stylesheet" href="https://fonts.example.test/f.css">', "external link"),
                          ('<p style="color:red">x</p>', "inline style"),
                          ('<img src="/media/unlisted.jpg" alt="x">', "not in media.toml"),
                          ('<img src="/media/pic-1.jpg">', "without alt"),
                          ('<a href="/nowhere.html">x</a>', "does not resolve"),
                          ('<iframe src="/x"></iframe>', "<iframe>"),
                          ('<a href="#" onclick="x()">x</a>', "event handler")):
            p.write_text(good.replace("</main>", bad + "</main>"))
            self.assertTrue(any(word in x for x in hb.check(out)), (bad, hb.check(out)))
        p.write_text(good)
        css = (out / "home.css").read_text()
        (out / "home.css").write_text("@import url(https://fonts.example.test/x.css);")
        self.assertTrue(any("external font" in x for x in hb.check(out)))
        # Fonts only from the server's /fonts/ (spec 3.2.7 *Brand font*).
        (out / "home.css").write_text(css + '@font-face{font-family:x;src:url(/media/x.woff2)}')
        self.assertTrue(any("not one of the server's /fonts/" in x for x in hb.check(out)))
        (out / "home.css").write_text(css + '@font-face{font-family:x;src:url("https://fonts.example.test/x.woff2")}')
        self.assertTrue(any("external font" in x for x in hb.check(out)))
        (out / "home.css").write_text(css)
        self.assertEqual(hb.check(out), [])
        for name in ("media/brand.woff2", "Gobold Uplow.otf"):
            (out / name).write_bytes(b"made-up font bytes")
            self.assertTrue(any("a font file in the site" in x for x in hb.check(out)), name)
            (out / name).unlink()

    def test_headings_take_the_brand_font_then_the_open_fallback(self):
        out, _ = self.build()
        css = (out / "home.css").read_text()
        faces = re.findall(r"@font-face\{(.*?)\}", css, re.S)
        self.assertEqual(sorted(re.findall(r"url\(([^)]+)\)", " ".join(faces))), sorted(hb.FONT_URLS))
        self.assertIn('font-family:"Gobold Uplow","OCW Heading",system-ui', css)
        self.assertRegex(css, r'h1,h2,h3,\.brand b[^{]*\{font-family:"Gobold Uplow","OCW Heading"')
        # The site itself has no font file: the server's /fonts/ has them.
        self.assertFalse([f for f in out.rglob("*") if f.suffix in (".ttf", ".otf", ".woff2")])

    def test_a_picture_that_does_not_match_is_refused(self):
        self.pics["pic-0.jpg"] = b"something else"
        with self.assertRaises(ValueError):
            self.build()
        self.assertFalse((self.tmp / "cache" / "pic-0.jpg").exists())

    def test_offline_needs_the_cache(self):
        os.environ["OCW_HOME_FETCH"] = "off"
        self.addCleanup(os.environ.pop, "OCW_HOME_FETCH", None)
        with self.assertRaises(ValueError):
            hb.fetch_media(hb.load_media(), self.tmp / "empty")

    def test_release_version_from_the_readme(self):
        r = self.tmp / "README.md"
        r.write_text("Download the\n[latest release (1.2.3)](https://github.com/newkit/OCW/releases/tag/v1.2.3)\n")
        self.assertEqual(hb.release_version(r), "1.2.3")
        self.assertIsNone(hb.release_version(self.tmp / "missing.md"))

    def test_legal_preview_fills_the_pages_outside_the_sums(self):
        legal = self.tmp / "home.toml"
        legal.write_text('[imprint]\nname = "Example Cycling GmbH"\nstreet = "Musterweg 1"\n')
        out, sums = self.build(legal=legal)
        self.assertIn("Example Cycling GmbH", (out / "imprint.html").read_text())
        self.assertNotIn("imprint.html", sums)
        self.assertEqual(hb.check(out), [])

    def test_legal_preview_shows_the_contact_image(self):
        old = hb.render_contact_png
        hb.render_contact_png = fake_png
        self.addCleanup(setattr, hb, "render_contact_png", old)
        legal = self.tmp / "home.toml"
        legal.write_text('[imprint]\nname = "Example Cycling GmbH"\nemail = "%s"\nphone = "none"\n' % MAIL)
        out, _ = self.build(legal=legal)
        self.assertEqual(hb.check(out), [])
        for f in out.rglob("*"):
            if f.is_file():
                self.assertNotIn(MAIL.encode(), f.read_bytes(), f.name)
                self.assertNotIn(b"ada.rider", f.read_bytes(), f.name)
        self.assertIn('<img src="/imprint-contact.png?v=', (out / "imprint.html").read_text())
        self.assertNotIn("Telefon", (out / "imprint.html").read_text())


class LegalTests(unittest.TestCase):
    def test_fill_escapes_and_names_what_is_missing(self):
        v = dict(VALUES, managing_directors="Ada <Rider>")
        text, missing = ocw_site.fill_legal("{{name}} {{managing_directors}} {{country_de}} {{email}} "
                                            "{{register_number}} {{vat_id}} {{unknown}}", v)
        self.assertIn("Example Cycling GmbH Ada &lt;Rider&gt; Deutschland", text)
        self.assertIn("[to be filled in by Example Cycling GmbH: commercial register number (HRB …)]", text)
        self.assertIn("{{unknown}}", text)  # not ours: left as it is
        self.assertEqual(missing, ["register_number", "vat_id", "email"])

    def legal_site(self, values: dict, images: bool = True) -> dict:
        """The three legal pages filled in a scratch www/home → {name: html}."""
        site = Path(tempfile.mkdtemp(prefix="ocw-home-mail-"))
        self.addCleanup(shutil.rmtree, site, True)
        for name in hb.LEGAL:
            (site / ("%s.tmpl.html" % name)).write_text(hb.legal_html(name, "0.2.8"))
        if images:
            for mode, n in ocw_site.CONTACT_IMAGES.items():
                (site / n).write_bytes(fake_png(MAIL, mode))
        self.missing = ocw_site.home_legal_dir(site, values)
        self.site = site
        return {n: (site / ("%s.html" % n)).read_text() for n in hb.LEGAL}

    def test_the_contact_email_is_only_an_image(self):
        pages = self.legal_site(dict(VALUES, email=MAIL))
        self.assertNotIn("email", self.missing)
        for name, text in pages.items():
            self.assertNotIn(MAIL, text, name)
            self.assertNotIn("ada.rider", text, name)
            self.assertNotIn("mailto:", text, name)
            self.assertRegex(text, r'<picture class="mail"><source srcset="/imprint-contact-dark\.png\?v=[0-9a-f]{12}" '
                                   r'media="\(prefers-color-scheme: dark\)"><img src="/imprint-contact\.png\?v=[0-9a-f]{12}" '
                                   r'alt="[^"@]+" width="191" height="24"></picture>')
        self.assertIn('alt="E-Mail-Adresse (als Bild)"', pages["imprint"])
        self.assertIn('alt="e-mail address (as an image)"', pages["imprint"])
        self.assertNotIn('alt="e-mail address (as an image)"', pages["datenschutz"])
        self.assertNotIn('alt="E-Mail-Adresse (als Bild)"', pages["privacy"])
        # The file names never carry the address; the page check finds them.
        self.assertEqual(sorted(p.name for p in self.site.glob("*.png")),
                         ["imprint-contact-dark.png", "imprint-contact.png"])
        self.assertEqual([p for p in hb.check(self.site) if "contact" in p], [])

    def test_without_its_image_the_email_is_still_not_text(self):
        pages = self.legal_site(dict(VALUES, email=MAIL), images=False)
        self.assertIn("email", self.missing)
        for name, text in pages.items():
            self.assertNotIn(MAIL, text, name)
            self.assertNotIn("mailto:", text, name)
            self.assertIn("image is missing", text, name)

    def test_phone_none_leaves_the_line_out(self):
        pages = self.legal_site(dict(VALUES, email=MAIL, phone="none"))
        self.assertNotIn("phone", self.missing)
        self.assertNotIn("Telefon", pages["imprint"])
        self.assertNotIn("Telephone", pages["imprint"])
        self.assertNotIn("{{", pages["imprint"])
        self.assertIn('<img src="/imprint-contact.png', pages["imprint"].split("Kontakt")[1].split("</p>")[0])
        pages = self.legal_site(dict(VALUES, email=MAIL, phone="+49 000 0000"))
        self.assertIn("Telefon: +49 000 0000</p>", pages["imprint"])
        self.assertIn("Telephone: +49 000 0000</p>", pages["imprint"])
        pages = self.legal_site(dict(VALUES, email=MAIL))
        self.assertIn("phone", self.missing)
        self.assertIn("telephone number (or: none", pages["imprint"])

    @unittest.skipUnless(has_drawtext(), "ffmpeg with drawtext and DejaVu Sans not here")
    def test_render_the_contact_image(self):
        light, dark = hb.render_contact_png(MAIL, "light"), hb.render_contact_png(MAIL, "dark")
        self.assertEqual(light, hb.render_contact_png(MAIL, "light"))  # the same every time
        for data in (light, dark):
            self.assertEqual(data[:8], b"\x89PNG\r\n\x1a\n")
            w, h = int.from_bytes(data[16:20], "big"), int.from_bytes(data[20:24], "big")
            self.assertEqual(h, 48)
            self.assertEqual(w % 2, 0)
            self.assertTrue(200 < w < 600, w)  # cropped to the text
            self.assertNotIn(b"ada", data)
            for chunk in (b"tEXt", b"iTXt", b"zTXt", b"eXIf"):
                self.assertNotIn(chunk, data)
        self.assertNotEqual(light, dark)

    def test_no_drawtext_is_refused_never_text(self):
        old = hb.shutil.which
        hb.shutil.which = lambda name: None
        self.addCleanup(setattr, hb.shutil, "which", old)
        env = os.environ.pop("OCW_FFMPEG", None)
        self.addCleanup(lambda: env is not None and os.environ.__setitem__("OCW_FFMPEG", env))
        with self.assertRaisesRegex(hb.ContactImageError, "only as an image"):
            hb.render_contact_png(MAIL)
        os.environ["OCW_FFMPEG"] = "/nonexistent/ffmpeg"
        self.addCleanup(os.environ.pop, "OCW_FFMPEG", None)
        with self.assertRaisesRegex(hb.ContactImageError, "only as an image"):
            hb.render_contact_png(MAIL)

    def test_every_template_key_is_known(self):
        known = {k for k, _ in ocw_site.HOME_KEYS} | {"country_de", "email_de"}
        for name in hb.LEGAL:
            src = (HERE / "home" / ("%s.html.in" % name)).read_text()
            self.assertTrue(set(re.findall(r"\{\{([a-z_]+)\}\}", src)) <= known, name)
            self.assertIn("{{name}}", src)

    def test_the_imprint_asks_for_every_detail(self):
        text, missing = ocw_site.fill_legal((HERE / "home" / "imprint.html.in").read_text(), VALUES)
        self.assertEqual(missing, ["managing_directors", "register_court", "register_number", "vat_id", "email",
                                   "phone"])
        self.assertIn("§ 5 DDG", text)
        self.assertIn("Musterweg 1", text)

    def test_privacy_pages_are_drafts_and_say_no_cookies(self):
        for name, words in (("privacy", ("Draft", "No cookies", "not active", "Article 6 (1) (f)")),
                            ("datenschutz", ("Entwurf", "Keine Cookies", "noch nicht aktiv", "Art. 6 Abs. 1"))):
            src = (HERE / "home" / ("%s.html.in" % name)).read_text()
            for w in words:
                self.assertIn(w, src, (name, w))

    def test_home_set_keeps_other_keys_and_refuses_bad_input(self):
        root = Path(tempfile.mkdtemp(prefix="ocw-home-set-"))
        self.addCleanup(shutil.rmtree, root, True)
        ocw_site.home_set(root, "name", "Example Cycling GmbH")
        ocw_site.home_set(root, "street", 'Musterweg "1"')
        ocw_site.home_set(root, "name", "Beispiel Rad GmbH")
        vals = ocw_site.home_values_file(root / ocw_site.HOME_CONFIG)
        self.assertEqual(vals, {"name": "Beispiel Rad GmbH", "street": 'Musterweg "1"'})
        ocw_site.home_set(root, "street", "")
        self.assertEqual(ocw_site.home_values_file(root / ocw_site.HOME_CONFIG), {"name": "Beispiel Rad GmbH"})
        for k, v in (("password", "x"), ("name", "two\nlines"), ("name", "x" * 400)):
            with self.assertRaises(ValueError):
                ocw_site.home_set(root, k, v)

    def test_home_legal_writes_readable_pages(self):
        root = Path(tempfile.mkdtemp(prefix="ocw-home-legal-"))
        self.addCleanup(shutil.rmtree, root, True)
        site = root / ocw_site.HOME_DIR
        site.mkdir(parents=True)
        (site / "imprint.tmpl.html").write_text("<p>{{name}}</p>")
        for k, v in VALUES.items():
            ocw_site.home_set(root, k, v)
        out = io.StringIO()
        with redirect_stdout(out):
            self.assertEqual(ocw_site.main(["home-legal", str(root)]), 0)
        self.assertEqual((site / "imprint.html").read_text(), "<p>Example Cycling GmbH</p>")
        self.assertEqual((site / "imprint.html").stat().st_mode & 0o777, 0o644)
        self.assertIn("missing: nothing", out.getvalue())


@unittest.skipUnless(shutil.which("rsync"), "rsync missing")
class SyncTests(Tmp):
    """home-sync and home-imprint against a local 'server' (fake ssh / rsync)."""

    def setUp(self):
        super().setUp()
        # The same scratch server as test_deploy_server's transfers.
        self.root = self.tmp / "srv"
        self.root.mkdir()
        c = self.tmp / "config"
        (c / "ssh").mkdir(parents=True)
        (c / "machines.toml").write_text(tds.ENTRY.replace("@ROOT@", str(self.root)))
        self.d = ds.load("pub", c)
        fake = self.tmp / "bin"
        fake.mkdir()
        for name, text in (("ssh", tds.FAKE_SSH), ("rsync", tds.FAKE_RSYNC)):
            (fake / name).write_text(text)
            (fake / name).chmod(0o755)
        self.log = self.tmp / "log"
        env = dict(OCW_DEPLOY_SSH=str(fake / "ssh"), OCW_DEPLOY_RSYNC=str(fake / "rsync"), FAKE_LOG=str(self.log),
                   XDG_CACHE_HOME=str(self.tmp / "xdg"))
        old = {k: os.environ.get(k) for k in env}
        os.environ.update(env)
        self.addCleanup(lambda: [os.environ.pop(k, None) if v is None else os.environ.__setitem__(k, v)
                                 for k, v in old.items()])
        # The pictures already in the build's cache (no network in tests).
        cache = self.tmp / "xdg" / "ocw" / "home-media"
        cache.mkdir(parents=True)
        for n, b in self.pics.items():
            (cache / n).write_bytes(b)
        os.environ["OCW_HOME_FETCH"] = "off"
        self.addCleanup(os.environ.pop, "OCW_HOME_FETCH", None)

    def quiet(self, f, *a):
        with redirect_stdout(io.StringIO()) as o, redirect_stderr(io.StringIO()) as e:
            rc = f(*a)
        self.out = o.getvalue() + e.getvalue()
        return rc

    def test_sync_fill_resync(self):
        home = self.root / "www/home"
        a = argparse.Namespace(version="0.2.8", dry_run=False)
        self.assertEqual(self.quiet(ds.cmd_home_sync, self.d, a), 0, self.out)
        self.assertTrue((home / "index.html").is_file())
        self.assertEqual(ocw_site.verify(home, ocw_site.parse_sums((home / "SHA256SUMS").read_text()),
                                         use_cache=False)["bad"], [])
        imprint = (home / "imprint.html").read_text()
        self.assertIn("[to be filled in by the operator: the operator's name]", imprint)
        # The operator's details: only on the server, never printed.
        f = self.tmp / "home.toml"
        f.write_text("[imprint]\n" + "".join('%s = "%s"\n' % kv for kv in VALUES.items()))
        a = argparse.Namespace(set=["phone=+49 000 0000"], from_file=str(f))
        self.assertEqual(self.quiet(ds.cmd_home_imprint, self.d, a), 0, self.out)
        for v in list(VALUES.values()) + ["+49 000 0000"]:
            self.assertNotIn(v, self.out)
        self.assertIn("missing: managing_directors register_court register_number vat_id email", self.out)
        self.assertIn("Example Cycling GmbH", (home / "imprint.html").read_text())
        self.assertIn("+49 000 0000", (home / "imprint.html").read_text())
        self.assertNotIn("Example Cycling GmbH", (self.tmp / "log").read_text())  # not on any command line
        # A second sync keeps the filled pages, removes what is gone.
        (home / "stale.html").write_text("old")
        # The first sync was earlier: rsync's quick check (size and mtime to
        # the second) would otherwise skip index.html, whose "0.2.8" and
        # "0.2.9" have the same size, when both syncs fall in one second.
        for f in home.rglob("*"):
            st = f.lstat()
            os.utime(f, (st.st_atime - 3600, st.st_mtime - 3600), follow_symlinks=False)
        a = argparse.Namespace(version="0.2.9", dry_run=False)
        self.assertEqual(self.quiet(ds.cmd_home_sync, self.d, a), 0, self.out)
        self.assertFalse((home / "stale.html").exists())
        self.assertIn("Example Cycling GmbH", (home / "imprint.html").read_text())
        self.assertIn("v0.2.9", (home / "index.html").read_text())
        for l in self.log.read_text().splitlines():
            self.assertIn("2222", l)
        self.assertIn("home", [p.stem for p in (self.root / "state/syncs").glob("*.json")])

    def test_fonts_sync_sends_the_fallback_and_the_private_brand_font(self):
        fonts = self.root / "www/fonts"
        a = argparse.Namespace(dry_run=False)
        # Without deb's private copy: only the open fallback.
        self.assertEqual(self.quiet(ds.cmd_fonts_sync, self.d, a), 0, self.out)
        self.assertEqual(sorted(p.name for p in fonts.iterdir() if not p.name.startswith(".")),
                         ["Oswald-Bold.ttf", "SHA256SUMS"])
        self.assertIn("brand font: none here", self.out)
        # With it (made-up bytes standing in): sent and checked there; the
        # content is never printed.
        brand = Path(self.d.config_dir) / "fonts" / "brand"
        brand.mkdir(parents=True)
        (brand / "gobold-uplow.woff2").write_bytes(b"made-up brand font bytes")
        (brand / "gobold-uplow.otf").write_bytes(b"made-up brand font otf")
        (brand / "notes.txt").write_text("not sent")
        self.assertEqual(self.quiet(ds.cmd_fonts_sync, self.d, a), 0, self.out)
        self.assertEqual((fonts / "gobold-uplow.woff2").read_bytes(), b"made-up brand font bytes")
        self.assertFalse((fonts / "notes.txt").exists())
        self.assertNotIn("made-up brand font", self.out)
        self.assertEqual(ocw_site.verify(fonts, ocw_site.parse_sums((fonts / "SHA256SUMS").read_text()),
                                         use_cache=False)["bad"], [])
        # Gone from deb: gone from the server at the next sync.
        (brand / "gobold-uplow.otf").unlink()
        self.assertEqual(self.quiet(ds.cmd_fonts_sync, self.d, a), 0, self.out)
        self.assertFalse((fonts / "gobold-uplow.otf").exists())
        self.assertTrue((fonts / "Oswald-Bold.ttf").is_file())

    def test_home_sync_sends_the_fonts_too(self):
        a = argparse.Namespace(version="0.2.8", dry_run=False)
        self.assertEqual(self.quiet(ds.cmd_home_sync, self.d, a), 0, self.out)
        self.assertTrue((self.root / "www/fonts/Oswald-Bold.ttf").is_file())

    def test_sync_links_the_signup_only_with_accounts_on(self):
        home = self.root / "www/home"
        a = argparse.Namespace(version="0.2.8", dry_run=False)
        self.assertEqual(self.quiet(ds.cmd_home_sync, self.d, a), 0, self.out)
        page = (home / "index.html").read_text()
        self.assertIn("coming soon", page)
        self.assertNotIn("/id/create", page)
        self.d.accounts = "on"
        for f in home.rglob("*"):  # rsync's quick check: see test_sync_fill_resync
            st = f.lstat()
            os.utime(f, (st.st_atime - 3600, st.st_mtime - 3600), follow_symlinks=False)
        self.assertEqual(self.quiet(ds.cmd_home_sync, self.d, a), 0, self.out)
        page = (home / "index.html").read_text()
        self.assertIn('href="%s/create"' % ds.accounts_issuer(self.d), page)
        self.assertIn('href="%s/account"' % ds.accounts_issuer(self.d), page)
        self.assertTrue(ds.accounts_issuer(self.d).startswith("https://play.example.test"))
        self.assertNotIn("coming soon", page)

    def test_a_broken_page_is_not_sent(self):
        old = hb.check
        hb.check = lambda out, media_path=None: ["made-up problem"]
        self.addCleanup(setattr, hb, "check", old)
        a = argparse.Namespace(version="0.2.8", dry_run=False)
        self.assertEqual(self.quiet(ds.cmd_home_sync, self.d, a), 1)
        self.assertIn("not sent", self.out)
        self.assertFalse((self.root / "www/home").exists())

    def test_imprint_email_as_image_then_resync(self):
        old = hb.render_contact_png
        hb.render_contact_png = fake_png
        self.addCleanup(setattr, hb, "render_contact_png", old)
        home = self.root / "www/home"
        self.assertEqual(self.quiet(ds.cmd_home_sync, self.d, argparse.Namespace(version="0.2.8", dry_run=False)),
                         0, self.out)
        a = argparse.Namespace(set=["email=" + MAIL, "phone=none"], from_file=None)
        self.assertEqual(self.quiet(ds.cmd_home_imprint, self.d, a), 0, self.out)
        self.assertNotIn(MAIL, self.out)
        self.assertNotIn("phone", self.out.split("missing:")[-1])
        self.assertNotIn("email", self.out.split("missing:")[-1])
        self.assertNotIn(MAIL, self.log.read_text())  # never on a command line
        for n in ocw_site.CONTACT_IMAGES.values():
            self.assertTrue((home / n).is_file(), n)
        self.assertIn(MAIL, (self.root / ocw_site.HOME_CONFIG).read_text())  # only in the server's config

        def no_address():
            for f in home.rglob("*"):
                if f.is_file():
                    self.assertNotIn(MAIL.encode(), f.read_bytes(), f.name)
        no_address()
        self.assertIn('<img src="/imprint-contact.png?v=', (home / "imprint.html").read_text())
        # home-sync keeps the images (not in git) and the pages show them again.
        self.assertEqual(self.quiet(ds.cmd_home_sync, self.d, argparse.Namespace(version="0.2.9", dry_run=False)),
                         0, self.out)
        for n in ocw_site.CONTACT_IMAGES.values():
            self.assertTrue((home / n).is_file(), n)
        self.assertIn('<img src="/imprint-contact.png?v=', (home / "privacy.html").read_text())
        no_address()
        # Removing the e-mail removes its images.
        a = argparse.Namespace(set=["email="], from_file=None)
        self.assertEqual(self.quiet(ds.cmd_home_imprint, self.d, a), 0, self.out)
        self.assertFalse((home / "imprint-contact.png").exists())

    def test_imprint_email_refused_without_drawtext(self):
        def broken(text, mode="light"):
            raise hb.ContactImageError("ffmpeg is not installed here: the contact e-mail is shown only as an image")
        old = hb.render_contact_png
        hb.render_contact_png = broken
        self.addCleanup(setattr, hb, "render_contact_png", old)
        a = argparse.Namespace(set=["email=" + MAIL], from_file=None)
        self.assertEqual(self.quiet(ds.cmd_home_imprint, self.d, a), 2)
        self.assertIn("only as an image", self.out)
        self.assertNotIn(MAIL, self.out)
        self.assertFalse((self.root / ocw_site.HOME_CONFIG).exists())  # nothing set

    def test_unknown_imprint_key(self):
        a = argparse.Namespace(set=["password=x"], from_file=None)
        with self.assertRaises(ValueError):
            ds.cmd_home_imprint(self.d, a)


if __name__ == "__main__":
    unittest.main(verbosity=1)
