#!/usr/bin/env python3
"""L* (CIE lightness) of named places in the wet-road pictures of
scripts/wet-road-shots.sh (spec 14 Phase 9, S4 *Wet surfaces*, realism plan L10a).

  scripts/wet-road-lstar.py DIR [DIR ...]     a table per picture and place
  scripts/wet-road-lstar.py --diff A B        two pictures: the mean and the
                                              largest difference of a channel,
                                              the share of changed pixels

A place is a box (x, y, w, h) of the 2560x1440 picture; the pictures of one
scene share theirs. Needs ffmpeg."""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

# scene: {place: box}
PLACES: dict[str, dict[str, tuple[int, int, int, int]]] = {
    "vaduz": {
        "sky": (500, 60, 240, 200),
        "far": (560, 955, 380, 28),
        "mid": (620, 1090, 280, 50),
        "puddle": (740, 1210, 380, 50),
        "near": (1000, 1330, 160, 60),
        "verge": (40, 1000, 200, 140),
        "pavement": (330, 1200, 90, 180),
    },
    "town-night": {
        "sky": (1870, 110, 380, 200),
        "road": (2080, 1230, 180, 100),
        "glint": (1840, 1120, 130, 160),
        "beam": (900, 1250, 300, 100),
        "verge": (160, 1070, 300, 40),
    },
    "cobbles": {
        "sky": (1100, 60, 300, 200),
        "far": (1330, 1085, 500, 30),
        "puddle": (270, 1280, 400, 100),
        "near": (1330, 1330, 800, 80),
        "verge": (50, 1000, 240, 60),
    },
    "low-sun": {
        "sky": (1470, 160, 200, 100),
        "far": (1815, 925, 160, 30),
        "near": (800, 1300, 530, 100),
        "verge": (260, 1120, 400, 50),
    },
    "glitter": {
        "sky": (900, 60, 200, 100),
        "glint": (300, 1130, 200, 100),
        "shade": (1500, 1000, 300, 60),
    },
    "rain": {
        "sky": (1770, 40, 70, 60),
        "far": (1980, 510, 50, 35),
        "mid": (1620, 725, 130, 50),
        "near": (320, 1335, 220, 80),
        "ground": (210, 930, 320, 130),
    },
}


def pixels(path: Path, box: tuple[int, int, int, int] | None = None) -> bytes:
    vf = ["-vf", "crop={2}:{3}:{0}:{1}".format(*box)] if box else []
    return subprocess.run(
        ["ffmpeg", "-loglevel", "error", "-i", str(path), *vf, "-f", "rawvideo", "-pix_fmt", "rgb24", "-"],
        check=True, stdout=subprocess.PIPE).stdout


def linear(c: int) -> float:
    v = c / 255.0
    return v / 12.92 if v <= 0.04045 else ((v + 0.055) / 1.055) ** 2.4


LINEAR = [linear(c) for c in range(256)]


def lstar(rgb: bytes) -> float:
    """The lightness of the mean luminance."""
    n = len(rgb) // 3
    y = sum(w * sum(LINEAR[c] for c in rgb[i::3])
            for i, w in enumerate((0.2126, 0.7152, 0.0722))) / n
    return 116.0 * y ** (1 / 3) - 16.0 if y > 0.008856 else 903.3 * y


def diff(a: Path, b: Path) -> str:
    pa, pb = pixels(a), pixels(b)
    if len(pa) != len(pb):
        return "different sizes"
    if pa == pb:
        return "identical"
    d = [abs(x - y) for x, y in zip(pa, pb)]
    changed = sum(1 for i in range(0, len(d), 3) if d[i] or d[i + 1] or d[i + 2])
    return (f"mean {sum(d) / len(d):.4f}, largest {max(d)}, "
            f"{100.0 * changed / (len(d) // 3):.3f} % of the pixels changed")


def main() -> None:
    args = sys.argv[1:]
    if not args or args[0] in ("-h", "--help"):
        sys.exit(__doc__)
    if args[0] == "--diff":
        print(diff(Path(args[1]), Path(args[2])))
        return
    for d in map(Path, args):
        for pic in sorted(d.glob("*.png")):
            scene = max((s for s in PLACES if pic.stem.startswith(s)), key=len, default=None)
            if scene is None:
                continue
            row = "  ".join(f"{p} {lstar(pixels(pic, box)):5.1f}" for p, box in PLACES[scene].items())
            print(f"{d.name}/{pic.stem:<28} {row}")


if __name__ == "__main__":
    main()
