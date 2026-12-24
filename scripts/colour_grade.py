#!/usr/bin/env python3
"""The colour reference test (spec 11.4.5; realism plan C1a).

The user graded pictures of the game the way it should look. Those edits are
the target: tests/colour-reference/NAME.jpg (sRGB, no metadata), each with
the scene that renders the same picture today in
scripts/colour-reference-scenes.toml. This script renders the scenes, lines
every render up with its edit and measures how far today's colours are away.

    colour_grade.py list                        the scenes and their targets
    colour_grade.py render --out DIR [--only GLOB,...] [--x11] [--materials] [--hdr]
                                                render the scenes (a GPU build machine);
                                                --materials: with the material library also
                                                where the graded picture had none;
                                                --hdr: also the light before the tonemapper
                                                (DIR/hdr/NAME.ocwhdr, for colour_fit.py);
                                                --cmd LINE: a console command for every shot
    colour_grade.py grade DIR [--before DIR] [--out DIR] [--only GLOB,...]
                                                measure the renders of DIR against the edits
    colour_grade.py stats PICTURE|DIR... [--json FILE]
                                                the same statistics without a target (e.g.
                                                a run of the look suite, spec 11.4 *Look suite*)
    colour_grade.py import EDIT NAME [--original FRAME]
                                                a graded picture → tests/colour-reference/NAME.jpg
                                                and the lines for its scene
                                                (FRAME: a whole frame of the scene)
    colour_grade.py index-line DIR --index FILE (no numpy needed)

`make test-colour` (scripts/test-colour.sh) does render and grade on a build
machine and brings the report back. numpy and Pillow do the pixel work: run
it on a build machine or through scripts/capped.sh.

**As a function** (the grade fitter, plan C2a):

    from colour_grade import score
    r = score(render, target)          # two H x W x 3 sRGB arrays of one size,
    r["score"]                         # float 0 - 1 or uint8; 0 = identical

`mask` (H x W, True = counts) leaves pixels out; `aligned_pair` gives both
arrays and the mask of a scene, lined up and ready for `score`.

**What is measured.** Both pictures are averaged in linear light into cells
(the long edge about 640 cells), so a snowflake or a leaf a pixel further on
is no colour difference; masked cells (the HUD the user graded too, the
build label) count nowhere. Then, in CIELAB (D65):

- `de2000`: Delta E 2000 cell by cell, mean and 90th percentile,
- `render`, `target`: the picture statistics of each (names as in
  look_diff.py): mean L*, L* std, 5 - 95 % spread, black and white point (L*
  at 0.5 % / 99.5 %), mean chroma and chroma by the picture's own L* band
  (shadows < 33, mids, highlights > 66), a* and b* of the nearly grey cells,
- `sectors`: chroma, L* and hue of reds, skin, greens, sky and purples, the
  cells chosen in the target, so every run compares the same ones; `hue_shift`
  is what the render's hue still needs to reach the target,
- `stats_distance`: the mean of the absolute differences of those picture
  statistics (all in L* / a* / b* units); it needs no alignment,
- `score` = 0.75 x mean Delta E 2000 + 0.25 x `stats_distance`. Delta E alone
  would reward a flat, grey picture where a render does not line up to the
  pixel; the statistics alone would not see which surface has which colour.
"""

from __future__ import annotations

import argparse
import datetime as dt
import fnmatch
import io
import json
import math
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCENES = ROOT / "scripts/colour-reference-scenes.toml"
REFERENCES = ROOT / "tests/colour-reference"
RENDER = ROOT / "scripts/render-scenes.sh"

# The cells' long edge, about.
CELLS = 640
# Weight of the cell by cell colour difference in the score, the rest is the
# picture statistics' distance.
W_DELTA_E = 0.75
# The statistics in `stats_distance`.
DISTANCE_KEYS = ("mean_L", "L_std", "black_point", "white_point", "chroma_shadows", "chroma_mids",
                 "chroma_highlights", "neutral_a", "neutral_b")
# A band or a neutral mean over fewer cells than this share is noise: None.
MIN_SHARE = 0.002
# Chroma below which a cell counts as neutral.
NEUTRAL_C = 6.0
# Below this `likeness` a render does not show its edit's picture: its cell by
# cell numbers mean nothing (`aligned` false, left out of the mean). Measured
# on the first seven edits: the right render reaches at least 0.84, another
# scene's at most 0.57.
MIN_LIKENESS = 0.7
# A reference picture's longest edge (`import`).
REFERENCE_EDGE = 1920
# Drawn into every capture (pixels from the right and the top / bottom): the
# time stamp and the build label.
STAMP = (260, 48)
LABEL = (220, 22)


def np_():
    import numpy  # noqa: PLC0415 - only the pixel work needs it

    return numpy


