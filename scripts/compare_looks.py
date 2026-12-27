#!/usr/bin/env python3
"""Colour looks side by side in the game (spec 11.4.5 *Looks in the app*;
realism plan C2b).

    compare_looks.py render --out RUN [--looks NAME[=FILE][@S],...] [--sets SET,...] [--only GLOB,...]
        Bakes the looks (scripts/colour-looks/*.json or FILE) into
        RUN/tables/ and renders every shot once per look with
        `look.table`: RUN/SET/LOOK/hdr/SHOT.{png,ocwhdr}. `today` is "Vivid
        color mode" at 0 %, `vivid` the game's own; `@S` a strength in %
        (vivid@50).
    compare_looks.py report RUN
        RUN/pictures/SHOT-LOOK.jpg, SHOT-joined.jpg (the user's edit with
        them where there is one) and RUN/report.{json,txt}: the distance to
        the edits (colour_grade.score), what the looks do to each picture,
        and the game against the emulator.

The sets: `edits` the seven graded shots as they were graded (without the
ground and wall textures), `edits-textured` the same with them, as the
released app draws them, `more` seven other places and `dark` the moonlight.

**The game against the emulator.** Every picture comes with the light before
the tonemapper of its own frame, so the emulator (hdr_shot.py) says what the
table should have made of it: `same frame`. `from today` takes the light of
the `today` run instead: what the previews of the fit showed; it also has
what differs between two runs (a rider who creeps on).

`scripts/compare-looks.sh` runs both on a GPU build machine. numpy, Pillow.
"""
import argparse
import json
import os
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import numpy as np  # noqa: E402

import colour_fit as cf  # noqa: E402
import colour_grade as cg  # noqa: E402
import hdr_shot  # noqa: E402

LOOKS = Path(cg.ROOT, "scripts/colour-looks")
FIT_SCENES = Path(cg.ROOT, "scripts/colour-fit-scenes.toml")
EDITS = "snow*,green-hills,dry-summit,village-low-sun"
MORE = "forest-road,town-noon,coast,teide,rain,golden-hour,night"
# set: scene file, shots, with textures
SETS = {"more": (cg.SCENES, MORE, True), "dark": (FIT_SCENES, "moonlight-ride,overcast", True),
        "edits": (cg.SCENES, EDITS, False), "edits-textured": (cg.SCENES, EDITS, True)}
TITLES = {"today": "Vivid color mode 0 %", "vivid": "Vivid color mode 100 %",
          "tony": "TonyMcMapface + table", "agx": "AgX + table",
          "neutral": "Khronos PBR Neutral + table", "edit": "The user's edit"}
# The tonemapper whose table slot takes a baked look.
SLOT = "BlenderFilmic"


def parse_look(text):
    """`tony`, `tony=FILE`, `tony@50` → (name, file or None, strength)."""
    text, _, s = text.partition("@")
    name, _, file = text.partition("=")
    strength = float(s) if s else 100.0
    if not 0 <= strength <= 100:
        raise ValueError(f"{text}: a strength from 0 to 100, not {s}")
    if name == "today":
        return name, None, 0.0
    if name == "vivid" and not file:
        return name if strength == 100 else f"{name}{strength:g}", None, strength
    if not file:
        found = sorted(LOOKS.glob(f"{name}-*.json"))
        if len(found) != 1:
            raise ValueError(f"{len(found)} looks {name}-*.json in {LOOKS}")
        file = str(found[0])
    return name if strength == 100 else f"{name}{strength:g}", file, strength


