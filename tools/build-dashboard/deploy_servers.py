#!/usr/bin/env python3
"""Deploy servers in the build dashboard (spec 11.6, dashboard 1.11.0).

A machine of config/machines.toml with the role "deploy" (roles =
["deploy"]) hosts the public services – the game server, the art site, the
world and release downloads (the deploy kit in the private repository
ocw-server, deploy/server/README.md there). It is never a build
machine:

- scripts/remote.sh refuses `run` and `sync` there (exit 3, also for
  deploys: OCW_REMOTE_DEPLOY=1 does not open it), `enabled` says so;
  `ssh`, `field`, `fetch` and `put` work (fetch / put relative to its
  `data_root`, not a checkout);
- the dashboard polls it with its own read-only snippet (`script`: load,
  memory, disks, the kit's services, the kit's health file) and shows it in
  its own panel (`deploy_servers` in /api/status), never among the build
  machines: no slots, queue, janitor pass, battery probe or cutover check;
- the janitor and scripts/remote-gc.sh never plan or run a cleanup there
  (janitor.Janitor, janitor.inventory / run_ops and remote_gc.py refuse it);
- build_machines.py cannot enable it or give it slots.

`is_deploy` accepts a Machine, a machine state (dict) or a roles list, so
every place can ask the same question.
"""

from __future__ import annotations

import json
import re
import time

DEPLOY_ROLE = "deploy"
DEFAULT_DATA_ROOT = "/srv/ocw"
# The machine's domains (machines.toml), masked like its host everywhere.
DOMAIN_KEYS = ("game_domain", "art_domain", "files_domain")
# The kit's systemd units the card shows (a missing unit is left out).
SERVICES = ("ocw-server", "caddy", "livekit", "nftables", "fail2ban", "unattended-upgrades",
            "ocw-health.timer", "ocw-backup.timer")
DISK_WARN_PCT = 85.0
CERT_WARN_DAYS = 14
HEALTH_STALE_S = 30 * 60   # the health timer runs every 5 min


# Values that mark a deploy entry as not filled in yet (machines.toml).
_PLACEHOLDER_HOST = re.compile(r"(?i)(todo|^$|\.invalid$|(^|\.)example\.(org|com|net)$|^example\.|^(192\.0\.2|198\.51\.100|203\.0\.113)\.)")


def setup_issue(cfg) -> str | None:
    """Why a deploy entry cannot be reached yet (None: it can): `enabled =
    false` in machines.toml, or a host / user / key still a placeholder
    (TODO, *.example.org, *.invalid, a documentation address). Accepts the
    machine's table (dict) or a Machine."""
    get = cfg.get if isinstance(cfg, dict) else (lambda k, d=None: getattr(cfg, "cfg", {}).get(k, d))
    if get("enabled", True) is False:
        return "not set up yet (enabled = false in machines.toml)"
    host = str(get("host") or "")
    if _PLACEHOLDER_HOST.search(host):
        return "not set up yet (host is a placeholder)"
    for k in ("user", "identity_file"):
        if "todo" in str(get(k) or "").lower():
            return "not set up yet (%s is a placeholder)" % k
    return None


class NotForDeployServers(RuntimeError):
    """Raised when a build, test or cleanup step is asked to run on a deploy server."""


def is_deploy(m) -> bool:
    """True for a deploy server: a Machine (`roles` / `deploy`), a machine
    state dict or a roles list / string ("deploy" in it, any case)."""
    if m is None:
        return False
    if isinstance(m, dict):
        if m.get("deploy") is True:
            return True
        roles = m.get("roles")
    elif isinstance(m, (list, tuple, str)):
        roles = m
    else:
        if getattr(m, "deploy", None) is True:
            return True
        roles = getattr(m, "roles", None)
    if isinstance(roles, str):
        roles = re.findall(r"[A-Za-z_]+", roles)
    return any(str(r).strip().lower() == DEPLOY_ROLE for r in roles or [])


def build_only(machines: list) -> list:
    """The machines that may build, test and be cleaned: every one but the deploy servers."""
    return [m for m in machines if not is_deploy(m)]


def refuse(m, what: str):
    """Raises NotForDeployServers when m is a deploy server."""
    if is_deploy(m):
        raise NotForDeployServers("%s is a deploy server: no %s there (spec 11.6)" % (getattr(m, "name", m), what))


def split(states: list, machines: list) -> tuple:
    """(build machine states, deploy server states) of one poll round."""
    deploy = {m.name for m in machines if is_deploy(m)}
    build, servers = [], []
    for st in states:
        (servers if st.get("name") in deploy or is_deploy(st) else build).append(st)
    return build, servers


