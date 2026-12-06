#!/usr/bin/env python3
"""scripts/deploy-server.sh: the deploy server's commands (spec 11.6,
deploy/server/README.md). Runs on the coordinator; nothing is built or
tested on the deploy server – binaries come from a build machine.

  setup and checks
    check MACHINE                 the entry's fields: present / missing / bad
                                  (names only, never values)
    pubkey MACHINE                the public key to authorize (type and key,
                                  no comment)
    trust-host MACHINE            record the server's host key in
                                  config/ssh/known_hosts (shows the
                                  fingerprints, asks first)
    render MACHINE|--example OUT  write the rendered kit (Caddyfile, units,
                                  site.env, …) to OUT to read it
    bootstrap MACHINE [--dry-run] [--yes]
                                  set the machine up (bootstrap.sh): the plan
                                  first, then – asked – the change with sudo;
                                  moves sshd to `port` and closes the old port
                                  only after a login on the new one worked
  the game server
    build MACHINE [--on BUILDER] [--out DIR]
                                  build ocw-server (release) for the server's
                                  arch on a build machine (default marge) and
                                  fetch it with livekit-server and SHA256SUMS
    deploy MACHINE DIR            upload a bundle, verify it there, make it
                                  current (the old one becomes prev),
                                  restart; back to prev when it does not come up
    rollback MACHINE              swap current and prev, restart
    deploy-world MACHINE PKG... [--use NAME]
                                  upload world packages (manifest, routes)
                                  into worlds/live (the old ones kept as
                                  .prev), --use: the session's world
    rollback-world MACHINE NAME   the .prev of a package back
    livekit-keys MACHINE          fixed LiveKit keys for voice = "livekit", made
                                  on the server into secrets.env (never shown)
    session MACHINE               the entry's world, server_args, route and
                                  public_host into config/server.env, restart
    set-secret MACHINE NAME|--from-config
                                  a secret into /etc/ocw/secrets.env (NC_*:
                                  /etc/ocw/acme.env; read without echo,
                                  never printed); --from-config: the netcup
                                  API values of config/secrets.toml [netcup]
    certs MACHINE [--staging|--status]
                                  the DNS challenge's certificate (acme_challenge
                                  = "dns-netcup"): staging test, then the real one
  the files
    art-sync MACHINE [--art DIR] [--plan FILE] [--files|--site] [--dry-run]
                                  the OCW Build Diary from OCW-ART's publish
                                  plan: day zips, videos, gallery zips and
                                  every published picture and video to
                                  files_domain /art/{days,videos,gallery,
                                  media}/ (checked on both sides, a
                                  SHA256SUMS and an index per folder,
                                  MANIFEST.tsv), the site to art_domain
    art-prune MACHINE [--art DIR] [--withheld FILE] [--not-in-plan [--plan FILE]] [--dry-run]
                                  delete from files_domain /art/ the files
                                  OCW-ART withheld (build-history/withheld.txt:
                                  DAY/name, in every area) and, --not-in-plan,
                                  the files of media/, gallery/ and days/ its
                                  publish plan does not name; then each
                                  folder's SHA256SUMS, the indexes and
                                  MANIFEST.tsv; --dry-run: paths, counts, sizes
    publish-release MACHINE DIR [--version X.Y.Z] [--no-latest]
    publish-worlds MACHINE DIR [--set NAME] [--no-latest]
                                  a release folder / a world set with its
                                  SHA256SUMS into the download area
    publish-worlds MACHINE DIR --packages
                                  a publish tree for streaming and download
                                  (spec 4.7.1 W1): DIR/pkg/<id>/<version>/
                                  (world-builder publish --out DIR/pkg) and
                                  its signed DIR/catalogue.json (world-builder
                                  catalogue DIR --key KEY) to files_domain
                                  /worlds/ – the packages first, checked
                                  there, the catalogue last
    publish-grid MACHINE DIR [--dry-run] [--no-latest]
                                  a signed version of the global grid (spec
                                  4.7.4 S-3e; DIR: a version's folder with its
                                  root.json, or a grid folder whose `latest`
                                  names one) to files_domain /worlds/grid/:
                                  every file checked here first, sent by its
                                  SHA-256 into grid/objects/ (only files not
                                  there yet), the block manifests into the
                                  shared grid/manifests/, checked there, the
                                  version made there as one folder of hard
                                  links (renamed into place), grid/latest
                                  moved last; --dry-run: the plan and what
                                  would be sent, nothing changed
    rollback-grid MACHINE [--to VERSION]
                                  grid/latest back to the version before (or
                                  VERSION); the versions stay
  the browser app (game_domain /ride/; spec 11.6 *Browser app*)
    web-deploy MACHINE DIR [--id ID] [--dry-run]
                                  an assembled preview site (make web-preview
                                  web-preview-xr web-preview-site) to
                                  DATA_ROOT/www/ride-sites/ID: seeded there
                                  from the current site by hard links, what
                                  differs sent, every file checked by
                                  SHA-256 on both sides, then www/ride (what
                                  Caddy serves at /ride/) pointed at it in
                                  one step; the one before stays as
                                  www/ride.prev; --dry-run: the plan and
                                  rsync's list, nothing changed
    web-rollback MACHINE          www/ride and www/ride.prev swapped
  the home page (game_domain /; spec 9.2 H1)
    home-sync MACHINE [--version X.Y.Z] [--dry-run]
                                  build the home page here (deploy/server/home/)
                                  and send it to DATA_ROOT/www/home (checked
                                  there by its SHA256SUMS); the legal pages
                                  are filled in there from config/home.toml
    fonts-sync MACHINE [--dry-run]
                                  the fonts to DATA_ROOT/www/fonts (game_domain
                                  /fonts/; spec 3.2.7 *Brand font*): the
                                  headings' open fallback from the repo and
                                  the licensed brand font's files from deb's
                                  git-ignored config/fonts/brand/ (never in
                                  git); home-sync runs it too
    home-imprint MACHINE [--set KEY=VALUE]... [--from FILE]
                                  the operator's details for the imprint and
                                  privacy pages into the server's
                                  config/home.toml (values never printed);
                                  email is rendered here as an image (ffmpeg
                                  drawtext; refused without it), never text;
                                  phone=none leaves its line out; prints the
                                  keys still missing
  outgoing mail (machines.toml mail = "relay" | "send"; spec 9.2 H4)
    mail-setup MACHINE [--dry-run] [--yes]
                                  a send-only Postfix (loopback only): through
                                  the authenticated relay (relay; password
                                  from config/secrets.toml [mail_relay]) or
                                  direct with DKIM signing (send; OpenDKIM,
                                  key made there): the plan first, then –
                                  asked – with sudo
    mail-dns MACHINE [--dry-run] [--verify-only] [--wait S]
                                  SPF, DKIM and DMARC TXT records of the sender
                                  domain through netcup's API (zone read and
                                  saved first; only these three added or
                                  updated, nothing deleted), checked with dig;
                                  relay: nothing to do (the From domain's own)
    mail-test MACHINE --local | --to ADDR
                                  checks there that send nothing out, or one
                                  real test mail to ADDR
    mail-inbox MACHINE [--last N] [--show ID]
                                  receiving (mail_imap = "on", set up by
                                  mail-setup; password from config/secrets.toml
                                  [mail_imap]): date, masked sender and
                                  subject of the last N fetched messages (no
                                  bodies); --show ID one plain-text body
  the accounts service (machines.toml accounts = "on"; spec 9.2 H2)
    accounts-setup MACHINE [--dry-run] [--yes]
                                  PostgreSQL 17 (Unix socket only, peer
                                  authentication, no password), the
                                  ocw-accounts unit and its config (issuer
                                  https://GAME_DOMAIN/id), its secrets file,
                                  the encrypted daily backup, the Caddy route
                                  /id: the plan first, then – asked – sudo
    accounts-deploy MACHINE DIR [--dry-run]
                                  a `build` bundle's ocw-server as the accounts
                                  service (backend-only), made current,
                                  restarted, back to prev when it does not
                                  come up; the game server is not touched
    accounts-rollback MACHINE     the previous accounts binary
    accounts-restore-test MACHINE the database dumped and restored into a
                                  scratch database there, table by table
  operations
    status MACHINE                services, disks, certificates, last syncs
    backup MACHINE [--fetch DIR]  a backup now, copied to deb (with accounts:
                                  also their age-encrypted backup)

Every transfer is rsync over ssh with the machine's port and key, resumable
(--partial-dir) and checked by SHA-256 on the server afterwards (bad files
are deleted, so the next run sends them again). The machine's host, users
and domains are never printed: output from the server is masked.
"""

from __future__ import annotations

import argparse
import getpass
import hashlib
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
sys.path.insert(0, str(HERE / "kit"))
sys.path.insert(0, str(REPO / "tools" / "build-dashboard"))

import ocw_site  # noqa: E402  (the server's helper: the same checksum code on both sides)

KIT = HERE / "kit"
LIB = "/usr/local/lib/ocw"
CERT_DIR = "/etc/ocw/certs"  # the DNS challenge's certificate (fullchain.pem, key.pem)

# --------------------------------------------------------------------------
# The machine entry
# --------------------------------------------------------------------------

DEFAULTS = {
    "port": 22, "arch": "x86_64", "data_root": "/srv/ocw", "service_user": "ocw-server", "voice": "bundled",
    "auto_reboot": "false", "world": "liechtenstein.ocwpkg", "server_args": "--bots 10 --echo-bot",
    "build_machine": "marge", "game_domain": "", "art_domain": "", "files_domain": "", "acme_email": "",
    "public_host": "", "connect_timeout_s": 10, "ssh_dir": "ssh", "public_https_port": 443, "route": "",
    "acme_challenge": "http", "mail": "off", "mail_domain": "", "dkim_selector": "ocw2026", "dns_zone": "",
    "mail_from": "", "relay_host": "", "relay_port": 587, "relay_tls": "", "relay_tls_verify": True,
    "relay_user": "", "accounts": "off", "google_client_id": "",
    "backup_age_recipient": "",
}
# The mail relay's password: deb's config/secrets.toml [mail_relay] (never in
# machines.toml, git or output; on the server only /etc/postfix/sasl_passwd).
RELAY_SECRET = ("mail_relay", "password")
# Receiving mail (mail_imap = "on"; spec 9.2 H4): the server fetches one IMAP
# mailbox (imap_user at imap_host, default the relay's host) into a local
# Maildir. Its password: deb's config/secrets.toml [mail_imap] (never in
# machines.toml, git or output; on the server only /etc/ocw/mail/imap-password).
DEFAULTS.update({"mail_imap": "off", "imap_host": "", "imap_port": 993, "imap_user": "", "imap_tls_verify": True,
                 "imap_keep_days": 30})
IMAP_SECRET = ("mail_imap", "password")
# A value still to be filled in (the commented examples and the private
# file's hints): it contains CHANGE-ME, or a host ends in .example / .invalid.
_UNFILLED = re.compile(r"(?i)change-me|\.(?:example|invalid)$")
# acme.sh for the DNS challenge (acme_challenge = "dns-netcup"): a pinned
# release, checked by SHA-256 on the server before it is unpacked. 3.1.6
# talks to netcup's REST API (64-character keys) and the legacy CCP API.
ACME_SH_VERSION = "3.1.6"
ACME_SH_SHA256 = "0d3f9000ac44a6331314742a88c475f79134e24fc991997883652adc59efc486"
_DOMAIN = re.compile(r"^(?=.{1,253}$)(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$")
_USER = re.compile(r"^[a-z_][a-z0-9_-]{0,31}$")
_PATH = re.compile(r"^/(?:[A-Za-z0-9._-]+/?)+$")
_EMAIL = re.compile(r"^[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}$")
_IPV4 = re.compile(r"^(?:\d{1,3}\.){3}\d{1,3}$")
_ARGS = re.compile(r"^[A-Za-z0-9 ._=,:/-]*$")
_ROUTE = re.compile(r"^[\w .,()-]*$")
_AGE = re.compile(r"^age1[02-9ac-hj-np-z]{58}$")  # an age X25519 public key (bech32)
SECRETS = ("OCW_ADSB_LOL_KEY", "OCW_LIVEKIT_API_KEY", "OCW_LIVEKIT_API_SECRET",
           "NC_Apikey", "NC_Apipw", "NC_CID", "NC_Apikey_Legacy",
           # The accounts service (spec 9.2 H2): /etc/ocw/accounts-secrets.env.
           "OCW_GOOGLE_CLIENT_SECRET")
# deb's config/secrets.toml [netcup] key → the secret on the server
# (`set-secret MACHINE --from-config`).
NETCUP_KEYS = (("api_key", "NC_Apikey"), ("api_password", "NC_Apipw"), ("customer_number", "NC_CID"),
               ("api_key_legacy", "NC_Apikey_Legacy"))


class ConfigError(ValueError):
    pass


