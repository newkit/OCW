#!/usr/bin/env python3
"""Tests of the deploy server kit (spec 11.6): the machine entry, the
rendered kit, the checksum logic on both sides, the server-side helper
(current / prev, worlds, latest.json) and the transfers end to end against
a local directory standing in for the server – with a fake ssh and rsync
that record their arguments, so the SSH port is checked in every command.

    python3 deploy/server/test_deploy_server.py      (scripts/test-deploy-server.sh)
"""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import os
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import textwrap
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE / "kit"))
import deploy_server as ds  # noqa: E402
import ocw_site  # noqa: E402

ENTRY = """
[defaults]
port = 22
connect_timeout_s = 3

[[machine]]
name = "pub"
os = "linux"
roles = ["deploy"]
host = "pub.test"
port = 2222
user = "ocwdeploy"
identity_file = "deploy_key"
bootstrap_user = "root"
bootstrap_port = 22
data_root = "@ROOT@"
service_user = "ocwsrv"
game_domain = "play.example.test"
art_domain = "art.example.test"
files_domain = "files.example.test"
acme_email = "admin@example.test"

[[machine]]
name = "builder"
os = "linux"
roles = ["build"]
host = "builder.test"
"""


def sha(b: bytes) -> str:
    return hashlib.sha256(b).hexdigest()


def make_grid(top: Path, version: str, files: dict, signed: bool = True, created: int = 1) -> Path:
    """A grid version as world-builder grid / grid-root write it (made-up
    content): top/VERSION/{root.json, manifests/SHA.json, tiles/…, blocks/…,
    lod/…}, one block manifest per kind of file; top/latest names it."""
    v = top / version
    for rel, b in files.items():
        (v / rel).parent.mkdir(parents=True, exist_ok=True)
        (v / rel).write_bytes(b)
    kinds = {"tiles": [], "blocks": [], "lod": []}
    for rel, b in sorted(files.items()):
        kinds[rel.split("/")[0]].append({"name": rel, "path": rel, "size": len(b), "sha256": sha(b)})
    refs = []
    (v / "manifests").mkdir(parents=True, exist_ok=True)
    for i, (kind, entries) in enumerate(sorted(kinds.items())):
        if not entries:
            continue
        body = json.dumps({"format": 1, "square": "32N/%d/5376/64" % (448 + 64 * i), kind: entries},
                          separators=(",", ":")).encode()
        h = sha(body)
        (v / "manifests" / ("%s.json" % h)).write_bytes(body)
        refs.append({"square": "32N/%d/5376/64" % (448 + 64 * i), "path": "manifests/%s.json" % h,
                     "size": len(body), "sha256": h, "bytes": sum(e["size"] for e in entries)})
    root = {"signed": {"format": 1, "version": version, "created_unix_s": created, "source": "made-up test",
                       "zones": [{"zone": "32N", "blocks": []}], "manifests": refs}}
    if signed:
        root.update(key={"kind": "ocw-signing-key", "name": "made-up test key"}, signature="00")
    (v / "root.json").write_text(json.dumps(root, indent=1) + "\n")
    (top / "latest").write_text(version + "\n")
    return v