# --- colour ------------------------------------------------------------------

# Linear RGB -> XYZ (D65).
_SRGB = ((0.4124564, 0.3575761, 0.1804375), (0.2126729, 0.7151522, 0.0721750),
         (0.0193339, 0.1191920, 0.9503041))
_P3 = ((0.4865709, 0.2656677, 0.1982173), (0.2289746, 0.6917385, 0.0792869),
       (0.0, 0.0451134, 1.0439444))
_WHITE = (0.95047, 1.0, 1.08883)


def decode(v):
    """The sRGB curve (Display P3 has the same) -> linear light."""
    np = np_()
    return np.where(v <= 0.04045, v / 12.92, ((np.maximum(v, 0.04045) + 0.055) / 1.055) ** 2.4)


def encode(v):
    """Linear light -> the sRGB curve, clipped to 0 - 1."""
    np = np_()
    v = np.clip(v, 0.0, 1.0)
    return np.where(v <= 0.0031308, v * 12.92, 1.055 * np.maximum(v, 0.0031308) ** (1 / 2.4) - 0.055)


def p3_to_linear_srgb(p3):
    """Display P3 (0 - 1, encoded) -> linear sRGB, not clipped: what sRGB
    cannot show is below 0 or above 1."""
    np = np_()
    m = np.linalg.inv(np.array(_SRGB)) @ np.array(_P3)
    return decode(np.asarray(p3, dtype=np.float64)) @ m.T


def linear_to_lab(lin):
    np = np_()
    t = lin @ np.array(_SRGB).T / np.array(_WHITE)
    f = np.where(t > 216 / 24389, np.cbrt(t), (24389 / 27 * t + 16) / 116)
    return np.stack([116 * f[..., 1] - 16, 500 * (f[..., 0] - f[..., 1]),
                     200 * (f[..., 1] - f[..., 2])], axis=-1)


def ciede2000(lab1, lab2):
    """Delta E 2000 (Sharma, Wu, Dalal 2005), kL = kC = kH = 1."""
    np = np_()
    L1, a1, b1 = lab1[..., 0], lab1[..., 1], lab1[..., 2]
    L2, a2, b2 = lab2[..., 0], lab2[..., 1], lab2[..., 2]
    cm = (np.hypot(a1, b1) + np.hypot(a2, b2)) / 2
    g = 0.5 * (1 - np.sqrt(cm ** 7 / (cm ** 7 + 25.0 ** 7)))
    a1p, a2p = (1 + g) * a1, (1 + g) * a2
    c1, c2 = np.hypot(a1p, b1), np.hypot(a2p, b2)
    h1 = np.degrees(np.arctan2(b1, a1p)) % 360
    h2 = np.degrees(np.arctan2(b2, a2p)) % 360
    grey = c1 * c2 == 0
    dh = h2 - h1
    dh = np.where(dh > 180, dh - 360, np.where(dh < -180, dh + 360, dh))
    dh = np.where(grey, 0.0, dh)
    d_l, d_c = L2 - L1, c2 - c1
    d_h = 2 * np.sqrt(c1 * c2) * np.sin(np.radians(dh) / 2)
    lm, cmp = (L1 + L2) / 2, (c1 + c2) / 2
    hs = h1 + h2
    hm = np.where(np.abs(h1 - h2) > 180, np.where(hs < 360, (hs + 360) / 2, (hs - 360) / 2), hs / 2)
    hm = np.where(grey, hs, hm)
    t = (1 - 0.17 * np.cos(np.radians(hm - 30)) + 0.24 * np.cos(np.radians(2 * hm))
         + 0.32 * np.cos(np.radians(3 * hm + 6)) - 0.20 * np.cos(np.radians(4 * hm - 63)))
    r_c = 2 * np.sqrt(cmp ** 7 / (cmp ** 7 + 25.0 ** 7))
    s_l = 1 + 0.015 * (lm - 50) ** 2 / np.sqrt(20 + (lm - 50) ** 2)
    s_c, s_h = 1 + 0.045 * cmp, 1 + 0.015 * cmp * t
    r_t = -np.sin(np.radians(60 * np.exp(-(((hm - 275) / 25) ** 2)))) * r_c
    return np.sqrt(np.maximum(0.0, (d_l / s_l) ** 2 + (d_c / s_c) ** 2 + (d_h / s_h) ** 2
                              + r_t * (d_c / s_c) * (d_h / s_h)))


# --- the measurement -----------------------------------------------------------

def _float(img):
    np = np_()
    a = np.asarray(img)
    return a.astype(np.float64) / 255.0 if a.dtype == np.uint8 else a.astype(np.float64)