class Deploy:
    """One deploy entry of machines.toml, validated (values never printed)."""

    def __init__(self, cfg: dict, defaults: dict, config_dir: Path):
        g = lambda k: cfg.get(k, defaults.get(k, DEFAULTS.get(k)))  # noqa: E731
        self.cfg = cfg
        self.name = str(cfg.get("name", "?"))
        self.roles = cfg.get("roles") or []
        self.host = str(cfg.get("host") or "")
        self.port = _port(g("port"), "port")
        self.user = str(cfg.get("user") or "")
        self.bootstrap_user = str(cfg.get("bootstrap_user") or self.user)
        self.bootstrap_port = _port(cfg.get("bootstrap_port", self.port), "bootstrap_port")
        # The port sshd listens on, when it differs from the one we connect
        # to (a router forwards an outside port to 22): given, the kit
        # never moves sshd. Default: `port`.
        self.fixed_sshd = "ssh_listen_port" in cfg
        self.ssh_listen_port = _port(cfg.get("ssh_listen_port", self.port), "ssh_listen_port")
        # The port the public reaches HTTPS on (a router forwarding e.g.
        # 44433 to Caddy's 443); every public https:// / wss:// URL carries it.
        self.https_port = _port(g("public_https_port"), "public_https_port")
        self.config_dir = config_dir
        ssh_dir = config_dir / str(g("ssh_dir") or "ssh")
        key = cfg.get("identity_file")
        self.identity = (key if os.path.isabs(str(key)) else str(ssh_dir / str(key))) if key else None
        self.known_hosts = str(ssh_dir / "known_hosts")
        self.timeout = int(g("connect_timeout_s") or 10)
        for k in ("arch", "data_root", "service_user", "voice", "auto_reboot", "world", "server_args",
                  "build_machine", "game_domain", "art_domain", "files_domain", "acme_email", "public_host", "route",
                  "acme_challenge", "mail", "mail_domain", "dkim_selector", "dns_zone", "mail_from", "relay_host",
                  "relay_tls", "relay_user", "accounts", "google_client_id",
                  "backup_age_recipient"):
            setattr(self, k, str(g(k) if g(k) is not None else ""))
        self.relay_port = _port(g("relay_port"), "relay_port")
        v = g("relay_tls_verify")
        self.relay_tls_verify = v if isinstance(v, bool) else str(v).lower() not in ("false", "no", "0")
        self.deploy_user = self.user
        imap_fields(self, g)

    # ---- checks
    def problems(self) -> list:
        """(field, what) for every missing or malformed field; no values."""
        out = []
        import deploy_servers
        if not deploy_servers.is_deploy(self.roles):
            out.append(("roles", "has no \"deploy\""))
        if not self.host:
            out.append(("host", "missing"))
        if not _USER.match(self.user) and self.user != "root":
            out.append(("user", "missing or not a Unix user name"))
        if self.user == "root":
            out.append(("user", "must be the deploy account, not root (root goes in bootstrap_user)"))
        if self.bootstrap_user != "root" and not _USER.match(self.bootstrap_user):
            out.append(("bootstrap_user", "not a Unix user name"))
        if not self.identity:
            out.append(("identity_file", "missing"))
        if self.arch not in ("x86_64", "aarch64"):
            out.append(("arch", "x86_64 or aarch64"))
        if not _PATH.match(self.data_root) or ".." in self.data_root:
            out.append(("data_root", "an absolute path"))
        if not _USER.match(self.service_user) or self.service_user in ("root", self.user):
            out.append(("service_user", "a Unix user name of its own"))
        if self.voice not in ("bundled", "livekit"):
            out.append(("voice", "bundled or livekit"))
        if self.auto_reboot != "false" and not re.fullmatch(r"(?:[01]\d|2[0-3]):[0-5]\d", self.auto_reboot):
            out.append(("auto_reboot", "\"false\" or a time HH:MM"))
        if not self.game_domain:
            out.append(("game_domain", "missing"))
        for k in ("game_domain", "art_domain", "files_domain"):
            v = getattr(self, k)
            if v and not _DOMAIN.match(v):
                out.append((k, "not a lower-case domain name"))
        doms = [d for d in (self.game_domain, self.art_domain, self.files_domain) if d]
        if len(set(doms)) != len(doms):
            out.append(("art_domain/files_domain", "each domain must be its own name"))
        if not _EMAIL.match(self.acme_email):
            out.append(("acme_email", "missing or not an e-mail address (Let's Encrypt's notices)"))
        if self.public_host and not _IPV4.match(self.public_host):
            out.append(("public_host", "an IPv4 address"))
        if not re.fullmatch(r"[A-Za-z0-9._+-]+\.ocwpkg", self.world):
            out.append(("world", "a package file name (*.ocwpkg) in worlds/live"))
        if not _ARGS.match(self.server_args):
            out.append(("server_args", "plain options only"))
        if not _ROUTE.match(self.route):
            out.append(("route", "a route name of the package (letters, digits, spaces, . , ( ) -)"))
        if self.acme_challenge not in ("http", "dns-netcup"):
            out.append(("acme_challenge", "http or dns-netcup"))
        if self.mail not in ("off", "send", "relay"):
            out.append(("mail", "off, send or relay"))
        if self.mail_domain and not _DOMAIN.match(self.mail_domain):
            out.append(("mail_domain", "not a lower-case domain name"))
        if not re.fullmatch(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?", self.dkim_selector):
            out.append(("dkim_selector", "a DNS label (a-z, 0-9, -)"))
        if self.dns_zone and not _DOMAIN.match(self.dns_zone):
            out.append(("dns_zone", "not a lower-case domain name"))
        elif self.mail == "send" and self.sender_domain() and self.zone() and not (
                self.sender_domain() == self.zone() or self.sender_domain().endswith("." + self.zone())):
            out.append(("dns_zone", "the mail domain is not in this zone"))
        # The relay's fields: checked when filled in (a placeholder is named
        # by relay_unfilled(), only for the mail commands, so the rest of
        # the kit keeps working while the user fills them in).
        if self.mail_from and not _UNFILLED.search(self.mail_from) and not _EMAIL.match(self.mail_from):
            out.append(("mail_from", "an e-mail address"))
        if self.relay_tls not in ("", "starttls", "tls"):
            out.append(("relay_tls", "starttls or tls"))
        if self.mail == "relay":
            if self.relay_host and not _UNFILLED.search(self.relay_host) and not (
                    _DOMAIN.match(self.relay_host) or _IPV4.match(self.relay_host)):
                out.append(("relay_host", "a lower-case host name"))
            if self.relay_user and not re.fullmatch(r"[^\s:]{1,255}", self.relay_user):
                out.append(("relay_user", "a login without spaces or ':'"))
        # The accounts service (spec 9.2 H2): a placeholder or nothing is
        # fine (the provider shows as not available, the backup refuses).
        if self.accounts not in ("off", "on"):
            out.append(("accounts", "off or on"))
        if self.google_client_id and not _UNFILLED.search(self.google_client_id) and not re.fullmatch(
                r"[A-Za-z0-9._-]{8,200}\.apps\.googleusercontent\.com", self.google_client_id):
            out.append(("google_client_id", "a Google OAuth client id (….apps.googleusercontent.com)"))
        if self.backup_age_recipient and not _UNFILLED.search(self.backup_age_recipient) and not _AGE.match(
                self.backup_age_recipient):
            out.append(("backup_age_recipient", "an age public key (age1…, 62 characters)"))
        out += imap_problems(self)
        return out

    def relay_unfilled(self) -> list:
        """The relay's machines.toml keys still missing or a placeholder
        (mail = "relay"); names only, never values."""
        if self.mail != "relay":
            return []
        return [k for k in ("relay_host", "relay_user", "mail_from")
                if not getattr(self, k) or _UNFILLED.search(getattr(self, k))]

    def relay_tls_mode(self) -> str:
        """starttls (587, the default) or tls (implicit TLS, 465)."""
        return self.relay_tls or ("tls" if self.relay_port == 465 else "starttls")

    def relayhost(self) -> str:
        return "[%s]:%d" % (self.relay_host, self.relay_port)

    # ---- outgoing mail (spec 9.2 Q2)
    def sender_domain(self) -> str:
        """The domain mail is sent from (envelope, From, HELO, DKIM d=):
        mail_domain, else the game domain."""
        return self.mail_domain or self.game_domain

    def zone(self) -> str:
        """The netcup DNS zone that holds the sender domain's records:
        dns_zone, else its last two labels."""
        return self.dns_zone or ".".join(self.sender_domain().split(".")[-2:])

    # ---- public URLs
    def https_url(self, domain: str) -> str:
        """https://DOMAIN, with :PORT when HTTPS is not on 443 outside."""
        return "https://%s%s" % (domain, "" if self.https_port == 443 else ":%d" % self.https_port)

    def domains(self) -> list:
        return [x for x in (self.game_domain, self.art_domain, self.files_domain) if x]

    def http3(self) -> bool:
        """HTTP/3 only when the public HTTPS port is 443 (Alt-Svc names the
        port the server listens on; a forwarded port would be wrong)."""
        return self.https_port == 443

    def setup_issue(self) -> str | None:
        import deploy_servers
        return deploy_servers.setup_issue(self.cfg)

    def secrets(self) -> list:
        return [s for s in (self.host, self.user, self.bootstrap_user, self.game_domain, self.art_domain,
                            self.files_domain, self.acme_email, self.public_host, self.mail_domain, self.relay_host,
                            self.relay_user, self.mail_from, self.google_client_id, self.imap_host, self.imap_user)
                if s and s != "root"]

    # ---- ssh
    def ssh_base(self, port: int | None = None, batch: bool = True) -> list:
        argv = [os.environ.get("OCW_DEPLOY_SSH", "ssh"), "-p", str(port or self.port),
                "-o", "IdentitiesOnly=yes", "-o", "UserKnownHostsFile=" + self.known_hosts,
                "-o", "StrictHostKeyChecking=yes", "-o", "ConnectTimeout=%d" % self.timeout,
                "-o", "ServerAliveInterval=15", "-o", "LogLevel=ERROR"]
        if batch:
            argv += ["-o", "BatchMode=yes"]
        if self.identity:
            argv[1:1] = ["-i", self.identity]
        return argv

    def target(self, user: str | None = None) -> str:
        return "%s@%s" % (user or self.user, self.host)


def _port(v, name) -> int:
    try:
        p = int(v)
    except (TypeError, ValueError):
        raise ConfigError("%s: not a port number" % name)
    if not 1 <= p <= 65535:
        raise ConfigError("%s: not a port number" % name)
    return p


def load(name: str, config_dir: Path | None = None) -> Deploy:
    import dashboard
    import deploy_servers
    cfg_dir = config_dir or Path(os.environ.get("OCW_DEPLOY_CONFIG") or dashboard.find_config_dir(REPO))
    p = cfg_dir / "machines.toml"
    if not p.is_file():
        raise ConfigError("%s missing (copy config/machines.example.toml)" % p)
    defaults, machines = dashboard.parse_machines(p.read_text(encoding="utf-8"))
    for m in machines:
        if m.get("name") == name:
            if not deploy_servers.is_deploy(m.get("roles")):
                raise ConfigError("%s is not a deploy server (roles has no \"deploy\")" % name)
            return Deploy(m, defaults, cfg_dir)
    raise ConfigError("no machine %r in machines.toml" % name)


def example(config_dir: Path = REPO / "config") -> Deploy:
    """The deploy entry of machines.example.toml (fake placeholders)."""
    import dashboard
    import deploy_servers
    defaults, machines = dashboard.parse_machines((config_dir / "machines.example.toml").read_text(encoding="utf-8"))
    for m in machines:
        if deploy_servers.is_deploy(m.get("roles")):
            return Deploy(m, defaults, config_dir)
    raise ConfigError("machines.example.toml has no deploy entry")


def masker(d: Deploy):
    import dashboard
    return dashboard.Masker(d.secrets(), [])


# --------------------------------------------------------------------------
# Rendering the kit (pure: unit-tested, validated with caddy in a container)
# --------------------------------------------------------------------------


# The global grid's files on files_domain /worlds/grid/ (spec 4.7.4 S-3e,
# publish-grid): what never changes under its name – a version's tiles,
# blocks, L1 / L2 tiles and the block manifests (named by their hash) – is
# cached for a year (immutable); latest, versions.json and the roots are
# revalidated on every read (a moved latest is seen at once; a root is
# small). The browser app at game_domain /ride/ is cross-origin isolated
# (COEP require-corp): it reads the tiles with CORS (range requests, the
# Range header allowed and Content-Range exposed) and CORP cross-origin.
# The JSON manifests are compressed (zstd / gzip, the site's encode; a
# 64 km square's manifest is about 1.9 MB raw); the binary files are not,
# so their ranges stay byte ranges of the file.
GRID_MOVING = ("/worlds/grid/latest", "/worlds/grid/versions.json", "/worlds/grid/*/root.json")
GRID_HIDDEN = ("/worlds/grid/.*", "/worlds/grid/*/.*", "/worlds/grid/objects/*", "*/.ocw-verified.json",
               "*/.rsync-partial/*")


def grid_files_route() -> list:
    return ["\t# The global grid (spec 4.7.4 S-3e, publish-grid): hashed files immutable for a year, latest,",
            "\t# versions.json and the roots revalidated; CORS and CORP for the browser app at /ride/.",
            "\t@gridhidden path %s" % " ".join(GRID_HIDDEN),
            "\trespond @gridhidden 404",
            "\t@gridpreflight {", "\t\tmethod OPTIONS", "\t\tpath /worlds/grid/*", "\t}",
            "\theader @gridpreflight {",
            "\t\tAccess-Control-Allow-Origin \"*\"",
            "\t\tAccess-Control-Allow-Methods \"GET, HEAD, OPTIONS\"",
            "\t\tAccess-Control-Allow-Headers \"Range, If-Range\"",
            "\t\tAccess-Control-Max-Age \"86400\"",
            "\t}",
            "\trespond @gridpreflight 204",
            "\t@grid path /worlds/grid/*",
            "\theader @grid {",
            "\t\tAccess-Control-Allow-Origin \"*\"",
            "\t\tAccess-Control-Expose-Headers \"Content-Range, Content-Length, Accept-Ranges, ETag\"",
            "\t\tCross-Origin-Resource-Policy cross-origin",
            "\t\tTiming-Allow-Origin \"*\"",
            "\t}",
            "\t@gridmoving path %s" % " ".join(GRID_MOVING),
            "\theader @gridmoving Cache-Control \"no-cache\"",
            "\t@gridlatest path /worlds/grid/latest",
            "\theader @gridlatest Content-Type \"text/plain; charset=utf-8\"",
            "\t@gridfixed {", "\t\tpath /worlds/grid/*", "\t\tnot path %s" % " ".join(GRID_MOVING), "\t}",
            "\theader @gridfixed Cache-Control \"public, max-age=31536000, immutable\""]


def caddyfile(d: Deploy) -> str:
    root = d.data_root
    log = lambda n: ("\tlog {\n\t\toutput file /var/log/caddy/%s.log {\n\t\t\troll_size 50MiB\n\t\t\troll_keep 5\n"  # noqa: E731
                     "\t\t}\n\t}\n" % n)
    dns = d.acme_challenge == "dns-netcup"
    protocols = "h1 h2 h3" if d.http3() else "h1 h2"
    out = ["# The OCW deploy server's sites (spec 11.6), rendered by scripts/deploy-server.sh",
           "# from config/machines.toml – do not edit here; change the entry and run bootstrap."]
    if dns:
        out += ["# Certificates: Let's Encrypt by the DNS challenge (acme.sh with netcup's API,",
                "# %s/ocw-acme; no inbound port needed): one certificate for all names in" % LIB,
                "# %s, renewed daily by ocw-acme.timer. Caddy only serves them – no" % CERT_DIR,
                "# port 80, no certificates of its own (auto_https off)."]
    else:
        out += ["# Certificates: Let's Encrypt for each name (HTTP-01 on port 80%s)."
                % (", TLS-ALPN on 443" if d.https_port == 443 else "; no TLS-ALPN: 443 is not reachable outside")]
    if d.https_port != 443:
        out += ["# The public reaches HTTPS on port %d (forwarded to 443 here): every public" % d.https_port,
                "# URL carries :%d; HTTP/3 is off (its Alt-Svc would name 443)." % d.https_port]
    out += ["{", "\temail %s" % d.acme_email]
    if dns:
        out += ["\tauto_https off"]
    elif d.https_port != 443:
        out += ["\tauto_https disable_redirects"]
    out += ["\tservers {", "\t\tprotocols %s" % protocols, "\t}", "}", ""]
    if dns:
        out += ["(ocw_tls) {", "\ttls %s/fullchain.pem %s/key.pem" % (CERT_DIR, CERT_DIR), "}", ""]
    elif d.https_port != 443:
        out += ["(ocw_tls) {", "\ttls {", "\t\tissuer acme {", "\t\t\tdisable_tlsalpn_challenge", "\t\t}", "\t}",
                "}", ""]
    tls = "\timport ocw_tls" if (dns or d.https_port != 443) else None

    def site(domain: str) -> list:
        return ["%s {" % (("https://%s:443" % domain) if dns else domain)] + ([tls] if tls else [])
    # The game domain: the home page at / and the game server's paths (join
    # info, stats, the status page at /status, voice signalling).
    out += ["# Game domain: the home page (spec 9.2 H1); join info, stats, the status page and",
            "# voice signalling (wss://) go to the game server's join endpoint."]
    out += site(d.game_domain) + game_site(d) + [game_log() + "}", ""]
    port = "" if d.https_port == 443 else ":%d" % d.https_port
    if d.art_domain:
        # The site loads its full-size pictures, videos and zips from
        # files_domain /art/ (OCW-ART ART-PROJECT 6.4); nothing else from
        # outside: no tracking, no third-party fonts or scripts.
        files_origin = ("https://%s%s" % (d.files_domain, port)) if d.files_domain else ""
        out += ["# The OCW Build Diary's site (pages, thumbnails, web copies); its files are on",
                "# files_domain /art/ (day zips, videos, gallery zips, every picture and video).",
                *site(d.art_domain),
                "\tencode zstd gzip",
                "\theader {", "\t\tX-Content-Type-Options nosniff", "\t\tReferrer-Policy strict-origin-when-cross-origin",
                "\t\tContent-Security-Policy \"default-src 'self'; img-src 'self' %s; media-src 'self' %s; "
                "font-src 'self'; frame-ancestors 'none'; base-uri 'self'; form-action 'none'\""
                % (files_origin, files_origin),
                "\t}",
                "\troot * %s/www/art/site" % root,
                "\t@pages path / *.html */",
                "\theader @pages Cache-Control \"public, max-age=300\"",
                "\t@media not path / *.html */",
                "\theader @media Cache-Control \"public, max-age=86400\"",
                "\tfile_server",
                log("art") + "}", ""]
    if d.files_domain:
        out += ["# Downloads: releases/vX.Y.Z/ and worlds/SET/ (versioned, long cache), the",
                "# latest.json / index.json pointers and every SHA256SUMS (always revalidated).",
                *site(d.files_domain),
                "\tencode zstd gzip",
                "\troot * %s/www/files" % root,
                "\t@pointers path */latest.json */index.json */SHA256SUMS",
                "\theader @pointers Cache-Control \"no-cache\"",
                "\t@versioned {", "\t\tpath /releases/* /worlds/*",
                "\t\tnot path */latest.json */index.json */SHA256SUMS /worlds/grid/*", "\t}",
                "\theader @versioned Cache-Control \"public, max-age=86400\"",
                *grid_files_route(),
                "\t# The art project's files (OCW-ART): a day; the indexes, MANIFEST.tsv and the",
                "\t# growing diary video 5 minutes, revalidated.",
                "\t@artfiles {", "\t\tpath /art/*",
                "\t\tnot path_regexp ^/art/(.*/)?(index\\.html|SHA256SUMS)?$",
                "\t\tnot path /art/MANIFEST.tsv /art/videos/ocw-build-diary.mp4", "\t}",
                "\theader @artfiles Cache-Control \"public, max-age=86400\"",
                "\t@artmoving path /art/MANIFEST.tsv /art/videos/ocw-build-diary.mp4",
                "\theader @artmoving Cache-Control \"public, max-age=300, must-revalidate\"",
                "\t@json path *.json",
                "\theader @json Access-Control-Allow-Origin \"*\"",
                "\theader X-Content-Type-Options nosniff",
                "\tfile_server browse",
                log("files") + "}", ""]
    return "\n".join(out)


# ---- the game domain (spec 9.2 H1): the home page and the game server's paths

HOME_DIR = "www/home"  # DATA_ROOT/www/home: the home page (home-sync)
# The join endpoint's own paths (services/server join_http: /join.json,
# /stats.json, the status page's /_ocw/ files) and LiveKit's signalling
# (/rtc…, /twirp/…), which the join endpoint passes on – exactly as before
# the home page took the root.
GAME_PATHS = ("/join.json", "/stats.json", "/_ocw/*", "/rtc", "/rtc/*", "/twirp/*")
HOME_CSP = ("default-src 'self'; img-src 'self'; style-src 'self'; script-src 'self'; connect-src 'self'; "
            "font-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'self'; form-action 'none'")


# ---- fonts (spec 3.2.7 *Brand font*): the headings' open fallback and the
# licensed brand font, at game_domain /fonts/ (DATA_ROOT/www/fonts).

FONTS_DIR = "www/fonts"
# The open fallback, from the repo (SIL OFL 1.1).
OPEN_FONTS = {"Oswald-Bold.ttf": REPO / "crates" / "ocw-render" / "assets" / "fonts" / "Oswald-Bold.ttf"}
# The brand font's files: made from the licensed Gobold Uplow on a build
# machine (scripts/brand-font.sh build) into deb's git-ignored
# config/fonts/brand/ – never in git, never on GitHub; only sent here.
BRAND_FONT_FILES = ("gobold-uplow.woff2", "gobold-uplow-italic.woff2", "gobold-uplow.otf")
# The browser app's mirror on GitHub Pages may fetch the fonts: CORS for its
# origin only (the font is then served by our server, not GitHub); the
# game domain's /ride/ (web_route) loads them from its own origin.
PREVIEW_ORIGIN = "https://newkit.github.io"
FONT_TYPES = (("woff2", "font/woff2"), ("otf", "font/otf"), ("ttf", "font/ttf"))


def brand_font_dir(d: Deploy) -> Path:
    """deb's private copy of the brand font's files (git-ignored config/)."""
    return Path(d.config_dir) / "fonts" / "brand"


def font_set(d: Deploy) -> dict:
    """name → local path of the fonts to serve: the open fallback always,
    the brand font's files where deb has them."""
    files = dict(OPEN_FONTS)
    for n in BRAND_FONT_FILES:
        p = brand_font_dir(d) / n
        if p.is_file():
            files[n] = p
    return files


def fonts_route(d: Deploy) -> list:
    """The game site's /fonts/ route (Caddy): DATA_ROOT/www/fonts with their
    types, a week's cache and CORS for the preview's origin only."""
    out = ["\t# Fonts (spec 3.2.7 *Brand font*): DATA_ROOT/www/fonts from fonts-sync – the headings'",
           "\t# open fallback and the licensed brand font (never in git); a week's cache; the",
           "\t# browser app's preview (GitHub Pages) may load them: CORS for its origin only.",
           "\thandle /fonts/* {",
           "\t\troot * %s/www" % d.data_root,
           "\t\theader {",
           "\t\t\tCache-Control \"public, max-age=604800\"",
           "\t\t\tX-Content-Type-Options nosniff",
           "\t\t\tVary Origin",
           "\t\t}"]
    for ext, mime in FONT_TYPES:
        out += ["\t\t@%s path *.%s" % (ext, ext), "\t\theader @%s Content-Type %s" % (ext, mime)]
    out += ["\t\t@preview header Origin %s" % PREVIEW_ORIGIN,
            "\t\theader @preview Access-Control-Allow-Origin %s" % PREVIEW_ORIGIN,
            "\t\t@hidden path /fonts/SHA256SUMS /fonts/.ocw-verified.json /fonts/.rsync-partial/*",
            "\t\trespond @hidden 404",
            "\t\tfile_server",
            "\t}"]
    return out


# ---- the browser app (spec 11.6 *Browser app*, 14 Phase 10 B8, 9.2 Q8 (a)):
# the assembled preview site (scripts/web-preview-site.py) at game_domain
# /ride/ – DATA_ROOT/www/ride, a link to www/ride-sites/ID (web-deploy; the
# one before as www/ride.prev, web-rollback). Its worlds are part of the
# site (/ride/worlds/, the preview-signed files byte for byte as on GitHub
# Pages), so their signatures stay valid.

WEB_LINK = "www/ride"  # the served link (DATA_ROOT/www/ride → ride-sites/ID)
WEB_SITES = "www/ride-sites"  # one folder per deployed site
WEB_KEEP = 3  # sites kept besides the current and the previous one
# Files of a site that are never served (the checksums, the verify cache,
# rsync's partial folder, the site's size list).
WEB_HIDDEN = ("/ride/SHA256SUMS", "/ride/.ocw-verified.json", "/ride/.rsync-partial/*", "/ride/site.txt")
# Types Caddy might not know (the rest by extension: .html, .js, .json, .png, .svg, .css).
WEB_TYPES = (("wasm", "application/wasm"), ("webmanifest", "application/manifest+json"),
             ("ocwpkg", "application/octet-stream"))


def web_route(d: Deploy) -> list:
    """The game site's /ride/ route (Caddy): the browser app with the
    headers make web-serve sends (scripts/web-serve.py: COOP same-origin,
    COEP require-corp, CORP same-origin – the page is cross-origin
    isolated), the wasm MIME type, range requests (file_server answers
    them: the worlds stream in parts), compressed text and wasm (zstd,
    gzip; the packages are not: octet-stream); the pages, scripts and
    modules revalidated on every load (their names carry no hash: a page
    and its module must come from the same deploy; unchanged files answer
    304), the worlds (versioned paths) kept a day; /ride → /ride/."""
    out = ["\t# Browser app (spec 11.6 *Browser app*, 14 Phase 10 B8): DATA_ROOT/www/ride (a link",
           "\t# to the deployed site, web-deploy); the headers of make web-serve (cross-origin",
           "\t# isolated), wasm's type, range requests for the worlds; all but the worlds revalidated.",
           "\tredir /ride /ride/ 308",
           "\thandle /ride/* {",
           "\t\troot * %s/www" % d.data_root,
           "\t\tencode zstd gzip",
           "\t\theader {",
           "\t\t\tCross-Origin-Opener-Policy same-origin",
           "\t\t\tCross-Origin-Embedder-Policy require-corp",
           "\t\t\tCross-Origin-Resource-Policy same-origin",
           "\t\t\tX-Content-Type-Options nosniff",
           "\t\t\tReferrer-Policy strict-origin-when-cross-origin",
           "\t\t}"]
    for ext, mime in WEB_TYPES:
        out += ["\t\t@%s path *.%s" % (ext, ext), "\t\theader @%s Content-Type %s" % (ext, mime)]
    out += ["\t\t@webworlds path /ride/worlds/*",
            "\t\theader @webworlds Cache-Control \"public, max-age=86400\"",
            "\t\t@webapp not path /ride/worlds/*",
            "\t\theader @webapp Cache-Control \"no-cache\"",
            "\t\t@hidden path %s" % " ".join(WEB_HIDDEN),
            "\t\trespond @hidden 404",
            "\t\tfile_server",
            "\t}"]
    return out


def caddy_route(d: Deploy) -> list:
    """What accounts-setup puts at the top of the server's game site
    (kit/ocw-caddy-route, replacing older copies): the fonts' route, the
    browser app's and the accounts' – the same lines and order as
    game_site renders."""
    return fonts_route(d) + web_route(d) + accounts_route(d)


def fonts_sync(d: Deploy, dry: bool = False) -> bool:
    """The fonts to DATA_ROOT/www/fonts (rsync --delete), checked there by
    their SHA256SUMS. Prints the names only, never a file's content."""
    files = font_set(d)
    brand = [n for n in files if n in BRAND_FONT_FILES]
    with tempfile.TemporaryDirectory(prefix="ocw-fonts-") as tmp:
        stage = Path(tmp) / "fonts"
        stage.mkdir()
        lines = []
        for n, src in sorted(files.items()):
            shutil.copyfile(src, stage / n)
            lines.append("%s  %s\n" % (hashlib.sha256((stage / n).read_bytes()).hexdigest(), n))
        (stage / "SHA256SUMS").write_text("".join(lines), encoding="utf-8")
        dest = "%s/%s" % (d.data_root, FONTS_DIR)
        if not dry:
            ssh(d, "mkdir -p %s" % shlex.quote(dest))
        rc = rsync(d, [str(stage) + "/"], FONTS_DIR, ["--delete", "--filter=P /.ocw-verified.json"], dry=dry)
    if dry:
        return rc == 0
    ok = rc == 0 and site(d, "verify", dest, "%s/SHA256SUMS" % dest, "--delete-bad", check=False).returncode == 0
    print("fonts: %d file(s) %s (brand font: %s)" % (
        len(files), "synced" if ok else "FAILED (run again)",
        ", ".join(brand) if brand else "none here – the pages use the open fallback; scripts/brand-font.sh build"))
    return ok


def cmd_fonts_sync(d: Deploy, a) -> int:
    usable(d)
    if not d.game_domain:
        print("%s has no game_domain: no /fonts/" % d.name, file=sys.stderr)
        return 2
    return 0 if fonts_sync(d, a.dry_run) else 1


def game_site(d: Deploy) -> list:
    """The game domain's routes: the game server's paths and every
    WebSocket upgrade (voice) → 127.0.0.1:8080 as before; /status → the
    status page (the join endpoint's /); everything else → the home page's
    files (DATA_ROOT/www/home; /imprint → imprint.html). /id/* is the
    accounts service's (H2), first, before the catch-all home page
    (accounts_route; the same place kit/ocw-caddy-route puts it), after
    the fonts (fonts_route, spec 3.2.7 *Brand font*) and the browser app
    at /ride/ (web_route, spec 11.6 *Browser app*)."""
    return caddy_route(d) + [
        "\t@game path %s" % " ".join(GAME_PATHS),
        "\thandle @game {", "\t\treverse_proxy 127.0.0.1:8080", "\t}",
        "\t@upgrade header Upgrade *",
        "\thandle @upgrade {", "\t\treverse_proxy 127.0.0.1:8080", "\t}",
        "\thandle /status {", "\t\trewrite * /", "\t\treverse_proxy 127.0.0.1:8080", "\t}",
        "\thandle {",
        "\t\troot * %s/%s" % (d.data_root, HOME_DIR),
        "\t\tencode zstd gzip",
        "\t\theader {",
        "\t\t\tContent-Security-Policy \"%s\"" % HOME_CSP,
        "\t\t\tReferrer-Policy strict-origin-when-cross-origin",
        "\t\t\tX-Content-Type-Options nosniff",
        "\t\t\tPermissions-Policy \"camera=(), microphone=(), geolocation=()\"",
        "\t\t}",
        "\t\t@pages not path /media/*",
        "\t\theader @pages Cache-Control \"public, max-age=300\"",
        "\t\t@media path /media/*",
        "\t\theader @media Cache-Control \"public, max-age=86400\"",
        "\t\t@hidden path *.tmpl.html /SHA256SUMS /.ocw-verified.json /.rsync-partial/*",
        "\t\trespond @hidden 404",
        "\t\ttry_files {path} {path}.html",
        "\t\tfile_server",
        "\t}",
    ]


def game_log() -> str:
    """The game domain's access log, with the client address masked (IPv4
    /24, IPv6 /48) and LiveKit's access_token left out of the URI."""
    return ("\tlog {\n\t\toutput file /var/log/caddy/game.log {\n\t\t\troll_size 50MiB\n\t\t\troll_keep 5\n\t\t}\n"
            "\t\tformat filter {\n\t\t\twrap json\n\t\t\tfields {\n"
            "\t\t\t\trequest>remote_ip ip_mask {\n\t\t\t\t\tipv4 24\n\t\t\t\t\tipv6 48\n\t\t\t\t}\n"
            "\t\t\t\trequest>client_ip ip_mask {\n\t\t\t\t\tipv4 24\n\t\t\t\t\tipv6 48\n\t\t\t\t}\n"
            "\t\t\t\trequest>uri query {\n\t\t\t\t\tdelete access_token\n\t\t\t\t}\n"
            "\t\t\t}\n\t\t}\n\t}\n")


def _env_file(pairs: list) -> str:
    return "".join('%s="%s"\n' % (k, v) for k, v in pairs)


def site_env(d: Deploy, old_ports: list) -> str:
    head = ("# The OCW deploy server's settings (spec 11.6), rendered by scripts/deploy-server.sh\n"
            "# from config/machines.toml; no secrets (those are in /etc/ocw/secrets.env).\n")
    return head + _env_file([
        ("OCW_DATA_ROOT", d.data_root), ("OCW_SERVICE_USER", d.service_user), ("OCW_DEPLOY_USER", d.user),
        ("OCW_SSH_PORT", str(d.ssh_listen_port)),
        ("OCW_SSH_OLD_PORTS", " ".join(str(p) for p in old_ports if p != d.ssh_listen_port)),
        ("OCW_GAME_DOMAIN", d.game_domain), ("OCW_ART_DOMAIN", d.art_domain), ("OCW_FILES_DOMAIN", d.files_domain),
        ("OCW_VOICE", d.voice), ("OCW_PUBLIC_HTTPS_PORT", str(d.https_port)), ("OCW_ACME_CHALLENGE", d.acme_challenge),
        ("OCW_ACME_EMAIL", d.acme_email), ("OCW_CERT_DIR", CERT_DIR),
        ("OCW_ACME_SH_VERSION", ACME_SH_VERSION), ("OCW_ACME_SH_SHA256", ACME_SH_SHA256)])


SECRETS_ENV = """# Secrets of the OCW deploy server (spec 11.6): only on this machine
# (root:SERVICE 0640), never in git, never printed or copied off it. Set one
# with `scripts/deploy-server.sh set-secret MACHINE NAME` (reads the value
# without echo); the game server gets them by its environment.
#
# Live aircraft (spec 18J Q12): the adsb.lol API key for the game server's
# requests. Default: none (the free rate). Text; the real one comes from
# adsb.lol's API page.
# OCW_ADSB_LOL_KEY=00000000-placeholder-0000
#
# Voice with the separate livekit.service (machines.toml voice = "livekit"):
# the API key and secret shared by livekit-server and ocw-server. Default:
# none (voice = "bundled": the game server's own voice server makes fresh
# keys at every start). Text, the secret at least 32 characters.
# OCW_LIVEKIT_API_KEY=APIplaceholderKey
# OCW_LIVEKIT_API_SECRET=placeholder-secret-of-32-characters-x
#
# The netcup DNS API for Let's Encrypt's DNS challenge (machines.toml
# acme_challenge = "dns-netcup") is not here: it is in /etc/ocw/acme.env
# (root only, 0600), which only ocw-acme reads. Nor are the accounts
# service's (OCW_GOOGLE_CLIENT_SECRET): they are in
# /etc/ocw/accounts-secrets.env (root only, 0600; spec 9.2 H2).
"""

ACME_ENV = """# netcup's DNS API for Let's Encrypt's DNS challenge (spec 11.6; machines.toml
# acme_challenge = "dns-netcup"): only on this machine, root:root 0600, read
# only by /usr/local/lib/ocw/ocw-acme (acme.sh's dns_netcup). Never in git,
# never printed. Set with `scripts/deploy-server.sh set-secret MACHINE NAME`
# or `set-secret MACHINE --from-config` (deb's config/secrets.toml [netcup]).
# Default: none – no certificate, and Caddy stays stopped (nothing is served
# on 443 without a valid certificate).
#
# The API key from netcup's CCP (Master Data -> API). A 64-character key is
# the new REST API's (api.netcup.com; enough alone, but only for domains whose
# DNS netcup's REST API manages – CloudDNS); a 50-character key is the legacy
# CCP API's and needs NC_Apipw and NC_CID too. Text.
# NC_Apikey='placeholderplaceholderplaceholderplaceholderplaceholder0000'
# The legacy CCP API's password (one per account, from the CCP). Text.
# NC_Apipw='placeholder-password'
# The netcup customer number (legacy CCP API). Digits.
# NC_CID='123456'
# A legacy CCP API key for domains the REST API cannot manage (not on
# CloudDNS) while NC_Apikey holds a REST key; needs NC_Apipw and NC_CID. Text.
# NC_Apikey_Legacy='placeholderplaceholderplaceholderplaceholderplace'
"""


def server_env(d: Deploy) -> str:
    return ("# The game server's session on the OCW deploy server (spec 11.6). Written once by\n"
            "# bootstrap, then by scripts/deploy-server.sh (deploy-world --use); changes\n"
            "# apply at the next restart of ocw-server.\n"
            "#\n"
            "# The world package the session rides, a file in DATA_ROOT/worlds/live.\n"
            "# Default liechtenstein.ocwpkg.\n"
            "OCW_WORLD=%s\n"
            "# More ocw-server options (`ocw-server --help`). Default:\n"
            "# 10 server bots and the Echo rider. With the accounts service on this\n"
            "# machine (accounts = on) the kit adds --auth-issuer and --auth-jwks-url:\n"
            "# signed-in riders ride under their account name (spec 9.2 H3).\n"
            "OCW_SERVER_ARGS=%s\n"
            "# A route of the world package to ride instead of a free ride (its exact\n"
            "# name, spaces allowed). Default: none (a free ride).\n"
            "%s\n"
            "# The public IPv4 riders reach for UDP (join link, voice media). Default:\n"
            "# the game domain's A record.\n"
            "%s\n"
            "# The voice URL riders from the internet get. Default wss://GAME_DOMAIN\n"
            "# (Caddy's TLS), with :PORT when public_https_port is not 443; \"\" keeps\n"
            "# ws://ADDRESS:7880 for everyone.\n"
            "# OCW_VOICE_PUBLIC_URL=wss://play.example.org\n"
            "# Log level of the game server. Default info.\n"
            "# RUST_LOG=info\n") % (d.world, game_server_args(d),
                                     ('OCW_ROUTE="%s"' % d.route) if d.route
                                     else '# OCW_ROUTE="Puerto de la Cruz - Teide"',
                                     ("OCW_PUBLIC_HOST=%s" % d.public_host) if d.public_host
                                     else "# OCW_PUBLIC_HOST=203.0.113.10")


def units(d: Deploy) -> dict:
    root, svc = d.data_root, d.service_user
    u = {}
    u["ocw-server.service"] = f"""# Open Cycling World game server (spec 11.6; deploy/server). Rendered by
# scripts/deploy-server.sh bootstrap. The binary is DATA_ROOT/server/current
# (scripts/deploy-server.sh deploy / rollback); never built here.
[Unit]
Description=Open Cycling World game server
After=network-online.target{" livekit.service" if d.voice == "livekit" else ""}
Wants=network-online.target

[Service]
Type=simple
User={svc}
Group={svc}
EnvironmentFile=/etc/ocw/site.env
EnvironmentFile=-{root}/config/server.env
EnvironmentFile=-/etc/ocw/secrets.env
ExecStart={LIB}/ocw-start
WorkingDirectory={root}/home
Restart=always
RestartSec=5
KillSignal=SIGINT
TimeoutStopSec=15
LimitNOFILE=65536
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictSUIDSGID=yes
LockPersonality=yes
ReadWritePaths={root}/tls {root}/home {root}/state

[Install]
WantedBy=multi-user.target
"""
    u["ocw-health.service"] = f"""# The deploy server's health report (DATA_ROOT/state/health.json; spec 11.6).
[Unit]
Description=OCW deploy server health report

[Service]
Type=oneshot
User={svc}
Group={svc}
Environment=OCW_SITE_ENV=/etc/ocw/site.env
ExecStart=/usr/bin/python3 {LIB}/ocw-health
"""
    u["ocw-health.timer"] = """[Unit]
Description=OCW deploy server health report every 5 minutes

[Timer]
OnBootSec=2min
OnUnitActiveSec=5min

[Install]
WantedBy=timers.target
"""
    u["ocw-backup.service"] = f"""# Daily backup of what cannot be made again (spec 11.6; {LIB}/ocw-backup).
[Unit]
Description=OCW deploy server backup

[Service]
Type=oneshot
ExecStart={LIB}/ocw-backup
"""
    u["ocw-backup.timer"] = """[Unit]
Description=OCW deploy server backup, daily

[Timer]
OnCalendar=*-*-* 03:30:00
RandomizedDelaySec=15min
Persistent=true

[Install]
WantedBy=timers.target
"""
    if d.acme_challenge == "dns-netcup":
        # Caddy only serves the certificate ocw-acme gets: it does not start
        # (nothing on 443) until the certificate is there, and runs without
        # --environ (that would print its environment to the journal).
        u["caddy.service.d/ocw.conf"] = f"""# OCW deploy server (spec 11.6; machines.toml acme_challenge = "dns-netcup"):
# Caddy serves the certificate of {LIB}/ocw-acme and starts only once it exists.
[Service]
ExecStartPre={LIB}/ocw-acme ready
ExecStart=
ExecStart=/usr/bin/caddy run --config /etc/caddy/Caddyfile --adapter caddyfile
ExecReload=
ExecReload=/usr/bin/caddy reload --config /etc/caddy/Caddyfile --adapter caddyfile --force
"""
        u["ocw-acme.service"] = f"""# Let's Encrypt by the DNS challenge (acme.sh with netcup's API; spec 11.6):
# renews the certificate of the deploy server's domains when it is due and
# reloads Caddy. The first one: scripts/deploy-server.sh certs MACHINE.
[Unit]
Description=OCW deploy server certificate renewal (acme.sh, DNS challenge)
After=network-online.target
Wants=network-online.target

[Service]
Type=oneshot
ExecStart={LIB}/ocw-acme renew
"""
        u["ocw-acme.timer"] = """[Unit]
Description=OCW deploy server certificate renewal, daily

[Timer]
OnCalendar=*-*-* 04:20:00
RandomizedDelaySec=1h
Persistent=true

[Install]
WantedBy=timers.target
"""
    if d.voice == "livekit":
        u["livekit.service"] = f"""# LiveKit voice server of its own (machines.toml voice = "livekit"; spec 11.6 Q2):
# its keys from /etc/ocw/secrets.env, the binary from the server bundle.
[Unit]
Description=LiveKit voice server for OCW
After=network-online.target
Wants=network-online.target

[Service]
User={svc}
Group={svc}
EnvironmentFile=/etc/ocw/site.env
EnvironmentFile=/etc/ocw/secrets.env
# The keys reach livekit-server by its environment (LIVEKIT_KEYS), never
# on a command line ({LIB}/ocw-livekit).
ExecStart={LIB}/ocw-livekit
Restart=always
RestartSec=5
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes

[Install]
WantedBy=multi-user.target
"""
    return u


def livekit_yaml(d: Deploy) -> str:
    """The separate LiveKit's config (voice = "livekit"; spec 11.6 Q2 (b)):
    the bundled one's settings (services/server/src/voice/launcher.rs
    config_yaml) – the public address for media when public_host is given
    (else STUN), the LAN address too, no TURN, rooms kept 5 min when empty."""
    rtc = (('  use_external_ip: false\n  node_ip: "%s"\n' % d.public_host) if d.public_host
           else "  use_external_ip: true\n")
    return ("# LiveKit for OCW (machines.toml voice = \"livekit\"; spec 11.6 Q2 (b)), rendered by\n"
            "# scripts/deploy-server.sh. Keys: OCW_LIVEKIT_API_KEY / _SECRET of /etc/ocw/secrets.env\n"
            "# (LIVEKIT_KEYS, set by /usr/local/lib/ocw/ocw-livekit). Signalling on 7880 (behind\n"
            "# Caddy as wss://GAME_DOMAIN through the join endpoint), ICE TCP 7881, media UDP 7882.\n"
            "port: 7880\nrtc:\n  tcp_port: 7881\n  udp_port: 7882\n" + rtc +
            "  advertise_internal_ip: true\nturn:\n  enabled: false\nroom:\n  empty_timeout: 300\n"
            "logging:\n  level: info\n")


def other_files(d: Deploy, ssh_ports: list) -> dict:
    root, svc, dep = d.data_root, d.service_user, d.user
    reboot = d.auto_reboot != "false"
    f = {}
    f["/etc/fail2ban/jail.d/ocw.conf"] = (
        "# fail2ban for the OCW deploy server (spec 11.6): SSH logins from the journal.\n"
        "[DEFAULT]\nbackend = systemd\nbanaction = nftables-multiport\nbanaction_allports = nftables-allports\n\n"
        "[sshd]\nenabled = true\nport = %s\nmaxretry = 5\nfindtime = 10m\nbantime = 1h\n"
        % ",".join(str(p) for p in ssh_ports))
    f["/etc/apt/apt.conf.d/20auto-upgrades"] = (
        "// Unattended upgrades (OCW deploy server, spec 11.6): lists and security updates daily.\n"
        "APT::Periodic::Update-Package-Lists \"1\";\nAPT::Periodic::Unattended-Upgrade \"1\";\n"
        "APT::Periodic::AutocleanInterval \"7\";\n")
    f["/etc/apt/apt.conf.d/52ocw-unattended-upgrades"] = (
        "// OCW deploy server (spec 11.6 Q6): reboot after an upgrade that needs it\n"
        "// (machines.toml auto_reboot: \"false\" or a time HH:MM).\n"
        "Unattended-Upgrade::Automatic-Reboot \"%s\";\n%s"
        "Unattended-Upgrade::Remove-Unused-Dependencies \"true\";\n"
        % ("true" if reboot else "false",
           ("Unattended-Upgrade::Automatic-Reboot-Time \"%s\";\n" % d.auto_reboot) if reboot else ""))
    f["/etc/sysctl.d/60-ocw-voice.conf"] = (
        "# OCW deploy server (spec 11.6): UDP buffers for the voice server's media on\n"
        "# UDP 7882 (LiveKit warns below 5 MB: \"UDP receive buffer is too small\").\n"
        "net.core.rmem_max = 5000000\nnet.core.wmem_max = 5000000\n")
    f["/etc/systemd/journald.conf.d/ocw.conf"] = (
        "# OCW deploy server (spec 11.6): the journal keeps at most 1 GB, a month.\n"
        "[Journal]\nSystemMaxUse=1G\nMaxRetentionSec=1month\n")
    f["/etc/logrotate.d/ocw"] = (
        "# OCW deploy server (spec 11.6): the voice server's and other log files in the\n"
        "# service user's home (the game server itself logs to the journal; Caddy rolls its own).\n"
        "%s/home/*.log %s/home/*/*.log {\n\tweekly\n\trotate 8\n\tcompress\n\tdelaycompress\n\tmissingok\n"
        "\tnotifempty\n\tcopytruncate\n\tsu %s %s\n}\n" % (root, root, svc, svc))
    f["/etc/sudoers.d/ocw-deploy"] = (
        "# The deploy user may restart the kit's services and set secrets, nothing else\n"
        "# (OCW deploy server, spec 11.6; scripts/deploy-server.sh).\n"
        "%s ALL=(root) NOPASSWD: /usr/bin/systemctl restart ocw-server, /usr/bin/systemctl start ocw-server, "
        "/usr/bin/systemctl stop ocw-server, /usr/bin/systemctl restart livekit, /usr/bin/systemctl reload caddy, "
        "/usr/bin/systemctl start ocw-backup.service, /usr/bin/systemctl start ocw-health.service, %s/ocw-secret%s\n"
        % (dep, LIB, ((", /usr/bin/systemctl restart caddy, %s/ocw-acme" % LIB) if d.acme_challenge == "dns-netcup"
                      else "") + ((", %s/ocw-mail" % LIB) if d.mail in ("send", "relay") else "")))
    return f


def nftables_in(d: Deploy) -> str:
    """The firewall template with the web ports filled in (bootstrap.sh fills
    in @SSH_PORTS@): 80 only for the HTTP challenge, UDP 443 only with HTTP/3."""
    tcp = "443" if d.acme_challenge == "dns-netcup" else "80, 443"
    udp = "\t\tudp dport 443 accept" if d.http3() else "\t\t# no HTTP/3 (public HTTPS is not on 443): UDP 443 stays closed"
    return (KIT / "nftables.conf.in").read_text(encoding="utf-8").replace("@WEB_TCP@", tcp).replace("@WEB_UDP@", udp)


def render(d: Deploy, out: Path, old_ports: list | None = None, pubkey: str | None = None) -> list:
    """Writes the kit for bootstrap.sh into `out`: bootstrap.sh, site.env,
    nftables.conf.in, files/<absolute path> and files.list. Returns the
    files.list lines."""
    bad = d.problems()
    if bad:
        raise ConfigError("machines.toml entry %s: %s" % (d.name, "; ".join("%s %s" % p for p in bad)))
    # With ssh_listen_port given, sshd stays where it is: no old ports. Else
    # the port we reached it on stays open until close-old-ports.
    old_ports = [] if d.fixed_sshd else [p for p in (old_ports or []) if p != d.ssh_listen_port]
    ssh_ports = [d.ssh_listen_port] + old_ports
    out.mkdir(parents=True, exist_ok=True)
    shutil.copy(HERE / "bootstrap.sh", out / "bootstrap.sh")
    (out / "nftables.conf.in").write_text(nftables_in(d), encoding="utf-8")
    env = site_env(d, old_ports)
    (out / "site.env").write_text(env, encoding="utf-8")
    if pubkey:
        (out / "deploy.pub").write_text(pubkey.strip() + "\n", encoding="utf-8")
    entries = []  # (path, content, mode, owner, group, keep)
    entries.append(("/etc/ocw/site.env", env, "0644", "root", "root", False))
    entries.append(("/etc/ocw/secrets.env", SECRETS_ENV.replace("SERVICE", d.service_user), "0640", "root",
                    d.service_user, True))
    entries.append((d.data_root + "/config/server.env", server_env(d), "0644", d.user, d.user, True))
    if d.acme_challenge == "dns-netcup":
        entries.append(("/etc/ocw/acme.env", ACME_ENV, "0600", "root", "root", True))
    for name in ("ocw-start", "ocw-backup", "ocw-health", "ocw-secret") + (
            ("ocw-acme",) if d.acme_challenge == "dns-netcup" else ()) + (
            ("ocw-livekit",) if d.voice == "livekit" else ()):
        entries.append(("%s/%s" % (LIB, name), (KIT / name).read_text(encoding="utf-8"), "0755", "root", "root", False))
    for name, text in units(d).items():
        entries.append(("/etc/systemd/system/" + name, text, "0644", "root", "root", False))
    if d.voice == "livekit":
        entries.append(("/etc/ocw/livekit.yaml", livekit_yaml(d), "0644", "root", "root", False))
    entries.append(("/etc/caddy/Caddyfile", caddyfile(d), "0644", "root", "root", False))
    for path, text in other_files(d, ssh_ports).items():
        entries.append((path, text, "0440" if path.startswith("/etc/sudoers.d/") else "0644", "root", "root", False))
    lines = []
    for path, text, mode, owner, group, keep in entries:
        dst = out / "files" / path.lstrip("/")
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_text(text, encoding="utf-8")
        lines.append("%s %s %s %s%s" % (path, mode, owner, group, " keep" if keep else ""))
    (out / "files.list").write_text("\n".join(lines) + "\n", encoding="utf-8")
    return lines


# --------------------------------------------------------------------------
# Outgoing mail (mail = "send" / "relay"; spec 9.2 H4): rendered for mail-setup.sh
# --------------------------------------------------------------------------

MAIL_ENV_HEAD = """# Outgoing mail of the OCW deploy server (spec 9.2 H4), rendered by
# scripts/deploy-server.sh mail-setup from machines.toml (mail = "send" / "relay").
# No secrets: the DKIM private key is only in /etc/opendkim/keys/, the relay's
# login only in /etc/postfix/sasl_passwd (root 0600).
"""
SASL_PASSWD = "/etc/postfix/sasl_passwd"
SENDER_CANONICAL = "/etc/postfix/ocw-sender-canonical"


def mail_from(d: Deploy) -> str:
    """The sender (envelope and header From): mail_from, else
    noreply@SENDER_DOMAIN. Through a relay it is usually the relay's
    mailbox (relays refuse other senders)."""
    return d.mail_from or "noreply@%s" % d.sender_domain()


def mail_env(d: Deploy) -> str:
    pairs = [("OCW_MAIL", d.mail), ("OCW_MAIL_DOMAIN", d.sender_domain()),
             ("OCW_DKIM_SELECTOR", d.dkim_selector), ("OCW_MAIL_FROM", mail_from(d))]
    if d.mail == "relay":
        pairs.append(("OCW_MAIL_RELAY", d.relayhost()))
    pairs += imap_env_pairs(d)
    return MAIL_ENV_HEAD + _env_file(pairs)


def postconf(d: Deploy) -> list:
    """Postfix's main.cf settings (NAME, VALUE): send only, nothing but the
    loopback interface, the sender domain as host name and HELO, IPv4 only
    (the SPF record names the domain's A record), opportunistic TLS out,
    every mail through the DKIM milter (none leaves unsigned: tempfail).
    mail = "relay": relay_postconf() instead."""
    if d.mail == "relay":
        return relay_postconf(d)
    dom = d.sender_domain()
    return [
        ("myhostname", dom), ("myorigin", "$myhostname"), ("mydestination", "$myhostname, localhost"),
        ("inet_interfaces", "loopback-only"), ("inet_protocols", "ipv4"),
        ("mynetworks", "127.0.0.0/8"), ("relayhost", ""), ("relay_domains", ""),
        ("default_transport", "smtp"), ("relay_transport", "smtp"),
        ("smtpd_relay_restrictions", "permit_mynetworks, reject_unauth_destination"),
        ("smtp_helo_name", "$myhostname"),
        ("smtp_tls_security_level", "may"), ("smtp_tls_CAfile", "/etc/ssl/certs/ca-certificates.crt"),
        ("smtp_tls_loglevel", "1"),
        ("smtpd_milters", "inet:127.0.0.1:8891"), ("non_smtpd_milters", "$smtpd_milters"),
        ("milter_default_action", "tempfail"), ("milter_protocol", "6"),
        ("disable_vrfy_command", "yes"), ("message_size_limit", "10240000"),
        # What mail = "relay" sets, back to direct sending.
        ("smtp_sasl_auth_enable", "no"), ("smtp_tls_wrappermode", "no"), ("sender_canonical_maps", ""),
    ]


def relay_postconf(d: Deploy) -> list:
    """mail = "relay" (spec 9.2 H4): every mail goes to the relay (the
    sender domain's own mail service) on relay_port, logged in with SASL
    (the login only in /etc/postfix/sasl_passwd), TLS required – STARTTLS on
    587 or implicit TLS on 465 (wrapper mode) – and the relay's certificate
    verified against its host name (`secure`; relay_tls_verify = false:
    `encrypt`, encrypted but unverified). Envelope and header sender are
    rewritten to mail_from (relays accept only their mailbox's address).
    No DKIM milter: the relay signs for its domain, and our d= signature
    would not align with that From. Still loopback only, IPv4, no relaying
    for others."""
    dom = d.sender_domain()
    wrap = d.relay_tls_mode() == "tls"
    return [
        ("myhostname", dom), ("myorigin", "$myhostname"), ("mydestination", "$myhostname, localhost"),
        ("inet_interfaces", "loopback-only"), ("inet_protocols", "ipv4"),
        ("mynetworks", "127.0.0.0/8"), ("relayhost", d.relayhost()), ("relay_domains", ""),
        ("default_transport", "smtp"), ("relay_transport", "smtp"),
        ("smtpd_relay_restrictions", "permit_mynetworks, reject_unauth_destination"),
        ("smtp_helo_name", "$myhostname"),
        ("smtp_sasl_auth_enable", "yes"), ("smtp_sasl_password_maps", "hash:" + SASL_PASSWD),
        ("smtp_sasl_security_options", "noanonymous"), ("smtp_sasl_tls_security_options", "noanonymous"),
        ("smtp_tls_security_level", "secure" if d.relay_tls_verify else "encrypt"),
        ("smtp_tls_wrappermode", "yes" if wrap else "no"),
        ("smtp_tls_CAfile", "/etc/ssl/certs/ca-certificates.crt"), ("smtp_tls_loglevel", "1"),
        ("sender_canonical_maps", "regexp:" + SENDER_CANONICAL),
        ("sender_canonical_classes", "envelope_sender, header_sender"),
        ("smtpd_milters", ""), ("non_smtpd_milters", ""),
        ("disable_vrfy_command", "yes"), ("message_size_limit", "10240000"),
    ]


def sender_canonical(d: Deploy) -> str:
    """Every non-empty sender becomes mail_from (bounces' empty sender stays)."""
    return ("# The OCW deploy server's sender for the mail relay (spec 9.2 H4), rendered by\n"
            "# scripts/deploy-server.sh mail-setup: envelope and header From = mail_from.\n"
            "/^.+$/ %s\n" % mail_from(d))


def sasl_line(d: Deploy, password: str) -> str:
    """/etc/postfix/sasl_passwd's one line (secret: only ever written to a
    0600 file, never printed)."""
    if not password or "\n" in password or "\r" in password:
        raise ConfigError("the relay password is empty or has a line break")
    return "%s %s:%s\n" % (d.relayhost(), d.relay_user, password)


def relay_password(config_dir: Path) -> str:
    """deb's config/secrets.toml [mail_relay] password ("" when missing);
    ConfigError while it is still the example's placeholder."""
    p = config_dir / "secrets.toml"
    sec_name, key = RELAY_SECRET
    if not p.is_file():
        raise ConfigError("%s missing – fill in [%s] %s there (its example: config/secrets.example.toml)"
                          % (p, sec_name, key))
    text = p.read_text(encoding="utf-8")
    try:
        import tomllib
        v = (tomllib.loads(text).get(sec_name) or {}).get(key) or ""
    except ImportError:  # Python < 3.11: the plain `key = "value"` lines of the section
        v, here = "", False
        for line in text.splitlines():
            line = line.strip()
            if line.startswith("["):
                here = line == "[%s]" % sec_name
            m = re.match(r'^%s\s*=\s*"([^"]*)"\s*(?:#.*)?$' % key, line) if here else None
            if m:
                v = m.group(1)
    v = str(v)
    if not v.strip() or _UNFILLED.search(v):
        raise ConfigError("the mail relay's password is not filled in: fill in [%s] %s in %s"
                          % (sec_name, key, p))
    return v


# Google's OAuth client for the accounts service (spec 9.2 H2): deb's
# config/secrets.toml [google_oauth] client_id / client_secret (user,
# 2026-11-30). The id goes into /etc/ocw/accounts.toml (it wins over the
# machines.toml entry's google_client_id), the secret only on ssh's stdin into
# /etc/ocw/accounts-secrets.env (root 0600) – never an argument, never printed.
GOOGLE_OAUTH_SECTION = "google_oauth"
GOOGLE_CLIENT_ID_RE = re.compile(r"[A-Za-z0-9._-]{8,200}\.apps\.googleusercontent\.com")
# ocw-secret's character set for OCW_* values (sourced by systemd).
_SECRET_CHARS = re.compile(r"[A-Za-z0-9._:+/=-]{1,500}")


def secrets_section(config_dir: Path, sec_name: str) -> dict:
    """One section of deb's config/secrets.toml ({} when the file or the
    section is missing; values never printed)."""
    p = config_dir / "secrets.toml"
    if not p.is_file():
        return {}
    text = p.read_text(encoding="utf-8")
    try:
        import tomllib
        sec = tomllib.loads(text).get(sec_name) or {}
    except ImportError:  # Python < 3.11: the plain `key = "value"` lines of the section
        sec, here = {}, False
        for line in text.splitlines():
            line = line.strip()
            if line.startswith("["):
                here = line == "[%s]" % sec_name
            m = re.match(r'^([A-Za-z_]+)\s*=\s*"([^"]*)"\s*(?:#.*)?$', line) if here else None
            if m:
                sec[m.group(1)] = m.group(2)
    return sec if isinstance(sec, dict) else {}


def google_oauth(config_dir: Path) -> tuple:
    """(client_id, client_secret) from config/secrets.toml [google_oauth]:
    "" for a value missing or still a placeholder (CHANGE-ME) – Google then
    stays "not available yet", nothing fails. ConfigError (naming the key,
    never the value) for a filled-in value of the wrong form."""
    sec = secrets_section(config_dir, GOOGLE_OAUTH_SECTION)
    out = []
    for key in ("client_id", "client_secret"):
        v = str(sec.get(key) or "").strip()
        if not v or _UNFILLED.search(v):
            v = ""
        elif key == "client_id" and not GOOGLE_CLIENT_ID_RE.fullmatch(v):
            raise ConfigError("%s [%s] client_id is not a Google OAuth client id (….apps.googleusercontent.com)"
                              % (config_dir / "secrets.toml", GOOGLE_OAUTH_SECTION))
        elif key == "client_secret" and not _SECRET_CHARS.fullmatch(v):
            raise ConfigError("%s [%s] client_secret has characters outside A-Z a-z 0-9 . _ : + / = -"
                              % (config_dir / "secrets.toml", GOOGLE_OAUTH_SECTION))
        out.append(v)
    return tuple(out)


def google_client_id(d: Deploy) -> str:
    """The client id for accounts.toml: secrets.toml [google_oauth] client_id,
    else the entry's google_client_id; "" while neither is filled in."""
    cid = google_oauth(d.config_dir)[0]
    if cid:
        return cid
    return d.google_client_id if d.google_client_id and not _UNFILLED.search(d.google_client_id) else ""


def opendkim_conf(d: Deploy) -> str:
    dom, sel = d.sender_domain(), d.dkim_selector
    return f"""# OpenDKIM for the OCW deploy server (spec 9.2 Q2), rendered by
# scripts/deploy-server.sh mail-setup – change machines.toml and run it again.
# Signs every mail Postfix sends as {dom} (selector {sel}); verifies nothing.
Syslog                  yes
SyslogSuccess           yes
Mode                    s
Domain                  {dom}
Selector                {sel}
KeyFile                 /etc/opendkim/keys/{dom}/{sel}.private
Canonicalization        relaxed/simple
SignatureAlgorithm      rsa-sha256
OversignHeaders         From
UserID                  opendkim
UMask                   007
# The milter on the loopback interface only (Postfix's smtpd_milters).
Socket                  inet:8891@127.0.0.1
PidFile                 /run/opendkim/opendkim.pid
TrustAnchorFile         /usr/share/dns/root.key
"""


def render_mail(d: Deploy, out: Path) -> list:
    """The mail kit for mail-setup.sh in `out`: the script, mail.env,
    postconf.list, files/<path>, files.list (PATH MODE OWNER GROUP)."""
    bad = d.problems()
    if bad:
        raise ConfigError("machines.toml entry %s: %s" % (d.name, "; ".join("%s %s" % p for p in bad)))
    if d.mail not in ("send", "relay"):
        raise ConfigError("%s: mail is %r in machines.toml – set mail = \"send\" or \"relay\" first"
                          % (d.name, d.mail))
    left = d.relay_unfilled()
    if left:
        raise ConfigError("%s: the mail relay is not filled in: fill in %s in machines.toml (entry %s)"
                          % (d.name, ", ".join(left), d.name))
    left = imap_unfilled(d)
    if left:
        raise ConfigError("%s: receiving mail is not filled in: fill in %s in machines.toml (entry %s)"
                          % (d.name, ", ".join(left), d.name))
    out.mkdir(parents=True, exist_ok=True)
    shutil.copy(HERE / "mail-setup.sh", out / "mail-setup.sh")
    env = mail_env(d)
    (out / "mail.env").write_text(env, encoding="utf-8")
    (out / "postconf.list").write_text("".join("%s = %s\n" % kv for kv in postconf(d)), encoding="utf-8")
    entries = [("/etc/ocw/mail.env", env, "0644"), ("/etc/mailname", d.sender_domain() + "\n", "0644"),
               ("%s/ocw-mail" % LIB, (KIT / "ocw-mail").read_text(encoding="utf-8"), "0755")]
    if d.mail == "relay":
        entries.append((SENDER_CANONICAL, sender_canonical(d), "0644"))
    else:
        entries.insert(1, ("/etc/opendkim.conf", opendkim_conf(d), "0644"))
    entries += imap_files(d)
    lines = []
    for path, text, mode in entries:
        dst = out / "files" / path.lstrip("/")
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_text(text, encoding="utf-8")
        lines.append("%s %s root root" % (path, mode))
    (out / "files.list").write_text("\n".join(lines) + "\n", encoding="utf-8")
    return lines


# --------------------------------------------------------------------------
# Receiving mail (mail_imap = "on"; spec 9.2 H4): rendered for mail-setup.sh
# --------------------------------------------------------------------------

IMAP_USER = "ocw-mail"  # the fetcher's own service user
IMAP_PASSWORD_FILE = "/etc/ocw/mail/imap-password"  # root 0600; the unit's credential
IMAP_ENV_FILE = "/etc/ocw/mail-imap.env"
IMAP_SUDOERS = "/etc/sudoers.d/ocw-mail-inbox"


def imap_fields(d: Deploy, g):
    """The receiving keys of the entry (imap_host defaults to relay_host)."""
    d.mail_imap = str(g("mail_imap") or "off")
    d.imap_user = str(g("imap_user") or "")
    d.imap_host = str(g("imap_host") or "") or d.relay_host
    d.imap_port = _port(g("imap_port"), "imap_port")
    v = g("imap_tls_verify")
    d.imap_tls_verify = v if isinstance(v, bool) else str(v).lower() not in ("false", "no", "0")
    try:
        d.imap_keep_days = int(g("imap_keep_days"))
    except (TypeError, ValueError):
        d.imap_keep_days = -1


def imap_problems(d: Deploy) -> list:
    """Malformed receiving keys (names only); placeholders are named by
    imap_unfilled(), only for the mail commands."""
    out = []
    if d.mail_imap not in ("off", "on"):
        out.append(("mail_imap", "off or on"))
    if not 1 <= d.imap_keep_days <= 3650:
        out.append(("imap_keep_days", "a number of days, 1 – 3650"))
    if d.mail_imap == "on":
        if d.imap_host and not _UNFILLED.search(d.imap_host) and not (
                _DOMAIN.match(d.imap_host) or _IPV4.match(d.imap_host)):
            out.append(("imap_host", "a lower-case host name"))
        if d.imap_user and not _UNFILLED.search(d.imap_user) and not re.fullmatch(r"[^\s\"\\]{1,255}", d.imap_user):
            out.append(("imap_user", "a login without spaces, quotes or backslashes"))
    return out


def imap_unfilled(d: Deploy) -> list:
    """The receiving keys still missing or a placeholder (mail_imap = "on")."""
    if d.mail_imap != "on":
        return []
    return [k for k in ("imap_host", "imap_user") if not getattr(d, k) or _UNFILLED.search(getattr(d, k))]


def imap_password(config_dir: Path) -> str:
    """deb's config/secrets.toml [mail_imap] password; ConfigError (naming
    the key, never the value) while it is missing or a placeholder."""
    sec_name, key = IMAP_SECRET
    v = str(secrets_section(config_dir, sec_name).get(key) or "")
    if not v.strip() or _UNFILLED.search(v):
        raise ConfigError("the IMAP mailbox's password is not filled in: fill in [%s] %s in %s"
                          % (sec_name, key, config_dir / "secrets.toml"))
    if "\n" in v or "\r" in v:
        raise ConfigError("[%s] %s in %s has a line break" % (sec_name, key, config_dir / "secrets.toml"))
    return v


def imap_ready(d: Deploy) -> str | None:
    """mail_imap = "on": the password (secret) once the keys and the
    password are filled in, else ConfigError naming them; None when off."""
    if d.mail_imap != "on":
        return None
    left = imap_unfilled(d)
    if left:
        raise ConfigError("%s: receiving mail is not filled in yet: fill in %s in %s (entry %s)"
                          % (d.name, ", ".join(left), d.config_dir / "machines.toml", d.name))
    return imap_password(d.config_dir)


def mail_dir(d: Deploy) -> str:
    return "%s/mail" % d.data_root


def imap_env_pairs(d: Deploy) -> list:
    """mail.env's receiving lines (for mail-setup.sh)."""
    return [("OCW_MAIL_IMAP", d.mail_imap if d.mail_imap == "on" else "off"), ("OCW_MAIL_DIR", mail_dir(d)),
            ("OCW_MAIL_IMAP_USER", IMAP_USER)]


def imap_env(d: Deploy) -> str:
    """/etc/ocw/mail-imap.env for the fetcher (no secrets)."""
    return ("# Receiving mail on the OCW deploy server (spec 9.2 H4), rendered by\n"
            "# scripts/deploy-server.sh mail-setup from machines.toml (mail_imap = \"on\").\n"
            "# No secrets: the password is only in %s (root 0600, the unit's credential).\n"
            % IMAP_PASSWORD_FILE) + _env_file([
                ("OCW_IMAP_HOST", d.imap_host), ("OCW_IMAP_PORT", d.imap_port), ("OCW_IMAP_USER", d.imap_user),
                ("OCW_IMAP_TLS_VERIFY", "true" if d.imap_tls_verify else "false"),
                ("OCW_IMAP_KEEP_DAYS", d.imap_keep_days), ("OCW_MAIL_DIR", mail_dir(d)),
                ("OCW_MAIL_FROM", mail_from(d))])


def imap_units(d: Deploy) -> dict:
    """ocw-mail-fetch.service (oneshot, its own user, hardened, the password
    as a systemd credential) and its timer (every 5 minutes)."""
    md = mail_dir(d)
    u = {}
    u["ocw-mail-fetch.service"] = f"""# Receiving mail on the OCW deploy server (spec 9.2 H4; deploy/server), rendered by
# scripts/deploy-server.sh mail-setup (mail_imap = "on"): new messages of the IMAP
# mailbox into {md}/inbox (a Maildir, 0700), bounces into {md}/bounces.jsonl.
# The mailbox is opened read-only: nothing is deleted or flagged there.
[Unit]
Description=Open Cycling World: fetch the IMAP mailbox
After=network-online.target
Wants=network-online.target

[Service]
Type=oneshot
User={IMAP_USER}
Group={IMAP_USER}
LoadCredential=imap-password:{IMAP_PASSWORD_FILE}
ExecStart={LIB}/ocw-mail-fetch fetch
TimeoutStartSec=180
UMask=0027
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
ProtectProc=invisible
RestrictSUIDSGID=yes
RestrictNamespaces=yes
RestrictRealtime=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6
CapabilityBoundingSet=
SystemCallArchitectures=native
SystemCallFilter=@system-service
ReadWritePaths={md}
"""
    u["ocw-mail-fetch.timer"] = """# Fetches the IMAP mailbox every 5 minutes (spec 9.2 H4; ocw-mail-fetch.service).
[Unit]
Description=Open Cycling World: fetch the IMAP mailbox every 5 minutes

[Timer]
OnCalendar=*:0/5
RandomizedDelaySec=30
Persistent=true

[Install]
WantedBy=timers.target
"""
    return u


def imap_sudoers(d: Deploy) -> str:
    """The deploy user may run the fetcher's `list` / `show` as its user."""
    return ("# The deploy user may read the fetched mailbox's listing and plain-text bodies as\n"
            "# %s (spec 9.2 H4; scripts/deploy-server.sh mail-inbox), nothing else.\n"
            "%s ALL=(%s) NOPASSWD: %s/ocw-mail-fetch list, %s/ocw-mail-fetch list --last *, "
            "%s/ocw-mail-fetch show *\n" % (IMAP_USER, d.user, IMAP_USER, LIB, LIB, LIB))


def imap_files(d: Deploy) -> list:
    """(path, text, mode) for mail-setup's files.list with mail_imap = "on"."""
    if d.mail_imap != "on":
        return []
    out = [(IMAP_ENV_FILE, imap_env(d), "0644"),
           ("%s/ocw-mail-fetch" % LIB, (KIT / "ocw_mail_fetch.py").read_text(encoding="utf-8"), "0755"),
           (IMAP_SUDOERS, imap_sudoers(d), "0440")]
    out += [("/etc/systemd/system/%s" % n, t, "0644") for n, t in imap_units(d).items()]
    return out


def cmd_mail_inbox(d: Deploy, a) -> int:
    """The fetched mailbox: date, masked sender and subject of the last N
    messages (no bodies), or --show ID: one message's plain-text body."""
    usable(d)
    if d.mail_imap != "on":
        print("%s: mail_imap is %r in machines.toml – set mail_imap = \"on\" and run mail-setup (its commented "
              "example: config/machines.example.toml)" % (d.name, d.mail_imap), file=sys.stderr)
        return 2
    if a.show is not None and not re.fullmatch(r"\d{1,12}", a.show):
        print("mail-inbox: --show takes an ID from the listing (a number)", file=sys.stderr)
        return 2
    if not 1 <= a.last <= 1000:
        print("mail-inbox: --last is 1 – 1000", file=sys.stderr)
        return 2
    sub = "show %s" % a.show if a.show is not None else "list --last %d" % a.last
    r = ssh(d, "cd / && sudo -n -u %s %s/ocw-mail-fetch %s" % (IMAP_USER, LIB, sub), check=False)
    m = masker(d)
    for line in (r.stdout or "").splitlines():
        print(m(line))
    for line in (r.stderr or "").splitlines():
        print(m(line), file=sys.stderr)
    return r.returncode


# --------------------------------------------------------------------------
# The accounts service (accounts = "on"; spec 9.2 H2): rendered for
# accounts-setup.sh
# --------------------------------------------------------------------------

ACCOUNTS_USER = "ocw-accounts"  # its own service user
ACCOUNTS_LISTEN = "127.0.0.1:8480"
ACCOUNTS_PATH = "/id"  # on the game domain (Q1 (a)): https://GAME_DOMAIN[:PORT]/id
PG_VERSION = "17"  # Debian 13's PostgreSQL
PG_CLUSTER = "postgresql@%s-main" % PG_VERSION
PG_DB = "ocw"
PG_ROLE = "ocw_accounts"
# The accounts' secrets (set-secret): /etc/ocw/accounts-secrets.env, root
# 0600, read only by systemd for ocw-accounts – not the game server's
# secrets.env, so neither service sees the other's.
# Strava is postponed (spec 9.2: its API needs a paid subscription): no
# [strava] in the rendered config, no secret for it.
ACCOUNTS_SECRETS = ("OCW_GOOGLE_CLIENT_SECRET",)
ACCOUNTS_SECRETS_FILE = "/etc/ocw/accounts-secrets.env"
# The portrait worker (spec 9.2.1 P4): its own user, its token shared with the
# accounts service through this file (root 0600, made by accounts-setup, read by
# systemd for both units; never in git, never printed).
PORTRAIT_UNIT = "ocw-portrait"
PORTRAIT_USER = "ocw-portrait"
PORTRAIT_TOKEN_FILE = "/etc/ocw/portrait-token.env"
# Measured with lavapipe (spec 9.2.1 P1); the limit leaves room above it.
PORTRAIT_MEMORY_MAX = "1500M"


def lvp_icd(d) -> str:
    """Mesa's lavapipe (software Vulkan): Debian 13's mesa-vulkan-drivers
    names its ICD lvp_icd.json on every architecture (older Mesa packages:
    lvp_icd.ARCH.json) – without it wgpu finds no adapter at all (the
    first deploy, 2026-12-01: "Unable to find a GPU")."""
    del d
    return "/usr/share/vulkan/icd.d/lvp_icd.json"


AGE_RECIPIENTS = "/etc/ocw/backup-age-recipients"
# The public browser app (spec 9.2 H3: it signs in here by default): since
# 2026-12-06 (9.2 Q8 (a), 11.6 *Browser app*) the game domain's /ride/ is
# its home – the account page and the downloads link it – and GitHub Pages
# (/OCW/) stays as a mirror that still signs in. A page's redirect URI is
# its own address without the query: the page (also reached as
# index.html) and the WebXR page at xr/.
GAME_DOMAIN_WEB_PATH = "/ride/"
WEB_APP_MIRROR = "https://newkit.github.io/OCW/"
WEB_PAGE_NAMES = ("", "index.html", "xr/", "xr/index.html")


def web_app_page(d: Deploy) -> str:
    """https://GAME_DOMAIN[:PORT]/ride/ – the browser app's address."""
    return d.https_url(d.game_domain) + GAME_DOMAIN_WEB_PATH
# The game server reads the accounts service's keys locally (9.2 H3): on the
# server the public name points to the LAN address, where the outside port
# does not exist; the tokens still name the public issuer.
ACCOUNTS_LOCAL_JWKS = "http://%s/jwks" % ACCOUNTS_LISTEN


def accounts_on(d: Deploy) -> bool:
    return d.accounts == "on"


def web_clients(d: Deploy) -> tuple:
    """The browser app's redirect URIs and the origins its page calls the
    token, user info and discovery endpoints from (CORS; spec 9.2 H3): the
    game domain's /ride/ (Q8 (a), the default) and the mirror on GitHub
    Pages, each with index.html and the WebXR page."""
    uris = [base + n for base in (web_app_page(d), WEB_APP_MIRROR) for n in WEB_PAGE_NAMES]
    origins = []
    for u in uris:
        o = "/".join(u.split("/", 3)[:3])
        if o not in origins:
            origins.append(o)
    return uris, origins


def game_server_args(d: Deploy) -> str:
    """OCW_SERVER_ARGS: the entry's server_args, and with the accounts
    service on this machine the token check of its issuer with its keys
    read locally (9.2 H3; anonymous riders stay allowed – no
    --auth-required). An entry that names --auth-… itself keeps its own."""
    args = d.server_args
    if accounts_on(d) and "--auth-" not in args:
        args = ("%s --auth-issuer %s --auth-jwks-url %s"
                % (args, accounts_issuer(d), ACCOUNTS_LOCAL_JWKS)).strip()
    return args


def accounts_issuer(d: Deploy) -> str:
    """https://GAME_DOMAIN[:PORT]/id – the issuer of the tokens and the
    base of every URL the service builds (Caddy strips /id)."""
    return d.https_url(d.game_domain) + ACCOUNTS_PATH


def database_url() -> str:
    """PostgreSQL on its Unix socket as the role ocw_accounts, which the
    service user reaches by peer authentication: no password exists."""
    return "postgres:///%s?host=/run/postgresql&user=%s" % (PG_DB, PG_ROLE)


def accounts_route(d: Deploy) -> list:
    """The game site's /id route (Caddy): /id/* to the accounts service with
    the prefix stripped; nothing else of the game site changes."""
    if not accounts_on(d):
        return []
    return ["\t# Accounts (spec 9.2 H2): /id/* to the accounts service, the prefix stripped (its",
            "\t# issuer is https://GAME_DOMAIN/id: every URL it builds carries /id). The portrait",
            "\t# worker's door /id/internal/* is for the machine itself (spec 9.2.1 P4): never",
            "\t# from outside (the service refuses proxied requests there too).",
            "\thandle_path %s/* {" % ACCOUNTS_PATH,
            "\t\t@internal path /internal/*",
            "\t\trespond @internal 404",
            "\t\treverse_proxy %s" % ACCOUNTS_LISTEN,
            "\t}"]


def _toml_str(v: str) -> str:
    return json.dumps(v, ensure_ascii=False)


def accounts_toml(d: Deploy) -> str:
    """/etc/ocw/accounts.toml: no secrets (client_secret_env names them;
    the keys are made by the service in DATA_ROOT/accounts/keys). A client
    id not filled in stays a CHANGE-ME placeholder: the service shows that
    provider as not available."""
    root = d.data_root
    gid = google_client_id(d) or "CHANGE-ME.apps.googleusercontent.com"
    web_uris, web_origins = web_clients(d)
    return f"""# The accounts service on the OCW deploy server (spec 9.2 H2), rendered by
# scripts/deploy-server.sh accounts-setup from machines.toml and deb's
# config/secrets.toml [google_oauth] – change them and run it again. No secrets here: the client secrets come from
# {ACCOUNTS_SECRETS_FILE} (client_secret_env), the signing keys and the token key
# are made by the service in {root}/accounts/keys and never leave this machine.
# Every key with its default: services/accounts/accounts.example.toml.
issuer = {_toml_str(accounts_issuer(d))}
listen = {_toml_str(ACCOUNTS_LISTEN)}
audience = "ocw"
# The account page's Ride in the browser and Workshop / Dressing room buttons
# (spec 9.2.1 P5, 9.2 *Sign-in from the account page*) open the browser app on
# this domain's /ride/ (9.2 Q8 (a), 11.6) with #signin=CODE, open=workshop|mirror
# and return= {accounts_issuer(d)}/account.
ride_app = {_toml_str(web_app_page(d))}

# The rider's portrait (spec 9.2.1 P4): the portrait worker (ocw-portrait.service,
# software Vulkan) renders it; its token comes from {PORTRAIT_TOKEN_FILE}
# (made by accounts-setup, read by systemd for both units). Without the token: the
# flat drawing only.
[portraits]
worker_token_env = "OCW_PORTRAIT_TOKEN"
debounce_s = 10
per_account_s = 60
job_timeout_s = 120

# The account page's Download OCW (spec 9.2 H6): the newest release from the files
# site's releases/latest.json on this machine (publish-release writes it), read again
# every 5 minutes; without it the page links GitHub's latest release.
[downloads]
latest = {_toml_str(root + "/www/files/releases/latest.json")}
refresh_s = 300
play = {_toml_str(web_app_page(d))}

[keys]
dir = {_toml_str(root + "/accounts/keys/signing")}
rotate_days = 30

[storage]
kind = "postgres"
# PostgreSQL on its Unix socket; peer authentication maps the service user to
# the role {PG_ROLE}: no database password exists. Migrations run at start.
url = {_toml_str(database_url())}
max_connections = 8
secrets_key = {_toml_str(root + "/accounts/keys/provider-tokens.key")}

[rate_limit]
per_minute = 30
# Caddy on this machine: X-Forwarded-For names the client.
trusted_proxy = "127.0.0.1"
# E-mail accounts (spec 9.2 H5), per client address.
signup_per_hour = 5
signin_per_minute = 10
reset_per_hour = 5
{accounts_mail_toml(d)}
# Google: until the client id and its secret are filled in (deb's
# config/secrets.toml [google_oauth], pushed by accounts-setup), "not available yet".
# The OAuth client's redirect URI: {accounts_issuer(d)}/callback/google
[google]
client_id = {_toml_str(gid)}
client_secret_env = "OCW_GOOGLE_CLIENT_SECRET"

# Strava: postponed (spec 9.2; its API needs a paid subscription) – no [strava].

# The apps (spec 9.2 H3). The desktop: the system browser and a loopback
# redirect on any port (RFC 8252).
[[clients]]
id = "ocw-desktop"
name = "Open Cycling World"
loopback_path = "/callback"

# Kiosks and VR headsets: the device flow (a code confirmed at /id/device).
[[clients]]
id = "ocw-kiosk"
name = "Open Cycling World kiosk"
device = true

# The browser app: its pages as exact redirect URIs (the live page on GitHub
# Pages, its WebXR page, the game domain's /ride/ for later, Q8); CORS for
# their origins only.
[[clients]]
id = "ocw-web"
name = "Open Cycling World in the browser"
redirect_uris = [{", ".join(_toml_str(u) for u in web_uris)}]
origins = [{", ".join(_toml_str(o) for o in web_origins)}]

# The account page on the website (spec 9.2 H6): the service's own first-party
# client; its sign-in becomes a web session (cookie __Host-ocw_session), never
# tokens. Its one redirect URI is the issuer's /account/callback; no CORS.
[[clients]]
id = "ocw-account-web"
name = "your Open Cycling World account"
redirect_uris = [{_toml_str(accounts_issuer(d) + "/account/callback")}]
"""


def accounts_mail_toml(d: Deploy) -> str:
    """The accounts service's [mail] (spec 9.2 H4): with the machine's
    outgoing mail set up (mail = "send" or "relay"), the service hands its
    mails to the local Postfix on 127.0.0.1:25 (no login: loopback only),
    sender = mail_from – and offers e-mail accounts (H5). With mail = "off"
    no [mail]: only Google."""
    if d.mail not in ("send", "relay"):
        return ("\n# No outgoing mail on this machine (machines.toml mail = \"off\"): no [mail], so no\n"
                "# e-mail accounts (spec 9.2 H4 / H5). mail-setup, then accounts-setup again.\n")
    return f"""
# Outgoing mail (spec 9.2 H4): to this machine's Postfix on the loopback
# interface (mail = "{d.mail}" in machines.toml; it {"relays through the mailbox's SMTP server" if d.mail == "relay" else "signs with DKIM and sends"}),
# sender = mail_from. With this section the sign-in pages offer e-mail
# accounts (H5). Addresses are never logged in full.
[mail]
transport = "smtp"
smtp = "127.0.0.1:25"
from = {_toml_str("Open Cycling World <%s>" % mail_from(d))}
per_address_hour = 3
per_address_day = 10
retry_hours = 24
"""


ACCOUNTS_SECRETS_ENV = """# Secrets of the OCW accounts service (spec 9.2 H2): only on this machine
# (root 0600, read by systemd for ocw-accounts.service), never in git, never
# printed. `scripts/deploy-server.sh accounts-setup MACHINE` writes
# OCW_GOOGLE_CLIENT_SECRET from deb's config/secrets.toml [google_oauth] (on
# ssh's stdin); `set-secret MACHINE NAME` sets one by hand (read without echo).
# Both restart ocw-accounts when the value changed, never the game server.
# Until a secret is set, its
# provider shows as "not available yet" on the sign-in page.
#
# Google's OAuth client secret (Google Cloud Console -> Credentials -> the
# OAuth client of type "Web application"). Default: none. Text.
# OCW_GOOGLE_CLIENT_SECRET=GOCSPX-placeholder-not-a-real-secret
"""


def age_recipients(d: Deploy) -> str:
    """The backup's age recipient: the user's public key, or a placeholder
    that makes ocw-accounts-backup refuse (the dumps hold personal data)."""
    head = ("# The age public key the accounts' daily backups are encrypted to (spec 9.2 H2,\n"
            "# Q9): the user keeps the private key offline. Rendered by accounts-setup from\n"
            "# machines.toml backup_age_recipient.\n")
    if d.backup_age_recipient and not _UNFILLED.search(d.backup_age_recipient):
        return head + d.backup_age_recipient + "\n"
    return head + ("# CHANGE-ME: no key yet – ocw-accounts-backup refuses to run until\n"
                   "# backup_age_recipient (age1…) is in machines.toml and accounts-setup ran again.\n")


def accounts_units(d: Deploy) -> dict:
    root = d.data_root
    u = {}
    u["ocw-accounts.service"] = f"""# Open Cycling World accounts service (spec 9.2 H2; deploy/server), rendered by
# scripts/deploy-server.sh accounts-setup. The binary is DATA_ROOT/accounts/current
# (accounts-deploy / accounts-rollback), the game server's binary in its
# backend-only role; never built here. Behind Caddy at https://GAME_DOMAIN/id.
[Unit]
Description=Open Cycling World accounts service
After=network-online.target {PG_CLUSTER}.service
Wants=network-online.target {PG_CLUSTER}.service

[Service]
Type=simple
User={ACCOUNTS_USER}
Group={ACCOUNTS_USER}
EnvironmentFile=-{ACCOUNTS_SECRETS_FILE}
EnvironmentFile=-{PORTRAIT_TOKEN_FILE}
Environment=RUST_LOG=info
ExecStart={root}/accounts/current/ocw-server --backend-only --auth-config /etc/ocw/accounts.toml
WorkingDirectory={root}/accounts/keys
Restart=always
RestartSec=5
TimeoutStopSec=15
UMask=0077
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
RestrictSUIDSGID=yes
RestrictNamespaces=yes
RestrictRealtime=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6
CapabilityBoundingSet=
SystemCallArchitectures=native
ReadWritePaths={root}/accounts/keys

[Install]
WantedBy=multi-user.target
"""
    u[PORTRAIT_UNIT + ".service"] = f"""# The portrait worker (spec 9.2.1 P4; deploy/server), rendered by
# scripts/deploy-server.sh accounts-setup. It renders the riders' portraits with
# software Vulkan (Mesa's lavapipe, no GPU) from the looks the accounts service
# hands it on the loopback interface, and hands the PNGs back the same way –
# nothing else: no network beyond the loopback, its own user, a memory limit.
# The binary is DATA_ROOT/accounts/current/ocw-portrait (accounts-deploy).
[Unit]
Description=Open Cycling World portrait worker
After=ocw-accounts.service
Wants=ocw-accounts.service

[Service]
Type=simple
User={PORTRAIT_USER}
Group={PORTRAIT_USER}
EnvironmentFile={PORTRAIT_TOKEN_FILE}
Environment=RUST_LOG=info
Environment=VK_ICD_FILENAMES={lvp_icd(d)}
Environment=XDG_CACHE_HOME=/var/cache/ocw-portrait
ExecStart={root}/accounts/current/ocw-portrait serve --accounts http://{ACCOUNTS_LISTEN} --token-env OCW_PORTRAIT_TOKEN
CacheDirectory=ocw-portrait
WorkingDirectory=/var/cache/ocw-portrait
Restart=always
RestartSec=10
TimeoutStopSec=15
Nice=10
MemoryMax={PORTRAIT_MEMORY_MAX}
CPUQuota=400%
IPAddressDeny=any
IPAddressAllow=localhost
UMask=0077
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
RestrictSUIDSGID=yes
RestrictNamespaces=yes
RestrictRealtime=yes
LockPersonality=yes
# (No MemoryDenyWriteExecute: lavapipe compiles its shaders with LLVM at run time.)
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6
CapabilityBoundingSet=
SystemCallArchitectures=native

[Install]
WantedBy=multi-user.target
"""
    u["ocw-accounts-backup.service"] = f"""# The accounts' daily backup (spec 9.2 H2; {LIB}/ocw-accounts-backup): pg_dump,
# a restore test into a scratch database, then encrypted with age to the user's
# public key ({AGE_RECIPIENTS}); refuses while that is a placeholder.
[Unit]
Description=OCW accounts backup (encrypted)
After={PG_CLUSTER}.service

[Service]
Type=oneshot
ExecStart={LIB}/ocw-accounts-backup backup
"""
    u["ocw-accounts-backup.timer"] = """[Unit]
Description=OCW accounts backup, daily

[Timer]
OnCalendar=*-*-* 03:45:00
RandomizedDelaySec=10min
Persistent=true

[Install]
WantedBy=timers.target
"""
    return u


def postgres_files(d: Deploy) -> dict:
    """PostgreSQL's settings (installed once the cluster exists): only the
    Unix socket (no TCP listener at all), peer authentication only."""
    conf = (f"# OCW deploy server (spec 9.2 H2), rendered by scripts/deploy-server.sh accounts-setup.\n"
            f"# Only the Unix socket: no TCP port at all.\n"
            f"listen_addresses = ''\n"
            f"unix_socket_directories = '/run/postgresql'\n"
            f"max_connections = 20\n"
            f"shared_buffers = 1GB\n"
            f"password_encryption = scram-sha-256\n")
    hba = (f"# OCW deploy server (spec 9.2 H2), rendered by scripts/deploy-server.sh accounts-setup.\n"
           f"# The Unix socket only, peer authentication only: no host lines, no passwords.\n"
           f"# TYPE  DATABASE  USER          METHOD\n"
           f"local   all       postgres      peer\n"
           f"local   {PG_DB}       {PG_ROLE}  peer map=ocw\n")
    ident = (f"# OCW deploy server (spec 9.2 H2): the service user {ACCOUNTS_USER} is the role {PG_ROLE}.\n"
             f"# MAPNAME  SYSTEM-USERNAME  PG-USERNAME\n"
             f"ocw        {ACCOUNTS_USER}     {PG_ROLE}\n")
    base = "/etc/postgresql/%s/main" % PG_VERSION
    return {base + "/conf.d/ocw.conf": conf, base + "/pg_hba.conf": hba, base + "/pg_ident.conf": ident}


def accounts_env(d: Deploy) -> str:
    return ("# The accounts kit's settings (spec 9.2 H2), rendered by scripts/deploy-server.sh accounts-setup.\n"
            + _env_file([("OCW_DATA_ROOT", d.data_root), ("OCW_DEPLOY_USER", d.user),
                         ("OCW_ACCOUNTS_USER", ACCOUNTS_USER), ("OCW_PORTRAIT_USER", PORTRAIT_USER),
                         ("OCW_PORTRAIT_TOKEN_FILE", PORTRAIT_TOKEN_FILE), ("OCW_PG_VERSION", PG_VERSION),
                         ("OCW_PG_DB", PG_DB), ("OCW_PG_ROLE", PG_ROLE), ("OCW_ACCOUNTS_LISTEN", ACCOUNTS_LISTEN),
                         ("OCW_GAME_DOMAIN", d.game_domain)]))


def render_accounts(d: Deploy, out: Path) -> list:
    """The accounts kit for accounts-setup.sh in `out`: the script,
    accounts.env, files/<path>, files.list (PATH MODE OWNER GROUP [keep])
    and pgfiles.list (installed once the cluster exists)."""
    bad = d.problems()
    if bad:
        raise ConfigError("machines.toml entry %s: %s" % (d.name, "; ".join("%s %s" % p for p in bad)))
    if not accounts_on(d):
        raise ConfigError("%s: accounts is %r in machines.toml – set accounts = \"on\" first (its commented "
                          "example: config/machines.example.toml)" % (d.name, d.accounts))
    out.mkdir(parents=True, exist_ok=True)
    shutil.copy(HERE / "accounts-setup.sh", out / "accounts-setup.sh")
    # The Caddy route goes into the server's Caddyfile as it is (whoever
    # rendered it): ocw-caddy-route puts these lines into the game site.
    shutil.copy(KIT / "ocw-caddy-route", out / "ocw-caddy-route")
    (out / "caddy-route.txt").write_text("\n".join(caddy_route(d)) + "\n", encoding="utf-8")
    (out / "accounts.env").write_text(accounts_env(d), encoding="utf-8")
    dep = d.user

    def write(lst: str, items: list) -> list:
        lines = []
        for path, text, mode, owner, group, keep in items:
            dst = out / "files" / path.lstrip("/")
            dst.parent.mkdir(parents=True, exist_ok=True)
            dst.write_text(text, encoding="utf-8")
            lines.append("%s %s %s %s%s" % (path, mode, owner, group, " keep" if keep else ""))
        (out / lst).write_text("\n".join(lines) + "\n", encoding="utf-8")
        return lines
    # Before the package: the cluster is not made by it (so it never listens
    # on TCP, not even once) and lands on the data disk.
    pre = write("prefiles.list", [(
        "/etc/postgresql-common/createcluster.d/ocw.conf",
        "# OCW deploy server (spec 9.2 H2): no cluster made by the package; accounts-setup\n"
        "# creates it, configured for the Unix socket only, with its data on the data disk.\n"
        "create_main_cluster = false\ndata_directory = '%s/postgresql/%%v/%%c'\n" % d.data_root,
        "0644", "root", "root", False)])
    entries = [  # (path, content, mode, owner, group, keep)
        ("/etc/ocw/accounts.toml", accounts_toml(d), "0640", "root", ACCOUNTS_USER, False),
        (ACCOUNTS_SECRETS_FILE, ACCOUNTS_SECRETS_ENV, "0600", "root", "root", True),
        (AGE_RECIPIENTS, age_recipients(d), "0644", "root", "root", False),
        ("%s/ocw-accounts-backup" % LIB, (KIT / "ocw-accounts-backup").read_text(encoding="utf-8"), "0755", "root",
         "root", False),
        # The kit's helpers that know the accounts (the same as bootstrap installs).
        ("%s/ocw-secret" % LIB, (KIT / "ocw-secret").read_text(encoding="utf-8"), "0755", "root", "root", False),
        ("%s/ocw-health" % LIB, (KIT / "ocw-health").read_text(encoding="utf-8"), "0755", "root", "root", False),
        ("/etc/sudoers.d/ocw-accounts",
         "# The deploy user may restart the accounts service, run its backup and restore\n"
         "# test, nothing else (OCW deploy server, spec 9.2 H2; scripts/deploy-server.sh).\n"
         "%s ALL=(root) NOPASSWD: /usr/bin/systemctl restart ocw-accounts, "
         "/usr/bin/systemctl restart ocw-portrait, /usr/bin/systemctl stop ocw-portrait, "
         "/usr/bin/systemctl start ocw-accounts-backup.service, %s/ocw-accounts-backup restore-test\n" % (dep, LIB),
         "0440", "root", "root", False),
    ]
    for name, text in accounts_units(d).items():
        entries.append(("/etc/systemd/system/" + name, text, "0644", "root", "root", False))
    lines = write("files.list", entries)
    pg = write("pgfiles.list", [(p, t, "0640", "postgres", "postgres", False) for p, t in postgres_files(d).items()])
    return pre + lines + pg


# --------------------------------------------------------------------------
# Running things there
# --------------------------------------------------------------------------


def run_local(argv: list, **kw) -> subprocess.CompletedProcess:
    return subprocess.run(argv, **kw)


def ssh(d: Deploy, cmd: str, user: str | None = None, port: int | None = None, stdin=None, tty: bool = False,
        capture: bool = True, check: bool = True) -> subprocess.CompletedProcess:
    argv = d.ssh_base(port, batch=not tty) + (["-t"] if tty else []) + [d.target(user), cmd]
    r = subprocess.run(argv, input=stdin, capture_output=capture, text=True)
    if check and r.returncode != 0:
        err = masker(d)((r.stderr or "").strip().splitlines()[-1] if (r.stderr or "").strip() else "")
        raise RuntimeError("ssh to %s failed (exit %d)%s" % (d.name, r.returncode, (": " + err) if err else ""))
    return r


def reachable(d: Deploy, user: str | None = None, port: int | None = None) -> bool:
    try:
        return "ok" in ssh(d, "echo ok", user=user, port=port, check=False).stdout
    except OSError:
        return False


def rsync_e(d: Deploy, port: int | None = None) -> str:
    return shlex.join(d.ssh_base(port))


def rsync(d: Deploy, src: list, dest_rel: str, extra=(), dry: bool = False) -> int:
    """rsync to DATA_ROOT/dest_rel: resumable (--partial-dir), files
    appear only when complete (--delay-updates)."""
    dest = "%s:%s/%s" % (d.target(), d.data_root, dest_rel.strip("/"))
    argv = [os.environ.get("OCW_DEPLOY_RSYNC", "rsync"), "-rlt", "--chmod=D0755,F0644", "--partial-dir=.rsync-partial",
            "--delay-updates", "-e", rsync_e(d)] + (["-n", "-i"] if dry else []) + list(extra) + list(src) + [dest + "/"]
    return subprocess.run(argv).returncode


def put_text(d: Deploy, rel: str, text: str):
    q = shlex.quote("%s/%s" % (d.data_root, rel))
    ssh(d, "mkdir -p \"$(dirname %s)\" && cat > %s.tmp && mv %s.tmp %s" % (q, q, q, q), stdin=text)


def site(d: Deploy, *args: str, check: bool = True, capture: bool = False) -> subprocess.CompletedProcess:
    """ocw_site.py on the server (refreshed each time: no sudo needed)."""
    put_text(d, "kit/ocw_site.py", (KIT / "ocw_site.py").read_text(encoding="utf-8"))
    cmd = "python3 %s/kit/ocw_site.py %s" % (shlex.quote(d.data_root), " ".join(shlex.quote(a) for a in args))
    r = ssh(d, cmd, capture=True, check=False)
    m = masker(d)
    if not capture:
        for line in (r.stdout or "").splitlines():
            print(m(line))
        for line in (r.stderr or "").splitlines():
            print(m(line), file=sys.stderr)
    if check and r.returncode != 0:
        raise RuntimeError("%s on %s failed (exit %d)" % (args[0], d.name, r.returncode))
    return r


def usable(d: Deploy):
    issue = d.setup_issue()
    if issue:
        raise ConfigError("%s: %s – fill in the entry first (deploy/server/README.md)" % (d.name, issue))
    bad = d.problems()
    if bad:
        raise ConfigError("%s: %s" % (d.name, "; ".join("%s %s" % p for p in bad)))


# --------------------------------------------------------------------------
# Checksummed sets
# --------------------------------------------------------------------------


def cache_dir() -> Path:
    p = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache") / "ocw" / "deploy-verified"
    p.mkdir(parents=True, exist_ok=True)
    return p


def local_verify(files: dict, sums: dict, label: str) -> list:
    """files: name → local path. Checks each against sums (a cache in
    ~/.cache/ocw/deploy-verified/ skips unchanged files); returns the bad
    or missing names."""
    bad = []
    cache_file = cache_dir() / (re.sub(r"[^A-Za-z0-9_.-]", "_", label) + ".json")
    try:
        cache = json.loads(cache_file.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        cache = {}
    for name, path in sorted(files.items()):
        try:
            st = os.stat(path)
        except OSError:
            bad.append(name)
            continue
        key = [str(path), st.st_size, st.st_mtime_ns, sums.get(name)]
        if cache.get(name) == key:
            continue
        if ocw_site.sha256_file(Path(path)) == sums.get(name):
            cache[name] = key
        else:
            bad.append(name)
            cache.pop(name, None)
    tmp = cache_file.with_suffix(".tmp")
    tmp.write_text(json.dumps(cache), encoding="utf-8")
    os.replace(tmp, cache_file)
    return bad


def push_set(d: Deploy, files: dict, sums: dict, dest_rel: str, label: str, dry: bool = False,
             sums_name: str = "SHA256SUMS") -> bool:
    """Sends `files` (name → local path, names relative to dest) to
    DATA_ROOT/dest_rel after checking them here, checks them there (bad ones
    deleted for the next run), then puts the SHA256SUMS of the set last."""
    sub = {n: sums[n] for n in files}
    bad = local_verify(files, sub, label)
    if bad:
        print("%s: %d file(s) here do not match SHA256SUMS, not sent: %s" % (label, len(bad), " ".join(bad[:10])),
              file=sys.stderr)
        for n in bad:
            files.pop(n)
            sub.pop(n)
    if not files:
        return not bad
    # Group by source directory so each rsync keeps the relative names.
    groups: dict = {}
    for name, path in files.items():
        base = str(Path(path))[: -len(name)].rstrip("/") or "/"
        groups.setdefault(base, []).append(name)
    ssh(d, "mkdir -p %s" % shlex.quote("%s/%s" % (d.data_root, dest_rel)))
    rc = 0
    for base, names in sorted(groups.items()):
        with tempfile.NamedTemporaryFile("w", delete=False, suffix=".list") as fl:
            fl.write("\n".join(sorted(names)) + "\n")
        try:
            rc |= rsync(d, [base + "/"], dest_rel, ["--files-from=" + fl.name], dry=dry)
        finally:
            os.unlink(fl.name)
    if dry:
        print("%s: dry run, %d file(s) would be checked there" % (label, len(files)))
        return rc == 0 and not bad
    if rc != 0:
        print("%s: rsync stopped (exit %d); run again to resume" % (label, rc), file=sys.stderr)
    put_text(d, "%s/.%s.new" % (dest_rel, sums_name), ocw_site.format_sums(sub))
    r = site(d, "verify", "%s/%s" % (d.data_root, dest_rel), "%s/%s/.%s.new" % (d.data_root, dest_rel, sums_name),
             "--delete-bad", check=False)
    ok = r.returncode == 0 and rc == 0 and not bad
    if r.returncode == 0:
        q = shlex.quote("%s/%s" % (d.data_root, dest_rel))
        if sums_name == "SHA256SUMS":
            # Merge with what is there (an earlier set in the same folder).
            old = ssh(d, "cat %s/SHA256SUMS 2>/dev/null || true" % q).stdout
            try:
                merged = dict(ocw_site.parse_sums(old))
            except ValueError:
                merged = {}
            merged.update(sub)
            put_text(d, "%s/SHA256SUMS" % dest_rel, ocw_site.format_sums(merged))
        ssh(d, "rm -f %s/.%s.new" % (q, sums_name))
    else:
        print("%s: files that did not match were deleted there; run again to send them again" % label,
              file=sys.stderr)
    return ok


# --------------------------------------------------------------------------
# Commands
# --------------------------------------------------------------------------


def public_key(d: Deploy) -> str:
    if not d.identity:
        raise ConfigError("identity_file missing")
    pub = Path(d.identity + ".pub")
    if pub.is_file():
        text = pub.read_text(encoding="utf-8").split()
    else:
        text = subprocess.run(["ssh-keygen", "-y", "-f", d.identity], capture_output=True, text=True,
                              check=True).stdout.split()
    if len(text) < 2:
        raise ConfigError("cannot read the public key")
    return "%s %s ocw-deploy" % (text[0], text[1])  # type and key; our own comment, no user or host


def cmd_check(d: Deploy, a) -> int:
    issue = d.setup_issue()
    bad = d.problems()
    print("%s: role deploy; %s" % (d.name, issue or "set up"))
    for k in ("host", "port", "ssh_listen_port", "user", "identity_file", "bootstrap_user", "bootstrap_port", "arch",
              "data_root", "service_user", "game_domain", "art_domain", "files_domain", "acme_email",
              "acme_challenge", "public_https_port", "voice", "auto_reboot", "public_host", "world", "route",
              "server_args", "build_machine"):
        state = next((w for f, w in bad if f == k), None)
        given = k in d.cfg
        print("  %-15s %s" % (k, ("BAD: " + state) if state else ("set" if given else "default")))
    for f, w in bad:
        if "/" in f:
            print("  %-15s BAD: %s" % (f, w))
    return 1 if bad or issue else 0


def cmd_pubkey(d: Deploy, a) -> int:
    print(public_key(d))
    return 0


def cmd_trust_host(d: Deploy, a) -> int:
    usable(d)
    ports = sorted({d.bootstrap_port, d.port})
    lines = []
    for p in ports:
        r = subprocess.run(["ssh-keyscan", "-T", "10", "-p", str(p), d.host], capture_output=True, text=True)
        lines += [l for l in r.stdout.splitlines() if l and not l.startswith("#")]
    if not lines:
        print("no host key answered on port(s) %s" % " ".join(map(str, ports)), file=sys.stderr)
        return 1
    with tempfile.NamedTemporaryFile("w", delete=False) as t:
        t.write("\n".join(lines) + "\n")
    fp = subprocess.run(["ssh-keygen", "-l", "-f", t.name], capture_output=True, text=True).stdout
    os.unlink(t.name)
    print("host key fingerprints of %s (compare them with the server's `ssh-keygen -l -f /etc/ssh/ssh_host_*_key.pub`):"
          % d.name)
    for l in fp.splitlines():
        f = l.split()
        if len(f) >= 2:
            print("  %s %s" % (f[1], f[-1]))
    if not a.yes and input("add them to config/ssh/known_hosts? [y/N] ").strip().lower() != "y":
        return 1
    with open(d.known_hosts, "a", encoding="utf-8") as kh:
        kh.write("\n".join(lines) + "\n")
    print("recorded in config/ssh/known_hosts")
    return 0


def cmd_render(d: Deploy, a) -> int:
    out = Path(a.out)
    lines = render(d, out, [d.bootstrap_port] if d.bootstrap_port != d.port else [], None)
    print("rendered %d files into %s (files.list)" % (len(lines), out))
    return 0


def _connect_bootstrap(d: Deploy) -> int:
    """The port the bootstrap user reaches now: bootstrap_port, else port."""
    for p in dict.fromkeys([d.bootstrap_port, d.port]):
        if reachable(d, d.bootstrap_user, p):
            return p
    raise RuntimeError("%s: no ssh login as the bootstrap user on port %s (trust-host first? key authorized?)"
                       % (d.name, " or ".join(str(p) for p in dict.fromkeys([d.bootstrap_port, d.port]))))


def streamed(d: Deploy, cmd: str, user: str, port: int, tty: bool) -> int:
    """Runs cmd there with its output shown as it comes, masked; with tty
    the terminal is passed on, so sudo can ask for the password."""
    argv = d.ssh_base(port, batch=not tty) + (["-t"] if tty else []) + [d.target(user), cmd]
    m = masker(d)
    p = subprocess.Popen(argv, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                         stdin=None if tty else subprocess.DEVNULL)
    buf = b""
    while True:
        chunk = os.read(p.stdout.fileno(), 4096)
        if not chunk:
            break
        buf += chunk
        # Whole lines masked; a partial line (sudo's prompt) shown when it waits.
        *lines, buf = buf.split(b"\n")
        for l in lines:
            print(m(l.decode("utf-8", "replace").rstrip("\r")), flush=True)
        if buf.endswith(b": "):
            sys.stdout.write(m(buf.decode("utf-8", "replace")))
            sys.stdout.flush()
            buf = b""
    if buf:
        print(m(buf.decode("utf-8", "replace")))
    return p.wait()


def cmd_bootstrap(d: Deploy, a) -> int:
    usable(d)
    port = _connect_bootstrap(d)
    m = masker(d)
    # sudo's prompt without the user name (the output is masked anyway).
    sudo = "" if d.bootstrap_user == "root" else "sudo -p '[sudo] password: ' "
    with tempfile.TemporaryDirectory(prefix="ocw-deploy-kit-") as tmp:
        kit = Path(tmp) / "kit"
        render(d, kit, [port], public_key(d))
        tar = subprocess.run(["tar", "-cf", "-", "-C", str(kit), "."], capture_output=True, check=True).stdout
        argv = d.ssh_base(port) + [d.target(d.bootstrap_user),
                                   "rm -rf ~/ocw-kit && mkdir -m 0700 ~/ocw-kit && tar -xf - -C ~/ocw-kit"]
        subprocess.run(argv, input=tar, check=True)
    print("== %s: plan (no change yet)" % d.name)
    r = ssh(d, "sh ~/ocw-kit/bootstrap.sh plan ~/ocw-kit", user=d.bootstrap_user, port=port, check=False)
    for line in (r.stdout + r.stderr).splitlines():
        print(m(line))
    if r.returncode != 0:
        return 1
    if a.dry_run:
        return 0
    if not a.yes:
        ans = input("apply this on %s%s? [y/N] " % (d.name, " with sudo (it may ask for the password)" if sudo else ""))
        if ans.strip().lower() != "y":
            print("nothing changed")
            return 1
    print("== %s: apply" % d.name)
    rc = streamed(d, "%ssh ~/ocw-kit/bootstrap.sh apply ~/ocw-kit" % sudo, d.bootstrap_user, port,
                  bool(sudo) and sys.stdin.isatty())
    if rc != 0:
        print("apply failed; the old SSH port stays open", file=sys.stderr)
        return 1
    if port != d.port:
        # Close the old port only after a real login on the new one – as the
        # deploy user (its key and account are new too) and the bootstrap user.
        if not (reachable(d, d.user, d.port) and reachable(d, d.bootstrap_user, d.port)):
            print("no login on the new SSH port %d yet: port %d stays open; check the firewall in front of the "
                  "machine (provider's panel) and run bootstrap again" % (d.port, port), file=sys.stderr)
            return 1
        print("== %s: login on port %d works; closing port %d" % (d.name, d.port, port))
        if streamed(d, "%ssh ~/ocw-kit/bootstrap.sh close-old-ports ~/ocw-kit" % sudo, d.bootstrap_user, d.port,
                    bool(sudo) and sys.stdin.isatty()) != 0:
            return 1
    ok = reachable(d)
    print("deploy user login: %s" % ("works" if ok else "FAILED"))
    ssh(d, "rm -rf ~/ocw-kit", user=d.bootstrap_user, port=d.port, check=False)
    return 0 if ok else 1


def git_id() -> str:
    def g(*args):
        return subprocess.run(["git", "-C", str(REPO), *args], capture_output=True, text=True).stdout.strip()
    sha = g("rev-parse", "--short=8", "HEAD") or "nogit"
    dirty = "-dirty" if g("status", "--porcelain", "--untracked-files=no") else ""
    ver = "0"
    m = re.search(r'^\[workspace\.package\][^\[]*?^version\s*=\s*"([^"]+)"', (REPO / "Cargo.toml").read_text(),
                  re.M | re.S)
    if m:
        ver = m.group(1)
    return "%s-%s%s-%s" % (ver, sha, dirty, time.strftime("%Y%m%dT%H%MZ", time.gmtime()))


def cmd_build(d: Deploy, a) -> int:
    builder = a.on or d.build_machine
    if subprocess.run([str(REPO / "scripts" / "remote.sh"), builder, "enabled"]).returncode != 0:
        return 3
    bid = git_id()
    target = "" if d.arch == "x86_64" else " --target aarch64-unknown-linux-gnu"
    plat = "linux-amd64" if d.arch == "x86_64" else "linux-arm64"
    exe = "target/release/ocw-server" if d.arch == "x86_64" else "target/aarch64-unknown-linux-gnu/release/ocw-server"
    # The portrait worker (spec 9.2.1 P4) rides in the same bundle: the
    # accounts service's machine runs it (accounts-deploy), never the game
    # server's deploy.
    portrait = exe.replace("ocw-server", "ocw-portrait")
    cmd = ("set -e; cargo build --release --locked -p ocw-server --bin ocw-server -p ocw-portrait --bin ocw-portrait%s; "
           "rm -rf target/deploy-bundle; "
           "scripts/fetch-livekit-server.sh %s target/deploy-bundle; cp %s %s target/deploy-bundle/; "
           "echo %s > target/deploy-bundle/BUNDLE; cd target/deploy-bundle; "
           "sha256sum ocw-server livekit-server ocw-portrait > SHA256SUMS; cat SHA256SUMS") % (target, plat, exe,
                                                                                            portrait, bid)
    print("building %s on %s (%s)" % (bid, builder, d.arch))
    if subprocess.run([str(REPO / "scripts" / "remote.sh"), builder, "run", cmd]).returncode != 0:
        return 1
    out = Path(a.out or Path(os.environ.get("TMPDIR") or "/home/claude/tmp") / "ocw-deploy" / bid)
    out.mkdir(parents=True, exist_ok=True)
    if subprocess.run([str(REPO / "scripts" / "remote.sh"), builder, "fetch", "target/deploy-bundle/", str(out)]).returncode:
        return 1
    sums = ocw_site.parse_sums((out / "SHA256SUMS").read_text(encoding="utf-8"))
    res = ocw_site.verify(out, sums, use_cache=False)
    if res["bad"] or res["missing"]:
        print("fetched bundle does not match its SHA256SUMS: %s" % " ".join(res["bad"] + res["missing"]),
              file=sys.stderr)
        return 1
    print("bundle %s in %s (checked); next: scripts/deploy-server.sh deploy %s %s" % (bid, out, d.name, out))
    return 0


def cmd_deploy(d: Deploy, a) -> int:
    usable(d)
    src = Path(a.dir)
    bid = (src / "BUNDLE").read_text(encoding="utf-8").strip() if (src / "BUNDLE").is_file() else src.name
    if not ocw_site.ID_RE.match(bid):
        print("bad bundle id %r" % bid, file=sys.stderr)
        return 2
    sums = ocw_site.parse_sums((src / "SHA256SUMS").read_text(encoding="utf-8"))
    if "ocw-server" not in sums:
        print("SHA256SUMS lists no ocw-server", file=sys.stderr)
        return 2
    files = {n: str(src / n) for n in sums}
    if not push_set(d, files, sums, "server/bin/%s" % bid, "bundle " + bid):
        return 1
    r = site(d, "activate-server", d.data_root, bid, check=False)
    site(d, "prune-server", d.data_root, check=False)
    site(d, "record-sync", d.data_root, "server", json.dumps({"bundle": bid, "ok": r.returncode == 0}), check=False)
    return r.returncode


def cmd_rollback(d: Deploy, a) -> int:
    usable(d)
    return site(d, "rollback-server", d.data_root, check=False).returncode


def world_files(pkg: Path) -> dict:
    """A package and what belongs to it: the manifest and the route files
    beside it that the manifest names."""
    files = {pkg.name: str(pkg)}
    man = Path(str(pkg) + ".manifest.json")
    if not man.is_file():
        raise ConfigError("%s missing" % man.name)
    files[man.name] = str(man)
    text = man.read_text(encoding="utf-8", errors="replace")
    for r in sorted(pkg.parent.glob("*.route")):
        if r.name in text:
            files[r.name] = str(r)
    return files


def cmd_deploy_world(d: Deploy, a) -> int:
    usable(d)
    files = {}
    for p in a.pkg:
        files.update(world_files(Path(p)))
    sums = {n: ocw_site.sha256_file(Path(p)) for n, p in files.items()}
    inc = "incoming/world-%s" % time.strftime("%Y%m%dT%H%M%S")
    if not push_set(d, files, sums, inc, "world set"):
        return 1
    args = ["install-world", d.data_root, "%s/%s" % (d.data_root, inc)] + (["--use", a.use] if a.use else [])
    r = site(d, *args, check=False)
    ssh(d, "rmdir %s 2>/dev/null || true" % shlex.quote("%s/%s" % (d.data_root, inc)), check=False)
    site(d, "record-sync", d.data_root, "world",
         json.dumps({"packages": sorted(n for n in files if n.endswith(".ocwpkg")), "ok": r.returncode == 0}),
         check=False)
    return r.returncode


def session_pairs(d: Deploy) -> list:
    """The entry's session values for config/server.env (`session`): the
    world, the server options, the route and the public IPv4 – a route or
    public host not given is removed (the defaults apply)."""
    return ["OCW_WORLD=%s" % d.world, "OCW_SERVER_ARGS=%s" % game_server_args(d),
            ('OCW_ROUTE="%s"' % d.route) if d.route else "OCW_ROUTE=",
            ("OCW_PUBLIC_HOST=%s" % d.public_host) if d.public_host else "OCW_PUBLIC_HOST="]


def cmd_session(d: Deploy, a) -> int:
    """config/server.env is written once by the bootstrap; this sends the
    entry's current world, server_args, route and public_host and restarts."""
    usable(d)
    return site(d, "set-session", d.data_root, *session_pairs(d), check=False).returncode


def cmd_rollback_world(d: Deploy, a) -> int:
    usable(d)
    return site(d, "rollback-world", d.data_root, a.name, check=False).returncode


def netcup_from_config(config_dir: Path) -> list:
    """(secret name, value) from deb's config/secrets.toml [netcup] – the
    keys of NETCUP_KEYS that are set (values never printed)."""
    p = config_dir / "secrets.toml"
    if not p.is_file():
        raise ConfigError("%s missing (its [netcup] example: config/secrets.example.toml)" % p)
    text = p.read_text(encoding="utf-8")
    try:
        import tomllib
        sec = tomllib.loads(text).get("netcup") or {}
    except ImportError:  # Python < 3.11: the plain `key = "value"` lines of [netcup]
        sec, here = {}, False
        for line in text.splitlines():
            line = line.strip()
            if line.startswith("["):
                here = line == "[netcup]"
            m = re.match(r'^([A-Za-z_]+)\s*=\s*"([^"]*)"\s*(?:#.*)?$', line) if here else None
            if m:
                sec[m.group(1)] = m.group(2)
    pairs = [(name, str(sec[k]).strip()) for k, name in NETCUP_KEYS if str(sec.get(k) or "").strip()]
    # A key with an API password is a legacy CCP key: acme.sh's dns_netcup
    # reads it as NC_Apikey_Legacy (NC_Apikey is the new REST key, which
    # cannot manage domains on netcup's classic DNS; 2026-11-29).
    names = {n for n, _ in pairs}
    # acme.sh 3.1.6 reads it as NC_Apikey_Legacy in one path and NC_Apikey in
    # another (the production run failed with only the first), so it gets both.
    if "NC_Apipw" in names and "NC_Apikey_Legacy" not in names:
        key = dict(pairs).get("NC_Apikey")
        if key:
            pairs = pairs + [("NC_Apikey_Legacy", key)]
    return pairs


def cmd_set_secret(d: Deploy, a) -> int:
    usable(d)
    if a.from_config:
        pairs = netcup_from_config(d.config_dir)
        if not pairs:
            print("config/secrets.toml has no [netcup] values: nothing changed", file=sys.stderr)
            return 1
    else:
        if not a.name or a.name not in SECRETS:
            print("known secrets: %s (or --from-config)" % " ".join(SECRETS), file=sys.stderr)
            return 2
        value = (getpass.getpass("%s (not shown): " % a.name) if sys.stdin.isatty()
                 else sys.stdin.readline().rstrip("\n"))
        pairs = [(a.name, value)]
    rc = 0
    for name, value in pairs:
        if not value or "\n" in value:
            print("%s: empty value: nothing changed" % name, file=sys.stderr)
            rc = 1
            continue
        r = ssh(d, "sudo -n %s/ocw-secret %s" % (LIB, name), stdin=value + "\n", check=False)
        print(masker(d)((r.stdout or r.stderr).strip()))
        rc |= r.returncode
    return rc


# Made on the server: the values stay in shell variables there and reach
# ocw-secret on stdin (printf is a shell builtin: never a process argument).
LIVEKIT_KEYS_SNIPPET = (
    "set -eu; k=OCW$(openssl rand -hex 6); s=$(openssl rand -hex 32); "
    "printf '%%s\\n' \"$k\" | sudo -n %(lib)s/ocw-secret OCW_LIVEKIT_API_KEY --no-restart; "
    "printf '%%s\\n' \"$s\" | sudo -n %(lib)s/ocw-secret OCW_LIVEKIT_API_SECRET --no-restart; "
    "unset k s")


def cmd_livekit_keys(d: Deploy, a) -> int:
    """Fixed keys for the separate LiveKit (voice = "livekit"): a key
    (OCW + 12 hex digits) and a 64-hex-digit secret, made on the server and
    stored in /etc/ocw/secrets.env – never printed, never on deb. Nothing
    is restarted (bootstrap / a restart of livekit and ocw-server uses them)."""
    usable(d)
    r = ssh(d, LIVEKIT_KEYS_SNIPPET % {"lib": LIB}, check=False)
    print(masker(d)((r.stdout + r.stderr).strip()))
    return r.returncode


def cmd_certs(d: Deploy, a) -> int:
    """The DNS challenge's certificate (acme_challenge = "dns-netcup"):
    --staging tries Let's Encrypt's staging CA (nothing installed), else
    the real certificate, installed for Caddy, which starts then."""
    usable(d)
    if d.acme_challenge != "dns-netcup":
        print("%s: acme_challenge is %r – Caddy gets its certificates itself" % (d.name, d.acme_challenge),
              file=sys.stderr)
        return 2
    sub = "status" if a.status else "issue" + (" --staging" if a.staging else "")
    return streamed(d, "sudo -n %s/ocw-acme %s" % (LIB, sub), d.user, d.port, False)


# ---- outgoing mail (spec 9.2 Q2)


def _mail_on(d: Deploy) -> bool:
    if d.mail not in ("send", "relay"):
        print("%s: mail is %r in machines.toml – set mail = \"relay\" or \"send\" (their commented examples: "
              "config/machines.example.toml)" % (d.name, d.mail), file=sys.stderr)
        return False
    return True


def relay_ready(d: Deploy) -> str:
    """mail = "relay": the sasl_passwd line (secret) once machines.toml's
    relay keys and secrets.toml's password are filled in; ConfigError
    naming the keys still to fill in (never a value)."""
    left = d.relay_unfilled()
    if left:
        raise ConfigError("%s: the mail relay is not filled in yet: fill in %s in %s (entry %s)"
                          % (d.name, ", ".join(left), d.config_dir / "machines.toml", d.name))
    return sasl_line(d, relay_password(d.config_dir))


def cmd_mail_setup(d: Deploy, a) -> int:
    """A send-only Postfix (loopback only) on the server – with OpenDKIM
    (mail = "send") or through the authenticated relay (mail = "relay"):
    the plan first, then – asked – the change with sudo (mail-setup.sh).
    The relay's login reaches the server only for `apply`, on ssh's stdin
    into the kit folder (0600), from where mail-setup.sh installs it as
    /etc/postfix/sasl_passwd (root 0600) and deletes it."""
    usable(d)
    if not _mail_on(d):
        return 2
    login = None
    try:
        if d.mail == "relay":
            login = relay_ready(d)
        imap_pw = imap_ready(d)
    except ConfigError as e:
        print(str(e), file=sys.stderr)
        return 2
    m = masker(d)
    with tempfile.TemporaryDirectory(prefix="ocw-mail-kit-") as tmp:
        kit = Path(tmp) / "kit"
        render_mail(d, kit)
        tar = subprocess.run(["tar", "-cf", "-", "-C", str(kit), "."], capture_output=True, check=True).stdout
        subprocess.run(d.ssh_base() + [d.target(), "rm -rf ~/ocw-mail-kit && mkdir -m 0700 ~/ocw-mail-kit && "
                                                   "tar -xf - -C ~/ocw-mail-kit"], input=tar, check=True)
    print("== %s: mail plan (no change yet)" % d.name)
    r = ssh(d, "sh ~/ocw-mail-kit/mail-setup.sh plan ~/ocw-mail-kit", check=False)
    for line in (r.stdout + r.stderr).splitlines():
        print(m(line))
    if r.returncode != 0 or a.dry_run:
        ssh(d, "rm -rf ~/ocw-mail-kit", check=False)
        return r.returncode
    if not a.yes:
        ans = input("apply this on %s with sudo (it may ask for the password)? [y/N] " % d.name)
        if ans.strip().lower() != "y":
            print("nothing changed")
            ssh(d, "rm -rf ~/ocw-mail-kit", check=False)
            return 1
    if login is not None:
        r = ssh(d, "umask 077 && cat > ~/ocw-mail-kit/sasl_passwd", stdin=login, check=False)
        login = None
        if r.returncode != 0:
            print("could not hand the relay login to the kit: nothing changed", file=sys.stderr)
            ssh(d, "rm -rf ~/ocw-mail-kit", check=False)
            return 1
    if imap_pw is not None:
        # Only on ssh's stdin (never an argument); mail-setup.sh installs it
        # as /etc/ocw/mail/imap-password (root 0600) and deletes this copy.
        r = ssh(d, "umask 077 && cat > ~/ocw-mail-kit/imap_password", stdin=imap_pw + "\n", check=False)
        imap_pw = None
        if r.returncode != 0:
            print("could not hand the IMAP password to the kit: nothing changed", file=sys.stderr)
            ssh(d, "rm -rf ~/ocw-mail-kit", check=False)
            return 1
    print("== %s: apply" % d.name)
    tty = sys.stdin.isatty()
    sudo = "sudo -p '[sudo] password: ' " if tty else "sudo -n "
    rc = streamed(d, "%ssh ~/ocw-mail-kit/mail-setup.sh apply ~/ocw-mail-kit" % sudo, d.user, d.port, tty)
    ssh(d, "rm -rf ~/ocw-mail-kit", check=False)
    if rc == 0 and d.mail_imap == "on":
        print("receiving: every 5 minutes into %s/inbox; read it with scripts/deploy-server.sh mail-inbox %s"
              % (m(mail_dir(d)), d.name))
    if rc == 0 and d.mail == "relay":
        print("next: scripts/deploy-server.sh mail-test %s --local, then mail-test %s --to ADDR "
              "(no DNS change: the relay's domain has its own SPF and DKIM)" % (d.name, d.name))
    elif rc == 0:
        print("next: scripts/deploy-server.sh mail-dns %s --dry-run, then mail-dns %s, then mail-test %s --local"
              % (d.name, d.name, d.name))
    return rc


def cmd_mail_test(d: Deploy, a) -> int:
    """--local: the checks on the server that send nothing out (postfix
    check, opendkim-testkey, a signed mail to root@localhost); --to ADDR:
    one real test mail to an address the user gave."""
    usable(d)
    if not _mail_on(d):
        return 2
    left = d.relay_unfilled()
    if left:
        print("%s: the mail relay is not filled in yet: fill in %s in %s (entry %s), then mail-setup"
              % (d.name, ", ".join(left), d.config_dir / "machines.toml", d.name), file=sys.stderr)
        return 2
    if bool(a.to) == bool(a.local):
        print("mail-test: give --to ADDR (a real mail) or --local (nothing leaves the machine)", file=sys.stderr)
        return 2
    if a.to and not re.fullmatch(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}", a.to):
        print("mail-test: --to is not a plain e-mail address", file=sys.stderr)
        return 2
    sub = "selftest" if a.local else "send %s" % shlex.quote(a.to)
    return streamed(d, "sudo -n %s/ocw-mail %s" % (LIB, sub), d.user, d.port, False)


def dkim_record(d: Deploy) -> str:
    """The DKIM public key record made by mail-setup (public; the private
    key never leaves the server)."""
    r = ssh(d, "cat /etc/ocw/mail/dkim-%s.txt" % shlex.quote(d.dkim_selector), check=False)
    if r.returncode != 0 or not r.stdout.strip():
        raise RuntimeError("%s has no DKIM key for selector %s yet: run mail-setup first" % (d.name, d.dkim_selector))
    return r.stdout.strip()


def netcup_client(d: Deploy):
    """The CCP API client with deb's config/secrets.toml [netcup] (the
    legacy key: api_key_legacy, else api_key; never printed)."""
    import netcup_dns
    pairs = dict(netcup_from_config(d.config_dir))
    key = pairs.get("NC_Apikey_Legacy") or pairs.get("NC_Apikey") or ""
    return netcup_dns.Client(pairs.get("NC_CID", ""), key, pairs.get("NC_Apipw", ""))


def _short(v: str) -> str:
    return v if len(v) <= 90 else "%s…%s (%d characters)" % (v[:60], v[-12:], len(v))


def cmd_mail_dns(d: Deploy, a) -> int:
    """The sender domain's SPF, DKIM and DMARC records at netcup: read the
    zone (saved as a backup, never printed), add or update only these three
    TXT records, never delete; then check them with dig."""
    import netcup_dns
    usable(d)
    if not _mail_on(d):
        return 2
    if d.mail == "relay":
        print("%s: mail = \"relay\" – no DNS change: mail goes out as mail_from through the relay, so SPF, DKIM\n"
              "and DMARC are the From domain's own (its mail service's records, already there). The records\n"
              "mail-dns wrote for direct sending stay as they are; they matter again with mail = \"send\"."
              % d.name)
        return 0
    dom, zone = d.sender_domain(), d.zone()
    wanted = netcup_dns.mail_records(dom, zone, d.dkim_selector, dkim_record(d))
    if a.verify_only:
        return _mail_dns_verify(zone, wanted, a.wait)
    with netcup_client(d) as c:
        info = c.zone(zone)
        recs = c.records(zone)
        bdir = Path(os.environ.get("OCW_NETCUP_BACKUP_DIR") or "/home/claude/tmp/netcup-dns-backups")
        saved = netcup_dns.backup(zone, info, recs, bdir)
        print("zone %s read: %d records, saved to %s (not shown)" % (zone, len(recs), saved))
        changes = netcup_dns.plan_changes(recs, wanted)
        print("== %s: the mail records of %s in the zone %s%s" % (d.name, dom, zone, " (dry run)" if a.dry_run else ""))
        for action, w, _ in changes:
            print("  %-6s %-28s TXT %s" % (action, w["host"], _short(w["value"])))
        print("  (DMARC without rua=: no mailbox is chosen for aggregate reports, and %s receives no mail)" % dom)
        todo = netcup_dns.update_set(changes)
        if a.dry_run:
            print("dry run: nothing changed")
            return 0
        if todo:
            c.update(zone, todo)
            print("netcup: %d record(s) added / updated; no other record touched" % len(todo))
        else:
            print("nothing to change: all three are there")
    return _mail_dns_verify(zone, wanted, a.wait)


def _mail_dns_verify(zone: str, wanted: list, wait: int) -> int:
    """dig against the zone's authoritative servers (each must answer all
    three) and public resolvers (may lag behind their cache); waits up to
    `wait` seconds for the authoritative ones."""
    import netcup_dns
    auth = netcup_dns.nameservers(zone)
    end = time.time() + max(0, wait)
    while True:
        res = netcup_dns.verify(zone, wanted)
        ok = bool(auth) and all(res.get(s) and all(res[s].values()) for s in auth)
        if ok or time.time() >= end:
            break
        time.sleep(30)
    for server, hosts in res.items():
        kind = "authoritative" if server in auth else "public resolver"
        print("  %-22s %-15s %s" % (server, kind, "  ".join("%s %s" % (h, "yes" if v else "no")
                                                             for h, v in hosts.items())))
    print("every authoritative server answers the three records" if ok
          else "not yet on every authoritative server (netcup publishes changes within minutes to an hour; "
               "check again: mail-dns MACHINE --verify-only --wait 900)")
    return 0 if ok else 1


# ---- OCW-ART

ART_AREAS = ("days", "videos", "gallery", "media")
ART_FILES = "www/files/art"  # on files_domain: /art/AREA/… (OCW-ART ART-PROJECT 6.4)
ART_SITE = "www/art/site"  # on art_domain: the standalone site


def art_dir(a) -> Path:
    if a.art:
        return Path(a.art)
    if os.environ.get("OCW_ART_DIR"):
        return Path(os.environ["OCW_ART_DIR"])
    import dashboard
    return dashboard.main_checkout(REPO).parent / "OCW-ART"


def art_plan(path: Path) -> dict:
    """OCW-ART's publish plan (build-history/.work/server/publish.json, written
    by `diary.py publish` / `diary.py stage`): per area {name: {path, size,
    sha256, source}} and the built site. Names are checked like every set."""
    try:
        plan = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as e:
        raise ConfigError("no publish plan %s (%s): run `make publish` or `./diary.py stage` in OCW-ART first"
                          % (path, type(e).__name__)) from None
    areas = plan.get("areas") or {}
    for area, files in areas.items():
        if area not in ART_AREAS:
            raise ValueError("publish plan: unknown area %r" % area)
        for name, e in files.items():
            if not ocw_site.safe_name(name) or not re.fullmatch(r"[0-9a-f]{64}", str(e.get("sha256", ""))):
                raise ValueError("publish plan: bad entry in %s" % area)
    return plan


def cmd_art_sync(d: Deploy, a) -> int:
    """The art project's files to files_domain /art/ and its site to
    art_domain (OCW-ART's publish plan); --files / --site: only that part."""
    usable(d)
    if not d.art_domain or not d.files_domain:
        print("%s needs art_domain and files_domain for the art project" % d.name, file=sys.stderr)
        return 2
    art = art_dir(a)
    plan = art_plan(Path(a.plan) if a.plan else art / "build-history" / ".work" / "server" / "publish.json")
    do_files = not a.site or a.files
    do_site = (not a.files or a.site) and not a.no_site
    ok, counts = True, {}
    if do_files:
        for area in ART_AREAS:
            entries = (plan.get("areas") or {}).get(area) or {}
            if not entries:
                continue
            files = {n: e["path"] for n, e in entries.items()}
            sums = {n: e["sha256"] for n, e in entries.items()}
            counts[area] = len(files)
            print("art %s: %d file(s), %.2f GB" % (area, len(files), sum(e.get("size", 0) for e in entries.values()) / 1e9))
            ok &= push_set(d, files, sums, "%s/%s" % (ART_FILES, area), "art " + area, dry=a.dry_run)
        manifest = art / "build-history" / "MANIFEST.tsv"
        if not a.dry_run:
            if manifest.is_file():
                put_text(d, "%s/MANIFEST.tsv" % ART_FILES, manifest.read_text(encoding="utf-8"))
            r = site(d, "art-index", "%s/%s" % (d.data_root, ART_FILES), plan.get("files_base_url", ""),
                     check=False)
            ok &= r.returncode == 0
    if do_site:
        site_dir = Path(plan.get("site") or art / "build-history" / ".work" / "gallery" / "site")
        if (site_dir / "index.html").is_file():
            ssh(d, "mkdir -p %s" % shlex.quote("%s/%s" % (d.data_root, ART_SITE)))
            rc = rsync(d, [str(site_dir) + "/"], ART_SITE, ["--delete"], dry=a.dry_run)
            print("art: site %s" % ("synced" if rc == 0 else "FAILED (exit %d)" % rc))
            ok &= rc == 0
        else:
            print("art: no built site (%s/index.html): skipped" % site_dir)
    if not a.dry_run:
        site(d, "record-sync", d.data_root, "art", json.dumps({"files": counts, "site": do_site, "ok": bool(ok)}),
             check=False)
    return 0 if ok else 1


def cmd_art_prune(d: Deploy, a) -> int:
    """Deletes the withheld files (OCW-ART's withheld.txt) – and with
    --not-in-plan the files of media/, gallery/ and days/ its publish plan
    does not name – from files_domain /art/, then writes each folder's
    SHA256SUMS, the indexes and MANIFEST.tsv again (as art-sync does);
    --dry-run lists them and changes nothing. art-sync never deletes."""
    usable(d)
    if not d.files_domain:
        print("%s needs files_domain for the art project's files" % d.name, file=sys.stderr)
        return 2
    art = art_dir(a)
    wpath = Path(a.withheld) if a.withheld else art / "build-history" / "withheld.txt"
    try:
        withheld = [n for n in (l.split("#", 1)[0].strip() for l in wpath.read_text(encoding="utf-8").splitlines())
                    if n]
    except OSError as e:
        raise ConfigError("no withheld list %s (%s)" % (wpath, type(e).__name__)) from None
    spec: dict = {"withheld": withheld}
    plan = {}
    if a.not_in_plan:
        plan = art_plan(Path(a.plan) if a.plan else art / "build-history" / ".work" / "server" / "publish.json")
        spec["keep"] = {area: sorted((plan.get("areas") or {}).get(area) or {}) for area in ART_AREAS}
    print("art-prune: %d withheld file(s) listed%s%s" % (len(withheld), ", files not in the publish plan too"
                                                       if a.not_in_plan else "", " (dry run)" if a.dry_run else ""))
    rel = "kit/art-prune.json"
    put_text(d, rel, json.dumps(spec))
    try:
        args = ["art-prune", "%s/%s" % (d.data_root, ART_FILES), "%s/%s" % (d.data_root, rel)]
        r = site(d, *(args + (["--dry-run"] if a.dry_run else [])), check=False)
    finally:
        ssh(d, "rm -f %s" % shlex.quote("%s/%s" % (d.data_root, rel)), check=False)
    ok = r.returncode == 0
    if a.dry_run:
        print("dry run: nothing changed")
        return 0 if ok else 1
    manifest = art / "build-history" / "MANIFEST.tsv"
    if manifest.is_file():
        put_text(d, "%s/MANIFEST.tsv" % ART_FILES, manifest.read_text(encoding="utf-8"))
    base = plan.get("files_base_url", "") if plan else ""
    ok &= site(d, "art-index", "%s/%s" % (d.data_root, ART_FILES), base, check=False).returncode == 0
    site(d, "record-sync", d.data_root, "art-prune", json.dumps({"ok": bool(ok)}), check=False)
    return 0 if ok else 1


# ---- the home page (spec 9.2 H1)

HOME_LEGAL = ("imprint.html", "privacy.html", "datenschutz.html")  # filled in there (home-legal)


def _home_build():
    """deploy/server/home/build.py as the module ocw_home_build (loaded once)."""
    if "ocw_home_build" not in sys.modules:
        import importlib.util
        spec = importlib.util.spec_from_file_location("ocw_home_build", HERE / "home" / "build.py")
        mod = importlib.util.module_from_spec(spec)
        sys.modules["ocw_home_build"] = mod
        spec.loader.exec_module(mod)
    return sys.modules["ocw_home_build"]


def build_home(d: Deploy, out: Path, version: str | None = None) -> list:
    """The home page for this machine into `out` (its files and art domains
    in the links; Log in and Create an account to the accounts service's
    pages when it is on); returns the site check's problems."""
    hb = _home_build()
    hb.build(out, version or hb.release_version(),
             d.https_url(d.files_domain) if d.files_domain else hb.FILES_URL,
             d.https_url(d.art_domain) if d.art_domain else hb.ART_URL,
             accounts_url=accounts_issuer(d) if accounts_on(d) else None)
    return hb.check(out)


def home_sync(d: Deploy, version: str | None = None, dry: bool = False) -> bool:
    """Builds the home page here, sends it to DATA_ROOT/www/home (rsync
    --delete; the legal pages filled in there are kept), checks it there
    against its SHA256SUMS and fills in the legal pages from the server's
    config/home.toml."""
    with tempfile.TemporaryDirectory(prefix="ocw-home-") as tmp:
        out = Path(tmp) / "site"
        try:
            problems = build_home(d, out, version)
        except (OSError, ValueError) as e:
            problems = ["the build failed: %s" % e]
        for p in problems:
            print("home: %s" % p, file=sys.stderr)
        if problems:
            print("home: the page has problems: not sent", file=sys.stderr)
            return False
        n = sum(1 for p in out.rglob("*") if p.is_file())
        print("home: %d file(s) built" % n)
        dest = "%s/%s" % (d.data_root, HOME_DIR)
        ssh(d, "mkdir -p %s" % shlex.quote(dest))
        # Kept there: the filled-in legal pages and the contact e-mail's
        # images (sent by home-imprint, never built from git).
        keep = ["--filter=P /%s" % n for n in HOME_LEGAL + tuple(ocw_site.CONTACT_IMAGES.values())
                + (".ocw-verified.json",)]
        rc = rsync(d, [str(out) + "/"], HOME_DIR, ["--delete"] + keep, dry=dry)
    if dry:
        return rc == 0
    ok = rc == 0
    if ok:
        r = site(d, "verify", dest, "%s/SHA256SUMS" % dest, "--delete-bad", check=False)
        ok = r.returncode == 0
        ok &= site(d, "home-legal", d.data_root, check=False).returncode == 0
    print("home: %s" % ("synced" if ok else "FAILED (run again)"))
    site(d, "record-sync", d.data_root, "home", json.dumps({"files": n, "ok": bool(ok)}), check=False)
    # The headings' fonts at /fonts/ (spec 3.2.7 *Brand font*).
    ok &= fonts_sync(d)
    return ok


def cmd_home_sync(d: Deploy, a) -> int:
    usable(d)
    if not d.game_domain:
        print("%s has no game_domain: no home page" % d.name, file=sys.stderr)
        return 2
    return 0 if home_sync(d, a.version, a.dry_run) else 1


def home_pairs(a) -> list:
    """--set KEY=VALUE … and --from FILE (a home.toml's [imprint]) → pairs."""
    pairs = []
    if a.from_file:
        pairs += sorted(ocw_site.home_values_file(Path(a.from_file)).items(),
                        key=lambda kv: [k for k, _ in ocw_site.HOME_KEYS].index(kv[0]))
    for s in a.set or []:
        k, sep, v = s.partition("=")
        if not sep:
            raise ValueError("--set KEY=VALUE")
        pairs.append((k.strip(), v))
    known = dict(ocw_site.HOME_KEYS)
    for k, _ in pairs:
        if k not in known:
            raise ValueError("unknown key %r (known: %s)" % (k, " ".join(known)))
    return pairs


def cmd_home_imprint(d: Deploy, a) -> int:
    """The operator's details for the imprint and the privacy pages into
    the server's DATA_ROOT/config/home.toml (never in git, values never
    printed), then the legal pages filled in again; lists what is missing."""
    usable(d)
    pairs = home_pairs(a)
    with tempfile.TemporaryDirectory(prefix="ocw-contact-") as tmp:
        # The contact e-mail only as an image (9.2 H1): rendered here first,
        # so a missing ffmpeg / drawtext refuses before anything is set.
        email = [v for k, v in pairs if k == "email"]
        images = []
        if email and email[-1].strip():
            try:
                _home_build().write_contact_images(email[-1], Path(tmp))
            except Exception as e:  # ContactImageError, OSError
                print("home-imprint: %s" % e, file=sys.stderr)
                return 2
            images = [str(Path(tmp) / n) for n in ocw_site.CONTACT_IMAGES.values()]
        if pairs:
            put_text(d, "kit/ocw_site.py", (KIT / "ocw_site.py").read_text(encoding="utf-8"))
        rc = 0
        if images:
            ssh(d, "mkdir -p %s" % shlex.quote("%s/%s" % (d.data_root, HOME_DIR)))
            rc |= rsync(d, images, HOME_DIR)
            print("home: the contact e-mail's images sent (%s)" % ", ".join(ocw_site.CONTACT_IMAGES.values()))
        elif email:
            ssh(d, "rm -f %s" % " ".join(shlex.quote("%s/%s/%s" % (d.data_root, HOME_DIR, n))
                                        for n in ocw_site.CONTACT_IMAGES.values()), check=False)
    for k, v in pairs:
        cmd = "python3 %s/kit/ocw_site.py home-set %s %s" % (shlex.quote(d.data_root), shlex.quote(d.data_root),
                                                            shlex.quote(k))
        r = ssh(d, cmd, stdin=v + "\n", check=False)
        print(masker(d)(((r.stdout or "") + (r.stderr or "")).strip()))
        rc |= r.returncode
    r = site(d, "home-legal", d.data_root, check=False)
    return rc or r.returncode


# ---- downloads

WORLD_FILE = re.compile(r"^(ocw-world-.+\.zip|.+-osm-source\.zip|.+\.ocwpkg|.+\.ocwpkg\.manifest\.json|.+\.route|"
                        r".+\.latest|.+\.manifest\.json|preview-worlds\.json)$")
RELEASE_VERSION = re.compile(r"OpenCyclingWorld-(?:Studio-)?(\d+\.\d+\.\d+)-")


def release_version(names) -> str | None:
    vs = {m.group(1) for n in names for m in [RELEASE_VERSION.match(n)] if m}
    return vs.pop() if len(vs) == 1 else None


def cmd_publish_release(d: Deploy, a) -> int:
    usable(d)
    if not d.files_domain:
        print("%s has no files_domain: no download area" % d.name, file=sys.stderr)
        return 2
    src = Path(a.dir)
    sums = ocw_site.parse_sums((src / "SHA256SUMS").read_text(encoding="utf-8"))
    ver = a.version or release_version(sums)
    if not ver or not re.fullmatch(r"\d+\.\d+\.\d+", ver):
        print("no single release version in the file names: give --version X.Y.Z", file=sys.stderr)
        return 2
    files = {n: str(src / n) for n in sums}
    ok = push_set(d, files, sums, "www/files/releases/v%s" % ver, "release v" + ver)
    if ok and not a.no_latest:
        site(d, "latest", d.data_root, "releases", d.https_url(d.files_domain), check=False)
    site(d, "record-sync", d.data_root, "releases", json.dumps({"version": ver, "files": len(files), "ok": ok}),
         check=False)
    if ok and not a.no_latest and d.game_domain and not home_sync(d, version=ver):
        # The home page names the new version in its download links (9.2 H1).
        print("home: not updated: run `home-sync %s --version %s` again" % (d.name, ver), file=sys.stderr)
    return 0 if ok else 1


PACKAGE_PATH = re.compile(r"^pkg/[A-Za-z0-9][A-Za-z0-9._/-]*$")


def world_packages(src: Path):
    """The files of a publish tree to send (relative names) and its
    catalogue, or an error: only a signed catalogue, every file it names
    here, nothing outside pkg/."""
    cat = src / "catalogue.json"
    if not cat.is_file():
        return None, "%s: no catalogue.json – run `world-builder catalogue %s --key KEY` first" % (src, src)
    try:
        doc = json.loads(cat.read_text(encoding="utf-8"))
    except ValueError as e:
        return None, "catalogue.json: %s" % e
    if not isinstance(doc, dict) or "key" not in doc or "signature" not in doc:
        return None, "catalogue.json is not signed: the apps refuse an unsigned catalogue"
    names = sorted(str(p.relative_to(src)).replace(os.sep, "/") for p in (src / "pkg").rglob("*")
                   if p.is_file() and not any(part.startswith(".") for part in p.relative_to(src).parts))
    bad = [n for n in names if not PACKAGE_PATH.match(n) or ".." in n.split("/")]
    if bad:
        return None, "not a package path: %s" % " ".join(bad[:5])
    signed = doc.get("signed") or {}
    wanted = []
    for w in signed.get("worlds", []):
        for f in [w.get("package") or {}, w.get("manifest") or {}]:
            if f.get("path"):
                wanted.append(f["path"])
    missing = [p for p in wanted if p not in names]
    if missing:
        return None, "the catalogue names files that are not here: %s" % " ".join(missing[:5])
    return names, None


def cmd_publish_world_packages(d: Deploy, a) -> int:
    usable(d)
    if not d.files_domain:
        print("%s has no files_domain: no download area" % d.name, file=sys.stderr)
        return 2
    src = Path(a.dir)
    names, err = world_packages(src)
    if err:
        print(err, file=sys.stderr)
        return 2
    # The grid versions the catalogue lists must be on the site already
    # (publish-grid first): it never names a root that is not there.
    signed = json.loads((src / "catalogue.json").read_text(encoding="utf-8")).get("signed") or {}
    for v in (signed.get("grid") or {}).get("versions") or []:
        path, want = str(v.get("root", {}).get("path", "")), str(v.get("root", {}).get("sha256", ""))
        if not ocw_site.safe_name(path) or not path.startswith("grid/"):
            print("catalogue.json: not a grid root's path: %r" % path, file=sys.stderr)
            return 2
        q = shlex.quote("%s/www/files/worlds/%s" % (d.data_root, path))
        got = ssh(d, "sha256sum %s 2>/dev/null || true" % q).stdout.split()
        if not got or got[0] != want:
            print("catalogue.json lists grid version %s, which is not on %s as listed: publish-grid %s "
                  "DIR/grid/%s first" % (v.get("version"), d.name, d.name, v.get("version")), file=sys.stderr)
            return 2
    sums = {n: ocw_site.sha256_file(str(src / n)) for n in names}
    if not names:
        ok = True
    else:
        ok = push_set(d, {n: str(src / n) for n in names}, sums, "www/files/worlds", "world packages")
    if ok:
        # The catalogue last: it never names a file that is not there yet.
        cat = {"catalogue.json": ocw_site.sha256_file(str(src / "catalogue.json"))}
        ok = push_set(d, {"catalogue.json": str(src / "catalogue.json")}, cat, "www/files/worlds",
                      "world catalogue")
    site(d, "record-sync", d.data_root, "worlds",
         json.dumps({"set": "packages", "files": len(names) + 1, "ok": ok}), check=False)
    return 0 if ok else 1


def cmd_publish_worlds(d: Deploy, a) -> int:
    if getattr(a, "packages", False):
        return cmd_publish_world_packages(d, a)
    usable(d)
    if not d.files_domain:
        print("%s has no files_domain: no download area" % d.name, file=sys.stderr)
        return 2
    src = Path(a.dir)
    sums = ocw_site.parse_sums((src / "SHA256SUMS").read_text(encoding="utf-8"))
    names = [n for n in sums if WORLD_FILE.match(n) and "/" not in n]
    if not names:
        print("no world files (ocw-world-*.zip, *-osm-source.zip, *.ocwpkg, …) in SHA256SUMS", file=sys.stderr)
        return 2
    vs = {m.group(1) for n in names for m in [re.match(r"ocw-world-.+-(\d+\.\d+\.\d+)\.zip$", n)] if m}
    name = a.set or (vs.pop() if len(vs) == 1 else src.name)
    if not ocw_site.ID_RE.match(name):
        print("bad set name %r: give --set NAME" % name, file=sys.stderr)
        return 2
    files = {n: str(src / n) for n in names}
    ok = push_set(d, files, {n: sums[n] for n in names}, "www/files/worlds/%s" % name, "worlds " + name)
    if ok and not a.no_latest:
        site(d, "latest", d.data_root, "worlds", d.https_url(d.files_domain), check=False)
    site(d, "record-sync", d.data_root, "worlds", json.dumps({"set": name, "files": len(files), "ok": ok}),
         check=False)
    return 0 if ok else 1


# ---- the global grid (spec 4.7.4 S-3e): files_domain /worlds/grid/

GRID_DIR = ocw_site.GRID_DIR
GRID_MANIFEST = re.compile(r"^manifests/([0-9a-f]{64})\.json$")


def grid_version_dir(src: Path) -> Path | None:
    """DIR itself when it holds a root.json, else the version its `latest`
    names (a grid folder as world-builder grid-root --latest leaves it)."""
    if (src / "root.json").is_file():
        return src
    try:
        v = (src / "latest").read_text(encoding="utf-8").strip()
    except OSError:
        return None
    return src / v if ocw_site.grid_version_ok(v) and (src / v / "root.json").is_file() else None


def grid_plan(vdir: Path):
    """The plan of a version folder, or an error: the signed root, every
    block manifest it names (size and SHA-256 as the root says), every
    file those name (size and SHA-256 as the manifest says) – all checked
    here before anything is sent. Returns (plan, files {sha: local path},
    manifests {sha: local path}, error)."""
    raw = (vdir / "root.json").read_bytes()
    try:
        doc = json.loads(raw.decode("utf-8"))
    except ValueError as e:
        return None, None, None, "root.json: %s" % e
    signed = doc.get("signed") if isinstance(doc, dict) else None
    if not isinstance(signed, dict):
        return None, None, None, "root.json is not a root manifest"
    if "key" not in doc or "signature" not in doc:
        return None, None, None, ("root.json is not signed: the apps refuse an unsigned grid from the network "
                                  "(world-builder grid-root DIR --key KEY)")
    version = str(signed.get("version") or "")
    if not ocw_site.grid_version_ok(version):
        return None, None, None, "root.json: %r is not a world version" % version
    files: dict = {}  # path in the version -> sha
    local: dict = {}  # sha -> local path
    sizes: dict = {}
    mans: dict = {}
    counts = {"tiles": 0, "blocks": 0, "lod": 0}
    for ref in signed.get("manifests") or []:
        path, sha, size = ref.get("path", ""), str(ref.get("sha256", "")), ref.get("size")
        m = GRID_MANIFEST.match(path)
        if not m or m.group(1) != sha:
            return None, None, None, "root.json names a block manifest outside manifests/<sha256>.json: %r" % path
        mp = vdir / path
        if not mp.is_file() or mp.stat().st_size != size or ocw_site.sha256_file(mp) != sha:
            return None, None, None, "%s: missing or not the file the root names" % path
        mans[sha] = str(mp)
        try:
            bm = json.loads(mp.read_text(encoding="utf-8"))
        except ValueError as e:
            return None, None, None, "%s: %s" % (path, e)
        for kind in ("blocks", "tiles", "lod"):
            for e in bm.get(kind) or []:
                rel, h, n = e.get("path", ""), str(e.get("sha256", "")), e.get("size")
                if not ocw_site.grid_file_ok(rel) or not ocw_site._HEX64.match(h) or not isinstance(n, int):
                    return None, None, None, "%s: not a file of a version: %r" % (path, rel)
                if files.get(rel, h) != h:
                    return None, None, None, "%s is listed twice with two hashes" % rel
                files[rel] = h
                local[h] = str(vdir / rel)
                sizes[h] = n
                counts[kind] += 1
    plan = {"format": 1, "version": version, "root_sha256": hashlib.sha256(raw).hexdigest(),
            "created_unix_s": signed.get("created_unix_s"),
            "zones": [z.get("zone") for z in signed.get("zones") or [] if isinstance(z, dict)],
            "files": dict(sorted(files.items())), "manifests": sorted(mans), **counts,
            "bytes": sum(sizes.values())}
    # Every file here, by its size and hash (a cache skips unchanged ones).
    missing = sorted(rel for rel, h in files.items()
                     if not (vdir / rel).is_file() or os.path.getsize(vdir / rel) != sizes[h])
    if missing:
        return None, None, None, "%d file(s) the manifests name are missing or of another size here: %s" % (
            len(missing), " ".join(missing[:5]))
    bad = local_verify({rel: str(vdir / rel) for rel in files}, files, "grid-" + version)
    if bad:
        return None, None, None, "%d file(s) here do not match their manifest: %s" % (len(bad), " ".join(bad[:5]))
    return plan, local, mans, None


def grid_stage(plan: dict, local: dict, mans: dict, vdir: Path) -> Path:
    """A folder of links laid out as on the server – objects/AA/SHA,
    manifests/SHA.json, .incoming/VERSION/{plan,root}.json; rsync
    (--copy-links) sends the files they point at."""
    stage = Path(tempfile.mkdtemp(prefix="ocw-grid-stage-"))
    for sha, p in local.items():
        q = stage / "objects" / ocw_site.grid_object_name(sha)
        q.parent.mkdir(parents=True, exist_ok=True)
        os.symlink(os.path.abspath(p), q)
    (stage / "manifests").mkdir()
    for sha, p in mans.items():
        os.symlink(os.path.abspath(p), stage / "manifests" / ("%s.json" % sha))
    inc = stage / ".incoming" / plan["version"]
    inc.mkdir(parents=True)
    (inc / "plan.json").write_text(json.dumps(plan, indent=1) + "\n", encoding="utf-8")
    shutil.copyfile(vdir / "root.json", inc / "root.json")
    return stage


def rsync_listed(d: Deploy, src: str, dest_rel: str, extra=()) -> tuple:
    """rsync -n -i (changes nothing there): the files it would send."""
    dest = "%s:%s/%s" % (d.target(), d.data_root, dest_rel.strip("/"))
    argv = [os.environ.get("OCW_DEPLOY_RSYNC", "rsync"), "-rlt", "-n", "-i", "-e", rsync_e(d)] + list(extra) + [
        src, dest + "/"]
    r = subprocess.run(argv, capture_output=True, text=True)
    sent = [l.split(" ", 1)[1] for l in (r.stdout or "").splitlines() if l[:2] in ("<f", ">f") and " " in l]
    return r.returncode, sent


def cmd_publish_grid(d: Deploy, a) -> int:
    """A signed grid version to files_domain /worlds/grid/ (spec 4.7.4
    S-3e): checked here, sent by content (rsync --ignore-existing of the
    objects named by their SHA-256: a file unchanged since an earlier
    version is never sent again), checked there, made there as one folder
    of hard links renamed into place, latest moved last."""
    usable(d)
    if not d.files_domain:
        print("%s has no files_domain: no download area" % d.name, file=sys.stderr)
        return 2
    vdir = grid_version_dir(Path(a.dir))
    if vdir is None:
        print("%s: no root.json (and no latest naming a version with one) – world-builder grid-root DIR "
              "--key KEY first" % a.dir, file=sys.stderr)
        return 2
    plan, local, mans, err = grid_plan(vdir)
    if err:
        print("publish-grid: %s" % err, file=sys.stderr)
        return 2
    v = plan["version"]
    url = "%s/worlds/grid/" % d.https_url(d.files_domain).rstrip("/")
    print("publish-grid %s: version %s (zones %s): %d tiles, %d graph blocks, %d L1 / L2 tiles in %d block "
          "manifest(s), %.1f MB; root %s…" % (d.name, v, ", ".join(plan["zones"]) or "-", plan["tiles"],
                                              plan["blocks"], plan["lod"], len(mans), plan["bytes"] / 1e6,
                                              plan["root_sha256"][:12]), flush=True)
    stage = grid_stage(plan, local, mans, vdir)
    try:
        sent_args = ["--ignore-existing", "--copy-links", "--exclude=/.incoming"]
        if a.dry_run:
            rc, sent = rsync_listed(d, str(stage) + "/", GRID_DIR, sent_args)
            sizes = {"objects/" + ocw_site.grid_object_name(h): os.path.getsize(p) for h, p in local.items()}
            sizes.update({"manifests/%s.json" % h: os.path.getsize(p) for h, p in mans.items()})
            new_bytes = sum(sizes.get(n, 0) for n in sent)
            print("[plan] send %d of %d file(s), %.1f MB (the others are there already, by their SHA-256)"
                  % (len(sent), len(sizes), new_bytes / 1e6))
            print("[plan] check every file of the version there, make grid/%s of hard links (renamed into "
                  "place), then %s" % (v, "leave grid/latest as it is" if a.no_latest else
                                       "move grid/latest to %s (atomic; rollback-grid %s goes back)" % (v, d.name)))
            print("[plan] served at %s%s/root.json and %slatest" % (url, v, url))
            return 0 if rc == 0 else 1
        ssh(d, "mkdir -p %s" % " ".join(shlex.quote("%s/%s/%s" % (d.data_root, GRID_DIR, p))
                                        for p in ("objects", "manifests", ".incoming")))
        rc = rsync(d, [str(stage) + "/"], GRID_DIR, sent_args)
        if rc != 0:
            print("publish-grid: rsync stopped (exit %d); run again to resume" % rc, file=sys.stderr)
            return 1
        rc = rsync(d, [str(stage / ".incoming" / v)], "%s/.incoming" % GRID_DIR, ["--copy-links"])
        if rc != 0:
            print("publish-grid: the plan was not sent (exit %d)" % rc, file=sys.stderr)
            return 1
    finally:
        shutil.rmtree(stage, ignore_errors=True)
    r = site(d, "grid-publish", d.data_root, v, check=False)
    ok = r.returncode == 0
    if not ok:
        print("publish-grid: files that did not match were deleted there; run again to send them again",
              file=sys.stderr)
    if ok and not a.no_latest:
        ok = site(d, "grid-latest", d.data_root, v, check=False).returncode == 0
    site(d, "record-sync", d.data_root, "grid",
         json.dumps({"version": v, "files": len(local) + len(mans) + 1, "latest": ok and not a.no_latest,
                     "ok": ok}), check=False)
    if ok:
        print("publish-grid: %s at %s%s/root.json%s" % (v, url, v, "" if a.no_latest else
                                                        " (latest; back: rollback-grid %s)" % d.name))
    return 0 if ok else 1


def cmd_rollback_grid(d: Deploy, a) -> int:
    usable(d)
    return site(d, "grid-rollback", d.data_root, *([a.to] if a.to else []), check=False).returncode


# ---- operations


def cmd_status(d: Deploy, a) -> int:
    usable(d)
    m = masker(d)
    r = ssh(d, "python3 %s/ocw-health --print 2>/dev/null; echo @@df; df -h %s / | tail -n +2; "
               "echo @@units; systemctl --no-pager list-units --all 'ocw-*' caddy.service livekit.service "
               "nftables.service fail2ban.service %s.service --plain --no-legend 2>/dev/null"
            % (LIB, shlex.quote(d.data_root), PG_CLUSTER), check=False)
    text = r.stdout
    health, rest = (text.split("@@df", 1) + [""])[:2]
    try:
        h = json.loads(health)
    except ValueError:
        h = {}
    print("== %s (deploy server)" % d.name)
    if h:
        print("services: " + ", ".join("%s %s" % kv for kv in sorted((h.get("services") or {}).items())))
        for role, c in sorted((h.get("certs") or {}).items()):
            print("certificate %-5s %s" % (role, ("%s days left" % c["days_left"]) if "days_left" in c
                                           else c.get("error")))
        print("join endpoint: %s" % ("answers" if h.get("join") else "NOT answering"))
        s = h.get("server") or {}
        print("server bundle: current %s, prev %s; world %s" % (s.get("current"), s.get("prev"), h.get("world")))
        for k, v in sorted((h.get("syncs") or {}).items()):
            at = v.get("at") if isinstance(v, dict) else None
            print("last %-9s %s %s" % (k, time.strftime("%Y-%m-%d %H:%M", time.localtime(at)) if at else "?",
                                       json.dumps({x: y for x, y in v.items() if x != "at"}, sort_keys=True)))
        b = h.get("backup")
        print("backup: %s" % ("%s (%d kept)" % (time.strftime("%Y-%m-%d %H:%M", time.localtime(b["at"])), b["count"])
                              if b else "none yet"))
        acc = h.get("accounts")
        if acc:
            ab = acc.get("backup")
            print("accounts: %s; bundle current %s, prev %s; encrypted backup %s" % (
                "answers" if acc.get("answers") else "NOT answering", acc.get("current"), acc.get("prev"),
                ("%s (%d kept)" % (time.strftime("%Y-%m-%d %H:%M", time.localtime(ab["at"])), ab["count"]))
                if ab else "none yet"))
        if h.get("reboot_required"):
            print("REBOOT REQUIRED (after upgrades)")
    else:
        print("no health report (bootstrap not run yet?)")
    for line in rest.replace("@@units", "units:").splitlines():
        if line.strip():
            print(m(line))
    return 0 if h else 1


def _fetch_backup(d: Deploy, name: str, dest: Path) -> int:
    src = "%s:%s/backups/%s" % (d.target(), d.data_root, name)
    rc = subprocess.run([os.environ.get("OCW_DEPLOY_RSYNC", "rsync"), "-t", "-e", rsync_e(d), src,
                         str(dest) + "/"]).returncode
    print("backup %s → %s" % (name, dest) if rc == 0 else "copy of %s failed" % name)
    return rc


def cmd_backup(d: Deploy, a) -> int:
    """A backup now, copied to deb (~/ocw-deploy-backups/MACHINE, 0700; not
    /tmp). With accounts = "on" also the accounts' encrypted backup (spec
    9.2 H2, Q9 (a)) – refused there while no age public key is set."""
    usable(d)
    q = shlex.quote(d.data_root)
    r = ssh(d, "sudo -n /usr/bin/systemctl start ocw-backup.service && ls -1 %s/backups/ | "
               "grep '^ocw-backup-' | tail -n 1" % q, check=False)
    name = (r.stdout or "").strip().splitlines()[-1:] or [""]
    name = name[0]
    if r.returncode != 0 or not re.fullmatch(r"ocw-backup-\d{8}-\d{6}\.tar\.gz", name):
        print("backup failed", file=sys.stderr)
        return 1
    dest = Path(a.fetch or Path.home() / "ocw-deploy-backups" / d.name)
    dest.mkdir(parents=True, exist_ok=True)
    os.chmod(dest, 0o700)
    rc = _fetch_backup(d, name, dest)
    if accounts_on(d):
        r = ssh(d, "sudo -n /usr/bin/systemctl start ocw-accounts-backup.service; s=$?; "
                   "ls -1 %s/backups/ | grep '^ocw-accounts-.*\\.tar\\.age$' | tail -n 1; exit $s" % q, check=False)
        acc = ((r.stdout or "").strip().splitlines()[-1:] or [""])[0]
        if r.returncode != 0:
            print("accounts backup refused or failed (no age public key yet? `journalctl -u ocw-accounts-backup` "
                  "there; spec 9.2 H2)", file=sys.stderr)
            rc |= 1
        if re.fullmatch(r"ocw-accounts-\d{8}-\d{6}\.tar\.age", acc):
            rc |= _fetch_backup(d, acc, dest)
    return rc


# ---- the accounts service (spec 9.2 H2)


# ---- the browser app at game_domain /ride/ (spec 11.6 *Browser app*)

_BUILD_COMMIT = re.compile(r"^[0-9a-f]{7,40}$")


def web_site_files(src: Path) -> dict:
    """name → local path of every file of an assembled preview site
    (scripts/web-preview-site.py's output), names relative to it; its own
    SHA256SUMS and verify cache left out. Refuses names the server's check
    would not take."""
    files = {}
    for p in sorted(src.rglob("*")):
        if p.is_symlink() and p.is_dir():
            raise ConfigError("%s: a linked folder in the site" % p.relative_to(src))
        if not p.is_file():
            continue
        name = p.relative_to(src).as_posix()
        if name in ("SHA256SUMS", ocw_site.CACHE) or name.startswith(".rsync-partial/"):
            continue
        if not ocw_site.safe_name(name):
            raise ConfigError("%s: a name the server's check refuses" % name)
        files[name] = str(p)
    return files


def web_site_id(src: Path, sums: dict) -> str:
    """The site's id: the commit config.json's `build` names (web-preview-site
    --build-id "COMMIT (DATE)") and the first 10 hex digits of its file set's
    checksum – the same files give the same id (a deploy is resumable)."""
    commit = "site"
    try:
        b = str(json.loads((src / "config.json").read_text(encoding="utf-8")).get("build") or "").split()
        if b and _BUILD_COMMIT.match(b[0]):
            commit = b[0]
    except (OSError, ValueError):
        pass
    digest = hashlib.sha256(ocw_site.format_sums(sums).encode("utf-8")).hexdigest()[:10]
    return "%s-%s" % (commit, digest)


def web_site_check(src: Path) -> list:
    """What a site needs before it goes out: the page, its config and both
    modules (and with xr/ its WebXR module)."""
    need = ["index.html", "config.json", "ocw_web_bg.wasm", "ocw_web_webgl2_bg.wasm"]
    if (src / "xr").is_dir():
        need += ["xr/index.html", "xr/config.json", "xr/ocw_web_webxr_bg.wasm"]
    return [n for n in need if not (src / n).is_file()]


def cmd_web_deploy(d: Deploy, a) -> int:
    """An assembled preview site to DATA_ROOT/www/ride-sites/ID: seeded there
    from the current site by hard links, the changed files sent (rsync,
    resumable), every file checked by SHA-256 here and there, then
    www/ride pointed at it (atomic; the one before kept as www/ride.prev).
    --dry-run: the plan and rsync's list against the current site; nothing
    changes there."""
    usable(d)
    if not d.game_domain:
        print("%s has no game_domain: no /ride/" % d.name, file=sys.stderr)
        return 2
    src = Path(a.dir)
    if not src.is_dir():
        print("%s: no such folder (make web-preview-site)" % src, file=sys.stderr)
        return 2
    missing = web_site_check(src)
    if missing:
        print("%s is not an assembled site: %s missing (make web-preview web-preview-xr web-preview-site)"
              % (src, " ".join(missing)), file=sys.stderr)
        return 2
    files = web_site_files(src)
    sums = {n: ocw_site.sha256_file(Path(p)) for n, p in files.items()}
    wid = a.id or web_site_id(src, sums)
    if not ocw_site.ID_RE.match(wid):
        print("bad site id %r" % wid, file=sys.stderr)
        return 2
    size = sum(os.path.getsize(p) for p in files.values())
    worlds = sum(1 for n in files if n.startswith("worlds/") and n.endswith(".ocwpkg"))
    print("web-deploy %s: site %s, %d file(s), %.1f MB (%d world package(s)%s) → %s/%s, served at %s"
          % (d.name, wid, len(files), size / 1e6, worlds, ", WebXR at xr/" if (src / "xr").is_dir() else "",
             WEB_SITES, wid, web_app_page(d)), flush=True)
    if a.dry_run:
        print("[plan] seed %s/%s from the current site by hard links, send what differs, check every file there, "
              "point %s at it (the current one becomes %s.prev), keep %d older sites" % (
                  WEB_SITES, wid, WEB_LINK, WEB_LINK, WEB_KEEP))
        print("[plan] what differs from the current site (rsync -n; '>f' = sent; no current site yet: every "
              "file):", flush=True)
        return rsync(d, [str(src) + "/"], WEB_LINK, ["--exclude=/SHA256SUMS", "--exclude=/%s" % ocw_site.CACHE],
                     dry=True)
    site(d, "web-seed", d.data_root, wid)
    if not push_set(d, files, sums, "%s/%s" % (WEB_SITES, wid), "web " + wid):
        return 1
    r = site(d, "web-activate", d.data_root, wid, check=False)
    site(d, "prune-web", d.data_root, check=False)
    site(d, "record-sync", d.data_root, "web", json.dumps({"site": wid, "files": len(files), "ok": r.returncode == 0}),
         check=False)
    if r.returncode == 0:
        print("web-deploy: %s is live at %s (back: scripts/deploy-server.sh web-rollback %s)"
              % (wid, web_app_page(d), d.name))
    return r.returncode


def cmd_web_rollback(d: Deploy, a) -> int:
    usable(d)
    return site(d, "web-rollback", d.data_root, check=False).returncode


def _accounts_on(d: Deploy) -> bool:
    if not accounts_on(d):
        print("%s: accounts is %r in machines.toml – set accounts = \"on\" (its commented example: "
              "config/machines.example.toml)" % (d.name, d.accounts), file=sys.stderr)
        return False
    return True


def cmd_accounts_setup(d: Deploy, a) -> int:
    """PostgreSQL (socket only, peer authentication), the ocw-accounts unit,
    its config and secrets file, the encrypted backup and the Caddy route
    /id: the plan first, then – asked – the change with sudo. Google's
    client comes from deb's config/secrets.toml [google_oauth]: the id into
    accounts.toml, the secret – after apply, only on ssh's stdin – through
    ocw-secret into /etc/ocw/accounts-secrets.env (ocw-accounts restarted
    only when it changed). Placeholders: Google stays "not available yet"."""
    usable(d)
    if not _accounts_on(d):
        return 2
    try:
        cid, secret = google_oauth(d.config_dir)
    except ConfigError as e:
        print(str(e), file=sys.stderr)
        return 2
    import dashboard
    m = dashboard.Masker([s for s in d.secrets() + [cid, secret] if s], [])
    del cid
    with tempfile.TemporaryDirectory(prefix="ocw-accounts-kit-") as tmp:
        kit = Path(tmp) / "kit"
        render_accounts(d, kit)
        tar = subprocess.run(["tar", "-cf", "-", "-C", str(kit), "."], capture_output=True, check=True).stdout
        subprocess.run(d.ssh_base() + [d.target(), "rm -rf ~/ocw-accounts-kit && mkdir -m 0700 ~/ocw-accounts-kit && "
                                                   "tar -xf - -C ~/ocw-accounts-kit"], input=tar, check=True)
    print("== %s: accounts plan (no change yet)" % d.name)
    r = ssh(d, "sh ~/ocw-accounts-kit/accounts-setup.sh plan ~/ocw-accounts-kit", check=False)
    for line in (r.stdout + r.stderr).splitlines():
        print(m(line))
    if secret:
        print("[plan] Google's client secret from config/secrets.toml [%s]: written after apply to %s "
              "(on ssh's stdin, value not shown; ocw-accounts restarted only if it changed)"
              % (GOOGLE_OAUTH_SECTION, ACCOUNTS_SECRETS_FILE))
    else:
        print("[plan] Google's client secret: not filled in (config/secrets.toml [%s] client_secret) – "
              "Google stays \"not available yet\"" % GOOGLE_OAUTH_SECTION)
    if r.returncode != 0 or a.dry_run:
        ssh(d, "rm -rf ~/ocw-accounts-kit", check=False)
        return r.returncode
    if not a.yes:
        ans = input("apply this on %s with sudo (it may ask for the password)? [y/N] " % d.name)
        if ans.strip().lower() != "y":
            print("nothing changed")
            ssh(d, "rm -rf ~/ocw-accounts-kit", check=False)
            return 1
    print("== %s: apply" % d.name)
    tty = sys.stdin.isatty()
    sudo = "sudo -p '[sudo] password: ' " if tty else "sudo -n "
    rc = streamed(d, "%ssh ~/ocw-accounts-kit/accounts-setup.sh apply ~/ocw-accounts-kit" % sudo, d.user, d.port, tty)
    ssh(d, "rm -rf ~/ocw-accounts-kit", check=False)
    if rc == 0 and secret:
        # The value only on stdin (ocw-secret reads it there; it is never a
        # process argument); ocw-secret restarts ocw-accounts only if it changed.
        r = ssh(d, "sudo -n %s/ocw-secret OCW_GOOGLE_CLIENT_SECRET" % LIB, stdin=secret + "\n", check=False)
        print(m((r.stdout or r.stderr).strip()))
        rc = r.returncode
    secret = None
    if rc == 0:
        print("next: scripts/deploy-server.sh build %s, then accounts-deploy %s DIR" % (d.name, d.name))
    return rc


def cmd_accounts_deploy(d: Deploy, a) -> int:
    """A server bundle (`build`) as the accounts service's binary:
    DATA_ROOT/accounts/bin/ID, checked on both sides, made current, the
    service restarted and its discovery awaited – back to the previous one
    when it does not come up. The game server is not touched."""
    usable(d)
    if not _accounts_on(d):
        return 2
    src = Path(a.dir)
    bid = (src / "BUNDLE").read_text(encoding="utf-8").strip() if (src / "BUNDLE").is_file() else src.name
    if not ocw_site.ID_RE.match(bid):
        print("bad bundle id %r" % bid, file=sys.stderr)
        return 2
    sums = ocw_site.parse_sums((src / "SHA256SUMS").read_text(encoding="utf-8"))
    if "ocw-server" not in sums:
        print("SHA256SUMS lists no ocw-server", file=sys.stderr)
        return 2
    # The binaries the accounts service needs: ocw-server (its backend-only
    # role) and, when the bundle has it, the portrait worker (spec 9.2.1 P4);
    # no livekit-server.
    names = [n for n in ("ocw-server", "ocw-portrait") if n in sums]
    files = {n: str(src / n) for n in names}
    want = {n: sums[n] for n in names}
    if a.dry_run:
        bad = local_verify(dict(files), dict(want), "accounts " + bid)
        print("accounts-deploy %s (dry run): bundle %s, %s %s; would upload them to accounts/bin/%s, make it "
              "current, restart ocw-accounts (and ocw-portrait) and wait for its discovery (the game server is "
              "not touched)" % (d.name, bid, " ".join(names), "checked" if not bad else "DO NOT MATCH their SHA256SUMS",
                                bid))
        return 1 if bad else 0
    if not push_set(d, files, want, "accounts/bin/%s" % bid, "accounts " + bid):
        return 1
    r = site(d, "activate-accounts", d.data_root, bid, check=False)
    site(d, "prune-accounts", d.data_root, check=False)
    site(d, "record-sync", d.data_root, "accounts", json.dumps({"bundle": bid, "ok": r.returncode == 0}), check=False)
    return r.returncode


def cmd_accounts_rollback(d: Deploy, a) -> int:
    usable(d)
    if not _accounts_on(d):
        return 2
    return site(d, "rollback-accounts", d.data_root, check=False).returncode


def cmd_accounts_restore_test(d: Deploy, a) -> int:
    """The accounts' dump restored into a scratch database there and
    compared table by table (nothing kept; works without the age key)."""
    usable(d)
    if not _accounts_on(d):
        return 2
    return streamed(d, "sudo -n %s/ocw-accounts-backup restore-test" % LIB, d.user, d.port, False)


COMMANDS = {
    "check": cmd_check, "pubkey": cmd_pubkey, "trust-host": cmd_trust_host, "render": cmd_render,
    "bootstrap": cmd_bootstrap, "build": cmd_build, "deploy": cmd_deploy, "rollback": cmd_rollback,
    "deploy-world": cmd_deploy_world, "rollback-world": cmd_rollback_world, "set-secret": cmd_set_secret,
    "art-sync": cmd_art_sync, "art-prune": cmd_art_prune, "publish-release": cmd_publish_release, "publish-worlds": cmd_publish_worlds,
    "publish-grid": cmd_publish_grid, "rollback-grid": cmd_rollback_grid,
    "status": cmd_status, "backup": cmd_backup, "certs": cmd_certs, "session": cmd_session,
    "livekit-keys": cmd_livekit_keys, "mail-setup": cmd_mail_setup, "mail-dns": cmd_mail_dns,
    "mail-test": cmd_mail_test, "mail-inbox": cmd_mail_inbox, "accounts-setup": cmd_accounts_setup, "accounts-deploy": cmd_accounts_deploy,
    "accounts-rollback": cmd_accounts_rollback, "accounts-restore-test": cmd_accounts_restore_test,
}
# The home page (spec 9.2 H1).
COMMANDS.update({"home-sync": cmd_home_sync, "home-imprint": cmd_home_imprint, "fonts-sync": cmd_fonts_sync})
# The browser app (spec 11.6 *Browser app*).
COMMANDS.update({"web-deploy": cmd_web_deploy, "web-rollback": cmd_web_rollback})


def home_args(name: str, p):
    if name == "home-sync":
        p.add_argument("--version", help="the release the downloads name (default: the README's latest release)")
        p.add_argument("--dry-run", action="store_true")
    if name == "fonts-sync":
        p.add_argument("--dry-run", action="store_true")
    if name == "web-deploy":
        p.add_argument("dir", help="an assembled preview site (make web-preview-site: target/web-preview-site)")
        p.add_argument("--id", help="the site's id (default: COMMIT-HASH from its config.json and file set)")
        p.add_argument("--dry-run", action="store_true", help="the plan and what differs; nothing changed")
    if name == "home-imprint":
        p.add_argument("--set", action="append", metavar="KEY=VALUE",
                       help="one detail (keys: %s)" % " ".join(k for k, _ in ocw_site.HOME_KEYS))
        p.add_argument("--from", dest="from_file", help="a home.toml with an [imprint] table")


def parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(prog="deploy-server.sh", description=__doc__.split("\n\n")[0],
                                 formatter_class=argparse.RawDescriptionHelpFormatter, epilog=__doc__)
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in COMMANDS:
        p = sub.add_parser(name)
        if name == "render":
            p.add_argument("--example", action="store_true", help="the deploy entry of machines.example.toml")
            p.add_argument("machine", nargs="?")
            p.add_argument("out")
        else:
            p.add_argument("machine")
        if name in ("bootstrap", "trust-host"):
            p.add_argument("--yes", action="store_true", help="do not ask")
        if name in ("bootstrap", "mail-setup", "mail-dns", "accounts-setup", "accounts-deploy"):
            p.add_argument("--dry-run", action="store_true", help="only the plan")
        if name in ("mail-setup", "accounts-setup"):
            p.add_argument("--yes", action="store_true", help="do not ask")
        if name == "mail-dns":
            p.add_argument("--verify-only", action="store_true", help="only check the records with dig")
            p.add_argument("--wait", type=int, default=0, help="seconds to wait for netcup's servers (default 0)")
        if name == "mail-inbox":
            p.add_argument("--last", type=int, default=20, help="the last N messages (default 20)")
            p.add_argument("--show", metavar="ID", help="one message's plain-text body")
        if name == "mail-test":
            p.add_argument("--to", help="send one real test mail to this address")
            p.add_argument("--local", action="store_true", help="checks on the server; nothing is sent out")
        if name == "build":
            p.add_argument("--on", help="build machine (default: the entry's build_machine, marge)")
            p.add_argument("--out")
        if name in ("deploy", "publish-release", "publish-worlds", "accounts-deploy"):
            p.add_argument("dir")
        if name == "deploy-world":
            p.add_argument("pkg", nargs="+")
            p.add_argument("--use")
        if name == "rollback-world":
            p.add_argument("name")
        if name == "set-secret":
            p.add_argument("name", nargs="?")
            p.add_argument("--from-config", action="store_true",
                           help="the netcup API values of config/secrets.toml [netcup] (NC_*)")
        if name == "certs":
            p.add_argument("--staging", action="store_true", help="Let's Encrypt's staging CA, nothing installed")
            p.add_argument("--status", action="store_true", help="only show the certificate's state")
        if name == "art-sync":
            p.add_argument("--art", help="the OCW-ART checkout (default: next to the main checkout)")
            p.add_argument("--plan", help="its publish plan (default: ART/build-history/.work/server/publish.json)")
            p.add_argument("--files", action="store_true", help="only the files (files_domain /art/)")
            p.add_argument("--site", action="store_true", help="only the site (art_domain)")
            p.add_argument("--no-site", action="store_true", help="the same as --files")
            p.add_argument("--dry-run", action="store_true")
        if name == "art-prune":
            p.add_argument("--art", help="the OCW-ART checkout (default: next to the main checkout)")
            p.add_argument("--withheld", help="the withheld list (default: ART/build-history/withheld.txt)")
            p.add_argument("--not-in-plan", action="store_true",
                           help="also the files of media/, gallery/ and days/ the publish plan does not name")
            p.add_argument("--plan", help="its publish plan (default: ART/build-history/.work/server/publish.json)")
            p.add_argument("--dry-run", action="store_true", help="only list them; nothing changed")
        if name == "publish-release":
            p.add_argument("--version")
        if name in ("publish-release", "publish-worlds"):
            p.add_argument("--no-latest", action="store_true")
        if name == "publish-worlds":
            p.add_argument("--set")
            p.add_argument("--packages", action="store_true",
                           help="a publish tree with its signed catalogue.json (spec 4.7.1 W1)")
        if name == "publish-grid":
            p.add_argument("dir", help="a grid version's folder (root.json) or a grid folder with `latest`")
            p.add_argument("--dry-run", action="store_true", help="the plan and what would be sent; nothing changed")
            p.add_argument("--no-latest", action="store_true", help="publish the version, leave grid/latest")
        if name == "rollback-grid":
            p.add_argument("--to", help="the version latest names afterwards (default: the one before)")
        if name == "backup":
            p.add_argument("--fetch")
        home_args(name, p)
    return ap


def main(argv=None) -> int:
    a = parser().parse_args(argv)
    try:
        if a.cmd == "render" and getattr(a, "example", False):
            d = example()
        elif not a.machine:
            raise ConfigError("which machine?")
        else:
            d = load(a.machine)
        return COMMANDS[a.cmd](d, a)
    except (ConfigError, RuntimeError, OSError, ValueError, subprocess.CalledProcessError) as e:
        print("deploy-server: %s" % e, file=sys.stderr)
        return 2 if isinstance(e, ConfigError) else 1


if __name__ == "__main__":
    sys.exit(main())
