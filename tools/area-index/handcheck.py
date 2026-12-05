"""Independent hand check of built shares: sample each district's outline
(from areas.json, 100 m) on a 150 m lat/lon lattice and count the samples
inside the Black Forest packages' region boxes (the built land)."""
import json, math, sys
d = json.load(open(sys.argv[1]))["signed"]
boxes = [w["bounds"] for w in d["worlds"] if "black" in w["id"]]

def inside(ring, lat, lon):
    c = False
    n = len(ring)
    for i in range(n):
        a, b = ring[i], ring[i - 1]
        if (a[0] > lat) != (b[0] > lat) and lon < (b[1] - a[1]) * (lat - a[0]) / (b[0] - a[0]) + a[1]:
            c = not c
    return c

for name in sys.argv[2:]:
    a = next(x for x in d["areas"] if x["name"] == name)
    pts = [p for poly in a["outline"] for p in poly["outer"]]
    s, n = min(p[0] for p in pts), max(p[0] for p in pts)
    w, e = min(p[1] for p in pts), max(p[1] for p in pts)
    dlat = 150 / 111195.0
    dlon = dlat / math.cos(math.radians((s + n) / 2))
    tot = built = 0
    lat = s + dlat / 2
    while lat < n:
        lon = w + dlon / 2
        while lon < e:
            if any(inside(p["outer"], lat, lon) and not any(inside(h, lat, lon) for h in p.get("holes", [])) for p in a["outline"]):
                tot += 1
                if any(b["south"] <= lat <= b["north"] and b["west"] <= lon <= b["east"] for b in boxes):
                    built += 1
            lon += dlon
        lat += dlat
    print(f"{name}: hand check {100*built/tot:.1f} % built (samples {tot}); index {100*a['built_km2']/a['area_km2']:.1f} %, area {a['area_km2']:.0f} km² (samples {tot*0.15*0.15:.0f} km²)")
