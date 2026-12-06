#!/usr/bin/env python3
"""The deploy server's own helper (spec 11.6, deploy/server/README.md).

Copied to DATA_ROOT/kit/ocw_site.py by every scripts/deploy-server.sh
command and run there as the deploy user (never as root); its checksum
functions are also imported by deploy/server/deploy_server.py on the
coordinator, so both sides check files the same way. Standard library only
(Debian 13's python3, which fail2ban brings anyway).

    ocw_site.py verify DIR SUMS [--names FILE] [--delete-bad]
          check DIR's files against SUMS (sha256sum format); a cache
          (DIR/.ocw-verified.json: size, mtime, hash) skips files already
          checked and unchanged; prints "ok N" or "FAILED name" lines and
          exits 1 when one is missing or differs (with --delete-bad the bad
          ones are removed, so the next sync sends them again)
    ocw_site.py activate-server ROOT ID      flip server/current to bin/ID
          (server/prev keeps the one before), restart, wait for /join.json;
          back to the previous one when it does not come up
    ocw_site.py rollback-server ROOT         swap current and prev, restart
    ocw_site.py activate-accounts ROOT ID | rollback-accounts ROOT | prune-accounts ROOT
          the same for the accounts service (accounts/current, ocw-accounts,
          up when its discovery answers; spec 9.2 H2)
    ocw_site.py web-seed ROOT ID | web-activate ROOT ID | web-rollback ROOT | prune-web ROOT
          the browser app (spec 11.6 *Browser app*): www/ride-sites/ID
          hard-linked from the current site before an upload; checked
          against its SHA256SUMS (every file), files it does not name
          removed, www/ride pointed at it (atomic; www/ride.prev keeps the
          one before); swap back; old sites removed (3 kept, never current
          or prev)
    ocw_site.py install-world ROOT INCOMING [--use NAME]
          move a verified package set (pkg, manifest, routes) from
          INCOMING into worlds/live (the replaced files stay as NAME.prev);
          --use sets the session's world (config/server.env OCW_WORLD) and
          restarts the server
    ocw_site.py rollback-world ROOT NAME     NAME.prev back in place, restart
    ocw_site.py set-session ROOT KEY=VALUE...
          set the session's values in config/server.env (OCW_WORLD,
          OCW_SERVER_ARGS, OCW_ROUTE, OCW_PUBLIC_HOST; other lines kept;
          KEY= with nothing after it removes the key), restart, wait
    ocw_site.py record-sync ROOT KIND JSON   state/syncs/KIND.json (status)
    ocw_site.py latest ROOT AREA             write files/AREA/latest.json and
          index.json from the versioned folders there (releases, worlds)
    ocw_site.py art-index TOP [BASE_URL]     the art project's folders under
          TOP (www/files/art): a plain index.html per folder from its
          SHA256SUMS (name, size, SHA-256), media/DAY/SHA256SUMS split from
          media/SHA256SUMS, and TOP/index.html
    ocw_site.py art-prune TOP LIST.json [--dry-run]
          delete from TOP (www/files/art) the withheld files (LIST's
          "withheld": DAY/name, matched by day and name in every area) and,
          when LIST has "keep" (the publish plan's names per area), the files
          of media/, gallery/ and days/ the plan does not name; each touched
          folder's SHA256SUMS rewritten (media/DAY's emptied folders
          removed); --dry-run lists them and changes nothing
    ocw_site.py grid-publish ROOT VERSION | grid-latest ROOT VERSION | grid-rollback ROOT [VERSION]
          the global grid (spec 4.7.4 S-3e, www/files/worlds/grid): the
          objects and block manifests of .incoming/VERSION/plan.json checked
          (bad ones deleted), VERSION made of hard links into objects/ and
          renamed into place; latest moved to VERSION (atomic rename, the
          move kept in .latest-history); latest back to the version before
    ocw_site.py grid-versions ROOT          rewrite and print grid/versions.json
    ocw_site.py home-legal ROOT              the home page's legal pages:
          www/home/NAME.tmpl.html → NAME.html with the operator's details
          from config/home.toml (spec 9.2 Q7; missing ones as a visible
          "[to be filled in by …]"; the contact e-mail only as the images
          www/home/imprint-contact{,-dark}.png, never as text; phone =
          "none" leaves its line out); prints the missing keys
    ocw_site.py home-set ROOT KEY            one detail into config/home.toml
          (the value on stdin, never printed; empty removes it)

Environment: OCW_SITE_SYSTEMCTL (default "sudo -n /usr/bin/systemctl"; the
tests use a stub), OCW_SITE_JOIN_URL (default http://127.0.0.1:8080/join.json),
OCW_SITE_ACCOUNTS_URL (default http://127.0.0.1:8480/.well-known/openid-configuration),
OCW_SITE_WAIT_S (default 180: a large world such as Tenerife takes about a minute
to load before /join.json answers).
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

CACHE = ".ocw-verified.json"
# A file name in a SHA256SUMS: one path segment or a relative path of plain
# segments – never absolute, never "..", no control characters.
_NAME = re.compile(r"^(?!/)(?!.*(?:^|/)\.\.(?:/|$))[A-Za-z0-9._+@=,-]+(?:/[A-Za-z0-9._+@=,-]+)*$")
_LINE = re.compile(r"^([0-9a-fA-F]{64}) [ *](.+)$")
ID_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._+-]{0,99}$")


# --------------------------------------------------------------------------
# Checksums (shared with deploy_server.py)
# --------------------------------------------------------------------------


def safe_name(name: str) -> bool:
    return bool(_NAME.match(name)) and len(name) <= 400


def parse_sums(text: str) -> dict:
    """SHA256SUMS (`sha256sum` output) → {name: hex}; raises ValueError on a
    malformed line, an unsafe name or a name listed twice with two hashes."""
    out: dict = {}
    for n, line in enumerate(text.splitlines(), 1):
        if not line.strip() or line.startswith("#"):
            continue
        m = _LINE.match(line.rstrip("\r"))
        if not m:
            raise ValueError("SHA256SUMS line %d is not '<sha256>  <name>'" % n)
        digest, name = m.group(1).lower(), m.group(2)
        if not safe_name(name):
            raise ValueError("SHA256SUMS line %d: unsafe file name %r" % (n, name))
        if out.get(name, digest) != digest:
            raise ValueError("SHA256SUMS lists %s twice with different hashes" % name)
        out[name] = digest
    return out


def format_sums(sums: dict) -> str:
    return "".join("%s  %s\n" % (sums[k], k) for k in sorted(sums))


def sha256_file(path: Path, bufsize: int = 1 << 20) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while True:
            b = f.read(bufsize)
            if not b:
                break
            h.update(b)
    return h.hexdigest()


def _load_cache(d: Path) -> dict:
    try:
        c = json.loads((d / CACHE).read_text(encoding="utf-8"))
        return c if isinstance(c, dict) else {}
    except (OSError, ValueError):
        return {}


def _save_cache(d: Path, cache: dict):
    try:
        tmp = d / (CACHE + ".tmp")
        tmp.write_text(json.dumps(cache, sort_keys=True), encoding="utf-8")
        os.replace(tmp, d / CACHE)
    except OSError:
        pass


def verify(d: Path, sums: dict, names=None, use_cache: bool = True, hasher=sha256_file) -> dict:
    """Checks the files `names` (default: all of `sums`) under directory d.
    Returns {"ok": [...], "missing": [...], "bad": [...], "hashed": n}. The
    cache keeps (size, mtime_ns, sha) of files that matched, so an unchanged
    file is not read again; a changed size or mtime hashes it again."""
    d = Path(d)
    names = sorted(sums if names is None else names)
    cache = _load_cache(d) if use_cache else {}
    res = {"ok": [], "missing": [], "bad": [], "hashed": 0}
    for name in names:
        want = sums.get(name)
        p = d / name
        if want is None or not safe_name(name):
            res["bad"].append(name)
            continue
        try:
            st = p.stat()
        except OSError:
            res["missing"].append(name)
            continue
        key = [st.st_size, st.st_mtime_ns, want]
        if use_cache and cache.get(name) == key:
            res["ok"].append(name)
            continue
        got = hasher(p)
        res["hashed"] += 1
        if got == want:
            res["ok"].append(name)
            cache[name] = key
        else:
            res["bad"].append(name)
            cache.pop(name, None)
    if use_cache:
        _save_cache(d, cache)
    return res


def parse_check_output(text: str) -> list:
    """The names `sha256sum -c` reports as not OK (FAILED, missing)."""
    bad = []
    for line in text.splitlines():
        m = re.match(r"^(.*): (FAILED|FAILED open or read)$", line.strip())
        if m:
            bad.append(m.group(1))
    return bad


# --------------------------------------------------------------------------
# Server binary: current / prev
# --------------------------------------------------------------------------


def systemctl(*args) -> int:
    cmd = shlex.split(os.environ.get("OCW_SITE_SYSTEMCTL", "sudo -n /usr/bin/systemctl")) + list(args)
    return subprocess.run(cmd).returncode


def join_ok(timeout: float = 3.0) -> bool:
    url = os.environ.get("OCW_SITE_JOIN_URL", "http://127.0.0.1:8080/join.json")
    if url == "skip":
        return True
    try:
        with urllib.request.urlopen(url, timeout=timeout) as r:
            return r.status == 200 and bool(json.loads(r.read(65536) or b"{}"))
    except Exception:
        return False


def accounts_ok(timeout: float = 3.0) -> bool:
    """The accounts service answers its discovery document (spec 9.2 H2)."""
    url = os.environ.get("OCW_SITE_ACCOUNTS_URL", "http://127.0.0.1:8480/.well-known/openid-configuration")
    if url == "skip":
        return True
    try:
        with urllib.request.urlopen(url, timeout=timeout) as r:
            return r.status == 200 and "issuer" in json.loads(r.read(65536) or b"{}")
    except Exception:
        return False


# The binaries with current / prev: the game server (DATA_ROOT/server) and
# the accounts service (DATA_ROOT/accounts, the same binary in its
# backend-only role): (unit, what answers when it is up).
AREAS = {"server": ("ocw-server", join_ok, "join.json answers"),
         "accounts": ("ocw-accounts", accounts_ok, "its discovery answers")}


def wait_up(wait_s: float | None = None, area: str = "server") -> bool:
    wait_s = float(os.environ.get("OCW_SITE_WAIT_S", "180")) if wait_s is None else wait_s
    probe = AREAS[area][1]
    end = time.time() + wait_s
    while True:
        if probe():
            return True
        if time.time() >= end:
            return False
        time.sleep(2)


def _link(root: Path, name: str, area: str = "server"):
    p = root / area / name
    try:
        return os.readlink(p).rsplit("/", 1)[-1]
    except OSError:
        return None


def _set_link(root: Path, name: str, target_id: str | None, area: str = "server"):
    p = root / area / name
    tmp = root / area / (".%s.new" % name)
    if tmp.is_symlink() or tmp.exists():
        tmp.unlink()
    if target_id is None:
        if p.is_symlink():
            p.unlink()
        return
    os.symlink("bin/" + target_id, tmp)
    os.replace(tmp, p)  # atomic


def check_bundle(root: Path, bid: str, area: str = "server") -> dict:
    d = root / area / "bin" / bid
    sums = parse_sums((d / "SHA256SUMS").read_text(encoding="utf-8"))
    if "ocw-server" not in sums:
        raise ValueError("bundle %s: SHA256SUMS lists no ocw-server" % bid)
    return verify(d, sums, use_cache=False)


def activate_server(root: Path, bid: str, wait_s: float | None = None, area: str = "server") -> int:
    unit, _, sign = AREAS[area]
    if not ID_RE.match(bid):
        print("activate: bad bundle id %r" % bid, file=sys.stderr)
        return 2
    res = check_bundle(root, bid, area)
    if res["bad"] or res["missing"]:
        print("activate: bundle %s does not match its SHA256SUMS: %s" % (bid, " ".join(res["bad"] + res["missing"])),
              file=sys.stderr)
        return 1
    for f in ("ocw-server", "livekit-server", "ocw-portrait"):
        p = root / area / "bin" / bid / f
        if p.exists():
            p.chmod(0o755)
    cur = _link(root, "current", area)
    if cur == bid:
        print("activate: %s is already the current %s" % (bid, area))
        return 0
    _set_link(root, "current", bid, area)
    if cur:
        _set_link(root, "prev", cur, area)
    print("activate: current %s (prev %s); restarting %s" % (bid, cur or "none", unit))
    systemctl("restart", unit)
    if wait_up(wait_s, area):
        print("activate: %s is up (%s)" % (unit, sign))
        portrait_follow(root, area)
        return 0
    print("activate: %s did not come up with %s" % (unit, bid), file=sys.stderr)
    if cur:
        _set_link(root, "current", cur, area)
        _set_link(root, "prev", bid, area)
        systemctl("restart", unit)
        print("activate: rolled back to %s (%s)" % (cur, "up" if wait_up(wait_s, area) else "STILL DOWN"),
              file=sys.stderr)
        portrait_follow(root, area)
    return 1


def rollback_server(root: Path, wait_s: float | None = None, area: str = "server") -> int:
    unit = AREAS[area][0]
    cur, prev = _link(root, "current", area), _link(root, "prev", area)
    if not prev or not (root / area / "bin" / prev).is_dir():
        print("rollback: no previous %s bundle" % area, file=sys.stderr)
        return 1
    _set_link(root, "current", prev, area)
    _set_link(root, "prev", cur, area)
    systemctl("restart", unit)
    up = wait_up(wait_s, area)
    print("rollback: current %s (prev %s): %s" % (prev, cur, "up" if up else "NOT up"))
    portrait_follow(root, area)
    return 0 if up else 1


# The portrait worker (spec 9.2.1 P4): its binary is in the accounts bundle
# (accounts/current/ocw-portrait); its unit is installed by accounts-setup.
PORTRAIT_UNIT = "ocw-portrait"


def portrait_follow(root: Path, area: str) -> None:
    """After the accounts binary changed: restart the portrait worker of the
    same bundle (only ocw-portrait – never the game server), when its unit
    and binary are there."""
    if area != "accounts":
        return
    unit_file = Path(os.environ.get("OCW_SITE_UNIT_DIR", "/etc/systemd/system")) / (PORTRAIT_UNIT + ".service")
    if not unit_file.exists():
        return
    if (root / area / "current" / "ocw-portrait").exists():
        print("activate: restarting %s (the portrait worker of this bundle)" % PORTRAIT_UNIT)
        systemctl("restart", PORTRAIT_UNIT)
    else:
        print("activate: this bundle has no ocw-portrait; %s stopped (the pages show the drawing)" % PORTRAIT_UNIT)
        systemctl("stop", PORTRAIT_UNIT)


def prune_bundles(root: Path, keep: int = 5, area: str = "server") -> list:
    """Removes old bundles, never current or prev; returns the removed ids."""
    bins = root / area / "bin"
    if not bins.is_dir():
        return []
    protect = {_link(root, "current", area), _link(root, "prev", area)}
    ds = sorted((p for p in bins.iterdir() if p.is_dir()), key=lambda p: p.stat().st_mtime, reverse=True)
    gone = []
    for p in ds[keep:]:
        if p.name not in protect:
            shutil.rmtree(p)
            gone.append(p.name)
    return gone


# --------------------------------------------------------------------------
# The browser app (spec 11.6 *Browser app*): www/ride → ride-sites/ID, the
# one before as www/ride.prev; Caddy serves www/ride at game_domain /ride/.
# --------------------------------------------------------------------------

WEB_LINK = "www/ride"
WEB_PREV = "www/ride.prev"
WEB_SITES = "www/ride-sites"
# Never part of a site's file set: its checksums, the verify cache, rsync's
# partial folder and push_set's checksums in flight.
_WEB_OWN = ("SHA256SUMS", CACHE, ".rsync-partial", ".SHA256SUMS.new")


def _web_target(root: Path, rel: str) -> str | None:
    try:
        return os.readlink(root / rel).rstrip("/").rsplit("/", 1)[-1]
    except OSError:
        return None


def _web_set(root: Path, rel: str, wid: str | None):
    """Points www/ride or www/ride.prev at ride-sites/WID, atomically
    (None: removes the link). Refuses to replace a real folder."""
    p = root / rel
    if p.exists() and not p.is_symlink():
        raise ValueError("%s is a folder, not a link: move it away first" % rel)
    if wid is None:
        if p.is_symlink():
            p.unlink()
        return
    tmp = p.parent / (".%s.new" % p.name)
    if tmp.is_symlink() or tmp.exists():
        tmp.unlink()
    os.symlink("ride-sites/" + wid, tmp)
    os.replace(tmp, p)  # atomic: a page load sees the old site or the new one


def _web_files(d: Path) -> list:
    """The site's files under d, relative, without its own bookkeeping."""
    out = []
    for dirpath, dirs, files in os.walk(d):
        rel = os.path.relpath(dirpath, d)
        if rel == ".":
            dirs[:] = [x for x in dirs if x not in _WEB_OWN]
        for f in files:
            name = f if rel == "." else "%s/%s" % (rel, f)
            if rel == "." and f in _WEB_OWN:
                continue
            out.append(name)
    return sorted(out)


