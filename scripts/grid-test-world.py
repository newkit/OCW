#!/usr/bin/env python3
"""A made-up test world across a UTM zone border (spec 4.7.4 S-3a, 4.7.5 E3).

    grid-test-world.py [OUT] [--seam LON]

The seam is 6 E (31N / 32N, the default) or 12 E (`--seam 12`: 32N / 33N,
the one-world plan's zone seam of stage E3, where the ride frame rebases
2 km past the meridian). Writes into OUT (default data/grid-test/):
`made-up.osm.pbf` (made-up roads and villages, not real map data), the
synthetic SRTM3 tiles on both sides of the meridian (`N47E005.hgt` and
`N47E006.hgt` at 6 E, `N47E011.hgt` and `N47E012.hgt` at 12 E; rolling
hills), and `whole.poly` (the region; the packages take the two sides of
the meridian with `--bbox`). `scripts/grid-test-world.sh` builds a UTM
package per zone from them and cuts both into grid files. Test data only:
never published, never copied to kiosks or the deploy server.

The PBF is written without compression (raw blobs), which every reader
accepts.
"""

import math
import os
import struct
import sys

ARGS = [a for a in sys.argv[1:] if not a.startswith("--seam")]
OUT = ARGS[0] if ARGS and not ARGS[0].replace(".", "").isdigit() else "data/grid-test"
LAT0 = 47.50
LON0 = 6.00
for i, a in enumerate(sys.argv):
    if a == "--seam" and i + 1 < len(sys.argv):
        LON0 = float(sys.argv[i + 1])
    elif a.startswith("--seam="):
        LON0 = float(a.split("=", 1)[1])


def varint(v):
    out = bytearray()
    while True:
        b = v & 0x7F
        v >>= 7
        if v:
            out.append(b | 0x80)
        else:
            out.append(b)
            return bytes(out)


def zigzag(v):
    return (v << 1) ^ (v >> 63)


def key(field, wire):
    return varint((field << 3) | wire)


def field_bytes(field, b):
    return key(field, 2) + varint(len(b)) + b


def field_varint(field, v):
    return key(field, 0) + varint(v)


def packed(field, vs):
    return field_bytes(field, b"".join(varint(v) for v in vs))


class Strings:
    def __init__(self):
        self.table = [""]
        self.index = {"": 0}

    def id(self, s):
        if s not in self.index:
            self.index[s] = len(self.table)
            self.table.append(s)
        return self.index[s]

    def encode(self):
        return b"".join(field_bytes(1, s.encode()) for s in self.table)


def block(nodes, ways):
    """nodes: (id, lat, lon, tags); ways: (id, refs, tags)."""
    st = Strings()
    group = bytearray()
    for nid, lat, lon, tags in nodes:
        n = field_varint(1, zigzag(nid))
        if tags:
            n += packed(2, [st.id(k) for k, _ in tags])
            n += packed(3, [st.id(v) for _, v in tags])
        n += field_varint(8, zigzag(round(lat * 1e7)))
        n += field_varint(9, zigzag(round(lon * 1e7)))
        group += field_bytes(1, n)
    for wid, refs, tags in ways:
        w = field_varint(1, wid)
        w += packed(2, [st.id(k) for k, _ in tags])
        w += packed(3, [st.id(v) for _, v in tags])
        prev = 0
        deltas = []
        for r in refs:
            deltas.append(zigzag(r - prev))
            prev = r
        w += packed(8, deltas)
        group += field_bytes(3, w)
    return field_bytes(1, st.encode()) + field_bytes(2, bytes(group))


def blob(kind, payload):
    b = field_bytes(1, payload) + field_varint(2, len(payload))
    header = field_bytes(1, kind) + field_varint(3, len(b))
    return struct.pack(">I", len(header)) + header + b


def header_block():
    hb = field_bytes(4, b"OsmSchema-V0.6") + field_bytes(4, b"DenseNodes")
    hb += field_bytes(16, b"OCW made-up grid test")
    return hb


def hills(lat, lon):
    """Rolling hills, 380 – 620 m, a valley along the main road."""
    x = (lon - LON0) * 75.2  # km east
    y = (lat - LAT0) * 111.2  # km north
    h = 470
    h += 70 * math.sin(x / 2.3) * math.cos(y / 3.1)
    h += 45 * math.sin((x + y) / 1.7 + 0.6)
    h += 25 * math.cos(x / 0.9 - y / 1.3)
    h += 0.9 * min(abs(y) * 30, 90)  # the valley floor near y = 0
    return h


