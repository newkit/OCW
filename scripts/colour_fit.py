#!/usr/bin/env python3
"""The grade fitter (spec 11.4.5 *Fitting the grade*; realism plan C2a): turns
the pictures the user graded by hand into one colour grade for the game.

It works on the light before the tonemapper (`shot.hdr` captures of the
reference shots, spec 11.4 *HDR capture*) and on the emulator of Bevy's
tonemapping pass (scripts/hdr_shot.py), so no picture is rendered again.

    colour_fit.py prepare --out DATA.npz [--originals DIR[=W]] [--flat RUN] RUN[=W]...
        The fitting samples of the reference shots, lined up with their edits:
        of each RUN (a folder of `colour_grade.py render --hdr`) and of the
        pictures the user graded (`original` of the scene, in DIR). W is the
        weight in the fit (default 1). --flat: the same shots without ground
        and wall textures; of RUN only surfaces that look alike there count.
    colour_fit.py fit DATA.npz --out DIR [--tonemapper T,...] [--key S,...]
            [--carrier table|grading,...] [--exposure free|one] [--loo] [--jobs N]
        One result file per combination, DIR/NAME.json, and the table of them.
    colour_fit.py evaluate RESULT.json... --run RUN [--out DIR] [--pictures]
        The score of the full pictures (colour_grade.score), and with
        --pictures per shot today | fitted | the edit.
    colour_fit.py finalists DIR
        The names of the best table per tonemapper and the best grading.
    colour_fit.py distance DATA.npz RESULT.json RESULT.json...
        How far looks are from the first one (Delta E 2000), per surface.
    colour_fit.py apply RESULT.json CAPTURE.ocwhdr... --out DIR [--strength S,...]
        The graded picture of any capture, beside today's.
    colour_fit.py check RESULT.json...
        Synthetic ramps (grey, skin, sky, leaves, asphalt, snow, ...) at five
        strengths: crushed blacks, clipped whites, hue breaks, banding.
    colour_fit.py bake RESULT.json OUT.ktx2 [--strength S]
        The graded table for Bevy's `BlenderFilmic` slot.
    colour_fit.py vivid RESULT.json --source RUN
        Writes the look into the game: "Vivid color mode" at 100 %.
    colour_fit.py test-table OUT.ktx2
        A table with a strong grade, for `make test-hdr-shot`.

**What teaches the grade.** An edit says what a colour should become only
where the picture shows the surface that was graded. The best teachers are
therefore the graded pictures themselves: every pixel has its edited one, and
the light before the tonemapper is found by inverting TonyMcMapface
(`light_from_picture`). Of today's textured renders the riders, trees, snow
and sky count; the ground and wall textures do not, because they put another
surface there (light grey asphalt where the edit has dark blue asphalt), and
a grade that "learns" this pair would darken every light grey.

The scenes' `areas` say where sky, trees, buildings, rider, road, ground and
snow are in the edit: each kind counts by `KIND_WEIGHT`, not by its size, and
`evaluate` reports the distance per kind. The most colourful small things
are a kind of their own (`vivid`), and there more colour than the edit has
counts `NEON` times as much as less.

**The two carriers.** `grading` (A) sets Bevy's `ColorGrading` fields, which
act before the tonemapper (all but `post_saturation`). `table` (B) puts the
tonemapper *and* a grade of the finished picture (`display_grade`) into the
64³ table Bevy samples for `Tonemapping::BlenderFilmic`: the grade costs the
GPU nothing, and works where Bevy tonemaps inside the mesh shaders too.

**What is fitted.** One colour part for all shots; the exposure is free per
shot (`free`: what a grade by scene could reach) or the same for all (`one`).
`--key` darkens the light by S stops in front of the tonemapper; the grade
brings the brightness back behind it (or not, that is what is compared). The
measure is `colour_grade`'s score, minimised by Gauss-Newton with
reweighting (the score is a mean of absolute distances) on samples of the
pictures. Restraints keep the grade usable for pictures nobody graded: the
grey curve's slope stays between `SLOPE`, every curve is smooth, and a
colour the edits do not show is left nearly alone.

**The strength** (setting "Vivid color mode"): 0 is today's picture exactly –
the caller then uses plain TonyMcMapface –, 1 the fitted one. The table
blends texel by texel in Oklab between today's table and the graded one;
`ColorGrading` blends its fields.

numpy and Pillow; runs on a build machine.
"""

from __future__ import annotations

import argparse
import copy
import json
import math
import os
import re
import sys
from pathlib import Path

os.environ.setdefault("OPENBLAS_NUM_THREADS", "1")
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import numpy as np  # noqa: E402

import colour_grade as cg  # noqa: E402
import hdr_shot  # noqa: E402

TONEMAPPERS = ("TonyMcMapface", "AgX", "KhronosPbrNeutral")
KEYS = (0.0, 0.5, 1.0, 1.5)
CARRIERS = ("table", "grading")
TODAY = "TonyMcMapface"
# The output's slope against today's picture, in L* per L*: flatter is
# crushed or washed out, steeper shows banding and noise.
SLOPE = (0.5, 1.9)
# The largest chroma gain (as a logarithm) of colours below L* 20 or so.
DARK_GAIN = 0.3

_luts = {}


def lut_of(kind):
    if kind not in _luts:
        name = hdr_shot.TONEMAPPERS[kind]
        _luts[kind] = hdr_shot.read_lut(hdr_shot.find_lut(name)) if name else None
    return _luts[kind]


def tonemapped(kind, rgb):
    return np.clip(hdr_shot.tonemap(kind, rgb.astype(np.float32), lut_of(kind)), 0, 1)


# --- Oklab -------------------------------------------------------------------------

_M1 = np.array([[0.4122214708, 0.5363325363, 0.0514459929], [0.2119034982, 0.6806995451, 0.1073969566],
                [0.0883024619, 0.2817188376, 0.6299787005]], np.float32)
_M2 = np.array([[0.2104542553, 0.7936177850, -0.0040720468], [1.9779984951, -2.4285922050, 0.4505937099],
                [0.0259040371, 0.7827717662, -0.8086757660]], np.float32)
_M1I = np.linalg.inv(_M1.astype(np.float64)).astype(np.float32)
_M2I = np.linalg.inv(_M2.astype(np.float64)).astype(np.float32)


def to_oklab(rgb):
    return np.cbrt(rgb @ _M1.T) @ _M2.T


def from_oklab(lab):
    v = lab @ _M2I.T
    return v * v * v @ _M1I.T


def _build_gamut(nl=129, nh=360):
    """The largest Oklab chroma sRGB can show, by lightness and hue."""
    L = np.linspace(0, 1, nl, dtype=np.float32)[:, None]
    h = np.arange(nh, dtype=np.float32) * np.float32(2 * np.pi / nh)
    lo, hi = np.zeros((nl, nh), np.float32), np.full((nl, nh), 0.4, np.float32)
    for _ in range(18):
        c = (lo + hi) / 2
        rgb = from_oklab(np.stack([np.broadcast_to(L, c.shape), c * np.cos(h), c * np.sin(h)], -1))
        inside = ((rgb >= -1e-5) & (rgb <= 1 + 1e-5)).all(-1)
        lo, hi = np.where(inside, c, lo), np.where(inside, hi, c)
    lo = np.maximum(lo, 1e-4)
    return np.concatenate([lo, lo[:, :1]], 1)


_gamut = None


def max_chroma(L, h):
    global _gamut
    if _gamut is None:
        _gamut = _build_gamut()
    nl, nh = _gamut.shape[0] - 1, _gamut.shape[1] - 1
    y = np.clip(L, 0, 1) * nl
    x = (h / np.float32(2 * np.pi) % 1) * nh
    i, j = np.minimum(y.astype(np.int32), nl - 1), np.minimum(x.astype(np.int32), nh - 1)
    v, u = y - i, x - j
    g = _gamut
    return (g[i, j] * (1 - u) + g[i, j + 1] * u) * (1 - v) + (g[i + 1, j] * (1 - u) + g[i + 1, j + 1] * u) * v


# --- curves -------------------------------------------------------------------------

