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
  hdr_shot.py compare-all [--table TONEMAPPER=FILE.ktx2] FILE.ocwhdr...
      The same for several captures, a line each.
  hdr_shot.py check FILE.ocwhdr...
      Pixels that are not a number or infinite: how many of each and where
      (the picture's x,y from the top left). Exit 1 if there are any: one
      such pixel spoils every mean, blur or fit over the picture.

The emulator is an exact port of Bevy 0.20.1's tonemapping pass
(`tonemapping_frag.wesl`, `tonemapping.wesl`): the whole `ColorGrading` (hue,
white balance, the three sections, exposure, post-saturation), the
tonemappers TonyMcMapface, AgX, KhronosPbrNeutral, BlenderFilmic (its table
slot may hold a table of ours, `--table`, spec 11.4.5 *Fitting the grade*),
None and Linear, and the debanding dither. The other tonemappers are refused.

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
SECTIONS = ("shadows", "midtones", "highlights")
# The tonemappers the emulator knows, with the table each one samples.
TONEMAPPERS = {"None": None, "Linear": None, "KhronosPbrNeutral": None,
               "TonyMcMapface": "tony_mc_mapface.ktx2", "AgX": "AgX-default_contrast.ktx2",
               "BlenderFilmic": "Blender_-11_12.ktx2"}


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
    """A tonemapping table (KTX2; Bevy's RGB9E5 or our RGBA16F, see
    `write_lut`): float32 [blue, green, red, 3]."""
    with open(path, "rb") as f:
        b = f.read()
    vk, _, w, h, d, _, _, _, packing = struct.unpack_from("<9I", b, 12)
    off, length, _ = struct.unpack_from("<3Q", b, 80)
    raw = b[off:off + length]
    if packing == 2:
        raw = subprocess.run(["zstd", "-dc"], input=raw, capture_output=True, check=True).stdout
    if vk == 97:
        return np.frombuffer(raw, "<f2", count=w * h * d * 4).reshape(d, h, w, 4)[..., :3].astype(np.float32)
    if vk != 123:
        raise ValueError(f"{path}: format {vk}, neither RGB9E5 nor RGBA16F")
    v = np.frombuffer(raw, "<u4", count=w * h * d)
    scale = np.exp2((v >> 27).astype(np.float32) - 24)
    rgb = np.stack([(v >> s) & 0x1FF for s in (0, 9, 18)], -1).astype(np.float32)
    return (rgb * scale[:, None]).reshape(d, h, w, 3)


def write_lut(path, lut):
    """A table [blue, green, red, 3] as a KTX2 file Bevy loads (RGBA16F, one
    level, not compressed)."""
    d, h, w = lut.shape[:3]
    data = np.ones((d, h, w, 4), "<f2")
    data[..., :3] = lut
    # The basic data format descriptor: RGBA, linear, BT.709, four signed
    # 16-bit floats.
    sample = b"".join(struct.pack("<HBBIII", 16 * i, 15, c | 0xC0, 0, 0xBF800000, 0x3F800000)
                      for i, c in enumerate((0, 1, 2, 15)))
    block = struct.pack("<IHHBBBBBBBB8B", 0, 2, 24 + len(sample), 1, 1, 1, 0, 0, 0, 0, 0, 8, *([0] * 7))
    dfd = struct.pack("<I", 4 + len(block) + len(sample)) + block + sample
    at = 80 + 24
    start = -(-(at + len(dfd)) // 16) * 16
    head = (b"\xabKTX 20\xbb\r\n\x1a\n" + struct.pack("<9I", 97, 2, w, h, d, 0, 1, 1, 0)
            + struct.pack("<4I2Q", at, len(dfd), 0, 0, 0, 0)
            + struct.pack("<3Q", start, data.nbytes, data.nbytes) + dfd)
    with open(path, "wb") as f:
        f.write(head.ljust(start, b"\0") + data.tobytes())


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


def log2_encoded(rgb, minimum_ev, maximum_ev):
    """`convertOpenDomainToNormalizedLog2_`: 0 … 1 over the stops around 0.18."""
    c = np.fmax(rgb, 0)
    c = np.where(c < np.float32(0.00003051757), np.float32(0.00001525878) + c, c)
    ev = np.clip(np.log2(c / np.float32(0.18)), minimum_ev, maximum_ev)
    return (ev - np.float32(minimum_ev)) / np.float32(maximum_ev - minimum_ev)


def _apply_table(encoded, lut):
    n = np.float32(lut.shape[0])
    return sample(lut, np.clip(encoded, 0, 1) * ((n - 1) / n) + 0.5 / n)


AGX_IN = np.array([[0.84247906, 0.0784336, 0.07922375], [0.04232824, 0.87846864, 0.07916613],
                   [0.04237565, 0.0784336, 0.87914297]], np.float32)


def agx(rgb, lut):
    return _apply_table(log2_encoded(np.fmax(rgb, 0) @ AGX_IN.T, -10.0, 6.5), lut)


# The slot of the graded table (carrier B): its range in stops around 0.18.
FILMIC_EV = (-11.0, 12.0)


def blender_filmic(rgb, lut):
    return _apply_table(log2_encoded(rgb, *FILMIC_EV), lut)


def pbr_neutral(rgb):
    start, desaturation = np.float32(0.8 - 0.04), np.float32(0.15)
    x = rgb.min(-1, keepdims=True)
    color = rgb - np.where(x < 0.08, x - 6.25 * x * x, np.float32(0.04))
    peak = color.max(-1, keepdims=True)
    d = 1 - start
    new_peak = 1 - d * d / np.maximum(peak + d - start, d)
    scaled = color * (new_peak / np.maximum(peak, start))
    g = 1 - 1 / (desaturation * (peak - new_peak) + 1)
    return np.where(peak < start, color, scaled + (new_peak - scaled) * g).astype(np.float32)


def tonemap(kind, rgb, lut=None):
    """One of `TONEMAPPERS` on linear light."""
    if kind in ("None", "Linear"):
        return rgb
    if kind == "KhronosPbrNeutral":
        return pbr_neutral(rgb)
    return {"TonyMcMapface": tony_mc_mapface, "AgX": agx, "BlenderFilmic": blender_filmic}[kind](rgb, lut)


# `ColorGrading` -> uniform: bevy_render view/mod.rs (0.20.1), rows here.
RGB_TO_LMS = np.array([[0.311692, 0.652085, 0.0362225], [0.0905138, 0.901341, 0.00814478],
                       [0.00764433, 0.0486554, 0.943700]])
LMS_TO_RGB = np.array([[4.06305, -2.93241, -0.130646], [-0.40791, 1.40437, 0.00353630],
                       [-0.0118812, -0.0486532, 1.0605344]])


def balance(temperature, tint):
    """The white balance matrix of `temperature` and `tint`."""
    x, y = 0.31272 - temperature, 0.32903 + tint
    white = (np.array([0.701634, 1.15856, -0.904175])
             + (np.array([-0.051461, 0.045854, 0.953127]) + np.array([0.452749, -0.296122, -0.955206]) * x) / y)
    return (LMS_TO_RGB @ np.diag(np.array([0.975538, 1.01648, 1.08475]) / white) @ RGB_TO_LMS).astype(np.float32)


def hue_rotated(rgb, hue):
    top, low = rgb.max(-1), rgb.min(-1)
    c = top - low
    r, g, b = rgb[..., 0], rgb[..., 1], rgb[..., 2]
    with np.errstate(divide="ignore", invalid="ignore"):
        x = np.where(top == r, (g - b) / c, np.where(top == g, (b - r) / c + 2, (r - g) / c + 4)) / 6
        # A grey has no hue (0 / 0); its saturation is 0, any hue does.
        x = np.nan_to_num(x - np.floor(x), nan=0.0, posinf=0.0, neginf=0.0)
        s = np.where(top > 0, c / top, 0)
    third = np.float32(np.pi / 3)
    h = np.fmod(third * x * 6 + np.float32(hue), np.float32(2 * np.pi))
    k = np.fmod(np.array([5, 3, 1], np.float32) + (h / third)[..., None], np.float32(6))
    v = top[..., None]
    return (v - v * s[..., None] * np.fmax(0, np.minimum(k, np.minimum(4 - k, 1)))).astype(np.float32)


def section_weights(level, midtones_range):
    """The weights of shadows, midtones and highlights [..., 3].

    As in the shader, slip included: across the border between shadows and
    midtones Bevy 0.20.1 blends the midtones with the *highlights* section
    (`levels.z = 1.0 - levels.y`), so where the shadows section differs from
    the highlights one, colours jump at `midtones_range.start` − 0.1."""
    start, end = (np.float32(v) for v in midtones_range)
    margin = np.float32(0.1)
    level = level.astype(np.float32)
    up = (level - start) * 5 + np.float32(0.5)
    down = (level - end) * 5 + np.float32(0.5)
    shadow, rise = level < start - margin, level < start + margin
    mid, fall = level < end - margin, level < end + margin
    y = np.select([shadow, rise, mid, fall], [0, up, 1, 1 - down], 0)
    z = np.select([shadow, rise, mid, fall], [0, 1 - up, 0, down], 1)
    return np.stack([shadow.astype(np.float32), y, z], -1).astype(np.float32)


def sectional(rgb, grade):
    """`sectional_color_grading`, exposure included."""
    w = section_weights(rgb.sum(-1) / np.float32(3), grade["global"]["midtones_range"])
    of = lambda k: (w @ np.array([grade[s][k] for s in SECTIONS], np.float32))[..., None]  # noqa: E731
    luma = (rgb @ LUMA)[..., None]
    c = luma + of("saturation") * (rgb - luma)
    c = 0.5 + (c - 0.5) * of("contrast")
    c = c * of("gain") + of("lift")
    c = np.sign(c) * np.abs(c) ** (1 / of("gamma"))
    return np.fmax(c * np.float32(2.0 ** grade["global"]["exposure"]), 0).astype(np.float32)


def tone_mapping(rgb, grade, kind, lut=None):
    """Bevy's `tone_mapping()`: linear light [..., 3] → linear display values,
    with a header's `color_grading` and `tonemapping`; `lut` is the table of
    `kind`."""
    g = grade["global"]
    # The shader's `max(rgb, 0)` turns NaN into 0 (`fmax`, not `maximum`).
    rgb = np.fmax(rgb, 0).astype(np.float32)
    if g["hue"] != 0:
        rgb = hue_rotated(rgb, g["hue"])
    if g["temperature"] != 0 or g["tint"] != 0:
        rgb = np.fmax(rgb @ balance(g["temperature"], g["tint"]).T, 0)
    if any(grade[s][k] != v for s in SECTIONS for k, v in NEUTRAL.items()):
        rgb = sectional(rgb, grade)
    else:
        rgb = rgb * np.float32(2.0 ** g["exposure"])
    rgb = tonemap(kind, rgb, lut)
    luma = (rgb @ LUMA)[..., None]
    return luma + (rgb - luma) * np.float32(g["post_saturation"])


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
    if header["tonemapping"] not in TONEMAPPERS:
        raise NotImplementedError(f"the emulator has no tonemapper {header['tonemapping']}")


def emulate(header, rgba, lut=None, reciprocal=False):
    """The 8-bit sRGB picture [height, width, 3] the app makes of a capture
    (`lut`: the tonemapper's table; `reciprocal`: the GPU's division, see
    `dither`)."""
    check_supported(header)
    rgb = rgba[..., :3].astype(np.float32)
    kind = header["tonemapping"]
    if kind != "None":
        rgb = tone_mapping(rgb, header["color_grading"], kind, lut)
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


def compare(path, picture=None, luts=None, tables=None, ignore=()):
    """(numbers, emulated, shown) of a capture against its screenshot;
    `tables`: tonemapper -> the table file the app had instead of Bevy's."""
    from PIL import Image

    header, rgba = read(path)
    check_supported(header)
    kind = header["tonemapping"]
    lut = read_lut((tables or {}).get(kind) or find_lut(TONEMAPPERS[kind], luts)) if TONEMAPPERS[kind] else None
    if header["picture"]["hud"]:
        print("note: the HUD is in the screenshot, not in the capture (`hud off`)", file=sys.stderr)
    shown = np.asarray(Image.open(picture or os.path.join(os.path.dirname(path), header["picture"]["file"]))
                       .convert("RGB"))
    keep = np.ones(shown.shape[:2], bool)
    for rect in ignore:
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
    return {**d, "dither_division": "reciprocal" if reciprocal else "exact",
            "not_finite_pixels": lost}, made, shown


def not_finite(rgba, places=8):
    """The pixels of a capture whose light is NaN or infinite: None if there
    are none, else their numbers, the rectangle they lie in (x, y, width,
    height) and the first `places` of them (x, y)."""
    rgb = rgba[..., :3]
    y, x = np.nonzero(~np.isfinite(rgb).all(-1))
    if not len(x):
        return None
    nan = np.isnan(rgb).any(-1)
    return {
        "pixels": len(x),
        "nan": int(nan.sum()),
        "infinite": int(len(x) - nan.sum()),
        "box": [int(x.min()), int(y.min()), int(np.ptp(x)) + 1, int(np.ptp(y)) + 1],
        "first": [[int(a), int(b)] for a, b in zip(x[:places], y[:places])],
    }


def check(files):
    """Prints a line for every capture; the number of those with pixels that
    are not finite."""
    bad = 0
    for f in files:
        header, rgba = read(f)
        lost = not_finite(rgba)
        bad += lost is not None
        if lost is None:
            print(f"ok  {f}")
            continue
        x, y, w, h = lost["box"]
        first = " ".join(f"{a},{b}" for a, b in lost["first"])
        more = " ..." if lost["pixels"] > len(lost["first"]) else ""
        print(f"BAD {f}: {lost['pixels']} of {header['width'] * header['height']} pixels are not finite "
              f"({lost['nan']} NaN, {lost['infinite']} infinite), within {w}x{h} at {x},{y}: {first}{more}")
    return bad


def main(argv=None):
    p = argparse.ArgumentParser(description="HDR captures (spec 11.4): read, emulate, compare")
    p.add_argument("--luts", metavar="DIR", help=f"Bevy's tables (default {LUTS})")
    p.add_argument("--table", metavar="FILE.ktx2", help="the table the app had instead of Bevy's own")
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
    c = sub.add_parser("compare-all")
    c.add_argument("files", nargs="+")
    c.add_argument("--max", type=int, default=1)
    c.add_argument("--share", type=float, default=1.0)
    c.add_argument("--table", metavar="TONEMAPPER=FILE.ktx2", action="append", default=[], dest="tables")
    sub.add_parser("check").add_argument("files", nargs="+")
    a = p.parse_args(argv)

    if a.what == "check":
        return 1 if check(a.files) else 0
    if a.what == "compare-all":
        bad = 0
        for f in a.files:
            d, _, _ = compare(f, None, a.luts, dict(t.split("=", 1) for t in a.tables))
            ok = d["max"] <= a.max and d["share_differing"] <= a.share
            bad += not ok
            print(f"{'ok ' if ok else 'BAD'} {os.path.basename(f)}: max {d['max']}, mean {d['mean']:.4f}, "
                  f"{d['share_differing']:.2%} of the values differ, {d['pixels_above_1']} pixels above 1")
        return 1 if bad else 0

    header, rgba = read(a.file)
    if a.what == "info":
        print(json.dumps(header, indent=2))
        rgb = rgba[..., :3].astype(np.float32)
        fine = rgb[np.isfinite(rgb)]
        print(f"values: min {fine.min():.5g}, median {np.median(fine):.5g}, "
              f"max {fine.max():.5g}, not finite {rgb.size - fine.size}")
        return 0

    from PIL import Image
    check_supported(header)
    table = TONEMAPPERS[header["tonemapping"]]
    lut = read_lut(a.table or find_lut(table, a.luts)) if table else None
    if a.what == "emulate":
        Image.fromarray(emulate(header, rgba, lut)).save(a.out)
        return 0
    tables = {header["tonemapping"]: a.table} if a.table else {}
    d, made, shown = compare(a.file, a.picture, a.luts, tables, a.ignore)
    print(json.dumps(d))
    if a.diff:
        apart = np.abs(made.astype(np.int16) - shown) * 64
        Image.fromarray(np.minimum(apart, 255).astype(np.uint8)).save(a.diff)
    return 0 if d["max"] <= a.max and d["share_differing"] <= a.share else 1


if __name__ == "__main__":
    sys.exit(main())
