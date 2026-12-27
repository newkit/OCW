#!/usr/bin/env python3
"""The *GitHub CI* panel (spec 11.2 *GitHub's CI is watched*; dashboard
1.33.0): what GitHub says about main.

Every POLL_S (15 min) the dashboard runs `scripts/ci-status.sh`, which asks
GitHub once and writes the main checkout's test-output/ci-status/
(latest.json, events.jsonl). A question the coordinator asked meanwhile
counts too, and a restart of the dashboard asks no sooner. While GitHub
cannot be asked (exit 2) the wait doubles, up to BACKOFF_MAX_S.

The panel shows latest.json; a run whose jobs never got a runner is amber
and no alert, green with a pass of scripts/ci-mac-local.sh (read from its
record at once). A failing workflow is a red alert, and a watch
that got no answer for SILENT_S an amber one. Every change in events.jsonl
becomes one line in build-log/DAY/incidents.jsonl (kind `github-ci-failed` /
`github-ci-passed`). That file is written anew every hour by the art
project's collector, so missing lines of the last two days are added again.
"""

from __future__ import annotations

import datetime
import json
import subprocess
import sys
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent.parent / "scripts"))
import ci_status  # noqa: E402 – how "no runner" and our own Mac's result count

POLL_S = 900
BACKOFF_MAX_S = 4 * 3600
SILENT_S = 3 * 3600
TICK_S = 60
SCRIPT_TIMEOUT_S = 600
INCIDENT_DAYS = 2
KINDS = {"failed": "github-ci-failed", "new-cause": "github-ci-failed", "passed": "github-ci-passed"}