def web_seed(root: Path, wid: str) -> int:
    """ride-sites/WID made from the current site by hard links (rsync then
    sends only what changed; it writes a changed file anew, so the current
    site is never touched). Nothing to do when WID exists already (a resumed
    deploy) or no site is current."""
    if not ID_RE.match(wid):
        print("web-seed: bad site id %r" % wid, file=sys.stderr)
        return 2
    dst = root / WEB_SITES / wid
    if dst.exists():
        print("web-seed: %s exists (resumed)" % wid)
        return 0
    cur = _web_target(root, WEB_LINK)
    dst.mkdir(parents=True)
    if not cur or not (root / WEB_SITES / cur).is_dir() or cur == wid:
        print("web-seed: %s new (no current site)" % wid)
        return 0
    src = root / WEB_SITES / cur
    n = 0
    for name in _web_files(src):
        (dst / name).parent.mkdir(parents=True, exist_ok=True)
        os.link(src / name, dst / name)
        n += 1
    print("web-seed: %s from %s (%d file(s) linked)" % (wid, cur, n))
    return 0


def web_activate(root: Path, wid: str) -> int:
    """Checks ride-sites/WID against its SHA256SUMS (every file hashed),
    removes files the set does not name (left from the seed), then points
    www/ride at it and www/ride.prev at the site before."""
    if not ID_RE.match(wid):
        print("web-activate: bad site id %r" % wid, file=sys.stderr)
        return 2
    d = root / WEB_SITES / wid
    try:
        sums = parse_sums((d / "SHA256SUMS").read_text(encoding="utf-8"))
    except (OSError, ValueError) as e:
        print("web-activate: %s: no usable SHA256SUMS (%s)" % (wid, e), file=sys.stderr)
        return 1
    if "index.html" not in sums or "config.json" not in sums:
        print("web-activate: %s: SHA256SUMS lists no index.html / config.json" % wid, file=sys.stderr)
        return 1
    res = verify(d, sums, use_cache=False)
    if res["bad"] or res["missing"]:
        print("web-activate: %s does not match its SHA256SUMS: %s" % (wid, " ".join(res["bad"] + res["missing"])),
              file=sys.stderr)
        return 1
    extra = [n for n in _web_files(d) if n not in sums]
    for n in extra:
        (d / n).unlink()
    for dirpath, dirs, files in os.walk(d, topdown=False):
        if Path(dirpath) != d and not os.listdir(dirpath):
            os.rmdir(dirpath)
    shutil.rmtree(d / ".rsync-partial", ignore_errors=True)
    cur = _web_target(root, WEB_LINK)
    if cur == wid:
        print("web-activate: %s is already the current site (%d files)" % (wid, len(sums)))
        return 0
    _web_set(root, WEB_LINK, wid)
    if cur:
        _web_set(root, WEB_PREV, cur)
    print("web-activate: current %s (%d files checked, %d left over removed; prev %s)"
          % (wid, len(sums), len(extra), cur or "none"))
    return 0