def write_hgt(lat0, lon0, path):
    n = 1201
    out = bytearray()
    for r in range(n):
        lat = lat0 + 1 - r / (n - 1)
        for c in range(n):
            lon = lon0 + c / (n - 1)
            out += struct.pack(">h", int(round(hills(lat, lon))))
    with open(path, "wb") as f:
        f.write(out)


def poly(path, name, w, s, e, n):
    with open(path, "w") as f:
        f.write(f"{name}\n1\n")
        for lon, lat in [(w, s), (e, s), (e, n), (w, n), (w, s)]:
            f.write(f"   {lon:.6f}   {lat:.6f}\n")
        f.write("END\nEND\n")


def world():
    nodes, ways = [], []
    nid = [1000]

    def node(lat, lon, tags=()):
        nid[0] += 1
        nodes.append((nid[0], lat, lon, list(tags)))
        return nid[0]

    coords = {}

    def road(wid, name, cls, pts, joins=()):
        """pts: (lat, lon); a point next to a node of a road in `joins`
        becomes that node (the roads meet in a junction)."""
        refs = []
        for lat, lon in pts:
            refs.append(node(lat, lon))
            coords[refs[-1]] = (lat, lon)
        for other in joins:
            best = None
            for i, r in enumerate(refs):
                la, lo = coords[r]
                for o in other:
                    ola, olo = coords[o]
                    d = math.hypot((la - ola) * 111.2, (lo - olo) * 75.2)
                    if best is None or d < best[0]:
                        best = (d, i, o)
            refs[best[1]] = best[2]
        ways.append((wid, refs, [("highway", cls), ("name", name)]))
        return refs

    def wiggle(a, b, steps, amp, phase):
        (la, lo), (lb, lob) = a, b
        out = []
        for i in range(steps + 1):
            t = i / steps
            lat = la + (lb - la) * t
            lon = lo + (lob - lo) * t
            off = amp * math.sin(t * math.pi * 3 + phase) if 0 < i < steps else 0
            # sideways to the road's direction
            dx, dy = (lob - lo) * 75.2, (lb - la) * 111.2
            l = math.hypot(dx, dy) or 1
            lat += off * dx / l / 111.2
            lon -= off * dy / l / 75.2
            out.append((lat, lon))
        return out

    # The main road, west to east across the seam (about 15 km).
    main = road(1, "Ada-Landstrasse", "secondary",
                wiggle((47.500, LON0 - 0.100), (47.503, LON0 + 0.100), 300, 0.25, 0.3))
    # A road north-south crossing it east of the border, and one west of it.
    bea = road(2, "Bea-Weg", "tertiary",
               wiggle((47.455, LON0 + 0.030), (47.545, LON0 + 0.035), 200, 0.3, 1.1), [main])
    cleo = road(3, "Cleo-Steige", "tertiary",
                wiggle((47.540, LON0 - 0.045), (47.460, LON0 - 0.040), 200, 0.35, 2.0), [main])
    # A second crossing of the border further north, between the two.
    road(4, "Dora-Weg", "unclassified",
         wiggle((47.530, LON0 - 0.043), (47.532, LON0 + 0.033), 150, 0.2, 0.9), [cleo, bea])
    # Villages (made-up names).
    for lat, lon, name in [
        (47.501, LON0 - 0.075, "Adaville"),
        (47.503, LON0 - 0.015, "Beaumont-sur-Grille"),
        (47.502, LON0 + 0.018, "Cleodorf"),
        (47.531, LON0 + 0.050, "Dorahausen"),
        (47.470, LON0 - 0.042, "Emmaweiler"),
    ]:
        node(lat, lon, [("place", "village"), ("name", name), ("population", "800")])
    return nodes, ways, main


def main():
    os.makedirs(OUT, exist_ok=True)
    nodes, ways, _ = world()
    pbf = blob(b"OSMHeader", header_block()) + blob(b"OSMData", block(nodes, ways))
    with open(os.path.join(OUT, "made-up.osm.pbf"), "wb") as f:
        f.write(pbf)
    seam = int(round(LON0))
    for lon0 in (seam - 1, seam):
        write_hgt(47, lon0, os.path.join(OUT, f"N47E{lon0:03d}.hgt"))
    # One region for both packages (each built with --bbox for its side, so
    # the roads beyond the meridian are context and the heights agree).
    poly(os.path.join(OUT, "whole.poly"), "made-up", LON0 - 0.12, 47.44, LON0 + 0.12, 47.56)
    print(f"made-up grid test world across {LON0:g} E in {OUT}: {len(nodes)} nodes, {len(ways)} ways")


if __name__ == "__main__":
    main()