def run_script(repo: Path) -> int:
    return subprocess.run([str(repo / "scripts" / "ci-status.sh"), "--quiet"], cwd=str(repo), timeout=SCRIPT_TIMEOUT_S,
                          stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode


def _seconds(iso):
    try:
        return datetime.datetime.fromisoformat(iso).timestamp()
    except (TypeError, ValueError):
        return None


def _rows(p: Path) -> list:
    out = []
    try:
        lines = p.read_text(errors="replace").splitlines()
    except OSError:
        return out
    for line in lines:
        try:
            v = json.loads(line)
        except ValueError:
            continue
        if isinstance(v, dict):
            out.append(v)
    return out


def scan(d: Path) -> dict:
    """latest.json as the panel needs it."""
    try:
        st = json.loads((d / "latest.json").read_text())
    except (OSError, ValueError):
        return {"level": "none", "workflows": [], "error": None, "checked_at": None, "answered_at": None}
    flows = []
    for w in st.get("workflows") or []:
        latest, newer, since = w.get("latest") or {}, w.get("newer") or {}, w.get("since") or {}
        state, no_runner, mac = w.get("state"), w.get("no_runner") or [], None
        if state == "no-runner":  # our own Mac may have run it since GitHub was asked
            mac = ci_status.mac_local(d, latest.get("sha") or "", no_runner)
            state = ci_status.effective({"state": state, "mac_local": mac})
            if state == "fail":
                since = latest
        flows.append({
            "name": w.get("name"), "state": state, "no_runner": no_runner, "mac_local": mac, "sha": (latest.get("sha") or "")[:10],
            "time": latest.get("time"), "url": latest.get("url"), "number": latest.get("number"),
            "newer": {"sha": (newer.get("sha") or "")[:10], "status": newer.get("status")} if newer else None,
            "since": since.get("time"), "since_sha": (since.get("sha") or "")[:10], "since_known": w.get("since_known", True),
            "failed_runs": w.get("failed_runs", 1 if mac == "fail" else 0),
            "jobs": [{"job": j.get("job"), "step": j.get("step"), "error": (j.get("lines") or [""])[0].strip()}
                     for j in w.get("jobs") or []]})
    states = [w["state"] for w in flows]
    return {"level": "bad" if "fail" in states else "warn" if st.get("error") or not flows or "no-runner" in states else "ok", "workflows": flows,
            "error": st.get("error"), "checked_at": st.get("checked_at"), "answered_at": st.get("answered_at")}


def alerts(st: dict | None, now: float) -> list:
    out = []
    for w in (st or {}).get("workflows") or []:
        if w["state"] == "fail":
            j = (w["jobs"] or [{}])[0]
            out.append({"level": "bad", "kind": "github-ci", "text": "GitHub %s of main fails since %s (%d run%s)%s%s" % (
                w["name"], (w["since"] or "?")[:16].replace("T", " "), w["failed_runs"], "" if w["failed_runs"] == 1 else "s",
                ": job " + str(j["job"]) if j.get("job") else "", " – " + j["error"] if j.get("error") else "")
                + (" – failed on our own Mac" if w.get("mac_local") == "fail" else "")})
    t = _seconds((st or {}).get("answered_at"))
    if st and (now - t > SILENT_S if t else st.get("error")):
        out.append({"level": "warn", "kind": "github-ci", "text": "GitHub's CI result is unknown%s: %s" % (
            " since " + st["answered_at"][:16].replace("T", " ") if t else "", st.get("error") or "no answer was recorded")})
    return out


def write_incidents(d: Path, log_root: Path, now: float) -> int:
    """One incident line per change of the last days, none twice."""
    days: dict = {}
    for e in _rows(d / "events.jsonl"):
        t = _seconds(e.get("time"))
        if t is None or e.get("event") not in KINDS or now - t > INCIDENT_DAYS * 86400:
            continue
        at = datetime.datetime.fromtimestamp(t)
        days.setdefault(at.strftime("%Y-%m-%d"), []).append(
            {"time": at.strftime("%H:%M:%S"), "kind": KINDS[e["event"]], "source": "dashboard", "machine": "github",
             "text": e.get("text") or ""})
    n = 0
    for day, rows in days.items():
        p = log_root / day / "incidents.jsonl"
        have = {(r.get("time"), r.get("kind"), r.get("text")) for r in _rows(p)}
        new = [r for r in rows if (r["time"], r["kind"], r["text"]) not in have]
        if new:
            p.parent.mkdir(parents=True, exist_ok=True)
            with open(p, "a") as f:
                f.writelines(json.dumps(r, ensure_ascii=False) + "\n" for r in new)
            n += len(new)
    return n


class GithubCi:
    def __init__(self, repo: Path, log_root: Path | None, run=run_script, clock=time.time):
        self.repo = Path(repo)
        self.dir = self.repo / "test-output" / "ci-status"
        self.log_root = log_root  # None: no incident lines (--no-record)
        self.run = run
        self.clock = clock
        self.lock = threading.Lock()
        self.wait = POLL_S
        self.state: dict | None = None
        self.error: str | None = None
        self.tried = 0.0

    def refresh(self):
        """Reads the last answer; never asks GitHub."""
        st = scan(self.dir)
        with self.lock:
            self.state = st

    def tick(self) -> bool:
        """Asks GitHub when it is time (True), then reads the answer."""
        now = self.clock()
        last = max(self.tried, _seconds(scan(self.dir)["checked_at"]) or 0)
        due = now - last >= self.wait
        if due:
            self.tried = now
            code = self.run(self.repo)
            self.wait = POLL_S if code in (0, 1, 4) else min(self.wait * 2, BACKOFF_MAX_S)
        self.refresh()
        if self.log_root is not None:
            write_incidents(self.dir, Path(self.log_root), now)
        return due

    def safe_tick(self):
        try:
            self.tick()
            err = None
        except Exception as e:  # noqa: BLE001 – shown on the panel, never stops the dashboard
            err = "%s: %s" % (type(e).__name__, e)
        with self.lock:
            self.error = err

    def status(self) -> dict | None:
        with self.lock:
            st = dict(self.state) if self.state else None
            if self.error:
                st = dict(st or {"level": "warn", "workflows": [], "checked_at": None, "answered_at": None},
                          error=self.error)
        if st is not None:
            st["every_s"] = self.wait
        return st

    def loop(self, stop: threading.Event):
        while not stop.is_set():
            self.safe_tick()
            stop.wait(TICK_S)


def add_status(status: dict, ci: GithubCi | None) -> dict:
    """`github_ci` and its alerts."""
    if ci is not None:
        st = status["github_ci"] = ci.status()
        status["alerts"] = list(status.get("alerts") or []) + alerts(st, ci.clock())
    return status


def text(st: dict | None) -> list:
    if not st:
        return []
    lost = any(w["state"] == "no-runner" for w in st["workflows"])
    out = ["GitHub CI of main: %s" % {"ok": "passed", "bad": "FAILED"}.get(st["level"], "no runner" if lost else "unknown")]
    for w in st["workflows"]:
        out.append("  %s: %s %s %s" % (w["name"], w["state"], w["sha"], w["time"] or ""))
        if w.get("no_runner"):
            out.append("    no runner: %s%s" % (", ".join(w["no_runner"]), "; %s on our own Mac" % {
                "pass": "passed", "fail": "failed"}[w["mac_local"]] if w.get("mac_local") else ""))
        if w["state"] == "fail":
            out.append("    since %s (%s), %d runs" % (w["since"], w["since_sha"], w["failed_runs"]))
            out += ["    job %s: %s" % (j["job"], j["error"] or j["step"]) for j in w["jobs"]]
    if st.get("error"):
        out.append("  could not ask GitHub: %s" % st["error"])
    return out + [""]
