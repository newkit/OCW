#!/usr/bin/env python3
"""The sky's and the ground's colour in the captures of
scripts/sky-atmosphere-shots.sh (`shot.hdr`: linear, before the tonemapping).

  sky_numbers.py FOLDER STATE...

For each view and state the median red, green, blue and the luminance of the
sky at three heights of the picture (top, middle, low: clouds are left out by
the median as long as they cover less than half) and the mean of the ground
(the lowest quarter), with the stops against the first state. A state without
a capture (the simple sky draws 8 bits) is left out.
"""
import os
import sys

import numpy as np

from hdr_shot import read

BANDS = {"top": (0.05, 0.15), "middle": (0.25, 0.35), "low": (0.50, 0.55)}
GROUND = (0.78, 0.95)
LUMA = np.array([0.2126, 0.7152, 0.0722])


def rows(rgb, band):
    h = rgb.shape[0]
    return rgb[int(h * band[0]) : int(h * band[1])].reshape(-1, 3)


def measure(path):
    _, rgba = read(path)
    rgb = np.asarray(rgba, dtype=np.float64)[..., :3]
    out = {name: np.median(rows(rgb, b), axis=0) for name, b in BANDS.items()}
    out["ground"] = rows(rgb, GROUND).mean(axis=0)
    return out


def stops(a, b):
    a, b = float(a @ LUMA), float(b @ LUMA)
    return float("nan") if a <= 0 or b <= 0 else np.log2(a / b)


def main(folder, states):
    first = states[0]
    end = f"-{first}.ocwhdr"
    for view in sorted(f[: -len(end)] for f in os.listdir(folder) if f.endswith(end)):
        base = None
        for state in states:
            path = os.path.join(folder, f"{view}-{state}.ocwhdr")
            if not os.path.exists(path):
                continue
            m = measure(path)
            base = base or m
            cells = [
                f"{k} {v[0]:.4f} {v[1]:.4f} {v[2]:.4f} ({stops(v, base[k]):+.2f})"
                for k, v in m.items()
            ]
            print(f"{view:22} {state:7} " + " | ".join(cells))


if __name__ == "__main__":
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    main(sys.argv[1], sys.argv[2:])