class Tmp(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="ocw-deploy-test-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)


class ConfigTests(Tmp):
    def cfg(self, text=ENTRY, root="/srv/ocw"):
        c = self.tmp / "config"
        (c / "ssh").mkdir(parents=True, exist_ok=True)
        (c / "machines.toml").write_text(text.replace("@ROOT@", root))
        return c

    @unittest.skipUnless((HERE.parent.parent / "config/machines.example.toml").is_file(),
                         "config/ is not synced to build machines (remote.sh put it first)")
    def test_example_entry_is_complete_and_not_set_up(self):
        d = ds.example(HERE.parent.parent / "config")
        self.assertEqual(d.problems(), [])
        self.assertIn("not set up", d.setup_issue())
        self.assertEqual(d.port, 2222)
        self.assertEqual(d.bootstrap_port, 22)
        with self.assertRaises(ds.ConfigError):
            ds.usable(d)  # nothing tries to reach a placeholder

    def test_load_fields_and_defaults(self):
        d = ds.load("pub", self.cfg())
        self.assertEqual((d.port, d.bootstrap_port, d.user, d.bootstrap_user), (2222, 22, "ocwdeploy", "root"))
        self.assertEqual((d.voice, d.arch, d.world, d.server_args), ("bundled", "x86_64", "liechtenstein.ocwpkg",
                                                                     "--bots 10 --echo-bot"))
        self.assertTrue(d.identity.endswith("config/ssh/deploy_key"))
        self.assertEqual(d.problems(), [])
        self.assertIsNone(d.setup_issue())

    def test_a_build_machine_is_not_a_deploy_server(self):
        with self.assertRaises(ds.ConfigError):
            ds.load("builder", self.cfg())

    def test_bad_values_are_named_without_values(self):
        bad = ENTRY.replace('user = "ocwdeploy"', 'user = "root"').replace('"art.example.test"', '"Bad_Domain"') \
            .replace('files_domain = "files.example.test"', 'files_domain = "play.example.test"') \
            .replace('acme_email = "admin@example.test"', 'acme_email = "nope"')
        fields = {f for f, _ in ds.load("pub", self.cfg(bad)).problems()}
        self.assertTrue({"user", "art_domain", "art_domain/files_domain", "acme_email"} <= fields, fields)
        with self.assertRaises(ds.ConfigError):
            ds.load("pub", self.cfg(ENTRY.replace("port = 2222", "port = 70000")))

    def test_enabled_false_and_todo_are_not_set_up(self):
        off = ENTRY.replace('roles = ["deploy"]', 'roles = ["deploy"]\nenabled = false')
        self.assertIn("enabled = false", ds.load("pub", self.cfg(off)).setup_issue())
        todo = ENTRY.replace('"pub.test"', '"TODO.invalid"')
        self.assertIn("placeholder", ds.load("pub", self.cfg(todo)).setup_issue())

    def test_check_prints_field_names_never_values(self):
        d = ds.load("pub", self.cfg())
        out = io.StringIO()
        with redirect_stdout(out):
            rc = ds.cmd_check(d, None)
        self.assertEqual(rc, 0)
        for secret in ("pub.test", "ocwdeploy", "play.example.test", "admin@example.test", "2222"):
            self.assertNotIn(secret, out.getvalue())
        self.assertIn("game_domain", out.getvalue())


class RenderTests(Tmp):
    def deploy(self, **kw):
        c = self.tmp / "config"
        (c / "ssh").mkdir(parents=True, exist_ok=True)
        text = ENTRY.replace("@ROOT@", "/srv/ocw")
        for k, v in kw.items():
            line = "%s = %s" % (k, json.dumps(v))
            text, n = re.subn(r"(?m)^%s = .*$" % k, line, text)
            if not n:
                text = text.replace('name = "pub"', 'name = "pub"\n' + line, 1)
        (c / "machines.toml").write_text(text)
        return ds.load("pub", c)

    def test_render_kit(self):
        d = self.deploy()
        out = self.tmp / "kit"
        lines = ds.render(d, out, [22], "ssh-ed25519 AAAATEST ocw-deploy")
        paths = {l.split()[0]: l.split() for l in lines}
        for p in ("/etc/caddy/Caddyfile", "/etc/systemd/system/ocw-server.service", "/etc/ocw/site.env",
                  "/etc/sudoers.d/ocw-deploy", "/etc/fail2ban/jail.d/ocw.conf", "/usr/local/lib/ocw/ocw-start",
                  "/etc/apt/apt.conf.d/20auto-upgrades", "/srv/ocw/config/server.env", "/etc/ocw/secrets.env"):
            self.assertIn(p, paths)
        self.assertEqual(paths["/etc/ocw/secrets.env"][1:], ["0640", "root", "ocwsrv", "keep"])
        self.assertEqual(paths["/etc/sudoers.d/ocw-deploy"][1], "0440")
        self.assertNotIn("/etc/systemd/system/livekit.service", paths)
        env = (out / "site.env").read_text()
        self.assertIn('OCW_SSH_PORT="2222"', env)
        self.assertIn('OCW_SSH_OLD_PORTS="22"', env)
        self.assertIn('OCW_DEPLOY_USER="ocwdeploy"', env)
        f2b = (out / "files/etc/fail2ban/jail.d/ocw.conf").read_text()
        self.assertIn("port = 2222,22", f2b)
        sudo = (out / "files/etc/sudoers.d/ocw-deploy").read_text()
        self.assertTrue(sudo.splitlines()[-1].startswith("ocwdeploy ALL=(root) NOPASSWD: /usr/bin/systemctl restart ocw-server"))
        self.assertEqual((out / "deploy.pub").read_text(), "ssh-ed25519 AAAATEST ocw-deploy\n")
        unit = (out / "files/etc/systemd/system/ocw-server.service").read_text()
        self.assertIn("User=ocwsrv", unit)
        self.assertIn("ReadWritePaths=/srv/ocw/tls /srv/ocw/home /srv/ocw/state", unit)
        self.assertIn("OCW_SERVER_ARGS=--bots 10 --echo-bot", (out / "files/srv/ocw/config/server.env").read_text())
        self.assertIn("@SSH_PORTS@", (out / "nftables.conf.in").read_text())
        self.assertTrue((out / "bootstrap.sh").is_file())
        # Every secret example is a commented placeholder.
        sec = (out / "files/etc/ocw/secrets.env").read_text()
        self.assertTrue(all(l.startswith("#") or not l.strip() for l in sec.splitlines()))
        for name in ds.SECRETS:
            if name.startswith("OCW_") and name not in ds.ACCOUNTS_SECRETS:  # those: AccountsTests
                self.assertIn("# %s=" % name, sec)
        # The HTTP challenge (default): ports 80 and 443, HTTP/3, no acme.sh.
        self.assertNotIn("/etc/ocw/acme.env", paths)
        nft = (out / "nftables.conf.in").read_text()
        self.assertIn("tcp dport { 80, 443 } accept", nft)
        self.assertIn("\t\tudp dport 443 accept", nft)
        self.assertNotIn("@WEB_", nft)
        self.assertIn('OCW_PUBLIC_HTTPS_PORT="443"', env)

    def test_forwarded_ports_and_the_dns_challenge(self):
        """A router forwarding an outside SSH port to sshd's 22 and 44433 to
        Caddy's 443; certificates by the DNS challenge (no inbound port)."""
        d = self.deploy(ssh_listen_port=22, public_https_port=44433, acme_challenge="dns-netcup",
                        route="Puerto de la Cruz - Teide", bootstrap_user="", bootstrap_port=2222)
        self.assertEqual(d.problems(), [])
        self.assertEqual(d.https_url(d.game_domain), "https://play.example.test:44433")
        out = self.tmp / "kit-fwd"
        lines = ds.render(d, out, [2222], None)
        paths = {l.split()[0]: l.split() for l in lines}
        env = (out / "site.env").read_text()
        # sshd stays on 22: never moved, no old port, fail2ban on 22.
        self.assertIn('OCW_SSH_PORT="22"', env)
        self.assertIn('OCW_SSH_OLD_PORTS=""', env)
        self.assertIn("port = 22\n", (out / "files/etc/fail2ban/jail.d/ocw.conf").read_text())
        self.assertIn('OCW_PUBLIC_HTTPS_PORT="44433"', env)
        self.assertIn('OCW_ACME_CHALLENGE="dns-netcup"', env)
        self.assertIn('OCW_ACME_SH_SHA256="%s"' % ds.ACME_SH_SHA256, env)
        # No port 80, no HTTP/3 (its Alt-Svc would name 443).
        nft = (out / "nftables.conf.in").read_text()
        self.assertIn("tcp dport { 443 } accept", nft)
        self.assertNotIn("\t\tudp dport 443 accept", nft)
        c = (out / "files/etc/caddy/Caddyfile").read_text()
        self.assertIn("auto_https off", c)
        self.assertIn("protocols h1 h2\n", c)
        # The fonts' route first (spec 3.2.7), then the game server's paths.
        fonts = "\n".join(ds.fonts_route(self.deploy()) + ds.web_route(self.deploy()))
        self.assertIn("https://play.example.test:443 {\n\timport ocw_tls\n" + fonts + "\n\t@game path /join.json", c)
        self.assertIn("https://art.example.test:443 {\n\timport ocw_tls", c)
        self.assertIn("tls /etc/ocw/certs/fullchain.pem /etc/ocw/certs/key.pem", c)
        self.assertEqual(c.count("{"), c.count("}"))
        # acme.sh: the credentials file root-only, placeholders only; the
        # renewal timer; Caddy waits for the certificate, without --environ.
        self.assertEqual(paths["/etc/ocw/acme.env"][1:], ["0600", "root", "root", "keep"])
        acme = (out / "files/etc/ocw/acme.env").read_text()
        self.assertTrue(all(l.startswith("#") or not l.strip() for l in acme.splitlines()))
        for name in ("NC_Apikey", "NC_Apipw", "NC_CID", "NC_Apikey_Legacy"):
            self.assertIn("# %s=" % name, acme)
        for p in ("/usr/local/lib/ocw/ocw-acme", "/etc/systemd/system/ocw-acme.timer",
                  "/etc/systemd/system/caddy.service.d/ocw.conf"):
            self.assertIn(p, paths)
        drop = (out / "files/etc/systemd/system/caddy.service.d/ocw.conf").read_text()
        self.assertIn("ExecStartPre=/usr/local/lib/ocw/ocw-acme ready", drop)
        self.assertNotIn("--environ", drop)
        self.assertIn("/usr/local/lib/ocw/ocw-acme", (out / "files/etc/sudoers.d/ocw-deploy").read_text())
        # The route, quoted as one value for systemd's EnvironmentFile.
        self.assertIn('OCW_ROUTE="Puerto de la Cruz - Teide"\n', (out / "files/srv/ocw/config/server.env").read_text())
        self.assertEqual(ds.session_pairs(d), ["OCW_WORLD=liechtenstein.ocwpkg", "OCW_SERVER_ARGS=--bots 10 --echo-bot",
                                               'OCW_ROUTE="Puerto de la Cruz - Teide"', "OCW_PUBLIC_HOST="])

    def test_bad_route_and_challenge(self):
        fields = {f for f, _ in self.deploy(route='x"; echo $HOME', acme_challenge="tls").problems()}
        self.assertEqual(fields, {"route", "acme_challenge"})

    def test_netcup_values_from_secrets_toml(self):
        c = self.tmp / "cfgsec"
        c.mkdir()
        (c / "secrets.toml").write_text('[netcup]\ncustomer_number = "12345"\napi_key = "k" \n')
        self.assertEqual(ds.netcup_from_config(c), [("NC_Apikey", "k"), ("NC_CID", "12345")])
        # With an API password it is a legacy CCP key: sent as NC_Apikey and NC_Apikey_Legacy.
        (c / "secrets.toml").write_text('[netcup]\ncustomer_number = "12345"\napi_key = "k"\napi_password = "p"\n')
        self.assertEqual(ds.netcup_from_config(c),
                         [("NC_Apikey", "k"), ("NC_Apipw", "p"), ("NC_CID", "12345"), ("NC_Apikey_Legacy", "k")])
        with self.assertRaises(ds.ConfigError):
            ds.netcup_from_config(self.tmp)

    def test_the_browser_app_route(self):
        """Spec 11.6 *Browser app*: /ride/ on the game site, before the
        catch-all home page, with the headers make web-serve sends, wasm's
        type, the worlds kept a day and the rest revalidated, its own
        bookkeeping never served; /ride redirects."""
        d = self.deploy(acme_challenge="dns-netcup", public_https_port=44433)
        c = ds.caddyfile(d)
        game = c.split("https://play.example.test:443 {", 1)[1].split("\n}\n", 1)[0]
        block = game.split("\thandle /ride/* {\n", 1)[1].split("\n\t}\n", 1)[0]
        self.assertEqual(game.count("handle /ride/* {"), 1)
        self.assertIn("\tredir /ride /ride/ 308\n", game)
        self.assertLess(game.index("handle /ride/*"), game.index("\thandle {\n"))
        self.assertIn("\t\troot * /srv/ocw/www\n", block)  # /ride/x → www/ride/x (the link)
        for h in ("Cross-Origin-Opener-Policy same-origin", "Cross-Origin-Embedder-Policy require-corp",
                  "Cross-Origin-Resource-Policy same-origin", "X-Content-Type-Options nosniff",
                  "header @wasm Content-Type application/wasm", "file_server"):
            self.assertIn(h, block)
        # The same isolation headers as the local server the tests use.
        serve = (HERE.parent.parent / "scripts" / "web-serve.py").read_text()
        for h in ('"Cross-Origin-Opener-Policy", "same-origin"', '"Cross-Origin-Embedder-Policy", "require-corp"'):
            self.assertIn(h, serve)
        self.assertIn('@webworlds path /ride/worlds/*\n\t\theader @webworlds Cache-Control "public, max-age=86400"',
                      block)
        self.assertIn('@webapp not path /ride/worlds/*\n\t\theader @webapp Cache-Control "no-cache"', block)
        self.assertIn("@hidden path /ride/SHA256SUMS /ride/.ocw-verified.json", block)
        self.assertNotIn("Content-Security-Policy", block)  # the app's own needs (wasm, wss, Bluetooth)
        self.assertNotIn("Permissions-Policy", block)  # voice needs the microphone
        self.assertEqual(c.count("{"), c.count("}"))
        self.assertEqual(ds.web_app_page(d), "https://play.example.test:44433/ride/")

    def test_caddyfile_sites(self):
        c = ds.caddyfile(self.deploy())
        fonts = "\n".join(ds.fonts_route(self.deploy()) + ds.web_route(self.deploy()))
        self.assertIn("play.example.test {\n" + fonts + "\n\t@game path /join.json", c)
        self.assertIn("root * /srv/ocw/www/art/site", c)
        self.assertNotIn("www/art/files", c)  # the art files moved to files_domain /art/ (2026-11-30)
        # The art site loads media only from itself and the files domain (no third parties).
        csp = [l for l in c.splitlines() if "Content-Security-Policy" in l and "media-src" in l][0]
        self.assertIn("default-src 'self'", csp)
        self.assertEqual(sorted(set(re.findall(r"https://[^ ;\"]+", csp))), ["https://files.example.test"])
        self.assertIn("\t@artfiles {\n\t\tpath /art/*", c)
        self.assertIn("@artmoving path /art/MANIFEST.tsv /art/videos/ocw-build-diary.mp4", c)
        self.assertIn("root * /srv/ocw/www/files", c)
        self.assertIn("file_server browse", c)
        self.assertIn("email admin@example.test", c)
        self.assertEqual(c.count("{"), c.count("}"))
        noart = ds.caddyfile(self.deploy(art_domain="", files_domain=""))
        self.assertNotIn("www/art", noart)
        self.assertNotIn("www/files", noart)

    def test_caddyfile_grid_headers(self):
        """Spec 4.7.4 S-3e: the grid's hashed files immutable for a year,
        latest / versions.json / roots revalidated, CORS (ranges) and CORP
        for the browser app, the bookkeeping hidden, the JSON compressed."""
        c = ds.caddyfile(self.deploy())
        files = c[c.index("files.example.test {"):]
        files = files[:files.index("\n}\n")]
        self.assertIn("\tencode zstd gzip", files)  # the JSON manifests (application/json)
        self.assertIn("not path */latest.json */index.json */SHA256SUMS /worlds/grid/*", files)
        self.assertIn("@gridmoving path /worlds/grid/latest /worlds/grid/versions.json /worlds/grid/*/root.json",
                      files)
        self.assertIn("header @gridmoving Cache-Control \"no-cache\"", files)
        fixed = files[files.index("\t@gridfixed {"):]
        self.assertIn("\t\tpath /worlds/grid/*\n\t\tnot path /worlds/grid/latest", fixed)
        self.assertIn("header @gridfixed Cache-Control \"public, max-age=31536000, immutable\"", files)
        grid = files[files.index("\theader @grid {"):]
        grid = grid[:grid.index("\t}")]
        for h in ("Access-Control-Allow-Origin \"*\"", "Cross-Origin-Resource-Policy cross-origin",
                  "Access-Control-Expose-Headers \"Content-Range"):
            self.assertIn(h, grid)
        self.assertIn("Access-Control-Allow-Headers \"Range, If-Range\"", files)
        self.assertIn("respond @gridpreflight 204", files)
        self.assertIn("/worlds/grid/.* /worlds/grid/*/.* /worlds/grid/objects/*", files)
        self.assertIn("respond @gridhidden 404", files)
        # The grid's rules come before the file server, the hidden paths first.
        self.assertLess(files.index("respond @gridhidden 404"), files.index("respond @gridpreflight 204"))
        self.assertLess(files.index("@gridfixed"), files.index("file_server browse"))
        self.assertEqual(c.count("{"), c.count("}"))

    @unittest.skipUnless(shutil.which("caddy"), "caddy missing")
    def test_caddyfile_validates(self):
        p = self.tmp / "Caddyfile"
        p.write_text(ds.caddyfile(self.deploy()))
        r = subprocess.run(["caddy", "adapt", "--adapter", "caddyfile", "--config", str(p)],
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)

    def test_livekit_voice_and_reboot(self):
        out = self.tmp / "kit2"
        lines = ds.render(self.deploy(voice="livekit", auto_reboot="04:30"), out, [])
        self.assertIn("/etc/systemd/system/livekit.service", {l.split()[0] for l in lines})
        uu = (out / "files/etc/apt/apt.conf.d/52ocw-unattended-upgrades").read_text()
        self.assertIn('Automatic-Reboot "true"', uu)
        self.assertIn('Automatic-Reboot-Time "04:30"', uu)
        self.assertIn('OCW_SSH_OLD_PORTS=""', (out / "site.env").read_text())
        # Q2 (b): the separate LiveKit gets its keys by its environment from
        # ocw-livekit (no secret in the unit), the bundled one's settings.
        unit = (out / "files/etc/systemd/system/livekit.service").read_text()
        self.assertIn("ExecStart=/usr/local/lib/ocw/ocw-livekit", unit)
        self.assertNotIn("$OCW_LIVEKIT", unit)
        self.assertIn("/usr/local/lib/ocw/ocw-livekit", {l.split()[0] for l in lines})
        y = (out / "files/etc/ocw/livekit.yaml").read_text()
        for want in ("port: 7880", "tcp_port: 7881", "udp_port: 7882", "use_external_ip: true",
                     "advertise_internal_ip: true", "empty_timeout: 300"):
            self.assertIn(want, y)
        y = ds.livekit_yaml(self.deploy(voice="livekit", public_host="203.0.113.10"))
        self.assertIn('use_external_ip: false\n  node_ip: "203.0.113.10"', y)
        # The keys are made on the server: no value in the command sent.
        self.assertNotIn("echo", ds.LIVEKIT_KEYS_SNIPPET)
        self.assertIn("--no-restart", ds.LIVEKIT_KEYS_SNIPPET)

    def test_render_refuses_a_bad_entry(self):
        with self.assertRaises(ds.ConfigError):
            ds.render(self.deploy(voice="cloud"), self.tmp / "k3", [])


class SumsTests(Tmp):
    def test_parse_sums(self):
        a, b = "a" * 64, "B" * 64
        s = ocw_site.parse_sums("%s  one.zip\n%s *sub/two.mp4\n\n# c\n" % (a, b))
        self.assertEqual(s, {"one.zip": a, "sub/two.mp4": b.lower()})
        for bad in ("xyz  one.zip", "%s  ../etc/passwd" % a, "%s  /abs" % a, "%s  a/../b" % a,
                    "%s  x\n%s  x" % (a, b)):
            with self.assertRaises(ValueError, msg=bad):
                ocw_site.parse_sums(bad)
        self.assertEqual(ocw_site.parse_sums(ocw_site.format_sums(s)), s)

    def test_verify_with_cache(self):
        d = self.tmp
        (d / "a.zip").write_bytes(b"alpha")
        (d / "b.mp4").write_bytes(b"beta")
        sums = {"a.zip": sha(b"alpha"), "b.mp4": sha(b"beta"), "c.zip": sha(b"gamma")}
        r = ocw_site.verify(d, sums)
        self.assertEqual((sorted(r["ok"]), r["missing"], r["bad"], r["hashed"]), (["a.zip", "b.mp4"], ["c.zip"], [], 2))
        r = ocw_site.verify(d, sums, ["a.zip", "b.mp4"])
        self.assertEqual(r["hashed"], 0)  # cached
        (d / "b.mp4").write_bytes(b"BETA")  # changed (size the same)
        os.utime(d / "b.mp4", ns=(1, 1))
        r = ocw_site.verify(d, sums, ["a.zip", "b.mp4"])
        self.assertEqual((r["bad"], r["hashed"]), (["b.mp4"], 1))
        self.assertEqual(ocw_site.verify(d, sums, ["zzz"])["bad"], ["zzz"])  # not in sums

    def test_verify_cli_deletes_bad(self):
        d = self.tmp
        (d / "a.zip").write_bytes(b"alpha")
        (d / "b.zip").write_bytes(b"broken")
        sp = d / "S"
        sp.write_text(ocw_site.format_sums({"a.zip": sha(b"alpha"), "b.zip": sha(b"beta")}))
        out = io.StringIO()
        with redirect_stdout(out):
            rc = ocw_site.main(["verify", str(d), str(sp), "--delete-bad"])
        self.assertEqual(rc, 1)
        self.assertIn("FAILED checksum b.zip", out.getvalue())
        self.assertFalse((d / "b.zip").exists())
        self.assertTrue((d / "a.zip").exists())

    def test_parse_check_output(self):
        self.assertEqual(ocw_site.parse_check_output("a.zip: OK\nb.zip: FAILED\nc: FAILED open or read\n"),
                         ["b.zip", "c"])

    def test_local_verify_cache(self):
        os.environ["XDG_CACHE_HOME"] = str(self.tmp / "cache")
        (self.tmp / "x").write_bytes(b"x")
        files = {"x": str(self.tmp / "x"), "y": str(self.tmp / "missing")}
        self.assertEqual(ds.local_verify(files, {"x": sha(b"x"), "y": sha(b"y")}, "t"), ["y"])
        self.assertEqual(ds.local_verify({"x": files["x"]}, {"x": sha(b"other")}, "t"), ["x"])

    def test_art_plan_is_checked(self):
        p = self.tmp / "plan.json"
        good = {"areas": {"media": {"2026-11-11/a.jpg": {"path": "/x", "sha256": "1" * 64, "size": 1}}}}
        p.write_text(json.dumps(good))
        self.assertEqual(ds.art_plan(p)["areas"]["media"]["2026-11-11/a.jpg"]["sha256"], "1" * 64)
        for bad in ({"areas": {"secret": {}}},
                    {"areas": {"media": {"../etc/passwd": {"path": "/x", "sha256": "1" * 64}}}},
                    {"areas": {"days": {"a.zip": {"path": "/x", "sha256": "nothex"}}}}):
            p.write_text(json.dumps(bad))
            with self.assertRaises(ValueError):
                ds.art_plan(p)
        with self.assertRaises(ds.ConfigError):
            ds.art_plan(self.tmp / "missing.json")

    def test_art_index(self):
        top = self.tmp / "art"
        media = {"2026-11-11/a.jpg": b"a", "2026-11-11/b+c.mp4": b"bb", "2026-11-12/c.png": b"c"}
        sums = {}
        for n, b in media.items():
            (top / "media" / n).parent.mkdir(parents=True, exist_ok=True)
            (top / "media" / n).write_bytes(b)
            sums[n] = sha(b)
        (top / "media" / "SHA256SUMS").write_text(ocw_site.format_sums(sums))
        (top / "days").mkdir()
        (top / "days" / "ocw-build-history-2026-11-11.zip").write_bytes(b"zip")
        (top / "days" / "SHA256SUMS").write_text(ocw_site.format_sums({"ocw-build-history-2026-11-11.zip": sha(b"zip"),
                                                                       "gone.zip": sha(b"x")}))
        res = ocw_site.art_index(top)
        self.assertEqual(res, {"days": (1, 3), "media": (3, 4)})
        day = ocw_site.parse_sums((top / "media/2026-11-11/SHA256SUMS").read_text())
        self.assertEqual(day, {"a.jpg": sha(b"a"), "b+c.mp4": sha(b"bb")})
        page = (top / "media/2026-11-11/index.html").read_text()
        self.assertIn('href="b%2Bc.mp4">b+c.mp4</a>', page)
        self.assertNotIn("<script", page)
        self.assertIn('href="2026-11-12/"', (top / "media/index.html").read_text())
        days = (top / "days/index.html").read_text()
        self.assertIn("ocw-build-history-2026-11-11.zip", days)
        self.assertNotIn("gone.zip", days)  # only files that are there
        self.assertIn('href="media/"', (top / "index.html").read_text())

    def test_art_prune(self):
        """Withheld files go from every area (matched by day and name), their
        lines from SHA256SUMS; with a plan, media/gallery/days files it does
        not name go too (videos never); emptied day folders are removed."""
        top = self.tmp / "art"
        media = {"2026-11-19/garbled.png": b"g", "2026-11-19/fine.png": b"f", "2026-11-20/only.png": b"o",
                 "2026-11-21/stray.png": b"s"}
        sums = {}
        for n, b in media.items():
            (top / "media" / n).parent.mkdir(parents=True, exist_ok=True)
            (top / "media" / n).write_bytes(b)
            sums[n] = sha(b)
        (top / "media/SHA256SUMS").write_text(ocw_site.format_sums(sums))
        (top / "media/.rsync-partial").mkdir()
        (top / "gallery/2026-11-20").mkdir(parents=True)
        (top / "gallery/2026-11-20/only.png").write_bytes(b"o")  # an old layout: found in every area
        (top / "gallery/gallery-2026-11-19.zip").write_bytes(b"z")
        (top / "videos").mkdir()
        (top / "videos/old.mp4").write_bytes(b"v")
        (top / "days").mkdir()
        (top / "days/index.md").write_text("x")
        ocw_site.art_index(top)
        withheld = ["# a comment", "2026-11-19/garbled.png", "2026-11-20/only.png  # a note", "2026-11-22/never-sent.png"]
        dry = ocw_site.art_prune(top, withheld, dry=True)
        self.assertEqual({a: [g[0] for g in v] for a, v in dry["areas"].items()},
                         {"media": ["2026-11-19/garbled.png", "2026-11-20/only.png"], "gallery": ["2026-11-20/only.png"]})
        self.assertEqual(dry["found"], {("2026-11-19", "garbled.png"), ("2026-11-20", "only.png")})
        self.assertTrue((top / "media/2026-11-19/garbled.png").is_file())  # dry run: nothing changed
        self.assertEqual(ocw_site.parse_sums((top / "media/SHA256SUMS").read_text()), sums)
        keep = {"media": ["2026-11-19/fine.png", "2026-11-20/only.png"], "gallery": ["gallery-2026-11-19.zip"],
                "days": [], "videos": []}
        res = ocw_site.art_prune(top, withheld, keep)
        self.assertEqual([(g[0], g[2]) for g in res["areas"]["media"]],
                         [("2026-11-19/garbled.png", "withheld"), ("2026-11-20/only.png", "withheld"),
                          ("2026-11-21/stray.png", "not in plan")])
        self.assertEqual(res["skipped"], ["days"])  # an empty plan area never empties a folder
        self.assertFalse((top / "media/2026-11-19/garbled.png").exists())
        self.assertTrue((top / "media/2026-11-19/fine.png").is_file())
        self.assertFalse((top / "media/2026-11-20").exists())  # emptied: index and sums removed too
        self.assertFalse((top / "gallery/2026-11-20/only.png").exists())
        self.assertTrue((top / "gallery/gallery-2026-11-19.zip").is_file())
        self.assertTrue((top / "videos/old.mp4").is_file())  # videos/ is never pruned as not in plan
        self.assertTrue((top / "days/index.md").is_file())
        self.assertEqual(ocw_site.parse_sums((top / "media/SHA256SUMS").read_text()),
                         {"2026-11-19/fine.png": sha(b"f")})
        ocw_site.art_index(top)
        self.assertNotIn("garbled", (top / "media/2026-11-19/index.html").read_text())
        self.assertNotIn("2026-11-20", (top / "media/index.html").read_text())

    def test_release_and_world_names(self):
        self.assertEqual(ds.release_version(["OpenCyclingWorld-0.2.7-f99daa2a-web.zip",
                                             "OpenCyclingWorld-Studio-0.2.7-f99daa2a-macos-arm64.dmg", "x.zip"]), "0.2.7")
        self.assertIsNone(ds.release_version(["OpenCyclingWorld-0.2.7-a-web.zip", "OpenCyclingWorld-0.2.8-b-web.zip"]))
        names = ["ocw-world-andorra-0.2.7.zip", "andorra-osm-source.zip", "liechtenstein-3.ocwpkg",
                 "liechtenstein-3.manifest.json", "preview-worlds.json", "OpenCyclingWorld-0.2.7-x-web.zip"]
        self.assertEqual([n for n in names if ds.WORLD_FILE.match(n)], names[:5])


class ServerSideTests(Tmp):
    """ocw_site.py's server steps against a scratch data root (systemctl stubbed)."""

    def setUp(self):
        super().setUp()
        self.root = self.tmp / "srv"
        for p in ("server/bin", "worlds/live", "config", "state", "www/files/releases"):
            (self.root / p).mkdir(parents=True)
        self.calls = self.tmp / "calls"
        stub = self.tmp / "systemctl"
        stub.write_text("#!/bin/sh\necho \"$*\" >>%s\n" % self.calls)
        stub.chmod(0o755)
        os.environ.update(OCW_SITE_SYSTEMCTL=str(stub), OCW_SITE_JOIN_URL="skip", OCW_SITE_WAIT_S="0")

    def bundle(self, bid, data=b"bin"):
        d = self.root / "server" / "bin" / bid
        d.mkdir()
        (d / "ocw-server").write_bytes(data)
        (d / "SHA256SUMS").write_text(ocw_site.format_sums({"ocw-server": sha(data)}))
        return d

    def quiet(self, f, *a):
        with redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
            return f(*a)

    def web_site(self, wid, items):
        d = self.root / "www/ride-sites" / wid
        d.mkdir(parents=True)
        for n, b in items.items():
            (d / n).parent.mkdir(parents=True, exist_ok=True)
            (d / n).write_bytes(b)
        (d / "SHA256SUMS").write_text(ocw_site.format_sums({n: sha(b) for n, b in items.items()}))
        return d

    def test_web_sites_switch_atomically_and_roll_back(self):
        """Spec 11.6 *Browser app*: www/ride points at the checked site,
        www/ride.prev at the one before; a bad site never goes live; a seed
        links the current site's files (never its checksums)."""
        site1 = {"index.html": b"<p>1", "config.json": b"{}", "worlds/w/1/w.ocwpkg": b"W" * 100}
        self.web_site("aaa-1", site1)
        self.assertEqual(self.quiet(ocw_site.web_activate, self.root, "aaa-1"), 0)
        self.assertEqual(os.readlink(self.root / "www/ride"), "ride-sites/aaa-1")
        self.assertFalse((self.root / "www/ride.prev").is_symlink())
        self.assertEqual((self.root / "www/ride/index.html").read_bytes(), b"<p>1")
        # The next site seeded from the current one: hard links, no SHA256SUMS.
        self.assertEqual(self.quiet(ocw_site.web_seed, self.root, "bbb-2"), 0)
        new = self.root / "www/ride-sites/bbb-2"
        self.assertEqual(os.stat(new / "worlds/w/1/w.ocwpkg").st_ino,
                         os.stat(self.root / "www/ride-sites/aaa-1/worlds/w/1/w.ocwpkg").st_ino)
        self.assertFalse((new / "SHA256SUMS").exists())
        # A changed file is written anew (as rsync does), the old site keeps its own.
        (new / "index.html").unlink()
        (new / "index.html").write_bytes(b"<p>2")
        (new / "SHA256SUMS").write_text(ocw_site.format_sums(
            {"index.html": sha(b"<p>2"), "config.json": sha(b"{}")}))
        # Not named by the new set: removed when it goes live (left from the seed).
        self.assertEqual(self.quiet(ocw_site.web_activate, self.root, "bbb-2"), 0)
        self.assertFalse((new / "worlds").exists())
        self.assertEqual(os.readlink(self.root / "www/ride"), "ride-sites/bbb-2")
        self.assertEqual(os.readlink(self.root / "www/ride.prev"), "ride-sites/aaa-1")
        self.assertEqual((self.root / "www/ride-sites/aaa-1/index.html").read_bytes(), b"<p>1")
        self.assertTrue((self.root / "www/ride-sites/aaa-1/worlds/w/1/w.ocwpkg").exists())
        # A damaged site is refused; the current one stays.
        bad = self.web_site("ccc-3", {"index.html": b"x", "config.json": b"{}"})
        (bad / "index.html").write_bytes(b"damaged")
        self.assertEqual(self.quiet(ocw_site.web_activate, self.root, "ccc-3"), 1)
        self.assertEqual(os.readlink(self.root / "www/ride"), "ride-sites/bbb-2")
        self.web_site("ddd-4", {"other.html": b"x"})  # no page, no config
        self.assertEqual(self.quiet(ocw_site.web_activate, self.root, "ddd-4"), 1)
        self.assertEqual(self.quiet(ocw_site.web_activate, self.root, "../x"), 2)
        # Back and forth.
        self.assertEqual(self.quiet(ocw_site.web_rollback, self.root), 0)
        self.assertEqual(os.readlink(self.root / "www/ride"), "ride-sites/aaa-1")
        self.assertEqual(os.readlink(self.root / "www/ride.prev"), "ride-sites/bbb-2")
        # Pruning keeps current and prev.
        for i in range(5):
            self.web_site("old-%d" % i, {"index.html": b"o", "config.json": b"{}"})
        gone = ocw_site.prune_web(self.root, keep=1)
        self.assertNotIn("aaa-1", gone)
        self.assertNotIn("bbb-2", gone)
        self.assertTrue((self.root / "www/ride-sites/aaa-1").is_dir())
        self.assertTrue((self.root / "www/ride-sites/bbb-2").is_dir())
        # A real folder at www/ride is never replaced.
        os.unlink(self.root / "www/ride")
        (self.root / "www/ride").mkdir()
        self.assertEqual(ocw_site.main(["web-activate", str(self.root), "bbb-2"]), 1)
        self.assertTrue((self.root / "www/ride").is_dir())

    def test_activate_keeps_prev_and_rolls_back(self):
        self.bundle("v1")
        self.bundle("v2", b"bin2")
        self.assertEqual(self.quiet(ocw_site.activate_server, self.root, "v1"), 0)
        self.assertEqual(self.quiet(ocw_site.activate_server, self.root, "v2"), 0)
        link = lambda n: os.readlink(self.root / "server" / n)  # noqa: E731
        self.assertEqual((link("current"), link("prev")), ("bin/v2", "bin/v1"))
        self.assertTrue(os.stat(self.root / "server/bin/v2/ocw-server").st_mode & stat.S_IXUSR)
        self.assertEqual(self.quiet(ocw_site.rollback_server, self.root), 0)
        self.assertEqual((link("current"), link("prev")), ("bin/v1", "bin/v2"))
        self.assertIn("restart ocw-server", self.calls.read_text())

    def test_a_bundle_that_does_not_come_up_is_rolled_back(self):
        self.bundle("good")
        self.quiet(ocw_site.activate_server, self.root, "good")
        self.bundle("bad", b"bad")
        os.environ["OCW_SITE_JOIN_URL"] = "http://127.0.0.1:9/join.json"  # nothing answers
        self.assertEqual(self.quiet(ocw_site.activate_server, self.root, "bad"), 1)
        self.assertEqual(os.readlink(self.root / "server/current"), "bin/good")

    def test_a_tampered_bundle_is_refused(self):
        d = self.bundle("t1")
        (d / "ocw-server").write_bytes(b"tampered")
        self.assertEqual(self.quiet(ocw_site.activate_server, self.root, "t1"), 1)
        self.assertFalse((self.root / "server/current").exists())
        self.assertEqual(self.quiet(ocw_site.activate_server, self.root, "../x"), 2)

    def test_install_and_rollback_world(self):
        live = self.root / "worlds/live"
        (live / "w.ocwpkg").write_bytes(b"old")
        inc = self.tmp / "inc"
        inc.mkdir()
        (inc / "w.ocwpkg").write_bytes(b"new")
        (inc / "w.ocwpkg.manifest.json").write_bytes(b"{}")
        (inc / "SHA256SUMS").write_text(ocw_site.format_sums({"w.ocwpkg": sha(b"new"), "w.ocwpkg.manifest.json": sha(b"{}")}))
        self.assertEqual(self.quiet(ocw_site.install_world, self.root, inc, "w.ocwpkg"), 0)
        self.assertEqual((live / "w.ocwpkg").read_bytes(), b"new")
        self.assertEqual((live / "w.ocwpkg.prev").read_bytes(), b"old")
        self.assertIn("OCW_WORLD=w.ocwpkg", (self.root / "config/server.env").read_text())
        self.assertEqual(self.quiet(ocw_site.rollback_world, self.root, "w.ocwpkg"), 0)
        self.assertEqual((live / "w.ocwpkg").read_bytes(), b"old")
        self.assertEqual((live / "w.ocwpkg.prev").read_bytes(), b"new")

    def test_install_world_refuses_a_bad_set(self):
        inc = self.tmp / "inc2"
        inc.mkdir()
        (inc / "w.ocwpkg").write_bytes(b"x")
        (inc / "SHA256SUMS").write_text(ocw_site.format_sums({"w.ocwpkg": sha(b"y")}))
        self.assertEqual(self.quiet(ocw_site.install_world, self.root, inc, None), 1)
        self.assertFalse((self.root / "worlds/live/w.ocwpkg").exists())

    def test_set_env_value(self):
        p = self.root / "config/server.env"
        p.write_text("# c\nOCW_WORLD=a.ocwpkg\nOCW_SERVER_ARGS=--bots 1\n")
        ocw_site.set_env_value(p, "OCW_WORLD", "b.ocwpkg")
        self.assertEqual(p.read_text(), "# c\nOCW_WORLD=b.ocwpkg\nOCW_SERVER_ARGS=--bots 1\n")
        with self.assertRaises(ValueError):
            ocw_site.set_env_value(p, "x", "y")

    def test_set_session(self):
        """`session`: the entry's values into server.env (a route with
        spaces quoted for systemd, an empty value removes the key), restart."""
        p = self.root / "config/server.env"
        p.write_text("# c\nOCW_WORLD=a.ocwpkg\nOCW_PUBLIC_HOST=198.51.100.9\n")
        rc = ocw_site.set_session(self.root, ["OCW_WORLD=t.ocwpkg", 'OCW_ROUTE="Puerto de la Cruz - Teide"',
                                              "OCW_PUBLIC_HOST="], wait_s=0)
        self.assertEqual(rc, 0)
        self.assertEqual(p.read_text(), '# c\nOCW_WORLD=t.ocwpkg\nOCW_ROUTE="Puerto de la Cruz - Teide"\n')
        self.assertEqual(ocw_site.set_session(self.root, ["HOME=/x"], wait_s=0), 2)

    def test_latest_json(self):
        top = self.root / "www/files/releases"
        for v in ("v0.2.6", "v0.2.10", "v0.2.7"):
            (top / v).mkdir()
            (top / v / "a.zip").write_bytes(v.encode())
            (top / v / "SHA256SUMS").write_text(ocw_site.format_sums({"a.zip": sha(v.encode())}))
        idx = ocw_site.write_latest(self.root, "releases", "https://files.example.test")
        self.assertEqual([s["version"] for s in idx["sets"]], ["v0.2.10", "v0.2.7", "v0.2.6"])
        latest = json.loads((top / "latest.json").read_text())
        self.assertEqual(latest["version"], "v0.2.10")
        self.assertEqual(latest["files"][0]["url"], "https://files.example.test/releases/v0.2.10/a.zip")
        self.assertEqual(latest["files"][0]["sha256"], sha(b"v0.2.10"))

    def test_prune_keeps_current_and_prev(self):
        for i in range(8):
            self.bundle("b%d" % i)
            os.utime(self.root / ("server/bin/b%d" % i), (1000 + i, 1000 + i))
        ocw_site._set_link(self.root, "current", "b0")
        ocw_site._set_link(self.root, "prev", "b1")
        gone = ocw_site.prune_bundles(self.root, keep=3)
        self.assertEqual(sorted(gone), ["b2", "b3", "b4"])


FAKE_SSH = r'''#!/usr/bin/env python3
# Fake ssh: records its arguments, then runs the command locally (the
# scratch data root stands in for the server).
import os, subprocess, sys
a = sys.argv[1:]
with open(os.environ["FAKE_LOG"], "a") as f:
    f.write("ssh " + " ".join(a) + "\n")
if os.environ.get("FAKE_DENY_PORT") and a[a.index("-p") + 1] == os.environ["FAKE_DENY_PORT"]:
    sys.exit(255)  # sshd no longer there
i = 0
while i < len(a):
    if a[i] in ("-i", "-p", "-o"):
        i += 2
    elif a[i].startswith("-"):
        i += 1
    else:
        break
cmd = a[i + 1] if i + 1 < len(a) else "true"
sys.exit(subprocess.run(["sh", "-c", cmd]).returncode)
'''

FAKE_RSYNC = r'''#!/usr/bin/env python3
# Fake rsync: records its arguments, drops -e and the host, runs rsync
# locally; FAKE_CORRUPT names a file it damages after the copy.
import os, re, subprocess, sys
a = sys.argv[1:]
with open(os.environ["FAKE_LOG"], "a") as f:
    f.write("rsync " + " ".join(a) + "\n")
out, i = [], 0
while i < len(a):
    if a[i] == "-e":
        i += 2
        continue
    out.append(re.sub(r"^[^/\s:]+@[^:\s]+:", "", a[i]))
    i += 1
r = subprocess.run(["rsync"] + out).returncode
bad = os.environ.get("FAKE_CORRUPT")
if bad and os.path.exists(bad):
    with open(bad, "ab") as f:
        f.write(b"corrupt")
sys.exit(r)
'''


@unittest.skipUnless(shutil.which("rsync"), "rsync missing")
class TransferTests(Tmp):
    """push_set, art-sync, publish-* and deploy against a local 'server'."""

    def setUp(self):
        super().setUp()
        self.root = self.tmp / "srv"
        self.root.mkdir()
        c = self.tmp / "config"
        (c / "ssh").mkdir(parents=True)
        (c / "machines.toml").write_text(ENTRY.replace("@ROOT@", str(self.root)))
        self.d = ds.load("pub", c)
        fake = self.tmp / "bin"
        fake.mkdir()
        for name, text in (("ssh", FAKE_SSH), ("rsync", FAKE_RSYNC)):
            (fake / name).write_text(text)
            (fake / name).chmod(0o755)
        self.log = self.tmp / "log"
        stub = self.tmp / "systemctl"
        stub.write_text("#!/bin/sh\nexit 0\n")
        stub.chmod(0o755)
        self.env = dict(OCW_DEPLOY_SSH=str(fake / "ssh"), OCW_DEPLOY_RSYNC=str(fake / "rsync"), FAKE_LOG=str(self.log),
                        XDG_CACHE_HOME=str(self.tmp / "cache"), OCW_SITE_SYSTEMCTL=str(stub),
                        OCW_SITE_JOIN_URL="skip", OCW_SITE_WAIT_S="0", OCW_HOME_FETCH="off")
        self.old = {k: os.environ.get(k) for k in self.env}
        os.environ.update(self.env)
        os.environ.pop("FAKE_CORRUPT", None)
        self.addCleanup(self.restore)

    def restore(self):
        for k, v in self.old.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v
        os.environ.pop("FAKE_CORRUPT", None)

    def quiet(self, f, *a):
        with redirect_stdout(io.StringIO()) as o, redirect_stderr(io.StringIO()) as e:
            rc = f(*a)
        self.out = o.getvalue() + e.getvalue()
        return rc

    def assert_port(self):
        lines = self.log.read_text().splitlines()
        self.assertTrue(lines)
        for l in lines:
            if l.startswith("ssh "):
                self.assertIn(" -p 2222 ", l, l)
            else:
                self.assertIn(" -e ", l)
                self.assertIn("-p 2222", l.split(" -e ", 1)[1], l)
        self.assertNotIn(" -p 22 ", self.log.read_text())

    def make_set(self, d: Path, items: dict) -> dict:
        d.mkdir(parents=True, exist_ok=True)
        sums = {}
        for n, b in items.items():
            (d / n).parent.mkdir(parents=True, exist_ok=True)
            (d / n).write_bytes(b)
            sums[n] = sha(b)
        (d / "SHA256SUMS").write_text(ocw_site.format_sums(sums))
        return sums

    def test_push_set_checks_both_sides_and_resends_bad_files(self):
        src = self.tmp / "rel"
        sums = self.make_set(src, {"a.zip": b"A" * 1000, "b.zip": b"B" * 1000})
        files = {n: str(src / n) for n in sums}
        os.environ["FAKE_CORRUPT"] = str(self.root / "out/b.zip")
        self.assertFalse(self.quiet(ds.push_set, self.d, dict(files), sums, "out", "t"))
        self.assertTrue((self.root / "out/a.zip").exists())
        self.assertFalse((self.root / "out/b.zip").exists())  # deleted there: sent again next time
        self.assertFalse((self.root / "out/SHA256SUMS").exists())
        os.environ.pop("FAKE_CORRUPT")
        self.assertTrue(self.quiet(ds.push_set, self.d, dict(files), sums, "out", "t"))
        self.assertEqual(ocw_site.parse_sums((self.root / "out/SHA256SUMS").read_text()), sums)
        self.assert_port()
        self.assertIn("--partial-dir=.rsync-partial", self.log.read_text())

    def test_a_file_bad_here_is_never_sent(self):
        src = self.tmp / "rel2"
        sums = self.make_set(src, {"a.zip": b"A", "b.zip": b"B"})
        (src / "b.zip").write_bytes(b"changed")
        self.assertFalse(self.quiet(ds.push_set, self.d, {n: str(src / n) for n in sums}, sums, "out2", "t"))
        self.assertTrue((self.root / "out2/a.zip").exists())
        self.assertFalse((self.root / "out2/b.zip").exists())

    def test_publish_release_and_worlds(self):
        rel = self.tmp / "ocw-release-0.2.7"
        self.make_set(rel, {"OpenCyclingWorld-0.2.7-f99daa2a-web.zip": b"web", "ocw-world-andorra-0.2.7.zip": b"w",
                            "andorra-osm-source.zip": b"o"})
        a = argparse.Namespace(dir=str(rel), version=None, no_latest=False, set=None)
        self.assertEqual(self.quiet(ds.cmd_publish_release, self.d, a), 0, self.out)
        top = self.root / "www/files/releases"
        self.assertTrue((top / "v0.2.7/OpenCyclingWorld-0.2.7-f99daa2a-web.zip").is_file())
        self.assertEqual(json.loads((top / "latest.json").read_text())["version"], "v0.2.7")
        self.assertEqual(self.quiet(ds.cmd_publish_worlds, self.d, a), 0, self.out)
        w = self.root / "www/files/worlds/0.2.7"
        self.assertEqual(sorted(p.name for p in w.iterdir() if not p.name.startswith(".")),
                         ["SHA256SUMS", "andorra-osm-source.zip", "ocw-world-andorra-0.2.7.zip"])
        self.assertTrue((self.root / "state/syncs/worlds.json").is_file())
        self.assert_port()

    def test_publish_world_packages(self):
        """publish-worlds --packages (spec 4.7.1 W1): a publish tree's
        packages to www/files/worlds/pkg/, checked there, then its signed
        catalogue; an unsigned catalogue or a missing file is refused."""
        tree = self.tmp / "publish"
        files = {"pkg/test/valley/4/manifest.json": b"{}", "pkg/test/valley/4/valley.ocwpkg": b"PKG"}
        for n, b in files.items():
            (tree / n).parent.mkdir(parents=True, exist_ok=True)
            (tree / n).write_bytes(b)
        cat = {"signed": {"format": 1, "generated_unix_s": 1, "worlds": [
            {"id": "test/valley", "name": "Fictional Valley", "version": 4,
             "package": {"path": "pkg/test/valley/4/valley.ocwpkg", "size": 3, "sha256": sha(b"PKG")},
             "manifest": {"path": "pkg/test/valley/4/manifest.json", "size": 2, "sha256": sha(b"{}")}}]}}
        (tree / "catalogue.json").write_text(json.dumps(cat))
        a = argparse.Namespace(dir=str(tree), version=None, no_latest=False, set=None, packages=True)
        self.assertEqual(self.quiet(ds.cmd_publish_worlds, self.d, a), 2, "unsigned: refused")
        cat["key"], cat["signature"] = {"kind": "ocw-signing-key"}, "00"
        (tree / "catalogue.json").write_text(json.dumps(cat))
        (tree / "pkg/test/valley/4/valley.ocwpkg").unlink()
        self.assertEqual(self.quiet(ds.cmd_publish_worlds, self.d, a), 2, "a missing package: refused")
        (tree / "pkg/test/valley/4/valley.ocwpkg").write_bytes(b"PKG")
        self.assertEqual(self.quiet(ds.cmd_publish_worlds, self.d, a), 0, self.out)
        w = self.root / "www/files/worlds"
        self.assertEqual((w / "pkg/test/valley/4/valley.ocwpkg").read_bytes(), b"PKG")
        self.assertTrue((w / "catalogue.json").is_file())
        sums = ocw_site.parse_sums((w / "SHA256SUMS").read_text())
        self.assertIn("catalogue.json", sums)
        self.assertIn("pkg/test/valley/4/manifest.json", sums)
        self.assert_port()

    def test_art_sync(self):
        """OCW-ART's publish plan: each area to www/files/art/AREA (checked
        there, SHA256SUMS, an index), MANIFEST.tsv, the site to www/art/site."""
        art = self.tmp / "OCW-ART"
        h = art / "build-history"
        (h / "2026-11-11").mkdir(parents=True)
        (h / "diary").mkdir()
        items = {"days": {"ocw-build-history-2026-11-11.zip": (h / "ocw-build-history-2026-11-11.zip", b"zip")},
                 "videos": {"ocw-build-diary.mp4": (h / "diary/ocw-build-diary.mp4", b"mp4")},
                 "media": {"2026-11-11/090000-a.png": (h / "2026-11-11/090000-a.png", b"png")}}
        areas = {}
        for area, files in items.items():
            areas[area] = {}
            for n, (p, b) in files.items():
                p.write_bytes(b)
                areas[area][n] = {"path": str(p), "size": len(b), "sha256": sha(b), "source": "local"}
        site = self.tmp / "site"
        (site / "days").mkdir(parents=True)
        (site / "index.html").write_text("<html></html>")
        (h / "MANIFEST.tsv").write_text("file\tsize\tsha256\tsource\turl\n")
        plan = h / ".work/server/publish.json"
        plan.parent.mkdir(parents=True)
        plan.write_text(json.dumps({"areas": areas, "site": str(site), "files_base_url": "https://f/art/"}))
        a = argparse.Namespace(art=str(art), plan=None, files=False, site=False, no_site=False, dry_run=False)
        self.assertEqual(self.quiet(ds.cmd_art_sync, self.d, a), 0, self.out)
        top = self.root / "www/files/art"
        self.assertEqual((top / "videos/ocw-build-diary.mp4").read_bytes(), b"mp4")
        self.assertEqual((top / "media/2026-11-11/090000-a.png").read_bytes(), b"png")
        self.assertEqual(ocw_site.parse_sums((top / "media/SHA256SUMS").read_text()),
                         {"2026-11-11/090000-a.png": sha(b"png")})
        self.assertTrue((top / "media/2026-11-11/SHA256SUMS").is_file())
        self.assertTrue((top / "days/index.html").is_file())
        self.assertTrue((top / "MANIFEST.tsv").is_file())
        self.assertTrue((self.root / "www/art/site/index.html").is_file())
        self.assertFalse((self.root / "www/art/files").exists())
        st = json.loads((self.root / "state/syncs/art.json").read_text())
        self.assertTrue(st["ok"])
        self.assertEqual(st["files"], {"days": 1, "videos": 1, "media": 1})
        # Again: nothing to send, still verified (the cache), still ok.
        self.assertEqual(self.quiet(ds.cmd_art_sync, self.d, a), 0, self.out)
        # --site: only the site; a file changed here is not sent.
        (site / "new.html").write_text("x")
        (h / "diary/ocw-build-diary.mp4").write_bytes(b"other")
        a.site = True
        self.assertEqual(self.quiet(ds.cmd_art_sync, self.d, a), 0, self.out)
        self.assertTrue((self.root / "www/art/site/new.html").is_file())
        self.assertEqual((top / "videos/ocw-build-diary.mp4").read_bytes(), b"mp4")
        # --files with a file that no longer matches the plan: not sent, the run fails.
        a.site, a.files = False, True
        self.assertEqual(self.quiet(ds.cmd_art_sync, self.d, a), 1, self.out)
        self.assert_port()

    def test_art_prune_command(self):
        """art-prune against the local 'server': --dry-run lists and changes
        nothing; the real run deletes the withheld file, rewrites the sums,
        the indexes and MANIFEST.tsv."""
        art = self.tmp / "OCW-ART"
        h = art / "build-history"
        h.mkdir(parents=True)
        (h / "withheld.txt").write_text("# list\n2026-11-19/garbled.png\n")
        (h / "MANIFEST.tsv").write_text("file\tsize\tsha256\tsource\turl\n")
        top = self.root / "www/files/art"
        sums = self.make_set(top / "media", {"2026-11-19/garbled.png": b"g", "2026-11-19/fine.png": b"f"})
        ocw_site.art_index(top)
        a = argparse.Namespace(art=str(art), withheld=None, not_in_plan=False, plan=None, dry_run=True)
        self.assertEqual(self.quiet(ds.cmd_art_prune, self.d, a), 0, self.out)
        self.assertIn("would delete media/2026-11-19/garbled.png", self.out)
        self.assertIn("withheld: 1 listed, 1 found", self.out)
        self.assertTrue((top / "media/2026-11-19/garbled.png").is_file())
        self.assertFalse((top / "MANIFEST.tsv").exists())
        a.dry_run = False
        self.assertEqual(self.quiet(ds.cmd_art_prune, self.d, a), 0, self.out)
        self.assertFalse((top / "media/2026-11-19/garbled.png").exists())
        self.assertEqual(ocw_site.parse_sums((top / "media/SHA256SUMS").read_text()),
                         {"2026-11-19/fine.png": sums["2026-11-19/fine.png"]})
        self.assertNotIn("garbled", (top / "media/2026-11-19/index.html").read_text())
        self.assertTrue((top / "MANIFEST.tsv").is_file())
        self.assertFalse((self.root / "kit/art-prune.json").exists())
        self.assertTrue(json.loads((self.root / "state/syncs/art-prune.json").read_text())["ok"])
        self.assert_port()

    def test_web_deploy_dry_run_real_and_rollback(self):
        """Spec 11.6 *Browser app*: web-deploy --dry-run changes nothing
        there; a real deploy checks every file there and switches www/ride;
        a second one sends only what changed and keeps the first as prev."""
        site = self.tmp / "site"
        items = {"index.html": b"<p>one", "config.json": b'{"build": "abc1234 (2026-12-06)"}',
                 "ocw_web_bg.wasm": b"\0asm1", "ocw_web_webgl2_bg.wasm": b"\0asm2",
                 "xr/index.html": b"<p>xr", "xr/config.json": b"{}", "xr/ocw_web_webxr_bg.wasm": b"\0asm3",
                 "worlds/europe/w/1/w.ocwpkg": b"P" * 5000, ".nojekyll": b""}
        for n, b in items.items():
            (site / n).parent.mkdir(parents=True, exist_ok=True)
            (site / n).write_bytes(b)
        ns = argparse.Namespace(dir=str(site), id=None, dry_run=True)
        self.assertEqual(self.quiet(ds.cmd_web_deploy, self.d, ns), 0, self.out)
        self.assertIn("[plan]", self.out)
        self.assertIn("https://play.example.test/ride/", self.out)
        self.assertFalse((self.root / "www").exists(), "a dry run changes nothing there")
        self.assertFalse([l for l in self.log.read_text().splitlines() if l.startswith("ssh ")])
        ns.dry_run = False
        self.assertEqual(self.quiet(ds.cmd_web_deploy, self.d, ns), 0, self.out)
        link = os.readlink(self.root / "www/ride")
        self.assertTrue(re.fullmatch(r"ride-sites/abc1234-[0-9a-f]{10}", link), link)
        served = self.root / "www/ride"
        for n, b in items.items():
            self.assertEqual((served / n).read_bytes(), b, n)
        self.assertEqual(sorted(ocw_site.parse_sums((served / "SHA256SUMS").read_text())), sorted(items))
        self.assertTrue(json.loads((self.root / "state/syncs/web.json").read_text())["ok"])
        # The same files again: the same id, nothing to do.
        self.assertEqual(self.quiet(ds.cmd_web_deploy, self.d, ns), 0, self.out)
        self.assertIn("already the current site", self.out)
        # A new build: only the page changed; the package is linked from the seed.
        first = link
        (site / "index.html").write_bytes(b"<p>two")
        self.log.write_text("")
        self.assertEqual(self.quiet(ds.cmd_web_deploy, self.d, ns), 0, self.out)
        second = os.readlink(self.root / "www/ride")
        self.assertNotEqual(second, first)
        self.assertEqual(os.readlink(self.root / "www/ride.prev"), first)
        self.assertEqual((self.root / "www/ride/index.html").read_bytes(), b"<p>two")
        self.assertEqual((self.root / "www" / first / "index.html").read_bytes(), b"<p>one")
        self.assertEqual(os.stat(self.root / "www" / first / "worlds/europe/w/1/w.ocwpkg").st_ino,
                         os.stat(self.root / "www" / second / "worlds/europe/w/1/w.ocwpkg").st_ino)
        self.assertEqual(self.quiet(ds.cmd_web_rollback, self.d, argparse.Namespace()), 0, self.out)
        self.assertEqual(os.readlink(self.root / "www/ride"), first)
        self.assert_port()
        # Not a site: refused before anything is sent.
        (site / "ocw_web_webgl2_bg.wasm").unlink()
        self.assertEqual(self.quiet(ds.cmd_web_deploy, self.d, ns), 2, self.out)
        self.assertIn("ocw_web_webgl2_bg.wasm", self.out)

    def grid_ns(self, path, dry=False, no_latest=False):
        return argparse.Namespace(dir=str(path), dry_run=dry, no_latest=no_latest)

    def test_publish_grid_dry_run_two_versions_and_rollback(self):
        """publish-grid (spec 4.7.4 S-3e): --dry-run changes nothing there and
        lists what would be sent; a version is sent by content (objects/AA/SHA),
        made of hard links and renamed into place, latest moved last; the
        second version sends only its changed tile and its new manifest, the
        unchanged files share one object; rollback-grid moves latest back."""
        (self.root / "www/files/worlds").mkdir(parents=True)  # as bootstrap.sh makes it
        src = self.tmp / "grid"
        one = {"tiles/32N/456/5427.ocwtile": b"T1" * 500, "tiles/32N/457/5427.ocwtile": b"T2" * 500,
               "blocks/32N/448_5424.ocwblock": b"B1" * 300, "lod/L1/32N/456_5424.ocwlod": b"L1" * 100}
        v1 = make_grid(src, "2026.12.06", one)
        self.assertEqual(self.quiet(ds.cmd_publish_grid, self.d, self.grid_ns(src, dry=True)), 0, self.out)
        self.assertIn("version 2026.12.06 (zones 32N): 2 tiles, 1 graph blocks, 1 L1 / L2 tiles", self.out)
        self.assertIn("[plan] send 7 of 7 file(s)", self.out)
        self.assertIn("https://files.example.test/worlds/grid/2026.12.06/root.json", self.out)
        grid = self.root / "www/files/worlds/grid"
        self.assertFalse(grid.exists(), "a dry run changes nothing there")
        self.assertFalse([l for l in self.log.read_text().splitlines() if l.startswith("ssh ")])
        # The real run.
        self.assertEqual(self.quiet(ds.cmd_publish_grid, self.d, self.grid_ns(src)), 0, self.out)
        self.assertEqual((grid / "latest").read_text(), "2026.12.06\n")
        for rel, b in one.items():
            self.assertEqual((grid / "2026.12.06" / rel).read_bytes(), b, rel)
            self.assertEqual(os.stat(grid / "2026.12.06" / rel).st_ino,
                             os.stat(grid / "objects" / sha(b)[:2] / sha(b)).st_ino)
        self.assertEqual((grid / "2026.12.06/root.json").read_bytes(), (v1 / "root.json").read_bytes())
        self.assertTrue(os.path.islink(grid / "2026.12.06/manifests"))
        for m in (v1 / "manifests").iterdir():
            self.assertEqual((grid / "2026.12.06/manifests" / m.name).read_bytes(), m.read_bytes())
        self.assertFalse((grid / ".incoming/2026.12.06").exists())
        vs = json.loads((grid / "versions.json").read_text())
        self.assertEqual(vs["latest"], "2026.12.06")
        self.assertEqual(vs["versions"][0]["root_sha256"], sha((v1 / "root.json").read_bytes()))
        self.assertTrue(json.loads((self.root / "state/syncs/grid.json").read_text())["ok"])
        # Again: nothing sent, still fine (the version is there with the same root).
        self.log.write_text("")
        self.assertEqual(self.quiet(ds.cmd_publish_grid, self.d, self.grid_ns(src)), 0, self.out)
        self.assertIn("already there", self.out)
        # A second version: one tile changed.
        two = dict(one, **{"tiles/32N/457/5427.ocwtile": b"T2'" * 500})
        make_grid(src, "2026.12.07", two, created=2)
        self.assertEqual(self.quiet(ds.cmd_publish_grid, self.d, self.grid_ns(src, dry=True)), 0, self.out)
        self.assertIn("[plan] send 2 of 7 file(s)", self.out)  # the changed tile and its tiles manifest
        self.log.write_text("")
        self.assertEqual(self.quiet(ds.cmd_publish_grid, self.d, self.grid_ns(src)), 0, self.out)
        self.assertEqual((grid / "latest").read_text(), "2026.12.07\n")
        same = "tiles/32N/456/5427.ocwtile"
        self.assertEqual(os.stat(grid / "2026.12.06" / same).st_ino, os.stat(grid / "2026.12.07" / same).st_ino)
        objects = [p for p in (grid / "objects").rglob("*") if p.is_file() and not p.name.startswith(".")]
        self.assertEqual(len(objects), 5)  # 4 files of the first version + the changed tile
        self.assertEqual([v["path"] for v in json.loads((grid / "versions.json").read_text())["versions"]],
                         ["2026.12.07/root.json", "2026.12.06/root.json"])
        # Back to the version before, and forth again by name.
        self.assertEqual(self.quiet(ds.cmd_rollback_grid, self.d, argparse.Namespace(to=None)), 0, self.out)
        self.assertEqual((grid / "latest").read_text(), "2026.12.06\n")
        self.assertEqual(self.quiet(ds.cmd_rollback_grid, self.d, argparse.Namespace(to="2026.12.07")), 0)
        self.assertEqual((grid / "latest").read_text(), "2026.12.07\n")
        self.assertNotEqual(self.quiet(ds.cmd_rollback_grid, self.d, argparse.Namespace(to="nope")), 0)
        self.assertEqual((grid / "latest").read_text(), "2026.12.07\n")
        # --no-latest: a version published, latest left.
        make_grid(src, "2026.12.08", dict(two, **{"lod/L1/32N/456_5424.ocwlod": b"L1'" * 100}), created=3)
        self.assertEqual(self.quiet(ds.cmd_publish_grid, self.d, self.grid_ns(src / "2026.12.08", no_latest=True)),
                         0, self.out)
        self.assertTrue((grid / "2026.12.08/root.json").is_file())
        self.assertEqual((grid / "latest").read_text(), "2026.12.07\n")
        self.assert_port()

    def test_the_catalogue_names_only_published_grid_versions(self):
        """publish-worlds --packages with a catalogue listing grid versions
        (spec 4.7.4 S-3e): refused until publish-grid put that root there."""
        (self.root / "www/files/worlds").mkdir(parents=True)
        tree = self.tmp / "publish"
        v = make_grid(tree / "grid", "2026.12.06", {"tiles/32N/456/5427.ocwtile": b"T" * 100})
        root = (v / "root.json").read_bytes()
        cat = {"signed": {"format": 1, "generated_unix_s": 1, "worlds": [], "grid": {
            "latest": "grid/latest", "versions": [{"version": "2026.12.06", "root": {
                "path": "grid/2026.12.06/root.json", "size": len(root), "sha256": sha(root)}}]}},
               "key": {"kind": "ocw-signing-key"}, "signature": "00"}
        (tree / "catalogue.json").write_text(json.dumps(cat))
        a = argparse.Namespace(dir=str(tree), version=None, no_latest=False, set=None, packages=True)
        self.assertEqual(self.quiet(ds.cmd_publish_worlds, self.d, a), 2, self.out)
        self.assertIn("publish-grid pub", self.out)
        self.assertEqual(self.quiet(ds.cmd_publish_grid, self.d, self.grid_ns(tree / "grid")), 0, self.out)
        self.assertEqual(self.quiet(ds.cmd_publish_worlds, self.d, a), 0, self.out)
        self.assertEqual((self.root / "www/files/worlds/catalogue.json").read_text(), json.dumps(cat))
        self.assert_port()

    def test_publish_grid_refuses_and_heals(self):
        """Unsigned, a file that does not match its manifest here, a damaged
        file there (deleted, sent again by the next run), the same version
        with another root (a version never changes)."""
        (self.root / "www/files/worlds").mkdir(parents=True)
        src = self.tmp / "grid"
        files = {"tiles/32N/456/5427.ocwtile": b"T" * 400, "blocks/32N/448_5424.ocwblock": b"B" * 200}
        make_grid(src, "v1", files, signed=False)
        self.assertEqual(self.quiet(ds.cmd_publish_grid, self.d, self.grid_ns(src)), 2)
        self.assertIn("not signed", self.out)
        v = make_grid(src, "v1", files)
        (v / "tiles/32N/456/5427.ocwtile").write_bytes(b"X" * 400)
        self.assertEqual(self.quiet(ds.cmd_publish_grid, self.d, self.grid_ns(src)), 2)
        self.assertIn("do not match their manifest", self.out)
        self.assertFalse((self.root / "www/files/worlds/grid").exists())
        (v / "tiles/32N/456/5427.ocwtile").write_bytes(b"T" * 400)
        grid = self.root / "www/files/worlds/grid"
        obj = grid / "objects" / sha(b"T" * 400)[:2] / sha(b"T" * 400)
        os.environ["FAKE_CORRUPT"] = str(obj)
        self.assertEqual(self.quiet(ds.cmd_publish_grid, self.d, self.grid_ns(src)), 1, self.out)
        os.environ.pop("FAKE_CORRUPT")
        self.assertFalse(obj.exists(), "a damaged object is deleted there")
        self.assertFalse((grid / "v1").exists())
        self.assertFalse((grid / "latest").exists())
        self.assertEqual(self.quiet(ds.cmd_publish_grid, self.d, self.grid_ns(src)), 0, self.out)
        self.assertEqual((grid / "latest").read_text(), "v1\n")
        make_grid(src, "v1", dict(files, **{"tiles/32N/456/5427.ocwtile": b"U" * 400}))
        self.assertEqual(self.quiet(ds.cmd_publish_grid, self.d, self.grid_ns(src)), 1, self.out)
        self.assertIn("a version never changes", self.out)
        self.assertEqual((grid / "v1/tiles/32N/456/5427.ocwtile").read_bytes(), b"T" * 400)

    def test_deploy_and_rollback(self):
        (self.root / "server/bin").mkdir(parents=True)
        b1 = self.tmp / "b1"
        self.make_set(b1, {"ocw-server": b"one", "livekit-server": b"lk"})
        (b1 / "BUNDLE").write_text("0.2.7-aaaa-1\n")
        b2 = self.tmp / "b2"
        self.make_set(b2, {"ocw-server": b"two", "livekit-server": b"lk"})
        (b2 / "BUNDLE").write_text("0.2.7-bbbb-2\n")
        self.assertEqual(self.quiet(ds.cmd_deploy, self.d, argparse.Namespace(dir=str(b1))), 0, self.out)
        self.assertEqual(self.quiet(ds.cmd_deploy, self.d, argparse.Namespace(dir=str(b2))), 0, self.out)
        self.assertEqual(os.readlink(self.root / "server/current"), "bin/0.2.7-bbbb-2")
        self.assertEqual(os.readlink(self.root / "server/prev"), "bin/0.2.7-aaaa-1")
        self.assertEqual(self.quiet(ds.cmd_rollback, self.d, argparse.Namespace()), 0, self.out)
        self.assertEqual(os.readlink(self.root / "server/current"), "bin/0.2.7-aaaa-1")
        self.assert_port()

    def test_deploy_world(self):
        (self.root / "worlds/live").mkdir(parents=True)
        (self.root / "config").mkdir()
        data = self.tmp / "data"
        data.mkdir()
        (data / "x.ocwpkg").write_bytes(b"pkg")
        (data / "x.ocwpkg.manifest.json").write_text('{"routes": ["x-loop.route"]}')
        (data / "x-loop.route").write_bytes(b"r")
        (data / "other.route").write_bytes(b"o")
        a = argparse.Namespace(pkg=[str(data / "x.ocwpkg")], use="x.ocwpkg")
        self.assertEqual(self.quiet(ds.cmd_deploy_world, self.d, a), 0, self.out)
        live = self.root / "worlds/live"
        self.assertEqual(sorted(p.name for p in live.iterdir()), ["x-loop.route", "x.ocwpkg", "x.ocwpkg.manifest.json"])
        self.assertIn("OCW_WORLD=x.ocwpkg", (self.root / "config/server.env").read_text())
        self.assert_port()

    def test_bootstrap_finds_the_port_and_masks_its_output(self):
        os.environ["FAKE_DENY_PORT"] = "22"  # sshd already moved to 2222
        try:
            self.assertEqual(ds._connect_bootstrap(self.d), 2222)
            os.environ["FAKE_DENY_PORT"] = "2222"
            self.assertEqual(ds._connect_bootstrap(self.d), 22)
        finally:
            os.environ.pop("FAKE_DENY_PORT")
        out = io.StringIO()
        with redirect_stdout(out):
            rc = ds.streamed(self.d, "echo user ocwdeploy on pub.test for play.example.test", "root", 2222, False)
        self.assertEqual(rc, 0)
        self.assertNotIn("pub.test", out.getvalue())
        self.assertNotIn("ocwdeploy", out.getvalue())
        self.assertIn("<masked>", out.getvalue())
        self.assertIn("root@pub.test", self.log.read_text())  # the bootstrap user for the first contact

    def test_nothing_is_tried_when_not_set_up(self):
        c = self.tmp / "config2"
        (c / "ssh").mkdir(parents=True)
        (c / "machines.toml").write_text(ENTRY.replace("@ROOT@", str(self.root))
                                         .replace('roles = ["deploy"]', 'roles = ["deploy"]\nenabled = false'))
        d = ds.load("pub", c)
        for f, a in ((ds.cmd_status, argparse.Namespace()), (ds.cmd_rollback, argparse.Namespace()),
                     (ds.cmd_bootstrap, argparse.Namespace(dry_run=True, yes=False))):
            with self.assertRaises(ds.ConfigError):
                f(d, a)
        self.assertFalse(self.log.exists())


class ShellTests(Tmp):
    @unittest.skipUnless(shutil.which("sh"), "no sh")
    def test_scripts_parse(self):
        for p in (HERE / "bootstrap.sh", HERE / "kit/ocw-start", HERE / "kit/ocw-backup", HERE / "kit/ocw-secret"):
            r = subprocess.run(["sh", "-n", str(p)], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, "%s: %s" % (p.name, r.stderr))
        for p in (HERE / "kit/ocw-health", HERE / "kit/ocw_site.py"):
            compile(p.read_text(), str(p), "exec")

    def test_start_script_drops_the_environment(self):
        """ocw-start: the server gets its arguments, only the kept secrets
        pass, a secret's value is in no argument."""
        root = self.tmp / "srv"
        (root / "server/current").mkdir(parents=True)
        (root / "worlds/live").mkdir(parents=True)
        (root / "worlds/live/liechtenstein.ocwpkg").write_bytes(b"w")
        fake = root / "server/current/ocw-server"
        fake.write_text("#!/bin/sh\nenv > %s/env\nprintf '%%s\\n' \"$@\" > %s/args\n" % (self.tmp, self.tmp))
        fake.chmod(0o755)
        env = {"PATH": os.environ["PATH"], "OCW_DATA_ROOT": str(root), "OCW_GAME_DOMAIN": "play.example.test",
               "OCW_PUBLIC_HOST": "203.0.113.7", "OCW_ADSB_LOL_KEY": "sekret-value", "OTHER_SECRET": "x"}
        r = subprocess.run(["sh", str(HERE / "kit/ocw-start")], env=env, capture_output=True, text=True, timeout=20)
        self.assertEqual(r.returncode, 0, r.stderr)
        args = (self.tmp / "args").read_text().split("\n")
        for want in ("--listen", "0.0.0.0:47800", "--webtransport", "0.0.0.0:47801", "--join-http", "127.0.0.1:8080",
                     "--voice-public-url", "wss://play.example.test", "--voice-public-host", "203.0.113.7",
                     "--bots", "10", "--echo-bot", str(root / "worlds/live/liechtenstein.ocwpkg")):
            self.assertIn(want, args)
        envs = (self.tmp / "env").read_text()
        self.assertIn("OCW_ADSB_LOL_KEY=sekret-value", envs)
        self.assertNotIn("OTHER_SECRET", envs)
        self.assertNotIn("OCW_GAME_DOMAIN", envs)
        self.assertNotIn("sekret-value", "\n".join(args) + r.stderr)
        self.assertNotIn("--route", args)
        # HTTPS forwarded from another port outside, a route with spaces.
        env.update(OCW_PUBLIC_HTTPS_PORT="44433", OCW_ROUTE="Puerto de la Cruz - Teide")
        r = subprocess.run(["sh", str(HERE / "kit/ocw-start")], env=env, capture_output=True, text=True, timeout=20)
        self.assertEqual(r.returncode, 0, r.stderr)
        args = (self.tmp / "args").read_text().split("\n")
        self.assertIn("wss://play.example.test:44433", args)
        i = args.index("--route")
        self.assertEqual(args[i + 1], "Puerto de la Cruz - Teide")
        # voice = "livekit": the separate LiveKit by the public wss:// URL
        # (the grants name it for every rider), the keys by the environment.
        env.update(OCW_VOICE="livekit", OCW_LIVEKIT_API_KEY="OCWkey", OCW_LIVEKIT_API_SECRET="lk-secret-value")
        r = subprocess.run(["sh", str(HERE / "kit/ocw-start")], env=env, capture_output=True, text=True, timeout=20)
        self.assertEqual(r.returncode, 0, r.stderr)
        args = (self.tmp / "args").read_text().split("\n")
        i = args.index("--livekit-url")
        self.assertEqual(args[i + 1], "wss://play.example.test:44433")
        envs = (self.tmp / "env").read_text()
        self.assertIn("OCW_LIVEKIT_API_SECRET=lk-secret-value", envs)
        self.assertNotIn("lk-secret-value", "\n".join(args) + r.stderr)

    def test_livekit_start_keeps_the_keys_off_the_command_line(self):
        """ocw-livekit: LIVEKIT_KEYS by the environment, every other
        variable dropped, no key in an argument."""
        root = self.tmp / "srv"
        (root / "server/current").mkdir(parents=True)
        fake = root / "server/current/livekit-server"
        fake.write_text("#!/bin/sh\nenv > %s/lkenv\nprintf '%%s\\n' \"$@\" > %s/lkargs\n" % (self.tmp, self.tmp))
        fake.chmod(0o755)
        env = {"PATH": os.environ["PATH"], "OCW_DATA_ROOT": str(root), "OCW_LIVEKIT_API_KEY": "OCWabc",
               "OCW_LIVEKIT_API_SECRET": "s3cret-of-the-test", "OTHER": "x"}
        r = subprocess.run(["sh", str(HERE / "kit/ocw-livekit")], env=env, capture_output=True, text=True, timeout=20)
        self.assertEqual(r.returncode, 0, r.stderr)
        envs = (self.tmp / "lkenv").read_text()
        self.assertIn("LIVEKIT_KEYS=OCWabc: s3cret-of-the-test", envs)
        for gone in ("OCW_LIVEKIT_API_SECRET", "OCW_DATA_ROOT", "OTHER="):
            self.assertNotIn(gone, envs)
        args = (self.tmp / "lkargs").read_text()
        self.assertEqual(args.split(), ["--config", "/etc/ocw/livekit.yaml"])
        self.assertNotIn("s3cret", args + r.stderr + r.stdout)


import netcup_dns  # noqa: E402

FAKE_DKIM = "v=DKIM1; h=sha256; k=rsa; s=email; p=" + "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA" + "x" * 320 + "IDAQAB"


class MailTests(Tmp):
    """Outgoing mail (spec 9.2 Q2): the entry's mail fields, the rendered
    mail kit, the DNS records and netcup's planning (never a deletion)."""

    deploy = RenderTests.deploy

    def test_mail_is_off_by_default_and_refused_until_send(self):
        d = self.deploy()
        self.assertEqual((d.mail, d.dkim_selector, d.sender_domain(), d.zone()),
                         ("off", "ocw2026", "play.example.test", "example.test"))
        with self.assertRaises(ds.ConfigError):
            ds.render_mail(d, self.tmp / "mk")
        self.assertNotIn("ocw-mail", (lambda o: (ds.render(d, o, [22]), (o / "files/etc/sudoers.d/ocw-deploy")
                                                 .read_text())[1])(self.tmp / "k"))

    def test_bad_mail_fields_are_named(self):
        fields = {f for f, _ in self.deploy(mail="yes", dkim_selector="Bad_Sel", mail_domain="x_y").problems()}
        self.assertTrue({"mail", "dkim_selector", "mail_domain"} <= fields, fields)
        d = self.deploy(mail="send", dns_zone="other.test")
        self.assertIn("dns_zone", {f for f, _ in d.problems()})

    def test_render_mail_kit(self):
        d = self.deploy(mail="send", mail_domain="mail.example.test")
        out = self.tmp / "mk"
        lines = ds.render_mail(d, out)
        paths = {l.split()[0]: l.split()[1:] for l in lines}
        self.assertEqual(paths["/usr/local/lib/ocw/ocw-mail"], ["0755", "root", "root"])
        for p in ("/etc/ocw/mail.env", "/etc/opendkim.conf", "/etc/mailname"):
            self.assertEqual(paths[p], ["0644", "root", "root"])
        self.assertTrue((out / "mail-setup.sh").is_file())
        env = (out / "mail.env").read_text()
        self.assertIn('OCW_MAIL_DOMAIN="mail.example.test"', env)
        self.assertIn('OCW_MAIL_FROM="noreply@mail.example.test"', env)
        self.assertIn('OCW_DKIM_SELECTOR="ocw2026"', env)
        pc = dict(l.split(" = ", 1) for l in (out / "postconf.list").read_text().splitlines())
        # Send only, loopback only, no relay, IPv4 (SPF names the A record),
        # opportunistic TLS, every mail through the milter.
        self.assertEqual(pc["inet_interfaces"], "loopback-only")
        self.assertEqual(pc["inet_protocols"], "ipv4")
        self.assertEqual(pc["myhostname"], "mail.example.test")
        self.assertEqual(pc["relayhost"], "")
        self.assertEqual(pc["mynetworks"], "127.0.0.0/8")
        self.assertEqual(pc["default_transport"], "smtp")
        self.assertEqual(pc["smtp_tls_security_level"], "may")
        self.assertEqual(pc["smtpd_milters"], "inet:127.0.0.1:8891")
        self.assertEqual(pc["non_smtpd_milters"], "$smtpd_milters")
        self.assertEqual(pc["milter_default_action"], "tempfail")
        conf = (out / "files/etc/opendkim.conf").read_text()
        self.assertIn("Socket                  inet:8891@127.0.0.1", conf)
        self.assertIn("KeyFile                 /etc/opendkim/keys/mail.example.test/ocw2026.private", conf)
        self.assertIn("Mode                    s", conf)
        self.assertEqual((out / "files/etc/mailname").read_text(), "mail.example.test\n")
        # The kit's sudoers lets the deploy user run the mail checks.
        ds.render(d, self.tmp / "k", [22])
        self.assertIn("/usr/local/lib/ocw/ocw-mail", (self.tmp / "k/files/etc/sudoers.d/ocw-deploy").read_text())

    def test_mail_records(self):
        recs = netcup_dns.mail_records("play.example.test", "example.test", "ocw2026", FAKE_DKIM)
        self.assertEqual([(r["host"], r["value"]) for r in recs], [
            ("play", "v=spf1 a:play.example.test -all"),
            ("ocw2026._domainkey.play", FAKE_DKIM),
            ("_dmarc.play", "v=DMARC1; p=quarantine; adkim=s; aspf=s; pct=100")])
        self.assertNotIn("rua", recs[2]["value"])
        apex = netcup_dns.mail_records("example.test", "example.test", "s1", FAKE_DKIM)
        self.assertEqual([r["host"] for r in apex], ["@", "s1._domainkey", "_dmarc"])
        with self.assertRaises(ValueError):
            netcup_dns.mail_records("play.example.test", "example.test", "s1", "v=DKIM1; p=short")
        with self.assertRaises(ValueError):
            netcup_dns.rel_host("play.other.test", "example.test")

    def test_norm_txt(self):
        self.assertEqual(netcup_dns.norm_txt('"v=DKIM1; k=rsa; " "p=AB"'), "v=DKIM1; k=rsa; p=AB")
        self.assertEqual(netcup_dns.norm_txt('"v=spf1 -all"'), "v=spf1 -all")
        self.assertEqual(netcup_dns.norm_txt("v=spf1 -all"), "v=spf1 -all")

    ZONE = [
        {"id": "1", "hostname": "play", "type": "A", "priority": "0", "destination": "198.51.100.7"},
        {"id": "2", "hostname": "_dmarc", "type": "TXT", "priority": "0", "destination": "v=DMARC1; p=reject"},
        {"id": "3", "hostname": "_acme-challenge.play", "type": "TXT", "priority": "0", "destination": "tok"},
        {"id": "4", "hostname": "play", "type": "TXT", "priority": "0", "destination": "v=spf1 mx -all"},
        {"id": "5", "hostname": "play", "type": "TXT", "priority": "0", "destination": "google-site-verification=x"},
    ]

    def test_plan_adds_and_updates_only_the_three_and_never_deletes(self):
        wanted = netcup_dns.mail_records("play.example.test", "example.test", "ocw2026", FAKE_DKIM)
        changes = netcup_dns.plan_changes(self.ZONE, wanted)
        self.assertEqual([(a, w["host"]) for a, w, _ in changes],
                         [("update", "play"), ("add", "ocw2026._domainkey.play"), ("add", "_dmarc.play")])
        recs = netcup_dns.update_set(changes)
        self.assertEqual(len(recs), 3)
        self.assertEqual(recs[0]["id"], "4")  # the old SPF record, updated in place
        self.assertEqual(recs[0]["destination"], "v=spf1 a:play.example.test -all")
        self.assertTrue(all(r["type"] == "TXT" and r["deleterecord"] is False for r in recs))
        self.assertFalse({"1", "2", "3", "5"} & {r.get("id") for r in recs})  # the A, apex DMARC, ACME, other TXT
        # Done once, nothing more to do.
        done = self.ZONE[:3] + [dict(self.ZONE[3], destination="v=spf1 a:play.example.test -all"), self.ZONE[4],
                                {"id": "6", "hostname": "ocw2026._domainkey.play", "type": "TXT",
                                 "destination": '"%s" "%s"' % (FAKE_DKIM[:200], FAKE_DKIM[200:])},
                                {"id": "7", "hostname": "_dmarc.play", "type": "TXT", "destination": wanted[2]["value"]}]
        self.assertEqual(netcup_dns.update_set(netcup_dns.plan_changes(done, wanted)), [])
        # Two SPF records at the host: refused, nothing guessed.
        two = self.ZONE + [dict(self.ZONE[3], id="8", destination="v=spf1 a -all")]
        with self.assertRaises(netcup_dns.NetcupError):
            netcup_dns.plan_changes(two, wanted)

    def fake_api(self, records, fail=None):
        calls = []

        def post(url, body):
            calls.append(body)
            a = body["action"]
            if a == fail:
                return {"status": "error", "statuscode": 4013, "shortmessage": "Validation Error."}
            data = {"login": {"apisessionid": "sess"}, "infoDnsZone": {"name": "example.test", "ttl": "86400"},
                    "infoDnsRecords": {"dnsrecords": records},
                    "updateDnsRecords": {"dnsrecords": records}}.get(a, {})
            return {"status": "success", "statuscode": 2000, "responsedata": data}
        return post, calls

    def test_client_session_and_errors_without_keys(self):
        post, calls = self.fake_api(self.ZONE)
        with netcup_dns.Client("12345", "KEYKEY", "PWPW", post=post) as c:
            self.assertEqual(len(c.records("example.test")), 5)
        self.assertEqual([b["action"] for b in calls], ["login", "infoDnsRecords", "logout"])
        self.assertEqual(calls[0]["param"]["apipassword"], "PWPW")
        self.assertNotIn("apipassword", calls[1]["param"])
        self.assertEqual(calls[1]["param"]["apisessionid"], "sess")
        post, _ = self.fake_api(self.ZONE, fail="infoDnsRecords")
        with self.assertRaises(netcup_dns.NetcupError) as e:
            with netcup_dns.Client("12345", "KEYKEY", "PWPW", post=post) as c:
                c.records("example.test")
        self.assertNotIn("KEYKEY", str(e.exception))
        self.assertNotIn("PWPW", str(e.exception))
        with self.assertRaises(netcup_dns.NetcupError):
            netcup_dns.Client("12345", "KEYKEY", "")

    def test_backup_is_private(self):
        p = netcup_dns.backup("example.test", {"ttl": "1"}, self.ZONE, self.tmp / "bk")
        self.assertEqual(stat.S_IMODE(p.stat().st_mode), 0o600)
        self.assertEqual(stat.S_IMODE((self.tmp / "bk").stat().st_mode), 0o700)
        self.assertEqual(json.loads(p.read_text())["records"], self.ZONE)

    def test_verify_with_dig(self):
        wanted = netcup_dns.mail_records("play.example.test", "example.test", "ocw2026", FAKE_DKIM)
        answers = {"play.example.test": '"v=spf1 a:play.example.test -all"\n"google-site-verification=x"',
                   "ocw2026._domainkey.play.example.test": '"%s" "%s"' % (FAKE_DKIM[:255], FAKE_DKIM[255:]),
                   "_dmarc.play.example.test": ""}

        def run(argv, **kw):
            if argv[-3] == "NS":
                out = "ns1.example.net.\nns2.example.net.\n"
            else:
                out = answers[argv[-2]] if argv[-1] != "@9.9.9.9" else ""
            return subprocess.CompletedProcess(argv, 0, out, "")
        res = netcup_dns.verify("example.test", wanted, run)
        self.assertEqual(res["ns1.example.net"], {"play": True, "ocw2026._domainkey.play": True, "_dmarc.play": False})
        self.assertEqual(res["9.9.9.9"]["play"], False)

    def test_mail_dns_dry_run_changes_nothing_and_prints_no_address(self):
        d = self.deploy(mail="send")
        post, calls = self.fake_api(self.ZONE)
        orig = (ds.dkim_record, ds.netcup_client, ds.usable)
        ds.dkim_record = lambda d: FAKE_DKIM
        ds.netcup_client = lambda d: netcup_dns.Client("1", "K", "P", post=post)
        ds.usable = lambda d: None
        self.addCleanup(lambda: (setattr(ds, "dkim_record", orig[0]), setattr(ds, "netcup_client", orig[1]),
                                 setattr(ds, "usable", orig[2])))
        os.environ["OCW_NETCUP_BACKUP_DIR"] = str(self.tmp / "bk")
        self.addCleanup(os.environ.pop, "OCW_NETCUP_BACKUP_DIR", None)
        out = io.StringIO()
        a = argparse.Namespace(dry_run=True, verify_only=False, wait=0)
        with redirect_stdout(out):
            self.assertEqual(ds.cmd_mail_dns(d, a), 0)
        self.assertNotIn("updateDnsRecords", [b["action"] for b in calls])
        self.assertNotIn("198.51.100.7", out.getvalue())
        self.assertIn("update play", re.sub(r" +", " ", out.getvalue()))
        self.assertIn("without rua=", out.getvalue())
        self.assertEqual(len(list((self.tmp / "bk").iterdir())), 1)
        # The real run sends exactly the three TXT records, then checks.
        ds_verify = ds._mail_dns_verify
        ds._mail_dns_verify = lambda zone, wanted, wait: 0
        self.addCleanup(setattr, ds, "_mail_dns_verify", ds_verify)
        calls.clear()
        with redirect_stdout(io.StringIO()):
            self.assertEqual(ds.cmd_mail_dns(d, argparse.Namespace(dry_run=False, verify_only=False, wait=0)), 0)
        upd = [b for b in calls if b["action"] == "updateDnsRecords"]
        self.assertEqual(len(upd), 1)
        sent = upd[0]["param"]["dnsrecordset"]["dnsrecords"]
        self.assertEqual(sorted(r["hostname"] for r in sent), ["_dmarc.play", "ocw2026._domainkey.play", "play"])

    @unittest.skipUnless(shutil.which("sh"), "no sh")
    def test_mail_scripts_parse_and_plan_without_root(self):
        for p in (HERE / "mail-setup.sh", HERE / "kit/ocw-mail"):
            r = subprocess.run(["sh", "-n", str(p)], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, "%s: %s" % (p.name, r.stderr))
        kit = self.tmp / "mk"
        ds.render_mail(self.deploy(mail="send"), kit)
        fake = self.tmp / "bin"
        fake.mkdir()
        (fake / "dpkg-query").write_text("#!/bin/sh\nexit 1\n")
        (fake / "dpkg-query").chmod(0o755)
        r = subprocess.run(["sh", str(kit / "mail-setup.sh"), "plan", str(kit)], capture_output=True, text=True,
                           env=dict(os.environ, PATH="%s:%s" % (fake, os.environ.get("PATH", ""))))
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("[do]   install packages: postfix opendkim opendkim-tools", r.stdout)
        self.assertIn("make the DKIM key ocw2026 for play.example.test", r.stdout)
        self.assertNotIn("[done]", r.stdout)


RELAY = dict(mail="relay", relay_host="smtp.example.test", relay_user="noreply@example.test",
             mail_from="noreply@example.test")
FAKE_RELAY_PASSWORD = "Fake-Relay-Secret-42"


class RelayMailTests(Tmp):
    """Outgoing mail through an authenticated relay (mail = "relay", spec
    9.2 H4): the fields, the placeholders refused, the rendered Postfix
    settings, the login line that never reaches a plan or the output."""

    deploy = RenderTests.deploy

    def secrets(self, text):
        p = self.tmp / "config" / "secrets.toml"
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)
        return p

    def test_relay_fields_defaults_and_checks(self):
        d = self.deploy(**RELAY)
        self.assertEqual(d.problems(), [])
        self.assertEqual((d.relay_port, d.relay_tls_mode(), d.relay_tls_verify), (587, "starttls", True))
        self.assertEqual(d.relayhost(), "[smtp.example.test]:587")
        self.assertEqual(ds.mail_from(d), "noreply@example.test")
        self.assertEqual(d.relay_unfilled(), [])
        self.assertEqual(self.deploy(relay_port=465, **RELAY).relay_tls_mode(), "tls")
        self.assertEqual(self.deploy(relay_port=2525, relay_tls="tls", **RELAY).relay_tls_mode(), "tls")
        # Without mail_from: noreply@ the mail domain, as with "send".
        self.assertEqual(ds.mail_from(self.deploy(mail="send")), "noreply@play.example.test")
        bad = {f for f, _ in self.deploy(**dict(RELAY, relay_tls="ssl", relay_host="Bad Host", mail_from="x",
                                                 relay_user="a b")).problems()}
        self.assertTrue({"relay_tls", "relay_host", "mail_from", "relay_user"} <= bad, bad)
        with self.assertRaises(ds.ConfigError):
            self.deploy(relay_port=0, **RELAY)

    def test_placeholders_are_named_not_problems(self):
        # The private file's hints: the rest of the kit keeps working
        # (problems() is empty), only the mail commands refuse.
        d = self.deploy(mail="relay", relay_host="CHANGE-ME.example", relay_user="CHANGE-ME@example.test",
                        mail_from="noreply@example.test")
        self.assertEqual(d.problems(), [])
        self.assertEqual(d.relay_unfilled(), ["relay_host", "relay_user"])
        self.assertEqual(self.deploy(mail="relay").relay_unfilled(), ["relay_host", "relay_user", "mail_from"])
        with self.assertRaises(ds.ConfigError) as e:
            ds.render_mail(d, self.tmp / "mk")
        self.assertIn("relay_host, relay_user", str(e.exception))
        with self.assertRaises(ds.ConfigError) as e:
            ds.relay_ready(d)
        self.assertIn("fill in relay_host, relay_user in", str(e.exception))
        self.assertIn("machines.toml", str(e.exception))
        orig = ds.usable
        ds.usable = lambda d: None
        self.addCleanup(setattr, ds, "usable", orig)
        err = io.StringIO()
        with redirect_stderr(err):
            self.assertEqual(ds.cmd_mail_test(d, argparse.Namespace(to=None, local=True)), 2)
        self.assertIn("fill in relay_host, relay_user", err.getvalue())
        self.assertNotIn("CHANGE-ME", err.getvalue())

    def test_password_from_secrets_and_placeholder_refused(self):
        d = self.deploy(**RELAY)
        with self.assertRaises(ds.ConfigError) as e:
            ds.relay_password(d.config_dir)
        self.assertIn("secrets.toml missing", str(e.exception))
        self.secrets('[netcup]\napi_key = "x"\n')
        with self.assertRaises(ds.ConfigError) as e:
            ds.relay_password(d.config_dir)
        self.assertIn("fill in [mail_relay] password in", str(e.exception))
        self.secrets('[mail_relay]\npassword = "CHANGE-ME-relay-password"\n')
        with self.assertRaises(ds.ConfigError) as e:
            ds.relay_ready(d)
        self.assertNotIn("CHANGE-ME-relay-password", str(e.exception))
        self.secrets('[mail_relay]\npassword = "%s"\n' % FAKE_RELAY_PASSWORD)
        self.assertEqual(ds.relay_ready(d), "[smtp.example.test]:587 noreply@example.test:%s\n" % FAKE_RELAY_PASSWORD)
        with self.assertRaises(ds.ConfigError):
            ds.sasl_line(d, "two\nlines")

    def test_render_relay_kit(self):
        d = self.deploy(**RELAY)
        out = self.tmp / "mk"
        lines = ds.render_mail(d, out)
        paths = {l.split()[0]: l.split()[1:] for l in lines}
        self.assertEqual(paths["/etc/postfix/ocw-sender-canonical"], ["0644", "root", "root"])
        self.assertNotIn("/etc/opendkim.conf", paths)  # no DKIM signing of our own
        self.assertEqual((out / "files/etc/postfix/ocw-sender-canonical").read_text().splitlines()[-1],
                         "/^.+$/ noreply@example.test")
        env = (out / "mail.env").read_text()
        self.assertIn('OCW_MAIL="relay"', env)
        self.assertIn('OCW_MAIL_RELAY="[smtp.example.test]:587"', env)
        self.assertIn('OCW_MAIL_FROM="noreply@example.test"', env)
        pc = dict(l.split(" = ", 1) if " = " in l else (l.rstrip(" ="), "")
                  for l in (out / "postconf.list").read_text().splitlines())
        self.assertEqual(pc["relayhost"], "[smtp.example.test]:587")
        self.assertEqual(pc["inet_interfaces"], "loopback-only")
        self.assertEqual(pc["mynetworks"], "127.0.0.0/8")
        self.assertEqual(pc["smtp_sasl_auth_enable"], "yes")
        self.assertEqual(pc["smtp_sasl_password_maps"], "hash:/etc/postfix/sasl_passwd")
        self.assertEqual(pc["smtp_sasl_security_options"], "noanonymous")
        self.assertEqual(pc["smtp_tls_security_level"], "secure")
        self.assertEqual(pc["smtp_tls_wrappermode"], "no")
        self.assertEqual(pc["sender_canonical_maps"], "regexp:/etc/postfix/ocw-sender-canonical")
        self.assertEqual(pc["sender_canonical_classes"], "envelope_sender, header_sender")
        self.assertEqual((pc["smtpd_milters"], pc["non_smtpd_milters"]), ("", ""))
        # 465: implicit TLS; relay_tls_verify = false: encrypted, unverified.
        pc465 = dict(ds.postconf(self.deploy(relay_port=465, relay_tls_verify=False, **RELAY)))
        self.assertEqual((pc465["relayhost"], pc465["smtp_tls_wrappermode"], pc465["smtp_tls_security_level"]),
                         ("[smtp.example.test]:465", "yes", "encrypt"))
        # No secret anywhere in the kit; the deploy user may run the checks.
        for f in out.rglob("*"):
            if f.is_file():
                self.assertNotIn(FAKE_RELAY_PASSWORD, f.read_text())
        self.assertFalse((out / "sasl_passwd").exists())
        ds.render(d, self.tmp / "k", [22])
        self.assertIn("/usr/local/lib/ocw/ocw-mail", (self.tmp / "k/files/etc/sudoers.d/ocw-deploy").read_text())
        # Back to "send": the relay's settings are reset.
        pcs = dict(ds.postconf(self.deploy(mail="send")))
        self.assertEqual((pcs["relayhost"], pcs["smtp_sasl_auth_enable"], pcs["sender_canonical_maps"],
                          pcs["smtp_tls_wrappermode"]), ("", "no", "", "no"))

    def fake_ssh(self):
        """A fake ssh: records each command and its stdin; runs nothing."""
        log = self.tmp / "ssh.log"
        fake = self.tmp / "fake-ssh"
        fake.write_text("#!/bin/sh\n"
                        "for a; do last=$a; done\n"
                        "printf 'CMD %%s\\n' \"$last\" >>%s\n"
                        "case \"$last\" in *'cat >'*|*'tar -xf'*) cat >>%s.stdin ;; esac\n"
                        "case \"$last\" in *'mail-setup.sh plan'*) echo '[do]   postfix relayhost = [smtp.example.test]:587' ;; esac\n"
                        "exit 0\n" % (log, log))
        fake.chmod(0o755)
        os.environ["OCW_DEPLOY_SSH"] = str(fake)
        self.addCleanup(os.environ.pop, "OCW_DEPLOY_SSH", None)
        orig = ds.usable
        ds.usable = lambda d: None
        self.addCleanup(setattr, ds, "usable", orig)
        orig_s = ds.streamed
        calls = []
        ds.streamed = lambda d, cmd, user, port, tty: calls.append(cmd) or 0
        self.addCleanup(setattr, ds, "streamed", orig_s)
        return log, calls

    def test_mail_setup_refuses_placeholders_before_reaching_the_server(self):
        log, calls = self.fake_ssh()
        d = self.deploy(**RELAY)
        self.secrets('[mail_relay]\npassword = "CHANGE-ME-relay-password"\n')
        err = io.StringIO()
        with redirect_stderr(err), redirect_stdout(io.StringIO()):
            rc = ds.cmd_mail_setup(d, argparse.Namespace(dry_run=True, yes=False))
        self.assertEqual(rc, 2)
        self.assertIn("fill in [mail_relay] password in", err.getvalue())
        self.assertFalse(log.exists())  # nothing was sent anywhere

    def test_mail_setup_dry_run_sends_no_secret_and_apply_sends_it_on_stdin(self):
        log, calls = self.fake_ssh()
        d = self.deploy(**RELAY)
        self.secrets('[mail_relay]\npassword = "%s"\n' % FAKE_RELAY_PASSWORD)
        out = io.StringIO()
        with redirect_stdout(out):
            self.assertEqual(ds.cmd_mail_setup(d, argparse.Namespace(dry_run=True, yes=False)), 0)
        self.assertNotIn(FAKE_RELAY_PASSWORD, log.read_text() + out.getvalue())
        self.assertNotIn(FAKE_RELAY_PASSWORD, Path(str(log) + ".stdin").read_bytes().decode("latin-1"))
        self.assertNotIn("smtp.example.test", out.getvalue())  # the relay host is masked
        self.assertEqual(calls, [])
        log.unlink()
        Path(str(log) + ".stdin").unlink()
        out = io.StringIO()
        with redirect_stdout(out):
            self.assertEqual(ds.cmd_mail_setup(d, argparse.Namespace(dry_run=False, yes=True)), 0)
        cmds = log.read_text()
        self.assertIn("umask 077 && cat > ~/ocw-mail-kit/sasl_passwd", cmds)
        self.assertNotIn(FAKE_RELAY_PASSWORD, cmds + out.getvalue())  # never an argument, never output
        self.assertIn(FAKE_RELAY_PASSWORD, Path(str(log) + ".stdin").read_bytes().decode("latin-1"))
        self.assertEqual(len(calls), 1)
        self.assertIn("mail-setup.sh apply", calls[0])
        self.assertIn("mail-test", out.getvalue())

    def test_mail_dns_changes_nothing_with_the_relay(self):
        orig = ds.usable
        ds.usable = lambda d: None
        self.addCleanup(setattr, ds, "usable", orig)
        out = io.StringIO()
        with redirect_stdout(out):
            self.assertEqual(ds.cmd_mail_dns(self.deploy(**RELAY), argparse.Namespace(
                dry_run=False, verify_only=False, wait=0)), 0)
        self.assertIn("no DNS change", out.getvalue())

    @unittest.skipUnless(shutil.which("sh"), "no sh")
    def test_relay_plan_without_root_and_without_the_secret(self):
        kit = self.tmp / "mk"
        ds.render_mail(self.deploy(**RELAY), kit)
        fake = self.tmp / "bin"
        fake.mkdir()
        (fake / "dpkg-query").write_text("#!/bin/sh\nexit 1\n")
        (fake / "dpkg-query").chmod(0o755)
        r = subprocess.run(["sh", str(kit / "mail-setup.sh"), "plan", str(kit)], capture_output=True, text=True,
                           env=dict(os.environ, PATH="%s:%s" % (fake, os.environ.get("PATH", ""))))
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("[do]   install packages: postfix libsasl2-modules ca-certificates", r.stdout)
        self.assertNotIn("opendkim", r.stdout.split("[plan]")[0].replace("/etc/opendkim", ""))
        self.assertIn("/etc/postfix/sasl_passwd", r.stdout)
        self.assertIn("opendkim stopped and disabled", r.stdout)
        self.assertNotIn("[done]", r.stdout)
        # apply without the login in the kit refuses (as non-root it stops earlier).
        r = subprocess.run(["sh", str(kit / "mail-setup.sh"), "apply", str(kit)], capture_output=True, text=True)
        self.assertNotEqual(r.returncode, 0)


