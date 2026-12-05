#!/usr/bin/env python3
"""Finds garbled screenshots (spec 11.4, browser tests): pictures whose
3D view is GPU memory in a tiled layout read back as if it were another
layout – a mosaic of 32 – 128 px blocks in the scene's colours, full of
broken-up speckle, while the HTML on top of it is sharp.

    python3 scripts/shot_check.py FILE_OR_DIR …        lists the garbled pictures (exit 1 if any)
    python3 scripts/shot_check.py --all FILE_OR_DIR …  every picture with its numbers
    python3 scripts/shot_check.py --tsv FILE_OR_DIR …  machine-readable: path, verdict, numbers

The browser tests (scripts/test-web.py's `Cdp.screenshot`, used by
web_ui_test.py and the others) check every screenshot with `check_bytes`
before they write it and retake it through the fallback path when it is
garbled (`guarded_shot`), so a garbled picture is never stored as if it
were fine.

The measure – the swizzle's fingerprint: in a rendered picture the edges
fall on every column and row alike, whatever the column number modulo 8.
Memory read with the wrong swizzle is made of nested 8, 4 and 2 px
blocks (Z order) whose pixels come in pairs: the edge energy of the
columns ≡ 0 (mod 8) is two to three times the mean ("boundary"), the
columns ≡ 4 get more than those ≡ 2 or 6 ("nesting"), and the odd
columns get about half of the even ones' ("odd/even" ≈ 0.3 – 0.55,
"pairs"; renders ≈ 0.9 – 1.1, text and dithering included). Rows show
the same. A picture is garbled when the whole picture has the
fingerprint (`scrambled`) or at least GARBLED_REGIONS of its 256 px
regions with edges have it (the 3D view partly covered by HTML).
Pictures magnified 2× without smoothing (close-up crops) have pairs but
no nesting; JPEG blocking has the boundary but no pairs – both pass.

Decoding: Pillow if it is installed, else ffmpeg (`decode_gray`); without
either the check says `unknown` and the tests keep the picture with a
warning. Pure Python otherwise (no numpy): about 0.3 s per 1280×720.
"""

import argparse
import io
import os
import shutil
import subprocess
import sys

sys.dont_write_bytecode = True

REGION = 256
PERIOD = 8
# Thresholds of the swizzle signature (see the module text and
# `scrambled`): the odd columns' share of the horizontal edges, the
# strongest odd phase against the even ones, the nesting of the blocks
# and the block boundary's share. The mosaics of 2026-11-30 – 12-03:
# odd/even 0.32 – 0.52, pairs 0.5 – 0.7, nesting 1.12 – 1.4, boundaries
# 2.1 – 4.3 / 1.8 – 3.8; renders: odd/even 0.85 – 1.1, nesting ≈ 1 (a
# 2× magnified close-up with JPEG noise: up to 1.07).
ODD_EVEN = 0.75
PAIRS = 0.8
NESTING = 1.10
BOUNDARY_X = 1.6
BOUNDARY_Y = 1.3
# A region is judged when its edges add up to this much per pixel (flat
# sky, fog and empty panels are left out: there is nothing to see).
MIN_ACTIVITY = 3.0
# A picture is garbled when the whole picture shows the signature or
# this many regions do (a partly covered 3D view).
GARBLED_REGIONS = 2
# Pictures smaller than this (either side) are not judged.
MIN_SIDE = 64
EXTS = (".jpg", ".jpeg", ".png", ".webp")


def _ratio(a, b):
    return a / b if b else 1.0


def _turned(h):
    """The phase profile `h` starting at its strongest phase."""
    p = max(range(len(h)), key=lambda i: h[i])
    return list(h[p:]) + list(h[:p])


def signature(hx, hy):
    """The fingerprint's numbers from the edge energy per column (`hx`) /
    row (`hy`) phase modulo PERIOD: odd/even, the boundaries x / y, the
    pairs (the strongest odd column phase over the weakest even one but
    the boundary) and the nesting (phase 4 over phases 2 and 6, x and y
    averaged). Each profile is first turned so its strongest phase is
    the boundary: the 3D view need not start at the picture's corner (a
    canvas below a bar, a clipped shot)."""
    hx = _turned(hx)
    hy = _turned(hy)
    oe = _ratio(sum(hx[1::2]), sum(hx[0::2]))
    bx = _ratio(hx[0] * (PERIOD - 1), sum(hx[1:]))
    by = _ratio(hy[0] * (PERIOD - 1), sum(hy[1:]))
    pairs = _ratio(max(hx[1::2]), min(hx[2], hx[4], hx[6]))
    nest = (_ratio(2 * hx[4], hx[2] + hx[6]) + _ratio(2 * hy[4], hy[2] + hy[6])) / 2
    return {"odd_even": oe, "boundary_x": bx, "boundary_y": by, "pairs": pairs, "nesting": nest}


