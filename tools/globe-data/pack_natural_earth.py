#!/usr/bin/env python3
"""Packs Natural Earth's land polygons and country borders into the globe's
compact file (spec 4.7.4 R-3, Q2 (a): the region picker's globe, shipped
with both apps so it works offline).

Input: the unzipped 1:50m shapefiles of Natural Earth 5.1 (land 4.1.0, borders 5.1.0; public domain,
https://www.naturalearthdata.com/about/terms-of-use/):

    ne_50m_land/ne_50m_land.shp                                   (physical)
    ne_50m_admin_0_boundary_lines_land/ne_50m_admin_0_boundary_lines_land.shp (cultural)

from https://naciscdn.org/naturalearth/50m/physical/ne_50m_land.zip and
.../50m/cultural/ne_50m_admin_0_boundary_lines_land.zip.

Usage:
    python3 -I tools/globe-data/pack_natural_earth.py SRC_DIR assets/globe/natural-earth-50m.bin

Format (read by `ocw_client::globe::natural_earth`; everything after the
8-byte magic is zlib-deflated):

    b"OCWGLB01"
    zlib(
        varint ring_count, then per land ring: varint n, n points
        varint strip_count, then per border strip: varint n, n points
    )

A point is (lon, lat) in units of 1/1000 degree, zigzag-varint deltas
from the previous point of the same ring or strip (the first from 0, 0).
Consecutive points that quantize to the same value are dropped. No
dependencies beyond the standard library (a small .shp reader).
"""

import struct
import sys
import zlib
from pathlib import Path

SCALE = 1000.0  # units per degree


def read_shp(path):
    """The parts of every record of a polyline (3) or polygon (5) .shp."""
    data = Path(path).read_bytes()
    file_len = struct.unpack(">i", data[24:28])[0] * 2
    shape_type = struct.unpack("<i", data[32:36])[0]
    if shape_type not in (3, 5):
        raise SystemExit(f"{path}: shape type {shape_type}, want 3 or 5")
    parts_out = []
    pos = 100
    while pos < file_len:
        _num, length = struct.unpack(">ii", data[pos : pos + 8])
        rec = data[pos + 8 : pos + 8 + length * 2]
        pos += 8 + length * 2
        st = struct.unpack("<i", rec[0:4])[0]
        if st == 0:
            continue
        num_parts, num_points = struct.unpack("<ii", rec[36:44])
        parts = list(struct.unpack(f"<{num_parts}i", rec[44 : 44 + 4 * num_parts]))
        pts_at = 44 + 4 * num_parts
        pts = [
            struct.unpack("<dd", rec[pts_at + 16 * i : pts_at + 16 * i + 16])
            for i in range(num_points)
        ]
        parts.append(num_points)
        for a, b in zip(parts, parts[1:]):
            parts_out.append(pts[a:b])
    return parts_out


def varint(n, out):
    while True:
        b = n & 0x7F
        n >>= 7
        if n:
            out.append(b | 0x80)
        else:
            out.append(b)
            return


def zigzag(n):
    return (n << 1) ^ (n >> 63)


def quantize(part):
    q = []
    for lon, lat in part:
        p = (round(lon * SCALE), round(lat * SCALE))
        if not q or q[-1] != p:
            q.append(p)
    return q


def write_parts(parts, out, min_points):
    kept = [q for q in (quantize(p) for p in parts) if len(q) >= min_points]
    varint(len(kept), out)
    n_points = 0
    for q in kept:
        varint(len(q), out)
        px, py = 0, 0
        for x, y in q:
            varint(zigzag(x - px), out)
            varint(zigzag(y - py), out)
            px, py = x, y
        n_points += len(q)
    return len(kept), n_points


def main():
    if len(sys.argv) != 3:
        raise SystemExit(__doc__)
    src = Path(sys.argv[1])
    land = read_shp(src / "ne_50m_land" / "ne_50m_land.shp")
    borders = read_shp(
        src / "ne_50m_admin_0_boundary_lines_land" / "ne_50m_admin_0_boundary_lines_land.shp"
    )
    body = bytearray()
    rings, ring_pts = write_parts(land, body, 4)
    strips, strip_pts = write_parts(borders, body, 2)
    packed = b"OCWGLB01" + zlib.compress(bytes(body), 9)
    Path(sys.argv[2]).write_bytes(packed)
    print(
        f"{rings} land rings ({ring_pts} points), {strips} border strips "
        f"({strip_pts} points): {len(body)} B raw, {len(packed)} B packed"
    )


if __name__ == "__main__":
    main()
