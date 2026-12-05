#!/usr/bin/env python3
"""The *Smoothness* card (spec 11.4.2 S10, dashboard 1.14.0).

Reads the frame-rate results of `make test-perf`, `make test-web-perf` and
`make test-soak` (scripts/test-perf.py, scripts/test-web-perf.py: one
`SCENE.json` per scene and run set in `test-output/perf/DATE/`, the soaks'
in `test-output/perf/soak-DATE-NNmin/`) of the main checkout and gives per
machine × app × scene

- the last result: PASS / FAIL / REGRESSION / NOT MEASURED, p50 / p99
  frame time, 1 % low, hitches a minute, against a baseline or not;
- a small trend: the p50 of the last [`TREND`] results;
- the hitch causes of the worst run (what the worst minute's hitches came
  with: tiles, compiles, uploads, …, *unexplained*);
- **the gate of 11.4.2 Q3 (b)**: the ride tests block a merge (they are
  part of `cargo test`), the frame-rate tests only warn – here, and in the
  merge report through `python3 smoothness.py REPO` –, and a regression
  (or a failed rule) in the last two results in a row of the same
  scene becomes a task (`task: true`, an amber line).

`python3 smoothness.py [REPO] [--json]` prints the same.
"""

from __future__ import annotations

import argparse
import json
import sys
import threading
import time
from pathlib import Path

# p50 values in the trend.
TREND = 8
# Results kept per group.
KEEP = 20
# Statuses that warn.
BAD = ("FAIL", "REGRESSION")
REFRESH_S = 600


def _load(path: Path) -> dict | None:
    try:
        v = json.loads(path.read_text())
    except (OSError, ValueError):
        return None
    return v if isinstance(v, dict) and "status" in v and "machine" in v else None


def scan(repo: Path) -> dict:
    """Every result under REPO/test-output/perf, grouped and newest last."""
    root = repo / "test-output" / "perf"
    groups: dict[tuple, list] = {}
    if root.is_dir():
        for f in sorted(root.glob("*/*.json")):
            r = _load(f)
            if not r:
                continue
            r["_file"] = str(f.relative_to(repo))
            r["_mtime"] = f.stat().st_mtime
            key = (r.get("machine", "?"), r.get("app", "?"), r.get("scene", "?"))
            groups.setdefault(key, []).append(r)
    rows = []
    for (machine, app, scene), rs in groups.items():
        rs.sort(key=lambda r: (r.get("date") or "", r["_mtime"]))
        rs = rs[-KEEP:]
        last = rs[-1]
        s = last.get("summary") or {}
        two_bad = len(rs) >= 2 and all(r.get("status") in BAD for r in rs[-2:])
        rows.append({
            "machine": machine, "app": app, "scene": scene, "kind": last.get("kind", "scene"),
            "date": last.get("date"), "status": last.get("status"), "gpu": last.get("gpu"),
            "baseline": bool(last.get("baseline")),
            "p50_ms": s.get("p50_ms"), "p99_ms": s.get("p99_ms"), "low1_fps": s.get("low1_fps"),
            "hitches_per_min": s.get("hitches_per_min"),
            "regressions": [g.get("measure") for g in last.get("regressions") or []],
            "failed": [r.get("name") for r in last.get("rules") or [] if not r.get("pass")],
            "causes": last.get("causes") or {},
            "trend": [(r.get("summary") or {}).get("p50_ms") for r in rs[-TREND:]],
            "task": two_bad,
            "file": last["_file"],
        })
    rows.sort(key=lambda r: (r["machine"], r["app"], r["scene"]))
    return {
        "rows": rows,
        "warnings": sum(1 for r in rows if r["status"] in BAD),
        "tasks": sum(1 for r in rows if r["task"]),
        "gate": "ride tests block (cargo test); frame-rate tests warn",
        "read_at": time.time(),
    }


class Smoothness:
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
        except Exception as e:  # noqa: BLE001 – shown on the card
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


def _f(v, digits=1):
    return "–" if v is None else f"{v:.{digits}f}"


def text(st: dict | None) -> list[str]:
    """The text output's (and the merge report's) lines."""
    if not st:
        return []
    if "rows" not in st:
        return ["Smoothness: " + (st.get("error") or "not read yet"), ""]
    rows = st["rows"]
    if not rows:
        return ["Smoothness: no frame-rate run yet (make test-perf / test-web-perf / test-soak)", ""]
    lines = [f"Smoothness ({st['gate']}): {st['warnings']} warning(s), {st['tasks']} task(s)"]
    for r in rows:
        line = (f"  {r['machine']} {r['app']} {r['scene']} {r.get('date') or ''}: {r['status']} – p50 {_f(r['p50_ms'])} ms, "
                f"p99 {_f(r['p99_ms'])} ms, 1 % low {_f(r['low1_fps'], 0)} fps, {_f(r['hitches_per_min'])} hitches/min"
                f"{'' if r['baseline'] else ', no baseline'}")
        if r["regressions"]:
            line += " – regression: " + ", ".join(r["regressions"])
        if r["failed"]:
            line += " – failed: " + "; ".join(r["failed"])
        if r["task"]:
            line += " – TASK: bad in the last two runs"
        lines.append(line)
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