def cmd_render(a):
    run = Path(a.out).resolve()
    (run / "tables").mkdir(parents=True, exist_ok=True)
    looks = {}
    for name, file, strength in map(parse_look, a.looks.split(",")):
        looks[name] = {"look": None, "table": None, "strength": strength}
        if file:
            r = cf.load_result(file)
            table = run / "tables" / f"{Path(file).stem}.ktx2"
            hdr_shot.write_lut(table, cf.bake(r["look"]))
            looks[name] = {"look": r["name"], "table": table.name, "strength": strength}
    info = run / "run.json"
    was = json.loads(info.read_text()) if info.is_file() else {"looks": {}, "sets": []}
    sets = a.sets.split(",")
    info.write_text(json.dumps({
        "sha": cg._head(), "machine": os.environ.get("OCW_COLOUR_MACHINE", ""),
        "looks": {**was["looks"], **looks}, "sets": [*was["sets"], *(s for s in sets if s not in was["sets"])]},
        indent=1) + "\n")
    rc = 0
    for s in sets:
        scenes, shots, textured = SETS[s]
        only = ",".join(sorted({x["name"] for x in cg.load_scenes(scenes, [shots])}
                               & {x["name"] for x in cg.load_scenes(scenes, a.only)}))
        if not only:
            continue
        for name, lk in looks.items():
            cmd = [sys.executable, str(cg.ROOT / "scripts/colour_grade.py"), "--scenes", str(scenes), "render",
                   "--hdr", "--only", only, "--out", str(run / s / name)]
            if textured:
                cmd.append("--materials")
            if not lk["table"]:
                cmd += ["--cmd", f"look.vivid {lk['strength']:g}"]
            else:
                cmd += ["--cmd", f"look.table {run / 'tables' / lk['table']} {lk['strength']:g}"]
            rc = subprocess.run(cmd, cwd=cg.ROOT).returncode or rc
    return rc


# The rows of the ride's note in the middle of the screen ("Offline ...",
# "release and press again to brake"; pixels from the top).
NOTE = (236, 284)