IMAP = dict(RELAY, mail_imap="on", imap_user="ocw@example.test")
FAKE_IMAP_PASSWORD = "Fake-Imap-Secret-77"
# A made-up bounce (RFC 3464) for a made-up rider.
SAMPLE_DSN = (
    "From: Mail Delivery System <MAILER-DAEMON@relay.example.test>\r\n"
    "To: noreply@example.test\r\n"
    "Subject: Undelivered Mail Returned to Sender\r\n"
    "Date: Mon, 30 Nov 2026 12:00:00 +0000\r\n"
    "Message-ID: <dsn-1@relay.example.test>\r\n"
    "MIME-Version: 1.0\r\n"
    "Content-Type: multipart/report; report-type=delivery-status; boundary=\"B1\"\r\n"
    "\r\n"
    "--B1\r\nContent-Type: text/plain; charset=us-ascii\r\n\r\n"
    "I'm sorry to have to inform you that your message could not be delivered.\r\n"
    "--B1\r\nContent-Type: message/delivery-status\r\n\r\n"
    "Reporting-MTA: dns; relay.example.test\r\n"
    "Arrival-Date: Mon, 30 Nov 2026 11:59:58 +0000\r\n"
    "\r\n"
    "Final-Recipient: rfc822; ada.rider@example.org\r\n"
    "Original-Recipient: rfc822;ada.rider@example.org\r\n"
    "Action: failed\r\n"
    "Status: 5.1.1\r\n"
    "Remote-MTA: dns; mx.example.org\r\n"
    "Diagnostic-Code: smtp; 550 5.1.1 <ada.rider@example.org>:\r\n"
    "    Recipient address rejected: User unknown\r\n"
    "--B1\r\nContent-Type: text/rfc822-headers\r\n\r\n"
    "From: noreply@example.test\r\n"
    "To: ada.rider@example.org\r\n"
    "Subject: Confirm your OCW account\r\n"
    "Message-ID: <confirm-42@example.test>\r\n"
    "--B1--\r\n").encode()
