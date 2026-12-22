#!/usr/bin/env python3
"""Read an HDR capture (`shot.hdr`, `OCW_HDR=1 drive.sh shot`; spec 11.4
*HDR capture*) and emulate the app's tonemapping on it.

  hdr_shot.py info FILE.ocwhdr
      The header, and the range of the values.
  hdr_shot.py emulate FILE.ocwhdr OUT.png
      The picture the app makes of it.
  hdr_shot.py compare FILE.ocwhdr [PICTURE.png] [--max N] [--share S] [--diff OUT.png]
      The emulated picture against the screenshot of the same frame (default:
      the one the header names): mean and largest difference in 1/255, the
      share of values that differ. Exit 1 above --max (default 1) or --share.
      --diff writes the differences × 64.

The emulator is an exact port of Bevy 0.20.1's tonemapping pass for the
settings the ride camera has today (`tonemapping_frag.wesl`,
`tonemapping.wesl`): TonyMcMapface (or None / Linear), a neutral grade but
for `exposure` and `post_saturation`, debanding dither. Anything else is
refused: the full grade and the other tonemappers are stage C2a's.

File: b"OCWHDR1\\n", the header's length (u32 little endian), the header
(JSON, space-padded so the pixels start at a multiple of 64), then width ×
height × RGBA float16 little endian, rows top-down, no padding.

Needs numpy, Pillow for pictures, and `zstd` for Bevy's table.
"""
import argparse
import glob
import json
import os
import struct
import subprocess
import sys

import numpy as np

MAGIC = b"OCWHDR1\n"
LUMA = np.array([0.2126, 0.7152, 0.0722], np.float32)
LUTS = "~/.cargo/registry/src/*/bevy_core_pipeline-0.20.1/src/tonemapping/luts"
NEUTRAL = {"saturation": 1.0, "contrast": 1.0, "gamma": 1.0, "gain": 1.0, "lift": 0.0}


def read(path):
    """(header, RGBA float16 array [height, width, 4]) of a capture."""
    with open(path, "rb") as f:
        b = f.read()
    if b[:8] != MAGIC or len(b) < 12:
        raise ValueError(f"{path}: not an OCW HDR capture")
    n = struct.unpack_from("<I", b, 8)[0]
    if len(b) < 12 + n:
        raise ValueError(f"{path}: cut off")
    header = json.loads(b[12:12 + n])
    w, h = header["width"], header["height"]
    if len(b) - 12 - n != w * h * 8:
        raise ValueError(f"{path}: cut off")
    return header, np.frombuffer(b, "<f2", offset=12 + n).reshape(h, w, 4)


def read_lut(path):
    """A Bevy tonemapping table (KTX2, RGB9E5): float32 [blue, green, red, 3]."""
    with open(path, "rb") as f:
        b = f.read()
    vk, _, w, h, d, _, _, _, packing = struct.unpack_from("<9I", b, 12)
    off, length, _ = struct.unpack_from("<3Q", b, 80)
    raw = b[off:off + length]
    if packing == 2:
        raw = subprocess.run(["zstd", "-dc"], input=raw, capture_output=True, check=True).stdout
    if vk != 123:
        raise ValueError(f"{path}: format {vk}, not RGB9E5")
    v = np.frombuffer(raw, "<u4", count=w * h * d)
    scale = np.exp2((v >> 27).astype(np.float32) - 24)
    rgb = np.stack([(v >> s) & 0x1FF for s in (0, 9, 18)], -1).astype(np.float32)
    return (rgb * scale[:, None]).reshape(d, h, w, 3)


def find_lut(name, folder=None):
    found = sorted(glob.glob(os.path.expanduser(os.path.join(folder or LUTS, name))))
    if not found:
        raise FileNotFoundError(f"{name}: not in {folder or LUTS} (--luts DIR)")
    return found[-1]