def curve(xk, yk, x):
    """A smooth curve through the points (monotone cubic, Fritsch-Carlson: it
    never overshoots them); flat outside."""
    xk, yk = np.asarray(xk, np.float32), np.asarray(yk, np.float32)
    h = np.diff(xk)
    d = np.diff(yk) / h
    m = np.zeros_like(yk)
    same = d[1:] * d[:-1] > 0
    w1, w2 = 2 * h[1:] + h[:-1], h[1:] + 2 * h[:-1]
    m[1:-1][same] = (w1 + w2)[same] / (w1[same] / d[:-1][same] + w2[same] / d[1:][same])
    m[0], m[-1] = d[0], d[-1]
    x = np.clip(x, xk[0], xk[-1])
    i = np.clip(np.searchsorted(xk, x, side="right") - 1, 0, len(h) - 1)
    t = (x - xk[i]) / h[i]
    t2, t3 = t * t, t * t * t
    return ((2 * t3 - 3 * t2 + 1) * yk[i] + (t3 - 2 * t2 + t) * h[i] * m[i]
            + (3 * t2 - 2 * t3) * yk[i + 1] + (t3 - t2) * h[i] * m[i + 1])


def ring(values, h):
    """A smooth closed curve through values at equal hue steps (periodic
    cubic B-spline weights: it smooths, it cannot overshoot)."""
    v = np.asarray(values, np.float32)
    n = len(v)
    x = (h / np.float32(2 * np.pi) % 1) * n
    i = x.astype(np.int32)
    t = x - i
    a, b, c, d = v[(i - 1) % n], v[i % n], v[(i + 1) % n], v[(i + 2) % n]
    return ((1 - t) ** 3 * a + (3 * t ** 3 - 6 * t ** 2 + 4) * b
            + (-3 * t ** 3 + 3 * t ** 2 + 3 * t + 1) * c + t ** 3 * d) / 6


# --- carrier B: a grade of the finished picture ----------------------------------------

L_KNOTS = (0.0, 0.12, 0.22, 0.32, 0.42, 0.52, 0.62, 0.72, 0.82, 0.91, 1.0)
GAIN_L_KNOTS = (0.0, 0.25, 0.4, 0.55, 0.7, 0.82, 0.92, 1.0)
GAIN_C_KNOTS = (0.0, 0.03, 0.06, 0.1, 0.15, 0.22, 0.32)
SECTORS = 12
# Oklab chroma at which a hue counts half: a grey has none.
HUE_FROM = 0.02
# The share of the largest chroma from which colours are eased in.
KNEE = 0.8
# The largest chroma gain of blue-green to blue in the middle lightnesses
# (`free_of_cap`). The samples say more only because of one low-sun picture;
# hazy forest got a blue nobody asked for from it.
BLUE_CAP = 1.35
# The largest chroma gain of skin (`free_of_skin`), whose hue does not turn
# either: in the edits it gets about 1.2, and stays as red or gets redder.
# The hues around it (dry grass, wood, foliage) pull the curves further.
SKIN_CAP = 1.25


def neutral_display():
    return {"lightness": [0.0] * len(L_KNOTS), "gain_by_lightness": [0.0] * len(GAIN_L_KNOTS),
            "gain_by_chroma": [0.0] * len(GAIN_C_KNOTS), "gain_by_hue": [0.0] * SECTORS,
            "turn_by_hue": [0.0] * SECTORS, "tint": [0.0, 0.0], "blue_cap": BLUE_CAP,
            "skin_cap": SKIN_CAP}


def _fade(x, a, b):
    t = np.clip((x - np.float32(a)) / np.float32(b - a), 0, 1)
    return t * t * (3 - 2 * t)


def free_of_cap(L, h):
    """0 where `blue_cap` holds (blue-green to blue, Oklab hue 195 - 255, in
    the middle lightnesses: distant forest in haze), 1 where it does not (the
    bright sky, dark blues); soft in between."""
    deg = np.degrees(h) % 360
    return 1 - _fade(deg, 170, 195) * (1 - _fade(deg, 255, 280)) * _fade(L, 0.30, 0.42) * (1 - _fade(L, 0.66, 0.78))


def free_of_skin(C, h):
    """0 for skin of every tone in every light (Oklab hue 42 - 74, chroma up
    to 0.1), 1 for other hues, greys and strong orange; soft in between."""
    deg = np.degrees(h) % 360
    return 1 - (_fade(deg, 15, 42) * (1 - _fade(deg, 74, 98)) * _fade(C, 0.006, 0.03) * (1 - _fade(C, 0.1, 0.16)))


def display_grade(rgb, g):
    """The grade of a finished picture (linear sRGB 0 – 1), in Oklab:

    - lightness: L + a smooth curve (`lightness` at `L_KNOTS`),
    - chroma: × exp(`gain_by_lightness` + `gain_by_chroma` + `gain_by_hue`),
    - that gain is at most `blue_cap` where `free_of_cap` says so, and
      `skin_cap` where `free_of_skin` does,
    - hue: + `turn_by_hue` (radians, `SECTORS` steps from Oklab hue 0), not
      for skin,
    - tint: a and b shifted, nothing at black and white,
    - what sRGB cannot show loses chroma, not hue or lightness, eased in from
      `KNEE` of the largest chroma (never where the picture was there before)."""
    lab = to_oklab(np.clip(rgb, 0, 1).astype(np.float32))
    L, a, b = lab[..., 0], lab[..., 1], lab[..., 2]
    C = np.sqrt(a * a + b * b)
    h = np.arctan2(b, a)
    coloured = C * C / (C * C + np.float32(HUE_FROM ** 2))
    L2 = np.clip(L + curve(L_KNOTS, g["lightness"], L), 0, 1)
    gain = (curve(GAIN_L_KNOTS, g["gain_by_lightness"], L) + curve(GAIN_C_KNOTS, g["gain_by_chroma"], C)
            + ring(g["gain_by_hue"], h) * coloured)
    if g.get("blue_cap"):
        cap = np.float32(np.log(g["blue_cap"]))
        gain = np.where(gain > cap, cap + free_of_cap(L, h) * (gain - cap), gain)
    turn = ring(g["turn_by_hue"], h) * coloured
    if g.get("skin_cap"):
        cap, free = np.float32(np.log(g["skin_cap"])), free_of_skin(C, h)
        gain = np.where(gain > cap, cap + free * (gain - cap), gain)
        turn = turn * free
    h2 = h + turn
    C2 = C * np.exp(gain)
    tint = np.clip(4 * L2 * (1 - L2), 0, 1)
    a2 = C2 * np.cos(h2) + np.float32(g["tint"][0]) * tint
    b2 = C2 * np.sin(h2) + np.float32(g["tint"][1]) * tint
    C2 = np.sqrt(a2 * a2 + b2 * b2)
    top = max_chroma(L2, np.arctan2(b2, a2))
    t = C2 / top
    knee = np.clip(C / max_chroma(L, h), KNEE, 0.999)
    over = t > knee
    eased = np.where(over, knee + (1 - knee) * (1 - np.exp(np.minimum(knee - t, 0) / (1 - knee))), t)
    k = np.where(over, eased / np.maximum(t, 1e-6), 1)
    return np.clip(from_oklab(np.stack([L2, a2 * k, b2 * k], -1)), 0, 1)


# --- carrier A: Bevy's ColorGrading -------------------------------------------------------

def neutral_grading():
    return {"global": {"exposure": 0.0, "temperature": 0.0, "tint": 0.0, "hue": 0.0, "post_saturation": 1.0,
                       "midtones_range": [0.2, 0.7]},
            **{s: dict(hdr_shot.NEUTRAL) for s in hdr_shot.SECTIONS}}


# --- a look: tonemapper, key and carrier ----------------------------------------------------

def look(tonemapper=TODAY, key=0.0, carrier="table", grade=None, exposure=0.0):
    """`key`: stops the light is darkened by before everything; `exposure`:
    the one exposure on top (shared by all scenes)."""
    if grade is None:
        grade = neutral_display() if carrier == "table" else neutral_grading()
    return {"tonemapper": tonemapper, "key": key, "carrier": carrier, "exposure": exposure, "grade": grade}


def shown(lk, light, scene_ev=0.0):
    """The finished picture (linear 0 – 1) of linear light under a look at
    full strength."""
    x = light.astype(np.float32) * np.float32(2.0 ** (lk["exposure"] + scene_ev - lk["key"]))
    if lk["carrier"] == "table":
        return display_grade(tonemapped(lk["tonemapper"], x), lk["grade"])
    return np.clip(hdr_shot.tone_mapping(x, lk["grade"], lk["tonemapper"], lut_of(lk["tonemapper"])), 0, 1)


def blend_grading(grade, s):
    """`ColorGrading` at strength s: its fields between neutral and `grade`,
    factors by ratio."""
    out = neutral_grading()
    for k, v in grade["global"].items():
        n = out["global"][k]
        if k == "midtones_range":
            # Where a section begins does nothing while the sections are
            # neutral: it stays put, or the border would sweep over the picture.
            out["global"][k] = list(v)
        else:
            out["global"][k] = v ** s if k == "post_saturation" else n + s * (v - n)
    for sec in hdr_shot.SECTIONS:
        for k, v in grade[sec].items():
            out[sec][k] = s * v if k == "lift" else v ** s
    return out


