#!/usr/bin/env python3
"""Summaries of the tick, broadcast and client-view benches (realism plan T4b).

  bench_summary.py collect LOG... --out DIR [--label TEXT]
      reads the `BENCH {json}` lines of the test output into
      DIR/summary.json and DIR/summary.md
  bench_summary.py compare BEFORE/summary.json AFTER/summary.json
      a before / after table (median and p95, the ratio before / after)
"""

import argparse
import json
import pathlib
import sys

EXTRAS = (
    "per_connection_us",
    "bytes_per_connection",
    "mean_us",
    "over_no_riders_us",
    "allocs_per_frame",
    "alloc_bytes_per_frame",
)


def parse(text):
    rows = []
    for line in text.splitlines():
        at = line.find("BENCH {")
        if at >= 0:
            rows.append(json.loads(line[at + len("BENCH ") :]))
    return rows


def key(row):
    return (row["bench"], row["case"], row["riders"])


def table(rows, label):
    out = [
        f"# Benches {label}".rstrip(),
        "",
        "| bench | case | riders | connections | median µs | p95 µs | µs/rider | samples | more |",
        "|---|---|---|---|---|---|---|---|---|",
    ]
    for r in rows:
        more = ", ".join(f"{k} {r[k]:g}" for k in EXTRAS if k in r)
        out.append(
            f"| {r['bench']} | {r['case']} | {r['riders']} | {r['connections']} "
            f"| {r['median_us']:.1f} | {r['p95_us']:.1f} | {r['per_rider_us']:.2f} "
            f"| {r['samples']} | {more} |"
        )
    return "\n".join(out) + "\n"


def compare(before, after):
    old = {key(r): r for r in before}
    out = [
        "| bench | case | riders | median before | median after | × "
        "| p95 before | p95 after | × | allocations before → after |",
        "|---|---|---|---|---|---|---|---|---|---|",
    ]
    for r in after:
        b = old.get(key(r))
        if b is None:
            continue

        def ratio(field):
            return f"{b[field] / r[field]:.2f}" if r[field] > 0 else "–"

        allocs = "allocs_per_frame"
        counted = f"{b[allocs]:g} → {r[allocs]:g}" if allocs in b and allocs in r else "–"
        out.append(
            f"| {r['bench']} | {r['case']} | {r['riders']} "
            f"| {b['median_us']:.1f} | {r['median_us']:.1f} | {ratio('median_us')} "
            f"| {b['p95_us']:.1f} | {r['p95_us']:.1f} | {ratio('p95_us')} | {counted} |"
        )
    return "\n".join(out) + "\n"


def main(argv):
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = p.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("collect")
    c.add_argument("logs", nargs="+")
    c.add_argument("--out", required=True)
    c.add_argument("--label", default="")
    m = sub.add_parser("compare")
    m.add_argument("before")
    m.add_argument("after")
    a = p.parse_args(argv)
    if a.cmd == "compare":
        rows = [
            json.loads(pathlib.Path(f).read_text(encoding="utf-8"))["rows"]
            for f in (a.before, a.after)
        ]
        print(compare(*rows), end="")
        return 0
    rows = [
        r
        for f in a.logs
        for r in parse(pathlib.Path(f).read_text(encoding="utf-8", errors="replace"))
    ]
    if not rows:
        print("no BENCH lines in the output", file=sys.stderr)
        return 1
    out = pathlib.Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    summary = json.dumps({"label": a.label, "rows": rows}, indent=1)
    (out / "summary.json").write_text(summary + "\n", encoding="utf-8")
    (out / "summary.md").write_text(table(rows, a.label), encoding="utf-8")
    print(table(rows, a.label), end="")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