def sample(lut, uv):
    """Trilinear, clamped to the edge; uv [..., (r, g, b)] in 0 … 1."""
    n = lut.shape[0]
    p = np.clip(uv * n - 0.5, 0, n - 1)
    lo = np.floor(p).astype(np.int32)
    hi = np.minimum(lo + 1, n - 1)
    t = p - lo
    out = np.zeros(uv.shape, np.float32)
    for corner in range(8):
        weight = np.ones(uv.shape[:-1], np.float32)
        at = []
        for axis in range(3):
            up = corner >> axis & 1
            at.append((hi if up else lo)[..., axis])
            weight = weight * (t[..., axis] if up else 1 - t[..., axis])
        out += weight[..., None] * lut[at[2], at[1], at[0]]
    return out


def tony_mc_mapface(rgb, lut):
    n = np.float32(lut.shape[0])
    with np.errstate(invalid="ignore"):
        uv = np.clip(rgb / (rgb + 1) * ((n - 1) / n) + 0.5 / n, 0, 1)
    # `saturate` of an infinite value's NaN is 0.
    return sample(lut, np.nan_to_num(uv, nan=0.0))


def powsafe(v, e):
    return np.sign(v) * np.abs(v) ** np.float32(e)


def dither(height, width, reciprocal=False):
    """`screen_space_dither` for every pixel (its centre), ± 0.5 / 255.

    The shader takes fract(v / 103, / 71, / 97). Where v is an exact multiple
    the result hangs on how the GPU divides: exactly (lavapipe) it is 0, as
    v × (1 / 97) (AMD) it can be just under 1 – a whole step of the dither,
    one grey level, in about one of a hundred pixels."""
    x = np.arange(width, dtype=np.float32) + 0.5
    y = np.arange(height, dtype=np.float32) + 0.5
    v = (171 * x[None, :] + 231 * y[:, None])[..., None]
    by = np.array([103, 71, 97], np.float32)
    v = v * (1 / by) if reciprocal else v / by
    return (v - np.floor(v) - 0.5) / np.float32(255)


def srgb8(linear):
    """What an sRGB render target stores."""
    v = np.clip(linear, 0, 1)
    s = np.where(v <= 0.0031308, v * 12.92, 1.055 * np.maximum(v, 1e-9) ** (1 / 2.4) - 0.055)
    return np.floor(s * 255 + 0.5).astype(np.uint8)


def check_supported(header):
    grade = header["color_grading"]
    touched = [f"{s}.{k}" for s in ("shadows", "midtones", "highlights")
               for k, neutral in NEUTRAL.items() if grade[s][k] != neutral]
    touched += [f"global.{k}" for k in ("temperature", "tint", "hue") if grade["global"][k] != 0]
    if touched and header["tonemapping"] != "None":
        raise NotImplementedError(f"colour grading is stage C2a's: {', '.join(touched)}")
    if header["tonemapping"] not in ("None", "Linear", "TonyMcMapface"):
        raise NotImplementedError(f"tonemapper {header['tonemapping']} is stage C2a's")


def emulate(header, rgba, lut=None, reciprocal=False):
    """The 8-bit sRGB picture [height, width, 3] the app makes of a capture
    (`reciprocal`: the GPU's division, see `dither`)."""
    check_supported(header)
    rgb = rgba[..., :3].astype(np.float32)
    kind = header["tonemapping"]
    if kind != "None":
        grade = header["color_grading"]["global"]
        # The shader's `max(rgb, 0)` turns NaN into 0 (`fmax`, not `maximum`).
        rgb = np.fmax(rgb, 0) * np.float32(2.0 ** grade["exposure"])
        if kind == "TonyMcMapface":
            rgb = tony_mc_mapface(rgb, lut)
        luma = (rgb @ LUMA)[..., None]
        rgb = luma + (rgb - luma) * np.float32(grade["post_saturation"])
        if header["deband_dither"]:
            rgb = powsafe(rgb, 1 / 2.2) + dither(*rgb.shape[:2], reciprocal)
            rgb = powsafe(rgb, 2.2)
        # The pass writes into another 16-bit float texture.
        rgb = rgb.astype(np.float16).astype(np.float32)
    return srgb8(rgb)


