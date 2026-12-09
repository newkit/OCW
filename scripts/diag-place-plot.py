#!/usr/bin/env python3
"""Plans of a place as drawn (W2c place diagnosis, place 2528), from the dump
of `place_diag_dump` (crates/ocw-render/src/place_mesh/diag_tests.rs).

  diag-place-plot.py DUMP.json OUT_PREFIX [--zoom x,z,r,name]... [--section x0,z0,x1,z1,name]...
      [--title TEXT]

Writes OUT_PREFIX-plan.png (the whole box: drawn road surfaces and terrain
coloured by height, the place's outline, mouths, the strips' end rows, the
junction surfaces, the lamps), OUT_PREFIX-lowered.png (how far the drawing
lowered the terrain under the place), one OUT_PREFIX-NAME.png per --zoom
(heights written at the points) and one OUT_PREFIX-NAME.png per --section
(heights along a line: drawn terrain, package terrain, road surfaces).
North is up (−z), east right (+x)."""
import json
import math
import sys

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.collections import PolyCollection
from matplotlib.colors import Normalize

KIND = {0: "surface", 1: "wall", 2: "shoulder", 3: "kerb", 4: "sidewalk", 5: "crossing"}


def args():
    a = sys.argv[1:]
    dump, out = a[0], a[1]
    zooms, sections, title = [], [], ""
    i = 2
    while i < len(a):
        if a[i] == "--zoom":
            x, z, r, n = a[i + 1].split(",")
            zooms.append((float(x), float(z), float(r), n))
        elif a[i] == "--section":
            x0, z0, x1, z1, n = a[i + 1].split(",")
            sections.append(((float(x0), float(z0)), (float(x1), float(z1)), n))
        elif a[i] == "--title":
            title = a[i + 1]
        i += 2
    return dump, out, zooms, sections, title


def tri_h(t, p):
    (ax, ay, az), (bx, by, bz), (cx, cy, cz) = t[0], t[1], t[2]
    d = (bz - cz) * (ax - cx) + (cx - bx) * (az - cz)
    if abs(d) < 1e-12:
        return None
    l0 = ((bz - cz) * (p[0] - cx) + (cx - bx) * (p[1] - cz)) / d
    l1 = ((cz - az) * (p[0] - cx) + (ax - cx) * (p[1] - cz)) / d
    l2 = 1 - l0 - l1
    if min(l0, l1, l2) < -1e-6:
        return None
    return l0 * ay + l1 * by + l2 * cy


def terrain_h(d, p):
    """The drawn terrain's height at p (the grid's triangles as drawn) and the package's."""
    sp = d["spacing"]
    pts = {}
    for x, z, ho, hd, i, k, tx, tz in d["terrain"]:
        pts[(round(x / sp), round(z / sp))] = (ho, hd, x, z)
    i0, k0 = math.floor(p[0] / sp), math.floor(p[1] / sp)
    q = [pts.get((i0 + a, k0 + b)) for a, b in ((0, 0), (1, 0), (0, 1), (1, 1))]
    if any(v is None for v in q):
        return None, None
    tx, tz = p[0] / sp - i0, p[1] / sp - k0
    out = []
    for j in (1, 0):
        h00, h10, h01, h11 = (v[j] for v in q)
        if tx + tz <= 1:
            out.append(h00 + tx * (h10 - h00) + tz * (h01 - h00))
        else:
            out.append(h11 + (1 - tx) * (h01 - h11) + (1 - tz) * (h10 - h11))
    return out[0], out[1]


