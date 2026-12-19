#!/usr/bin/env python3
"""Build profiling helpers (spec §11.2).

    build_profile.py summary DIR            markdown summary of a
                                            scripts/build-profile.sh run
    build_profile.py compare BEFORE AFTER   before/after table of two runs
    build_profile.py cargo-log LOG          JSON summary of the cargo output
                                            in a remote.sh run log (for the
                                            build log's runs.jsonl)

    build_profile.py profile TARGET [SINCE [LABEL]]
                                            JSON summary of the cargo --timings
                                            reports and nextest JUnit copies in
                                            TARGET written since SINCE (epoch
                                            s): the run's profile (spec 11.2
                                            *Every run records its profile*);
                                            deletes ones older than 7 days
    build_profile.py profile-log LOG        the same from a run log's
                                            `@@ocw-profile {json}` line (for
                                            runs.jsonl: "timings", "tests")

The cargo --timings reports embed their units as `const UNIT_DATA = [...]`;
`units()` reads them for the slowest crates of a build.
Tests: python3 scripts/test_build_profile.py
"""
from __future__ import annotations

import json
import os
import re
import sys
import time
import xml.etree.ElementTree as ET
from pathlib import Path

# `Finished `dev` profile [...] target(s) in 1m 23s` / `in 4.56s`.
FINISHED = re.compile(r"^\s*Finished .* in (?:(\d+)m )?(\d+(?:\.\d+)?)s\s*$")
COMPILING = re.compile(r"^\s*(Compiling|Checking) \S+ v")
# remote.sh prints this when a run had to wait for a build slot.
WAITED = re.compile(r"^remote\.sh: got build slot \d+ after (\d+) s\s*$")


def parse_duration(m: re.Match) -> float:
    return int(m.group(1) or 0) * 60 + float(m.group(2))


def cargo_log(text: str) -> dict:
    """Cargo's own numbers in a run's output: the summed `Finished` times,
    the number of `Finished` lines (cargo invocations), the crates compiled
    or checked, and the build-slot wait. Missing lines (cargo -q, filtered
    output) give None / 0."""
    cargo_s, builds, compiled, wait = 0.0, 0, 0, None
    for line in text.splitlines():
        if (m := FINISHED.match(line)) is not None:
            cargo_s += parse_duration(m)
            builds += 1
        elif COMPILING.match(line):
            compiled += 1
        elif (m := WAITED.match(line)) is not None:
            wait = (wait or 0) + int(m.group(1))
    return {
        "cargo_s": round(cargo_s, 1) if builds else None,
        "cargo_builds": builds,
        "compiled": compiled,
        "wait_s": wait,
    }


def units(html: str) -> list[dict]:
    """The UNIT_DATA array of a cargo --timings report ([] if absent)."""
    m = re.search(r"const UNIT_DATA = (\[.*?\]);\s*$", html, re.S | re.M)
    if not m:
        return []
    try:
        return json.loads(m.group(1))
    except ValueError:
        return []


def slowest(us: list[dict], n: int = 10) -> list[tuple[str, float]]:
    """The n units with the longest duration, as (name target, seconds); the
    same crate in several units (lib, build script run) is summed."""
    total: dict[str, float] = {}
    for u in us:
        key = u.get("name", "?") + (u.get("target") or "")
        total[key] = total.get(key, 0.0) + float(u.get("duration") or 0)
    return sorted(total.items(), key=lambda kv: -kv[1])[:n]


# ---------------------------------------------------------------------------
# The profile of a run (spec 11.2 *Every run records its profile*)
# ---------------------------------------------------------------------------

TOP = 20  # slowest units and tests kept per run
KEEP_DAYS = 7  # reports and JUnit copies on the build machine
TIMING_GLOB = "cargo-timings/cargo-timing-*.html"
JUNIT_GLOB = "ocw-profile/junit-*.xml"
PROFILE_LINE = re.compile(r"^@@ocw-profile (\{.*\})\s*$")


def report_profile(html: str) -> str | None:
    m = re.search(r"<td>Profile:</td><td>([^<]*)</td>", html)
    return m.group(1) if m else None


def timings(htmls: list[str], top: int = TOP) -> dict | None:
    """The compile profile of cargo --timings reports: units (compiled, dirty
    ones only, i.e. with a duration), the sum of their times, the span (the
    reports' total times: the wall time the compiler ran; the critical path
    is not in the report), the `top` slowest units as crate / version /
    kind (lib, build script, test ...) / profile / seconds and, where the
    report has sections, the frontend (rmeta) and codegen seconds. The same
    crate in several units (lib and test) is listed per unit."""
    rows, span, nrep = [], 0.0, 0
    for html in htmls:
        us = units(html)
        if not us:
            continue
        nrep += 1
        prof = report_profile(html)
        end = 0.0
        for u in us:
            try:
                d = float(u.get("duration") or 0)
                end = max(end, float(u.get("start") or 0) + d)
            except (TypeError, ValueError):
                continue
            row = {"crate": u.get("name", "?"), "v": u.get("version"), "kind": (u.get("target") or "").strip() or "lib",
                   "profile": prof, "s": round(d, 2)}
            for name, sec in u.get("sections") or []:
                try:
                    row[{"frontend": "frontend_s", "codegen": "codegen_s"}[name]] = round(float(sec["end"]) - float(sec["start"]), 2)
                except (KeyError, TypeError, ValueError):
                    pass
            rows.append(row)
        span += end
    if not nrep:
        return None
    rows.sort(key=lambda r: -r["s"])
    return {"reports": nrep, "units": len(rows), "sum_s": round(sum(r["s"] for r in rows), 1),
            "span_s": round(span, 1), "top": rows[:top]}


