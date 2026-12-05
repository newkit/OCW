#!/usr/bin/env python3
"""The worlds' findings and quality levels (spec 4.8.10 W1, Q4 (a);
dashboard 1.15.0).

`world-builder quality --world PKG --out DIR` writes per world a
`quality.json` (the share of the road length free of quality findings per
world and per class, the safety counts, the per-tile counts, the
acceptance at the world's `quality_min`, the golden set) and a
`findings.jsonl` (one finding a line: class, invariant, severity, place,
tile, size, OSM ways, the causing stage). The measurements are kept in the
main checkout's `test-output/world-quality/<world>/` (copied back from the
build machine that measured them).

This module reads them (read-only, cached by modification time) for the
dashboard: `world_quality` in `/api/status` (one summary per world with
its tiles for the map layer) and `/api/world-quality?world=NAME` (its
findings, worst first per class, `&class=` to filter, `&limit=`).
`python3 world_quality.py [REPO]` prints the summary.
"""

from __future__ import annotations

import argparse
import heapq
import json
import sys
from pathlib import Path

SUBDIR = Path("test-output") / "world-quality"
# Findings sent to the page per request (the file may hold 100 000).
DEFAULT_LIMIT = 200


def _load(path: Path):
    try:
        return json.loads(path.read_text())
    except (OSError, ValueError):
        return None


def summary(q: dict, folder: str) -> dict:
    """The page's line of one world from its quality.json."""
    level = q.get("level") or {}
    acc = q.get("acceptance") or {}
    classes = {
        name: {
            "invariant": c.get("invariant"),
            "severity": c.get("severity"),
            "findings": c.get("findings", 0),
            "level": c.get("level_pct"),
            "affected_m": c.get("affected_m"),
        }
        for name, c in sorted((level.get("classes") or {}).items())
    }
    golden = q.get("golden") or []
    return {
        "world": q.get("world") or folder,
        "measured": q.get("measured"),
        "level": level.get("level_pct"),
        "road_km": round((level.get("road_m") or 0) / 1000.0, 1),
        "quality_min": acc.get("quality_min"),
        "accepted": acc.get("accepted"),
        "findings": q.get("findings", 0),
        "safety": level.get("safety") or {},
        "safety_failures": acc.get("safety_failures") or [],
        "safety_pending": acc.get("safety_pending") or [],
        "ratchet_failures": acc.get("ratchet_failures") or [],
        "classes": classes,
        "tiles": level.get("tiles") or [],
        "golden": {"cases": len(golden), "within": sum(1 for g in golden if g.get("within"))},
        "objects": q.get("objects"),
        "mode": q.get("invariants_mode"),
    }


class WorldQuality:
    """The measurements under REPO/test-output/world-quality/, re-read when
    a file changes."""

    def __init__(self, repo: Path | None):
        self.root = (repo / SUBDIR) if repo else None
        self._cache: dict[str, tuple[float, dict]] = {}

    def folders(self) -> list[Path]:
        if not self.root or not self.root.is_dir():
            return []
        return sorted(p for p in self.root.iterdir() if (p / "quality.json").is_file())

    def status(self) -> dict | None:
        folders = self.folders()
        if not folders:
            return None
        worlds = []
        for f in folders:
            p = f / "quality.json"
            try:
                mt = p.stat().st_mtime
            except OSError:
                continue
            hit = self._cache.get(f.name)
            if not hit or hit[0] != mt:
                q = _load(p)
                if q is None:
                    continue
                hit = (mt, summary(q, f.name))
                self._cache[f.name] = hit
            worlds.append(hit[1])
        return {"worlds": worlds}

    def findings(self, world: str, cls: str | None = None, limit: int = DEFAULT_LIMIT) -> dict | None:
        """A world's findings, safety first, then the worst of each class.

        Streams the file (a world may have 700 000 findings) and keeps only
        the `limit` largest of each class."""
        if not world or "/" in world or world.startswith("."):
            return None
        p = self.root / world / "findings.jsonl" if self.root else None
        if not p or not p.is_file():
            return None
        per: dict[str, list] = {}
        total, n = 0, 0
        with p.open() as fh:
            for line in fh:
                try:
                    r = json.loads(line)
                except ValueError:
                    continue
                c = r.get("class", "")
                if cls and c != cls:
                    continue
                total += 1
                n += 1
                heap = per.setdefault(c, [])
                item = (r.get("size") or 0, -n, r)
                if len(heap) < limit:
                    heapq.heappush(heap, item)
                elif item[:2] > heap[0][:2]:
                    heapq.heapreplace(heap, item)
        groups = {c: [r for _, _, r in sorted(h, key=lambda t: t[:2], reverse=True)] for c, h in per.items()}
        order = sorted(groups, key=lambda c: (groups[c][0].get("severity") != "safety", c))
        # Every class gets a share of the list.
        share = max(1, limit // max(1, len(groups)))
        out = [r for c in order for r in groups[c][:share]]
        return {"world": world, "total": total, "findings": out[:limit]}

def text(st: dict | None) -> list[str]:
    """The text lines of `--once`."""
    if not st:
        return []
    lines = ["World quality (spec 4.8.10):"]
    for w in st.get("worlds") or []:
        safety = sum((w.get("safety") or {}).values())
        lines.append("  %s: %s %% of %s km free of quality findings (min %s %%, %s), %d safety findings, %d findings" % (
            w["world"], "?" if w.get("level") is None else "%.2f" % w["level"], w.get("road_km"),
            w.get("quality_min"), "accepted" if w.get("accepted") else "not accepted", safety, w.get("findings", 0)))
    lines.append("")
    return lines


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("repo", nargs="?", default=".")
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args(argv)
    st = WorldQuality(Path(a.repo)).status()
    if a.json:
        print(json.dumps(st, indent=2))
    else:
        print("\n".join(text(st)) or "no measurements")
    return 0


if __name__ == "__main__":
    sys.exit(main())
