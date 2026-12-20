#!/usr/bin/env python3
"""Build-time trends (spec 11.2 *Every run records its profile*).

    build_trends.py [REPO] [--json] [--days N] [--top N]

Reads what every `scripts/remote.sh run` and every merge check recorded –
`test-output/build-log/DAY/runs.jsonl` (seconds, machine, command, wait_s,
`timings` = the 20 slowest compile units, `tests` = the 20 slowest tests) and
`test-output/checks/<tree>.json` (the parts of a merge check and their steps'
profiles) – and prints

- per kind of run (workspace tests, clippy, web build, merge-check parts …)
  and machine: the median wall time per day (build-slot wait taken off) over
  the last N days (default 7) and its change against the N days before;
- the slowest crates' compile times and the slowest tests now;
- the crates and tests that grew most: the median of their last N days
  against the N days before (at least two samples each).

`--json` prints the same as data (the dashboard's *Build times* card reads
it through `report()`). Tests: python3 scripts/test_build_trends.py
"""
from __future__ import annotations

import argparse
import datetime
import json
import re
import statistics
import sys
from pathlib import Path

DAYS = 7
TOP = 8
MIN_SAMPLES = 2  # per window, for a grower
MIN_DELTA_S = 0.5  # smaller growth is noise


def kind_of(cmd: str) -> str | None:
    """The comparable kind of a run from its command, None for the rest
    (merge-check runs are in the check records)."""
    c = cmd or ""
    if "@@step" in c or "ocw_rc=0" in c:
        return None
    if "clippy" in c:
        return "clippy"
    if re.search(r"test-web-build|make web\b|wasm-bindgen|trunk build", c):
        return "web build"
    if re.search(r"nextest|cargo test", c):
        return "workspace tests" if "--workspace" in c else "crate tests"
    if re.search(r"cargo (build|check)", c):
        return "build" if "build" in c else "check"
    return None


def read_jsonl(path: Path) -> list:
    rows = []
    try:
        for line in path.read_text(errors="replace").splitlines():
            try:
                v = json.loads(line)
            except ValueError:
                continue
            if isinstance(v, dict):
                rows.append(v)
    except OSError:
        pass
    return rows


def load(repo: Path) -> tuple:
    """(runs, checks): the runs of every day (each with `day`) and the check
    records of test-output/checks/*.json."""
    runs, checks = [], []
    root = repo / "test-output" / "build-log"
    for d in sorted(root.glob("????-??-??")) if root.is_dir() else []:
        for r in read_jsonl(d / "runs.jsonl"):
            r["day"] = d.name
            runs.append(r)
    cdir = repo / "test-output" / "checks"
    for f in sorted(cdir.glob("*.json")) if cdir.is_dir() else []:
        try:
            v = json.loads(f.read_text())
        except (OSError, ValueError):
            continue
        if isinstance(v, dict) and v.get("parts") is not None and v.get("time"):
            v["day"] = str(v["time"])[:10]
            checks.append(v)
    return runs, checks


def wall(r: dict) -> float | None:
    """A run's wall time without the build-slot wait."""
    try:
        return max(0.0, float(r["seconds"]) - float(r.get("wait_s") or 0))
    except (KeyError, TypeError, ValueError):
        return None


def samples(runs: list, checks: list) -> list:
    """(kind, machine, day, seconds) of every comparable successful run and
    merge-check part."""
    out = []
    for r in runs:
        k, s = kind_of(r.get("command", "")), wall(r)
        if k and s is not None and r.get("exit") == 0 and r.get("machine"):
            out.append((k, r["machine"], r["day"], s))
    for c in checks:
        for p in c.get("parts") or []:
            if p.get("exit") == 0 and p.get("seconds") and p.get("machine"):
                out.append(("merge-check " + str(p.get("part")), p["machine"], c["day"], float(p["seconds"])))
    return out


def day_add(day: str, n: int) -> str:
    return (datetime.date.fromisoformat(day) + datetime.timedelta(days=n)).isoformat()


def windows(today: str, days: int) -> tuple:
    """(first day of the last window, first day of the window before it)."""
    return day_add(today, -days + 1), day_add(today, -2 * days + 1)


def med(xs: list) -> float | None:
    return round(statistics.median(xs), 2) if xs else None


def trend_rows(sm: list, today: str, days: int) -> list:
    """Per kind and machine: the daily medians of the last `days` days, the
    median of that window, of the window before and the change."""
    cur0, prev0 = windows(today, days)
    groups: dict = {}
    for k, m, d, s in sm:
        if d >= prev0 and d <= today:
            groups.setdefault((k, m), []).append((d, s))
    rows = []
    for (k, m), xs in sorted(groups.items()):
        cur = [s for d, s in xs if d >= cur0]
        prev = [s for d, s in xs if d < cur0]
        daily = []
        for i in range(days):
            d = day_add(cur0, i)
            daily.append(med([s for dd, s in xs if dd == d]))
        a, b = med(cur), med(prev)
        rows.append({"kind": k, "machine": m, "daily": daily, "median_s": a, "before_s": b,
                     "runs": len(cur), "change_pct": round(100 * (a - b) / b) if a is not None and b else None})
    return rows