def shown_weighted(lk, light, brightness, colour):
    """A table look with its brightness and its colour each at a strength of
    its own (`ocw_render::colour::table::Weights`: the night)."""
    a, b = to_oklab(tonemapped(TODAY, light)), to_oklab(shown(lk, light))
    return np.clip(from_oklab(a + np.array([brightness, colour, colour], np.float32) * (b - a)), 0, 1)


def shown_at(lk, light, strength=1.0, scene_ev=0.0):
    """The picture at a strength of "Vivid color mode" (0 today's, 1 full).
    The scene's exposure goes along with it."""
    if strength <= 0:
        return tonemapped(TODAY, light)
    if lk["carrier"] == "table":
        # What `bake` does per texel; the scene's exposure acts before the
        # table, on both ends of the blend.
        light = light.astype(np.float32) * np.float32(2.0 ** (strength * scene_ev))
        if strength >= 1:
            return shown(lk, light)
        a, b = to_oklab(tonemapped(TODAY, light)), to_oklab(shown(lk, light))
        return np.clip(from_oklab(a + np.float32(strength) * (b - a)), 0, 1)
    part = {**lk, "grade": blend_grading(lk["grade"], strength), "key": strength * lk["key"],
            "exposure": strength * lk["exposure"]}
    return shown(part, light, strength * scene_ev)


# --- the table --------------------------------------------------------------------------------

def table_light(n=64):
    """The light at the texels of the `BlenderFilmic` slot [b, g, r, 3]."""
    lo, hi = hdr_shot.FILMIC_EV
    v = np.float32(0.18) * np.exp2(np.linspace(lo, hi, n, dtype=np.float32))
    # The slot's darkest texel (2^-11 of mid-grey) takes everything below.
    v[0] = 0
    b, g, r = np.meshgrid(v, v, v, indexing="ij")
    return np.stack([r, g, b], -1)


def bake(lk, strength=1.0, n=64):
    """The table of a look (carrier B, or any other) at a strength."""
    return shown_at(lk, table_light(n), strength).astype(np.float32)


# --- pictures ------------------------------------------------------------------------------------

def light_of(path):
    """(header, light [H, W, 3] with the lost pixels patched, lost [H, W])."""
    header, rgba = hdr_shot.read(path)
    light = np.fmax(rgba[..., :3].astype(np.float32), 0)
    lost = ~np.isfinite(rgba[..., :3]).all(-1)
    if lost.any():
        light = patched(light, lost)
    return header, light, lost


def patched(light, lost):
    """The lost (NaN) pixels take the mean of their neighbours."""
    light, open_ = light.copy(), lost.copy()
    light[lost] = 0
    for _ in range(64):
        ys, xs = np.nonzero(open_)
        if not len(ys):
            break
        total, n = np.zeros((len(ys), 3), np.float32), np.zeros(len(ys), np.float32)
        for dy in (-1, 0, 1):
            for dx in (-1, 0, 1):
                y, x = np.clip(ys + dy, 0, lost.shape[0] - 1), np.clip(xs + dx, 0, lost.shape[1] - 1)
                ok = ~open_[y, x]
                total[ok] += light[y[ok], x[ok]]
                n += ok
        done = n > 0
        light[ys[done], xs[done]] = total[done] / n[done, None]
        open_[ys[done], xs[done]] = False
    return light


def picture(linear, dithered=True):
    """The 8-bit picture of a finished linear one, as the pass writes it."""
    if dithered:
        linear = hdr_shot.powsafe(linear, 1 / 2.2) + hdr_shot.dither(*linear.shape[:2])
        linear = hdr_shot.powsafe(linear, 2.2)
    return hdr_shot.srgb8(linear)


def in_bands(fn, light, rows=270):
    return np.concatenate([fn(light[y:y + rows]) for y in range(0, len(light), rows)])


def source_of(run, scene):
    """A run's capture of a scene, or the graded picture itself (a folder of
    the pictures the user graded)."""
    capture = Path(run) / "hdr" / f"{scene['name']}.ocwhdr"
    return capture if capture.is_file() else Path(run) / scene["reference"]["original"]


def scenes_of(run, only=()):
    """The reference scenes a run has pictures of."""
    return [s for s in cg.load_scenes(only=only) if s.get("reference") and source_of(run, s).is_file()]


def lined_up(run, scene):
    """A shot against its edit: (light, lost, target, mask, box)."""
    source = source_of(run, scene)
    if source.suffix == ".ocwhdr":
        _, light, lost = light_of(source)
    else:
        light = light_from_picture(cg.load_picture(source))
        lost = np.zeros(light.shape[:2], bool)
    target = cg.load_picture(cg.ROOT / scene["reference"]["image"])
    info = Path(run) / "run.json"
    textured = info.is_file() and json.loads(info.read_text()).get("materials")
    today = picture(in_bands(lambda x: tonemapped(TODAY, x), light))
    _, _, mask, box, _ = cg.aligned_pair(today, target, scene["reference"], search=not textured)
    return light, lost, target, mask, box


# `vivid` is no area: the most colourful small things of a shot (jerseys,
# frames, hats, tufts of grass), which a square of the grid would dilute.
KINDS = ("other", "sky", "far", "foliage", "building", "rider", "road", "ground", "snow", "vivid")
# How much each kind of surface counts in a shot, whatever its size: a road
# fills half of a picture and would drive the curve alone.
KIND_WEIGHT = {"other": 1.0, "sky": 1.0, "far": 0.5, "foliage": 1.0, "building": 1.0, "rider": 1.0,
               "road": 0.4, "ground": 0.4, "snow": 0.7, "vivid": 1.0}
# More colour than the edit gives a vivid thing counts this much more than
# less: neon is worse than pale.
NEON = 4.0


def areas(scene, shape):
    """What is where in the edit (`areas` of its scene): an index into
    `KINDS` per pixel."""
    from PIL import Image, ImageDraw

    h, w = shape[:2]
    im = Image.new("L", (w, h), 0)
    draw = ImageDraw.Draw(im)
    for kind, polygons in scene["reference"].get("areas", {}).items():
        for q in polygons:
            draw.polygon([(x * w, y * h) for x, y in zip(q[::2], q[1::2])], fill=KINDS.index(kind))
    return np.asarray(im)


def lost_in_target(lost, box, shape):
    """The lost pixels' cells in the edit's frame, True = counts."""
    from PIL import Image

    grown = np.asarray(Image.fromarray(lost.astype(np.uint8) * 255).resize(
        (shape[1], shape[0]), Image.BILINEAR,
        box=(box[0] * lost.shape[1], box[1] * lost.shape[0],
             min(lost.shape[1], box[2] * lost.shape[1]), min(lost.shape[0], box[3] * lost.shape[0]))))
    return grown == 0


def light_from_picture(img):
    """The light whose TonyMcMapface picture is `img` (uint8 sRGB): the way
    back through the tonemapper, by iteration."""
    colours, back = np.unique(img.reshape(-1, 3), axis=0, return_inverse=True)
    y = np.clip(cg.decode(colours / 255.0), 1e-5, 0.985).astype(np.float32)
    x = y / (1 - y)
    # Nearly pure colours take long, the pictures' own are there after 60.
    for _ in range(200):
        x = np.clip(x * (y / np.maximum(tonemapped(TODAY, x), 1e-6)) ** 1.3, 1e-6, 60)
    return x[back.reshape(-1)].reshape(img.shape)