def tests(junits: list[str], top: int = TOP) -> dict | None:
    """The per-test times of nextest JUnit files: tests run, their summed
    seconds and the `top` slowest as `binary test` / seconds."""
    rows = []
    for xml in junits:
        try:
            root = ET.fromstring(xml)
        except ET.ParseError:
            continue
        for tc in root.iter("testcase"):
            try:
                t = float(tc.get("time") or 0)
            except ValueError:
                continue
            if any(c.tag in ("skipped",) for c in tc):
                continue
            rows.append({"test": f"{tc.get('classname', '?')} {tc.get('name', '?')}", "s": round(t, 3)})
    if not rows:
        return None
    rows.sort(key=lambda r: -r["s"])
    return {"count": len(rows), "total_s": round(sum(r["s"] for r in rows), 1), "slow": rows[:top]}


def profile(target: Path, since: float = 0.0, prune: bool = True) -> dict:
    """{"timings": …, "tests": …} (None where there is nothing) from the
    reports under `target` written at or after `since`; with `prune`, files
    older than KEEP_DAYS are deleted. Never raises."""
    out: dict = {"timings": None, "tests": None}
    try:
        old = time.time() - KEEP_DAYS * 86400
        htmls, junits = [], []
        for pattern, bucket in ((TIMING_GLOB, htmls), (JUNIT_GLOB, junits)):
            for f in sorted(target.glob(pattern)):
                try:
                    mt = f.stat().st_mtime
                    if prune and mt < old:
                        f.unlink()
                    elif mt >= since:
                        bucket.append(f.read_text(errors="replace"))
                except OSError:
                    pass
        out["timings"] = timings(htmls)
        out["tests"] = tests(junits)
    except Exception as e:  # noqa: BLE001 – profiling never fails a run
        sys.stderr.write(f"build_profile: profile failed: {e}\n")
    return out


def profile_log(text: str) -> dict:
    """The run's profile from the last `@@ocw-profile {json}` line of its log."""
    got = {"timings": None, "tests": None}
    for line in text.splitlines():
        if (m := PROFILE_LINE.match(line)) is not None:
            try:
                v = json.loads(m.group(1))
                got = {"timings": v.get("timings"), "tests": v.get("tests")}
            except ValueError:
                pass
    return got


def load_results(d: Path) -> list[dict]:
    p = d / "results.jsonl"
    if not p.exists():
        return []
    rows = []
    for line in p.read_text().splitlines():
        try:
            rows.append(json.loads(line))
        except ValueError:
            pass
    return rows


def fmt_s(s: float | None) -> str:
    if s is None:
        return "–"
    return f"{int(s // 60)}m {s % 60:04.1f}s" if s >= 60 else f"{s:.1f}s"


def summary(d: Path) -> str:
    rows = load_results(d)
    label = rows[0]["label"] if rows else d.name
    md = [f"# Build profile: {label}", "",
          "| Command | Step | Time | Crates | Exit | Load | Target |", "|---|---|---|---|---|---|---|"]
    for r in rows:
        mb = r.get("target_mb")
        md.append(f"| {r['command']} | {r['step']} | {fmt_s(r['seconds'])} | {r['compiled']} "
                  f"| {r['exit']} | {r.get('load', '')} | {f'{mb / 1024:.1f} GB' if mb else '–'} |")
    for html in sorted(d.glob("*-clean.html")):
        top = slowest(units(html.read_text(errors="replace")))
        if top:
            md += ["", f"Slowest units of `{html.stem}`:", ""]
            md += [f"- {name}: {fmt_s(s)}" for name, s in top]
    return "\n".join(md) + "\n"


def compare(a: Path, b: Path) -> str:
    """Before/after table: one row per (command, step) present in both."""
    ra = {(r["command"], r["step"]): r for r in load_results(a)}
    rb = {(r["command"], r["step"]): r for r in load_results(b)}
    md = [f"| Command | Step | {a.name} | {b.name} | Change |", "|---|---|---|---|---|"]
    for key, x in ra.items():
        y = rb.get(key)
        if y is None:
            continue
        before, after = float(x["seconds"]), float(y["seconds"])
        change = f"{(after - before) / before:+.0%}" if before > 0 else "–"
        md.append(f"| {key[0]} | {key[1]} | {fmt_s(before)} | {fmt_s(after)} | {change} |")
    return "\n".join(md) + "\n"


def main(argv: list[str]) -> int:
    if len(argv) >= 2 and argv[0] == "summary":
        sys.stdout.write(summary(Path(argv[1])))
    elif len(argv) >= 3 and argv[0] == "compare":
        sys.stdout.write(compare(Path(argv[1]), Path(argv[2])))
    elif len(argv) >= 2 and argv[0] == "cargo-log":
        text = Path(argv[1]).read_text(errors="replace") if Path(argv[1]).exists() else ""
        print(json.dumps(cargo_log(text)))
    elif len(argv) >= 2 and argv[0] == "profile":
        since = float(argv[2]) if len(argv) > 2 and argv[2].replace(".", "", 1).isdigit() else 0.0
        # With a LABEL (a merge-check step): `@@profile LABEL {json}`.
        label = argv[3] if len(argv) > 3 else None
        print(("@@profile %s " % label if label else "@@ocw-profile ") + json.dumps(profile(Path(argv[1]), since), separators=(",", ":")))
    elif len(argv) >= 2 and argv[0] == "profile-log":
        text = Path(argv[1]).read_text(errors="replace") if Path(argv[1]).exists() else ""
        print(json.dumps(profile_log(text), separators=(",", ":")))
    else:
        sys.stderr.write(__doc__)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
