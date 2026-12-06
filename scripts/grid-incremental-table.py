#!/usr/bin/env python3
"""The week of the incremental world build as a Markdown table (spec 4.7.4
S-3d; scripts/grid-incremental-week.sh table).

    grid-incremental-table.py REPORT_DIR DAYS START_SEQUENCE DIFF_DIR
"""
import json
import os
import sys


def load(p):
    if not os.path.exists(p):
        return {}
    with open(p, encoding="utf-8") as f:
        return json.load(f)


def date(diffs, seq):
    p = os.path.join(diffs, f"{seq}.state.txt")
    if os.path.exists(p):
        with open(p, encoding="utf-8") as f:
            for line in f:
                if line.startswith("timestamp="):
                    return line.split("=", 1)[1][:10]
    return "?"


def main():
    r, days, start, diffs = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), sys.argv[4]
    print(
        "| Day (diff) | Changed OSM ids | Objects the build sees | Dirty tiles | Changed tiles "
        "| Missed | Roads touched | Blocks changed | Package build | Incremental steps | A rider fetches |"
    )
    print("|---|---|---|---|---|---|---|---|---|---|---|")
    for n in range(1, days + 1):
        u = load(f"{r}/d{n}.json")
        t = load(f"{r}/d{n}-times.json")
        c = load(f"{r}/d{n}-compare.json")
        if not u:
            continue
        ch = u["changes"]
        inc = sum(t.get(k, 0) for k in ("osm_changes_s", "grid_update_s", "lod_s", "root_s"))
        lod = c.get("lod", {})
        print(
            f"| d{n} ({date(diffs, start + n)}) | {ch['ids']:,} | {ch['objects']:,} "
            f"| {u['dirty']} of {u['tiles']} ({u['dirty_pct']:.1f} %: {u['dirty_near']} near, "
            f"{u['dirty_road']} road, {u['dirty_junction']} junction) "
            f"| {u['changed']} ({u['changed_in_dirty']} dirty) | {len(u['misses'])} "
            f"| {u['roads_touched']} ({u['road_km']:.0f} km) | {u['changed_blocks']} of {u['blocks']} "
            f"| {t.get('package_s', 0):.0f} s | {inc:.0f} s "
            f"| {c.get('download_bytes', 0) / 1e6:.1f} MB ({u['bytes_tile_parts'] / 1e6:.1f} tile parts, "
            f"{u['bytes_blocks'] / 1e6:.1f} blocks, {lod.get('bytes', 0) / 1e6:.1f} far view) |"
        )


if __name__ == "__main__":
    main()