SAMPLE_REPLY = (
    "From: Bea Climber <bea.climber@example.net>\r\n"
    "To: ocw@example.test\r\n"
    "Subject: =?utf-8?q?Re=3A_Willkommen_bei_OCW_=E2=80=93_bea=2Eclimber=40example=2Enet?=\r\n"
    "Date: Mon, 30 Nov 2026 13:00:00 +0000\r\n"
    "Message-ID: <reply-1@example.net>\r\n"
    "MIME-Version: 1.0\r\n"
    "Content-Type: multipart/alternative; boundary=\"A\"\r\n\r\n"
    "--A\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nThanks, the link worked.\r\n"
    "--A\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Thanks, the link worked.</p>\r\n"
    "--A--\r\n").encode()


class FakeImap:
    """An IMAP server for the fetcher: records every command; a read-only
    EXAMINE is all the fetcher may do (no STORE, COPY, EXPUNGE)."""

    def __init__(self, msgs, uidvalidity=7):
        self.msgs = dict(msgs)  # uid -> (raw, internaldate text)
        self.uv = uidvalidity
        self.calls = []

    def select(self, box, readonly=False):
        self.calls.append(("select", box, readonly))
        return "OK", [str(len(self.msgs)).encode()]

    def response(self, code):
        return code, [str(self.uv).encode()]

    def uid(self, cmd, *args):
        self.calls.append(("uid", cmd) + args)
        if cmd == "SEARCH":
            lo = int(args[2].split(":")[0])
            hits = [u for u in sorted(self.msgs) if u >= lo] or [max(self.msgs or [0])]
            return "OK", [" ".join(str(u) for u in hits).encode()]
        if cmd == "FETCH":
            raw, idate = self.msgs[int(args[0])]
            if args[1] == "(RFC822.SIZE INTERNALDATE)":
                return "OK", [('%s (UID %s RFC822.SIZE %d INTERNALDATE "%s")'
                               % (args[0], args[0], len(raw), idate)).encode()]
            if args[1] == "(BODY.PEEK[])":
                return "OK", [(("%s (UID %s BODY[] {%d}" % (args[0], args[0], len(raw))).encode(), raw), b")"]
            raise AssertionError("the fetcher must only PEEK: %s" % args[1])
        raise AssertionError("the fetcher must not send UID %s" % cmd)

    def logout(self):
        self.calls.append(("logout",))


