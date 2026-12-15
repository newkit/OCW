#!/usr/bin/env python3
"""Build machines switched on and off, and their build slot counts
(spec §11.2, v2.66).

The settings live in config/build-machines.toml of the main checkout
(git-ignored, next to machines.toml, which stays the user's hand-edited
file). It uses the same TOML subset as machines.toml, so scripts/remote.sh
reads it with its `field` lookup:

    [[machine]]
    name = "leela"
    enabled = false
    slots = 2
    reason = "excluded by the user, 2026-11-13"
    note = "kiosk only"
    changed_by = "dashboard"
    changed_at = "2026-11-13T21:04:05+01:00"

- `enabled = false`: `remote.sh MACHINE run|sync` refuses the machine (exit
  3); ssh, field, fetch, put and deploys (scripts/deploy-test.sh) stay
  allowed. No entry, or no `enabled` key: enabled.
- `slots`: the machine's build slot count; wins over machines.toml and the
  OS default; OCW_REMOTE_SLOTS still wins for a single call. A new count
  applies to runs started after the change.
- `priority`, `nice` (dashboard 1.18.0): the machine's build priority for
  runs started after the change (normal | low | background, nice 0-19; spec
  11.2 *Build priority*). Wins over machines.toml and the OS default;
  OCW_REMOTE_PRIORITY still wins for a single call. Without `priority` but
  with `nice`, the machines.toml / OS level is used with that nice value.
- `note`: a short free-text note shown on the dashboard card (any state).
- `battery_stop`, `battery_start` (dashboard 1.8.0): the battery guard of a
  laptop (battery_guard.py). Below `battery_stop` % (two readings in a row)
  the dashboard disables the machine with `disabled_by = "battery-guard"`;
  above `battery_start` % it enables it again – only when the guard was what
  disabled it. `guard_action`, `guard_at`, `guard_percent`: its last action.
  Any other change of `enabled` or `reason` sets `disabled_by` to who did it
  (or clears it), so the guard never re-enables a machine someone else
  disabled. Flat keys, so remote.sh's line lookup is not disturbed.

The same file holds the coordinator's setting (dashboard 1.5.0): how many
agents (Claude Code subagents in worktrees) may run on the coordinator (deb)
at once. The table comes before the machines; remote.sh's lookup skips it:

    [coordinator]
    max_agents = 5
    changed_by = "dashboard"
    changed_at = "2026-11-16T15:00:00+01:00"

No table or no valid `max_agents`: the default (5). The dashboard and the
CLI set 1-16; scripts/agent-slots.sh compares it with the running agents.

The build dashboard changes it (POST /api/machines with the token of
config/dashboard-token); every change is one JSON line in
test-output/build-log/DAY/machines.jsonl (who, when, what) for the art
project. From a shell:

    python3 tools/build-dashboard/build_machines.py list
    python3 tools/build-dashboard/build_machines.py set leela --disable --reason "kiosk only"
    python3 tools/build-dashboard/build_machines.py set marge --enable --slots 3
    python3 tools/build-dashboard/build_machines.py set leela --battery-guard 20:80   # or off
    python3 tools/build-dashboard/build_machines.py agents 4
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
import tempfile
import threading
import time
from pathlib import Path

FILE_NAME = "build-machines.toml"
LOG_NAME = "machines.jsonl"
MIN_SLOTS, MAX_SLOTS = 1, 8          # what the dashboard and the CLI may set
MAX_FILE_SLOTS = 64                  # what a hand-edited file may hold (0 = no limit)
MIN_AGENTS, MAX_AGENTS = 1, 16      # agents on the coordinator: what the dashboard and the CLI may set
DEFAULT_AGENTS = 5                   # deb ran out of memory with ~10 agents (2026-11-15)
MAX_FILE_AGENTS = 64                 # what a hand-edited file may hold
COORDINATOR = "coordinator"          # the table's name, and the `machine` of its log lines
MAX_REASON = 200
PRIORITY_LEVELS = ("normal", "low", "background")
DEPLOY_REASON = "deploy server: never builds or tests (role deploy)"
MAX_BY = 40
GUARD = "battery-guard"              # disabled_by / changed_by / source of the battery guard's changes
GUARD_ACTIONS = ("disabled", "enabled")
_UNSET = object()
_CTRL = re.compile(r"[\x00-\x1f\x7f]")

HEADER = """\
# Build machines: enabled for building, and their build slot counts.
# Written by the build dashboard (tools/build-dashboard/build_machines.py);
# git-ignored. scripts/remote.sh refuses `run` and `sync` on a machine with
# enabled = false (exit 3; ssh, fetch, put and deploys stay allowed). `slots`
# wins over machines.toml and the OS default; OCW_REMOTE_SLOTS wins for a call.
# [coordinator] max_agents: agents that may run at once on the coordinator
# (deb); scripts/agent-slots.sh reads it before an agent is started.
"""


def clean_text(s, n: int) -> str:
    """One line of text: control characters removed, at most n characters."""
    if s is None:
        return ""
    if not isinstance(s, str):
        raise ValueError("text expected")
    return _CTRL.sub(" ", s).strip()[:n]


def toml_str(s: str) -> str:
    """A TOML basic string that remote.sh's line lookup reads back: `#`
    (which it takes for a comment) as \\u0023, no control characters."""
    s = _CTRL.sub(" ", str(s))
    s = s.replace("\\", "\\\\").replace('"', '\\"').replace("#", "\\u0023")
    return '"%s"' % s


def parse_guard(text) -> dict | None:
    """"20:80" (or {"stop": 20, "start": 80}) → {"stop": 20, "start": 80};
    "off" / "" / None → None. Raises ValueError unless 1 <= stop < start <= 99."""
    if text is None:
        return None
    if isinstance(text, dict):
        return check_guard(text.get("stop"), text.get("start"))
    if not isinstance(text, str):
        raise ValueError("battery guard: STOP:START (e.g. 20:80) or off")
    t = text.strip().lower()
    if t in ("", "off", "none", "no"):
        return None
    m = re.fullmatch(r"(\d{1,3})\s*[:/]\s*(\d{1,3})", t)
    if not m:
        raise ValueError("battery guard: STOP:START (e.g. 20:80) or off")
    return check_guard(int(m.group(1)), int(m.group(2)))


def check_guard(stop, start) -> dict:
    for v in (stop, start):
        if isinstance(v, bool) or not isinstance(v, int):
            raise ValueError("battery guard: whole percent values")
    if not 1 <= stop < start <= 99:
        raise ValueError("battery guard: 1 <= stop < start <= 99 (e.g. 20:80)")
    return {"stop": stop, "start": start}


def iso(t: float) -> str:
    lt = time.localtime(t)
    off = time.strftime("%z", lt)
    return time.strftime("%Y-%m-%dT%H:%M:%S", lt) + (off[:3] + ":" + off[3:] if off else "")


def parse(text: str) -> dict:
    """name -> normalized entry {enabled, slots, reason, note, changed_by,
    changed_at}; unknown keys and broken values are dropped."""
    from dashboard import parse_machines  # same TOML subset as machines.toml

    _, items = parse_machines(text)
    out = {}
    for it in items:
        name = it.get("name")
        if not isinstance(name, str) or not name:
            continue
        slots = it.get("slots")
        if isinstance(slots, bool) or not isinstance(slots, int) or not 0 <= slots <= MAX_FILE_SLOTS:
            slots = None
        e = {"enabled": it.get("enabled") is not False, "slots": slots}
        pr, nc = it.get("priority"), it.get("nice")
        e["priority"] = pr if isinstance(pr, str) and pr in PRIORITY_LEVELS else None
        e["nice"] = nc if isinstance(nc, int) and not isinstance(nc, bool) and 0 <= nc <= 19 else None
        for k, n in (("reason", MAX_REASON), ("note", MAX_REASON), ("changed_by", MAX_BY), ("changed_at", 40),
                     ("disabled_by", MAX_BY), ("guard_action", 20), ("guard_at", 40)):
            v = it.get(k)
            e[k] = clean_text(v, n) if isinstance(v, str) else ""
        try:
            e["battery_guard"] = check_guard(it.get("battery_stop"), it.get("battery_start"))
        except ValueError:
            e["battery_guard"] = None
        if e["guard_action"] not in GUARD_ACTIONS:
            e["guard_action"], e["guard_at"] = "", ""
        gp = it.get("guard_percent")
        e["guard_percent"] = gp if isinstance(gp, int) and not isinstance(gp, bool) and 0 <= gp <= 100 else None
        out[name] = e
    return out


def _coordinator_table(text: str) -> dict:
    """The raw keys of the [coordinator] table (tomllib when the file is
    valid TOML, else a line parser like the tolerant one of machines.toml)."""
    try:
        import tomllib  # type: ignore

        t = tomllib.loads(text).get(COORDINATOR)
        return dict(t) if isinstance(t, dict) else {}
    except Exception:  # ImportError or a syntax error in the file
        pass
    from dashboard import _KEY_RE, _parse_value

    out, inside = {}, False
    for line in text.splitlines():
        s = line.strip()
        if not s or s.startswith("#"):
            continue
        if s.startswith("["):
            inside = s.replace(" ", "") == "[%s]" % COORDINATOR
            continue
        m = _KEY_RE.match(line)
        if inside and m:
            v = _parse_value(m.group(2))
            if v is not None:
                out[m.group(1)] = v
    return out


def parse_coordinator(text: str) -> dict:
    """The [coordinator] table normalized: {max_agents (None when missing or
    broken), changed_by, changed_at}."""
    t = _coordinator_table(text)
    n = t.get("max_agents")
    if isinstance(n, bool) or not isinstance(n, int) or not 1 <= n <= MAX_FILE_AGENTS:
        n = None
    out = {"max_agents": n}
    for k, ln in (("changed_by", MAX_BY), ("changed_at", 40)):
        v = t.get(k)
        out[k] = clean_text(v, ln) if isinstance(v, str) else ""
    return out


def render(entries: dict, order=(), coordinator: dict | None = None) -> str:
    """The file for `entries` (name -> entry), machines in `order` first,
    with the [coordinator] table first when it holds a limit."""
    names = [n for n in order if n in entries] + sorted(n for n in entries if n not in order)
    out = [HEADER]
    c = coordinator or {}
    if c.get("max_agents") is not None:
        out.append("[%s]" % COORDINATOR)
        out.append("max_agents = %d" % c["max_agents"])
        for k in ("changed_by", "changed_at"):
            if c.get(k):
                out.append("%s = %s" % (k, toml_str(c[k])))
        out.append("")
    for n in names:
        e = entries[n]
        out.append("[[machine]]")
        out.append("name = %s" % toml_str(n))
        out.append("enabled = %s" % ("true" if e.get("enabled", True) else "false"))
        if e.get("slots") is not None:
            out.append("slots = %d" % e["slots"])
        if e.get("priority"):
            out.append("priority = %s" % toml_str(e["priority"]))
        if e.get("nice") is not None:
            out.append("nice = %d" % e["nice"])
        for k in ("reason", "note", "changed_by", "changed_at"):
            if e.get(k):
                out.append("%s = %s" % (k, toml_str(e[k])))
        g = e.get("battery_guard")
        if g:
            out.append("battery_stop = %d" % g["stop"])
            out.append("battery_start = %d" % g["start"])
        if e.get("disabled_by"):
            out.append("disabled_by = %s" % toml_str(e["disabled_by"]))
        if e.get("guard_action"):
            out.append("guard_action = %s" % toml_str(e["guard_action"]))
            if e.get("guard_at"):
                out.append("guard_at = %s" % toml_str(e["guard_at"]))
            if e.get("guard_percent") is not None:
                out.append("guard_percent = %d" % e["guard_percent"])
        out.append("")
    return "\n".join(out)


def effective_priority(m, e: dict) -> dict | None:
    """Machine m's build priority as remote.sh applies it for new runs
    (OCW_REMOTE_PRIORITY per call aside): the dashboard's choice in entry `e`
    > machines.toml > the OS default. {level, source (dashboard |
    machines.toml | default), nice, how, config: the level without the
    dashboard's choice and its source, dashboard: whether it is set here}.
    A dashboard `nice` alone keeps the machines.toml / OS level."""
    base = getattr(m, "priority", None)
    if base is None:
        return None
    from dashboard import priority_setting

    dp, dn = e.get("priority"), e.get("nice")
    if not dp and dn is None:
        return dict(base, config={"level": base["level"], "source": base["source"]}, dashboard=False, nice_set=False)
    cfg_level, cfg_nice = getattr(m, "priority_cfg", (None, None))
    level = dp or (cfg_level or None)
    nice = dn if dn is not None else (None if dp else cfg_nice)
    r = priority_setting(level, nice, m.os, "dashboard")
    if r["source"] == "default":  # the dashboard only gave a nice value
        r["source"] = "dashboard"
    return dict(r, config={"level": base["level"], "source": base["source"]}, dashboard=True, nice_set=dn is not None)


class BuildMachines:
    """config/build-machines.toml, re-read when it changes (also hand
    edits or the CLI), and the change log in the build log."""

    def __init__(self, path: Path, log_root: Path | None = None, clock=time.time):
        self.path = Path(path)
        self.log_root = Path(log_root) if log_root else None
        self.clock = clock
        self.lock = threading.Lock()
        self._key = None
        self._entries: dict = {}
        self._coord: dict = {}
        self.error = None
        self.read_only = False  # dashboard --no-machine-settings

    def entries(self) -> dict:
        try:
            st = self.path.stat()
            key = (st.st_mtime_ns, st.st_size)
        except OSError:
            self._key, self._entries, self._coord, self.error = None, {}, {}, None
            return {}
        if key != self._key:
            try:
                text = self.path.read_text(encoding="utf-8")
                self._entries, self._coord = parse(text), parse_coordinator(text)
                self.error = None
            except (OSError, UnicodeDecodeError) as e:
                self._entries, self._coord, self.error = {}, {}, "%s: %s" % (self.path.name, type(e).__name__)
            self._key = key
        return self._entries

    def coordinator(self) -> dict:
        """The coordinator's setting: max_agents (the file, else the
        default), where it is from, and who changed it when."""
        self.entries()  # re-reads the file when it changed
        c = self._coord or {}
        n = c.get("max_agents")
        return {"max_agents": n if n is not None else DEFAULT_AGENTS,
                "source": "dashboard" if n is not None else "default", "default": DEFAULT_AGENTS,
                "min": MIN_AGENTS, "max": MAX_AGENTS, "changed_by": c.get("changed_by") or "",
                "changed_at": c.get("changed_at") or ""}

    def set_max_agents(self, n, by: str = "dashboard", source: str = "dashboard", order=()) -> dict:
        """Sets how many agents may run on the coordinator (validated, 1-16),
        writes the file atomically (the machines' entries unchanged) and logs
        the change; returns the new setting."""
        if isinstance(n, bool) or not isinstance(n, int) or not MIN_AGENTS <= n <= MAX_AGENTS:
            raise ValueError("max_agents must be a whole number from %d to %d" % (MIN_AGENTS, MAX_AGENTS))
        by = clean_text(by, MAX_BY) or source
        with self.lock:
            entries = {k: dict(v) for k, v in self.entries().items()}
            before = self.coordinator()
            now = self.clock()
            self._write(render(entries, order, {"max_agents": n, "changed_by": by, "changed_at": iso(now)}))
            after = self.coordinator()
            self._log_line(now, {"time": iso(now), "machine": COORDINATOR, "source": source, "by": by,
                                 "changes": {"max_agents": [before["max_agents"], after["max_agents"]]}
                                 if before["max_agents"] != after["max_agents"] else {},
                                 "max_agents": after["max_agents"]})
            return after

    def effective(self, m) -> dict:
        """The settings of Machine m that remote.sh applies: enabled, slots
        (override > machines.toml > OS default) and where the count is from.
        A deploy server (role "deploy") is never enabled and has no slots,
        whatever the file says (deploy_servers.py)."""
        if getattr(m, "deploy", False):
            return {"enabled": False, "reason": DEPLOY_REASON, "note": "", "slots": 0, "slots_source": "deploy",
                    "slots_config": 0, "changed_by": "", "changed_at": "", "battery_guard": None,
                    "disabled_by": "role", "guard_last": None, "priority": None}
        e = self.entries().get(m.name) or {}
        if e.get("slots") is not None:
            slots, src = e["slots"], "dashboard"
        else:
            slots, src = m.slots, ("machines.toml" if getattr(m, "slots_configured", False) else "default")
        return {"enabled": e.get("enabled", True), "reason": e.get("reason") or "", "note": e.get("note") or "", "slots": slots,
                "slots_source": src, "slots_config": m.slots, "changed_by": e.get("changed_by") or "",
                "changed_at": e.get("changed_at") or "", "battery_guard": e.get("battery_guard"),
                "priority": effective_priority(m, e),
                "disabled_by": (e.get("disabled_by") or "") if not e.get("enabled", True) else "",
                "guard_last": {"action": e["guard_action"], "at": e.get("guard_at") or "",
                               "percent": e.get("guard_percent")} if e.get("guard_action") else None}

    def update(self, m, enabled=None, slots=None, reason=None, note=None, by: str = "dashboard", source: str = "dashboard",
               order=(), battery_guard=_UNSET, guard_event=None, priority=None, nice=None) -> dict:
        """Changes Machine m's entry (validated), writes the file atomically
        and logs the change; returns the new effective settings. A new entry
        starts with the machine's current slot count.

        battery_guard: {"stop", "start"} / "20:80" sets the guard, None or
        "off" removes it (left out: unchanged). guard_event ("disabled" or
        "enabled", percent): only the battery guard passes it; its disable is
        marked disabled_by = "battery-guard". Every other change of enabled
        or reason marks the machine as disabled by `by` (or clears it).

        priority: "normal" | "low" | "background" sets the build priority of
        new runs, "" or "default" removes the dashboard's choice (machines.toml
        and the OS default apply again). nice: 0-19, "" removes it."""
        if getattr(m, "deploy", False):
            raise ValueError("%s is a deploy server: it never builds (no enabling, no slots)" % m.name)
        if battery_guard is not _UNSET:
            battery_guard = parse_guard(battery_guard)
        if guard_event is not None and (not isinstance(guard_event, tuple) or guard_event[0] not in GUARD_ACTIONS):
            raise ValueError("guard_event: (disabled|enabled, percent)")
        if enabled is not None and not isinstance(enabled, bool):
            raise ValueError("enabled must be true or false")
        if slots is not None and (isinstance(slots, bool) or not isinstance(slots, int)
                                  or not MIN_SLOTS <= slots <= MAX_SLOTS):
            raise ValueError("slots must be a whole number from %d to %d" % (MIN_SLOTS, MAX_SLOTS))
        if priority is not None and priority != "" and priority != "default" and priority not in PRIORITY_LEVELS:
            raise ValueError("priority must be normal, low, background or default")
        if nice is not None and nice != "" and (isinstance(nice, bool) or not isinstance(nice, int) or not 0 <= nice <= 19):
            raise ValueError("nice must be a whole number from 0 to 19")
        if (enabled is None and slots is None and note is None and reason is None and battery_guard is _UNSET
                and priority is None and nice is None):
            raise ValueError("nothing to change (enabled, slots, priority, reason, note or battery guard)")
        reason = clean_text(reason, MAX_REASON) if reason is not None else None
        note = clean_text(note, MAX_REASON) if note is not None else None
        by = clean_text(by, MAX_BY) or source
        with self.lock:
            entries = {k: dict(v) for k, v in self.entries().items()}
            before = self.effective(m)
            e = entries.get(m.name) or {"enabled": True, "slots": None}
            prio_only = (priority is not None or nice is not None) and enabled is None and slots is None \
                and note is None and reason is None and battery_guard is _UNSET
            if e.get("slots") is None and not prio_only:
                e["slots"] = before["slots"]
            if enabled is not None:
                e["enabled"] = enabled
                # A reason belongs to the disabled state; enabling clears it.
                e["reason"] = (reason or e.get("reason") or "") if not enabled else (reason or "")
            elif reason is not None:
                e["reason"] = reason
            if slots is not None:
                e["slots"] = slots
            if note is not None:  # "" clears it
                e["note"] = note
            if priority is not None:
                e["priority"] = priority if priority in PRIORITY_LEVELS else None
            if nice is not None:
                e["nice"] = nice if nice != "" else None
            if battery_guard is not _UNSET:
                e["battery_guard"] = battery_guard
            now = self.clock()
            if enabled is not None or reason is not None:
                if e.get("enabled", True):
                    e["disabled_by"] = ""
                elif guard_event is not None:
                    e["disabled_by"] = GUARD
                elif enabled is not None or e.get("disabled_by") == GUARD:
                    # Disabled (or the guard's reason replaced) by someone else:
                    # the guard never enables it again.
                    e["disabled_by"] = by
            if guard_event is not None:
                pct = guard_event[1]
                e["guard_action"], e["guard_at"] = guard_event[0], iso(now)
                e["guard_percent"] = int(round(pct)) if isinstance(pct, (int, float)) else None
            e["changed_by"], e["changed_at"] = by, iso(now)
            entries[m.name] = e
            self._write(render(entries, order, self._coord))
            after = self.effective(m)
            self._log(now, m.name, source, by, before, after, guard_event)
            return after

    def log_apply(self, m, result: dict, by: str = "dashboard", source: str = "dashboard"):
        """Logs an "apply to running jobs" (priority_apply.apply_to_running)
        in the event log of the machine changes."""
        now = self.clock()
        self._log_line(now, {"time": iso(now), "machine": m.name, "source": source,
                             "by": clean_text(by, MAX_BY) or source, "kind": "priority-apply", "changes": {},
                             "priority": {"level": result.get("level"), "nice": result.get("nice")},
                             "processes": result.get("total"), "changed": result.get("changed"),
                             "failed": result.get("failed"), "error": result.get("error") or "",
                             "summary": result.get("summary") or ""})

    def _write(self, text: str):
        self.path.parent.mkdir(parents=True, exist_ok=True)
        fd, tmp = tempfile.mkstemp(prefix=".build-machines.", dir=str(self.path.parent))
        try:
            with os.fdopen(fd, "w", encoding="utf-8") as f:
                f.write(text)
            os.chmod(tmp, 0o644)
            os.replace(tmp, self.path)
            # What was written is the state now, also when a quick second
            # write leaves the file's mtime and size as they were.
            st = self.path.stat()
            self._key, self._entries, self._coord = (st.st_mtime_ns, st.st_size), parse(text), parse_coordinator(text)
            self.error = None
        except BaseException:
            try:
                os.unlink(tmp)
            except OSError:
                pass
            raise

    def _log(self, now, name, source, by, before, after, guard_event=None):
        changes = {k: [before[k], after[k]] for k in ("enabled", "slots", "reason", "note", "battery_guard")
                   if before[k] != after[k]}
        pb, pa = _prio_key(before.get("priority")), _prio_key(after.get("priority"))
        if pb != pa:
            changes["priority"] = [pb, pa]
        line = {"time": iso(now), "machine": name, "source": source, "by": by, "changes": changes,
                "enabled": after["enabled"], "slots": after["slots"], "reason": after["reason"],
                "note": after["note"], "priority": pa, "battery_guard": after["battery_guard"], "disabled_by": after["disabled_by"]}
        if guard_event is not None:  # an event for the art project's incident log
            line["kind"] = GUARD
            line["guard"] = {"action": guard_event[0], "percent": guard_event[1]}
        self._log_line(now, line)

    def _log_line(self, now, line: dict):
        if self.log_root is None:
            return
        try:
            d = self.log_root / time.strftime("%Y-%m-%d", time.localtime(now))
            d.mkdir(parents=True, exist_ok=True)
            with open(d / LOG_NAME, "a", encoding="utf-8") as f:
                f.write(json.dumps(line, ensure_ascii=False, sort_keys=True) + "\n")
        except OSError as e:  # the log must never block a change
            print("build log: %s" % e, file=sys.stderr)


def _prio_key(p) -> str:
    """"low (nice 15, machines.toml)" for the change log."""
    if not p:
        return ""
    return "%s (nice %s, %s)" % (p["level"], p["nice"], p["source"])


def guard_text(e: dict) -> str:
    """The battery guard of effective settings `e` for the card and the
    text output: "battery guard 20 % / 80 %" and its last action, or ""."""
    g = e.get("battery_guard")
    if not g:
        return ""
    t = "battery guard %d %% / %d %%" % (g["stop"], g["start"])
    last = e.get("guard_last")
    if last:
        pct = " at %d %%" % last["percent"] if last.get("percent") is not None else ""
        t += " (last: %s building%s, %s)" % (last["action"], pct, (last.get("at") or "").replace("T", " ")[:16])
    return t


def main(argv=None) -> int:
    import dashboard as d

    ap = argparse.ArgumentParser(description="Enable/disable build machines and set their build slots")
    ap.add_argument("--config", type=Path, help="config directory (default: config/ of the main checkout)")
    ap.add_argument("--log", type=Path, help="build log directory (default: test-output/build-log of the main checkout)")
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("list", help="the machines with their effective settings")
    s = sub.add_parser("set", help="change a machine")
    s.add_argument("machine")
    g = s.add_mutually_exclusive_group()
    g.add_argument("--enable", dest="enabled", action="store_true", default=None)
    g.add_argument("--disable", dest="enabled", action="store_false")
    s.add_argument("--slots", type=int)
    s.add_argument("--priority", metavar="normal|low|background|default",
                   help="build priority of new runs (default = machines.toml / OS default again)")
    s.add_argument("--nice", metavar="0-19|\"\"", help="nice value of the priority (\"\" clears it)")
    s.add_argument("--reason")
    s.add_argument("--note", help="free-text note shown on the card (\"\" clears it)")
    s.add_argument("--battery-guard", metavar="STOP:START|off",
                   help="disable below STOP %% battery, enable again above START %% (e.g. 20:80), or off")
    s.add_argument("--by", default="cli")
    ag = sub.add_parser("agents", help="show or set how many agents may run on the coordinator (deb)")
    ag.add_argument("max_agents", nargs="?", type=int, help="the new limit (%d-%d)" % (MIN_AGENTS, MAX_AGENTS))
    ag.add_argument("--by", default="cli")
    a = ap.parse_args(argv)
    repo = d.HERE.parent.parent
    cfg = a.config or d.find_config_dir(repo)
    machines = d.load_machines(cfg)
    bm = BuildMachines(cfg / FILE_NAME, a.log or (d.main_checkout(repo) / "test-output" / "build-log"))
    if a.cmd == "set":
        m = next((x for x in machines if x.name == a.machine), None)
        if m is None:
            print("no machine %r in machines.toml" % a.machine, file=sys.stderr)
            return 2
        try:
            bm.update(m, a.enabled, a.slots, a.reason, a.note, a.by, "cli", [x.name for x in machines],
                      **({} if a.battery_guard is None else {"battery_guard": a.battery_guard}),
                      priority=a.priority, nice=(a.nice if a.nice in (None, "") else int(a.nice)))
        except ValueError as e:
            print(e, file=sys.stderr)
            return 2
    if a.cmd == "agents":
        if a.max_agents is not None:
            try:
                bm.set_max_agents(a.max_agents, a.by, "cli", [x.name for x in machines])
            except ValueError as e:
                print(e, file=sys.stderr)
                return 2
        c = bm.coordinator()
        print("agents on the coordinator: at most %d (%s)" % (c["max_agents"], "set in the dashboard"
                                                              if c["source"] == "dashboard" else "default"))
        return 0
    for m in machines:
        e = bm.effective(m)
        pr = e.get("priority")
        print("%-14s %-8s slots %d (%s)%s" % (m.name, "enabled" if e["enabled"] else "DISABLED", e["slots"],
                                             e["slots_source"], "".join(" – " + x for x in (
                                                 "priority " + pr["level"] + " (" + pr["source"] + ")" if pr else "",) if x) + "".join(" – " + x for x in (e["reason"], e["note"],
                                                                                            guard_text(e)) if x)))
    c = bm.coordinator()
    print("%-14s at most %d agents (%s)" % ("coordinator", c["max_agents"], c["source"]))
    return 0


if __name__ == "__main__":
    sys.exit(main())