def alike(light, box, other, other_box, shape, size):
    """Where two captures of a shot show the same surface, in the edit's
    frame (True = alike): squares of `size` pixels whose colours today are
    closer than Delta E 2000 of 3, grain included."""
    from PIL import Image

    def small(x, b):
        img = picture(in_bands(lambda v: tonemapped(TODAY, v), x), dithered=False)
        h, w = x.shape[:2]
        n = (shape[1] // size * 4, shape[0] // size * 4)
        img = np.asarray(Image.fromarray(img).resize(n, Image.BOX, box=(b[0] * w, b[1] * h, b[2] * w, b[3] * h)))
        return cg.linear_to_lab(cg.decode(img / 255.0))
    de = cg.ciede2000(small(light, box), small(other, other_box))
    h, w = de.shape[0] // 4, de.shape[1] // 4
    same = de.reshape(h, 4, w, 4).mean((1, 3)) < 3
    out = np.zeros(shape[:2], bool)
    grown = np.repeat(np.repeat(same, size, 0), size, 1)
    out[:grown.shape[0], :grown.shape[1]] = grown
    return out


# --- the fitting samples --------------------------------------------------------------------------

BLOCK = 4          # cells along a block: the textures' grain averages out
BLOCKS, BLOCK_PX = 1500, 8
CELLS, CELL_PX = 2500, 5
VIVID, VIVID_PER_HUE, VIVID_CHROMA = 20000, 50, 28


def sampled(light, target, mask, box, size, count, per, rng, kinds=None):
    """`count` squares of `size` target pixels: their light at `per` random
    places [count, per, 3], the edit's Lab colour there and their kind. Half
    of them come from the named kinds in equal parts."""
    h, w = target.shape[0] // size, target.shape[1] // size
    ok = mask[:h * size, :w * size].reshape(h, size, w, size).all((1, 3))
    lin = cg.decode(target[:h * size, :w * size] / 255.0).reshape(h, size, w, size, 3).mean((1, 3))
    ys, xs = np.nonzero(ok)
    pick = rng.permutation(len(ys))
    kind = np.zeros(len(ys), np.uint8)
    if kinds is not None:
        kind = kinds[ys * size + size // 2, xs * size + size // 2]
        named = [k for k in np.unique(kind) if k]
        first = [pick[kind[pick] == k][:count // 2 // len(named)] for k in named]
        pick = np.concatenate([*first, pick[~np.isin(pick, np.concatenate(first))]]) if named else pick
    pick = pick[:count]
    ys, xs, kind = ys[pick], xs[pick], kind[pick]
    # The places in the frame, one in each part of a grid over the square.
    v = (ys[:, None] + rng.random((len(ys), per))) * size / target.shape[0]
    u = (xs[:, None] + rng.random((len(ys), per))) * size / target.shape[1]
    fy = np.clip(((box[1] + v * (box[3] - box[1])) * light.shape[0]).astype(int), 0, light.shape[0] - 1)
    fx = np.clip(((box[0] + u * (box[2] - box[0])) * light.shape[1]).astype(int), 0, light.shape[1] - 1)
    return light[fy, fx].astype(np.float16), cg.linear_to_lab(lin[ys, xs]).astype(np.float32), kind


def vivid(light, target, mask, box, size, rng):
    """Small squares whose colour is strong in today's picture, up to
    `VIVID_PER_HUE` of each twelfth of the hue circle, the strongest first."""
    px, lab, _ = sampled(light, target, mask, box, size, VIVID, BLOCK_PX, rng)
    now = lab_of(tonemapped(TODAY, px).mean(1))
    chroma = np.hypot(now[:, 1], now[:, 2])
    sector = (np.degrees(np.arctan2(now[:, 2], now[:, 1])) % 360 // 30).astype(int)
    order = np.argsort(-chroma)
    order = order[chroma[order] > VIVID_CHROMA]
    keep = [order[sector[order] == k][:VIVID_PER_HUE] for k in range(12)]
    keep = np.concatenate(keep)
    return px[keep], lab[keep]


def prepare(runs, originals=None, flat=None):
    """{"shots": [{name, run, weight, blocks, block_lab, cells, cell_lab}]}:
    `runs` [(folder, weight)], `originals` (folder, weight)."""
    shots = []

    def add(scene, run, weight, light, target, mask, box):
        name, kinds = scene["name"], areas(scene, target.shape)
        rng = np.random.default_rng(7)
        f = max(1, round(max(target.shape[:2]) / cg.CELLS))
        blocks, block_lab, block_kind = sampled(light, target, mask, box, f * BLOCK, BLOCKS, BLOCK_PX, rng, kinds)
        cells, cell_lab, _ = sampled(light, target, mask, box, f, CELLS, CELL_PX, rng)
        if run == "original":
            # Only here every pixel has its own edited one.
            px, lab = vivid(light, target, mask, box, f, rng)
            blocks, block_lab = np.concatenate([blocks, px]), np.concatenate([block_lab, lab])
            block_kind = np.concatenate([block_kind, np.full(len(px), KINDS.index("vivid"), np.uint8)])
        shots.append({"name": name, "run": run, "weight": weight, "blocks": blocks, "block_lab": block_lab,
                      "block_kind": block_kind, "cells": cells, "cell_lab": cell_lab})
        print(f"{run}/{name}: {mask.mean():.0%} of the picture counts, {len(blocks)} blocks ("
              + ", ".join(f"{KINDS[k]} {(block_kind == k).sum()}" for k in np.unique(block_kind)) + "), box "
              f"{', '.join(f'{v:.4f}' for v in box)}", flush=True)

    if originals:
        for scene in scenes_of(originals[0]):
            light, _, target, mask, box = lined_up(originals[0], scene)
            add(scene, "original", originals[1], light, target, mask, box)
    for run, weight in runs:
        for scene in scenes_of(run):
            light, lost, target, mask, box = lined_up(run, scene)
            mask = mask & lost_in_target(lost, box, target.shape)
            if flat:
                other, _, _, _, other_box = lined_up(flat, scene)
                size = max(1, round(max(target.shape[:2]) / cg.CELLS)) * BLOCK
                mask &= alike(light, box, other, other_box, target.shape, size)
            add(scene, Path(run).name, weight, light, target, mask, box)
    return shots


def save_samples(path, shots):
    out = {"index": np.array(json.dumps([{k: s[k] for k in ("name", "run", "weight")} for s in shots]))}
    for i, s in enumerate(shots):
        out.update({f"{i}_{k}": s[k] for k in ("blocks", "block_lab", "block_kind", "cells", "cell_lab")})
    np.savez_compressed(path, **out)


def load_samples(path):
    with np.load(path) as z:
        return [{**s, **{k: z[f"{i}_{k}"] for k in ("blocks", "block_lab", "block_kind", "cells", "cell_lab")}}
                for i, s in enumerate(json.loads(str(z["index"])))]


# --- the fit ----------------------------------------------------------------------------------------

class Params:
    """The free numbers of a look as one vector of comparable size."""

    def __init__(self, tonemapper, key, carrier):
        self.tonemapper, self.key, self.carrier = tonemapper, key, carrier
        if carrier == "table":
            # The black end of the curve stays black.
            self.parts = [("lightness", len(L_KNOTS) - 1, 0.1), ("gain_by_lightness", len(GAIN_L_KNOTS), 0.3),
                          ("gain_by_chroma", len(GAIN_C_KNOTS), 0.3), ("gain_by_hue", SECTORS, 0.3),
                          ("turn_by_hue", SECTORS, 0.15), ("tint", 2, 0.005)]
        else:
            self.parts = [("mid", 5, 1), ("high", 5, 1), ("global", 5, 1)]
        self.size = sum(n for _, n, _ in self.parts)

    def split(self, p):
        out, at = {}, 0
        for name, n, scale in self.parts:
            out[name] = p[at:at + n] * scale
            at += n
        return out

    def look(self, p, exposure=0.0):
        v = self.split(p)
        if self.carrier == "table":
            grade = {k: [float(x) for x in a] for k, a in v.items()}
            grade["lightness"] = [0.0, *grade["lightness"]]
            grade["blue_cap"], grade["skin_cap"] = BLUE_CAP, SKIN_CAP
            return look(self.tonemapper, self.key, "table", grade, exposure)
        g = neutral_grading()

        def section(a):
            return {"saturation": float(np.exp(0.3 * a[0])), "contrast": float(np.exp(0.2 * a[1])),
                    "gamma": float(np.exp(0.2 * a[2])), "gain": float(np.exp(0.3 * a[3])),
                    "lift": float(0.03 * a[4])}
        high = section(v["high"])
        # Bevy blends the midtones into the highlights section at the border
        # to the shadows too (hdr_shot.section_weights): with a border below
        # black the shadows section is never used and nothing can jump.
        g.update(shadows=dict(high), midtones=section(v["mid"]), highlights=high)
        a = v["global"]
        g["global"].update(temperature=float(0.01 * a[0]), tint=float(0.01 * a[1]), hue=float(0.05 * a[2]),
                           post_saturation=float(np.exp(0.2 * a[3])),
                           midtones_range=[-0.2, float(0.7 * np.exp(0.5 * a[4]))])
        return look(self.tonemapper, self.key, "grading", g, exposure)


RAMP = np.exp2(np.linspace(-9, 5, 57, dtype=np.float32))
# Albedo-like colours the edits hardly show, held near a plain treatment.
CHART = {"grey": (1.0, 1.0, 1.0), "skin light": (0.60, 0.36, 0.26), "skin dark": (0.17, 0.085, 0.05),
         "sky": (0.30, 0.50, 0.95), "deep sky": (0.10, 0.24, 0.70), "leaves": (0.09, 0.16, 0.04),
         "conifer": (0.035, 0.065, 0.03), "dry grass": (0.33, 0.27, 0.13), "asphalt": (0.105, 0.10, 0.095),
         "snow": (0.86, 0.89, 0.93), "red": (0.60, 0.03, 0.03), "orange": (0.75, 0.22, 0.02),
         "yellow": (0.85, 0.60, 0.03), "purple": (0.28, 0.03, 0.42), "blue": (0.03, 0.09, 0.50),
         "turquoise": (0.02, 0.45, 0.42), "pink": (0.88, 0.12, 0.30)}


def lab_of(linear):
    return cg.linear_to_lab(linear.astype(np.float64))


def restraints(lk, p, params):
    """Residuals (squared in the sum) that keep a look usable everywhere."""
    r = []
    ev = lk["key"] - lk["exposure"]
    today = lab_of(tonemapped(TODAY, np.repeat(RAMP[:, None], 3, 1)))[:, 0]
    new = lab_of(shown(lk, np.repeat(RAMP[:, None], 3, 1)))[:, 0]
    step = np.diff(today)
    seen = step > 0.3
    slope = np.diff(new)[seen] / step[seen]
    r += [30 * np.maximum(0, SLOPE[0] - slope), 30 * np.maximum(0, slope - SLOPE[1])]
    # The tail of the ramp ends below white: snow keeps its shape.
    r.append(np.array([0.5 * max(0.0, new[-1] - 99.0), 0.02 * ev]))
    v = params.split(p)
    if params.carrier == "table":
        full = np.concatenate([[0], v["lightness"]]) / 0.1
        r += [0.5 * np.diff(full, 2), 0.05 * full]
        for k, scale in (("gain_by_lightness", 0.3), ("gain_by_chroma", 0.3)):
            r += [0.3 * np.diff(v[k] / scale, 2), 0.06 * v[k] / scale]
        for k, scale in (("gain_by_hue", 0.3), ("turn_by_hue", 0.15)):
            a = v[k] / scale
            r += [0.3 * (np.roll(a, 1) - 2 * a + np.roll(a, -1)), 0.12 * a]
        # The edits have hardly a dark pixel: what they say there would paint
        # tree trunks red by moonlight.
        dark = np.array([0.0, 0.1, 0.2, 0.3], np.float32)
        gain = (curve(GAIN_L_KNOTS, v["gain_by_lightness"], dark)[:, None]
                + curve(GAIN_C_KNOTS, v["gain_by_chroma"], np.array([0.03, 0.06, 0.1], np.float32)))
        r.append(5 * np.maximum(0, gain - DARK_GAIN).ravel())
        # Chroma after the gain still rises with chroma, hues keep their order.
        c = np.linspace(0.005, 0.32, 40, dtype=np.float32)
        out = np.log(c) + curve(GAIN_C_KNOTS, v["gain_by_chroma"], c)
        r.append(3 * np.maximum(0, 0.45 - np.diff(out) / np.diff(np.log(c))))
        h = np.linspace(0, 2 * np.pi, 73, dtype=np.float32)
        r.append(3 * np.maximum(0, np.abs(np.diff(ring(v["turn_by_hue"], h)) / np.diff(h)) - 0.45))
    else:
        r.append(0.08 * p)
    return np.concatenate([np.atleast_1d(x) for x in r])


def lab_residual(got, want):
    """The three parts of Delta E 2000 (its rotation term for blues left
    out): their length is the distance."""
    L1, a1, b1 = got.T
    L2, a2, b2 = want.T
    cm = (np.hypot(a1, b1) + np.hypot(a2, b2)) / 2
    g = 1 + 0.5 * (1 - np.sqrt(cm ** 7 / (cm ** 7 + 25.0 ** 7)))
    a1, a2 = a1 * g, a2 * g
    c1, c2 = np.hypot(a1, b1), np.hypot(a2, b2)
    d_c = c1 - c2
    d_h = np.sign(a2 * b1 - a1 * b2) * np.sqrt(np.maximum(0, (a1 - a2) ** 2 + (b1 - b2) ** 2 - d_c ** 2))
    lm, cm = (L1 + L2) / 2, (c1 + c2) / 2
    s_l = 1 + 0.015 * (lm - 50) ** 2 / np.sqrt(20 + (lm - 50) ** 2)
    return np.stack([(L1 - L2) / s_l, d_c / (1 + 0.045 * cm), d_h / (1 + 0.015 * cm)], -1)


def shot_residuals(shot, lk, ev):
    """(per block [N, 3], per picture statistic [9]) of a shot."""
    def lab(px):
        return cg.linear_to_lab(shown(lk, px, ev).astype(np.float64).mean(1))
    stats, want = cg._lab_stats(lab(shot["cells"])), shot["stats"]
    s = np.array([stats[k] - want[k] if stats[k] is not None and want[k] is not None else 0.0
                  for k in cg.DISTANCE_KEYS])
    r = lab_residual(lab(shot["blocks"]), shot["block_lab"])
    neon = (shot["block_kind"] == KINDS.index("vivid")) & (r[:, 1] > 0)
    r[neon, 1] *= NEON
    return r, s * shot["stats_weight"]


def with_stats(shots, without=()):
    """The shots ready to fit; `without`: kinds of surface left out."""
    out = []
    for s in shots:
        kind = s["block_kind"]
        keep = ~np.isin(kind, [KINDS.index(k) for k in without])
        s = {**s, "blocks": s["blocks"][keep], "block_lab": s["block_lab"][keep], "block_kind": kind[keep]}
        kind = s["block_kind"]
        w = np.zeros(len(kind))
        for k in np.unique(kind):
            here = kind == k
            w[here] = KIND_WEIGHT[KINDS[k]] / here.sum()
        # A handful of squares (a small rider) does not count for hundreds.
        w = np.minimum(w / w.mean(), 5)
        out.append({**s, "block_weight": w / w.mean(), "stats": cg._lab_stats(s["cell_lab"].astype(np.float64)),
                    "stats_weight": 0.0 if without else 1.0})
    return out


def objective(res, shot):
    """The score of residuals, as `colour_grade.score` weighs them, but every
    kind of surface with its `KIND_WEIGHT`."""
    blocks, stats = res
    return (cg.W_DELTA_E * (np.sqrt((blocks ** 2).sum(-1)) * shot["block_weight"]).mean()
            + (1 - cg.W_DELTA_E) * np.abs(stats).mean())


def fit(shots, tonemapper, key, carrier, exposure="free", steps=24, start=None, log=None):
    """The look closest to the edits: (look, {shot: its exposure}, scores).
    Two runs of one shot (with and without textures) share its exposure."""
    params = Params(tonemapper, key, carrier)
    names = list(dict.fromkeys(s["name"] for s in shots))
    m = len(names)
    p = np.zeros(params.size + 1 + m) if start is None else start.copy()
    base = params.size
    total_w = sum(s["weight"] for s in shots)

    def parts(p):
        lk = params.look(p[:base], float(p[base]))
        return lk, [shot_residuals(s, lk, float(p[base + 1 + names.index(s["name"])])) for s in shots]

    def rest(p, lk):
        e = p[base + 1:]
        return np.concatenate([restraints(lk, p[:base], params),
                               0.12 * e, [3 * e.sum(), 0.1 * p[base]]])

    def value(p):
        lk, res = parts(p)
        return (sum(s["weight"] * objective(r, s) for s, r in zip(shots, res)) / total_w
                + (rest(p, lk) ** 2).sum() * LAMBDA)

    def stacked(p, weights):
        lk, res = parts(p)
        out = [np.concatenate([(b * w[0][:, None]).ravel(), st * w[1]]) for (b, st), w in zip(res, weights)]
        return np.concatenate([*out, math.sqrt(LAMBDA) * rest(p, lk)])

    free = [i for i in range(len(p)) if exposure == "free" or i <= base]
    damp, now, small = 1e-2, value(p), 0
    for step in range(steps):
        lk, res = parts(p)
        weights = []
        for s, (b, st) in zip(shots, res):
            w = s["weight"] / total_w
            d = np.sqrt((b ** 2).sum(-1))
            weights.append((np.sqrt(w * s["block_weight"] * cg.W_DELTA_E / len(d) / 2 / np.maximum(d, 0.5)),
                            np.sqrt(w * (1 - cg.W_DELTA_E) / len(st) / 2 / np.maximum(np.abs(st), 0.2))))
        r0 = stacked(p, weights)
        J = np.empty((len(r0), len(free)))
        for j, i in enumerate(free):
            q = p.copy()
            q[i] += 0.02
            J[:, j] = (stacked(q, weights) - r0) / 0.02
        A, g = J.T @ J, J.T @ r0
        better = False
        for _ in range(6):
            q = p.copy()
            q[free] -= np.linalg.solve(A + damp * (np.diag(np.diag(A)) + 1e-6 * np.eye(len(free))), g)
            q[base + 1:] = np.clip(q[base + 1:], -1.6, 1.6)
            new = value(q)
            if new < now:
                better = True
                break
            damp *= 6
        if not better:
            break
        gained, p, now, damp = now - new, q, new, max(damp / 5, 1e-5)
        if log:
            print(f"  {log} step {step + 1}: {now:.3f}", flush=True)
        small = small + 1 if gained < 0.004 else 0
        if small == 3:
            break
    lk, res = parts(p)
    scores = {f"{s['run']}/{s['name']}": round(float(objective(r, s)), 3) for s, r in zip(shots, res)}
    return lk, {n: round(float(p[base + 1 + i]), 3) for i, n in enumerate(names)}, scores, p


LAMBDA = 0.05


def best_exposure(shots, lk):
    """The shot's own best exposure under a finished look, and its score."""
    def at(ev):
        return sum(s["weight"] * objective(shot_residuals(s, lk, ev), s) for s in shots) / sum(s["weight"] for s in shots)
    evs = np.arange(-1.6, 1.61, 0.2)
    v = [at(e) for e in evs]
    e = evs[int(np.argmin(v))]
    fine = np.arange(e - 0.15, e + 0.151, 0.05)
    v = [at(x) for x in fine]
    return round(float(fine[int(np.argmin(v))]), 2), float(min(v))


def result_name(tonemapper, key, carrier, exposure):
    short = {"TonyMcMapface": "tony", "AgX": "agx", "KhronosPbrNeutral": "neutral"}[tonemapper]
    return f"{short}-key{key:g}-{carrier}{'' if exposure == 'free' else '-one'}"


def _fit_job(job):
    """One combination over all shots; from the parameters of an earlier
    result where there is one."""
    path, (kind, key, carrier), a = job
    shots = with_stats(load_samples(path), a["without"])
    name = result_name(kind, key, carrier, a["exposure"])
    start = None
    if a["start"]:
        earlier = load_result(Path(a["start"], result_name(kind, key, carrier, "free") + ".json"))
        start = np.array(earlier["params"])
        if a["exposure"] == "one":
            start[-len(earlier["scene_exposure"]):] = 0
    lk, evs, scores, p = fit(shots, kind, key, carrier, a["exposure"], a["steps"], start, log=name)
    return {"format": 1, "name": name, "fitted_with": a["exposure"], "look": lk, "scene_exposure": evs,
            "sample_scores": scores, "params": [float(v) for v in p]}


def _left_out_job(job):
    """A combination without one shot, and that shot alone: what a grade
    does to a picture it has not seen, and what sharing it costs."""
    path, (kind, key, carrier), a, result, n = job
    shots = with_stats(load_samples(path), a["without"])
    names, exposure = list(result["scene_exposure"]), a["exposure"]
    keep, away = [s for s in shots if s["name"] != n], [s for s in shots if s["name"] == n]
    start = np.array(result["params"])
    start[-len(names):] = 0
    start = np.delete(start, len(start) - len(names) + names.index(n))
    other, _, _, _ = fit(keep, kind, key, carrier, exposure, a["steps"], start)
    _, _, alone, _ = fit(away, kind, key, carrier, "one", a["steps"], start[:len(start) - len(names) + 2])
    row = {"look": other}
    for s in away:
        k = f"{s['run']}/{s['name']}"
        ev, own = best_exposure([s], other)
        row[k] = {"with_it": result["sample_scores"][k], "without_it": round(own, 3), "exposure": ev,
                  "without_it_one_exposure": round(float(objective(shot_residuals(s, other, 0.0), s)), 3),
                  "alone": alone[k]}
    print(f"  {result['name']} without {n}: " + ", ".join(
        f"{k} {v['with_it']:.2f} > {v['without_it']:.2f} (alone {v['alone']:.2f})"
        for k, v in row.items() if k != "look"), flush=True)
    return row


# --- the checks on ramps -----------------------------------------------------------------------------

def hue_steps(lab, n=8):
    """The hue part of Delta E 2000 between colours n steps apart."""
    return np.abs(lab_residual(lab[n:], lab[:-n])[:, 2])


def checks(lk, strength=1.0):
    """The synthetic ramps under a look: per colour the largest hue swing and
    L* slope against today's picture, the darkest and brightest greys."""
    fine = np.exp2(np.linspace(-10, 4, 449, dtype=np.float32))
    out = {}
    for name, albedo in CHART.items():
        light = fine[:, None] * np.array(albedo, np.float32) / max(albedo)
        a, b = lab_of(tonemapped(TODAY, light)), lab_of(shown_at(lk, light, strength))
        ca, cb = np.hypot(a[:, 1], a[:, 2]), np.hypot(b[:, 1], b[:, 2])
        hue = lambda v: np.degrees(np.unwrap(np.arctan2(v[:, 2], v[:, 1])))  # noqa: E731
        ok = (cb > 8) & (ca > 2) & (b[:, 0] > 5)
        # Slopes over a quarter of a stop.
        dl, dn = a[8:, 0] - a[:-8, 0], b[8:, 0] - b[:-8, 0]
        mid = (a[8:, 0] > 2) & (a[8:, 0] < 95)
        row = {"slope_min": float((dn / dl)[mid].min()), "slope_max": float((dn / dl)[mid].max()),
               "chroma_gain_mid": float(cb[(a[:, 0] > 40) & (a[:, 0] < 60)].mean()
                                        / max(1e-6, ca[(a[:, 0] > 40) & (a[:, 0] < 60)].mean()))}
        if ok.sum() > 8:
            turn = (hue(b) - hue(a))[ok]
            row.update(hue_turn=float(turn[np.abs(turn).argmax()]),
                       # The hue's own share of the colour distance, over a
                       # quarter of a stop: a break shows as a seam.
                       hue_break=float(hue_steps(b)[ok[8:] & ok[:-8]].max()),
                       today=float(hue_steps(a)[ok[8:] & ok[:-8]].max()))
        if name == "grey":
            row.update(black_from=float(a[np.argmax(b[:, 0] > 0.5), 0]), white=float(b[-1, 0]),
                       tint=float(cb.max()))
        out[name] = {k: round(v, 3) for k, v in row.items()}
    # A clear sky from the horizon to the zenith: the steps between
    # neighbouring 8-bit colours of today's sky.
    t = np.linspace(0, 1, 2000, dtype=np.float32)[:, None]
    sky = np.exp2(0.5 - 2.2 * t) * ((1 - t) * np.array([0.75, 0.85, 1.0], np.float32)
                                    + t * np.array([0.22, 0.42, 1.0], np.float32))
    today, new = tonemapped(TODAY, sky), shown_at(lk, sky, strength)
    if lk["carrier"] == "table":
        # Through the table's facets too.
        new = hdr_shot.blender_filmic(sky, bake(lk, strength))
    a, b = lab_of(today)[::50], lab_of(new)[::50]

    def bend(lab):
        # A bend in the gradient shows as a line: how much its step changes
        # from one fortieth of the way to the next.
        return float(np.linalg.norm(np.diff(lab, 2, axis=0), axis=1).max())
    step = lambda lab: np.linalg.norm(np.diff(lab, axis=0), axis=1).max()  # noqa: E731
    h = np.unwrap(np.arctan2(b[:, 2], b[:, 1]))
    out["sky gradient"] = {"step_ratio": round(float(step(b) / step(a)), 3), "bend": round(bend(b), 3),
                           "today": round(bend(a), 3), "hue_range": round(float(np.degrees(np.ptp(h))), 1)}
    return out


def table_error(lk, strength=1.0, seed=3):
    """The table's error against the exact look on a colour chart, in 1/255
    per channel and as Delta E 2000."""
    rng = np.random.default_rng(seed)
    level = np.exp2(rng.uniform(-9, 4, (60000, 1))).astype(np.float32)
    light = level * (1 - rng.uniform(0, 0.95, (60000, 3)).astype(np.float32) * rng.uniform(0, 1, (60000, 1)).astype(np.float32))
    table = hdr_shot.blender_filmic(light, bake(lk, strength).astype(np.float16).astype(np.float32))
    exact = shown_at(lk, light, strength)
    d = np.abs(cg.encode(table.astype(np.float64)) - cg.encode(exact.astype(np.float64))) * 255
    de = cg.ciede2000(lab_of(table), lab_of(exact))
    return {"mean": round(float(d.mean()), 3), "p99": round(float(np.percentile(d, 99)), 3),
            "max": round(float(d.max()), 3), "dE2000 p99": round(float(np.percentile(de, 99)), 3),
            "dE2000 max": round(float(de.max()), 3)}


# --- commands --------------------------------------------------------------------------------------------

def load_result(path):
    return json.loads(Path(path).read_text())


def cmd_prepare(a):
    def weighted(r):
        return (r.rsplit("=", 1)[0], float(r.rsplit("=", 1)[1])) if "=" in r else (r, 1.0)
    save_samples(a.out, prepare([weighted(r) for r in a.runs], a.originals and weighted(a.originals), a.flat))
    print(a.out)
    return 0


def cmd_fit(a):
    from multiprocessing import Pool

    Path(a.out).mkdir(parents=True, exist_ok=True)
    if a.names:
        # NAME as in the results: the same combinations once more.
        short = {"tony": "TonyMcMapface", "agx": "AgX", "neutral": "KhronosPbrNeutral"}
        combos = [(short[t], float(k.removeprefix("key")), c) for t, k, c in (n.split("-")[:3] for n in a.names.split(","))]
    else:
        combos = [(t, float(k), c) for t in a.tonemapper.split(",") for k in a.key.split(",")
                  for c in a.carrier.split(",")]
    options = {"exposure": a.exposure, "steps": a.steps, "start": a.start,
               "without": a.without.split(",") if a.without else []}
    with Pool(a.jobs) as pool:
        results = pool.map(_fit_job, [(a.data, c, options) for c in combos], chunksize=1)
        if a.loo:
            jobs = [(a.data, c, options, r, n) for c, r in zip(combos, results) for n in r["scene_exposure"]]
            for job, row in zip(jobs, pool.map(_left_out_job, jobs, chunksize=1)):
                job[3].setdefault("left_out", {})[job[4]] = row
    for r in results:
        Path(a.out, f"{r['name']}.json").write_text(json.dumps(r, indent=1) + "\n")
    results.sort(key=lambda r: np.mean(list(r["sample_scores"].values())))
    print("mean  " + "  ".join(results[0]["sample_scores"]))
    for r in results:
        v = list(r["sample_scores"].values())
        print(f"{np.mean(v):5.2f}  {r['name']:<28} " + " ".join(f"{x:5.2f}" for x in v)
              + "  EV " + " ".join(f"{x:+.2f}" for x in r["scene_exposure"].values()))
    return 0


def fitted_picture(lk, light, ev=0.0, strength=1.0):
    if lk["carrier"] == "table":
        # As the GPU draws it: through the baked table.
        table = bake(lk, strength).astype(np.float16).astype(np.float32)
        x = light * np.float32(2.0 ** (strength * ev))
        return picture(in_bands(lambda v: hdr_shot.blender_filmic(v, table), x))
    return picture(in_bands(lambda v: shown_at(lk, v, strength, ev), light))


def by_kind(img, target, mask, kinds):
    """Per kind of surface: Delta E 2000 of its cells and the mean colours."""
    f = max(1, round(max(target.shape[:2]) / cg.CELLS))
    got, ok = cg._cells(img, mask)
    want, _ = cg._cells(target)
    h, w = target.shape[0] // f, target.shape[1] // f
    k = kinds[f // 2:h * f:f, f // 2:w * f:f].reshape(-1)
    out = {}
    for i in np.unique(k[k > 0]):
        sel = ok & (k == i)
        if sel.sum() >= 5:
            g, t = got[sel], want[sel]
            chroma = lambda v: float(np.hypot(v[:, 1], v[:, 2]).mean())  # noqa: E731
            out[KINDS[i]] = {"de2000": round(float(cg.ciede2000(g, t).mean()), 2),
                             "of_means": round(float(cg.ciede2000(g.mean(0), t.mean(0))), 2),
                             "L": [round(float(g[:, 0].mean()), 1), round(float(t[:, 0].mean()), 1)],
                             "chroma": [round(chroma(g), 1), round(chroma(t), 1)]}
    return out


def kind_table(report):
    """The mean Delta E 2000 per kind of surface over the shots, a line per
    look."""
    looks = {"today": report["today"], **{k: {n: v["one"] for n, v in r.items()} for k, r in report["fitted"].items()}}
    names = KINDS[1:-1]
    lines = [f"{'dE2000 of the mean colour':<34} " + " ".join(f"{k:>8}" for k in names)]
    for name, shots in looks.items():
        row = []
        for k in names:
            v = [s["kinds"][k]["of_means"] for s in shots.values() if k in s["kinds"]]
            row.append(f"{np.mean(v):8.1f}" if v else f"{'-':>8}")
        lines.append(f"{name:<34} " + " ".join(row))
    return "\n".join(lines)


def cmd_evaluate(a):
    out = Path(a.out) if a.out else None
    if out:
        out.mkdir(parents=True, exist_ok=True)
    results = [load_result(p) for p in a.results]
    rows = {r["name"]: {} for r in results}
    today_row = {}
    for scene in scenes_of(a.run, a.only):
        light, lost, target, mask, box = lined_up(a.run, scene)
        mask = mask & lost_in_target(lost, box, target.shape)
        ref = {**scene["reference"], "crop": box}

        def cut(img):
            return cg.aligned_pair(img, target, ref, search=False)[0]
        name = scene["name"]
        today = cut(picture(in_bands(lambda x: tonemapped(TODAY, x), light)))
        kinds = areas(scene, target.shape)
        today_row[name] = {**cg.score(today, target, mask), "kinds": by_kind(today, target, mask, kinds)}
        for r in results:
            row = {}
            for which in ("one", "scene"):
                ev = 0.0 if which == "one" else r["scene_exposure"].get(name, 0.0)
                if which == "scene" and ev == 0.0:
                    row[which] = row["one"]
                    continue
                img = cut(fitted_picture(r["look"], light, ev))
                row[which] = {**cg.score(img, target, mask), "exposure": ev,
                              "kinds": by_kind(img, target, mask, kinds)}
                if a.pictures and out:
                    stem = f"{name}-{r['name']}" + ("" if which == "one" else "-scene-exposure")
                    cg.save_picture(out / f"{stem}.jpg", img)
                    cg.save_picture(out / f"{stem}-joined.jpg", cg.joined([today, img, target], a.height))
            rows[r["name"]][name] = row
        if a.pictures and out:
            cg.save_picture(out / f"{name}-today.jpg", today)
            cg.save_picture(out / f"{name}-edit.jpg", np.asarray(target))
        print(f"{name}: today {today_row[name]['score']:.2f}; " + ", ".join(
            f"{r['name']} {rows[r['name']][name]['one']['score']:.2f} / {rows[r['name']][name]['scene']['score']:.2f}"
            for r in results), flush=True)
    report = {"run": str(a.run), "today": today_row, "fitted": rows}
    if out:
        (out / "scores.json").write_text(json.dumps(report, indent=1) + "\n")
    mean = lambda f: float(np.mean([f(n) for n in today_row]))  # noqa: E731
    print(f"{'mean score (dE2000)':<34} one exposure     exposure per scene")
    print(f"{'today':<34} {mean(lambda n: today_row[n]['score']):5.2f} ({mean(lambda n: today_row[n]['de2000']['mean']):.2f})")
    for k, row in rows.items():
        print(f"{k:<34} " + "    ".join(
            f"{mean(lambda n, w=w: row[n][w]['score']):5.2f} ({mean(lambda n, w=w: row[n][w]['de2000']['mean']):.2f})"
            for w in ("one", "scene")))
    print(kind_table(report))
    return 0


def cmd_distance(a):
    """How far looks are from each other on the samples' light, per kind."""
    shots = load_samples(a.data)
    looks = [load_result(p) for p in a.results]
    first = looks[0]
    print(f"dE2000 from {first['name']}: mean over the samples, then per kind of surface")
    for path, other in zip(a.results[1:], looks[1:]):
        de, kind = [], []
        for s in shots:
            px = s["blocks"].astype(np.float32)[:, 0]
            de.append(cg.ciede2000(lab_of(shown(first["look"], px)), lab_of(shown(other["look"], px))))
            kind.append(s["block_kind"])
        de, kind = np.concatenate(de), np.concatenate(kind)
        print(f"{Path(path).parent.name + '/' + other['name']:<40} {de.mean():5.2f}  " + "  ".join(
            f"{KINDS[k]} {de[kind == k].mean():.2f}" for k in np.unique(kind)))
    return 0


def cmd_apply(a):
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    r = load_result(a.result)
    for path in a.captures:
        _, light, _ = light_of(path)
        name = Path(path).stem
        pics = [picture(in_bands(lambda x: tonemapped(TODAY, x), light))]
        cg.save_picture(out / f"{name}-today.jpg", pics[0])
        numbers = {"today": cg.picture_stats(pics[0])}
        for s in (float(v) for v in a.strength.split(",")):
            pics.append(fitted_picture(r["look"], light, 0.0, s))
            numbers[f"{s:g}"] = cg.picture_stats(pics[-1])
            cg.save_picture(out / f"{name}-{r['name']}-{round(100 * s)}.jpg", pics[-1])
        if a.night is not None:
            pics.append(picture(in_bands(lambda x: shown_weighted(r["look"], x, 0.0, a.night), light)))
            numbers[f"night {a.night:g}"] = cg.picture_stats(pics[-1])
            cg.save_picture(out / f"{name}-{r['name']}-night.jpg", pics[-1])
        cg.save_picture(out / f"{name}-{r['name']}-joined.jpg", cg.joined(pics, a.height))
        print(name, json.dumps({k: {m: v[m] for m in ("mean_L", "L_std", "black_point", "white_point", "mean_chroma")}
                                for k, v in numbers.items()}), flush=True)
    return 0


def cmd_finalists(a):
    """The best table of each tonemapper and the best grading, best first."""
    best = {}
    for path in sorted(Path(a.dir).glob("*.json")):
        r = load_result(path)
        lk = r["look"]
        k = lk["tonemapper"] if lk["carrier"] == "table" else "grading"
        v = float(np.mean(list(r["sample_scores"].values())))
        best[k] = min(best.get(k, (1e9, "")), (v, path.stem))
    for v, name in sorted(best.values()):
        print(name)
    return 0


def cmd_check(a):
    for path in a.results:
        r = load_result(path)
        print(f"== {r['name']}")
        if r["look"]["carrier"] == "table":
            print("table against the exact grade (1/255):", table_error(r["look"]))
        for s in (0.25, 0.5, 0.75, 1.0):
            print(f"-- strength {s:g}")
            for name, row in checks(r["look"], s).items():
                print(f"{name:<13} " + "  ".join(f"{k} {v:g}" for k, v in row.items()))
    return 0


def cmd_bake(a):
    hdr_shot.write_lut(a.out, bake(load_result(a.result)["look"], a.strength))
    print(a.out)
    return 0


GAME_LOOK = Path(cg.ROOT, "crates/ocw-render/src/colour/vivid.json")


def cmd_vivid(a):
    """Writes the game's look ("Vivid color mode" at 100 %) with texels the
    game has to make from it (`ocw_render::colour::vivid`)."""
    r = load_result(a.result)
    lk = r["look"]
    if (lk["tonemapper"], lk["carrier"]) != (TODAY, "table"):
        raise SystemExit(f"{a.result}: the game takes a table of {TODAY}")
    r5 = lambda v: [round(float(x), 5) for x in v]  # noqa: E731
    lk = {**lk, "exposure": round(lk["exposure"], 5),
          "grade": {k: r5(v) if isinstance(v, list) else v for k, v in lk["grade"].items()}}
    out = {"name": "vivid", "look": lk, "from": a.source, "check": vivid_check(lk)}
    text = json.dumps(out, indent=1)
    Path(a.out).write_text(re.sub(r"\[\s+([-\d.,\s]+?)\s+\]", lambda m: "[" + " ".join(m[1].split()) + "]", text) + "\n")
    print(a.out)
    return 0


def vivid_check(lk):
    """Texels over the whole table: [red, green, blue index] and colour."""
    t, rng = bake(lk), np.random.default_rng(7)
    places = [[0, 0, 0], [20, 20, 20], [34, 34, 34], [63, 63, 63], *rng.integers(18, 50, (44, 3)).tolist()]
    return [{"at": p, "rgb": [round(float(v), 5) for v in t[p[2], p[1], p[0]]]} for p in places]


def test_look():
    """A strong grade for tests: every part away from neutral."""
    g = copy.deepcopy(neutral_display())
    g["lightness"] = [0.0, -0.05, -0.08, -0.06, 0.0, 0.05, 0.06, 0.05, 0.03, 0.01, -0.01]
    g["gain_by_lightness"] = [0.1, 0.4, 0.5, 0.5, 0.4, 0.2, 0.1, 0.0]
    g["gain_by_chroma"] = [0.1, 0.1, 0.05, 0.0, -0.1, -0.15, -0.2]
    g["gain_by_hue"] = [0.1 * math.sin(i) for i in range(SECTORS)]
    g["turn_by_hue"] = [0.12 * math.cos(1.3 * i) for i in range(SECTORS)]
    g["tint"] = [-0.004, 0.002]
    return look(TODAY, 0.5, "table", g, 0.0)


def cmd_test_table(a):
    hdr_shot.write_lut(a.out, bake(test_look()))
    print(a.out)
    return 0


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = p.add_subparsers(dest="cmd", required=True)

    def cmd(name, fn, text):
        c = sub.add_parser(name, help=text)
        c.set_defaults(fn=fn)
        return c

    c = cmd("prepare", cmd_prepare, "the fitting samples of runs with HDR captures")
    c.add_argument("runs", nargs="*", metavar="RUN[=WEIGHT]")
    c.add_argument("--originals", metavar="DIR[=WEIGHT]", help="the folder of the pictures that were graded")
    c.add_argument("--flat", metavar="RUN", help="the runs' shots without the ground and wall textures")
    c.add_argument("--out", required=True)
    c = cmd("fit", cmd_fit, "fit looks to the edits")
    c.add_argument("data")
    c.add_argument("--out", required=True)
    c.add_argument("--tonemapper", default=",".join(TONEMAPPERS))
    c.add_argument("--key", default=",".join(f"{k:g}" for k in KEYS))
    c.add_argument("--carrier", default=",".join(CARRIERS))
    c.add_argument("--names", help="result names instead of the three lists, e.g. tony-key0.5-table,agx-key0-table")
    c.add_argument("--exposure", choices=("free", "one"), default="free")
    c.add_argument("--start", metavar="DIR", help="start from the results (exposure free) in this folder")
    c.add_argument("--loo", action="store_true", help="also leave out each shot in turn")
    c.add_argument("--without", default="", metavar="KIND,...", help="leave out surfaces, e.g. road,ground")
    c.add_argument("--steps", type=int, default=24)
    c.add_argument("--jobs", type=int, default=max(1, (os.cpu_count() or 2) // 2))
    c = cmd("evaluate", cmd_evaluate, "score the full pictures")
    c.add_argument("results", nargs="+")
    c.add_argument("--run", required=True)
    c.add_argument("--out")
    c.add_argument("--only", action="append", default=[])
    c.add_argument("--pictures", action="store_true")
    c.add_argument("--height", type=int, default=900)
    c = cmd("apply", cmd_apply, "grade any capture")
    c.add_argument("result")
    c.add_argument("captures", nargs="+")
    c.add_argument("--out", required=True)
    c.add_argument("--strength", default="1")
    c.add_argument("--night", type=float, metavar="S", help="also as at night: today's brightness, the colour at strength S")
    c.add_argument("--height", type=int, default=900)
    c = cmd("finalists", cmd_finalists, "the names of the best table per tonemapper and the best grading")
    c.add_argument("dir")
    c = cmd("check", cmd_check, "synthetic ramps")
    c.add_argument("results", nargs="+")
    c = cmd("distance", cmd_distance, "how far looks are from the first one")
    c.add_argument("data")
    c.add_argument("results", nargs="+")
    c = cmd("bake", cmd_bake, "the graded table (KTX2)")
    c.add_argument("result")
    c.add_argument("out")
    c.add_argument("--strength", type=float, default=1.0)
    c = cmd("vivid", cmd_vivid, "write a look into the game (Vivid color mode)")
    c.add_argument("result")
    c.add_argument("--source", default="", help="the run it comes from, kept in the file")
    c.add_argument("--out", default=str(GAME_LOOK))
    c = cmd("test-table", cmd_test_table, "a strongly graded table for make test-hdr-shot")
    c.add_argument("out")
    a = p.parse_args(argv)
    return a.fn(a)


if __name__ == "__main__":
    sys.exit(main())
