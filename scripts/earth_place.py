#!/usr/bin/env python3
"""The places of the picture and memory tests on the published earth
(spec 11.4 *Places on the earth*).

The scenes name a place as metres of its region (X east, Z south of the
region's origin), as `--start`, `teleport.xz` and the camera take them. The
earth – the only published map (spec 4.7.5) – is opened at degrees:
`EARTH#LAT,LON`; a ride there keeps the region's own metres.

    earth_place.py liechtenstein -2430,2220     the address of that place
    earth_place.py tenerife "Masca - Santiago del Teide"   … of a route's start

From Python: `world(region, near)` / `world(region, route=NAME)`. OCW_EARTH
names another earth (a site, `…/earth/versions/VERSION.json`, a local folder's
root.json). Standard library, Python 3.9 (the Mac).
"""
import math
import os
import sys

EARTH = "https://ocw-files.newk.it/worlds/earth/root.json"
# Each region's origin: UTM zone, easting and northing (its build's `zones`).
FRAMES = {
    "liechtenstein": (32, 542000.0, 5223000.0),
    "andorra": (31, 385000.0, 4711000.0),
    "blackforest": (32, 454000.0, 5414000.0),
    "tenerife": (28, 351000.0, 3130000.0),
}
# Where the routes the scenes ride start (the earth root's `routes`).
ROUTES = {
    ("andorra", "Andorra la Vella - Port d'Envalira"): (42.506893, 1.522177),
    ("liechtenstein", "Vaduz - Malbun"): (47.139556, 9.521564),
    ("tenerife", "Las Cañadas (TF-21)"): (28.205493, -16.706339),
    ("tenerife", "Masca - Santiago del Teide"): (28.305307, -16.839563),
}


def degrees(region, x, z):
    """(latitude, longitude) of X,Z metres of a region (WGS84, the
    transverse Mercator series to n^3: better than a centimetre)."""
    zone, e0, n0 = FRAMES[region]
    a, f, k0 = 6378137.0, 1 / 298.257223563, 0.9996
    n = f / (2 - f)
    big = a / (1 + n) * (1 + n**2 / 4 + n**4 / 64)
    beta = (n / 2 - 2 * n**2 / 3 + 37 * n**3 / 96, n**2 / 48 + n**3 / 15, 17 * n**3 / 480)
    delta = (2 * n - 2 * n**2 / 3 - 2 * n**3, 7 * n**2 / 3 - 8 * n**3 / 5, 56 * n**3 / 15)
    xi = (n0 - z) / (k0 * big)
    eta = (e0 + x - 500000.0) / (k0 * big)
    xp = xi - sum(b * math.sin(2 * j * xi) * math.cosh(2 * j * eta) for j, b in enumerate(beta, 1))
    ep = eta - sum(b * math.cos(2 * j * xi) * math.sinh(2 * j * eta) for j, b in enumerate(beta, 1))
    chi = math.asin(math.sin(xp) / math.cosh(ep))
    lat = chi + sum(d * math.sin(2 * j * chi) for j, d in enumerate(delta, 1))
    lon = math.atan2(math.sinh(ep), math.cos(xp))
    return math.degrees(lat), zone * 6 - 183 + math.degrees(lon)


def world(region, near=None, route=None):
    """The earth opened at a place of `region`: `near` "X,Z", or the start
    of `route`."""
    if near is not None:
        lat, lon = degrees(region, *(float(v) for v in near.split(",")))
    elif (region, route) in ROUTES:
        lat, lon = ROUTES[region, route]
    else:
        raise KeyError(f"where the route {route!r} of {region} starts is not in scripts/earth_place.py (ROUTES)")
    return f"{os.environ.get('OCW_EARTH') or EARTH}#{lat:.5f},{lon:.5f}"


if __name__ == "__main__":
    if len(sys.argv) != 3 or sys.argv[1] not in FRAMES:
        sys.exit(__doc__)
    given = sys.argv[2]
    print(world(sys.argv[1], **({"route": given} if (sys.argv[1], given) in ROUTES else {"near": given})))
