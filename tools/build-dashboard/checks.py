#!/usr/bin/env python3
"""The *Checks* panel (spec 11.2 *Only what changed*, stage 2; dashboard
1.21.0): the full runs that keep the merge check's skipping honest.

Reads the main checkout's test-output/checks/:
- nightly/latest.json – the last nightly full run without skipping
  (scripts/check-nightly.sh run): when, which commit, pass / fail, the
  failed parts, its machines;
- trace/latest.json – the last traced weekly run (scripts/check-nightly.sh
  trace): pass / fail / incomplete, the unknown reads per crate and the
  ready-to-paste [inputs] entry;
- skip-bugs.jsonl – the skip-bug alarm: a unit that failed with the
  fingerprint of a recorded pass (a skipping run would have reused it).
  The panel turns red while one of the last [`RECENT_DAYS`] days is there.

`python3 checks.py [REPO] [--json]` prints the same.
"""

from __future__ import annotations

import argparse
import datetime
import json
import sys
import threading
import time
from pathlib import Path

RECENT_DAYS = 7
SHOWN = 10
REFRESH_S = 300
# a nightly run older than this is reported as missing (the coordinator
# starts it once a day), a traced run older than TRACE_STALE_DAYS likewise
NIGHTLY_STALE_H = 36
TRACE_STALE_DAYS = 9


def _json(p: Path):
    try:
        v = json.loads(p.read_text())
        return v if isinstance(v, dict) else None
    except (OSError, ValueError):
        return None


def _age_s(iso, now: float):
    try:
        return now - datetime.datetime.fromisoformat(iso).timestamp()
    except (TypeError, ValueError):
        return None


def scan(repo: Path, now: float | None = None) -> dict:
    now = time.time() if now is None else now
    d = repo / "test-output" / "checks"
    nightly = _json(d / "nightly" / "latest.json")
    trace = _json(d / "trace" / "latest.json")
    bugs = []
    try:
        for line in (d / "skip-bugs.jsonl").read_text().splitlines():
            try:
                b = json.loads(line)
            except ValueError:
                continue
            if isinstance(b, dict):
                bugs.append(b)
    except OSError:
        pass
    recent = [b for b in bugs if (_age_s(b.get("time"), now) or 0) <= RECENT_DAYS * 86400]
    out = {"skip_bugs": len(bugs), "recent_skip_bugs": len(recent), "read_at": now,
           "bugs": [{"time": b.get("time"), "kind": b.get("kind"), "name": b.get("name"),
                     "platform": b.get("platform"), "cause": b.get("cause"), "tests": (b.get("tests") or [])[:5],
                     "same_tree": b.get("same_tree"),
                     "pass_branch": (b.get("pass") or {}).get("branch"), "pass_time": (b.get("pass") or {}).get("time"),
                     "run_head": ((b.get("run") or {}).get("head") or "")[:10]}
                    for b in bugs[-SHOWN:][::-1]]}
    if nightly:
        age = _age_s(nightly.get("time"), now)
        out["nightly"] = {"time": nightly.get("time"), "head": (nightly.get("head") or "")[:10],
                          "exit": nightly.get("exit"), "failed": nightly.get("failed") or [],
                          "machines": sorted(nightly.get("machines") or {}), "seconds": nightly.get("seconds"),
                          "skip_bugs": nightly.get("skip_bugs", 0),
                          "stale": age is not None and age > NIGHTLY_STALE_H * 3600}
    if trace:
        age = _age_s(trace.get("time"), now)
        unknown = trace.get("unknown") or {}
        out["trace"] = {"time": trace.get("time"), "head": (trace.get("head") or "")[:10],
                        "status": trace.get("status"), "why": trace.get("why"), "machine": trace.get("machine"),
                        "seconds": trace.get("seconds"),
                        "unknown": {c: [u.get("pattern") for u in us] for c, us in sorted(unknown.items())},
                        "suggestion": trace.get("suggestion"),
                        "stale": age is not None and age > TRACE_STALE_DAYS * 86400}
    level = "ok"
    if (nightly and nightly.get("exit")) or (trace and trace.get("status") not in (None, "PASS")) \
            or out.get("nightly", {}).get("stale") or out.get("trace", {}).get("stale") or not nightly or not trace:
        level = "warn"
    if recent:
        level = "bad"
    out["level"] = level
    return out


class Checks:
    """The dashboard's reader (refreshed every [`REFRESH_S`])."""

    def __init__(self, repo: Path | None):
        self.repo = repo
        self.lock = threading.Lock()
        self.state: dict | None = None
        self.error: str | None = None

    def refresh(self):
        if self.repo is None:
            return
        try:
            st = scan(self.repo)
            with self.lock:
                self.state, self.error = st, None
        except Exception as e:  # noqa: BLE001 – shown on the panel
            with self.lock:
                self.error = str(e)

    def status(self) -> dict | None:
        with self.lock:
            if self.state is None:
                return {"error": self.error} if self.error else None
            out = dict(self.state)
            if self.error:
                out["error"] = self.error
            return out

    def loop(self, stop: threading.Event):
        while not stop.is_set():
            self.refresh()
            stop.wait(REFRESH_S)


def text(st: dict | None) -> list[str]:
    """The text output's lines."""
    if not st:
        return []
    if "level" not in st:
        return ["Checks: " + (st.get("error") or "not read yet"), ""]
    lines = ["Checks (full runs; spec 11.2 *Only what changed*): %s" % st["level"]]
    n = st.get("nightly")
    lines.append("  nightly: " + ("no run yet (scripts/check-nightly.sh run)" if not n else
                                  "%s %s %s%s%s" % (n["time"], n["head"], "PASS" if n["exit"] == 0 else "FAIL",
                                                    " – failed: " + ", ".join(n["failed"]) if n["failed"] else "",
                                                    " – STALE" if n["stale"] else "")))
    t = st.get("trace")
    lines.append("  trace:   " + ("no run yet (scripts/check-nightly.sh trace)" if not t else
                                  "%s %s %s – %s%s" % (t["time"], t["head"], t["status"], t["why"],
                                                       " – STALE" if t["stale"] else "")))
    if t:
        for c, ps in t["unknown"].items():
            lines.append("    %s reads %s" % (c, ", ".join(ps)))
    lines.append("  skip bugs: %d in the last %d days, %d in all" % (st["recent_skip_bugs"], RECENT_DAYS, st["skip_bugs"]))
    for b in st["bugs"]:
        lines.append("    %s %s %s on %s: %s (passed %s on %s)" % (b["time"], b["kind"], b["name"], b["platform"],
                                                                 b["cause"], b["pass_time"], b["pass_branch"]))
    lines.append("")
    return lines


def main(argv=None) -> int:
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("repo", nargs="?", default=str(Path(__file__).resolve().parents[2]))
    p.add_argument("--json", action="store_true")
    a = p.parse_args(argv)
    st = scan(Path(a.repo))
    print(json.dumps(st, indent=1) if a.json else "\n".join(text(st)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
