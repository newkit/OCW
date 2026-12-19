#!/usr/bin/env python3
"""The *Build times* card (spec 11.2 *Every run records its profile*, dashboard 1.25.0).

Reads what scripts/build_trends.py reads – the runs of
`test-output/build-log/DAY/runs.jsonl` and the merge-check records – and
gives the 7-day trend of the comparable runs (median wall time per kind and
machine against the 7 days before) and the crates and tests that grew most.
`python3 build_times.py [REPO]` prints it as text.
"""

from __future__ import annotations

import sys
import threading
from pathlib import Path

REFRESH_S = 900
# A kind of run that got this much slower (percent) against the week before
# shows as a warning.
WARN_PCT = 25
SHOW_KINDS = 10

sys.path.insert(0, str(Path(__file__).resolve().parent.parent.parent / "scripts"))


def scan(repo: Path) -> dict:
    import build_trends

    rep = build_trends.report(repo, top=5)
    kinds = [k for k in rep["kinds"] if k["runs"] >= 2 and k["median_s"] is not None]
    kinds.sort(key=lambda k: -(k["median_s"] * k["runs"]))
    slower = [k for k in kinds if (k["change_pct"] or 0) >= WARN_PCT and (k["median_s"] - (k["before_s"] or 0)) >= 30]
    return {"level": "warn" if slower or rep["crate_growers"][:1] and rep["crate_growers"][0]["delta_s"] >= 10 else "ok",
            "today": rep["today"], "days": rep["days"], "runs": rep["runs"], "profiled_runs": rep["profiled_runs"],
            "kinds": kinds[:SHOW_KINDS], "slower": len(slower),
            "slowest_crates": rep["slowest_crates"], "crate_growers": rep["crate_growers"],
            "slowest_tests": rep["slowest_tests"], "test_growers": rep["test_growers"]}


class BuildTimes:
    """The dashboard's reader (refreshed every [`REFRESH_S`])."""

    def __init__(self, repo: Path | None):
        self.repo = repo
        self.lock = threading.Lock()
        self.state: dict | None = None
        self.error: str | None = None

    def refresh(self):
        if self.repo is None:
            return
        try:
            st = scan(self.repo)
            with self.lock:
                self.state, self.error = st, None
        except Exception as e:  # noqa: BLE001 – shown on the card
            with self.lock:
                self.error = str(e)

    def status(self) -> dict | None:
        with self.lock:
            if self.state is None:
                return {"error": self.error} if self.error else None
            out = dict(self.state)
            if self.error:
                out["error"] = self.error
            return out

    def loop(self, stop: threading.Event):
        while not stop.is_set():
            self.refresh()
            stop.wait(REFRESH_S)


def _s(x) -> str:
    if x is None:
        return "-"
    x = float(x)
    return "%dm%02ds" % (x // 60, x % 60) if x >= 60 else "%.1fs" % x


def text(st: dict | None) -> list[str]:
    """The text output's lines."""
    if not st:
        return []
    if "level" not in st:
        return ["Build times: " + (st.get("error") or "not read yet"), ""]
    lines = ["Build times (last %d days, %d runs, %d profiled): %s" %
             (st["days"], st["runs"], st["profiled_runs"], "%d kinds slower" % st["slower"] if st["slower"] else "steady")]
    for k in st["kinds"]:
        lines.append("  %-26s %-12s %8s (before %s, %s)" % (k["kind"], k["machine"], _s(k["median_s"]), _s(k["before_s"]),
                                                          "-" if k["change_pct"] is None else "%+d%%" % k["change_pct"]))
    for g in st["crate_growers"]:
        lines.append("  crate grew: %s %s -> %s" % (g["name"], _s(g["before_s"]), _s(g["median_s"])))
    for g in st["test_growers"]:
        lines.append("  test grew: %s %s -> %s" % (g["name"], _s(g["before_s"]), _s(g["median_s"])))
    lines.append("")
    return lines


if __name__ == "__main__":
    repo = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parent.parent.parent
    sys.stdout.write("\n".join(text(scan(repo))))