def _cells(img, mask=None):
    """The Lab colours of the picture's cells (N x 3, averaged in linear
    light) and which of them count (no masked pixel in them)."""
    np = np_()
    h, w = img.shape[:2]
    f = max(1, round(max(h, w) / CELLS))
    h2, w2 = h // f, w // f
    lin = decode(_float(img)[: h2 * f, : w2 * f])
    lab = linear_to_lab(lin.reshape(h2, f, w2, f, 3).mean(axis=(1, 3))).reshape(-1, 3)
    if mask is None:
        return lab, np.ones(len(lab), dtype=bool)
    m = np.asarray(mask, dtype=bool)
    if m.shape != (h, w):
        raise ValueError(f"the mask is {m.shape[1]}x{m.shape[0]}, the picture {w}x{h}")
    return lab, m[: h2 * f, : w2 * f].reshape(h2, f, w2, f).all(axis=(1, 3)).reshape(-1)


def _r(v, n=3):
    return None if v is None or math.isnan(v) else round(float(v), n)


def _lab_stats(lab):
    np = np_()
    L, a, b = lab[:, 0], lab[:, 1], lab[:, 2]
    C = np.hypot(a, b)
    p = np.percentile(L, [0.5, 5, 95, 99.5])
    least = max(1, MIN_SHARE * len(L))

    def mean(values, sel):
        return float(values[sel].mean()) if sel.sum() >= least else None

    grey = C < NEUTRAL_C
    out = {
        "mean_L": L.mean(), "L_std": L.std(), "L_p5": p[1], "L_p95": p[2], "L_spread": p[2] - p[1],
        "black_point": p[0], "white_point": p[3], "mean_chroma": C.mean(),
        "chroma_shadows": mean(C, L < 33), "chroma_mids": mean(C, (L >= 33) & (L <= 66)),
        "chroma_highlights": mean(C, L > 66),
        "neutral_a": mean(a, grey), "neutral_b": mean(b, grey),
    }
    return {k: _r(v) for k, v in out.items()}


def picture_stats(img, mask=None):
    """The statistics of one sRGB picture (H x W x 3) without a target."""
    lab, counts = _cells(img, mask)
    if not counts.any():
        raise ValueError("the mask leaves nothing of the picture")
    return _lab_stats(lab[counts])


def _sectors(target, render):
    """Chroma, L* and hue by colour, the cells chosen in the target."""
    np = np_()
    L, C = target[:, 0], np.hypot(target[:, 1], target[:, 2])
    h = np.degrees(np.arctan2(target[:, 2], target[:, 1])) % 360
    which = {
        "reds": (C > 40) & ((h < 45) | (h > 350)),
        "skin": (C > 12) & (C < 45) & (h > 40) & (h < 80) & (L > 35) & (L < 80),
        "greens": (C > 10) & (h > 95) & (h < 170),
        "sky": (C > 8) & (h > 215) & (h < 290) & (L > 55),
        "purples": (C > 20) & (h > 290) & (h < 350),
    }
    out = {}
    for name, sel in which.items():
        if sel.sum() < max(20, 0.0005 * len(L)):
            continue
        r, t = render[sel].mean(axis=0), target[sel].mean(axis=0)
        hue = lambda v: math.degrees(math.atan2(v[2], v[1])) % 360  # noqa: E731
        cr = float(np.hypot(render[sel][:, 1], render[sel][:, 2]).mean())
        out[name] = {
            "share": _r(sel.mean(), 4), "L_render": _r(r[0], 2), "L_target": _r(t[0], 2),
            "chroma_render": _r(cr, 2), "chroma_target": _r(float(C[sel].mean()), 2),
            "hue_render": _r(hue(r), 1), "hue_target": _r(hue(t), 1),
            # The hue of a grey is noise.
            "hue_shift": _r((hue(t) - hue(r) + 180) % 360 - 180, 1) if cr > 4 else None,
        }
    return out


def score(render, target, mask=None):
    """How far `render` is from `target`: two sRGB pictures of one size
    (H x W x 3, float 0 - 1 or uint8), lined up; `mask` True = counts.
    Returns the numbers of the module's text; `["score"]` is the distance,
    0 for identical pictures."""
    np = np_()
    render, target = np.asarray(render), np.asarray(target)
    if render.shape != target.shape:
        raise ValueError(f"sizes differ: {render.shape} and {target.shape}")
    r, counts = _cells(render, mask)
    t, _ = _cells(target)
    if not counts.any():
        raise ValueError("the mask leaves nothing of the picture")
    r, t = r[counts], t[counts]
    de = ciede2000(r, t)
    rs, ts = _lab_stats(r), _lab_stats(t)
    # A band only one picture has (blacks where the render has none) is left
    # out here: the black point and Delta E see it.
    delta = {k: _r(ts[k] - rs[k]) for k in ts if rs[k] is not None and ts[k] is not None}
    dist = float(np.mean([abs(delta[k]) for k in DISTANCE_KEYS if k in delta]))
    mean = float(de.mean())
    return {
        "score": _r(W_DELTA_E * mean + (1 - W_DELTA_E) * dist),
        "de2000": {"mean": _r(mean), "p90": _r(np.percentile(de, 90))},
        "stats_distance": _r(dist),
        "render": rs, "target": ts, "to_target": delta,
        "sectors": _sectors(t, r),
        "cells": int(counts.sum()),
    }


