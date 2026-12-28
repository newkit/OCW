#!/usr/bin/env python3
"""Tables and charts of `world-builder gradient-check` (realism plan P11,
spec 4.3 *Gradient fidelity*).

  scripts/gradient_check_report.py DIR              the tables (Markdown) to
                                                    stdout and DIR/report.md
  scripts/gradient_check_report.py DIR --charts OUT [--climb PART …]
                                                    one PNG per climb whose
                                                    name contains a PART
                                                    (needs matplotlib)

DIR holds climbs.json and ramps.tsv. A difference is raw minus built, in
percentage points of grade: positive = the built road is flatter.
"""

import argparse
import collections
import csv
import json
import math
import re
import sys
from pathlib import Path

ROADS = ["Trunk", "Primary", "Secondary", "Tertiary", "Unclassified", "Residential", "Service", "Cycleway"]
CLASSES = ROADS + ["Track", "Path"]
STEPS = ["raw", "median", "gaussian", "ends", "cap", "ease", "junctions", "built"]
STEP_NAMES = ["median", "Gaussian", "ends to junctions", "grade cap", "easing (20 m)", "junction limits", "height solve"]
SHORT_BY = 0.03  # a short ramp: this much steeper than the 300 m around it
# (label, lower bound, upper bound) of a difference in points.
BINS = [
    ("steeper by > 1", -math.inf, -1.0),
    ("within 1", -1.0, 1.0),
    ("1–2", 1.0, 2.0),
    ("2–4", 2.0, 4.0),
    ("> 4", 4.0, math.inf),
]


def bin_of(points):
    """The index of the bin a difference (points) falls into."""
    for i, (_, lo, hi) in enumerate(BINS):
        if points <= hi:
            return i
    return len(BINS) - 1


def read_ramps(path):
    with open(path, encoding="utf-8", newline="") as f:
        for r in csv.DictReader(f, delimiter="\t", quoting=csv.QUOTE_NONE):
            for k in r:
                if k not in ("class", "trust", "way", "name"):
                    r[k] = float(r[k])
            yield r


def lost(r, field="built"):
    return (r["raw"] - r[field]) * 100


def pct(x):
    return f"{x * 100:.1f}"


def table(head, rows):
    out = ["| " + " | ".join(head) + " |", "|" + "---|" * len(head)]
    out += ["| " + " | ".join(str(c) for c in r) + " |" for r in rows]
    return "\n".join(out) + "\n"


def climb_rows(climbs, field="built"):
    """Per climb: length, gain, average grade, and per window the trusted raw
    maximum, the built grade at that place and over the whole climb."""
    rows = []
    for c in climbs:
        km = c["length_m"] / 1000
        row = [c["name"], f"{km:.1f}", f"{c['gain_raw']:.0f} / {c['gain'][field]:.0f}",
               f"{pct(c['gain_raw'] / c['length_m'])} / {pct(c['gain'][field] / c['length_m'])}"]
        for w in c["windows"]:
            if w["raw"] is None:
                row.append("–")
                continue
            g = w["raw"]["grade"]
            row.append(f"{pct(g)} / {pct(w['there'][field])} (**{(g - w['there'][field]) * 100:+.1f}**)")
        row.append(pct(c["windows"][1]["raw_any"]))
        row.append(f"{c['trust']['good'] * 100:.0f} %")
        rows.append(row)
    return rows


def options_rows(climbs):
    rows = []
    for c in climbs:
        w = c["windows"][1]
        if w["raw"] is None:
            continue
        g = w["raw"]["grade"]
        rows.append([c["name"], w["raw"]["road"], f"{w['raw']['at_m'] / 1000:.1f}", pct(g)] + [f"{pct(w['there'][f])} ({(g - w['there'][f]) * 100:+.1f})"
                                           for f in ("built", "a", "b30", "b20")])
    return rows


def step_rows(ramps, groups):
    """Mean loss of each step in points over groups of ramps."""
    rows = []
    for name, rs in groups:
        n = len(rs)
        if not n:
            continue
        row = [name, n]
        for a, b in zip(STEPS, STEPS[1:]):
            row.append(f"{sum(r[a] - r[b] for r in rs) / n * 100:+.2f}")
        row.append(f"{sum(lost(r) for r in rs) / n:+.2f}")
        rows.append(row)
    return rows