class ImapMailTests(Tmp):
    """Receiving mail (mail_imap = "on", spec 9.2 H4): the fields and
    placeholders, the password only on ssh's stdin, the rendered unit and
    timer, the fetcher (read-only, Maildir, bounces, pruning), DSN parsing,
    address masking, mail-inbox."""

    deploy = RenderTests.deploy
    secrets = RelayMailTests.secrets
    fake_ssh = RelayMailTests.fake_ssh

    def setUp(self):
        super().setUp()
        import ocw_mail_fetch
        self.f = ocw_mail_fetch

    def test_fields_defaults_and_checks(self):
        d = self.deploy(**RELAY)
        self.assertEqual((d.mail_imap, d.imap_port, d.imap_tls_verify, d.imap_keep_days), ("off", 993, True, 30))
        self.assertEqual(ds.imap_unfilled(d), [])
        self.assertIsNone(ds.imap_ready(d))
        self.assertEqual(ds.imap_files(d), [])
        d = self.deploy(**IMAP)
        self.assertEqual(d.problems(), [])
        self.assertEqual(d.imap_host, "smtp.example.test")  # default: relay_host
        self.assertEqual(self.deploy(imap_host="imap.example.test", **IMAP).imap_host, "imap.example.test")
        self.assertIn("ocw@example.test", d.secrets())  # masked in every output
        bad = {f for f, _ in self.deploy(**dict(IMAP, mail_imap="yes", imap_keep_days=0)).problems()}
        self.assertEqual(bad, {"mail_imap", "imap_keep_days"})
        bad = {f for f, _ in self.deploy(**dict(IMAP, imap_host="Bad Host", imap_user="a b")).problems()}
        self.assertEqual(bad, {"imap_host", "imap_user"})
        with self.assertRaises(ds.ConfigError):
            self.deploy(imap_port=0, **IMAP)
        # Placeholders: no problem for the rest of the kit, named by the mail commands.
        ph = self.deploy(**dict(IMAP, imap_user="CHANGE-ME@example.test"))
        self.assertEqual(ph.problems(), [])
        self.assertEqual(ds.imap_unfilled(ph), ["imap_user"])
        with self.assertRaises(ds.ConfigError) as e:
            ds.render_mail(ph, self.tmp / "mk")
        self.assertIn("fill in imap_user", str(e.exception))

    def test_password_from_secrets_and_placeholder_refused(self):
        d = self.deploy(**IMAP)
        with self.assertRaises(ds.ConfigError) as e:
            ds.imap_password(d.config_dir)
        self.assertIn("fill in [mail_imap] password in", str(e.exception))
        self.secrets('[mail_relay]\npassword = "%s"\n\n[mail_imap]\npassword = "CHANGE-ME-imap-password"\n'
                     % FAKE_RELAY_PASSWORD)
        with self.assertRaises(ds.ConfigError) as e:
            ds.imap_ready(d)
        self.assertIn("fill in [mail_imap] password in", str(e.exception))
        self.assertIn("secrets.toml", str(e.exception))
        self.assertNotIn("CHANGE-ME-imap-password", str(e.exception))
        self.secrets('[mail_imap]\npassword = "%s"\n' % FAKE_IMAP_PASSWORD)
        self.assertEqual(ds.imap_ready(d), FAKE_IMAP_PASSWORD)

    def test_mail_setup_refuses_the_placeholder_before_reaching_the_server(self):
        log, calls = self.fake_ssh()
        self.secrets('[mail_relay]\npassword = "%s"\n\n[mail_imap]\npassword = "CHANGE-ME-imap-password"\n'
                     % FAKE_RELAY_PASSWORD)
        err = io.StringIO()
        with redirect_stderr(err), redirect_stdout(io.StringIO()):
            rc = ds.cmd_mail_setup(self.deploy(**IMAP), argparse.Namespace(dry_run=True, yes=False))
        self.assertEqual(rc, 2)
        self.assertIn("fill in [mail_imap] password in", err.getvalue())
        self.assertFalse(log.exists())  # nothing was sent anywhere
        self.assertEqual(calls, [])

    def test_mail_setup_sends_the_password_only_on_stdin(self):
        log, calls = self.fake_ssh()
        d = self.deploy(**IMAP)
        self.secrets('[mail_relay]\npassword = "%s"\n\n[mail_imap]\npassword = "%s"\n'
                     % (FAKE_RELAY_PASSWORD, FAKE_IMAP_PASSWORD))
        out = io.StringIO()
        with redirect_stdout(out):
            self.assertEqual(ds.cmd_mail_setup(d, argparse.Namespace(dry_run=True, yes=False)), 0)
        stdin = Path(str(log) + ".stdin")
        self.assertNotIn(FAKE_IMAP_PASSWORD, log.read_text() + out.getvalue())
        self.assertNotIn(FAKE_IMAP_PASSWORD, stdin.read_bytes().decode("latin-1"))  # not even in the kit
        log.unlink()
        stdin.unlink()
        out = io.StringIO()
        with redirect_stdout(out):
            self.assertEqual(ds.cmd_mail_setup(d, argparse.Namespace(dry_run=False, yes=True)), 0)
        cmds = log.read_text()
        self.assertIn("umask 077 && cat > ~/ocw-mail-kit/imap_password", cmds)
        self.assertNotIn(FAKE_IMAP_PASSWORD, cmds + out.getvalue() + "".join(calls))  # never an argument or output
        self.assertIn(FAKE_IMAP_PASSWORD + "\n", stdin.read_bytes().decode("latin-1"))
        self.assertIn("mail-inbox", out.getvalue())
        self.assertNotIn("ocw@example.test", out.getvalue())

    def test_render_units_timer_sudoers_and_env(self):
        d = self.deploy(**IMAP)
        out = self.tmp / "mk"
        lines = ds.render_mail(d, out)
        paths = {l.split()[0]: l.split()[1:] for l in lines}
        self.assertEqual(paths["/usr/local/lib/ocw/ocw-mail-fetch"], ["0755", "root", "root"])
        self.assertEqual(paths["/etc/sudoers.d/ocw-mail-inbox"], ["0440", "root", "root"])
        self.assertEqual(paths["/etc/ocw/mail-imap.env"], ["0644", "root", "root"])
        unit = (out / "files/etc/systemd/system/ocw-mail-fetch.service").read_text()
        for want in ("Type=oneshot", "User=ocw-mail", "Group=ocw-mail",
                     "LoadCredential=imap-password:/etc/ocw/mail/imap-password",
                     "ExecStart=/usr/local/lib/ocw/ocw-mail-fetch fetch", "NoNewPrivileges=yes",
                     "ProtectSystem=strict", "ProtectHome=yes", "CapabilityBoundingSet=\n",
                     "ReadWritePaths=/srv/ocw/mail\n", "PrivateTmp=yes"):
            self.assertIn(want, unit)
        self.assertNotIn("Environment", unit)  # the password is a credential, never an environment value
        timer = (out / "files/etc/systemd/system/ocw-mail-fetch.timer").read_text()
        self.assertIn("OnCalendar=*:0/5", timer)
        self.assertIn("WantedBy=timers.target", timer)
        env = (out / "files/etc/ocw/mail-imap.env").read_text()
        for want in ('OCW_IMAP_HOST="smtp.example.test"', 'OCW_IMAP_PORT="993"', 'OCW_IMAP_USER="ocw@example.test"',
                     'OCW_IMAP_TLS_VERIFY="true"', 'OCW_IMAP_KEEP_DAYS="30"', 'OCW_MAIL_DIR="/srv/ocw/mail"'):
            self.assertIn(want, env)
        self.assertEqual(self.f.load_env(str(out / "files/etc/ocw/mail-imap.env"))["OCW_IMAP_USER"], "ocw@example.test")
        menv = (out / "mail.env").read_text()
        self.assertIn('OCW_MAIL_IMAP="on"', menv)
        self.assertIn('OCW_MAIL_IMAP_USER="ocw-mail"', menv)
        sudo = (out / "files/etc/sudoers.d/ocw-mail-inbox").read_text()
        self.assertIn("ocwdeploy ALL=(ocw-mail) NOPASSWD: /usr/local/lib/ocw/ocw-mail-fetch list,", sudo)
        self.assertNotIn("(root)", sudo)
        visudo = shutil.which("visudo") or ("/usr/sbin/visudo" if os.path.exists("/usr/sbin/visudo") else None)
        if visudo:
            r = subprocess.run([visudo, "-cqf", str(out / "files/etc/sudoers.d/ocw-mail-inbox")],
                               capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stderr)
        self.assertFalse((out / "imap_password").exists())
        for f in out.rglob("*"):
            if f.is_file():
                self.assertNotIn(FAKE_IMAP_PASSWORD, f.read_text())
        # Off: nothing of it rendered, mail.env says off (mail-setup.sh then disables the timer).
        out2 = self.tmp / "mk2"
        lines = ds.render_mail(self.deploy(**RELAY), out2)
        self.assertFalse([l for l in lines if "mail-fetch" in l or "imap" in l])
        self.assertIn('OCW_MAIL_IMAP="off"', (out2 / "mail.env").read_text())

    def test_mask_address(self):
        m = self.f.mask_address
        self.assertEqual(m("ada.rider@example.org"), "a***@example.org")
        self.assertEqual(m("<Bea@Example.NET>"), "B***@example.net")
        self.assertEqual(m("nobody"), "***")
        self.assertEqual(m(""), "")
        self.assertEqual(self.f.mask_text("to ada.rider@example.org and x@y.example.test."),
                         "to a***@example.org and x***@y.example.test.")

    def test_dsn_parsing_and_bounce_lines(self):
        import email as em
        msg = em.message_from_bytes(SAMPLE_DSN)
        self.assertTrue(self.f.is_dsn(msg))
        self.assertEqual(self.f.parse_dsn(msg), [{
            "recipient": "ada.rider@example.org", "action": "failed", "status": "5.1.1",
            "diagnostic": "smtp; 550 5.1.1 <ada.rider@example.org>: Recipient address rejected: User unknown",
            "original_message_id": "<confirm-42@example.test>"}])
        lines = self.f.bounce_lines(msg, "12", 1796040000.0)
        self.assertEqual(len(lines), 1)
        b = json.loads(lines[0])
        self.assertEqual(b["recipient"], "a***@example.org")
        self.assertEqual(b["recipient_sha256"], sha(b"ada.rider@example.org"))
        self.assertEqual((b["action"], b["status"], b["id"]), ("failed", "5.1.1", "12"))
        self.assertEqual(b["original_message_id"], "<confirm-42@example.test>")
        self.assertEqual(b["time"], "2026-11-30T12:00:00Z")
        self.assertNotIn("ada.rider", lines[0])
        self.assertIn("<a***@example.org>", b["diagnostic"])
        reply = em.message_from_bytes(SAMPLE_REPLY)
        self.assertFalse(self.f.is_dsn(reply))
        self.assertEqual(self.f.bounce_lines(reply, "13", 0.0), [])
        self.assertEqual(self.f.plain_body(reply).strip(), "Thanks, the link worked.")

    def fetch_env(self):
        root = self.tmp / "mail"
        env = {"OCW_IMAP_HOST": "imap.example.test", "OCW_IMAP_USER": "ocw@example.test", "OCW_IMAP_KEEP_DAYS": "30",
               "OCW_MAIL_DIR": str(root)}
        return env, self.f.Store(root)

    def test_fetch_is_read_only_stores_and_records_bounces(self):
        env, store = self.fetch_env()
        fake = FakeImap({11: (SAMPLE_REPLY, "30-Nov-2026 13:00:05 +0000"), 12: (SAMPLE_DSN, "30-Nov-2026 12:00:03 +0000")})
        orig = self.f.connect
        self.addCleanup(setattr, self.f, "connect", orig)
        seen = []
        self.f.connect = lambda e, pw: seen.append(pw) or fake
        now = 1796040000.0 + 86400  # 2026-12-01
        st = self.f.fetch(env, "pw", store, now=now)
        self.assertEqual((st["fetched"], st["last_uid"], st["uidvalidity"]), (2, 12, 7))
        self.assertIn(("select", "INBOX", True), fake.calls)  # EXAMINE: nothing changes there
        fetches = [c for c in fake.calls if c[:2] == ("uid", "FETCH")]
        self.assertEqual(sorted({c[3] for c in fetches}), ["(BODY.PEEK[])", "(RFC822.SIZE INTERNALDATE)"])
        self.assertEqual(stat.S_IMODE((store.inbox).stat().st_mode), 0o700)
        files = store.files()
        self.assertEqual(len(files), 2)
        self.assertTrue(all(stat.S_IMODE(p.stat().st_mode) == 0o600 for p in files))
        bl = store.bounces.read_text().splitlines()
        self.assertEqual(len(bl), 1)
        self.assertEqual(json.loads(bl[0])["id"], "12")
        self.assertEqual(stat.S_IMODE(store.bounces.stat().st_mode), 0o640)
        # Again: nothing new is fetched (only UIDs above the last one).
        st = self.f.fetch(env, "pw", store, now=now)
        self.assertEqual(st["fetched"], 0)
        self.assertEqual(len(store.files()), 2)
        # A renumbered mailbox (new UIDVALIDITY) brings no duplicates.
        fake.uv = 8
        st = self.f.fetch(env, "pw", store, now=now)
        self.assertEqual((st["fetched"], st["uidvalidity"]), (0, 8))
        self.assertEqual(len(store.files()), 2)
        # Listing: masked sender, decoded and masked subject, the bounce marked; newest last.
        rows = store.listing(10)
        self.assertEqual([r[0] for r in rows], ["12", "11"])
        self.assertEqual(rows[1][2], "b***@example.net")
        self.assertIn("Re: Willkommen bei OCW", rows[1][3])
        self.assertNotIn("bea.climber", rows[1][3])
        self.assertTrue(rows[0][4])
        self.assertEqual(len(store.listing(1)), 1)
        self.assertEqual(store.find("11").name.split(".")[1], "V7I11")
        self.assertIsNone(store.find("99"))
        # Older than imap_keep_days: pruned here (messages and bounce lines).
        self.assertEqual(store.prune(30, now + 40 * 86400), 2)
        self.assertEqual(store.files(), [])
        self.assertEqual(store.bounces.read_text(), "")

    def test_a_too_large_message_is_skipped_without_its_body(self):
        env, store = self.fetch_env()
        fake = FakeImap({21: (SAMPLE_REPLY, "30-Nov-2026 13:00:05 +0000")})
        orig, orig_max = self.f.connect, self.f.MAX_SIZE
        self.addCleanup(setattr, self.f, "connect", orig)
        self.addCleanup(setattr, self.f, "MAX_SIZE", orig_max)
        self.f.connect = lambda e, pw: fake
        self.f.MAX_SIZE = 10
        st = self.f.fetch(env, "pw", store, now=1796040000.0 + 86400)
        self.assertEqual((st["fetched"], st["last_uid"], st["skipped_too_large"]), (0, 21, [21]))
        self.assertNotIn("(BODY.PEEK[])", [c[3] for c in fake.calls if c[:2] == ("uid", "FETCH")])
        self.assertEqual(store.files(), [])

    def test_list_and_show_commands(self):
        env, store = self.fetch_env()
        fake = FakeImap({11: (SAMPLE_REPLY, "30-Nov-2026 13:00:05 +0000"), 12: (SAMPLE_DSN, "30-Nov-2026 12:00:03 +0000")})
        orig = self.f.connect
        self.addCleanup(setattr, self.f, "connect", orig)
        self.f.connect = lambda e, pw: fake
        self.f.fetch(env, "pw", store, now=1796040000.0 + 86400)
        envf = self.tmp / "mail-imap.env"
        envf.write_text("".join('%s="%s"\n' % kv for kv in env.items()))
        os.environ["OCW_MAIL_IMAP_ENV"] = str(envf)
        self.addCleanup(os.environ.pop, "OCW_MAIL_IMAP_ENV", None)
        with redirect_stdout(io.StringIO()) as o:
            self.assertEqual(self.f.main(["list", "--last", "5"]), 0)
        out = o.getvalue()
        self.assertIn("mailbox o***@example.test", out)
        self.assertIn("b***@example.net", out)
        self.assertIn("[bounce] Undelivered Mail", out)
        self.assertNotIn("bea.climber", out)
        self.assertNotIn("link worked", out)  # no bodies in the listing
        with redirect_stdout(io.StringIO()) as o:
            self.assertEqual(self.f.main(["show", "11"]), 0)
        self.assertIn("Thanks, the link worked.", o.getvalue())
        self.assertIn("From:    Bea Climber <b***@example.net>", o.getvalue())
        with redirect_stderr(io.StringIO()):
            self.assertEqual(self.f.main(["show", "../x"]), 2)
            self.assertEqual(self.f.main(["show", "99"]), 1)
            self.assertEqual(self.f.main(["list", "--last", "0"]), 2)
        # fetch outside the unit: no credential, refused.
        os.environ.pop("CREDENTIALS_DIRECTORY", None)
        with self.assertRaises(SystemExit):
            self.f.read_password()

    def test_mail_inbox_command(self):
        log, calls = self.fake_ssh()
        d = self.deploy(**IMAP)
        with redirect_stdout(io.StringIO()):
            self.assertEqual(ds.cmd_mail_inbox(d, argparse.Namespace(last=5, show=None)), 0)
            self.assertEqual(ds.cmd_mail_inbox(d, argparse.Namespace(last=20, show="11")), 0)
        cmds = log.read_text()
        self.assertIn("sudo -n -u ocw-mail /usr/local/lib/ocw/ocw-mail-fetch list --last 5", cmds)
        self.assertIn("sudo -n -u ocw-mail /usr/local/lib/ocw/ocw-mail-fetch show 11", cmds)
        log.unlink()
        with redirect_stderr(io.StringIO()) as e:
            self.assertEqual(ds.cmd_mail_inbox(d, argparse.Namespace(last=5, show="1; rm -rf /")), 2)
            self.assertEqual(ds.cmd_mail_inbox(d, argparse.Namespace(last=0, show=None)), 2)
            self.assertEqual(ds.cmd_mail_inbox(self.deploy(**RELAY), argparse.Namespace(last=5, show=None)), 2)
        self.assertIn("mail_imap", e.getvalue())
        self.assertFalse(log.exists())
        self.assertEqual(ds.parser().parse_args(["mail-inbox", "ocw", "--last", "3", "--show", "7"]).show, "7")

    @unittest.skipUnless(shutil.which("sh"), "no sh")
    def test_plan_without_root_and_without_the_secret(self):
        kit = self.tmp / "mk"
        ds.render_mail(self.deploy(**IMAP), kit)
        fake = self.tmp / "bin"
        fake.mkdir()
        (fake / "dpkg-query").write_text("#!/bin/sh\nexit 1\n")
        (fake / "dpkg-query").chmod(0o755)
        r = subprocess.run(["sh", str(kit / "mail-setup.sh"), "plan", str(kit)], capture_output=True, text=True,
                           env=dict(os.environ, PATH="%s:%s" % (fake, os.environ.get("PATH", ""))))
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("system user ocw-mail", r.stdout)
        self.assertIn("/srv/ocw/mail/inbox (0700)", r.stdout)
        self.assertIn("/etc/ocw/mail/imap-password", r.stdout)
        self.assertIn("ocw-mail-fetch.timer enabled", r.stdout)
        self.assertNotIn("[done]", r.stdout)
        r = subprocess.run(["python3", "-I", "-c", "import ast,sys; ast.parse(open(sys.argv[1]).read())",
                            str(HERE / "kit/ocw_mail_fetch.py")], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)


