#!/usr/bin/env python3
"""Measures the aircraft's lights in pictures and videos of
scripts/air-lights-scenes.toml (spec 14 Phase 18, 18C *The aircraft's
lights*): the aircraft is in the middle.

    scripts/air-lights-measure.py FILE ... [--box 60] [--fps 25]

Each picture: the sky's level, the brightest pixel (0 - 255, its largest
channel), the brightest colourless one (its smallest channel: a strobe) and
how many pixels stand out of the sky. Each video: the same for its darkest
and its brightest frame, and how often a minute the red (beacon) and the
white (strobes) light up. Needs Pillow and, for videos, ffmpeg.
"""

import argparse
import subprocess
import sys

from PIL import Image


def light(im):
    """The numbers of one crop."""
    data = list(im.getdata())
    v = sorted(max(p) for p in data)
    sky, peak = v[len(v) // 2], v[-1]
    over = sky + max(12, (peak - sky) / 4)
    return {
        "sky": sky,
        "peak": peak,
        "white": max(min(p) for p in data),
        "pixels": sum(1 for x in v if x >= over),
        "red_sum": sum(max(0, p[0] - p[1]) for p in data),
        "white_sum": sum(max(0, min(p) - sky) for p in data),
    }


def crop(im, box):
    w, h = im.size
    return im.crop((w // 2 - box, h // 2 - box, w // 2 + box, h // 2 + box))


def frames(path, box):
    side = 2 * box
    cut = f"crop={side}:{side}:(iw-{side})/2:(ih-{side})/2"
    raw = subprocess.run(
        ["ffmpeg", "-v", "error", "-i", path, "-vf", cut,
         "-f", "rawvideo", "-pix_fmt", "rgb24", "-"],
        check=True, capture_output=True).stdout
    n = side * side * 3
    return [Image.frombytes("RGB", (side, side), raw[i:i + n])
            for i in range(0, len(raw) - n + 1, n)]


def rate(values, fps, share=0.15, least=200):
    """How often a minute the values rise well above their median; 0 when
    they hardly change (a steady light)."""
    lo, hi = sorted(values)[len(values) // 2], max(values)
    if hi - lo < least:
        return 0.0
    on = [x > lo + share * (hi - lo) for x in values]
    return sum(b and not a for a, b in zip(on, on[1:])) * 60.0 * fps / len(values)


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("files", nargs="+")
    p.add_argument("--box", type=int, default=60)
    p.add_argument("--fps", type=float, default=25.0)
    a = p.parse_args()
    for f in a.files:
        name = f.rsplit("/", 1)[-1]
        if not f.endswith(".mp4"):
            print(f"{name}: {light(crop(Image.open(f).convert('RGB'), a.box))}")
            continue
        ls = [light(i) for i in frames(f, a.box)]
        if not ls:
            sys.exit(f"{f}: no frames")
        ls_by = sorted(ls, key=lambda x: (x["white_sum"] + x["red_sum"], x["peak"]))
        red = rate([x["red_sum"] for x in ls], a.fps)
        # The beacon's middle is pale too: only the brighter half is a strobe.
        white = rate([x["white"] for x in ls], a.fps, 0.4, 30)
        print(f"{name}: {len(ls)} frames, red {red:.0f}, white {white:.0f} a minute")
        print("   darkest  ", ls_by[0])
        print("   brightest", ls_by[-1])


if __name__ == "__main__":
    main()
