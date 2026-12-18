#!/usr/bin/env python3
"""The pieces of a two-pass world build (spec 4.7.3 Q7 (C)) from a run
config (scripts/two-pass/*.conf): their boxes and the borders between them.

    scripts/two-pass/plan.py CONF pieces    -> NAME S,W,N,E        (one per line)
    scripts/two-pass/plan.py CONF borders   -> A B lat=LAT:W:E | lon=LON:S:N
    scripts/two-pass/plan.py CONF around    -> LAT,LON             (the far view's centres)

The config's BOX (S,W,N,E) is cut along LAT_CUTS / LON_CUTS (degrees), or
along the UTM graph-block lines UTM_ROWS (northing, km) / UTM_COLS
(easting, km) of zone UTM_ZONE (default 32): a row line becomes the
latitude it has at the box's middle easting, a column line the longitude
at the box's middle northing (pieces are latitude/longitude boxes: a tile
belongs to the piece its middle lies in, `roads_cmd::own_tile`). The outer
pieces reach OUTER_DEG (default 0.05) beyond BOX, so the whole region's
margin tiles belong to a piece too. Pieces are named rRcC, row 0 south,
column 0 west. Only lines strictly inside the box cut it. The borders are
given inside BOX (where both pieces have ground), for the seam tool.

The far view built before the pieces (the driver's publish-each mode, spec
4.7 *One build driver*) has no built tiles to measure its rings from: its
centres are a lattice of AROUND_KM (4 km, the far view's L1 square) over
the pieces' whole area, so it covers the same L1 / L2 / L3 squares as the
far view of the finished world (`world-builder lod --around`).
"""
import math
import re
import sys


def conf_vars(path):
    """KEY=VALUE lines of a shell config (quotes stripped; no expansion)."""
    out = {}
    with open(path, encoding="utf-8") as f:
        lines = f.read().splitlines()
    for line in lines:
        m = re.match(r'^\s*([A-Z_][A-Z0-9_]*)=(.*)$', line)
        if not m:
            continue
        v = m.group(2).split(" #")[0].strip()
        if len(v) >= 2 and v[0] == v[-1] and v[0] in "\"'":
            v = v[1:-1]
        out[m.group(1)] = v
    return out


A, F, K0 = 6378137.0, 1 / 298.257223563, 0.9996


def utm_to_latlon(zone, e, n):
    """Inverse transverse Mercator (northern hemisphere), degrees."""
    e2 = F * (2 - F)
    ep2 = e2 / (1 - e2)
    x, y = e - 500000.0, n
    mu = y / K0 / (A * (1 - e2 / 4 - 3 * e2**2 / 64 - 5 * e2**3 / 256))
    e1 = (1 - math.sqrt(1 - e2)) / (1 + math.sqrt(1 - e2))
    p1 = (mu + (3 * e1 / 2 - 27 * e1**3 / 32) * math.sin(2 * mu)
          + (21 * e1**2 / 16 - 55 * e1**4 / 32) * math.sin(4 * mu)
          + (151 * e1**3 / 96) * math.sin(6 * mu) + (1097 * e1**4 / 512) * math.sin(8 * mu))
    c1 = ep2 * math.cos(p1)**2
    t1 = math.tan(p1)**2
    n1 = A / math.sqrt(1 - e2 * math.sin(p1)**2)
    r1 = A * (1 - e2) / (1 - e2 * math.sin(p1)**2)**1.5
    d = x / (n1 * K0)
    lat = p1 - (n1 * math.tan(p1) / r1) * (
        d**2 / 2 - (5 + 3 * t1 + 10 * c1 - 4 * c1**2 - 9 * ep2) * d**4 / 24
        + (61 + 90 * t1 + 298 * c1 + 45 * t1**2 - 252 * ep2 - 3 * c1**2) * d**6 / 720)
    lon = (d - (1 + 2 * t1 + c1) * d**3 / 6
           + (5 - 2 * c1 + 28 * t1 - 3 * c1**2 + 8 * ep2 + 24 * t1**2) * d**5 / 120) / math.cos(p1)
    return math.degrees(lat), (zone - 1) * 6 - 180 + 3 + math.degrees(lon)