# A made-up age public key (the bech32 alphabet, never a real one).
FAKE_AGE = "age1" + "qpzry9x8gf2tvdw0s3jn54khce6mua7l" * 2
FAKE_AGE = FAKE_AGE[:62]
NL = "\n"


class AccountsTests(Tmp):
    """The accounts service on the deploy server (spec 9.2 H2): the entry's
    fields, the rendered kit (PostgreSQL socket only and peer only, the
    unit, the config with its issuer under /id, the secrets placeholders,
    the backup's recipient), the Caddy route, the scripts' plan and
    refusals, the binary's current / prev, accounts-deploy."""

    deploy = RenderTests.deploy

    def kit(self, **kw):
        d = self.deploy(accounts="on", **kw)
        out = self.tmp / "ak"
        lines = ds.render_accounts(d, out)
        return d, out, {l.split()[0]: l.split()[1:] for l in lines}

    def test_off_by_default_no_route_and_refused(self):
        d = self.deploy()
        self.assertEqual(d.accounts, "off")
        self.assertNotIn("/id", ds.caddyfile(d))
        with self.assertRaises(ds.ConfigError):
            ds.render_accounts(d, self.tmp / "ak")
        with redirect_stderr(io.StringIO()):
            self.assertEqual(ds.cmd_accounts_deploy(d, argparse.Namespace(dir=str(self.tmp), dry_run=True)), 2)

    def test_bad_fields_are_named_without_values(self):
        d = self.deploy(accounts="yes", google_client_id="not-an-id",
                        backup_age_recipient="age1short")
        fields = {f for f, _ in d.problems()}
        self.assertTrue({"accounts", "google_client_id", "backup_age_recipient"} <= fields, fields)
        for _, what in d.problems():
            self.assertNotIn("not-an-id", what)
        # Placeholders are fine: the provider shows as not available.
        self.assertEqual(self.deploy(accounts="on", google_client_id="CHANGE-ME.apps.googleusercontent.com",
                                     backup_age_recipient="CHANGE-ME").problems(), [])
        self.assertEqual(self.deploy(accounts="on", google_client_id="1234-abcd.apps.googleusercontent.com",
                                     backup_age_recipient=FAKE_AGE).problems(), [])

    def test_the_portrait_worker_unit(self):
        """Spec 9.2.1 P4: the worker on lavapipe – Debian 13's ICD name (the
        first deploy found no adapter with lvp_icd.x86_64.json) –, its own
        user, the token file, loopback only, a memory limit, no W^X lock
        (lavapipe's JIT); the accounts service reads the same token file."""
        d = self.deploy(accounts="on")
        units = ds.accounts_units(d)
        w = units["ocw-portrait.service"]
        self.assertIn("Environment=VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json", w)
        self.assertIn("User=ocw-portrait", w)
        self.assertIn("EnvironmentFile=/etc/ocw/portrait-token.env", w)
        self.assertIn("IPAddressDeny=any", w)
        self.assertIn("IPAddressAllow=localhost", w)
        self.assertIn("MemoryMax=", w)
        self.assertNotIn("\nMemoryDenyWriteExecute", w)
        self.assertIn("serve --accounts http://127.0.0.1:8480 --token-env OCW_PORTRAIT_TOKEN", w)
        self.assertIn("EnvironmentFile=-/etc/ocw/portrait-token.env", units["ocw-accounts.service"])
        self.assertIn('worker_token_env = "OCW_PORTRAIT_TOKEN"', ds.accounts_toml(d))

    def test_the_caddy_route_is_only_id_on_the_game_site(self):
        d = self.deploy(accounts="on", acme_challenge="dns-netcup", public_https_port=44433)
        text = ds.caddyfile(d)
        self.assertEqual(text.count("handle_path /id/*"), 1)
        game = text.split("https://play.example.test:443 {", 1)[1].split("\n}\n", 1)[0]
        # The portrait worker's door /id/internal/* answers 404 from outside
        # (spec 9.2.1 P4); everything else goes to the service.
        self.assertIn("handle_path /id/* {\n\t\t@internal path /internal/*\n\t\trespond @internal 404\n"
                      "\t\treverse_proxy 127.0.0.1:8480\n\t}", game)
        self.assertLess(game.index("handle_path /id/*"), game.index("reverse_proxy 127.0.0.1:8080"))
        # Nothing else of the file changes.
        off = ds.caddyfile(self.deploy(acme_challenge="dns-netcup", public_https_port=44433))
        self.assertEqual(text.replace("\n".join(ds.accounts_route(d)) + "\n", "", 1), off)

    def test_accounts_mail_follows_the_machines_mail(self):
        """Spec 9.2 H4: with the machine's mail set up the service sends to
        the local Postfix as mail_from (and offers e-mail accounts, H5);
        with mail = "off" there is no [mail]."""
        import tomllib
        f = lambda out, p: (out / "files" / p.lstrip("/")).read_text()  # noqa: E731
        d, out, _ = self.kit(public_https_port=44433, **RELAY)
        cfg = tomllib.loads(f(out, "/etc/ocw/accounts.toml"))
        self.assertEqual(cfg["mail"]["smtp"], "127.0.0.1:25")
        self.assertEqual(cfg["mail"]["transport"], "smtp")
        self.assertEqual(cfg["mail"]["from"], "Open Cycling World <noreply@example.test>")
        self.assertEqual((cfg["mail"]["per_address_hour"], cfg["mail"]["per_address_day"]), (3, 10))
        self.assertEqual(cfg["rate_limit"]["signup_per_hour"], 5)
        self.assertNotIn("password", cfg["mail"])
        d2 = self.deploy(accounts="on", public_https_port=44433, mail="send", mail_domain="mail.example.test")
        out2 = self.tmp / "ak2"
        ds.render_accounts(d2, out2)
        cfg2 = tomllib.loads(f(out2, "/etc/ocw/accounts.toml"))
        self.assertEqual(cfg2["mail"]["from"], "Open Cycling World <noreply@mail.example.test>")
        d3, out3, _ = self.kit(public_https_port=44433)
        self.assertEqual(d3.mail, "off")
        self.assertNotIn("mail", tomllib.loads(f(out3, "/etc/ocw/accounts.toml")))

    def test_render_accounts_kit(self):
        d, out, paths = self.kit(public_https_port=44433)
        self.assertEqual(paths["/etc/ocw/accounts.toml"], ["0640", "root", "ocw-accounts"])
        self.assertEqual(paths["/etc/ocw/accounts-secrets.env"], ["0600", "root", "root", "keep"])
        self.assertEqual(paths["/etc/sudoers.d/ocw-accounts"], ["0440", "root", "root"])
        self.assertEqual(paths["/usr/local/lib/ocw/ocw-accounts-backup"], ["0755", "root", "root"])
        for p in ("/etc/postgresql/17/main/pg_hba.conf", "/etc/postgresql/17/main/pg_ident.conf",
                  "/etc/postgresql/17/main/conf.d/ocw.conf"):
            self.assertEqual(paths[p], ["0640", "postgres", "postgres"])
        self.assertIn("/etc/postgresql-common/createcluster.d/ocw.conf",
                      (out / "prefiles.list").read_text())
        self.assertTrue((out / "accounts-setup.sh").is_file())
        f = lambda p: (out / "files" / p.lstrip("/")).read_text()  # noqa: E731
        import tomllib
        cfg = tomllib.loads(f("/etc/ocw/accounts.toml"))
        # The issuer: the game domain with the public port and /id; every
        # URL of the service derives from it (services/accounts tests).
        self.assertEqual(cfg["issuer"], "https://play.example.test:44433/id")
        self.assertEqual(ds.accounts_issuer(d), cfg["issuer"])
        self.assertEqual(cfg["listen"], "127.0.0.1:8480")
        self.assertEqual(cfg["rate_limit"]["trusted_proxy"], "127.0.0.1")
        # PostgreSQL by its socket and peer: no password anywhere.
        st = cfg["storage"]
        self.assertEqual(st["kind"], "postgres")
        self.assertEqual(st["url"], "postgres:///ocw?host=/run/postgresql&user=ocw_accounts")
        self.assertNotIn("@", st["url"])
        self.assertTrue(st["secrets_key"].startswith("/srv/ocw/accounts/keys/"))
        self.assertTrue(cfg["keys"]["dir"].startswith("/srv/ocw/accounts/keys/"))
        # The providers on placeholders, their secrets by environment.
        self.assertEqual(cfg["google"]["client_id"], "CHANGE-ME.apps.googleusercontent.com")
        self.assertEqual(cfg["google"]["client_secret_env"], "OCW_GOOGLE_CLIENT_SECRET")
        self.assertNotIn("strava", cfg, "Strava is postponed: off")
        self.assertNotIn("client_secret", cfg["google"])
        self.assertIn("https://play.example.test:44433/id/callback/google", f("/etc/ocw/accounts.toml"))
        # The apps (9.2 H3): the desktop on any loopback port, the kiosk by
        # the device flow, the browser app's pages exactly – the game
        # domain's /ride/ (Q8 (a), the default since 2026-12-06) and the
        # mirror on GitHub Pages, each also as index.html and with its
        # WebXR page – with CORS for their origins only.
        # The account page's Ride in the browser / Workshop / Dressing room
        # open the game domain's /ride/ (9.2.1 P5, 11.6 *Browser app*).
        self.assertEqual(cfg["ride_app"], "https://play.example.test:44433/ride/")
        self.assertEqual(cfg["ride_app"], ds.web_app_page(d))
        # Download OCW (9.2 H6): the files site's latest.json on this machine.
        self.assertEqual(cfg["downloads"]["latest"], "/srv/ocw/www/files/releases/latest.json")
        self.assertEqual(cfg["downloads"]["play"], "https://play.example.test:44433/ride/")
        self.assertEqual(cfg["downloads"]["refresh_s"], 300)
        clients = {c["id"]: c for c in cfg["clients"]}
        self.assertEqual(sorted(clients), ["ocw-account-web", "ocw-desktop", "ocw-kiosk", "ocw-web"])
        # The account page's own client (9.2 H6): only the issuer's callback.
        page = clients["ocw-account-web"]
        self.assertEqual(page["redirect_uris"], ["https://play.example.test:44433/id/account/callback"])
        self.assertNotIn("origins", page)
        self.assertNotIn("device", page)
        self.assertEqual(clients["ocw-desktop"]["loopback_path"], "/callback")
        self.assertNotIn("redirect_uris", clients["ocw-desktop"])
        self.assertIs(clients["ocw-kiosk"]["device"], True)
        self.assertNotIn("device", clients["ocw-web"])
        web = clients["ocw-web"]
        self.assertEqual(web["redirect_uris"], ["https://play.example.test:44433/ride/",
                                                "https://play.example.test:44433/ride/index.html",
                                                "https://play.example.test:44433/ride/xr/",
                                                "https://play.example.test:44433/ride/xr/index.html",
                                                "https://newkit.github.io/OCW/",
                                                "https://newkit.github.io/OCW/index.html",
                                                "https://newkit.github.io/OCW/xr/",
                                                "https://newkit.github.io/OCW/xr/index.html"])
        self.assertEqual(web["origins"], ["https://play.example.test:44433", "https://newkit.github.io"])
        for c in clients.values():
            if c["id"] != "ocw-web":
                self.assertNotIn("origins", c, "CORS only for the browser app's page")
        # The secrets file: commented examples only, made-up placeholders.
        sec = f("/etc/ocw/accounts-secrets.env")
        self.assertEqual([l for l in sec.splitlines() if l and not l.startswith("#")], [])
        for name in ds.ACCOUNTS_SECRETS:
            self.assertIn("# %s=" % name, sec)
            self.assertIn(name, ds.SECRETS)
        self.assertIn("placeholder", sec)
        # The backup refuses until the user's key is there.
        self.assertIn("CHANGE-ME", f(ds.AGE_RECIPIENTS))
        self.assertNotRegex(f(ds.AGE_RECIPIENTS), r"(?m)^age1")
        # PostgreSQL: the socket only, peer only.
        conf = f("/etc/postgresql/17/main/conf.d/ocw.conf")
        self.assertIn("listen_addresses = ''", conf)
        hba = [l.split() for l in f("/etc/postgresql/17/main/pg_hba.conf").splitlines() if l and not l.startswith("#")]
        self.assertTrue(hba and all(r[0] == "local" and r[3] == "peer" for r in hba), hba)
        self.assertEqual([r[1:3] for r in hba], [["all", "postgres"], ["ocw", "ocw_accounts"]])
        self.assertIn("ocw        ocw-accounts     ocw_accounts", f("/etc/postgresql/17/main/pg_ident.conf"))
        self.assertIn("create_main_cluster = false", f("/etc/postgresql-common/createcluster.d/ocw.conf"))
        # The unit: its own user, the backend-only role, hardened, no secret.
        unit = f("/etc/systemd/system/ocw-accounts.service")
        for line in ("User=ocw-accounts", "NoNewPrivileges=yes", "ProtectSystem=strict", "ProtectHome=yes",
                     "PrivateTmp=yes", "MemoryDenyWriteExecute=yes", "CapabilityBoundingSet=",
                     "ReadWritePaths=/srv/ocw/accounts/keys", "EnvironmentFile=-/etc/ocw/accounts-secrets.env",
                     "ExecStart=/srv/ocw/accounts/current/ocw-server --backend-only --auth-config "
                     "/etc/ocw/accounts.toml"):
            self.assertIn(line + "\n", unit)
        self.assertNotIn("secrets.env\n", unit.replace("accounts-secrets.env\n", ""))
        self.assertIn("ExecStart=/usr/local/lib/ocw/ocw-accounts-backup backup",
                      f("/etc/systemd/system/ocw-accounts-backup.service"))
        # sudo: the accounts service and its backup only, never the game server.
        sudo = f("/etc/sudoers.d/ocw-accounts")
        self.assertIn("ocwdeploy ALL=(root) NOPASSWD: /usr/bin/systemctl restart ocw-accounts,", sudo)
        self.assertNotIn("ocw-server", sudo)
        # The Caddyfile is not replaced: only the route goes in (below).
        self.assertNotIn("/etc/caddy/Caddyfile", paths)
        self.assertEqual((out / "caddy-route.txt").read_text(), NL.join(ds.caddy_route(d)) + NL)
        self.assertTrue(ds.caddy_route(d)[0].startswith("\t# Fonts (spec 3.2"))
        self.assertIn('OCW_GAME_DOMAIN="play.example.test"', (out / "accounts.env").read_text())

    def test_the_game_server_checks_the_accounts_tokens_with_local_keys(self):
        """9.2 H3: with the accounts service on, the game server checks its
        issuer's tokens (anonymous riders still allowed) and reads the keys
        on the loopback address; without it nothing changes."""
        d = self.deploy(accounts="on", public_https_port=44433)
        args = ds.game_server_args(d)
        self.assertEqual(args, "--bots 10 --echo-bot --auth-issuer https://play.example.test:44433/id"
                               " --auth-jwks-url http://127.0.0.1:8480/jwks")
        self.assertNotIn("--auth-required", args)
        self.assertIn("--auth-issuer %s " % ds.accounts_issuer(d), args)
        self.assertRegex(args, ds._ARGS)
        self.assertIn("OCW_SERVER_ARGS=" + args, ds.session_pairs(d))
        self.assertIn("\nOCW_SERVER_ARGS=%s\n" % args, ds.server_env(d))
        # Off: the entry's own arguments.
        off = self.deploy(public_https_port=44433)
        self.assertEqual(ds.game_server_args(off), "--bots 10 --echo-bot")
        # An entry naming its own sign-in keeps it.
        own = self.deploy(accounts="on", server_args="--bots 2 --auth-issuer https://id.example.test")
        self.assertEqual(ds.game_server_args(own), "--bots 2 --auth-issuer https://id.example.test")

    def test_filled_in_ids_and_key(self):
        _, out, _ = self.kit(google_client_id="1234-abcd.apps.googleusercontent.com",
                             backup_age_recipient=FAKE_AGE)
        import tomllib
        cfg = tomllib.loads((out / "files/etc/ocw/accounts.toml").read_text())
        self.assertEqual(cfg["issuer"], "https://play.example.test/id")
        self.assertEqual(cfg["google"]["client_id"], "1234-abcd.apps.googleusercontent.com")
        self.assertIn("\n%s\n" % FAKE_AGE, (out / "files/etc/ocw/backup-age-recipients").read_text())

    # Made-up values (never a real client): the shape Google's are.
    G_ID = "1234-madeupclient.apps.googleusercontent.com"
    G_SECRET = "GOCSPX-madeUpTestSecret0123456789"

    def google_secrets(self, cid, secret):
        p = self.tmp / "config" / "secrets.toml"
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text('[google_oauth]\nclient_id = "%s"\nclient_secret = "%s"\n' % (cid, secret))

    def client_id_in(self, **kw):
        _, out, _ = self.kit(**kw)
        import tomllib
        return tomllib.loads((out / "files/etc/ocw/accounts.toml").read_text())["google"]["client_id"]

    def test_google_oauth_from_secrets_placeholders_and_precedence(self):
        d = self.deploy(accounts="on")
        # No secrets.toml, or placeholders: nothing, no failure ("not available yet").
        self.assertEqual(ds.google_oauth(d.config_dir), ("", ""))
        self.google_secrets("CHANGE-ME.apps.googleusercontent.com", "CHANGE-ME-google-client-secret")
        self.assertEqual(ds.google_oauth(d.config_dir), ("", ""))
        self.assertEqual(self.client_id_in(), "CHANGE-ME.apps.googleusercontent.com")
        # The entry's google_client_id still works while secrets.toml has a placeholder ...
        entry_id = "9999-entryclient.apps.googleusercontent.com"
        self.assertEqual(self.client_id_in(google_client_id=entry_id), entry_id)
        # ... and [google_oauth] client_id wins over it.
        self.google_secrets(self.G_ID, self.G_SECRET)
        self.assertEqual(ds.google_oauth(d.config_dir), (self.G_ID, self.G_SECRET))
        self.assertEqual(self.client_id_in(google_client_id=entry_id), self.G_ID)
        self.assertEqual(self.client_id_in(), self.G_ID)
        # The secret is never in the kit.
        _, out, _ = self.kit()
        for f in out.rglob("*"):
            if f.is_file():
                self.assertNotIn(self.G_SECRET.encode(), f.read_bytes(), f)
        # A filled-in value of the wrong form is named, never shown.
        self.google_secrets("not-a-client-id", self.G_SECRET)
        with self.assertRaises(ds.ConfigError) as e:
            ds.google_oauth(d.config_dir)
        self.assertIn("client_id", str(e.exception))
        self.assertNotIn("not-a-client-id", str(e.exception))
        self.google_secrets(self.G_ID, "bad secret$")
        with self.assertRaises(ds.ConfigError) as e:
            ds.google_oauth(d.config_dir)
        self.assertNotIn("bad secret", str(e.exception))

    def setup_run(self, dry_run: bool):
        """cmd_accounts_setup with ssh, the kit upload and the apply faked:
        (rc, output, [(cmd, stdin)] of every remote call)."""
        calls = []

        def fake_ssh(d, cmd, user=None, port=None, stdin=None, tty=False, capture=True, check=True):
            calls.append((cmd, stdin))
            out = "ocw-secret: OCW_GOOGLE_CLIENT_SECRET set (value not shown)" if "ocw-secret" in cmd else "plan: 0"
            return subprocess.CompletedProcess(cmd, 0, out, "")

        def fake_streamed(d, cmd, user, port, tty):
            calls.append((cmd, None))
            return 0

        real_run = ds.subprocess.run

        def fake_run(argv, input=None, **kw):
            if argv[0] == "tar":
                return real_run(argv, input=input, **kw)
            calls.append((" ".join(map(str, argv)), input))
            return subprocess.CompletedProcess(argv, 0, b"", b"")
        from unittest import mock
        d = self.deploy(accounts="on")
        out, err = io.StringIO(), io.StringIO()
        with mock.patch.object(ds, "usable", lambda d: None), mock.patch.object(ds, "ssh", fake_ssh), \
                mock.patch.object(ds, "streamed", fake_streamed), mock.patch.object(ds.subprocess, "run", fake_run), \
                redirect_stdout(out), redirect_stderr(err):
            rc = ds.cmd_accounts_setup(d, argparse.Namespace(dry_run=dry_run, yes=True))
        return rc, out.getvalue() + err.getvalue(), calls

    def test_accounts_setup_sends_the_secret_only_on_stdin_never_in_the_plan(self):
        self.google_secrets(self.G_ID, self.G_SECRET)
        rc, text, calls = self.setup_run(dry_run=True)
        self.assertEqual(rc, 0, text)
        self.assertNotIn(self.G_SECRET, text)
        self.assertIn("value not shown", text)
        for cmd, stdin in calls:
            self.assertNotIn(self.G_SECRET, cmd)
            self.assertNotIn(self.G_SECRET.encode(), stdin if isinstance(stdin, bytes) else (stdin or "").encode())
        self.assertFalse([c for c, _ in calls if "ocw-secret" in c], "dry run sends no secret")
        rc, text, calls = self.setup_run(dry_run=False)
        self.assertEqual(rc, 0, text)
        self.assertNotIn(self.G_SECRET, text)
        sent = [(c, i) for c, i in calls if i and self.G_SECRET in (i if isinstance(i, str) else i.decode("latin-1"))]
        self.assertEqual(sent, [("sudo -n %s/ocw-secret OCW_GOOGLE_CLIENT_SECRET" % ds.LIB, self.G_SECRET + "\n")])
        for cmd, _ in calls:
            self.assertNotIn(self.G_SECRET, cmd)
        # After apply (the kit's ocw-secret is the new one).
        self.assertLess([i for i, (c, _) in enumerate(calls) if "accounts-setup.sh apply" in c][0],
                        [i for i, (c, _) in enumerate(calls) if "ocw-secret" in c][0])

    def test_accounts_setup_with_placeholders_keeps_google_not_available(self):
        self.google_secrets("CHANGE-ME.apps.googleusercontent.com", "CHANGE-ME-google-client-secret")
        rc, text, calls = self.setup_run(dry_run=False)
        self.assertEqual(rc, 0, text)
        self.assertIn('not available yet', text)
        self.assertFalse([c for c, _ in calls if "ocw-secret" in c])
        self.assertTrue([c for c, _ in calls if "accounts-setup.sh apply" in c])

    def test_ocw_secret_restarts_only_when_the_value_changed(self):
        etc, bin_ = self.tmp / "etc", self.tmp / "bin"
        etc.mkdir()
        bin_.mkdir()
        (etc / "site.env").write_text("OCW_SERVICE_USER=ocw\n")
        log = self.tmp / "log"
        for tool in ("systemctl", "chown"):
            (bin_ / tool).write_text("#!/bin/sh\necho %s \"$@\" >>%s\n" % (tool, log))
            (bin_ / tool).chmod(0o755)
        script = self.tmp / "ocw-secret"
        script.write_text((HERE / "kit/ocw-secret").read_text().replace("/etc/ocw", str(etc)))
        env = dict(os.environ, PATH="%s:%s" % (bin_, os.environ["PATH"]))

        def put(v):
            return subprocess.run(["sh", str(script), "OCW_GOOGLE_CLIENT_SECRET"], input=v + "\n",
                                  capture_output=True, text=True, env=env)
        r = put(self.G_SECRET)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertNotIn(self.G_SECRET, r.stdout + r.stderr)
        self.assertIn("OCW_GOOGLE_CLIENT_SECRET=%s\n" % self.G_SECRET, (etc / "accounts-secrets.env").read_text())
        self.assertEqual(log.read_text().count("try-restart ocw-accounts.service"), 1)
        r = put(self.G_SECRET)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("unchanged", r.stdout)
        self.assertEqual(log.read_text().count("try-restart ocw-accounts.service"), 1)
        r = put(self.G_SECRET + "x")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(log.read_text().count("try-restart ocw-accounts.service"), 2)
        self.assertNotIn("ocw-server", log.read_text())
        self.assertEqual((etc / "accounts-secrets.env").read_text().count("OCW_GOOGLE_CLIENT_SECRET="), 1)

    def route_in(self, text: str, d) -> subprocess.CompletedProcess:
        cf, rt = self.tmp / "Caddyfile", self.tmp / "route"
        cf.write_text(text)
        rt.write_text(NL.join(ds.caddy_route(d)) + NL)
        return subprocess.run(["sh", str(HERE / "kit/ocw-caddy-route"), str(cf), str(rt), d.game_domain],
                              capture_output=True, text=True)

    @unittest.skipUnless(shutil.which("awk"), "no awk")
    def test_the_route_goes_into_the_servers_caddyfile_as_it_is(self):
        """ocw-caddy-route: the route into whatever Caddyfile the server has
        (the bootstrap's, the home page's): the result is the kit's own
        rendering with accounts on, and running it again changes nothing."""
        for kw in ({}, {"acme_challenge": "dns-netcup", "public_https_port": 44433}):
            on = self.deploy(accounts="on", **kw)
            off = ds.caddyfile(self.deploy(**kw))
            r = self.route_in(off, on)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(r.stdout, ds.caddyfile(on))
            again = self.route_in(r.stdout, on)
            self.assertEqual(again.stdout, r.stdout, "idempotent")
            # A server's Caddyfile from before the fonts (spec 3.2 *Brand
            # font*) gets their route too, once.
            older = off.replace(NL.join(ds.fonts_route(on)) + NL, "", 1)
            self.assertNotIn("handle /fonts/*", older)
            r = self.route_in(older, on)
            self.assertEqual(r.stdout, ds.caddyfile(on))
            self.assertEqual(r.stdout.count("handle /fonts/*"), 1)
            # One from before the browser app's /ride/ (spec 11.6 *Browser
            # app*) gets it, once, with its redirect.
            older = off.replace(NL.join(ds.web_route(on)) + NL, "", 1)
            self.assertNotIn("handle /ride/*", older)
            r = self.route_in(older, on)
            self.assertEqual(r.stdout, ds.caddyfile(on))
            self.assertEqual(r.stdout.count("handle /ride/*"), 1)
            self.assertEqual(r.stdout.count("redir /ride /ride/ 308"), 1)
        # Another rendering of the game site (the home page's handle blocks)
        # keeps every line; only the route is added, once, at the top.
        home = off.replace("\treverse_proxy 127.0.0.1:8080\n", "\t@game path /join.json\n\thandle @game {\n"
                           "\t\treverse_proxy 127.0.0.1:8080\n\t}\n\thandle {\n\t\tfile_server\n\t}\n", 1)
        out = self.route_in(home, on).stdout
        self.assertEqual(out.replace(NL.join(ds.accounts_route(on)) + NL, "", 1), home)
        self.assertEqual(out.count("handle_path /id/*"), 1)
        # A changed route replaces the old one.
        old = out.replace("reverse_proxy 127.0.0.1:8480", "reverse_proxy 127.0.0.1:9999")
        self.assertEqual(self.route_in(old, on).stdout, out)
        # No game site: refused.
        r = self.route_in("other.example.test {\n}\n", on)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("no site block", r.stderr)

    @unittest.skipUnless(shutil.which("sh"), "no sh")
    def test_scripts_parse_and_plan_without_root(self):
        for p in (HERE / "accounts-setup.sh", HERE / "kit/ocw-accounts-backup", HERE / "kit/ocw-caddy-route"):
            r = subprocess.run(["sh", "-n", str(p)], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, "%s: %s" % (p.name, r.stderr))
        _, kit, _ = self.kit()
        site_env = self.tmp / "site.env"
        site_env.write_text('OCW_DATA_ROOT="/srv/ocw"\n')
        fake = self.tmp / "bin"
        fake.mkdir()
        (fake / "dpkg-query").write_text("#!/bin/sh\nexit 1\n")
        (fake / "dpkg-query").chmod(0o755)
        cf = self.tmp / "Caddyfile"
        cf.write_text(ds.caddyfile(self.deploy()))  # the server's, without the route yet
        env = dict(os.environ, PATH="%s:%s" % (fake, os.environ.get("PATH", "")), OCW_SITE_ENV=str(site_env),
                   OCW_CADDYFILE=str(cf))
        r = subprocess.run(["sh", str(kit / "accounts-setup.sh"), "plan", str(kit)], capture_output=True, text=True,
                           env=env)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("[do]   install packages: postgresql postgresql-17 age", r.stdout)
        # The Caddyfile's change shown: only the route's lines, all added.
        self.assertIn("[do]   Caddy routes /id/*, /fonts/*, /ride/", r.stdout)
        shown = [l.strip() for l in r.stdout.splitlines() if l.startswith("         ")]
        self.assertTrue(shown and all(l.startswith("+") for l in shown), shown)
        self.assertEqual([l[1:].strip() for l in shown],
                         [l.strip() for l in ds.accounts_route(self.deploy(accounts="on"))])
        self.assertEqual(cf.read_text(), ds.caddyfile(self.deploy()), "plan changed nothing")
        self.assertIn("/etc/postgresql-common/createcluster.d/ocw.conf", r.stdout)
        self.assertLess(r.stdout.index("createcluster.d"), r.stdout.index("install packages"))
        self.assertIn("role ocw_accounts", r.stdout)
        self.assertNotIn("[done]", r.stdout)
        self.assertRegex(r.stdout.splitlines()[-1], r"^plan: \d+ change\(s\)$")
        r = subprocess.run(["sh", str(kit / "accounts-setup.sh"), "apply", str(kit)], capture_output=True, text=True,
                           env=env)
        if os.geteuid() != 0:
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("must run as root", r.stderr)

    @unittest.skipUnless(shutil.which("sh"), "no sh")
    def test_backup_refuses_without_the_users_key(self):
        rc = self.tmp / "recipients"
        rc.write_text(ds.age_recipients(self.deploy(accounts="on")))
        script = str(HERE / "kit/ocw-accounts-backup")
        r = subprocess.run(["sh", script, "backup"], capture_output=True, text=True,
                           env=dict(os.environ, OCW_AGE_RECIPIENTS=str(rc)))
        self.assertEqual(r.returncode, 3, r.stderr)
        self.assertIn("refusing", r.stderr)
        self.assertIn("backup_age_recipient", r.stderr)
        # With a key it gets past the check (and stops later without site.env here).
        rc.write_text(ds.age_recipients(self.deploy(accounts="on", backup_age_recipient=FAKE_AGE)))
        r = subprocess.run(["sh", script, "backup"], capture_output=True, text=True,
                           env=dict(os.environ, OCW_AGE_RECIPIENTS=str(rc)))
        self.assertNotEqual(r.returncode, 3, r.stderr)
        self.assertEqual(subprocess.run(["sh", script, "nonsense"], capture_output=True).returncode, 2)

    def test_set_secret_routes_accounts_secrets_away_from_the_game_server(self):
        text = (HERE / "kit/ocw-secret").read_text()
        self.assertIn("OCW_GOOGLE_CLIENT_SECRET) f=/etc/ocw/accounts-secrets.env ;;", text)
        self.assertIn("OCW_GOOGLE_*) systemctl try-restart ocw-accounts.service || true; exit 0 ;;",
                      text)
        self.assertIn("/etc/ocw/acme.env|/etc/ocw/accounts-secrets.env) chown root:root", text)

    def test_activate_and_rollback_accounts_never_touch_the_game_server(self):
        root = self.tmp / "srv"
        calls = self.tmp / "calls"
        stub = self.tmp / "systemctl"
        stub.write_text("#!/bin/sh\necho \"$*\" >>%s\n" % calls)
        stub.chmod(0o755)
        old = {k: os.environ.get(k) for k in ("OCW_SITE_SYSTEMCTL", "OCW_SITE_ACCOUNTS_URL", "OCW_SITE_WAIT_S")}
        os.environ.update(OCW_SITE_SYSTEMCTL=str(stub), OCW_SITE_ACCOUNTS_URL="skip", OCW_SITE_WAIT_S="0")
        self.addCleanup(lambda: [os.environ.pop(k, None) if v is None else os.environ.__setitem__(k, v)
                                 for k, v in old.items()])
        for bid, data in (("a1", b"one"), ("a2", b"two")):
            b = root / "accounts" / "bin" / bid
            b.mkdir(parents=True)
            (b / "ocw-server").write_bytes(data)
            (b / "SHA256SUMS").write_text(ocw_site.format_sums({"ocw-server": sha(data)}))
        with redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
            self.assertEqual(ocw_site.main(["activate-accounts", str(root), "a1"]), 0)
            self.assertEqual(ocw_site.main(["activate-accounts", str(root), "a2"]), 0)
            self.assertEqual(os.readlink(root / "accounts/current"), "bin/a2")
            self.assertEqual(os.readlink(root / "accounts/prev"), "bin/a1")
            self.assertEqual(ocw_site.main(["rollback-accounts", str(root)]), 0)
            self.assertEqual(os.readlink(root / "accounts/current"), "bin/a1")
            # Not up: back to the previous one.
            os.environ["OCW_SITE_ACCOUNTS_URL"] = "http://127.0.0.1:9/.well-known/openid-configuration"
            self.assertEqual(ocw_site.main(["activate-accounts", str(root), "a2"]), 1)
            self.assertEqual(os.readlink(root / "accounts/current"), "bin/a1")
        self.assertFalse((root / "server").exists())
        lines = calls.read_text().splitlines()
        self.assertTrue(lines and all(l == "restart ocw-accounts" for l in lines), lines)

    def test_health_reports_the_accounts(self):
        text = (HERE / "kit/ocw-health").read_text()
        self.assertIn('"ocw-accounts"', text)
        self.assertIn('"postgresql@17-main"', text)
        self.assertIn("ocw-accounts-*.tar.age", text)


