#!/usr/bin/env python3
"""Finds flashes in a test video (spec 11.4 *Flash check*).

A `--capture` run steps the game by a fixed time per frame, so what is
drawn moves smoothly from frame to frame. A flash is a short-lived local
change: a patch of the picture that turns brighter or darker for one or
two frames and comes back (A -> B -> A) while the frames before and after
agree – the plants that lit up for a frame each second in Andorra
(2026-12-21: the terrain shadow's casters missing from the sun's shadow
maps while they were rebuilt), a tile drawn without its ground for a
frame, a tree popping out and in. Steady motion, camera turns and things
that stream in once and stay are not flashes.

How: each frame is reduced to the mean grey of its cells (CELL x CELL
pixels, 16 by default; ffmpeg's area scaling). A cell blinks at frame t
for k = 1 or 2 frames when
  - the frame before (A) and the frame after (C) agree (|C - A| small),
  - every blink frame differs from both by at least THRESHOLD grey
    levels, all to the same side,
  - the context is steady: the frame before A matches A, the frame after
    C matches C,
  - and motion does not explain it: the 3 x 3 cells around it in the
    blink frame (or a column or a row of three) are not found both in A
    and in C on opposite sides – within RADIUS cells, and along the rows
    and columns within REACH cells – nor in A with its way on leaving the
    picture (or in C, come in from the edge): something that moved
    through the cell, e.g. a pole, a trunk or a gap between crowns
    sweeping by in a turn.
Blinking cells of one frame that touch form one flash; flashes of fewer
than MIN_CELLS cells are left out (a digit of the HUD). Each is reported
with its frame, length, cells, pixel box and strength (mean grey change).

    scripts/flash_detect.py VIDEO|FRAME_DIR [--json OUT] [--fail] ...
    scripts/flash_detect.py --cells VIDEO --save FILE.cells.gz [--from N --to M]

Exit 0 when clean (or without --fail), 1 with --fail when flashes were
found, 2 on errors. Pure Python and ffmpeg / ffprobe: no numpy.
"""

import argparse
import gzip
import json
import os
import shutil
import subprocess
import sys

CELL = 16
THRESHOLD = 20
AGREE = 7
STEADY = 10
RADIUS = 4
REACH = 24
MIN_CELLS = 4
MAX_LEN = 2


class Clip:
    """Frames as cell means: `frames[t][y * w + x]` (0 – 255)."""

    def __init__(self, w, h, frames, cell=CELL):
        self.w, self.h, self.frames, self.cell = w, h, frames, cell

    def __len__(self):
        return len(self.frames)


def _probe(path):
    out = subprocess.run(
        ["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries",
         "stream=width,height", "-of", "csv=p=0", path],
        capture_output=True, text=True, check=True).stdout.strip()
    w, h = out.split("\n")[0].split(",")[:2]
    return int(w), int(h)