def corners(h, w):
    """True where the capture draws neither its time stamp nor the build nor
    the ride's note."""
    keep = np.ones((h, w), bool)
    keep[slice(*NOTE), w // 5:-(w // 5)] = False
    for x0, y0, x1, y1 in cg.overlay_boxes(w, h):
        keep[int(y0 * h):int(np.ceil(y1 * h)), int(x0 * w):int(np.ceil(x1 * w))] = False
    return keep


def apart(made, shown, keep):
    d = np.abs(made.astype(np.int16) - shown)[keep]
    return {"mean": round(float(d.mean()), 3), "p99.9": round(float(np.percentile(d, 99.9)), 2),
            "max": int(d.max()), "above_2_percent": round(100 * float((d > 2).any(-1).mean()), 4)}


def emulated(path, table):
    header, rgba = hdr_shot.read(path)
    if table is not None:
        header = {**header, "tonemapping": SLOT}
    elif header["tonemapping"] == SLOT:
        raise ValueError(f"{path}: drawn with a table, none given")
    lut = table if table is not None else cf.lut_of(header["tonemapping"])
    tries = [hdr_shot.emulate(header, rgba, lut, r) for r in (False, True)]
    lost = ~np.isfinite(rgba[..., :3]).all(-1)
    return tries, lost


# As in `ocw_render::colour`: the colour left at night, the night's steps.
NIGHT_COLOUR, NIGHT_STEPS = 0.5, 16


def game_table(strength, night):
    """The table of "Vivid color mode" at a strength (0 - 1) and how dark it
    is (0 by day, 1 at night)."""
    look = cf.load_result(cf.GAME_LOOK)["look"]
    a, b = cf.to_oklab(cf.bake(look, 0.0)), cf.to_oklab(cf.bake(look, 1.0))
    colour = strength * (1 - night * (1 - NIGHT_COLOUR))
    return cf.from_oklab(a + np.array([strength * (1 - night), colour, colour], np.float32) * (b - a))


def check(run, folder, name, lk, shot, shown):
    """The game's picture against the emulator's. The game knows how dark it
    is, the capture does not: the best of the night's steps counts."""
    if not lk["table"] and lk["strength"] > 0:
        out = {}
        for night in (0, NIGHT_STEPS, *range(1, NIGHT_STEPS)):
            for what, d in against(folder, name, game_table(lk["strength"] / 100, night / NIGHT_STEPS), shot, shown).items():
                if what not in out or d["mean"] < out[what]["mean"]:
                    out[what] = {**d, "night": night / NIGHT_STEPS}
            if out and out.get("same frame", {"max": 0})["max"] <= 2:
                break
        return out
    table = None
    if lk["table"] and lk["strength"] > 0:
        look = cf.load_result(LOOKS / f"{lk['look']}.json")["look"] if lk["strength"] < 100 else None
        table = (cf.bake(look, lk["strength"] / 100).astype(np.float16).astype(np.float32) if look
                 else hdr_shot.read_lut(run / "tables" / lk["table"]))
    return against(folder, name, table, shot, shown)


def against(folder, name, table, shot, shown):
    out = {}
    for what, capture in (("same frame", folder / name), ("from today", folder / "today")):
        path = capture / "hdr" / f"{shot}.ocwhdr"
        if not path.is_file():
            continue
        tries, lost = emulated(path, table)
        keep = corners(*shown.shape[:2]) & ~lost
        out[what] = min((apart(t, shown, keep) for t in tries), key=lambda d: d["mean"])
    return out


def facts(img, keep):
    """What to look out for: clipped and crushed areas, neon."""
    s = cg.picture_stats(img, keep)
    px = img[keep]
    lab = cg.linear_to_lab(cg.decode(px[::7].astype(np.float64) / 255))
    chroma = np.hypot(lab[:, 1], lab[:, 2])
    return {**{k: s[k] for k in ("mean_L", "L_std", "black_point", "white_point", "mean_chroma")},
            "white_percent": round(100 * float((px >= 254).all(-1).mean()), 2),
            "clipped_channel_percent": round(100 * float((px == 255).any(-1).mean()), 2),
            "black_percent": round(100 * float((lab[:, 0] < 2).mean()), 2),
            "chroma_p99.5": round(float(np.percentile(chroma, 99.5)), 1)}


def captioned(img, text, height):
    from PIL import Image, ImageDraw, ImageFont  # noqa: PLC0415

    pic = Image.fromarray(img)
    k = height / pic.height
    pic = pic.resize((round(pic.width * k), height), Image.LANCZOS)
    bar = max(28, height // 18)
    out = Image.new("RGB", (pic.width, height + bar), (20, 20, 20))
    ImageDraw.Draw(out).text((bar // 3, bar // 6), text, fill=(255, 255, 255), font=ImageFont.load_default(bar * 0.6))
    out.paste(pic, (0, bar))
    return np.asarray(out)


def side_by_side(pics, height=720, columns=2):
    """[(name, picture)] in rows, captions above, white lines between."""
    cells = [captioned(p, TITLES.get(n, n), height) for n, p in pics]
    h, w = cells[0].shape[0], max(c.shape[1] for c in cells)
    rows = []
    for i in range(0, len(cells), columns):
        row = np.full((h, columns * w + 8 * (columns - 1), 3), 255, np.uint8)
        for j, c in enumerate(cells[i:i + columns]):
            row[:, j * (w + 8):j * (w + 8) + c.shape[1]] = c
        rows += [row, np.full((8, row.shape[1], 3), 255, np.uint8)]
    return np.concatenate(rows[:-1])


def picture_of(path):
    """The shot as the user gets it (without the rows above and below
    16 : 9)."""
    img = cg.load_picture(path)
    h, w = img.shape[:2]
    cut = max(0, (h - w * 9 // 16) // 2)
    return img, img[cut:h - cut]


def cmd_report(a):
    run = Path(a.run)
    info = json.loads((run / "run.json").read_text())
    pictures = run / "pictures"
    pictures.mkdir(exist_ok=True)
    report = {"run": info, "shots": {}}
    for s in info["sets"]:
        scenes, shots, textured = SETS[s]
        for scene in cg.load_scenes(scenes, [shots]):
            name, row, pics, box = scene["name"], {}, [], None
            ref = scene.get("reference")
            for look, lk in info["looks"].items():
                png = run / s / look / "hdr" / f"{name}.png"
                if not png.is_file():
                    continue
                full, img = picture_of(png)
                r = {"facts": facts(full, corners(*full.shape[:2])),
                     "emulator": check(run, run / s, look, lk, name, full)}
                if ref:
                    target = cg.load_picture(cg.ROOT / ref["image"])
                    # Every look at the place found with the first one.
                    img, _, mask, box, _ = cg.aligned_pair(full, target, {**ref, "crop": box} if box else ref,
                                                           search=box is None and not textured)
                    kinds = cf.areas(scene, target.shape)
                    d = cg.score(img, target, mask)
                    r["distance"] = {"score": d["score"], "de2000": d["de2000"], "kinds": cf.by_kind(img, target, mask, kinds)}
                pics.append((look, np.asarray(img)))
                row[look] = r
            if not row:
                continue
            if ref:
                pics.append(("edit", np.asarray(target)))
            stem = name + ("-textured" if s == "edits-textured" else "")
            for look, img in pics:
                cg.save_picture(pictures / f"{stem}-{look}.jpg", img)
            cg.save_picture(pictures / f"{stem}-joined.jpg",
                            side_by_side(pics, columns=3 if len(pics) > 4 else 2))
            report["shots"][stem] = {"set": s, "looks": row}
            print(stem, "done", flush=True)
    (run / "report.json").write_text(json.dumps(report, indent=1) + "\n")
    text = tables(report)
    (run / "report.txt").write_text(text + "\n")
    print(text)
    return 0


def tables(report):
    looks = list(report["run"]["looks"])
    out = []

    def mean(v):
        return float(np.mean(v)) if v else float("nan")
    for s, title in (("edits", "as graded (without textures)"), ("edits-textured", "with textures")):
        rows = {k: v["looks"] for k, v in report["shots"].items() if v["set"] == s}
        if not rows:
            continue
        out += [f"== distance to the user's edits, {title}: score (dE2000 mean)",
                f"{'':<28}" + "".join(f"{x:>16}" for x in looks)]
        have = [x for x in looks if all(x in r for r in rows.values())]
        cell = lambda d: f"{d['score']:.2f} ({d['de2000']['mean']:.2f})"  # noqa: E731
        for k, r in rows.items():
            out.append(f"{k:<28}" + "".join(f"{cell(r[x]['distance']) if x in r else '-':>16}" for x in looks))
        out.append(f"{'mean':<28}" + "".join(
            f"{mean([r[x]['distance']['score'] for r in rows.values()]):>8.2f} "
            f"({mean([r[x]['distance']['de2000']['mean'] for r in rows.values()]):.2f})" for x in have))
        out += ["", f"== dE2000 of the mean colour by surface, {title}"]
        for kind in cf.KINDS[1:]:
            v = {x: [r[x]["distance"]["kinds"][kind]["of_means"] for r in rows.values()
                     if kind in r[x]["distance"]["kinds"]] for x in have}
            if any(v.values()):
                out.append(f"{kind:<28}" + "".join(f"{mean(v[x]):>16.1f}" for x in have))
        out.append("")
    out += ["== the pictures", f"{'':<28}{'look':<10}{'mean L*':>8}{'black':>7}{'white':>7}{'chroma':>8}{'top C':>7}"
            f"{'white %':>9}{'clip %':>8}{'black %':>9}   game - emulator, same frame (/255: mean, p99.9, max, % > 2)"
            f" | from today's light"]
    for k, v in report["shots"].items():
        for x, r in v["looks"].items():
            f, e = r["facts"], r["emulator"]
            word = lambda d: f"{d['mean']:.2f} {d['p99.9']:g} {d['max']} {d['above_2_percent']:g}" if d else "-"  # noqa: E731
            out.append(f"{k:<28}{x:<10}{f['mean_L']:>8.1f}{f['black_point']:>7.1f}{f['white_point']:>7.1f}"
                       f"{f['mean_chroma']:>8.1f}{f['chroma_p99.5']:>7.1f}{f['white_percent']:>9.2f}"
                       f"{f['clipped_channel_percent']:>8.2f}{f['black_percent']:>9.2f}   {word(e.get('same frame'))}"
                       f" | {word(e.get('from today'))}")
    return "\n".join(out)


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = p.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("render", help="the shots in every look")
    c.add_argument("--out", required=True)
    c.add_argument("--looks", default="today,tony,agx,neutral")
    c.add_argument("--sets", default=",".join(SETS))
    c.add_argument("--only", action="append", default=[], metavar="GLOB,...")
    c.set_defaults(fn=cmd_render)
    c = sub.add_parser("report", help="the pictures side by side and the numbers")
    c.add_argument("run")
    c.set_defaults(fn=cmd_report)
    a = p.parse_args(argv)
    return a.fn(a)


if __name__ == "__main__":
    sys.exit(main())