def difference(a, b):
    """Statistics of two 8-bit pictures of the same size."""
    if a.shape != b.shape:
        raise ValueError(f"sizes differ: {a.shape} and {b.shape}")
    d = np.abs(a.astype(np.int16) - b)
    return {
        "max": int(d.max()),
        "mean": float(d.mean()),
        "share_differing": float((d > 0).mean()),
        "values_above_1": int((d > 1).sum()),
        "pixels_above_1": int((d > 1).any(-1).sum()),
    }


def main(argv=None):
    p = argparse.ArgumentParser(description="HDR captures (spec 11.4): read, emulate, compare")
    p.add_argument("--luts", metavar="DIR", help=f"Bevy's tables (default {LUTS})")
    sub = p.add_subparsers(dest="what", required=True)
    for name in ("info", "emulate", "compare"):
        sub.add_parser(name).add_argument("file")
    sub.choices["emulate"].add_argument("out")
    c = sub.choices["compare"]
    c.add_argument("picture", nargs="?")
    c.add_argument("--max", type=int, default=1, help="largest difference allowed (1/255)")
    c.add_argument("--share", type=float, default=1.0, help="largest share of differing values")
    c.add_argument("--diff", metavar="OUT.png")
    c.add_argument("--ignore", metavar="X,Y,W,H", action="append", default=[],
                   help="leave out this rectangle (the build id in the lower right corner "
                        "stays on with `hud off`); a negative X or Y counts from the right "
                        "or the bottom")
    a = p.parse_args(argv)

    header, rgba = read(a.file)
    if a.what == "info":
        print(json.dumps(header, indent=2))
        rgb = rgba[..., :3].astype(np.float32)
        fine = rgb[np.isfinite(rgb)]
        print(f"values: min {fine.min():.5g}, median {np.median(fine):.5g}, "
              f"max {fine.max():.5g}, not finite {rgb.size - fine.size}")
        return 0

    from PIL import Image
    lut = None
    if header["tonemapping"] == "TonyMcMapface":
        lut = read_lut(find_lut("tony_mc_mapface.ktx2", a.luts))
    if a.what == "emulate":
        Image.fromarray(emulate(header, rgba, lut)).save(a.out)
        return 0
    if header["picture"]["hud"]:
        print("note: the HUD is in the screenshot, not in the capture (`hud off`)", file=sys.stderr)
    picture = a.picture or os.path.join(os.path.dirname(a.file), header["picture"]["file"])
    shown = np.asarray(Image.open(picture).convert("RGB"))
    keep = np.ones(shown.shape[:2], bool)
    for rect in a.ignore:
        x, y, w, h = (int(v) for v in rect.split(","))
        x, y = x + shown.shape[1] * (x < 0), y + shown.shape[0] * (y < 0)
        keep[y:y + h, x:x + w] = False
    # The header does not say how the GPU divides: take the way that fits.
    tries = []
    for reciprocal in (False, True) if header["deband_dither"] else (False,):
        made = emulate(header, rgba, lut, reciprocal)
        if made.shape != shown.shape:
            raise ValueError(f"sizes differ: {made.shape} and {shown.shape}")
        d = difference(made[keep], shown[keep])
        tries.append((d["mean"], reciprocal, d, made))
    _, reciprocal, d, made = min(tries, key=lambda t: t[:2])
    lost = int((~np.isfinite(rgba[..., :3])).any(-1).sum())
    print(json.dumps({**d, "dither_division": "reciprocal" if reciprocal else "exact",
                      "not_finite_pixels": lost}))
    if a.diff:
        apart = np.abs(made.astype(np.int16) - shown) * 64
        Image.fromarray(np.minimum(apart, 255).astype(np.uint8)).save(a.diff)
    return 0 if d["max"] <= a.max and d["share_differing"] <= a.share else 1


if __name__ == "__main__":
    sys.exit(main())