def web_rollback(root: Path) -> int:
    """Swaps www/ride and www/ride.prev."""
    cur, prev = _web_target(root, WEB_LINK), _web_target(root, WEB_PREV)
    if not prev or not (root / WEB_SITES / prev).is_dir():
        print("web-rollback: no previous site", file=sys.stderr)
        return 1
    _web_set(root, WEB_LINK, prev)
    _web_set(root, WEB_PREV, cur)
    print("web-rollback: current %s (prev %s)" % (prev, cur or "none"))
    return 0


def prune_web(root: Path, keep: int = 3) -> list:
    """Removes old sites beyond the newest KEEP, never the current or the
    previous one; returns the removed ids."""
    sites = root / WEB_SITES
    if not sites.is_dir():
        return []
    protect = {_web_target(root, WEB_LINK), _web_target(root, WEB_PREV)}
    ds = sorted((p for p in sites.iterdir() if p.is_dir() and not p.is_symlink()),
                key=lambda p: p.stat().st_mtime, reverse=True)
    gone = []
    for p in ds[keep:]:
        if p.name not in protect:
            shutil.rmtree(p)
            gone.append(p.name)
    return gone


# --------------------------------------------------------------------------
# World packages of the session (worlds/live)
# --------------------------------------------------------------------------


def set_env_value(path: Path, key: str, value: str):
    """Sets KEY=value in a systemd EnvironmentFile (other lines kept)."""
    if not re.fullmatch(r"[A-Z_][A-Z0-9_]*", key) or "\n" in value:
        raise ValueError("bad key or value")
    lines = path.read_text(encoding="utf-8").splitlines() if path.exists() else []
    out, done = [], False
    for l in lines:
        if re.match(r"^\s*%s=" % re.escape(key), l):
            if not done:
                out.append("%s=%s" % (key, value))
                done = True
            continue
        out.append(l)
    if not done:
        out.append("%s=%s" % (key, value))
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text("\n".join(out) + "\n", encoding="utf-8")
    os.replace(tmp, path)


