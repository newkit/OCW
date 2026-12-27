#!/usr/bin/env python3
"""The loads of scripts/start-room-shots.sh SITE load (spec 3.2.8 stage 6).

  start-room-loads.py lines EARTH_ROOT.json VERSIONS_URL
      region|mode|console line: the longest route of each region, and a free
      ride from its start
  start-room-loads.py times DIR
      how long each ride of DIR/load-*-last.log took from the choice until
      it was loaded and until the rider saw it (the start cover off): the
      first with nothing kept, the second with its files kept; and what it
      read before
"""
import datetime
import glob
import json
import os
import re
import sys


def lines(root, versions):
    s = json.load(open(root))["signed"]
    for r in s["regions"]:
        if not r.get("routes"):
            continue
        x = max(r["routes"], key=lambda x: x["length_km"])
        spec = "%s/%s.json#%.6f,%.6f" % (versions, s["version"], *x["start"])
        yield f'{r["name"]}|free|ride.switch --world "{spec}" --free-ride'
        yield f'{r["name"]}|route|ride.switch --world "{spec}" --route "{x["name"]}"'


def times(folder):
    for f in sorted(glob.glob(os.path.join(folder, "load-*-last.log"))):
        begun, loaded, read, took = None, None, "", []
        for line in open(f, errors="replace"):
            line = re.sub("\x1b\\[[0-9;]*m", "", line)
            m = re.match(r"\s*(\d{4}-\d\d-\d\dT[\d:.]+)Z", line)
            if not m:
                continue
            t = datetime.datetime.fromisoformat(m[1][:26])
            blocks = re.search(r"map blocks (\d+) of \1, [\d.]+ of ([\d.]+ MB)", line)
            if "ride switch: loading" in line:
                begun, loaded, read = t, None, "nothing"
            elif begun and blocks:
                read = f"{blocks[1]} blocks, {blocks[2]}"
            elif begun and "ride switch: riding" in line:
                loaded = t
            elif begun and loaded and "start cover off" in line:
                took.append(
                    "loaded %.1f s, seen %.1f s (%s)"
                    % ((loaded - begun).total_seconds(), (t - begun).total_seconds(), read)
                )
                begun = None
        yield f"{os.path.basename(f)}: new, then kept: {'; '.join(took)}"


for out in {"lines": lines, "times": times}[sys.argv[1]](*sys.argv[2:]):
    print(out)
