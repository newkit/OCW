#!/usr/bin/env python3
"""Fix commits and their tests (spec 11.4.3 T4, dashboard 1.12.0).

The regression rule (spec 11.4, CLAUDE.md): every bug fix gets a test that
reproduces the bug **at the layer where the rider saw it** – the app glue
(input, menu, systems), the other rider's view, the real network path –
not only in the pure core, where a test of the fixed function passes while
the wiring around it stays broken (both bugs of 2026-11-30 were of that
kind).

This module reads the main checkout's history (read-only: `git log`,
`git show`) for the fix commits of the last days that changed Rust code
and sorts them by the tests they added:

- **none** – no test function (`#[test]`, `#[tokio::test]`,
  `#[wasm_bindgen_test]`) and no script test (`scripts/test-*`) added;
- **pure** – tests only in the pure crates (`ocw-sim`, `ocw-world`,
  `ocw-protocol`, …: the layer L1 of `docs/testing/use-case-matrix.md`);
- **rider** – a test in a layer the rider reaches: `ocw-client` (one or
  more clients on the in-memory server), `ocw-ui`, `ocw-render`, the apps,
  the server, a script test.

The dashboard lists the first two kinds (`fix_tests` in `/api/status`, the
*Fix commits* panel) so a fix without a test where it showed is seen the
same day. `python3 fix_tests.py [REPO] [--days N] [--json]` prints the
list.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import threading
import time
from pathlib import Path

# A fix commit: its subject says so ("Fix: …", "fixes …", "Regression …").
FIX_RE = re.compile(r"\b(fix|fixes|fixed|regression|bug|bugfix)\b", re.IGNORECASE)
# A test function added in a diff line.
TEST_RE = re.compile(r"^\+\s*#\[(?:tokio::test|test|wasm_bindgen_test)\b")
# Crates whose tests check the pure core only (layer L1).
PURE_CRATES = frozenset({
    "ocw-core", "ocw-sim", "ocw-world", "ocw-protocol", "ocw-fit", "ocw-sky", "ocw-weather",
    "ocw-audio", "ocw-voice", "ocw-devices", "ocw-worldgen", "ocw-worldstore", "ocw-assets",
    "ocw-map", "ocw-edit", "ocw-bridge", "ocw-auth", "ocw-account-api", "ocw-xr",
})
DEFAULT_DAYS = 14
REFRESH_S = 600
KINDS = ("none", "pure", "rider")


def layer(path: str) -> str | None:
    """"pure", "rider", or None (not a test file's layer: docs, specs)."""
    p = path.replace("\\", "/")
    if p.startswith("scripts/test-") or p.startswith("deploy/"):
        return "rider"
    parts = p.split("/")
    if len(parts) >= 2 and parts[0] == "crates":
        return "pure" if parts[1] in PURE_CRATES else "rider"
    if parts[0] in ("apps", "services", "tools"):
        return "rider"
    return None


def is_fix(subject: str) -> bool:
    """A fix commit by its subject (merges are never one)."""
    s = subject.strip()
    return not s.startswith("Merge") and bool(FIX_RE.search(s))


def classify(diff: str) -> dict:
    """What a commit's diff (`git show --format= -U0`) changed: `code`
    (Rust files), `tests` per layer (test functions or script tests added),
    and the `kind` (none / pure / rider)."""
    tests = {"pure": 0, "rider": 0}
    code = False
    path = None
    for line in diff.splitlines():
        if line.startswith("+++ "):
            target = line[4:].strip()
            path = None if target == "/dev/null" else target[2:] if target.startswith("b/") else target
            if path and path.endswith(".rs"):
                code = True
            # A new or changed script test counts as a test of its layer.
            if path and path.startswith("scripts/test-"):
                tests["rider"] += 1
            continue
        if path and TEST_RE.match(line):
            lay = layer(path)
            if lay:
                tests[lay] += 1
    kind = "rider" if tests["rider"] else "pure" if tests["pure"] else "none"
    return {"code": code, "tests": tests, "kind": kind}


def _git(repo: Path, *args: str, run=subprocess.run) -> str:
    return run(["git", "-C", str(repo), *args], capture_output=True, text=True, timeout=60).stdout


def scan(repo: Path, days: int = DEFAULT_DAYS, now: float | None = None, run=subprocess.run) -> dict:
    """The fix commits of the last `days` on the checked-out branch that
    changed Rust code, sorted by the tests they added."""
    now = time.time() if now is None else now
    since = int(now - days * 86400)
    log = _git(repo, "log", "--no-merges", "--since=@%d" % since, "--format=%H%x1f%ct%x1f%s", run=run)
    fixes = []
    for line in log.splitlines():
        sha, ts, subject = (line.split("\x1f") + ["", ""])[:3]
        if not sha or not is_fix(subject):
            continue
        diff = _git(repo, "show", "--format=", "-U0", "--no-color", "--no-ext-diff", sha, run=run)
        c = classify(diff)
        if not c["code"]:
            continue
        fixes.append({"sha": sha[:10], "time": int(ts) if ts.isdigit() else None, "subject": subject,
                      "kind": c["kind"], "tests": c["tests"]})
    counts = {k: sum(1 for f in fixes if f["kind"] == k) for k in KINDS}
    return {"days": days, "at": now, "fixes": len(fixes), "counts": counts,
            "listed": [f for f in fixes if f["kind"] != "rider"]}


class FixTests:
    """The scan, refreshed in the background (every 10 minutes)."""

    def __init__(self, repo: Path | None, days: int = DEFAULT_DAYS):
        self.repo, self.days = repo, days
        self.lock = threading.Lock()
        self.state: dict | None = None
        self.error: str | None = None

    def refresh(self):
        if self.repo is None:
            return
        try:
            st = scan(self.repo, self.days)
            with self.lock:
                self.state, self.error = st, None
        except Exception as e:  # git missing, a timeout: keep the last scan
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
    """Lines for the dashboard's text output."""
    if not st or "counts" not in st:
        return []
    c = st["counts"]
    out = ["Fix commits (%d days): %d – %d without a test, %d with pure-layer tests only, %d at the rider's layer"
           % (st["days"], st["fixes"], c["none"], c["pure"], c["rider"])]
    for f in st["listed"]:
        out.append("  %s %s  %s" % (f["sha"], "no test" if f["kind"] == "none" else "pure only", f["subject"]))
    return out


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description="Fix commits without a test at the rider's layer (spec 11.4.3 T4)")
    ap.add_argument("repo", nargs="?", type=Path, default=Path(__file__).resolve().parent.parent.parent)
    ap.add_argument("--days", type=int, default=DEFAULT_DAYS)
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args(argv)
    st = scan(a.repo, a.days)
    print(json.dumps(st, indent=2) if a.json else "\n".join(text(st)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