SESSION_KEYS = ("OCW_WORLD", "OCW_SERVER_ARGS", "OCW_ROUTE", "OCW_PUBLIC_HOST")


def set_session(root: Path, pairs: list, wait_s: float | None = None) -> int:
    """The session's values from the machine entry into config/server.env
    (scripts/deploy-server.sh session), then a restart."""
    env = root / "config" / "server.env"
    for pair in pairs:
        key, _, value = pair.partition("=")
        if key not in SESSION_KEYS or "\n" in value:
            print("set-session: %s is not a session value" % key, file=sys.stderr)
            return 2
        if value:
            set_env_value(env, key, value)
        elif env.exists():
            lines = [l for l in env.read_text(encoding="utf-8").splitlines() if not l.startswith(key + "=")]
            env.write_text("\n".join(lines) + "\n", encoding="utf-8")
        print("set-session: %s %s" % (key, "set" if value else "removed"))
    systemctl("restart", "ocw-server")
    up = wait_up(wait_s)
    print("set-session: ocw-server restarted: %s" % ("up" if up else "NOT up"))
    return 0 if up else 1


def install_world(root: Path, incoming: Path, use: str | None = None, wait_s: float | None = None) -> int:
    sums = parse_sums((incoming / "SHA256SUMS").read_text(encoding="utf-8"))
    res = verify(incoming, sums, use_cache=False)
    if res["bad"] or res["missing"]:
        print("install-world: does not match SHA256SUMS: %s" % " ".join(res["bad"] + res["missing"]), file=sys.stderr)
        return 1
    if not any(n.endswith(".ocwpkg") for n in sums):
        print("install-world: no .ocwpkg in the set", file=sys.stderr)
        return 1
    live = root / "worlds" / "live"
    live.mkdir(parents=True, exist_ok=True)
    for name in sorted(sums):
        if "/" in name:
            print("install-world: %s: sub-folders are not part of a world set" % name, file=sys.stderr)
            return 1
    for name in sorted(sums):
        dst = live / name
        if dst.exists():
            os.replace(dst, live / (name + ".prev"))
        os.replace(incoming / name, dst)
        print("install-world: %s" % name)
    (incoming / "SHA256SUMS").unlink()
    if use:
        if use not in sums or not use.endswith(".ocwpkg"):
            print("install-world: --use %s is not a package of this set" % use, file=sys.stderr)
            return 1
        set_env_value(root / "config" / "server.env", "OCW_WORLD", use)
    if use or any(n.endswith(".ocwpkg") and _current_world(root) == n for n in sums):
        systemctl("restart", "ocw-server")
        up = wait_up(wait_s)
        print("install-world: ocw-server restarted: %s" % ("up" if up else "NOT up"))
        return 0 if up else 1
    return 0


def _current_world(root: Path) -> str | None:
    p = root / "config" / "server.env"
    if not p.exists():
        return None
    for l in p.read_text(encoding="utf-8").splitlines():
        if l.startswith("OCW_WORLD="):
            return l.split("=", 1)[1].strip().rsplit("/", 1)[-1]
    return None


def rollback_world(root: Path, name: str, wait_s: float | None = None) -> int:
    live = root / "worlds" / "live"
    if not safe_name(name) or "/" in name:
        print("rollback-world: bad name", file=sys.stderr)
        return 2
    stem = name[:-len(".ocwpkg")] if name.endswith(".ocwpkg") else name
    prevs = sorted(p for p in live.glob(stem + "*.prev"))
    if not prevs:
        print("rollback-world: no %s*.prev in worlds/live" % stem, file=sys.stderr)
        return 1
    for p in prevs:
        cur = live / p.name[:-len(".prev")]
        tmp = live / (cur.name + ".swap")
        if cur.exists():
            os.replace(cur, tmp)
        os.replace(p, cur)
        if tmp.exists():
            os.replace(tmp, p)
        print("rollback-world: %s" % cur.name)
    systemctl("restart", "ocw-server")
    up = wait_up(wait_s)
    print("rollback-world: ocw-server restarted: %s" % ("up" if up else "NOT up"))
    return 0 if up else 1


# --------------------------------------------------------------------------
# Download areas, syncs
# --------------------------------------------------------------------------

_VERSION = re.compile(r"^v?(\d+)\.(\d+)\.(\d+)(?:[-+].*)?$")


def _vkey(name: str):
    m = _VERSION.match(name)
    return (1, tuple(int(x) for x in m.groups()), name) if m else (0, (), name)


def write_latest(root: Path, area: str, base_url: str = "") -> dict:
    """files/AREA/index.json (every versioned folder, newest first, with its
    files, sizes and hashes from its SHA256SUMS) and latest.json (the newest
    one): what an app could read later (spec 11.6 Q5)."""
    if area not in ("releases", "worlds"):
        raise ValueError("area must be releases or worlds")
    top = root / "www" / "files" / area
    sets = []
    for d in sorted((p for p in top.iterdir() if p.is_dir() and not p.name.startswith(".")),
                    key=lambda p: _vkey(p.name), reverse=True) if top.is_dir() else []:
        sp = d / "SHA256SUMS"
        if not sp.is_file():
            continue
        sums = parse_sums(sp.read_text(encoding="utf-8"))
        files = []
        for n in sorted(sums):
            p = d / n
            if p.is_file():
                files.append({"name": n, "size": p.stat().st_size, "sha256": sums[n],
                              "url": "%s/%s/%s/%s" % (base_url.rstrip("/"), area, d.name, n) if base_url
                              else "%s/%s" % (d.name, n)})
        sets.append({"version": d.name, "updated_unix": int(sp.stat().st_mtime), "files": files})
    index = {"area": area, "generated_unix": int(time.time()), "sets": sets}
    top.mkdir(parents=True, exist_ok=True)
    for fname, obj in (("index.json", index), ("latest.json", dict(sets[0], area=area) if sets else
                                                {"area": area, "version": None, "files": []})):
        tmp = top / ("." + fname + ".tmp")
        tmp.write_text(json.dumps(obj, indent=1, sort_keys=True) + "\n", encoding="utf-8")
        os.replace(tmp, top / fname)
    return index


# --------------------------------------------------------------------------
# The global grid on the files site (spec 4.7.4 S-3e): www/files/worlds/grid/
#
#   objects/AA/SHA256       every tile, graph block and L1 / L2 file, stored
#                           once by its SHA-256 (rsync sends only new ones)
#   manifests/SHA256.json   the block manifests, one folder for all versions
#                           (their names are their hashes, S-3c deviation 1)
#   VERSION/root.json       the version's signed root; VERSION/manifests is a
#                           link to ../manifests, its tiles/, blocks/ and lod/
#                           are hard links into objects/ (the paths the
#                           manifests name, so the format is unchanged)
#   latest                  the newest version's name, moved last (rename)
#   versions.json           the versions there, newest first
#   .incoming/VERSION/      plan.json and root.json of a publish in progress
#   .latest-history         every move of latest ("UNIX VERSION" lines)
# --------------------------------------------------------------------------

GRID_DIR = "www/files/worlds/grid"
_HEX64 = re.compile(r"^[0-9a-f]{64}$")
_GRID_VERSION = re.compile(r"^[A-Za-z0-9._-]{1,64}$")
_GRID_PATH = re.compile(r"^(tiles|blocks|lod)/[A-Za-z0-9._-]+(?:/[A-Za-z0-9._-]+)*$")


def grid_version_ok(v: str) -> bool:
    """A version is a folder name (ocw_world::grid::root::check_version)."""
    return bool(_GRID_VERSION.match(v or "")) and v not in (".", "..")


