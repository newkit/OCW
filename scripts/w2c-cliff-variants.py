#!/usr/bin/env python3
"""W2c cliff fix, rule variants: compare the places of the strict, cap05
and cap10 builds (`world-builder road-places --places-jsonl`, written by
scripts/w2c-cliff-variants.sh).

  python3 scripts/w2c-cliff-variants.py DIR WORLD [--top N] [--json OUT]

DIR holds strict/, cap05/, cap10/ with WORLD-places.jsonl. A place's
signature is its members (edge, run) with its arms and outline area; the
places whose signature is not in both strict and cap10 are clustered into
spots (members sharing an edge with overlapping runs). Per spot: the places
of each variant, their arms and cliffs, the largest height difference the
allowance holds together in cap10 / cap05, and whether cap05 gives the same
places as cap10 there ("explained by 0.5 m") or as strict.
"""
import argparse
import json
import os

VARIANTS = ["strict", "cap05", "cap10"]


def load(path):
    with open(path) as f:
        return [json.loads(line) for line in f if line.strip()]


def sig(p):
    return (
        tuple(sorted((m[0], round(m[1]), round(m[2])) for m in p["members"])),
        p["arms"],
        round(p["area"]),
        p["holes"],
    )


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("dir")
    ap.add_argument("world")
    ap.add_argument("--top", type=int, default=12)
    ap.add_argument("--json")
    a = ap.parse_args()
    P = {v: load(os.path.join(a.dir, v, f"{a.world}-places.jsonl")) for v in VARIANTS}
    S = {v: {sig(p) for p in P[v]} for v in VARIANTS}
    # The places that differ between strict and cap10 (either side).
    diff = {
        "strict": [p for p in P["strict"] if sig(p) not in S["cap10"]],
        "cap10": [p for p in P["cap10"] if sig(p) not in S["strict"]],
    }
    # Cluster: nodes are (variant, i); link those sharing an edge with
    # overlapping runs (1 m tolerance). cap05's places join the clusters
    # they overlap.
    nodes = [("strict", p) for p in diff["strict"]] + [("cap10", p) for p in diff["cap10"]]
    by_edge = {}
    for k, (_, p) in enumerate(nodes):
        for e, s0, s1 in p["members"]:
            by_edge.setdefault(e, []).append((k, s0, s1))
    parent = list(range(len(nodes)))

    def find(x):
        while parent[x] != x:
            parent[x] = parent[parent[x]]
            x = parent[x]
        return x

    for lst in by_edge.values():
        for i in range(len(lst)):
            for j in range(i + 1, len(lst)):
                (ka, a0, a1), (kb, b0, b1) = lst[i], lst[j]
                if a0 <= b1 + 1 and b0 <= a1 + 1:
                    parent[find(ka)] = find(kb)
    clusters = {}
    for k in range(len(nodes)):
        clusters.setdefault(find(k), []).append(k)
    spots = []
    for ks in clusters.values():
        sp = {v: [] for v in VARIANTS}
        for k in ks:
            v, p = nodes[k]
            sp[v].append(p)
        edges = {(m[0]) for k in ks for m in nodes[k][1]["members"]}
        runs = {}
        for k in ks:
            for e, s0, s1 in nodes[k][1]["members"]:
                lo, hi = runs.get(e, (s0, s1))
                runs[e] = (min(lo, s0), max(hi, s1))
        for p in P["cap05"]:
            if any(e in runs and s0 <= runs[e][1] + 1 and runs[e][0] <= s1 + 1 for e, s0, s1 in p["members"]):
                sp["cap05"].append(p)
        c10 = {sig(p) for p in sp["cap10"]}
        c05 = {sig(p) for p in sp["cap05"]}
        cs = {sig(p) for p in sp["strict"]}
        if c05 == c10:
            cap05_is = "cap10"
        elif c05 == cs:
            cap05_is = "strict"
        else:
            cap05_is = "between"
        # The same by members only (which roads join, not how far).
        mem = lambda ps: {frozenset(m[0] for m in p["members"]) for p in ps}
        m05, m10, ms = mem(sp["cap05"]), mem(sp["cap10"]), mem(sp["strict"])
        cap05_joins = "cap10" if m05 == m10 else "strict" if m05 == ms else "between"

        def held(ps):
            h = [p["held"] for p in ps if p.get("held")]
            return max(h, key=lambda x: x["dh"]) if h else None

        def steps(ps):
            return sum(p["steps"] for p in ps)

        def worst(ps):
            w = [p["worst_step"]["dh"] for p in ps if p.get("worst_step")]
            return max(w) if w else 0.0

        h10 = held(sp["cap10"])
        main = max(sp["cap10"] or sp["strict"], key=lambda p: len(p["members"]))
        at = h10["at"] if h10 else main["centre"]
        spot = {
            "centre": main["centre"],
            "lat": main["lat"],
            "lon": main["lon"],
            "at": at,
            "classes": sorted({c for p in sp["cap10"] + sp["strict"] for c in p["classes"]}),
            "edges": sorted(edges),
            "held_cap10": h10["dh"] if h10 else 0.0,
            "held_cap05": (held(sp["cap05"]) or {"dh": 0.0})["dh"],
            "cap05_is": cap05_is,
            "cap05_joins": cap05_joins,
        }
        for v in VARIANTS:
            spot[v] = {
                "places": len(sp[v]),
                "arms": [p["arms"] for p in sp[v]],
                "area": round(sum(p["area"] for p in sp[v])),
                "steps": steps(sp[v]),
                "worst_step": round(worst(sp[v]), 2),
                "members": sum(len(p["members"]) for p in sp[v]),
                "ids": [p["i"] for p in sp[v]],
            }
        spot["score"] = max(spot["held_cap10"], abs(spot["cap10"]["worst_step"] - spot["strict"]["worst_step"]))
        spots.append(spot)
    spots.sort(key=lambda s: -s["score"])
    n = len(spots)
    by = {k: sum(1 for s in spots if s["cap05_is"] == k) for k in ["cap10", "strict", "between"]}
    print(f"{a.world}: {len(P['strict'])} / {len(P['cap05'])} / {len(P['cap10'])} places (strict / cap05 / cap10)")
    print(
        f"  spots whose places differ between strict and cap10: {n} "
        f"({len(diff['strict'])} strict places, {len(diff['cap10'])} cap10 places); "
        f"cap05 there gives cap10's places {by['cap10']}, strict's {by['strict']}, something between {by['between']}"
    )
    byj = {k: sum(1 for s in spots if s["cap05_joins"] == k) for k in ["cap10", "strict", "between"]}
    print(
        f"  by members only (which roads join): cap05 joins like cap10 in {byj['cap10']}, like strict in {byj['strict']}, between {byj['between']}"
    )
    for v in VARIANTS:
        print(f"  cliff mesh edges in these spots, {v}: {sum(s[v]['steps'] for s in spots)}")
    held_n = sum(1 for s in spots if s["held_cap10"] > 0.3)
    print(f"  spots held together by more than 0.3 m in cap10: {held_n}; over 0.5 m: {sum(1 for s in spots if s['held_cap10'] > 0.5)}")
    for s in spots[: a.top]:
        print(
            f"  ({s['centre'][0]:.1f}, {s['centre'][1]:.1f}) {s['lat']:.5f},{s['lon']:.5f} held {s['held_cap10']:.2f} m at "
            f"({s['at'][0]:.1f}, {s['at'][1]:.1f}); "
            + "; ".join(
                f"{v}: {s[v]['places']} pl arms {s[v]['arms']} steps {s[v]['steps']} worst {s[v]['worst_step']}"
                for v in VARIANTS
            )
            + f"; cap05 = {s['cap05_is']}; {','.join(s['classes'])}"
        )
    if a.json:
        with open(a.json, "w") as f:
            json.dump(spots, f, indent=1)


if __name__ == "__main__":
    main()
