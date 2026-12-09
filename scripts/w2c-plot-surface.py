#!/usr/bin/env python3
"""Solved place surfaces (spec 4.8.10 W2c (2b-3)) from `world-builder
road-places --at=X,Z --json OUT`.

w2c-plot-surface.py places.json OUTDIR NAME:EDGE[,EDGE…] …

For each NAME:EDGES the place holding all those edges is drawn:
  NAME-surface-plan.png    the solved heights coloured over the mesh, with
                           contour lines every 0.25 m, the outline, the
                           holes, the mouth rows and the members' centre
                           lines (north up)
  NAME-profile-EDGE.png    a side profile along the longest member (or the
                           first EDGE given with --through): the place's
                           surface (ridden = drawn), today's ridden height
                           and the profile, with the hand-over zones
Run on a build machine with numpy and matplotlib.
"""
import json
import os
import sys

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt  # noqa: E402
import matplotlib.tri as mtri  # noqa: E402
import numpy as np  # noqa: E402

places = json.load(open(sys.argv[1]))
out = sys.argv[2]
os.makedirs(out, exist_ok=True)


def find(edges):
    for p in places:
        have = {m["edge"] for m in p["members"]}
        if all(e in have for e in edges):
            return p
    raise SystemExit(f"no place with edges {edges}")


def ring_xy(r):
    pts = np.array(r["pts"] + [r["pts"][0]])
    return pts[:, 0], pts[:, 1]


for arg in sys.argv[3:]:
    name, spec = arg.split(":")
    edges = [int(e) for e in spec.split(",")]
    p = find(edges)
    s = p["surface"]
    v = np.array(s["vertices"])
    t = np.array(s["triangles"])
    if len(v) == 0:
        print(f"{name}: not solved ({s['failed']})")
        continue
    x, h, z = v[:, 0], v[:, 1], v[:, 2]
    # North up: z grows to the south in the package frame? The package's
    # z is north (the projection's y); plot as is, x east, z north.
    tri = mtri.Triangulation(x, z, t)
    fig, ax = plt.subplots(figsize=(10, 9), dpi=130)
    levels = np.arange(np.floor(h.min() * 4) / 4, np.ceil(h.max() * 4) / 4 + 0.25, 0.05)
    tc = ax.tricontourf(tri, h, levels=levels, cmap="viridis")
    cl = ax.tricontour(tri, h, levels=np.arange(levels[0], levels[-1] + 0.01, 0.25),
                       colors="white", linewidths=0.6, alpha=0.8)
    ax.clabel(cl, fmt="%.2f", fontsize=6)
    ax.triplot(tri, color="k", lw=0.12, alpha=0.25)
    for r in p["outer"]:
        ax.plot(*ring_xy(r), color="k", lw=1.0)
    for r in p["holes"]:
        hx, hz = ring_xy(r)
        ax.fill(hx, hz, color="#f1f3f5", zorder=3)
        ax.plot(hx, hz, color="#c2255c", lw=1.0, zorder=4)
    for r in p.get("painted", []):
        ax.plot(*ring_xy(r), color="#f08c00", lw=0.8, ls="--", zorder=4)
    for m in s["mouths"]:
        (a, b) = m["row"]
        ax.plot([a[0], b[0]], [a[1], b[1]], color="#e8590c", lw=2.2, zorder=5)
    for m in p["members"]:
        pts = np.array(m["points"])
        ax.plot(pts[:, 0], pts[:, 1], color="w", lw=0.5, ls=":", zorder=4)
    pad = 5
    ax.set_xlim(x.min() - pad, x.max() + pad)
    ax.set_ylim(z.min() - pad, z.max() + pad)
    ax.set_aspect("equal")
    cb = fig.colorbar(tc, ax=ax, shrink=0.8)
    cb.set_label("height (m)")
    ax.set_xlabel("x (m, package frame)")
    ax.set_ylabel("z (m)")
    ax.set_title(
        f"{name}: solved surface – {len(v)} points, {len(t)} triangles, "
        f"{s['hard']} hard (mouth rows, orange), {s['data']} on roads, {s['free']} free\n"
        f"hard rows off ≤ {s['hard_dev_m']:.4f} m, grade at the hand-over off ≤ {s['slope_dev']:.4f}, "
        f"against today ≤ {s['to_today_max']:.3f} m",
        fontsize=9,
    )
    fig.tight_layout()
    fig.savefig(f"{out}/{name}-surface-plan.png")
    plt.close(fig)
    print(f"{out}/{name}-surface-plan.png")

    # Profiles along the given edges' members (or the longest).
    prof = {q["edge"]: q for q in s["profiles"]}
    through = edges[:1] if len(sys.argv) > 3 else []
    long = max(s["profiles"], key=lambda q: len(q["rows"]))["edge"]
    for e in dict.fromkeys(through + [long]):
        q = prof[e]
        rows = [r for r in q["rows"] if r[1] is not None]
        if not rows:
            continue
        a = np.array([[r[0], r[1], r[2] if r[2] is not None else np.nan,
                       r[3] if r[3] is not None else np.nan] for r in rows], dtype=float)
        fig, (ax, ax2) = plt.subplots(2, 1, figsize=(10, 6), dpi=130, sharex=True,
                                      gridspec_kw={"height_ratios": [3, 1.3]})
        ax.plot(a[:, 0], a[:, 3], color="#adb5bd", lw=1.2, label="the edge's profile (5 m samples)")
        ax.plot(a[:, 0], a[:, 2], color="#1971c2", lw=1.2, ls="--", label="today's ridden height (junction surfaces)")
        ax.plot(a[:, 0], a[:, 1], color="#e8590c", lw=1.6, label="the place's surface (ridden = drawn)")
        s0, s1 = q["rows"][0][0], q["rows"][-1][0]
        span = min(1.5, (s1 - s0) / 2)
        for k, (op, se) in enumerate(zip(q["open"], [s0, s1])):
            if op:
                lo, hi = (se, se + span) if k == 0 else (se - span, se)
                for axx in (ax, ax2):
                    axx.axvspan(lo, hi, color="#ffd8a8", alpha=0.6, lw=0)
        ax.set_ylabel("height (m)")
        ax.legend(fontsize=8, loc="best")
        ax.set_title(f"{name}: side profile along edge {e} (run {s0:.1f} – {s1:.1f} m; hand-over zones shaded)",
                     fontsize=9)
        ax2.plot(a[:, 0], (a[:, 1] - a[:, 2]) * 100, color="#c2255c", lw=1.2)
        ax2.axhline(0, color="k", lw=0.5)
        ax2.set_ylabel("surface − today (cm)")
        ax2.set_xlabel("s along the edge (m)")
        fig.tight_layout()
        fig.savefig(f"{out}/{name}-profile-{e}.png")
        plt.close(fig)
        print(f"{out}/{name}-profile-{e}.png")