def grid_file_ok(rel: str) -> bool:
    """A file path of a version tree (tiles/, blocks/, lod/; no '..')."""
    return bool(_GRID_PATH.match(rel or "")) and ".." not in rel.split("/") and len(rel) <= 300


def grid_object_name(sha: str) -> str:
    return "%s/%s" % (sha[:2], sha)


def grid_root_info(path: Path) -> dict:
    """What versions.json says about a root.json (its signed part; the
    signature is the apps' business: the deploy side checks that it has one)."""
    raw = path.read_bytes()
    doc = json.loads(raw.decode("utf-8"))
    signed = doc.get("signed") if isinstance(doc, dict) else None
    if not isinstance(signed, dict):
        raise ValueError("%s: not a root manifest" % path)
    return {"version": signed.get("version"), "root_sha256": hashlib.sha256(raw).hexdigest(),
            "root_size": len(raw), "created_unix_s": signed.get("created_unix_s"),
            "zones": [z.get("zone") for z in signed.get("zones") or [] if isinstance(z, dict)],
            "manifests": len(signed.get("manifests") or []),
            "bytes": sum(int(m.get("bytes") or 0) for m in signed.get("manifests") or [] if isinstance(m, dict)),
            "signed": "signature" in doc and "key" in doc}


def grid_latest(grid: Path) -> str | None:
    try:
        v = (grid / "latest").read_text(encoding="utf-8").strip()
    except OSError:
        return None
    return v if grid_version_ok(v) else None


def write_grid_versions(grid: Path) -> dict:
    """grid/versions.json: every version folder with a root.json, newest
    first (by its creation time, then name), and which one latest names."""
    latest = grid_latest(grid)
    out = []
    for d in sorted(p for p in grid.iterdir() if p.is_dir() and grid_version_ok(p.name)
                    and p.name not in ("objects", "manifests")) if grid.is_dir() else []:
        try:
            info = grid_root_info(d / "root.json")
        except (OSError, ValueError):
            continue
        info["path"] = "%s/root.json" % d.name
        info["latest"] = d.name == latest
        out.append(info)
    out.sort(key=lambda i: (i.get("created_unix_s") or 0, i["path"]), reverse=True)
    doc = {"generated_unix": int(time.time()), "latest": latest, "versions": out}
    grid.mkdir(parents=True, exist_ok=True)
    _write(grid / "versions.json", json.dumps(doc, indent=1, sort_keys=True) + "\n")
    return doc


def _grid_plan(grid: Path, version: str) -> dict:
    inc = grid / ".incoming" / version
    plan = json.loads((inc / "plan.json").read_text(encoding="utf-8"))
    if plan.get("version") != version or not _HEX64.match(plan.get("root_sha256") or ""):
        raise ValueError("plan.json is not the plan of version %s" % version)
    files = plan.get("files")
    if not isinstance(files, dict) or not all(grid_file_ok(k) and _HEX64.match(str(v)) for k, v in files.items()):
        raise ValueError("plan.json: a file path or hash is not allowed")
    mans = plan.get("manifests")
    if not isinstance(mans, list) or not all(_HEX64.match(str(m)) for m in mans):
        raise ValueError("plan.json: a block manifest hash is not allowed")
    return plan


def grid_publish(root: Path, version: str) -> int:
    """Checks the objects and block manifests a version's plan names (every
    file hashed once; a cache skips unchanged ones; bad ones deleted so the
    next publish sends them again), then makes grid/VERSION – a temporary
    folder of hard links renamed into place, so a version appears whole or
    not at all. A version that is there already with the same root is left
    as it is; with another root it is refused (a version never changes)."""
    if not grid_version_ok(version):
        print("grid-publish: %r is not a world version" % version, file=sys.stderr)
        return 2
    grid = root / GRID_DIR
    inc = grid / ".incoming" / version
    try:
        plan = _grid_plan(grid, version)
    except (OSError, ValueError) as e:
        print("grid-publish: %s" % e, file=sys.stderr)
        return 2
    root_bytes = (inc / "root.json").read_bytes() if (inc / "root.json").is_file() else b""
    if hashlib.sha256(root_bytes).hexdigest() != plan["root_sha256"]:
        print("FAILED checksum root.json", file=sys.stderr)
        return 1
    objs = {grid_object_name(s): s for s in sorted(set(plan["files"].values()))}
    mans = {"%s.json" % s: s for s in plan["manifests"]}
    (grid / "objects").mkdir(parents=True, exist_ok=True)
    (grid / "manifests").mkdir(parents=True, exist_ok=True)
    failed = 0
    for d, sums in ((grid / "objects", objs), (grid / "manifests", mans)):
        res = verify(d, sums)
        for n in res["missing"]:
            print("FAILED missing %s/%s" % (d.name, n))
        for n in res["bad"]:
            print("FAILED checksum %s/%s" % (d.name, n))
            if safe_name(n) and (d / n).is_file():
                (d / n).unlink()
        failed += len(res["missing"]) + len(res["bad"])
        print("%s: ok %d (hashed %d)" % (d.name, len(res["ok"]), res["hashed"]))
    if failed:
        return 1
    dest = grid / version
    if (dest / "root.json").is_file():
        if sha256_file(dest / "root.json") == plan["root_sha256"]:
            print("grid %s: already there (the same root)" % version)
            shutil.rmtree(inc, ignore_errors=True)
            write_grid_versions(grid)
            return 0
        print("grid-publish: version %s is there with another root – a version never changes: "
              "sign the new build as a new version" % version, file=sys.stderr)
        return 1
    tmp = grid / (".%s.tmp-%d" % (version, os.getpid()))
    shutil.rmtree(tmp, ignore_errors=True)
    tmp.mkdir(parents=True)
    for rel, sha in sorted(plan["files"].items()):
        p = tmp / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        os.link(grid / "objects" / grid_object_name(sha), p)
    os.symlink("../manifests", tmp / "manifests")
    (tmp / "root.json").write_bytes(root_bytes)
    os.chmod(tmp / "root.json", 0o644)
    for d, _, _ in os.walk(tmp):
        os.chmod(d, 0o755)
    os.rename(tmp, dest)
    shutil.rmtree(inc, ignore_errors=True)
    write_grid_versions(grid)
    print("grid %s: %d file(s) linked, %d block manifest(s)" % (version, len(plan["files"]), len(mans)))
    return 0


def grid_set_latest(root: Path, version: str) -> int:
    """grid/latest names VERSION (written beside, renamed over: a reader
    sees the old or the new name, never half a file); the move is
    appended to .latest-history (the rollback's list)."""
    grid = root / GRID_DIR
    if not grid_version_ok(version) or not (grid / version / "root.json").is_file():
        print("grid-latest: no version %r there (publish-grid first)" % version, file=sys.stderr)
        return 1
    old = grid_latest(grid)
    if old == version:
        print("grid latest: %s (unchanged)" % version)
        write_grid_versions(grid)
        return 0
    _write(grid / "latest", version + "\n")
    os.chmod(grid / "latest", 0o644)
    with open(grid / ".latest-history", "a", encoding="utf-8") as f:
        f.write("%d %s\n" % (int(time.time()), version))
    write_grid_versions(grid)
    print("grid latest: %s → %s" % (old or "(none)", version))
    return 0


def grid_history(grid: Path) -> list:
    try:
        lines = (grid / ".latest-history").read_text(encoding="utf-8").splitlines()
    except OSError:
        return []
    return [p[1] for p in (l.split() for l in lines) if len(p) == 2 and grid_version_ok(p[1])]