def worst(ramps, n, classes, apart_m=300.0):
    """The n largest differences, one per place."""
    out = []
    for r in sorted((r for r in ramps if r["class"] in classes), key=lambda r: -lost(r)):
        near = any(math.hypot((r["lat"] - q["lat"]) * 111_320,
                              (r["lon"] - q["lon"]) * 111_320 * math.cos(math.radians(r["lat"]))) < apart_m
                   for q in out)
        if not near:
            out.append(r)
        if len(out) == n:
            break
    return out


def report(d):
    j = json.loads((d / "climbs.json").read_text(encoding="utf-8"))
    ramps = list(read_ramps(d / "ramps.tsv"))
    closed = [r for r in ramps if r["closed"] and r["window"] == 100]
    ramps = [r for r in ramps if not r["closed"]]
    good = {w: [r for r in ramps if r["window"] == w and r["trust"] == "good"] for w in (50, 100, 200)}
    short = {w: [r for r in good[w] if r["raw"] - r["around"] >= SHORT_BY] for w in good}
    out = [f"# Gradient check of {j['roads']} (caps: {j['caps']}; DEM cells: "
           + ", ".join(f"{g['cell_m']:g} m × {g['tiles']} tiles" for g in j["dem"]) + ")\n"]
    out.append("## Climbs (raw / built at the raw window's place, difference in points)\n")
    head = ["climb", "km", "gain m", "average %", "max 50 m", "max 100 m", "max 200 m", "raw max 100 m, untrusted too", "trusted"]
    out.append(table(head, climb_rows(j["named"])))
    out.append("## Climbs, maximum 100 m grade under the options\n")
    out.append(table(["climb", "steepest 100 m on", "at km", "raw", "built", "(a) today's rules", "(b) σ 30", "(b) σ 20"], options_rows(j["named"])))
    found = [c for c in j["found"] if c["windows"][1]["raw"] is not None]
    out.append(f"## All {len(j['found'])} climbs of ≥ 100 m gain and ≥ 5 % (trunk to residential); "
               f"{len(found)} with a trusted 100 m window\n")
    rows = []
    for f in ("built", "a", "b30", "b20"):
        sure = sum((c["windows"][1]["raw"]["grade"] - c["windows"][1]["there"][f] - c["windows"][1]["raw"]["error"]) > 0.02
                   for c in found)
        ds = [(c["windows"][1]["raw"]["grade"] - c["windows"][1]["there"][f]) * 100 for c in found]
        n = max(len(ds), 1)
        rows.append([f, f"{sum(ds) / n:+.2f}"] + [sum(bin_of(x) == i for x in ds) for i in range(len(BINS))]
                    + [f"{max(ds, default=0):.1f}", sure])
    out.append(table(["heights", "mean difference", *(b[0] for b in BINS), "largest", "over 2 beyond the DEM's error"], rows))
    out.append("The 20 climbs with the largest difference:\n")
    top = sorted(found, key=lambda c: c["windows"][1]["there"]["built"] - c["windows"][1]["raw"]["grade"])[:20]
    for c in top:
        r = c["windows"][1]["raw"]
        c["name"] = f"{c['name']} ({c['class']}, {r['lat']:.5f},{r['lon']:.5f})"
    out.append(table(head, climb_rows(top)))
    out.append("## Ramps over all roads (raw ≥ 8 % over 100 m)\n")
    by = collections.Counter((r["trust"]) for r in ramps if r["window"] == 100)
    out.append("Raw 100 m windows of 8 % or more, none overlapping: " + ", ".join(f"{k} {v}" for k, v in by.items())
               + f"; left out: {len(closed)} on roads closed for bikes (motorways and the like).\n")
    out.append("A *short* ramp is at least 3 points steeper than the 300 m around it.\n")
    for w in (100, 50, 200):
        rows = []
        for kind, some in (("all", good[w]), ("short", short[w])):
            for name, cs in [(c, [c]) for c in CLASSES] + [("Trunk – Residential", ROADS[:6]), ("all", CLASSES)]:
                rs = [r for r in some if r["class"] in cs]
                if not rs:
                    continue
                n = collections.Counter(bin_of(lost(r)) for r in rs)
                rows.append([kind, name, len(rs)] + [f"{n[i]} ({n[i] / len(rs) * 100:.0f} %)" for i in range(len(BINS))])
        out.append(f"### {w} m windows, trusted, by class\n")
        out.append(table(["kind", "class", "ramps", *(b[0] for b in BINS)], rows))
    out.append("### Trunk to residential, 100 m, by the ramp's own grade: share flattened by more than 2 points\n")
    rows = []
    main = [r for r in good[100] if r["class"] in ROADS[:6]]
    for lo, hi in [(8, 10), (10, 12), (12, 15), (15, 20), (20, 100)]:
        rs = [r for r in main if lo <= r["raw"] * 100 < hi]
        if rs:
            rows.append([f"{lo}–{hi} %" if hi < 100 else f"≥ {lo} %", len(rs)]
                        + [f"{sum(lost(r, f) > 2 for r in rs) / len(rs) * 100:.0f} % (mean {sum(lost(r, f) for r in rs) / len(rs):+.1f})"
                           for f in ("built", "a", "b30", "b20")])
    out.append(table(["raw grade", "ramps", "built", "(a) today's rules", "(b) σ 30", "(b) σ 20"], rows))
    out.append("### The options over all trunk to residential ramps (trusted, 100 m)\n")
    rows = []
    main_short = [r for r in short[100] if r["class"] in ROADS[:6]]
    doubt = [r for r in ramps if r["window"] == 100 and r["trust"] == "doubtful" and r["class"] in ROADS[:6]]
    for kind, rs in (("all", main), ("short", main_short), ("doubtful, not counted", doubt)):
        for f in ("built", "a", "b30", "b20"):
            n = collections.Counter(bin_of(lost(r, f)) for r in rs)
            k = max(len(rs), 1)
            rows.append([kind, f] + [f"{n[i]} ({n[i] / k * 100:.1f} %)" for i in range(len(BINS))]
                        + [f"{sum(lost(r, f) for r in rs) / k:+.2f}"])
    out.append(table(["kind", "heights", *(b[0] for b in BINS), "mean"], rows))
    out.append("## What each step takes (points, mean over the trusted 100 m ramps)\n")
    groups = [("all, trunk – residential", main), ("short, trunk – residential", main_short),
              ("flattened by > 2 points", [r for r in main if lost(r) > 2]),
              ("… without a junction in the window", [r for r in main if lost(r) > 2 and not r["junction"]]),
              ("… with a junction in it", [r for r in main if lost(r) > 2 and r["junction"]]),
              ("raw ≥ 15 %", [r for r in main if r["raw"] >= 0.15]),
              ("trunk, primary, secondary", [r for r in main if r["class"] in ROADS[:3]]),
              ("tertiary, unclassified", [r for r in main if r["class"] in ROADS[3:5]]),
              ("residential", [r for r in main if r["class"] == "Residential"]),
              ("tracks and paths", [r for r in good[100] if r["class"] in CLASSES[8:]])]
    out.append(table(["ramps", "n", *STEP_NAMES, "total"], step_rows(ramps, groups)))
    out.append("## The 20 worst places on roads (trusted, 100 m)\n")
    head = ["raw %", "built %", "difference", "± centreline", "class", "road", "place", "largest step"]

    def worst_rows(rs):
        for r in rs:
            steps = [(r[a] - r[b], n) for a, b, n in zip(STEPS, STEPS[1:], STEP_NAMES)]
            s = max(steps)
            yield [pct(r["raw"]), pct(r["built"]), f"{lost(r):.1f}", f"{r['error'] * 100:.1f}", r["class"].lower(),
                   r["name"] or f"way {r['way']}", f"{r['lat']:.5f},{r['lon']:.5f}", f"{s[1]} {s[0] * 100:.1f}"]
    out.append(table(head, worst_rows(worst(good[100], 20, ROADS[:6]))))
    out.append("The 10 worst on service roads, cycleways, tracks and paths:\n")
    out.append(table(head, worst_rows(worst(good[100], 10, CLASSES[6:]))))
    out.append("## Smoothness (trunk to residential, change of grade per metre)\n")
    out.append(table(["heights", "p99 %/m", "p99.9 %/m", "over the class limit"],
                     [[k, f"{v['p99'] * 100:.3f}", f"{v['p999'] * 100:.3f}", f"{v['over_limit'] * 100:.3f} %"]
                      for k, v in j["changes"].items()]))
    m = j["solve_moves_m"]
    out.append(f"The solve moved the roads from the profile stage's heights by {m['p50']:.2f} m (median), "
               f"{m['p95']:.2f} m (95 %), {m['p99']:.2f} m (99 %), {m['max']:.1f} m at most.\n")
    km = j["km"]
    out.append("Kilometres: " + ", ".join(f"{c.lower()} {km[c]['km']:.0f}" for c in CLASSES if c in km)
               + f"; on the coarse fallback model {sum(v['coarse_km'] for v in km.values()):.0f} km.\n")
    return "\n".join(out)