def unit_samples(runs: list, checks: list) -> tuple:
    """(crate samples, test samples): (name, day, seconds) from the records."""
    cs, ts = [], []

    def take(day, prof):
        if not isinstance(prof, dict):
            return
        for u in (prof.get("timings") or {}).get("top") or []:
            cs.append(("%s %s" % (u.get("crate"), u.get("kind")) if u.get("kind") not in (None, "lib") else str(u.get("crate")),
                       day, float(u.get("s") or 0)))
        for t in (prof.get("tests") or {}).get("slow") or []:
            ts.append((str(t.get("test")), day, float(t.get("s") or 0)))

    for r in runs:
        if r.get("exit") == 0:
            take(r["day"], {"timings": r.get("timings"), "tests": r.get("tests")})
    for c in checks:
        for p in c.get("parts") or []:
            for st in p.get("steps") or []:
                take(c["day"], st.get("profile"))
    return cs, ts


def growers(sm: list, today: str, days: int, top: int) -> tuple:
    """(slowest now, grown most): per name the median of the last window and
    of the window before; growth = difference, needs MIN_SAMPLES in both."""
    cur0, prev0 = windows(today, days)
    cur: dict = {}
    prev: dict = {}
    for n, d, s in sm:
        if d >= cur0 and d <= today:
            cur.setdefault(n, []).append(s)
        elif prev0 <= d < cur0:
            prev.setdefault(n, []).append(s)
    slow = sorted(({"name": n, "median_s": med(v), "samples": len(v)} for n, v in cur.items()),
                  key=lambda r: -r["median_s"])[:top]
    grown = []
    for n, v in cur.items():
        p = prev.get(n, [])
        if len(v) >= MIN_SAMPLES and len(p) >= MIN_SAMPLES:
            a, b = statistics.median(v), statistics.median(p)
            if a - b >= MIN_DELTA_S:
                grown.append({"name": n, "before_s": round(b, 2), "median_s": round(a, 2), "delta_s": round(a - b, 2),
                              "change_pct": round(100 * (a - b) / b) if b else None})
    grown.sort(key=lambda r: -r["delta_s"])
    return slow, grown[:top]


def report(repo: Path, days: int = DAYS, top: int = TOP, today: str | None = None) -> dict:
    runs, checks = load(repo)
    return report_from(runs, checks, days, top, today)


def report_from(runs: list, checks: list, days: int = DAYS, top: int = TOP, today: str | None = None) -> dict:
    all_days = [r["day"] for r in runs] + [c["day"] for c in checks]
    today = today or (max(all_days) if all_days else datetime.date.today().isoformat())
    sm = samples(runs, checks)
    cs, ts = unit_samples(runs, checks)
    slow_c, grown_c = growers(cs, today, days, top)
    slow_t, grown_t = growers(ts, today, days, top)
    return {"today": today, "days": days, "runs": len(runs), "checks": len(checks),
            "kinds": trend_rows(sm, today, days), "slowest_crates": slow_c, "crate_growers": grown_c,
            "slowest_tests": slow_t, "test_growers": grown_t,
            "profiled_runs": sum(1 for r in runs if r.get("timings") or r.get("tests"))}


def fmt_s(s) -> str:
    if s is None:
        return "-"
    s = float(s)
    return "%dm%02ds" % (s // 60, s % 60) if s >= 60 else "%.1fs" % s


def text(rep: dict) -> str:
    out = ["Build times, last %d days up to %s (%d runs, %d with a profile; %d merge checks)" %
           (rep["days"], rep["today"], rep["runs"], rep["profiled_runs"], rep["checks"]), ""]
    out.append("%-26s %-12s %5s %9s %9s %7s   per day" % ("kind", "machine", "runs", "median", "before", "change"))
    for r in rep["kinds"]:
        out.append("%-26s %-12s %5d %9s %9s %7s   %s" % (
            r["kind"], r["machine"], r["runs"], fmt_s(r["median_s"]), fmt_s(r["before_s"]),
            "-" if r["change_pct"] is None else "%+d%%" % r["change_pct"],
            " ".join(fmt_s(x) if x is not None else "." for x in r["daily"])))
    for title, key, cols in (("Slowest crates (compile units)", "slowest_crates", False),
                             ("Crates that grew most", "crate_growers", True),
                             ("Slowest tests", "slowest_tests", False),
                             ("Tests that grew most", "test_growers", True)):
        out += ["", title + ":"]
        if not rep[key]:
            out.append("  (nothing recorded yet)")
        for r in rep[key]:
            if cols:
                out.append("  %-60s %8s -> %8s  %s" % (r["name"][:60], fmt_s(r["before_s"]), fmt_s(r["median_s"]),
                                                       "+%s" % fmt_s(r["delta_s"])))
            else:
                out.append("  %-60s %8s  (%d samples)" % (r["name"][:60], fmt_s(r["median_s"]), r["samples"]))
    return "\n".join(out) + "\n"


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("repo", nargs="?", default=str(Path(__file__).resolve().parent.parent))
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--days", type=int, default=DAYS)
    ap.add_argument("--top", type=int, default=TOP)
    a = ap.parse_args(argv)
    rep = report(Path(a.repo), a.days, a.top)
    sys.stdout.write(json.dumps(rep, indent=1) + "\n" if a.json else text(rep))
    return 0


if __name__ == "__main__":
    sys.exit(main())