def grid_rollback(root: Path, version: str | None = None) -> int:
    """latest back to VERSION, or to the version latest named before the
    current one (one that is still there)."""
    grid = root / GRID_DIR
    cur = grid_latest(grid)
    if version is None:
        hist = grid_history(grid)
        # The entries before the last move to the current version.
        while hist and hist[-1] == cur:
            hist.pop()
        version = next((v for v in reversed(hist) if v != cur and (grid / v / "root.json").is_file()), None)
        if version is None:
            print("grid-rollback: no earlier version to go back to", file=sys.stderr)
            return 1
    return grid_set_latest(root, version)


ART_AREAS = (("days", "Day zips: every screenshot, video, sound, log and the journal of a build day (text masked); "
                      "index.md describes the test-output files"),
             ("videos", "The day videos and the whole diary video (ocw-build-diary.mp4)"),
             ("gallery", "The gallery's zips: thumbnails and web copies of a day"),
             ("media", "Every published picture, video and sound, one folder per day"))


def _esc(s: str) -> str:
    return (str(s).replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;").replace('"', "&quot;"))


def _human(n: int) -> str:
    for f, u in ((1e9, "GB"), (1e6, "MB"), (1e3, "kB")):
        if n >= f:
            return "%.1f %s" % (n / f, u)
    return "%d B" % n


def _page(title: str, intro: str, rows: list, up: bool = True) -> str:
    """A plain listing page: no script, no external resources."""
    from urllib.parse import quote
    body = "".join('<tr><td><a href="%s">%s</a></td><td class="n">%s</td><td><code>%s</code></td></tr>'
                   % (quote(href), _esc(label), _esc(size), _esc(h)) for href, label, size, h in rows)
    return ("<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">"
            "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>%s</title>"
            "<style>body{font:15px/1.45 system-ui,sans-serif;margin:16px;max-width:1100px}"
            "table{border-collapse:collapse;width:100%%}td{padding:3px 8px;border-top:1px solid #ddd;"
            "overflow-wrap:anywhere}td.n{text-align:right;white-space:nowrap}code{font-size:11px;color:#666}"
            "@media(prefers-color-scheme:dark){body{background:#15121d;color:#ece8f4}a{color:#ff5c9d}"
            "td{border-color:#3a3150}code{color:#a99fbd}}</style></head><body><h1>%s</h1><p>%s</p>%s"
            "<table>%s</table></body></html>\n"
            % (_esc(title), _esc(title), intro, '<p><a href="../">↑ up</a></p>' if up else "", body))


def _write(p: Path, text: str):
    tmp = p.with_name("." + p.name + ".tmp")
    tmp.write_text(text, encoding="utf-8")
    os.replace(tmp, p)


def art_index(top: Path, base_url: str = "") -> dict:
    """index.html per art folder from its SHA256SUMS; media/DAY/SHA256SUMS
    split from media/SHA256SUMS (only files that are there). Returns
    {area: (files, bytes)}."""
    out = {}
    for area, what in ART_AREAS:
        d = top / area
        sp = d / "SHA256SUMS"
        if not sp.is_file():
            continue
        sums = parse_sums(sp.read_text(encoding="utf-8"))
        have = {n: h for n, h in sums.items() if (d / n).is_file()}
        total = sum((d / n).stat().st_size for n in have)
        out[area] = (len(have), total)
        if area == "media":
            days: dict = {}
            for n, h in have.items():
                day, _, name = n.partition("/")
                if name and "/" not in name:
                    days.setdefault(day, {})[name] = h
            rows = []
            for day in sorted(days, reverse=True):
                files = days[day]
                _write(d / day / "SHA256SUMS", format_sums(files))
                size = sum((d / day / n).stat().st_size for n in files)
                _write(d / day / "index.html", _page(
                    "OCW Build Diary – %s" % day, "%d pictures, videos and sounds of %s (%s); checksums: "
                    '<a href="SHA256SUMS">SHA256SUMS</a>.' % (len(files), _esc(day), _human(size)),
                    [(n, n, _human((d / day / n).stat().st_size), files[n]) for n in sorted(files)]))
                rows.append((day + "/", day, "%d files · %s" % (len(files), _human(size)), ""))
            _write(d / "index.html", _page("OCW Build Diary – media", _esc(what) + '. All checksums: '
                                           '<a href="SHA256SUMS">SHA256SUMS</a>.', rows))
        else:
            _write(d / "index.html", _page("OCW Build Diary – %s" % area, _esc(what) + '. Checksums: '
                                           '<a href="SHA256SUMS">SHA256SUMS</a>.',
                                           [(n, n, _human((d / n).stat().st_size), have[n]) for n in sorted(have)]))
    rows = [(a + "/", a, "%d files · %s" % out[a], "") for a, _ in ART_AREAS if a in out]
    if (top / "MANIFEST.tsv").is_file():
        rows.append(("MANIFEST.tsv", "MANIFEST.tsv", _human((top / "MANIFEST.tsv").stat().st_size),
                     "every file: size, SHA-256, source, URL"))
    _write(top / "index.html", _page(
        "OCW Build Diary – files", "The files of the OCW Build Diary, the art project of Open Cycling World: "
        + "; ".join("<b>%s/</b> %s" % (a, _esc(w)) for a, w in ART_AREAS) + ". Map and world renders contain "
        "OpenStreetMap-derived data: © OpenStreetMap contributors (ODbL).", rows, up=False))
    return out


ART_PRUNE_AREAS = ("media", "gallery", "days")  # where files not in the plan may be deleted
_ART_GENERATED = ("index.html", "SHA256SUMS")  # written by art-index / art-sync, never pruned


def _withheld_keys(withheld) -> set:
    """withheld.txt's lines (DAY/name) → {(DAY, name)}; others ignored."""
    out = set()
    for line in withheld:
        line = str(line).split("#", 1)[0].strip()  # a comment after the name too
        if not line:
            continue
        day, _, name = line.rpartition("/")
        if day and name and safe_name(line):
            out.add((day.split("/")[-1], name))
    return out


def _art_files(d: Path) -> dict:
    """The files of an art folder (relative name → size): no dot files or
    folders (.rsync-partial, the verify cache), no generated indexes."""
    out = {}
    for p in d.rglob("*"):
        rel = p.relative_to(d).as_posix()
        if any(part.startswith(".") for part in rel.split("/")) or p.name in _ART_GENERATED:
            continue
        if p.is_file() and not p.is_symlink():
            out[rel] = p.stat().st_size
    return out


def art_prune(top: Path, withheld, keep: dict | None = None, dry: bool = False) -> dict:
    """Deletes from the art folders under TOP every withheld file (matched by
    its day folder and name, in every area) and – with `keep` ({area: names
    of the publish plan}) – every file of media/, gallery/ and days/ that the
    plan does not name (an area the plan leaves empty is never pruned that
    way). Rewrites each touched folder's SHA256SUMS. Returns {"areas": {area:
    [(name, size, reason)]}, "found": {(DAY, name)}, "skipped": [areas]}."""
    keys = _withheld_keys(withheld)
    res = {"areas": {}, "found": set(), "skipped": []}
    for area, _ in ART_AREAS:
        d = top / area
        if not d.is_dir():
            continue
        sp = d / "SHA256SUMS"
        sums = parse_sums(sp.read_text(encoding="utf-8")) if sp.is_file() else {}
        files = _art_files(d)
        plan = None
        if keep is not None and area in ART_PRUNE_AREAS:
            plan = set(keep.get(area) or ())
            if not plan:
                res["skipped"].append(area)
                plan = None
        gone = []
        for name in sorted(set(files) | set(sums)):
            parts = name.split("/")
            hit = [(day, parts[-1]) for day in parts[:-1] if (day, parts[-1]) in keys]
            if hit:
                reason = "withheld"
                res["found"].update(hit)
            elif plan is not None and name not in plan:
                reason = "not in plan"
            else:
                continue
            gone.append((name, files.get(name, 0), reason))
        if not gone:
            continue
        res["areas"][area] = gone
        if dry:
            continue
        for name, _, _ in gone:
            p = d / name
            if safe_name(name) and p.is_file() and not p.is_symlink():
                p.unlink()
            sums.pop(name, None)
        if sp.is_file():
            _write(sp, format_sums(sums))
        # Folders left without a published file (a media day): their index and sums go too.
        for sub in sorted({(d / n).parent for n, _, _ in gone if "/" in n}, key=lambda p: -len(p.parts)):
            if sub.is_dir() and not _art_files(sub):
                for gen in _ART_GENERATED:
                    if (sub / gen).is_file():
                        (sub / gen).unlink()
                try:
                    sub.rmdir()
                except OSError:
                    pass  # dot files left (the verify cache): the folder stays, unlisted
    return res


def record_sync(root: Path, kind: str, info: dict):
    if not re.fullmatch(r"[a-z][a-z0-9-]{0,30}", kind):
        raise ValueError("bad sync kind")
    d = root / "state" / "syncs"
    d.mkdir(parents=True, exist_ok=True)
    tmp = d / (".%s.tmp" % kind)
    tmp.write_text(json.dumps(dict(info, at=int(time.time())), sort_keys=True), encoding="utf-8")
    os.replace(tmp, d / ("%s.json" % kind))


# --------------------------------------------------------------------------
# The home page's legal pages (spec 9.2 H1, Q7): the operator's details live
# in DATA_ROOT/config/home.toml on the server, not in git; home-sync sends
# the pages as NAME.tmpl.html with {{key}} placeholders and home-legal fills
# them into NAME.html (a missing detail shows as "[to be filled in by …]").
# --------------------------------------------------------------------------

HOME_CONFIG = "config/home.toml"
HOME_DIR = "www/home"
HOME_KEYS = (
    ("name", "the operator's name"),
    ("street", "street and number"),
    ("postcode_city", "postcode and city"),
    ("country", "country"),
    ("managing_directors", "managing director(s)"),
    ("register_court", "commercial register court"),
    ("register_number", "commercial register number (HRB …)"),
    ("vat_id", "VAT ID (or: none)"),
    ("email", "contact e-mail address (shown only as an image)"),
    ("phone", "telephone number (or: none – the line is left out)"),
)
# Keys whose lines a template wraps in {{#key}}…{{/key}}: the value "none"
# leaves the whole block out (no placeholder, not missing).
HOME_OPTIONAL = ("phone",)
# The contact e-mail is never text on the pages (user, 2026-11-30): only
# this image, rendered on the coordinator by `home-imprint` (ffmpeg
# drawtext), light and dark, 2x. Its names never contain the address.
CONTACT_IMAGES = {"light": "imprint-contact.png", "dark": "imprint-contact-dark.png"}
CONTACT_ALT = {"de": "E-Mail-Adresse (als Bild)", "en": "e-mail address (as an image)"}
_HOME_TOKEN = re.compile(r"\{\{([a-z_]+)\}\}")
_HOME_BLOCK = re.compile(r"\{\{#([a-z_]+)\}\}(.*?)\{\{/\1\}\}", re.S)
_COUNTRY_DE = {"Germany": "Deutschland", "Austria": "Österreich", "Switzerland": "Schweiz"}


def home_values_file(path: Path) -> dict:
    """The [imprint] table of a home.toml → {key: value} (known keys, text
    values, stripped; empty ones left out)."""
    import tomllib
    try:
        data = tomllib.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        return {}
    known = {k for k, _ in HOME_KEYS}
    t = data.get("imprint") or {}
    return {k: str(v).strip() for k, v in t.items() if k in known and isinstance(v, str) and v.strip()}


def png_size(path: Path) -> tuple | None:
    """(width, height) from a PNG's IHDR, or None."""
    try:
        with open(path, "rb") as f:
            head = f.read(24)
    except OSError:
        return None
    if len(head) < 24 or head[:8] != b"\x89PNG\r\n\x1a\n" or head[12:16] != b"IHDR":
        return None
    return int.from_bytes(head[16:20], "big"), int.from_bytes(head[20:24], "big")


def contact_images(site_dir: Path) -> dict | None:
    """The contact images in site_dir → {"light"|"dark": (src with ?v=hash,
    css width, css height)}, or None unless both are there."""
    out = {}
    for mode, name in CONTACT_IMAGES.items():
        size = png_size(site_dir / name)
        if not size:
            return None
        out[mode] = ("/%s?v=%s" % (name, sha256_file(site_dir / name)[:12]), max(1, size[0] // 2),
                     max(1, size[1] // 2))
    return out


def contact_html(images: dict, lang: str) -> str:
    """The contact e-mail as a picture: no text, no link, an alt that does
    not contain the address."""
    lsrc, w, h = images["light"]
    dsrc = images["dark"][0]
    return ('<picture class="mail"><source srcset="%s" media="(prefers-color-scheme: dark)">'
            '<img src="%s" alt="%s" width="%d" height="%d"></picture>'
            % (_esc(dsrc), _esc(lsrc), _esc(CONTACT_ALT[lang]), w, h))


def fill_legal(text: str, values: dict, images: dict | None = None) -> tuple:
    """{{key}} → the escaped value, or a visible placeholder naming what is
    missing; {{country_de}}: the country in German; {{email}} / {{email_de}}:
    the contact image (`images`, from contact_images) with an English /
    German alt – never the address; {{#key}}…{{/key}}: left out when the
    key is "none". → (text, missing keys)."""
    labels = dict(HOME_KEYS)
    missing: list = []
    who = values.get("name") or "the operator"

    def block(m):
        return "" if values.get(m.group(1), "").lower() == "none" else m.group(2)

    def sub(m):
        k = m.group(1)
        if k in ("country_de", "email_de"):
            k_lookup = k[:-3]
        else:
            k_lookup = k
        if k_lookup not in labels:
            return m.group(0)
        v = values.get(k_lookup, "")
        if k == "country_de":
            v = _COUNTRY_DE.get(v, v)
        if v and k_lookup == "email":
            if images:
                return contact_html(images, "de" if k == "email_de" else "en")
            if "email" not in missing:
                missing.append("email")
            return ('<span class="todo">[the contact e-mail\'s image is missing: '
                    'scripts/deploy-server.sh home-imprint MACHINE --set email=…]</span>')
        if v:
            return _esc(v)
        if k_lookup not in missing:
            missing.append(k_lookup)
        return '<span class="todo">[to be filled in by %s: %s]</span>' % (_esc(who), _esc(labels[k_lookup]))
    text = _HOME_BLOCK.sub(block, text)
    text = _HOME_TOKEN.sub(sub, text)
    order = [k for k, _ in HOME_KEYS]
    return text, sorted(missing, key=order.index)


def home_legal_dir(site_dir: Path, values: dict) -> list:
    """Every NAME.tmpl.html in site_dir → NAME.html (world-readable), the
    contact e-mail as the images in site_dir; returns the missing keys
    (sorted, each once)."""
    missing: set = set()
    images = contact_images(site_dir)
    for tmpl in sorted(site_dir.glob("*.tmpl.html")):
        text, miss = fill_legal(tmpl.read_text(encoding="utf-8"), values, images)
        missing.update(miss)
        out = tmpl.with_name(tmpl.name[: -len(".tmpl.html")] + ".html")
        _write(out, text)
        os.chmod(out, 0o644)
    order = [k for k, _ in HOME_KEYS]
    return sorted(missing, key=order.index)


def home_set(root: Path, key: str, value: str):
    """One detail into DATA_ROOT/config/home.toml (other keys kept; an
    empty value removes the key)."""
    if key not in dict(HOME_KEYS):
        raise ValueError("unknown key %r (known: %s)" % (key, " ".join(k for k, _ in HOME_KEYS)))
    value = value.strip()
    if "\n" in value or "\r" in value or len(value) > 300:
        raise ValueError("%s: one line of at most 300 characters" % key)
    path = root / HOME_CONFIG
    values = home_values_file(path)
    if value:
        values[key] = value
    else:
        values.pop(key, None)
    lines = ["# The home page's imprint (spec 9.2 Q7): set with `scripts/deploy-server.sh",
             "# home-imprint MACHINE`; filled into the legal pages by `ocw_site.py home-legal`.",
             "[imprint]"]
    lines += ["%s = %s" % (k, json.dumps(values[k], ensure_ascii=False)) for k, _ in HOME_KEYS if k in values]
    path.parent.mkdir(parents=True, exist_ok=True)
    _write(path, "\n".join(lines) + "\n")


def main(argv=None) -> int:
    a = list(sys.argv[1:] if argv is None else argv)
    if not a or a[0] in ("-h", "--help"):
        print(__doc__)
        return 0
    cmd, rest = a[0], a[1:]
    if cmd == "verify":
        d, sums_path = Path(rest[0]), Path(rest[1])
        names = None
        if "--names" in rest:
            names = [l for l in Path(rest[rest.index("--names") + 1]).read_text(encoding="utf-8").splitlines() if l]
        sums = parse_sums(sums_path.read_text(encoding="utf-8"))
        res = verify(d, sums, names)
        for n in res["missing"]:
            print("FAILED missing %s" % n)
        for n in res["bad"]:
            print("FAILED checksum %s" % n)
            if "--delete-bad" in rest and safe_name(n) and (d / n).is_file():
                (d / n).unlink()
        print("ok %d (hashed %d)" % (len(res["ok"]), res["hashed"]))
        return 1 if res["missing"] or res["bad"] else 0
    if cmd == "activate-server":
        return activate_server(Path(rest[0]), rest[1])
    if cmd == "rollback-server":
        return rollback_server(Path(rest[0]))
    if cmd == "prune-server":
        print(" ".join(prune_bundles(Path(rest[0]))) or "nothing to prune")
        return 0
    if cmd == "activate-accounts":
        return activate_server(Path(rest[0]), rest[1], area="accounts")
    if cmd == "rollback-accounts":
        return rollback_server(Path(rest[0]), area="accounts")
    if cmd == "prune-accounts":
        print(" ".join(prune_bundles(Path(rest[0]), area="accounts")) or "nothing to prune")
        return 0
    if cmd == "web-seed":
        return web_seed(Path(rest[0]), rest[1])
    if cmd == "web-activate":
        try:
            return web_activate(Path(rest[0]), rest[1])
        except ValueError as e:
            print("web-activate: %s" % e, file=sys.stderr)
            return 1
    if cmd == "web-rollback":
        try:
            return web_rollback(Path(rest[0]))
        except ValueError as e:
            print("web-rollback: %s" % e, file=sys.stderr)
            return 1
    if cmd == "prune-web":
        print(" ".join(prune_web(Path(rest[0]))) or "nothing to prune")
        return 0
    if cmd == "install-world":
        use = rest[rest.index("--use") + 1] if "--use" in rest else None
        return install_world(Path(rest[0]), Path(rest[1]), use)
    if cmd == "rollback-world":
        return rollback_world(Path(rest[0]), rest[1])
    if cmd == "set-session":
        return set_session(Path(rest[0]), rest[1:])
    if cmd == "record-sync":
        record_sync(Path(rest[0]), rest[1], json.loads(rest[2]))
        return 0
    if cmd == "art-index":
        res = art_index(Path(rest[0]), rest[1] if len(rest) > 1 else "")
        print("art index: " + ", ".join("%s %d" % (a, n) for a, (n, _) in res.items()))
        return 0
    if cmd == "art-prune":
        top, spec = Path(rest[0]), json.loads(Path(rest[1]).read_text(encoding="utf-8"))
        dry = "--dry-run" in rest
        res = art_prune(top, spec.get("withheld") or [], spec.get("keep"), dry=dry)
        verb = "would delete" if dry else "deleted"
        n_all = b_all = 0
        for area, gone in res["areas"].items():
            for name, size, reason in gone:
                print("%s %s/%s %s (%s)" % (verb, area, name, _human(size), reason))
        for area, gone in res["areas"].items():
            w = sum(1 for g in gone if g[2] == "withheld")
            b = sum(g[1] for g in gone)
            n_all, b_all = n_all + len(gone), b_all + b
            print("art-prune %s: %d file(s), %.1f MB (withheld %d, not in plan %d)"
                  % (area, len(gone), b / 1e6, w, len(gone) - w))
        listed = _withheld_keys(spec.get("withheld") or [])
        print("art-prune: %s %d file(s), %.1f MB; withheld: %d listed, %d found on the server"
              % (verb, n_all, b_all / 1e6, len(listed), len(res["found"])))
        for area in res["skipped"]:
            print("art-prune %s: the plan names no file there, nothing pruned as not in plan" % area)
        return 0
    if cmd == "latest":
        idx = write_latest(Path(rest[0]), rest[1], rest[2] if len(rest) > 2 else "")
        print("%s: %d version(s)%s" % (rest[1], len(idx["sets"]),
                                       (", latest " + idx["sets"][0]["version"]) if idx["sets"] else ""))
        return 0
    if cmd == "grid-publish":
        return grid_publish(Path(rest[0]), rest[1])
    if cmd == "grid-latest":
        return grid_set_latest(Path(rest[0]), rest[1])
    if cmd == "grid-rollback":
        return grid_rollback(Path(rest[0]), rest[1] if len(rest) > 1 else None)
    if cmd == "grid-versions":
        doc = write_grid_versions(Path(rest[0]) / GRID_DIR)
        for v in doc["versions"]:
            print("%s%s root %s… %d manifest(s) %s" % (v["path"].split("/")[0], " (latest)" if v["latest"] else "",
                                                     v["root_sha256"][:12], v["manifests"], _human(v["bytes"])))
        return 0
    if cmd == "home-legal":
        root = Path(rest[0])
        missing = home_legal_dir(root / HOME_DIR, home_values_file(root / HOME_CONFIG))
        print("home legal pages written; missing: %s" % (" ".join(missing) or "nothing"))
        return 0
    if cmd == "home-set":
        try:
            home_set(Path(rest[0]), rest[1], sys.stdin.readline())
        except ValueError as e:
            print("home-set: %s" % e, file=sys.stderr)
            return 2
        print("home-set: %s set (value not shown)" % rest[1])
        return 0
    print("unknown command %r" % cmd, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