def read_clip(path, cell=CELL):
    """A video file or a folder of `frame_*.png` (a capture run's) as cells."""
    src = path
    if os.path.isdir(path):
        src = os.path.join(path, "frame_%05d.png")
        first = sorted(f for f in os.listdir(path) if f.startswith("frame_") and f.endswith(".png"))
        if not first:
            raise ValueError("no frame_*.png in %s" % path)
        w, h = _probe(os.path.join(path, first[0]))
    else:
        w, h = _probe(path)
    cw, ch = max(1, w // cell), max(1, h // cell)
    raw = subprocess.run(
        ["ffmpeg", "-v", "error", "-i", src, "-vf",
         "scale=%d:%d:flags=area,format=gray" % (cw, ch), "-f", "rawvideo", "-"],
        capture_output=True, check=True).stdout
    n = len(raw) // (cw * ch)
    return Clip(cw, ch, [raw[i * cw * ch:(i + 1) * cw * ch] for i in range(n)], cell)


def save_cells(path, clip, start=0, end=None):
    """A clip's cells (frames start..end) as a small file for tests."""
    frames = clip.frames[start:end]
    head = json.dumps({"w": clip.w, "h": clip.h, "cell": clip.cell, "n": len(frames)}).encode()
    with gzip.open(path, "wb") as f:
        f.write(head + b"\n")
        for fr in frames:
            f.write(bytes(fr))


def load_cells(path):
    with gzip.open(path, "rb") as f:
        data = f.read()
    nl = data.index(b"\n")
    head = json.loads(data[:nl])
    w, h, n = head["w"], head["h"], head["n"]
    body = data[nl + 1:]
    size = w * h
    return Clip(w, h, [body[i * size:(i + 1) * size] for i in range(n)], head.get("cell", CELL))


# The patches compared: 3 x 3 cells, and a column and a row of three (a
# thin trunk or a pole moves over a background that does not move with
# it: only the cells along it match).
PATCHES = (
    tuple((px, py) for py in (-1, 0, 1) for px in (-1, 0, 1)),
    ((0, -1), (0, 0), (0, 1)),
    ((-1, 0), (0, 0), (1, 0)),
)


def offsets(radius, reach):
    """The shifts searched: every shift within `radius` cells, and along
    the rows and columns out to `reach` (near poles and trunks sweep
    sideways by many cells a frame in a turn)."""
    out = [(dx, dy) for dy in range(-radius, radius + 1) for dx in range(-radius, radius + 1)]
    for d in range(radius + 1, reach + 1):
        out += [(d, 0), (-d, 0), (0, d), (0, -d)]
    return out


def _best_match(blink, ref, w, h, x, y, shifts, patch=PATCHES[0]):
    """Where the cells `patch` around (x, y) of `blink` are best found in
    `ref` among `shifts`: (mean grey difference, dx, dy)."""
    best = (1e9, 0, 0)
    need = min(4, len(patch))
    for dx, dy in shifts:
        total, count = 0, 0
        for px, py in patch:
            yy, ry = y + py, y + py + dy
            xx, rx = x + px, x + px + dx
            if not (0 <= yy < h and 0 <= ry < h and 0 <= xx < w and 0 <= rx < w):
                continue
            total += abs(blink[yy * w + xx] - ref[ry * w + rx])
            count += 1
        if count >= need:
            d = total / count
            if d < best[0] or (d == best[0] and abs(dx) + abs(dy) < abs(best[1]) + abs(best[2])):
                best = (d, dx, dy)
    return best


def _moved_through(blink, before, after, w, h, x, y, shifts, limit):
    """Whether motion explains the blink at (x, y): its patch came from
    one side in the frame before and goes on to the other in the frame
    after (a trunk, a gap between crowns sweeping by in a turn), or it
    came from one side and its way on leaves the picture (or it came in
    from the edge)."""
    out = lambda px, py: not (0 <= px < w and 0 <= py < h)  # noqa: E731
    for patch in PATCHES:
        da, ax, ay = _best_match(blink, before, w, h, x, y, shifts, patch)
        dc, cx, cy = _best_match(blink, after, w, h, x, y, shifts, patch)
        if da < limit and (ax, ay) != (0, 0) and out(x - ax, y - ay):
            return True
        if dc < limit and (cx, cy) != (0, 0) and out(x - cx, y - cy):
            return True
        if da >= limit or dc >= limit:
            continue
        if abs(ax + cx) <= 1 + abs(ax) // 2 and abs(ay + cy) <= 1 + abs(ay) // 2:
            return True
    return False


def find_flashes(clip, threshold=THRESHOLD, agree=AGREE, steady=STEADY, radius=RADIUS, reach=REACH,
                 min_cells=MIN_CELLS, max_len=MAX_LEN):
    """The flashes of `clip`: dicts with frame, length, cells, box, strength."""
    w, h, F = clip.w, clip.h, clip.frames
    n = len(F)
    found = []
    for k in range(1, max_len + 1):
        for t in range(1, n - k):
            A, C = F[t - 1], F[t + k]
            B = F[t:t + k]
            P = F[t - 2] if t >= 2 else None
            Q = F[t + k + 1] if t + k + 1 < n else None
            hits = {}
            for i in range(w * h):
                a, c = A[i], C[i]
                if abs(c - a) > agree:
                    continue
                b0 = B[0][i]
                d = b0 - a
                if abs(d) < threshold or abs(b0 - c) < threshold:
                    continue
                ok = True
                for b in B[1:]:
                    bi = b[i]
                    if (bi - a) * d <= 0 or abs(bi - a) < threshold or abs(bi - c) < threshold:
                        ok = False
                        break
                if not ok:
                    continue
                if P is not None and abs(a - P[i]) > steady:
                    continue
                if Q is not None and abs(Q[i] - c) > steady:
                    continue
                hits[i] = d
            if not hits:
                continue
            # Motion explains it when the blink's patch is found nearby
            # in the frame before or after.
            limit = threshold / 2
            shifts = offsets(radius, reach)
            for i in list(hits):
                x, y = i % w, i // w
                if _moved_through(B[0], A, C, w, h, x, y, shifts, limit):
                    del hits[i]
            # Touching cells form one flash.
            seen = set()
            for i in hits:
                if i in seen:
                    continue
                group, stack = [], [i]
                seen.add(i)
                while stack:
                    j = stack.pop()
                    group.append(j)
                    jx, jy = j % w, j // w
                    for dy in (-1, 0, 1):
                        for dx in (-1, 0, 1):
                            nx, ny = jx + dx, jy + dy
                            m = ny * w + nx
                            if 0 <= nx < w and 0 <= ny < h and m in hits and m not in seen:
                                seen.add(m)
                                stack.append(m)
                if len(group) < min_cells:
                    continue
                xs = [j % w for j in group]
                ys = [j // w for j in group]
                strength = sum(abs(hits[j]) for j in group) / len(group)
                brighter = sum(hits[j] for j in group) > 0
                found.append({
                    "frame": t,
                    "length": k,
                    "cells": len(group),
                    "cell_box": [min(xs), min(ys), max(xs), max(ys)],
                    "pixel_box": [min(xs) * clip.cell, min(ys) * clip.cell,
                                  (max(xs) + 1) * clip.cell, (max(ys) + 1) * clip.cell],
                    "strength": round(strength, 1),
                    "brighter": brighter,
                })
    found.sort(key=lambda f: (f["frame"], -f["cells"]))
    return found


def summary(flashes, fps=25.0):
    if not flashes:
        return "flash check: clean"
    frames = sorted({f["frame"] for f in flashes})
    lines = ["flash check: %d flash(es) in %d frame(s)" % (len(flashes), len(frames))]
    for f in flashes[:20]:
        x0, y0, x1, y1 = f["pixel_box"]
        lines.append("  frame %d (%.2f s), %d frame(s): %d cells, px %d,%d-%d,%d, %s by %.0f"
                     % (f["frame"], f["frame"] / fps, f["length"], f["cells"], x0, y0, x1, y1,
                        "brighter" if f["brighter"] else "darker", f["strength"]))
    if len(flashes) > 20:
        lines.append("  … %d more" % (len(flashes) - 20))
    return "\n".join(lines)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("input", help="a video, a folder of frame_*.png, or a .cells.gz file")
    ap.add_argument("--json", help="write the flashes there")
    ap.add_argument("--fail", action="store_true", help="exit 1 when flashes were found")
    ap.add_argument("--cell", type=int, default=CELL)
    ap.add_argument("--threshold", type=float, default=THRESHOLD)
    ap.add_argument("--min-cells", type=int, default=MIN_CELLS)
    ap.add_argument("--fps", type=float, default=25.0)
    ap.add_argument("--save", help="write the clip's cells (frames --from..--to) for a test")
    ap.add_argument("--from", dest="start", type=int, default=0)
    ap.add_argument("--to", dest="end", type=int)
    a = ap.parse_args(argv)
    try:
        if a.input.endswith(".cells.gz"):
            clip = load_cells(a.input)
        else:
            if not shutil.which("ffmpeg"):
                print("flash check: no ffmpeg", file=sys.stderr)
                return 2
            clip = read_clip(a.input, a.cell)
    except (OSError, ValueError, subprocess.CalledProcessError) as e:
        print("flash check: cannot read %s: %s" % (a.input, e), file=sys.stderr)
        return 2
    if a.save:
        save_cells(a.save, clip, a.start, a.end)
        print("cells of frames %d..%s written to %s" % (a.start, a.end, a.save))
        return 0
    flashes = find_flashes(clip, threshold=a.threshold, min_cells=a.min_cells)
    print(summary(flashes, a.fps))
    if a.json:
        with open(a.json, "w") as f:
            json.dump({"input": os.path.basename(a.input), "frames": len(clip),
                       "cells": [clip.w, clip.h], "cell_px": clip.cell,
                       "flashes": flashes}, f, indent=1)
    return 1 if (a.fail and flashes) else 0


if __name__ == "__main__":
    sys.exit(main())