def charts(d, out, parts):
    import matplotlib

    matplotlib.use("Agg")
    import matplotlib.pyplot as plt

    raw_c, built_c = "#257de0", "#f47230"  # the reference palette's slots 1 and 2
    ink, soft, grid = "#191919", "#666666", "#e6e6e6"
    plt.rcParams.update({"font.size": 15, "font.family": "sans-serif", "axes.edgecolor": grid, "text.color": ink,
                         "axes.labelcolor": soft, "xtick.color": soft, "ytick.color": soft})
    j = json.loads((d / "climbs.json").read_text(encoding="utf-8"))
    for c in j["named"]:
        if parts and not any(p.lower() in c["name"].lower() for p in parts):
            continue
        line, w = c["line"], c["windows"][1]
        n = 20  # 100 m

        def grade(h):
            return [(h[i + n] - h[i]) for i in range(len(h) - n)]

        raw, built = line["raw"], line["built"]
        trust = line["trust"]
        mid = [(i + n / 2) * 0.005 for i in range(len(raw) - n)]
        only = lambda g, ks: [x if k in ks else math.nan for x, k in zip(g, trust)]
        fig, (top, low) = plt.subplots(2, 1, figsize=(9, 11), sharex=True, height_ratios=[1, 1.35], facecolor="white")
        km = [i * 0.005 for i in range(len(raw))]
        top.plot(km, raw, color=raw_c, lw=2)
        top.plot(km, built, color=built_c, lw=2)
        top.set_ylabel("height, m")
        low.plot(mid, only(grade(raw), (0, 1)), color=raw_c, lw=1.2, alpha=0.45, label="raw, doubtful")
        low.plot(mid, only(grade(raw), (0,)), color=raw_c, lw=2.4, label="elevation data (raw)")
        low.plot(mid, only(grade(built), (0, 1)), color=built_c, lw=2, label="built road")
        low.set_ylabel("grade over 100 m, %")
        low.set_xlabel("km from the foot")
        low.axhline(0, color=soft, lw=1)
        if w["raw"]:
            r = w["raw"]
            x = r["at_m"] / 1000 + 0.05
            g, b = r["grade"] * 100, w["there"]["built"] * 100
            low.plot([x], [g], "o", ms=9, color=raw_c, mec="white", mew=2)
            # The label stands above every curve, with a line down to its place.
            lo, hi = low.get_ylim()
            low.set_ylim(lo, hi + (hi - lo) * 0.2)
            low.plot([x, x], [g, hi + (hi - lo) * 0.03], color=soft, lw=1)
            low.text(x, hi + (hi - lo) * 0.04, f"steepest trusted 100 m\n{g:.1f} % → {b:.1f} % built",
                     ha="left" if x < km[-1] * 0.6 else "right", va="bottom")
        for a in (top, low):
            a.grid(axis="y", color=grid, lw=1)
            a.set_axisbelow(True)
            for s in ("top", "right", "left"):
                a.spines[s].set_visible(False)
            a.tick_params(length=0)
            a.margins(x=0.01)
        fig.legend(*low.get_legend_handles_labels(), loc="upper left", bbox_to_anchor=(0.09, 0.925), ncol=3, frameon=False,
                   fontsize=13, handlelength=1.4, columnspacing=1.4)
        fig.text(0.1, 0.965, c["name"], fontsize=min(21, 820 / len(c["name"])), fontweight="bold", va="center")
        fig.text(0.1, 0.937, f"{c['length_m'] / 1000:.1f} km, {c['gain_raw']:.0f} m gain, "
                             f"{c['gain_raw'] / c['length_m'] * 100:.1f} % on average", color=soft, va="center")
        fig.subplots_adjust(left=0.1, right=0.97, top=0.88, bottom=0.07, hspace=0.08)
        slug = re.sub(r"[^a-z0-9]+", "-", c["name"].lower().replace("ß", "ss").translate(str.maketrans("äöüáéíóúñ", "aouaeioun"))).strip("-")
        out.mkdir(parents=True, exist_ok=True)
        fig.savefig(out / f"{slug}.png", dpi=120)
        plt.close(fig)
        print(out / f"{slug}.png")


def main():
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument("dir", type=Path)
    a.add_argument("--charts", type=Path, metavar="OUT")
    a.add_argument("--climb", action="append", default=[], metavar="PART")
    a = a.parse_args()
    if a.charts:
        charts(a.dir, a.charts, a.climb)
        return
    text = report(a.dir)
    (a.dir / "report.md").write_text(text, encoding="utf-8")
    sys.stdout.write(text)


if __name__ == "__main__":
    main()
