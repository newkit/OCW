#!/usr/bin/env python3
"""Look-regression diff (spec 11.4 *Look suite*; realism plan T3).

Compares two renders of the look suite's shot list (scripts/look-shots.toml,
rendered by scripts/look_suite.py), shot by shot, and measures each picture
on its own:

- **SSIM** (structure): on the luma, a 7 x 7 window, 1.0 = identical. A
  moved camera, a missing tree or a shifted shadow lowers it; a colour
  change of the whole picture barely does.
- **Delta E 2000** (colour) per pixel in CIELAB (D65): mean and 95th
  percentile, and a heat map of it (black 0, through red and yellow, white
  at HEAT_MAX and more).
- **Picture statistics** (also for one picture, `stats`): mean L*, L* std
  (contrast) and its 5 - 95 % spread, black and white point (L* at 0.5 % /
  99.5 %), mean chroma and chroma by L* band (shadows < 33, mids,
  highlights > 66), neutral a* / b* (the mean of the nearly grey pixels).
  The colour reference test (plan C1a) reports the same numbers.

A shot counts as changed when one of SSIM, mean or p95 Delta E is beyond
the noise threshold of `[noise]` in the shot list – measured from two
renders of the same tree (two identical runs stay under it). The ride
video's flash check (scripts/flash_detect.py, run by drive.sh) is read
from both runs: new flashes in HEAD count as a change too.

    look_diff.py compare BASE_DIR HEAD_DIR --out DIR [--shots FILE] [--mask X0,Y0,X1,Y1]...
                 [--index test-output/index.md] [--label TEXT]
    look_diff.py stats IMAGE... [--json OUT] [--mask ...]
    look_diff.py index-line SUMMARY.json --index FILE      (no numpy needed)

`compare` writes DIR/SHOT/{base,head,heat,joined}.jpg (the joined picture
is base | head | heat map, the singles beside it), DIR/SHOT/SHOT.json and
DIR/summary.json, prints a table and exits 0 when every shot stays under
the noise threshold and HEAD has no new flashes, 1 otherwise, 2 on errors.
numpy (and Pillow, else ffmpeg) do the pixel work; run it where the
renders are (marge, leela) or through scripts/capped.sh.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import math
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

# The default noise thresholds (the shot list's [noise] wins).
NOISE = {"ssim_min": 0.97, "de_mean_max": 0.6, "de_p95_max": 1.0}
# Delta E 2000 at which the heat map is white.
HEAT_MAX = 20.0
# Chroma below which a pixel counts as neutral (for the neutral a*, b*).
NEUTRAL_C = 6.0
# Width of each picture in the joined comparison.
JOIN_W = 960
# A head flash within this many frames of a base flash is not new: the
# ride starts when the world is ready (wall time), so the same ride's
# frames can lie a few apart (2 - 3 in two runs of one tree, 2026-12-22).
FLASH_SLACK = 6
SSIM_WIN = 7


def np_():
    import numpy  # noqa: PLC0415 – only the pixel work needs it

    return numpy


# --- pictures in and out -----------------------------------------------------

def load_rgb(path):
    """A picture as float32 sRGB, H x W x 3 in 0 - 1 (Pillow, else ffmpeg)."""
    np = np_()
    try:
        from PIL import Image  # noqa: PLC0415

        with Image.open(path) as im:
            a = np.asarray(im.convert("RGB"), dtype=np.uint8)
    except ImportError:
        out = subprocess.run(["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries",
                              "stream=width,height", "-of", "csv=p=0", path],
                             capture_output=True, text=True, check=True).stdout
        w, h = (int(v) for v in out.strip().split("\n")[0].split(",")[:2])
        raw = subprocess.run(["ffmpeg", "-v", "error", "-i", path, "-f", "rawvideo", "-pix_fmt",
                              "rgb24", "-"], capture_output=True, check=True).stdout
        a = np.frombuffer(raw, dtype=np.uint8)[: w * h * 3].reshape(h, w, 3)
    return a.astype(np.float32) / 255.0


def save_rgb(path, img, quality=90):
    """Writes float 0 - 1 (or uint8) RGB as JPEG / PNG (Pillow, else ffmpeg)."""
    np = np_()
    a = img if img.dtype == np.uint8 else (np.clip(img, 0, 1) * 255 + 0.5).astype(np.uint8)
    try:
        from PIL import Image  # noqa: PLC0415

        Image.fromarray(a, "RGB").save(path, quality=quality)
    except ImportError:
        h, w = a.shape[:2]
        q = ["-q:v", "3"] if path.lower().endswith((".jpg", ".jpeg")) else []
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s",
                        f"{w}x{h}", "-i", "-", *q, path], input=a.tobytes(), check=True)


def resize(img, width):
    """Area-averaged downscale to `width` (whole-pixel factor; no upscale)."""
    np = np_()
    h, w = img.shape[:2]
    f = max(1, w // width)
    if f == 1:
        return img
    h2, w2 = h // f, w // f
    return img[: h2 * f, : w2 * f].reshape(h2, f, w2, f, -1).mean(axis=(1, 3)).astype(img.dtype)


# --- colour --------------------------------------------------------------------

def srgb_to_linear(c):
    np = np_()
    return np.where(c <= 0.04045, c / 12.92, ((c + 0.055) / 1.055) ** 2.4)


def linear_to_srgb(c):
    np = np_()
    c = np.clip(c, 0.0, 1.0)
    return np.where(c <= 0.0031308, c * 12.92, 1.055 * np.power(c, 1 / 2.4) - 0.055)


# sRGB (D65) <-> XYZ, and the D65 white.
_M = ((0.4124564, 0.3575761, 0.1804375), (0.2126729, 0.7151522, 0.0721750),
      (0.0193339, 0.1191920, 0.9503041))
_WHITE = (0.95047, 1.0, 1.08883)


def srgb_to_lab(img):
    """sRGB 0 - 1 (H x W x 3, or N x 3) to CIELAB (D65)."""
    np = np_()
    xyz = srgb_to_linear(img.astype(np.float64)) @ np.array(_M).T
    t = xyz / np.array(_WHITE)
    e = 216 / 24389
    k = 24389 / 27
    f = np.where(t > e, np.cbrt(t), (k * t + 16) / 116)
    L = 116 * f[..., 1] - 16
    a = 500 * (f[..., 0] - f[..., 1])
    b = 200 * (f[..., 1] - f[..., 2])
    return np.stack([L, a, b], axis=-1)


def lab_to_srgb(lab):
    """CIELAB (D65) to sRGB 0 - 1 (clipped)."""
    np = np_()
    L, a, b = lab[..., 0], lab[..., 1], lab[..., 2]
    fy = (L + 16) / 116
    fx = fy + a / 500
    fz = fy - b / 200
    e = 216 / 24389
    k = 24389 / 27

    def finv(f):
        return np.where(f ** 3 > e, f ** 3, (116 * f - 16) / k)

    xyz = np.stack([finv(fx), np.where(L > k * e, fy ** 3, L / k), finv(fz)], axis=-1)
    xyz = xyz * np.array(_WHITE)
    lin = xyz @ np.linalg.inv(np.array(_M)).T
    return linear_to_srgb(lin)


def ciede2000(lab1, lab2):
    """Delta E 2000 (Sharma, Wu, Dalal 2005) per pixel, kL = kC = kH = 1."""
    np = np_()
    L1, a1, b1 = lab1[..., 0], lab1[..., 1], lab1[..., 2]
    L2, a2, b2 = lab2[..., 0], lab2[..., 1], lab2[..., 2]
    C1 = np.hypot(a1, b1)
    C2 = np.hypot(a2, b2)
    Cm = (C1 + C2) / 2
    G = 0.5 * (1 - np.sqrt(Cm ** 7 / (Cm ** 7 + 25.0 ** 7)))
    a1p = (1 + G) * a1
    a2p = (1 + G) * a2
    C1p = np.hypot(a1p, b1)
    C2p = np.hypot(a2p, b2)
    h1p = np.degrees(np.arctan2(b1, a1p)) % 360
    h2p = np.degrees(np.arctan2(b2, a2p)) % 360
    dLp = L2 - L1
    dCp = C2p - C1p
    dh = h2p - h1p
    dh = np.where(dh > 180, dh - 360, np.where(dh < -180, dh + 360, dh))
    dh = np.where(C1p * C2p == 0, 0.0, dh)
    dHp = 2 * np.sqrt(C1p * C2p) * np.sin(np.radians(dh) / 2)
    Lm = (L1 + L2) / 2
    Cmp = (C1p + C2p) / 2
    hs = h1p + h2p
    hm = np.where(np.abs(h1p - h2p) > 180, np.where(hs < 360, (hs + 360) / 2, (hs - 360) / 2), hs / 2)
    hm = np.where(C1p * C2p == 0, hs, hm)
    T = (1 - 0.17 * np.cos(np.radians(hm - 30)) + 0.24 * np.cos(np.radians(2 * hm))
         + 0.32 * np.cos(np.radians(3 * hm + 6)) - 0.20 * np.cos(np.radians(4 * hm - 63)))
    dtheta = 30 * np.exp(-(((hm - 275) / 25) ** 2))
    Rc = 2 * np.sqrt(Cmp ** 7 / (Cmp ** 7 + 25.0 ** 7))
    Sl = 1 + 0.015 * (Lm - 50) ** 2 / np.sqrt(20 + (Lm - 50) ** 2)
    Sc = 1 + 0.045 * Cmp
    Sh = 1 + 0.015 * Cmp * T
    Rt = -np.sin(np.radians(2 * dtheta)) * Rc
    return np.sqrt((dLp / Sl) ** 2 + (dCp / Sc) ** 2 + (dHp / Sh) ** 2
                   + Rt * (dCp / Sc) * (dHp / Sh))


# --- structure -----------------------------------------------------------------

def luma(img):
    """Rec. 709 luma of gamma-encoded sRGB (what SSIM is usually taken on)."""
    return img[..., 0] * 0.2126 + img[..., 1] * 0.7152 + img[..., 2] * 0.0722


def _box_mean(x, win):
    """Mean over every win x win window (valid part only), by integral image."""
    np = np_()
    s = np.pad(x, ((1, 0), (1, 0))).cumsum(0).cumsum(1)
    return (s[win:, win:] - s[:-win, win:] - s[win:, :-win] + s[:-win, :-win]) / (win * win)


def ssim_map(x, y, win=SSIM_WIN):
    """The SSIM map of two grey pictures in 0 - 1 (uniform window; the
    valid part, (H - win + 1) x (W - win + 1))."""
    np = np_()
    x = x.astype(np.float64)
    y = y.astype(np.float64)
    c1, c2 = 0.01 ** 2, 0.03 ** 2
    mx, my = _box_mean(x, win), _box_mean(y, win)
    n = win * win
    cov = n / (n - 1)
    vx = (_box_mean(x * x, win) - mx * mx) * cov
    vy = (_box_mean(y * y, win) - my * my) * cov
    vxy = (_box_mean(x * y, win) - mx * my) * cov
    return ((2 * mx * my + c1) * (2 * vxy + c2)) / ((mx * mx + my * my + c1) * (vx + vy + c2))


# --- masks ---------------------------------------------------------------------

def parse_box(text):
    x0, y0, x1, y1 = (int(v) for v in text.split(","))
    return x0, y0, x1, y1


def make_mask(shape, boxes):
    """True where a pixel counts: everything but the boxes (HUD parts)."""
    np = np_()
    m = np.ones(shape[:2], dtype=bool)
    for x0, y0, x1, y1 in boxes or ():
        m[max(0, y0):max(0, y1), max(0, x0):max(0, x1)] = False
    return m


# --- numbers -------------------------------------------------------------------

def _r(v, n=3):
    return None if v is None or (isinstance(v, float) and math.isnan(v)) else round(float(v), n)


def image_stats(img, mask=None):
    """The picture statistics of one sRGB picture (see the module text)."""
    np = np_()
    lab = srgb_to_lab(img)
    if mask is not None:
        lab = lab[mask]
    else:
        lab = lab.reshape(-1, 3)
    L, a, b = lab[:, 0], lab[:, 1], lab[:, 2]
    C = np.hypot(a, b)
    p = np.percentile(L, [0.5, 5, 95, 99.5])

    def band(sel):
        return _r(C[sel].mean()) if sel.any() else None

    neutral = C < NEUTRAL_C
    return {
        "pixels": int(L.size),
        "mean_L": _r(L.mean()),
        "L_std": _r(L.std()),
        "L_p5": _r(p[1]),
        "L_p95": _r(p[2]),
        "L_spread": _r(p[2] - p[1]),
        "black_point": _r(p[0]),
        "white_point": _r(p[3]),
        "mean_chroma": _r(C.mean()),
        "chroma_shadows": band(L < 33),
        "chroma_mids": band((L >= 33) & (L <= 66)),
        "chroma_highlights": band(L > 66),
        "neutral_a": _r(a[neutral].mean()) if neutral.any() else None,
        "neutral_b": _r(b[neutral].mean()) if neutral.any() else None,
    }


def compare_images(base, head, mask=None):
    """SSIM and Delta E 2000 of two same-size pictures, with both pictures'
    statistics; returns (numbers, the Delta E map)."""
    np = np_()
    if base.shape != head.shape:
        raise ValueError(f"sizes differ: {base.shape[1]}x{base.shape[0]} and "
                         f"{head.shape[1]}x{head.shape[0]}")
    de = ciede2000(srgb_to_lab(base), srgb_to_lab(head))
    smap = ssim_map(luma(base), luma(head))
    if mask is None:
        de_px = de.reshape(-1)
        s = float(smap.mean())
    else:
        de_px = de[mask]
        # A window counts when its centre pixel does.
        o = SSIM_WIN // 2
        m = mask[o:o + smap.shape[0], o:o + smap.shape[1]]
        s = float(smap[m].mean()) if m.any() else 1.0
    bs, hs = image_stats(base, mask), image_stats(head, mask)
    delta = {k: _r(hs[k] - bs[k]) for k in ("mean_L", "L_std", "L_spread", "mean_chroma",
                                            "black_point", "white_point")
             if hs[k] is not None and bs[k] is not None}
    if bs["mean_chroma"]:
        delta["chroma_ratio"] = _r(hs["mean_chroma"] / bs["mean_chroma"])
    return {
        "ssim": _r(s, 5),
        "de_mean": _r(de_px.mean()),
        "de_p95": _r(np.percentile(de_px, 95)),
        "de_max": _r(de_px.max()),
        "de_over_5": _r((de_px > 5).mean(), 5),
        "base": bs,
        "head": hs,
        "delta": delta,
    }, de


def verdict(numbers, noise):
    """'same' (under every noise threshold) or 'changed', with the reasons."""
    why = []
    if numbers["ssim"] < noise["ssim_min"]:
        why.append(f"SSIM {numbers['ssim']:.4f} < {noise['ssim_min']}")
    if numbers["de_mean"] > noise["de_mean_max"]:
        why.append(f"mean dE {numbers['de_mean']:.2f} > {noise['de_mean_max']}")
    if numbers["de_p95"] > noise["de_p95_max"]:
        why.append(f"p95 dE {numbers['de_p95']:.2f} > {noise['de_p95_max']}")
    return ("changed" if why else "same"), why


def heat_map(de, top=HEAT_MAX):
    """Delta E as colour: black 0, red, yellow, white at `top` and above."""
    np = np_()
    t = np.clip(de / top, 0, 1)[..., None]
    stops = np.array([[0, 0, 0], [0.75, 0.05, 0.05], [1, 0.85, 0.1], [1, 1, 1]], dtype=np.float64)
    pos = t * (len(stops) - 1)
    i = np.clip(np.floor(pos).astype(int), 0, len(stops) - 2)
    f = pos - i
    return (stops[i[..., 0]] * (1 - f) + stops[i[..., 0] + 1] * f).astype(np.float32)


def joined(base, head, heat, width=JOIN_W):
    """base | head | heat map side by side, each scaled to about `width`."""
    np = np_()
    parts = [resize(p, width) for p in (base, head, heat)]
    h = min(p.shape[0] for p in parts)
    gap = np.ones((h, 6, 3), dtype=np.float32)
    return np.concatenate([parts[0][:h], gap, parts[1][:h], gap, parts[2][:h]], axis=1)


# --- flashes (the ride video) --------------------------------------------------

def frames_to_clip(frames, cell=None):
    """RGB frames (float 0 - 1) as a flash_detect clip of cell means."""
    import flash_detect as fd  # noqa: PLC0415

    np = np_()
    cell = cell or fd.CELL
    h, w = frames[0].shape[:2]
    ch, cw = h // cell, w // cell
    cells = []
    for f in frames:
        g = luma(f)[: ch * cell, : cw * cell] * 255
        m = g.reshape(ch, cell, cw, cell).mean(axis=(1, 3))
        cells.append(bytes(np.clip(np.rint(m), 0, 255).astype(np.uint8).reshape(-1)))
    return fd.Clip(cw, ch, cells, cell)


def flashes_of(frames):
    """The flashes (flash_detect.find_flashes) of a list of RGB frames."""
    import flash_detect as fd  # noqa: PLC0415

    return fd.find_flashes(frames_to_clip(frames))


def read_flash_json(run_dir):
    """{video name: [frames of its flashes]} of the drive.sh flash checks
    in a run (None for a check that cannot be read)."""
    out = {}
    if not os.path.isdir(run_dir):
        return out
    for f in sorted(os.listdir(run_dir)):
        if f.endswith(".flashes.json"):
            name = f[: -len(".flashes.json")]
            try:
                with open(os.path.join(run_dir, f)) as fh:
                    out[name] = [int(x.get("frame", -1)) for x in json.load(fh).get("flashes", [])]
            except (OSError, ValueError, AttributeError):
                out[name] = None
    return out


def new_flashes(base, head, slack=FLASH_SLACK):
    """{video: [frames]} of the head's flashes that the base's same video
    has not within `slack` frames: the stepped capture draws the same frames
    in both runs, so a flash of the base's (the follow camera's parallax
    past near trunks, a false alarm of the check) shows up there again."""
    out = {}
    for name, frames in head.items():
        before = base.get(name) or []
        new = sorted({f for f in frames or [] if not any(abs(f - b) <= slack for b in before)})
        if new:
            out[name] = new
    return out


def flash_counts(flashes):
    return {k: (None if v is None else len(v)) for k, v in flashes.items()}


# --- the shot list -------------------------------------------------------------

def load_shots(shots_file):
    """The shot list as data ({} without one or without tomllib)."""
    if not shots_file or not os.path.isfile(shots_file):
        return {}
    try:
        import tomllib  # noqa: PLC0415
    except ModuleNotFoundError:
        return {}
    with open(shots_file, "rb") as f:
        return tomllib.load(f)


def load_noise(shots_file):
    """The [noise] thresholds of the shot list (defaults: NOISE)."""
    noise = dict(NOISE)
    noise.update({k: float(v) for k, v in load_shots(shots_file).get("noise", {}).items()
                  if k in NOISE})
    return noise


def noise_for(shot, noise, overrides):
    """The thresholds of one shot: [noise], then every [[noise_override]]
    whose `shots` glob matches (e.g. the rain's drops, which no two runs
    draw alike)."""
    import fnmatch  # noqa: PLC0415

    out = dict(noise)
    for o in overrides:
        if fnmatch.fnmatch(shot, o.get("shots", "")):
            out.update({k: float(v) for k, v in o.items() if k in NOISE})
    return out


SHOT_EXT = (".png", ".jpg")


def shots_in(run_dir):
    """{shot name: picture path} of a rendered run (PNG preferred)."""
    found = {}
    for f in sorted(os.listdir(run_dir)):
        stem, ext = os.path.splitext(f)
        if ext.lower() in SHOT_EXT and not stem.endswith(".flashes"):
            # A video's last frame (NAME.jpg beside NAME.mp4) is no shot.
            if os.path.exists(os.path.join(run_dir, stem + ".mp4")):
                continue
            if stem not in found or ext.lower() == ".png":
                found[stem] = os.path.join(run_dir, f)
    return found


def read_run(run_dir):
    p = os.path.join(run_dir, "run.json")
    if os.path.exists(p):
        with open(p) as f:
            return json.load(f)
    return {}


# --- commands ------------------------------------------------------------------

def cmd_compare(a):
    noise = load_noise(a.shots)
    shots_data = load_shots(a.shots)
    overrides = shots_data.get("noise_override", [])
    base_shots, head_shots = shots_in(a.base), shots_in(a.head)
    names = sorted(set(base_shots) & set(head_shots))
    missing = sorted(set(base_shots) ^ set(head_shots))
    if not names:
        print(f"look diff: no shot in both runs ({a.base}, {a.head})", file=sys.stderr)
        return 2
    os.makedirs(a.out, exist_ok=True)
    boxes = [parse_box(m) for m in list(shots_data.get("render", {}).get("mask", [])) + a.mask]
    rows = []
    for name in names:
        base, head = load_rgb(base_shots[name]), load_rgb(head_shots[name])
        mask = make_mask(base.shape, boxes) if boxes else None
        numbers, de = compare_images(base, head, mask)
        v, why = verdict(numbers, noise_for(name, noise, overrides))
        numbers.update({"shot": name, "verdict": v, "why": why,
                        "base_file": os.path.basename(base_shots[name]),
                        "head_file": os.path.basename(head_shots[name])})
        d = os.path.join(a.out, name)
        os.makedirs(d, exist_ok=True)
        heat = heat_map(de)
        save_rgb(os.path.join(d, "base.jpg"), base)
        save_rgb(os.path.join(d, "head.jpg"), head)
        save_rgb(os.path.join(d, "heat.jpg"), heat)
        save_rgb(os.path.join(d, "joined.jpg"), joined(base, head, heat))
        with open(os.path.join(d, f"{name}.json"), "w") as f:
            json.dump(numbers, f, indent=1)
        rows.append(numbers)
        print(f"{name:<22} SSIM {numbers['ssim']:.4f}  dE mean {numbers['de_mean']:5.2f}  "
              f"p95 {numbers['de_p95']:5.2f}  chroma {numbers['base']['mean_chroma']:5.1f} -> "
              f"{numbers['head']['mean_chroma']:5.1f}  L*std {numbers['base']['L_std']:5.1f} -> "
              f"{numbers['head']['L_std']:5.1f}  {v}{': ' + '; '.join(why) if why else ''}",
              flush=True)
    fb, fh = read_flash_json(a.base), read_flash_json(a.head)
    new = new_flashes(fb, fh)
    changed = [r["shot"] for r in rows if r["verdict"] == "changed"]
    summary = {
        "label": a.label,
        "created": dt.datetime.now().isoformat(timespec="seconds"),
        "base": {"dir": a.base, **read_run(a.base)},
        "head": {"dir": a.head, **read_run(a.head)},
        "noise": noise,
        "noise_overrides": overrides,
        "masked_boxes": boxes,
        "shots": len(rows),
        "changed": changed,
        "missing": missing,
        "flashes": {"base": flash_counts(fb), "head": flash_counts(fh), "new": new,
                    "base_frames": fb, "head_frames": fh},
        "worst": {
            "ssim": min(r["ssim"] for r in rows),
            "de_mean": max(r["de_mean"] for r in rows),
            "de_p95": max(r["de_p95"] for r in rows),
        },
        "pass": not changed and not new,
        "results": rows,
    }
    with open(os.path.join(a.out, "summary.json"), "w") as f:
        json.dump(summary, f, indent=1)
    w = summary["worst"]
    print(f"look diff: {len(rows)} shots, {len(changed)} changed {changed or ''}; worst SSIM "
          f"{w['ssim']:.4f}, mean dE {w['de_mean']:.2f}, p95 dE {w['de_p95']:.2f} (noise: SSIM >= "
          f"{noise['ssim_min']}, mean dE <= {noise['de_mean_max']}, p95 dE <= "
          f"{noise['de_p95_max']}); flashes base {flash_counts(fb) or '-'} head "
          f"{flash_counts(fh) or '-'}, new {sum(len(v) for v in new.values())}"
          + (f"; missing {missing}" if missing else ""))
    if a.index:
        add_index_line(a.index, os.path.join(a.out, "summary.json"))
    return 0 if summary["pass"] else 1


def cmd_stats(a):
    boxes = [parse_box(m) for m in a.mask]
    out = {}
    for p in a.images:
        img = load_rgb(p)
        out[os.path.basename(p)] = image_stats(img, make_mask(img.shape, boxes) if boxes else None)
    text = json.dumps(out, indent=1)
    if a.json:
        with open(a.json, "w") as f:
            f.write(text + "\n")
    print(text)
    return 0


def index_line(summary, rel_dir):
    """One row of test-output/index.md for a look diff."""
    w = summary["worst"]
    base, head = summary.get("base", {}), summary.get("head", {})
    verdict_text = "pass" if summary["pass"] else f"{len(summary['changed'])} changed"
    fl = summary.get("flashes", {})
    what = (f"look diff {base.get('ref', '?')} -> {head.get('ref', '?')}: {summary['shots']} shots, "
            f"{verdict_text}; worst SSIM {w['ssim']:.4f}, mean dE {w['de_mean']:.2f}, "
            f"p95 dE {w['de_p95']:.2f}; flashes {fl.get('base') or '-'} / {fl.get('head') or '-'}")
    now = dt.datetime.now()
    return (f"| {now:%Y-%m-%d} | {now:%H:%M:%S} | {head.get('sha', '?')[:14]} | look-diff | "
            f"{head.get('window_system', '-')} | `{(summary.get('label') or '').replace('|', '/')}` | "
            f"[summary.json]({rel_dir}/summary.json) {what} |")


def add_index_line(index, summary_path):
    with open(summary_path) as f:
        summary = json.load(f)
    root = os.path.dirname(os.path.abspath(index))
    rel = os.path.relpath(os.path.dirname(os.path.abspath(summary_path)), root)
    if not os.path.exists(index):
        with open(index, "w") as f:
            f.write("# OCW test output\n\n| Date | Time | Commit | Mode | Window system | "
                    "App arguments | Files |\n|---|---|---|---|---|---|---|\n")
    with open(index, "a") as f:
        f.write(index_line(summary, rel) + "\n")


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("compare", help="compare two rendered runs")
    c.add_argument("base")
    c.add_argument("head")
    c.add_argument("--out", required=True)
    c.add_argument("--shots", default=os.path.join(HERE, "look-shots.toml"),
                   help="the shot list (its [noise] thresholds)")
    c.add_argument("--mask", action="append", default=[], metavar="X0,Y0,X1,Y1",
                   help="leave this box out of every number (repeatable; HUD parts)")
    c.add_argument("--index", help="add a row to this index.md")
    c.add_argument("--label", default="", help="what is compared (for the summary and index)")
    s = sub.add_parser("stats", help="picture statistics of single pictures")
    s.add_argument("images", nargs="+")
    s.add_argument("--json")
    s.add_argument("--mask", action="append", default=[], metavar="X0,Y0,X1,Y1")
    i = sub.add_parser("index-line", help="add a summary's row to an index.md")
    i.add_argument("summary")
    i.add_argument("--index", required=True)
    a = ap.parse_args(argv)
    try:
        if a.cmd == "compare":
            return cmd_compare(a)
        if a.cmd == "stats":
            return cmd_stats(a)
        add_index_line(a.index, a.summary)
        return 0
    except (OSError, ValueError, subprocess.CalledProcessError) as e:
        print(f"look diff: {e}", file=sys.stderr)
        return 2
    except ImportError as e:
        print(f"look diff needs numpy (and Pillow or ffmpeg): {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