class AccountsTransferTests(TransferTests):
    """accounts-deploy against the local 'server' (fake ssh and rsync)."""

    def setUp(self):
        super().setUp()
        c = self.tmp / "config"
        (c / "machines.toml").write_text(ENTRY.replace("@ROOT@", str(self.root)).replace(
            'acme_email = "admin@example.test"', 'acme_email = "admin@example.test"\naccounts = "on"'))
        self.d = ds.load("pub", c)
        os.environ["OCW_SITE_ACCOUNTS_URL"] = "skip"
        self.addCleanup(os.environ.pop, "OCW_SITE_ACCOUNTS_URL", None)

    def test_accounts_deploy_dry_run_and_real(self):
        (self.root / "accounts/bin").mkdir(parents=True)
        b = self.tmp / "b1"
        self.make_set(b, {"ocw-server": b"one", "livekit-server": b"lk"})
        (b / "BUNDLE").write_text("0.2.7-cccc-1\n")
        ns = argparse.Namespace(dir=str(b), dry_run=True)
        self.assertEqual(self.quiet(ds.cmd_accounts_deploy, self.d, ns), 0, self.out)
        self.assertIn("dry run", self.out)
        self.assertFalse((self.root / "accounts/bin/0.2.7-cccc-1").exists())
        ns.dry_run = False
        self.assertEqual(self.quiet(ds.cmd_accounts_deploy, self.d, ns), 0, self.out)
        self.assertEqual(os.readlink(self.root / "accounts/current"), "bin/0.2.7-cccc-1")
        # Only the binary: no livekit-server for the accounts service.
        self.assertEqual(sorted(p.name for p in (self.root / "accounts/bin/0.2.7-cccc-1").iterdir()
                                if not p.name.startswith(".")), ["SHA256SUMS", "ocw-server"])
        self.assertFalse((self.root / "server/current").exists())
        self.assert_port()


# The game server's transfer tests run once, in TransferTests.
for _n in [n for n in dir(TransferTests) if n.startswith("test_")]:
    setattr(AccountsTransferTests, _n, None)


if __name__ == "__main__":
    unittest.main()
