#!/usr/bin/env python3
"""The summary of a two-pass world build (spec 4.7.3 Q7 (C)) as Markdown,
from the logs scripts/two-pass-build.sh fetched into RUN/machines/<machine>/:

    scripts/two-pass/summary.py RUN CONF > RUN/pieces.md

Per piece: machine, box, tiles (own / margin), peak RSS and wall time of
the package step and of the largest post step, every step's exit code;
the roads pass, the grid and the seam tool's numbers along every border.
"""
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import plan  # noqa: E402

MEASURE = re.compile(r"^measure: (\S+): peak RSS ([\d.]+) GB, wall (\d+) s, exit (-?\d+)")


def read(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError:
        return ""


def measures(path):
    out = {}
    for line in read(path).splitlines():
        m = MEASURE.match(line)
        if m:
            out[m.group(1)] = (float(m.group(2)), int(m.group(3)), int(m.group(4)))
    return out


def fmt_m(m):
    return f"{m[0]:.2f} GB, {m[1]} s" if m else "–"


def piece_dir(run, p):
    """The piece's folder from the machine that built it (done there)."""
    best = None
    for mach in sorted(os.listdir(os.path.join(run, "machines"))):
        d = os.path.join(run, "machines", mach, "pieces", p)
        if not os.path.isdir(d):
            continue
        built = read(os.path.join(d, "done")).strip()
        if built and best is None:
            best = (mach, d)
        if built and re.search(rf"on {re.escape(built)}$", read(os.path.join(d, "box")).strip()):
            return mach, d
    return best or (None, None)


def seam_row(text):
    def mx(label):
        m = re.search(rf"^{re.escape(label)}: (\d+) samples.*?max ([\d.]+)", text, re.M)
        return (m.group(1), m.group(2)) if m else None

    if not text.strip():
        return None
    t = mx("terrain step at the border")
    lu = re.search(r"land use at the border: (\d+) cells agree, (\d+) differ.*water in one only: (\d+)", text)
    w = mx("water level step at the border")
    sh = re.search(r"shared tiles: (\d+), identical terrain in (\d+)", text)
    rd = re.search(r"linked pairs (\d+) \(unlinked: A (\d+), B (\d+)\)", text)
    g = mx("link gap (same road, both ends)")
    rs = mx("road height step at the links")
    return [
        f"{t[1]} m ({t[0]})" if t else "–",
        f"{lu.group(2)} / {lu.group(3)}" if lu else "–",
        f"{w[1]} m" if w else "–",
        f"{sh.group(2)} / {sh.group(1)}" if sh else "–",
        f"{rd.group(1)} ({rd.group(2)} / {rd.group(3)})" if rd else "–",
        f"{g[1]} m" if g else "–",
        f"{rs[1]} m" if rs else "–",
    ]


def main():
    run, conf = sys.argv[1], sys.argv[2]
    c = plan.conf_vars(conf)
    pieces, borders = plan.plan(c)
    name = os.path.basename(run.rstrip("/"))
    out = [f"# Two-pass build `{name}` (spec 4.7.3 Q7 (C))", ""]
    out.append(f"Config `{conf}`: box {c['BOX']}, {len(pieces)} pieces, {len(borders)} borders. A test build (not published).")
    out.append("")
    # Pass 1.
    roads = None
    for mach in sorted(os.listdir(os.path.join(run, "machines"))):
        d = os.path.join(run, "machines", mach, "roads")
        if os.path.exists(os.path.join(d, "measure.log")):
            roads = (mach, d)
    out += ["## Pass 1: the roads", ""]
    if roads:
        m = measures(os.path.join(roads[1], "measure.log")).get("roads")
        log = read(os.path.join(roads[1], "roads.log"))
        edges = re.findall(r".*road edges.*", log)
        out.append(f"On {roads[0]}: {fmt_m(m)}, exit {m[2] if m else '?'}." + (f" {edges[-1].strip()}" if edges else ""))
    else:
        out.append("Not run yet.")
    out += ["", "## Pass 2: the pieces", ""]
    steps = (c.get("POST_STEPS", "")).split()
    out.append("| piece | machine | box S,W,N,E | tiles (own / margin) | package | largest post step | "
               + " | ".join(steps) + " |")
    out.append("|" + "---|" * (6 + len(steps)))
    tot_tiles, peak, wall = 0, 0.0, 0
    for (r, k), b in sorted(pieces.items()):
        p = f"r{r}c{k}"
        mach, d = piece_dir(run, p)
        box = ",".join(f"{x:.4f}" for x in b)
        if not d:
            out.append(f"| {p} | – | {box} | not built | | | " + " | ".join("" for _ in steps) + " |")
            continue
        ms = measures(os.path.join(d, "measure.log"))
        state = {}
        for line in read(os.path.join(d, "state")).splitlines():
            parts = line.split()
            if len(parts) == 2:
                state[parts[0]] = parts[1]
        log = read(os.path.join(d, "package.log"))
        t = re.search(r"piece: (\d+) tiles, (\d+) of them its own.*?(\d+) in the", log)
        tiles = f"{t.group(2)} / {t.group(3)}" if t else "?"
        if t:
            tot_tiles += int(t.group(2))
        pk = ms.get("package")
        post = max((v + (s,) for s, v in ms.items() if s != "package"), default=None)
        for v in ms.values():
            peak = max(peak, v[0])
            wall += v[1]
        post_s = f"{post[3]}: {fmt_m(post)}" if post else "–"
        built = read(os.path.join(d, "done")).strip() or "(not done)"
        out.append(f"| {p} | {mach} ({built}) | {box} | {tiles} | {fmt_m(pk)} | {post_s} | "
                   + " | ".join(state.get(s, "–") for s in steps) + " |")
    out.append("")
    out.append(f"Own tiles in all: {tot_tiles}; the largest peak of any piece step {peak:.2f} GB; "
               f"the pieces' steps took {wall} s of machine time in all. Exit codes: 0 passed; "
               "tunnels exit 2 = a bored stretch still stands out of the terrain; the checks fail with 1.")
    # Pass 3.
    out += ["", "## Pass 3: the grid", ""]
    grid = None
    for mach in sorted(os.listdir(os.path.join(run, "machines"))):
        d = os.path.join(run, "machines", mach, "grid-run")
        if os.path.exists(os.path.join(d, "measure.log")):
            grid = (mach, d)
    if grid:
        m = measures(os.path.join(grid[1], "measure.log")).get("grid")
        files = read(os.path.join(grid[1], "files")).strip()
        size = read(os.path.join(grid[1], "size")).strip()
        nobody = re.findall(r".*owned by no piece.*", read(os.path.join(grid[1], "grid.log")))
        out.append(f"On {grid[0]}: {fmt_m(m)}, exit {m[2] if m else '?'}; {files} files, {size}."
                   + (" " + "; ".join(x.strip() for x in nobody) if nobody else ""))
    else:
        out.append("Not run yet.")
    # Seams.
    out += ["", "## Seams (examples/seam.rs along every border)", ""]
    out.append("| border | line | terrain step max (samples) | land use differ / water in one only | "
               "water level step max | identical terrain / shared tiles | linked roads (unlinked A / B) | "
               "link gap max | road height step max |")
    out.append("|---|---|---|---|---|---|---|---|---|")
    seam_dir = None
    for mach in sorted(os.listdir(os.path.join(run, "machines"))):
        d = os.path.join(run, "machines", mach, "seams")
        if os.path.isdir(d):
            seam_dir = d
    if not borders:
        out.append("| (one piece: no borders) | | | | | | | | |")
    for a, b, spec in borders:
        row = seam_row(read(os.path.join(seam_dir, f"{a}-{b}.txt"))) if seam_dir else None
        out.append(f"| {a} – {b} | `{spec}` | " + (" | ".join(row) if row else "not measured | | | | | |") + " |")
    out.append("")
    print("\n".join(out))


if __name__ == "__main__":
    main()
