#!/usr/bin/env python3
"""Applies OSM change files (.osc / .osc.gz, e.g. Geofabrik's daily diffs)
to an extract and writes the new extract (spec 4.7.4 S-3d: the day states
of the incremental world build's measurement).

    osm-apply-diffs.py BASE.osm.pbf OUT.osm.pbf DIFF.osc.gz [DIFF ...]

Needs pyosmium (`pip install osmium`, e.g. in a venv on the build machine);
the world builder itself reads the diffs on its own (`world-builder
osm-changes`). The output's replication header names the last diff's
sequence number and timestamp when a `N.state.txt` lies beside it.
"""
import os
import sys

import osmium


def state(diff):
    path = diff.replace(".osc.gz", ".state.txt").replace(".osc", ".state.txt")
    out = {}
    if os.path.exists(path):
        for line in open(path, encoding="utf-8"):
            if "=" in line and not line.startswith("#"):
                k, v = line.strip().split("=", 1)
                out[k] = v.replace("\\:", ":")
    return out


def main():
    if len(sys.argv) < 4:
        print(__doc__, file=sys.stderr)
        sys.exit(2)
    base, out, diffs = sys.argv[1], sys.argv[2], sys.argv[3:]
    merged = osmium.MergeInputReader()
    for d in diffs:
        merged.add_file(d)
    header = osmium.io.Header()
    st = state(diffs[-1])
    if st:
        header.set("osmosis_replication_sequence_number", st.get("sequenceNumber", ""))
        header.set("osmosis_replication_timestamp", st.get("timestamp", ""))
    if os.path.exists(out):
        os.remove(out)
    pool = osmium.io.ThreadPool()
    reader = osmium.io.Reader(base, thread_pool=pool)
    writer = osmium.io.Writer(osmium.io.File(out), header, thread_pool=pool)
    try:
        merged.apply_to_reader(reader, writer, False)
    finally:
        reader.close()
        writer.close()


if __name__ == "__main__":
    main()