# --------------------------------------------------------------------------
# The poll (read-only, runs on the server under /bin/sh)
# --------------------------------------------------------------------------

SCRIPT = r"""
export LC_ALL=C
echo @@home; echo "$HOME"
echo @@nproc; nproc 2>/dev/null || getconf _NPROCESSORS_ONLN
echo @@loadavg; cat /proc/loadavg
echo @@uptime; cat /proc/uptime
echo @@meminfo; grep -E '^(MemTotal|MemAvailable|SwapTotal|SwapFree):' /proc/meminfo
echo @@dfroot; df -Pk / | tail -n 1
echo @@dfdata; df -Pk @DATA@ 2>/dev/null | tail -n 1
echo @@services
for s in @SERVICES@; do
  st=$(systemctl is-active "$s" 2>/dev/null); en=$(systemctl is-enabled "$s" 2>/dev/null)
  printf '%s %s %s\n' "$s" "${st:-unknown}" "${en:-not-found}"
done
echo @@health; cat @DATA@/state/health.json 2>/dev/null
echo
echo @@now; date +%s
echo @@end
"""


def _sh_word(path: str) -> str:
    """A POSIX shell word for a configured path ("~/x" keeps the tilde)."""
    if path.startswith("~/"):
        return '"$HOME"/' + _quote(path[2:])
    return _quote(path)


def _quote(s: str) -> str:
    return "'" + s.replace("'", "'\"'\"'") + "'"


def script(data_root: str = DEFAULT_DATA_ROOT) -> str:
    """The poll command (one ssh call; the login shell runs /bin/sh)."""
    body = SCRIPT.replace("@DATA@", _sh_word(data_root or DEFAULT_DATA_ROOT)).replace("@SERVICES@", " ".join(SERVICES))
    return "/bin/sh -c " + _quote(body)


def _sections(text: str) -> dict:
    out, cur = {}, None
    for line in text.splitlines():
        if re.fullmatch(r"@@\w+", line.strip()):
            cur = line.strip()[2:]
            out[cur] = []
        elif cur is not None:
            out[cur].append(line)
    return out


def _df(lines: list, name: str):
    for l in lines:
        f = l.split()
        if len(f) >= 6 and f[1].isdigit():
            used, free = int(f[2]) * 1024, int(f[3]) * 1024
            return {"name": name, "dev": f[0], "total": int(f[1]) * 1024, "used": used, "free": free,
                    "pct": round(100.0 * used / (used + free), 1) if used + free else None}
    return None


def parse(text: str) -> dict:
    """The poll's output → the state shown on the card (pure)."""
    s = _sections(text)
    out: dict = {"deploy": True}
    home = (s.get("home") or [""])[0].strip()
    if home:
        out["home"] = home
    try:
        out["ncpu"] = int((s.get("nproc") or ["0"])[0])
    except ValueError:
        pass
    la = (s.get("loadavg") or [""])[0].split()
    if len(la) >= 3:
        out["load"] = [float(x) for x in la[:3]]
    up = (s.get("uptime") or [""])[0].split()
    if up:
        out["uptime"] = float(up[0])
    kv = {}
    for l in s.get("meminfo") or []:
        m = re.match(r"(\w+):\s+(\d+)", l)
        if m:
            kv[m.group(1)] = int(m.group(2)) * 1024
    if kv.get("MemTotal"):
        out["mem_total"] = kv["MemTotal"]
        out["mem_used"] = kv["MemTotal"] - kv.get("MemAvailable", 0)
    if kv.get("SwapTotal"):
        out["swap_total"] = kv["SwapTotal"]
        out["swap_used"] = kv["SwapTotal"] - kv.get("SwapFree", 0)
    disks = []
    root = _df(s.get("dfroot") or [], "system")
    data = _df(s.get("dfdata") or [], "data")
    if root:
        disks.append(root)
    if data and (not root or data["dev"] != root["dev"]):
        disks.append(data)
    elif root and data:
        root["name"] = "system, data"
    for d in disks:
        d.pop("dev", None)
    out["disks"] = disks
    services = {}
    for l in s.get("services") or []:
        f = l.split()
        if len(f) >= 3 and f[2] != "not-found":
            services[f[0]] = {"active": f[1], "enabled": f[2]}
    out["services"] = services
    raw = "\n".join(s.get("health") or []).strip()
    if raw:
        try:
            h = json.loads(raw)
            if isinstance(h, dict):
                out["health"] = h
        except ValueError:
            out["health_error"] = "health.json unreadable"
    try:
        out["now"] = int((s.get("now") or ["0"])[0])
    except ValueError:
        pass
    return out


