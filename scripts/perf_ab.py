#!/usr/bin/env python3
"""The GPU cost of one thing, measured inside one run (spec 4.6.2, realism
plan G1): `scripts/ground-plants-ab.toml` switches the real ground plants, the
simple bits and no ground detail in turn; this compares neighbouring
stretches of the run's frames, so that the GPU's clock and other work on the
machine move both sides alike.

    scripts/perf_ab.py [--set NAME] --at   the --at arguments for scripts/test-perf.py
    scripts/perf_ab.py [--set NAME] RUN-FOLDER ...  the medians and
                                       differences of runs (folders with
                                       frames.json)

`--set riders-light` compares riders and vehicles with and without the light
grid's light instead (realism plan GI4, `scripts/riders-light-ab.toml`);
`--set vehicles` the vehicles' materials, their flat colours and no vehicles
at all (realism plan TX30, the same scenes); `--set bikes` the bikes' levels
of detail (realism plan, bikes BK1; `scripts/bikes-ab.toml`): every bike its
close level, the game's rule (the nearest few) and no close level; `--set
bikes-cap` the rule with at most 5, 4 and 3 close bikes and none (152 s).
"""

import json
import os
import statistics
import sys

# The states in turn, each STRETCH_S long from START_S on.
STATES = [
    ("real", ["ground_detail auto", "ground_plants auto"]),
    ("simple", ["ground_plants off"]),
    ("none", ["ground_detail off"]),
]
START_S, STRETCH_S, ROUNDS = 24.0, 4.0, 8
# Other things to compare: their states and START_S, ROUNDS (the grid is
# shown some 20 s after the start).
SETS = {
    "ground-plants": (STATES, START_S, ROUNDS),
    "riders-light": ([("grid", ["light.grid on"]), ("hemisphere", ["light.grid world"])], 44.0, 12),
    "vehicles": ([("full", ["traffic.look full"]), ("plain", ["traffic.look plain"]),
                  ("none", ["traffic.look none"])], 44.0, 8),
    "bikes": ([("all-close", ["riders.bike_level close"]), ("auto", ["riders.bike_level auto"]),
               ("group", ["riders.bike_level group"])], 24.0, 8),
    "bikes-cap": ([(f"cap {n}", [f"riders.bike_level auto --cap {n}"]) for n in (5, 4, 3)]
                  + [("group", ["riders.bike_level group"])], 24.0, 8),
}
# Left out after each switch: the chunks are built again.
SETTLE_S = 1.5


def stretches():
    """(start, state) of every stretch."""
    n = len(STATES)
    return [(START_S + STRETCH_S * i, STATES[i % n][0]) for i in range(n * ROUNDS)]


def at_args():
    cmds = dict(STATES)
    out = []
    for t, state in stretches():
        out += [arg for c in cmds[state] for arg in ("--at", f"{t:g}={c}")]
    return out


def compare(frames, column="total"):
    """The median of `column` (ms) per state, and the median over the rounds
    of (state - next state) with its spread (half the middle half)."""
    names = frames["frame_columns"]
    time = {f[names.index("index")]: f[names.index("t_s")] for f in frames["frames"]}
    k = frames["gpu"]["columns"].index(column)
    rows = [(time[g[0]], g[k]) for g in frames["gpu"]["frames"] if g[0] in time and g[k] is not None]
    med = []
    for t, state in stretches():
        own = [v for s, v in rows if t + SETTLE_S <= s < t + STRETCH_S]
        med.append((state, statistics.median(own) if own else None))
    per_state = {
        s: statistics.median([v for n, v in med if n == s and v is not None])
        for s, _ in STATES
        if any(n == s and v is not None for n, v in med)
    }
    diffs = {}
    for (a, _), (b, _) in zip(STATES, STATES[1:]):
        d = [x - y for (s, x), (u, y) in zip(med, med[1:]) if s == a and u == b and None not in (x, y)]
        if len(d) >= 2:
            q = statistics.quantiles(d, n=4)
            diffs[f"{a} - {b}"] = (statistics.median(d), (q[2] - q[0]) / 2, len(d))
    return per_state, diffs


def at_one_clock(frames):
    """The run with every frame's total at the GPU's full clock: the sky pass
    draws the same in every state, so the frame with the fastest sky (its
    5th percentile) says how much slower the others' clock was. `None`
    without that pass."""
    columns = frames["gpu"]["columns"]
    if "sky" not in columns:
        return None
    sky, total = columns.index("sky"), columns.index("total")
    rows = [list(g) for g in frames["gpu"]["frames"] if g[sky] and g[total] is not None]
    if len(rows) < 20:
        return None
    full = statistics.quantiles([g[sky] for g in rows], n=20)[0]
    for g in rows:
        g[total] *= full / g[sky]
    return {**frames, "gpu": {**frames["gpu"], "frames": rows}}


def main(argv):
    global STATES, START_S, ROUNDS
    if argv[:1] == ["--set"] and argv[1:2] and argv[1] in SETS:
        STATES, START_S, ROUNDS = SETS[argv[1]]
        argv = argv[2:]
    if argv == ["--at"]:
        # (One argument a line: the commands have spaces.)
        print("\n".join(at_args()))
        return 0
    if not argv or argv[0].startswith("-"):
        print(__doc__)
        return 2
    for run in argv:
        with open(os.path.join(run, "frames.json"), encoding="utf-8") as f:
            frames = json.load(f)
        print(os.path.basename(os.path.normpath(run)))
        steady = at_one_clock(frames)
        for name, of, column in (("total", frames, "total"), ("opaque", frames, "opaque"),
                                 ("total at one clock", steady, "total")):
            if of is None:
                continue
            per_state, diffs = compare(of, column)
            print(f"  {name}: " + ", ".join(f"{s} {v:.2f} ms" for s, v in per_state.items()))
            for pair, (d, spread, n) in diffs.items():
                print(f"    {pair}: {d:+.2f} ms (± {spread:.2f}, {n} rounds)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