def latlon_to_utm(zone, lat, lon):
    """Forward by Newton steps on the inverse (well below a metre)."""
    e, n = 500000.0, lat * 110950.0
    for _ in range(30):
        la, lo = utm_to_latlon(zone, e, n)
        la_e, lo_e = utm_to_latlon(zone, e + 1.0, n)
        la_n, lo_n = utm_to_latlon(zone, e, n + 1.0)
        a, b, c, d = la_e - la, la_n - la, lo_e - lo, lo_n - lo
        r0, r1 = lat - la, lon - lo
        det = a * d - b * c
        de, dn = (r0 * d - r1 * b) / det, (a * r1 - c * r0) / det
        e, n = e + de, n + dn
        if abs(de) + abs(dn) < 1e-4:
            break
    return e, n


def plan(c):
    s, w, n, e = (float(x) for x in c["BOX"].split(","))
    outer = float(c.get("OUTER_DEG", "0.05"))
    if c.get("UTM_ROWS") or c.get("UTM_COLS"):
        zone = int(c.get("UTM_ZONE", "32"))
        me, mn = latlon_to_utm(zone, (s + n) / 2, (w + e) / 2)
        lats = [utm_to_latlon(zone, me, float(r) * 1000)[0] for r in c.get("UTM_ROWS", "").split()]
        lons = [utm_to_latlon(zone, float(k) * 1000, mn)[1] for k in c.get("UTM_COLS", "").split()]
    else:
        lats = [float(x) for x in c.get("LAT_CUTS", "").split()]
        lons = [float(x) for x in c.get("LON_CUTS", "").split()]
    lats = [round(x, 5) for x in sorted(lats) if s < x < n]
    lons = [round(x, 5) for x in sorted(lons) if w < x < e]
    rows = [round(s - outer, 5)] + lats + [round(n + outer, 5)]
    cols = [round(w - outer, 5)] + lons + [round(e + outer, 5)]
    pieces = {}
    for r in range(len(rows) - 1):
        for k in range(len(cols) - 1):
            pieces[(r, k)] = (rows[r], cols[k], rows[r + 1], cols[k + 1])
    borders = []
    for (r, k), b in sorted(pieces.items()):
        if (r + 1, k) in pieces:  # along a line of latitude
            borders.append((f"r{r}c{k}", f"r{r+1}c{k}", f"lat={b[2]}:{max(b[1], w)}:{min(b[3], e)}"))
        if (r, k + 1) in pieces:  # along a meridian
            borders.append((f"r{r}c{k}", f"r{r}c{k+1}", f"lon={b[3]}:{max(b[0], s)}:{min(b[2], n)}"))
    return pieces, borders


AROUND_KM = 4.0


def around(c, step_km=AROUND_KM):
    """The far view's centres: (lat, lon) on a lattice of step_km over
    BOX and its outer margin, the edges included."""
    s, w, n, e = (float(x) for x in c["BOX"].split(","))
    outer = float(c.get("OUTER_DEG", "0.05"))
    s, w, n, e = s - outer, w - outer, n + outer, e + outer
    dlat = step_km / 111.2
    dlon = step_km / (111.2 * math.cos(math.radians((s + n) / 2)))
    rows = max(1, math.ceil((n - s) / dlat))
    cols = max(1, math.ceil((e - w) / dlon))
    return [(round(s + (n - s) * r / rows, 5), round(w + (e - w) * k / cols, 5))
            for r in range(rows + 1) for k in range(cols + 1)]


def main():
    if len(sys.argv) != 3 or sys.argv[2] not in ("pieces", "borders", "around"):
        print(__doc__, file=sys.stderr)
        return 2
    if sys.argv[2] == "around":
        for la, lo in around(conf_vars(sys.argv[1])):
            print(f"{la:.5f},{lo:.5f}")
        return 0
    pieces, borders = plan(conf_vars(sys.argv[1]))
    if sys.argv[2] == "pieces":
        for (r, k), b in sorted(pieces.items()):
            print(f"r{r}c{k} " + ",".join(f"{x:.5f}" for x in b))
    else:
        for a, b, spec in borders:
            print(a, b, spec)
    return 0


if __name__ == "__main__":
    sys.exit(main())