# --- lining up -------------------------------------------------------------------

def _grey(img, size=None):
    np = np_()
    from PIL import Image  # noqa: PLC0415

    im = Image.fromarray(img).convert("L")
    if size:
        im = im.resize(size, Image.BILINEAR)
    return np.asarray(im, dtype=np.float32)


def _correlate(frame, patch, xs, ys):
    """The best place of `patch` in `frame` among the corners xs x ys: its
    normalised cross-correlation and the corner."""
    np = np_()
    th, tw = patch.shape
    p = patch - patch.mean()
    p /= math.sqrt(float((p * p).sum())) + 1e-6
    best = (-2.0, 0, 0)
    for y in ys:
        for x in xs:
            if x < 0 or y < 0 or y + th > frame.shape[0] or x + tw > frame.shape[1]:
                continue
            w = frame[y:y + th, x:x + tw]
            d = w - w.mean()
            c = float((d * p).sum()) / (math.sqrt(float((d * d).sum())) + 1e-6)
            if c > best[0]:
                best = (c, x, y)
    return best


def align(frame, target, box=None):
    """Where the picture `target` (uint8 RGB) lies in `frame`: the crop box
    in shares of the frame (x0, y0, x1, y1) and the correlation there. With
    `box` the search stays near it (a render of the same scene), without one
    every place and scale is tried (a new edit's original)."""
    fh, fw = frame.shape[:2]
    th, tw = target.shape[:2]

    def at(res, pw, xs_of, ys_of, best):
        """Tries the crop `pw` pixels wide in the frame at `res` pixels."""
        g = grey[res]
        ph = round(pw / res * fw * th / tw / fh * g.shape[0])
        if pw < 4 or ph < 4 or pw > g.shape[1] or ph > g.shape[0]:
            return best
        c, x, y = _correlate(g, _grey(target, (pw, ph)), xs_of(g.shape[1] - pw), ys_of(g.shape[0] - ph))
        found = (c, (x / g.shape[1], y / g.shape[0], (x + pw) / g.shape[1], (y + ph) / g.shape[0]))
        return max(best, found)

    widths = [r for r in (96, 240, 480, 960) if r <= fw] or [fw]
    grey = {r: _grey(frame, (r, max(4, round(fh * r / fw)))) for r in widths}
    best = (-2.0, tuple(box) if box else None)
    if box is None:
        # From the widest crop of the target's shape that fits down to a fifth.
        r = widths[0]
        fit = min(r, math.floor(r * fh * tw / th / fw))
        for pw in range(max(4, fit // 5), fit + 1):
            best = at(r, pw, lambda n: range(n + 1), lambda n: range(n + 1), best)
        if best[1] is None:
            raise ValueError("the picture does not fit into the frame")
    # Closer and closer: a few pixels in width and place at each size.
    for r in widths[1:] or widths:
        x0, y0, x1, y1 = best[1]
        best = (-2.0, best[1])
        for pw in range(round((x1 - x0) * r) - 4, round((x1 - x0) * r) + 5):
            # The width changes about the centre.
            gx = round((x0 + x1) / 2 * r - pw / 2)
            gy = round((y0 + y1) / 2 * grey[r].shape[0] - pw * fw * th / tw / fh * grey[r].shape[0] / r / 2)
            best = at(r, pw, lambda n, g=gx: range(max(0, min(g, n) - 5), min(n, g + 5) + 1),
                      lambda n, g=gy: range(max(0, min(g, n) - 5), min(n, g + 5) + 1), best)
    return best[1], best[0]


def overlay_boxes(w, h):
    """The capture's own drawings in a w x h frame, as shares."""
    return [((w - STAMP[0]) / w, 0.0, 1.0, STAMP[1] / h), ((w - LABEL[0]) / w, 1 - LABEL[1] / h, 1.0, 1.0)]


def _mask(shape, boxes):
    np = np_()
    h, w = shape[:2]
    m = np.ones((h, w), dtype=bool)
    for x0, y0, x1, y1 in boxes:
        m[max(0, math.floor(y0 * h)):max(0, math.ceil(y1 * h)),
          max(0, math.floor(x0 * w)):max(0, math.ceil(x1 * w))] = False
    return m


def aligned_pair(frame, target, reference=None, search=True):
    """A render (the whole frame) cut and scaled to its edit: `(render,
    target, mask, box, ncc)`, the first three ready for `score`. The
    scene's `reference` gives the edit's crop and its HUD boxes; without
    `search` that crop is taken as it is (ncc None): the same scene drawn
    with other surfaces, where the correlation has nothing to hold on to."""
    np = np_()
    from PIL import Image  # noqa: PLC0415

    reference = reference or {}
    crop = tuple(reference.get("crop", (0.0, 0.0, 1.0, 1.0)))
    box, ncc = align(frame, target, crop) if search else (crop, None)
    h, w = target.shape[:2]
    fh, fw = frame.shape[:2]
    px = (box[0] * fw, box[1] * fh, min(fw, box[2] * fw), min(fh, box[3] * fh))
    cut = np.asarray(Image.fromarray(frame).resize((w, h), Image.LANCZOS, box=px))
    bw, bh = box[2] - box[0], box[3] - box[1]
    own = [((x0 - box[0]) / bw, (y0 - box[1]) / bh, (x1 - box[0]) / bw, (y1 - box[1]) / bh)
           for x0, y0, x1, y1 in overlay_boxes(fw, fh)]
    return cut, target, _mask(target.shape, [*reference.get("hud", []), *own]), box, ncc


def likeness(render, target):
    """How surely two lined-up pictures show the same view, about 0 .. 1: the
    correlation block by block (6 x 6), each block free to move by 2 % of the
    long edge, the blocks with more structure weighing more. A rider who is a
    frame further on moves against the background: one correlation over the
    whole picture falls by 0.1 for that (`ncc`), this one hardly."""
    np = np_()
    k = 240 / max(target.shape[:2])
    w, h = round(target.shape[1] * k), round(target.shape[0] * k)
    a, b, reach = _grey(render, (w, h)), _grey(target, (w, h)), 5
    total = weight = 0.0
    for ys in np.array_split(np.arange(h), 6):
        for xs in np.array_split(np.arange(w), 6):
            block = b[ys[0]:ys[-1] + 1, xs[0]:xs[-1] + 1]
            dev = float(np.sqrt(((block - block.mean()) ** 2).sum()))
            if dev < 1e-3:
                continue
            c, _, _ = _correlate(a, block, range(max(0, xs[0] - reach), min(w - len(xs), xs[0] + reach) + 1),
                                 range(max(0, ys[0] - reach), min(h - len(ys), ys[0] + reach) + 1))
            total += c * dev
            weight += dev
    return total / weight if weight else 0.0


# --- pictures ----------------------------------------------------------------------

def load_picture(path):
    """A picture as sRGB uint8 (H x W x 3); Display P3 is converted, any
    other colour profile refused."""
    np = np_()
    from PIL import Image, ImageCms  # noqa: PLC0415

    with Image.open(path) as im:
        icc = im.info.get("icc_profile")
        a = np.asarray(im.convert("RGB"), dtype=np.uint8)
    if not icc:
        return a
    name = ImageCms.getProfileDescription(ImageCms.ImageCmsProfile(io.BytesIO(icc))).strip()
    if "sRGB" in name:
        return a
    if "Display P3" not in name:
        raise ValueError(f"{path}: colour profile {name!r} (only sRGB and Display P3 are known)")
    return (encode(p3_to_linear_srgb(a / 255.0)) * 255 + 0.5).astype(np.uint8)


def save_picture(path, img, quality=92):
    """Writes an sRGB picture afresh: the pixels and nothing else."""
    from PIL import Image  # noqa: PLC0415

    kw = {"quality": quality, "subsampling": 0, "optimize": True} if str(path).endswith(".jpg") else {}
    Image.fromarray(img).save(path, **kw)


def jpeg_metadata(data):
    """The segments of a JPEG file that hold more than its pixels (EXIF, XMP,
    colour profiles, IPTC, comments, a thumbnail, bytes after the end), by
    name; `[]` for a clean file. Raises for a file that is no JPEG."""
    if data[:2] != b"\xff\xd8":
        lfs = " (a Git LFS pointer: run `git lfs pull`)" if data.startswith(b"version https://git-lfs") else ""
        raise ValueError(f"not a JPEG file{lfs}")
    found, at = [], 2
    while at + 2 <= len(data):
        if data[at] != 0xFF:
            found.append(f"stray byte at {at}")
            break
        kind = data[at + 1]
        if kind == 0xD9:
            at += 2
            break
        n = int.from_bytes(data[at + 2:at + 4], "big")
        body = data[at + 4:at + 2 + n]
        if kind == 0xE0:
            # The JFIF header: 14 bytes, no thumbnail.
            if not (body.startswith(b"JFIF\0") and len(body) == 14 and body[12:14] == b"\0\0"):
                found.append("APP0")
        elif 0xE1 <= kind <= 0xEF:
            found.append(f"APP{kind - 0xE0}")
        elif kind == 0xFE:
            found.append("COM")
        at += 2 + n
        if kind == 0xDA:
            # The pixels: until a marker that is neither stuffing nor a restart.
            while at + 1 < len(data) and not (
                    data[at] == 0xFF and data[at + 1] != 0 and not 0xD0 <= data[at + 1] <= 0xD7):
                at += 1
    if at != len(data):
        found.append(f"{len(data) - at} bytes after the end")
    return found


# --- the scenes ------------------------------------------------------------------------

def load_scenes(path=SCENES, only=()):
    """The scene file's entries; `reference` is the edit (missing: no target
    yet, only the statistics)."""
    import tomllib  # noqa: PLC0415 - Python 3.11+

    with open(path, "rb") as f:
        scenes = tomllib.load(f).get("scene", [])
    pats = [p for o in only for p in o.split(",") if p]
    return [s for s in scenes if not pats or any(fnmatch.fnmatch(s["name"], p) for p in pats)]


def find_picture(folder, name):
    """A run's picture of a scene, the lossless one first."""
    return next((p for e in (".png", ".jpg") if (p := Path(folder) / f"{name}{e}").is_file()), None)


# --- commands ----------------------------------------------------------------------------

def _head():
    if os.environ.get("OCW_BUILD_ID"):
        return os.environ["OCW_BUILD_ID"]
    r = subprocess.run(["git", "rev-parse", "--short=9", "HEAD"], cwd=ROOT, capture_output=True, text=True)
    return r.stdout.strip() or "unknown"


def cmd_list(a):
    for s in load_scenes(a.scenes, a.only):
        ref = s.get("reference")
        print(f"{s['name']:<18} {ref['image'] if ref else 'no target yet':<44} {s['description']}")
    return 0


def cmd_render(a):
    out = Path(a.out).resolve()
    out.mkdir(parents=True, exist_ok=True)
    cache = Path(os.environ.get("OCW_LOOK_CACHE", Path.home() / ".cache/ocw-look/worlds"))
    cache.mkdir(parents=True, exist_ok=True)
    env = {"OCW_PROFILE": "release", **os.environ, "OCW_FPS": "0", "OCW_TEST_OUTPUT": "off",
           "OCW_AUDIO": "off", "OCW_CAPTURE_PNG": "1", "OCW_FLASH_CHECK": "off",
           "OCW_SCENES_WORLD_CACHE": str(cache)}
    if a.materials:
        env["OCW_SCENES_MATERIALS"] = "on"
    if a.hdr:
        env["OCW_SCENES_HDR"] = "1"
    if a.lines:
        env["OCW_SCENES_CMDS"] = "\n".join(a.lines)
    cmd = [str(RENDER), "--scenes", str(Path(a.scenes).resolve()), "--out", str(out)]
    for o in a.only:
        cmd += ["--only", o]
    rc = subprocess.run(cmd + (["--x11"] if a.x11 else []), cwd=ROOT, env=env).returncode
    # A still is the last frame of a one-frame capture: its video is no result.
    for s in load_scenes(a.scenes, a.only):
        (out / f"{s['name']}.mp4").unlink(missing_ok=True)
    (out / "run.json").write_text(json.dumps({
        "sha": _head(), "machine": os.environ.get("OCW_COLOUR_MACHINE", ""), "materials": a.materials,
        "rendered": dt.datetime.now().isoformat(timespec="seconds"), "exit": rc}, indent=1) + "\n")
    return rc


def joined(pictures, height=720):
    """The pictures side by side, a white line between."""
    np = np_()
    from PIL import Image  # noqa: PLC0415

    parts = []
    for p in pictures:
        h, w = p.shape[:2]
        k = min(1.0, height / h)
        if parts:
            parts.append(np.full((parts[0].shape[0], 8, 3), 255, np.uint8))
        parts.append(np.asarray(Image.fromarray(p).resize((round(w * k), round(h * k)), Image.LANCZOS)))
    return np.concatenate(parts, axis=1)


def grade_scene(scene, folder, out, before=None, search=True):
    """The numbers of one scene's render; its pictures go to `out`."""
    np = np_()
    name = scene["name"]
    path = find_picture(folder, name)
    if path is None:
        return {"error": "no render"}
    frame = load_picture(path)
    ref = scene.get("reference")
    if not ref:
        return {"no_target": True, "render": picture_stats(frame, _mask(frame.shape, overlay_boxes(*frame.shape[1::-1])))}
    target = load_picture(ROOT / ref["image"])
    render, target, mask, box, ncc = aligned_pair(frame, target, ref, search)
    # Without a search the surfaces differ on purpose: nothing to hold on to.
    like = likeness(render, target) if search else None
    r = {"aligned": like is None or like >= MIN_LIKENESS, "likeness": _r(like, 4), "ncc": _r(ncc, 4), "crop": [_r(v, 4) for v in box],
         **score(render, target, mask)}
    pictures = [("after", render), ("target", target)]
    old = find_picture(before, name) if before else None
    if old:
        was, _, was_mask, _, was_ncc = aligned_pair(load_picture(old), target, ref)
        b = score(was, target, was_mask)
        was_like = likeness(was, target)
        r["before"] = {"aligned": was_like >= MIN_LIKENESS, "likeness": _r(was_like, 4), "ncc": _r(was_ncc, 4),
                       **{k: b[k] for k in ("score", "de2000", "stats_distance", "render")}}
        pictures.insert(0, ("before", was))
    for kind, img in pictures:
        save_picture(out / f"{name}-{kind}.jpg", np.asarray(img))
    save_picture(out / f"{name}-{'triptych' if old else 'pair'}.jpg", joined([p for _, p in pictures]))
    return r


def summary(shots):
    """The means over the shots that line up with their edit."""
    good = [s for s in shots.values() if s.get("aligned")]
    if not good:
        return {"shots": 0}
    mean = lambda f, of=good: _r(sum(f(s) for s in of) / len(of))  # noqa: E731
    out = {"shots": len(good), "score": mean(lambda s: s["score"]),
           "de2000_mean": mean(lambda s: s["de2000"]["mean"]), "de2000_p90": mean(lambda s: s["de2000"]["p90"]),
           "stats_distance": mean(lambda s: s["stats_distance"])}
    # Before and after over the same shots only.
    both = [s for s in good if s.get("before", {}).get("aligned")]
    if both:
        out["with_before"] = {"shots": len(both), "score": mean(lambda s: s["score"], both),
                              "score_before": mean(lambda s: s["before"]["score"], both),
                              "de2000_mean": mean(lambda s: s["de2000"]["mean"], both),
                              "de2000_mean_before": mean(lambda s: s["before"]["de2000"]["mean"], both)}
    return out


def table(shots):
    row = "{:<18} {:>6} {:>7} {:>6} {:>6}  {:>13} {:>13} {:>13} {:>13}".format
    lines = [row("shot", "like", "score", "dE", "p90", "mean L*", "chroma", "black", "white")]
    for name, s in shots.items():
        if "score" not in s:
            lines.append(f"{name:<18} {s.get('error') or 'no target yet: statistics only'}")
            continue
        two = lambda k: f"{s['render'][k]:.1f} > {s['target'][k]:.1f}"  # noqa: E731
        lines.append(row(name, "-" if s["likeness"] is None else f"{s['likeness']:.3f}", f"{s['score']:.2f}", f"{s['de2000']['mean']:.2f}",
                         f"{s['de2000']['p90']:.2f}", two("mean_L"), two("mean_chroma"),
                         two("black_point"), two("white_point"))
                     + ("" if s["aligned"] else "  NOT ALIGNED"))
    return "\n".join(lines)


def cmd_grade(a):
    out = Path(a.out or Path(a.dir) / "grade")
    out.mkdir(parents=True, exist_ok=True)
    run = {}
    if (Path(a.dir) / "run.json").is_file():
        run = json.loads((Path(a.dir) / "run.json").read_text())
    shots = {s["name"]: grade_scene(s, a.dir, out, a.before, search=not run.get("materials"))
             for s in load_scenes(a.scenes, a.only)}
    report = {"format": 1, "label": a.label, **run, "mean": summary(shots), "shots": shots}
    (out / "colour.json").write_text(json.dumps(report, indent=1) + "\n")
    print(table(shots))
    m = report["mean"]
    if m["shots"]:
        print(f"mean over {m['shots']}: score {m['score']:.2f}, dE2000 {m['de2000_mean']:.2f}"
              f" (p90 {m['de2000_p90']:.2f}), statistics {m['stats_distance']:.2f}")
    print(out / "colour.json")
    bad = [n for n, s in shots.items() if "error" in s or s.get("aligned") is False]
    if bad:
        print(f"no render, or not lined up with the edit: {', '.join(bad)}", file=sys.stderr)
    return 1 if bad else 0


def cmd_stats(a):
    files = []
    for p in map(Path, a.pictures):
        # One picture per shot of a folder: the lossless one where there is one.
        files += [find_picture(p, n) for n in sorted({f.stem for f in p.iterdir() if f.suffix in (".png", ".jpg")})] \
            if p.is_dir() else [p]
    out = {}
    for f in files:
        img = load_picture(f)
        out[f.stem] = picture_stats(img, _mask(img.shape, overlay_boxes(*img.shape[1::-1])))
        s = out[f.stem]
        print(f"{f.stem:<24} L* {s['mean_L']:5.1f} ± {s['L_std']:4.1f}  black {s['black_point']:4.1f}"
              f"  white {s['white_point']:5.1f}  chroma {s['mean_chroma']:4.1f}")
    if a.json:
        Path(a.json).write_text(json.dumps({"format": 1, "shots": out}, indent=1) + "\n")
    return 0


def cmd_import(a):
    np = np_()
    from PIL import Image  # noqa: PLC0415

    if not re.fullmatch(r"[a-z0-9]+(-[a-z0-9]+)*", a.name):
        sys.exit("the name is the scene's: lower case words with dashes")
    img = load_picture(a.edit)
    crop, ncc = (align(load_picture(a.original), img) if a.original else (None, None))
    k = REFERENCE_EDGE / max(img.shape[:2])
    if k < 1:
        img = np.asarray(Image.fromarray(img).resize((round(img.shape[1] * k), round(img.shape[0] * k)), Image.LANCZOS))
    path = Path(a.folder) / f"{a.name}.jpg"
    save_picture(path, img)
    left = jpeg_metadata(path.read_bytes())
    if left:
        path.unlink()
        sys.exit(f"the new file still held {left}")
    print(f"# {path} ({img.shape[1]}x{img.shape[0]}, no metadata); in the scene {a.name!r}:")
    print(f'[scene.reference]\nimage = "tests/colour-reference/{a.name}.jpg"')
    if crop:
        print(f"crop = [{', '.join(f'{v:.4f}' for v in crop)}]  # correlation {ncc:.3f}")
    return 0


def cmd_index_line(a):
    rep = json.loads((Path(a.dir) / "grade/colour.json").read_text())
    m = rep["mean"]
    textures = " with the ground and wall textures" if rep.get("materials") else ""
    line = (f"- {dt.date.today().isoformat()} {rep.get('machine') or 'a build machine'}, colour reference"
            f" ({rep.get('label') or rep.get('sha', '')}): `{os.path.relpath(a.dir, Path(a.index).parent)}/grade/` –"
            f" today's renders{textures} beside the user's graded pictures ({', '.join(rep['shots'])})")
    if m["shots"]:
        line += f"; score {m['score']:.2f}, mean dE2000 {m['de2000_mean']:.2f} over {m['shots']} shots"
    with open(a.index, "a", encoding="utf-8") as f:
        f.write(line + "\n")
    return 0


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--scenes", default=str(SCENES), help="the scene file")
    sub = p.add_subparsers(dest="cmd", required=True)

    def cmd(name, fn, text, only=True):
        c = sub.add_parser(name, help=text)
        c.set_defaults(fn=fn)
        if only:
            c.add_argument("--only", action="append", default=[], metavar="GLOB,...")
        return c

    cmd("list", cmd_list, "the scenes and their targets")
    c = cmd("render", cmd_render, "render the scenes")
    c.add_argument("--out", required=True)
    c.add_argument("--x11", action="store_true", help="X11 (lavapipe) instead of Wayland")
    c.add_argument("--materials", action="store_true", help="with the material library in every shot")
    c.add_argument("--hdr", action="store_true",
                   help="also DIR/hdr/NAME.ocwhdr, the light before the tonemapper (for colour_fit.py)")
    c.add_argument("--cmd", action="append", default=[], metavar="LINE", dest="lines",
                   help="another console command for every shot, e.g. 'look.table FILE'")
    c = cmd("grade", cmd_grade, "measure a run against the edits")
    c.add_argument("dir")
    c.add_argument("--before", help="an earlier run (or a folder with NAME.png / .jpg)")
    c.add_argument("--out", help="default DIR/grade")
    c.add_argument("--label", default="")
    c = cmd("stats", cmd_stats, "the statistics of pictures without a target", only=False)
    c.add_argument("pictures", nargs="+")
    c.add_argument("--json")
    c = cmd("import", cmd_import, "a graded picture into the repository", only=False)
    c.add_argument("edit")
    c.add_argument("name")
    c.add_argument("--original", help="a whole frame of the scene (the picture that was graded, or a run's NAME.jpg): finds the crop")
    c.add_argument("--folder", default=str(REFERENCES))
    c = cmd("index-line", cmd_index_line, "the run's row in test-output/index.md", only=False)
    c.add_argument("dir")
    c.add_argument("--index", required=True)
    a = p.parse_args(argv)
    return a.fn(a)


if __name__ == "__main__":
    sys.exit(main())