def draw(ax, d, box, norm, cmap, labels):
    (x0, x1, z0, z1) = box
    inb = lambda x, z: x0 - 3 <= x <= x1 + 3 and z0 - 3 <= z <= z1 + 3
    # Terrain: each grid point a square of the spacing, coloured by its drawn height.
    sp = d["spacing"]
    polys, cols = [], []
    for x, z, ho, hd, i, k, tx, tz in d["terrain"]:
        if not inb(x, z):
            continue
        h = sp / 2
        polys.append([(x - h, -(z - h)), (x + h, -(z - h)), (x + h, -(z + h)), (x - h, -(z + h))])
        cols.append(cmap(norm(hd)))
    ax.add_collection(PolyCollection(polys, facecolors=cols, edgecolors="none", alpha=0.55, zorder=1))
    # Road triangles by kind: surfaces coloured by height, the rest grey.
    polys, cols, ecs = [], [], []
    for t in d["road_tris"]:
        a, b, c, kind = t
        if not any(inb(q[0], q[2]) for q in (a, b, c)):
            continue
        if kind in (1, 5):
            continue
        h = (a[1] + b[1] + c[1]) / 3
        polys.append([(q[0], -q[2]) for q in (a, b, c)])
        cols.append(cmap(norm(h)) if kind == 0 else (0.75, 0.72, 0.65, 0.9))
        ecs.append((0, 0, 0, 0.12) if kind == 0 else (0.4, 0.4, 0.4, 0.3))
    ax.add_collection(PolyCollection(polys, facecolors=cols, edgecolors=ecs, linewidths=0.3, zorder=2))
    # Edges' centre lines.
    for e in d["edges"]:
        p = e["points"]
        ax.plot([q[0] for q in p], [-q[1] for q in p], color="#333", lw=0.6, ls=":", zorder=4)
        if labels:
            m = p[len(p) // 2]
            if inb(m[0], m[1]):
                ax.text(m[0], -m[1], f'e{e["edge"]}', fontsize=7, color="#222", zorder=9, clip_on=True)
    # Junction surfaces (outline of their triangles' union, drawn as edges).
    for v in d["vertices"]:
        pa = v.get("patch")
        if not pa:
            continue
        vs = pa["v"]
        for t in pa["t"]:
            q = [vs[i] for i in t] + [vs[t[0]]]
            ax.plot([w[0] for w in q], [-w[2] for w in q], color="#8a2be2", lw=0.3, alpha=0.5, zorder=3)
        if labels and inb(v["at"][0], v["at"][1]):
            ax.plot(v["at"][0], -v["at"][1], "o", ms=4, mfc="none", mec="#8a2be2", zorder=9)
            ax.text(v["at"][0], -v["at"][1], f' v{v["v"]}' + (f' (place {pa["place"]})' if pa["place"] is not None else ""),
                    fontsize=7, color="#5a1a9e", zorder=9, clip_on=True)
    # Places: outer rings, holes, mouths.
    for pl in d["places"]:
        for ring in pl["outer"]:
            q = ring["pts"] + ring["pts"][:1]
            ax.plot([w[0] for w in q], [-w[1] for w in q], color="k", lw=1.4, zorder=6)
            for j, tag in enumerate(ring["tags"]):
                if tag.startswith("M"):
                    a, b = ring["pts"][j], ring["pts"][(j + 1) % len(ring["pts"])]
                    ax.plot([a[0], b[0]], [-a[1], -b[1]], color="#e0218a", lw=2.4, zorder=7)
        for ring in pl["holes"]:
            q = ring["pts"] + ring["pts"][:1]
            ax.plot([w[0] for w in q], [-w[1] for w in q], color="k", lw=1.0, ls="--", zorder=6)
        if labels:
            c = pl["centre"]
            ax.text(c[0], -c[1], f'place {pl["index"]}', fontsize=8, color="k", weight="bold", zorder=9, clip_on=True)
    # Strips' rows: the end rows of each piece (where it meets a place).
    for s in d["strips"]:
        rows = s["rows"]
        if not rows:
            continue
        for side in (0, 1):
            ax.plot([r[side][0] for r in rows], [-r[side][2] for r in rows], color="#1f5fbf", lw=0.8, zorder=5)
        for r in (rows[0], rows[-1]):
            ax.plot([r[0][0], r[1][0]], [-r[0][2], -r[1][2]], color="#1f5fbf", lw=2.0, zorder=7)
    # Lamps.
    for l in d["lamps"]:
        if l["src"] == "lamp":
            f = l["foot"]
            on = bool(l.get("drawn_surfaces"))
            ax.plot(f[0], -f[2], "*", ms=13, mfc="#ffd400" if not on else "#ff3b00", mec="k", zorder=10)
            ax.annotate("", xy=(f[0] + 1.5 * l["toward"][0], -(f[2] + 1.5 * l["toward"][1])), xytext=(f[0], -f[2]),
                        arrowprops=dict(arrowstyle="->", lw=0.8), zorder=10)
        elif l["src"] == "osm_node":
            ax.plot(l["pos"][0], -l["pos"][1], "x", ms=8, color="#ff3b00", zorder=10)


def main():
    dump, out, zooms, sections, title = args()
    d = json.load(open(dump))
    c, r = d["at"], d["r"]
    hs = [t[i][1] for t in d["road_tris"] for i in range(3) if t[3] == 0]
    hs += [t[3] for t in d["terrain"]]
    hs = sorted(hs)
    norm = Normalize(hs[int(0.02 * len(hs))], hs[int(0.98 * len(hs))])
    cmap = plt.get_cmap("viridis")

    def fig_for(box, name, labels, heights=None, sub=""):
        fig, ax = plt.subplots(figsize=(11, 11), dpi=110)
        ax.set_facecolor("#f4f1ea")
        draw(ax, d, box, norm, cmap, labels)
        if heights:
            heights(ax)
        ax.set_xlim(box[0], box[1])
        ax.set_ylim(-box[3], -box[2])
        ax.set_aspect("equal")
        ax.set_xlabel("x (m, east)")
        ax.set_ylabel("−z (m, north)")
        sm = plt.cm.ScalarMappable(norm=norm, cmap=cmap)
        fig.colorbar(sm, ax=ax, shrink=0.6, label="height (m): road surfaces and drawn terrain")
        ax.set_title((title + " – " if title else "") + sub, fontsize=10)
        fig.tight_layout()
        fig.savefig(f"{out}-{name}.png")
        plt.close(fig)
        print(f"{out}-{name}.png")

    fig_for((c[0] - r, c[0] + r, c[1] - r, c[1] + r), "plan", True,
            sub="plan: road surfaces (coloured by height), kerbs/verges grey, place outline black, mouths pink, "
                "strip pieces blue (thick: end rows), junction surfaces violet, lamps ★ (red: on a drawn road surface)")
    # Lowered terrain.
    fig, ax = plt.subplots(figsize=(11, 11), dpi=110)
    ax.set_facecolor("#f4f1ea")
    sp = d["spacing"]
    polys, vals = [], []
    for x, z, ho, hd, i, k, tx, tz in d["terrain"]:
        h = sp / 2
        polys.append([(x - h, -(z - h)), (x + h, -(z - h)), (x + h, -(z + h)), (x - h, -(z + h))])
        vals.append(hd - ho)
    pc = PolyCollection(polys, array=vals, cmap="RdBu", norm=Normalize(-4, 4), edgecolors="none", zorder=1)
    ax.add_collection(pc)
    for pl in d["places"]:
        for ring in pl["outer"]:
            q = ring["pts"] + ring["pts"][:1]
            ax.plot([w[0] for w in q], [-w[1] for w in q], color="k", lw=1.2, zorder=6)
    for s in d["strips"]:
        if s["rows"]:
            for side in (0, 1):
                ax.plot([q[side][0] for q in s["rows"]], [-q[side][2] for q in s["rows"]], color="#1f5fbf", lw=0.8)
    ax.set_xlim(c[0] - r, c[0] + r)
    ax.set_ylim(-(c[1] + r), -(c[1] - r))
    ax.set_aspect("equal")
    fig.colorbar(pc, ax=ax, shrink=0.6, label="drawn terrain − package terrain (m)")
    ax.set_title((title + " – " if title else "") + "terrain lowered under the places by the drawing", fontsize=10)
    fig.tight_layout()
    fig.savefig(f"{out}-lowered.png")
    plt.close(fig)
    print(f"{out}-lowered.png")

    for (x, z, rr, name) in zooms:
        box = (x - rr, x + rr, z - rr, z + rr)

        def heights(ax, box=box):
            for tx_, tz_, ho, hd, i, k, a, b in d["terrain"]:
                if box[0] <= tx_ <= box[1] and box[2] <= tz_ <= box[3]:
                    ax.plot(tx_, -tz_, "s", ms=3, color="k", zorder=8)
                    ax.text(tx_, -tz_, f"{hd:.2f}\n({ho:.2f})", fontsize=6, color="#5a3d00", zorder=8, ha="center", va="top", clip_on=True)
            for pl in d["places"]:
                for ring in pl["outer"]:
                    for j, q in enumerate(ring["pts"]):
                        if box[0] <= q[0] <= box[1] and box[2] <= q[1] <= box[3]:
                            ax.text(q[0], -q[1], ring["tags"][j], fontsize=6, color="#e0218a", zorder=9, clip_on=True)
            for s in d["strips"]:
                if not s["rows"]:
                    continue
                for rw in (s["rows"][0], s["rows"][-1]):
                    for q in rw:
                        if box[0] <= q[0] <= box[1] and box[2] <= q[2] <= box[3]:
                            ax.text(q[0], -q[2], f"{q[1]:.2f}", fontsize=7, color="#1f5fbf", weight="bold", zorder=9, clip_on=True)
            for l in d["lamps"]:
                if l["src"] == "lamp":
                    f = l["foot"]
                    if box[0] <= f[0] <= box[1] and box[2] <= f[2] <= box[3]:
                        ax.text(f[0], -f[2], f'  lamp y {f[1]:.2f}\n  surfaces {[round(h, 2) for h in l["drawn_surfaces"]]}',
                                fontsize=7, zorder=11, clip_on=True)

        fig_for(box, name, True, heights, sub=f"{name}: terrain points with drawn (package) heights, strip end-row corner heights blue")

    for (a, b, name) in sections:
        L = math.hypot(b[0] - a[0], b[1] - a[1])
        n = int(L / 0.05)
        xs, td, to, roads = [], [], [], []
        tris = [t for t in d["road_tris"] if t[3] == 0]
        for j in range(n + 1):
            t = j / n
            p = (a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t)
            hd, ho = terrain_h(d, p)
            xs.append(t * L)
            td.append(hd)
            to.append(ho)
            for tr in tris:
                h = tri_h(tr[:3], p)
                if h is not None:
                    roads.append((t * L, h))
        fig, ax = plt.subplots(figsize=(11, 4.5), dpi=110)
        ax.plot(xs, to, color="#999", lw=1, ls="--", label="package terrain")
        ax.plot(xs, td, color="#6b4f1d", lw=1.6, label="drawn terrain")
        if roads:
            ax.plot([r_[0] for r_ in roads], [r_[1] for r_ in roads], ".", ms=2, color="#1f5fbf", label="drawn road surfaces")
        ax.set_xlabel(f"m from ({a[0]:.1f}, {a[1]:.1f}) to ({b[0]:.1f}, {b[1]:.1f})")
        ax.set_ylabel("height (m)")
        ax.legend()
        ax.grid(alpha=0.3)
        ax.set_title((title + " – " if title else "") + f"section {name}", fontsize=10)
        fig.tight_layout()
        fig.savefig(f"{out}-{name}.png")
        plt.close(fig)
        print(f"{out}-{name}.png")


if __name__ == "__main__":
    main()