def scrambled(sig):
    """The mosaic: pixel pairs (every odd column phase weak), nested 2 / 4 /
    8 px blocks with the 8 px boundary strongest, in both directions. A
    picture magnified 2× or 4× without smoothing has the pairs but not the
    nesting (all its even phases alike); JPEG blocking has the boundary
    but not the pairs."""
    return (sig["odd_even"] < ODD_EVEN and sig["pairs"] < PAIRS and sig["nesting"] > NESTING
            and sig["boundary_x"] > BOUNDARY_X and sig["boundary_y"] > BOUNDARY_Y)


def score_gray(w, h, px, step=2):
    """The numbers of one picture: `px` its 8-bit grey pixels row by row
    (bytes, w × h). Every `step`-th band of PERIOD rows is measured, the
    vertical edges at every `step`-th column."""
    if len(px) < w * h:
        raise ValueError(f"{len(px)} bytes for {w}×{h}")
    if w < MIN_SIDE or h < MIN_SIDE:
        # Icons and thumbnails: too few blocks to tell (a 16 px pixel-art
        # icon has pairs and an 8 px grid of its own).
        return {"width": w, "height": h, "verdict": "ok", "reason": f"smaller than {MIN_SIDE} px"}
    nrx = (w + REGION - 1) // REGION
    regions = {}
    gx = [0] * PERIOD
    gy = [0] * PERIOD
    for y in range(1, h):
        if (y // PERIOD) % step:
            continue  # every step-th band of PERIOD rows: all row phases
        r0 = px[(y - 1) * w:y * w]
        r1 = px[y * w:(y + 1) * w]
        ry = y // REGION
        py = y % PERIOD
        for rx in range(nrx):
            x0 = rx * REGION
            x1 = min(w, x0 + REGION)
            hx = [0] * PERIOD
            for ph in range(PERIOD):
                s = 0
                for x in range(x0 + ph if x0 + ph else PERIOD, x1, PERIOD):
                    d = r1[x] - r1[x - 1]
                    s += d if d >= 0 else -d
                hx[ph] = s
            dy = 0
            for x in range(x0, x1, step):
                d = r1[x] - r0[x]
                dy += d if d >= 0 else -d
            reg = regions.get((ry, rx))
            if reg is None:
                reg = regions[(ry, rx)] = ([0] * PERIOD, [0] * PERIOD, [0])
            for ph in range(PERIOD):
                reg[0][ph] += hx[ph]
                gx[ph] += hx[ph]
            reg[1][py] += dy * step
            gy[py] += dy * step
            reg[2][0] += (x1 - x0) * step
    judged = bad = 0
    for hx, hy, n in regions.values():
        if (sum(hx) + sum(hy)) / max(1, n[0]) < MIN_ACTIVITY:
            continue
        judged += 1
        if scrambled(signature(hx, hy)):
            bad += 1
    sig = signature(gx, gy)
    garbled = scrambled(sig) or bad >= GARBLED_REGIONS
    out = {"width": w, "height": h}
    out.update({k: round(v, 3) for k, v in sig.items()})
    out.update({"regions": judged, "scrambled": bad, "verdict": "garbled" if garbled else "ok"})
    return out


def _pil_gray(data):
    try:
        from PIL import Image
    except ImportError:
        return None
    im = Image.open(io.BytesIO(data)).convert("L")
    return im.width, im.height, im.tobytes()


def _png_size(data):
    if data[:8] == b"\x89PNG\r\n\x1a\n" and len(data) >= 24:
        return int.from_bytes(data[16:20], "big"), int.from_bytes(data[20:24], "big")
    return None


def _jpeg_size(data):
    i = 2
    while i + 9 < len(data):
        if data[i] != 0xFF:
            i += 1
            continue
        marker = data[i + 1]
        if marker in (0xD8, 0x01) or 0xD0 <= marker <= 0xD7 or marker == 0xFF:
            i += 1 if marker == 0xFF else 2
            continue
        seg = int.from_bytes(data[i + 2:i + 4], "big")
        if marker in (0xC0, 0xC1, 0xC2, 0xC3, 0xC5, 0xC6, 0xC7, 0xC9, 0xCA, 0xCB, 0xCD, 0xCE, 0xCF):
            return int.from_bytes(data[i + 7:i + 9], "big"), int.from_bytes(data[i + 5:i + 7], "big")
        i += 2 + seg
    return None


def image_size(data):
    """(width, height) of a JPEG or PNG from its header (None otherwise)."""
    return _png_size(data) or _jpeg_size(data)


def _ffmpeg_gray(data):
    ffmpeg = shutil.which("ffmpeg")
    size = image_size(data)
    if not ffmpeg or not size:
        return None
    r = subprocess.run([ffmpeg, "-v", "error", "-i", "pipe:0", "-f", "rawvideo", "-pix_fmt", "gray",
                        "pipe:1"], input=data, capture_output=True, timeout=60)
    w, h = size
    if r.returncode != 0 or len(r.stdout) < w * h:
        return None
    return w, h, r.stdout[:w * h]


def decode_gray(data, extra=()):
    """(w, h, grey bytes) of an encoded picture, or None when neither
    Pillow, ffmpeg nor one of `extra` (more decoders, e.g. the page's)
    can decode it here."""
    for dec in (_pil_gray, _ffmpeg_gray, *extra):
        try:
            g = dec(data)
        except Exception:  # noqa: BLE001 – a broken file is "unknown", not a crash
            g = None
        if g:
            return g
    return None


def check_bytes(data, extra=()):
    """The numbers of an encoded picture; verdict `ok`, `garbled` or
    `unknown` (cannot decode here)."""
    g = decode_gray(data, extra)
    if g is None:
        return {"verdict": "unknown", "reason": "no decoder here (Pillow, ffmpeg, the page)"}
    return score_gray(*g)


class GarbledScreenshot(Exception):
    """A screenshot that stayed garbled through the retake and the
    fallbacks (not a RuntimeError: callers that retry those must not
    retry this)."""


# The page decodes a picture (base64, %s) on a CPU 2D canvas and returns
# JSON [w, h, base64 grey bytes] – for machines without Pillow / ffmpeg.
PAGE_DECODE_JS = """(async (b64) => {
  const bin = atob(b64);
  const u = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) u[i] = bin.charCodeAt(i);
  const bmp = await createImageBitmap(new Blob([u]));
  const c = new OffscreenCanvas(bmp.width, bmp.height);
  const g = c.getContext("2d", {willReadFrequently: true});
  g.drawImage(bmp, 0, 0);
  const d = g.getImageData(0, 0, c.width, c.height).data;
  const out = new Uint8Array(c.width * c.height);
  for (let i = 0; i < out.length; i++) out[i] = (d[4 * i] * 77 + d[4 * i + 1] * 150 + d[4 * i + 2] * 29) >> 8;
  let s = "";
  for (let i = 0; i < out.length; i += 0x8000) s += String.fromCharCode.apply(null, out.subarray(i, i + 0x8000));
  return JSON.stringify([c.width, c.height, btoa(s)]);
})(%s)"""

# The app's own screenshot (its `screenshot` command: the frame read back
# on the GPU that drew it) caught from window.ocwDownload before it
# becomes a download (and before window.ocwDownloads lists it); base64
# JPEG, or null without a running app or after 8 s.
APP_CAPTURE_JS = """(async () => {
  if (!window.ocw || !window.ocw.console || !window.ocwDownload) return null;
  const orig = window.ocwDownload;
  const acts = window.ocwActivities;
  const origSave = acts && acts.save;
  let got = null;
  window.ocwDownload = (name, mime, bytes) => {
    if (!got && String(mime).startsWith("image/")) { got = bytes; return; }
    return orig(name, mime, bytes);
  };
  // With an activities folder chosen the capture goes there instead.
  if (origSave) acts.save = (path, mime, bytes) => {
    if (!got && String(mime).startsWith("image/")) { got = bytes; return "download"; }
    return origSave.call(acts, path, mime, bytes);
  };
  try {
    window.ocw.console("screenshot");
    const t0 = performance.now();
    while (!got && performance.now() - t0 < 8000) await new Promise((r) => setTimeout(r, 50));
  } finally {
    window.ocwDownload = orig;
    if (origSave) acts.save = origSave;
  }
  if (!got) return null;
  let s = "";
  for (let i = 0; i < got.length; i += 0x8000) s += String.fromCharCode.apply(null, got.subarray(i, i + 0x8000));
  return btoa(s);
})()"""


def check_file(path):
    with open(path, "rb") as f:
        return check_bytes(f.read())


def guarded_shot(take, fallbacks=(), check=check_bytes, retries=1, log=None):
    """A screenshot that is not garbled: `take()` returns the encoded
    picture; it is checked, taken again `retries` times when garbled, then
    each of `fallbacks` (functions returning an encoded picture or None)
    is tried. Returns (data, info): info has the verdict of the picture
    returned, `source` (`capture`, `retake N` or `fallback N`) and the
    verdicts of the garbled attempts. When every attempt is garbled the
    last one is returned with verdict `garbled` – the caller fails."""
    attempts = []
    data = last = None
    tries = [("capture", take)] + [(f"retake {i + 1}", take) for i in range(retries)] + [
        (f"fallback {i + 1}", f) for i, f in enumerate(fallbacks)]
    for source, fn in tries:
        try:
            got = fn()
        except Exception as e:  # noqa: BLE001 – a fallback that cannot run is skipped
            attempts.append({"source": source, "verdict": "error", "error": str(e)})
            continue
        if not got:
            attempts.append({"source": source, "verdict": "none"})
            continue
        data = got
        c = check(data)
        c["source"] = source
        if c["verdict"] != "garbled":
            if attempts:
                c["garbled_attempts"] = attempts
            return data, c
        attempts.append(c)
        last = c
        if log:
            log(f"screenshot garbled ({source}: {describe(c)})")
    # The last garbled picture's numbers (it is the one returned).
    info = dict(last) if data is not None else {"verdict": "none", "source": "capture"}
    info["garbled_attempts"] = attempts
    return data, info


def describe(r):
    """One line of a check's numbers."""
    if "odd_even" not in r:
        return r.get("reason") or r.get("error") or r["verdict"]
    return (f"odd/even {r['odd_even']}, pairs {r['pairs']}, nesting {r['nesting']}, boundaries "
            f"{r['boundary_x']} / {r['boundary_y']}, {r['scrambled']} of {r['regions']} regions scrambled")


def pictures(paths):
    for p in paths:
        if os.path.isdir(p):
            for root, dirs, files in os.walk(p):
                dirs.sort()
                for f in sorted(files):
                    if f.lower().endswith(EXTS):
                        yield os.path.join(root, f)
        else:
            yield p


def _one(path):
    try:
        return path, check_file(path)
    except Exception as e:  # noqa: BLE001
        return path, {"verdict": "unknown", "reason": str(e)}


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("paths", nargs="+")
    ap.add_argument("--all", action="store_true", help="print every picture, not only the garbled")
    ap.add_argument("--tsv", action="store_true",
                    help="tab-separated: path, verdict, odd/even, pairs, nesting, boundary x, boundary y, scrambled regions, regions")
    ap.add_argument("-j", "--jobs", type=int, default=1, help="pictures checked in parallel")
    a = ap.parse_args(argv)
    files = list(pictures(a.paths))
    if a.jobs > 1:
        import multiprocessing
        with multiprocessing.Pool(a.jobs) as pool:
            results = pool.imap(_one, files, chunksize=4)
            bad = _report(results, a)
    else:
        bad = _report(map(_one, files), a)
    return 1 if bad else 0


def _report(results, a):
    bad = 0
    for path, r in results:
        g = r["verdict"] == "garbled"
        bad += g
        if a.tsv:
            print("\t".join([path, r["verdict"]] + [str(r.get(k, "")) for k in (
                "odd_even", "pairs", "nesting", "boundary_x", "boundary_y", "scrambled", "regions")]),
                  flush=True)
        elif g or a.all:
            print(f"{r['verdict']:8} {path}  ({describe(r)})", flush=True)
    return bad


if __name__ == "__main__":
    sys.exit(main())