def problems(st: dict, now: float | None = None) -> list:
    """What needs a look on one deploy server (texts, empty = healthy)."""
    now = time.time() if now is None else now
    name = st.get("name", "?")
    if st.get("online") is None or st.get("not_set_up"):
        return []
    if not st.get("online"):
        return ["%s: deploy server unreachable (%s)" % (name, st.get("error") or "?")]
    out = []
    for svc, v in sorted((st.get("services") or {}).items()):
        if v.get("enabled") in ("enabled", "static") and v.get("active") not in ("active", "activating", "reloading"):
            out.append("%s: %s is %s" % (name, svc, v.get("active")))
    for d in st.get("disks") or []:
        if d.get("pct") is not None and d["pct"] > DISK_WARN_PCT:
            out.append("%s: disk %s %.0f %% full" % (name, d["name"], d["pct"]))
    h = st.get("health") or {}
    for role, c in sorted((h.get("certs") or {}).items()):
        days = c.get("days_left") if isinstance(c, dict) else None
        if isinstance(days, (int, float)) and days < CERT_WARN_DAYS:
            out.append("%s: the %s certificate ends in %d days" % (name, role, days))
        elif isinstance(c, dict) and c.get("error"):
            out.append("%s: %s certificate: %s" % (name, role, c["error"]))
    gen = h.get("generated_unix")
    if h and isinstance(gen, (int, float)) and now - gen > HEALTH_STALE_S:
        out.append("%s: health report is %d min old" % (name, (now - gen) // 60))
    if h and h.get("join") is False:
        out.append("%s: the join endpoint does not answer" % name)
    return out


def add_status(status: dict, servers: list, now: float | None = None) -> dict:
    """`deploy_servers` in the status, their problems as amber alerts."""
    status["deploy_servers"] = servers
    alerts = [{"level": "warn", "text": t} for st in servers for t in problems(st, now)]
    if alerts:
        status["alerts"] = list(status.get("alerts") or []) + alerts
    return status


def _bytes(n) -> str:
    if n is None:
        return "?"
    n = float(n)
    for unit in ("B", "KiB", "MiB", "GiB", "TiB"):
        if abs(n) < 1024 or unit == "TiB":
            return ("%.0f %s" if unit in ("B", "KiB") else "%.1f %s") % (n, unit)
        n /= 1024
    return "?"


def text_lines(servers: list, now: float | None = None) -> list:
    """--once: one block per deploy server."""
    if not servers:
        return []
    lines = ["deploy servers (never build or test):"]
    for st in servers:
        if st.get("not_set_up"):
            lines.append("  %-14s %s" % (st.get("name"), st.get("error")))
            continue
        if not st.get("online"):
            lines.append("  %-14s UNREACHABLE (%s)" % (st.get("name"), st.get("error")))
            continue
        parts = []
        if st.get("load"):
            parts.append("load %.2f/%s" % (st["load"][0], st.get("ncpu") or "?"))
        if st.get("mem_total"):
            parts.append("mem %s/%s" % (_bytes(st.get("mem_used")), _bytes(st["mem_total"])))
        for d in st.get("disks") or []:
            parts.append("disk %s %s%% (%s free)" % (d["name"], "?" if d.get("pct") is None else "%.0f" % d["pct"],
                                                    _bytes(d.get("free"))))
        lines.append("  %-14s online  %s" % (st.get("name"), ", ".join(parts)))
        svcs = st.get("services") or {}
        if svcs:
            lines.append("    services: " + ", ".join("%s %s" % (k, v.get("active")) for k, v in sorted(svcs.items())))
        h = st.get("health") or {}
        certs = h.get("certs") or {}
        if certs:
            lines.append("    certificates: " + ", ".join(
                "%s %s" % (k, ("%s days" % v.get("days_left")) if isinstance(v, dict) and v.get("days_left") is not None
                           else (v.get("error") if isinstance(v, dict) else "?")) for k, v in sorted(certs.items())))
        syncs = h.get("syncs") or {}
        if syncs:
            lines.append("    last syncs: " + ", ".join(
                "%s %s" % (k, time.strftime("%Y-%m-%d %H:%M", time.localtime(v.get("at"))) if isinstance(v, dict)
                           and isinstance(v.get("at"), (int, float)) else "?") for k, v in sorted(syncs.items())))
        for p in problems(st, now):
            lines.append("    WARN " + p)
    lines.append("")
    return lines
