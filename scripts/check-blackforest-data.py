#!/usr/bin/env python3
"""Checks the Black Forest source data of scripts/fetch-pilot.sh (spec 4.7.3 K0).

    scripts/check-blackforest-data.py [DATA_DIR] [--box S,W,N,E] [--inner S,W,N,E]

1. Every source of the data folder has a row with a licence in SOURCES.md.
2. The DTM covers every km tile of the box: voids are listed, split into
   tiles in a 2 km LGL tile that does not exist (outside Baden-Wuerttemberg,
   marked *.404) and tiles inside Baden-Wuerttemberg without data; the SRTM
   tiles that fill them are checked.
3. The LoD2 download covers the box (every 2 km tile is a zip or a 404).

Exit code 0 when 1 holds and no void lies inside Baden-Wuerttemberg.
Needs target/release/world-builder (dem-tiles).
"""
import glob
import math
import os
import re
import subprocess
import sys

# The decided box of spec 4.7.3 and its margin (fetch-pilot.sh KA_BOX).
BOX = "48.41,7.81,49.34,8.94"
INNER = "48.45,7.85,49.30,8.90"
WB = "target/release/world-builder"


def tiles(box, size, phase="0,0"):
    out = subprocess.run(
        [WB, "dem-tiles", "--crs", "utm32", "--bbox", box, "--size", str(size), "--phase", phase],
        check=True, capture_output=True, text=True).stdout.split()
    return {tuple(map(int, t.split("_"))) for t in out}


def srtm_names(box):
    s, w, n, e = map(float, box.split(","))
    return [f"N{la:02d}E{lo:03d}" for la in range(math.floor(s), math.floor(n) + 1)
            for lo in range(math.floor(w), math.floor(e) + 1)]


def main():
    args = sys.argv[1:]
    box, inner = BOX, INNER
    if "--box" in args:
        i = args.index("--box"); box = args[i + 1]; del args[i:i + 2]
    if "--inner" in args:
        i = args.index("--inner"); inner = args[i + 1]; del args[i:i + 2]
    d = args[0] if args else "data/blackforest"
    ok = True

    # 1. licence rows
    text = open(f"{d}/SOURCES.md", encoding="utf-8").read()
    rows = [l for l in text.splitlines() if l.startswith("| ") and not l.startswith("| File") and not l.startswith("| Folder") and not l.startswith("|---")]
    for r in rows:
        cols = [c.strip() for c in r.strip().strip("|").split("|")]
        if len(cols) < 3 or not cols[-1] or cols[-1] == "-":
            if "(not used)" not in r:
                print("NO LICENCE:", r[:100]); ok = False
    need = ["freiburg-regbez.osm.pbf", "karlsruhe-regbez.osm.pbf", "stuttgart-regbez.osm.pbf",
            "freiburg-regbez.poly", "karlsruhe-regbez.poly", "stuttgart-regbez.poly", "dgm1/", "lod2/"]
    need += [f"{n}.hgt" for n in srtm_names(box)]
    need += [f"imagery/{x}" for x in ("1-lgl-dop20", "sentinel-2")] + ["forest/", "crops/"]
    for n in need:
        if not any(n in r for r in rows):
            print("NO ROW FOR:", n); ok = False
    print(f"licences: {len(rows)} rows, {'all with a licence' if ok else 'PROBLEMS above'}")

    # 2. DTM coverage per km tile
    have = set()
    for f in glob.glob(f"{d}/dgm1/dgm1_32_*_1_bw_*.tif"):
        m = re.match(r"dgm1_32_(\d+)_(\d+)_", os.path.basename(f))
        have.add((int(m[1]), int(m[2])))
    gone = set()  # 2 km tiles outside Baden-Wuerttemberg
    for f in glob.glob(f"{d}/dgm1-zip/*.404"):
        m = re.match(r"dgm1_32_(\d+)_(\d+)_", os.path.basename(f))
        gone.add((int(m[1]), int(m[2])))
    srtm_ok = all(os.path.exists(f"{d}/{n}.hgt") for n in srtm_names(box))
    for label, b in (("inner box " + inner, inner), ("box with margin " + box, box)):
        want = tiles(b, 1000)
        voids = sorted(want - have)
        outside, inside = [], []
        for e, n in voids:
            t2 = (e if e % 2 else e - 1, n - n % 2)
            (outside if t2 in gone else inside).append((e, n))
        print(f"DTM {label}: {len(want)} km tiles, {len(want) - len(voids)} with DGM1, "
              f"{len(outside)} void outside Baden-Wuerttemberg (SRTM fills: {srtm_ok}), "
              f"{len(inside)} void inside Baden-Wuerttemberg")
        if inside:
            print("  voids inside BW:", " ".join(f"{e}_{n}" for e, n in inside[:60]))
        if b == inner and inside:
            ok = False
    # 3. LoD2
    lod = tiles(box, 2000, "1000,0")
    got = {tuple(map(int, re.match(r"LoD2_32_(\d+)_(\d+)_", os.path.basename(f)).groups()))
           for f in glob.glob(f"{d}/lod2/LoD2_32_*_2_bw.zip")}
    nf = {tuple(map(int, re.match(r"LoD2_32_(\d+)_(\d+)_", os.path.basename(f)).groups()))
          for f in glob.glob(f"{d}/lod2/*.404")}
    miss = sorted(lod - got - nf)
    print(f"LoD2: {len(lod)} tiles of 2 km, {len(got)} zips, {len(nf)} outside Baden-Wuerttemberg, {len(miss)} not fetched")
    if miss:
        ok = False
    sys.exit(0 if ok else 1)


main()
