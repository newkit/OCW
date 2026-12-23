#!/usr/bin/env python3
"""Room on the build machines' disks (spec 11.2 *No new jobs on a full
disk*): the one rule scripts/pick-machine.sh, scripts/merge_check.py and
scripts/remote.sh share. A machine whose checkouts' disk has less than
MIN_FREE_GB free ($OCW_MIN_FREE_GB) gets no new job while another candidate
has room; an unknown value counts as room, so an unreachable dashboard
changes nothing. $OCW_DISK_FULL (machine names) marks machines as full
whatever the dashboard says: the merge queue's second run after a check ran
out of space there.

  scripts/disk_room.py warn MACHINE   one line on stderr if MACHINE is low
                                      (remote.sh run; it runs there anyway)
"""

import json
import os
import sys
import urllib.request

MIN_FREE_GB = 25  # $OCW_MIN_FREE_GB
GB = 1024 ** 3


def min_free_gb() -> float:
    try:
        return float(os.environ.get("OCW_MIN_FREE_GB") or MIN_FREE_GB)
    except ValueError:
        return MIN_FREE_GB


def full_machines() -> set:
    return set(os.environ.get("OCW_DISK_FULL", "").replace(",", " ").split())


def free_bytes(m):
    """The free bytes of the checkouts' disk of a machine of the dashboard's
    /api/status (ocw-ibg-build: not its small home disk, which `disk_free`
    is); None: unknown."""
    if not m:
        return None
    for d in m.get("disks") or []:
        if "checkouts" in str(d.get("role")) and isinstance(d.get("free"), (int, float)):
            return d["free"]
    f = m.get("disk_free")
    return f if isinstance(f, (int, float)) else None


def free_of(name: str, status):
    """free_bytes() of `name`; 0 for a machine named in $OCW_DISK_FULL."""
    return 0 if name in full_machines() else free_bytes((status or {}).get(name))


def low(name: str, status) -> bool:
    f = free_of(name, status)
    return f is not None and f < min_free_gb() * GB


def most_free(names, status) -> str:
    return max(names, key=lambda n: free_of(n, status) or 0)  # ties: the order given


def gb(n: str, status) -> str:
    f = free_of(n, status)
    return "free space unknown" if f is None else "%d GB free" % (f // GB)


def under() -> str:
    return "under %g GB" % min_free_gb()


def with_room(names: list, status) -> tuple:
    """(the candidates a new job may go to, what to say about it). Those with
    room, in the order given; if all are low, only the one with the most free
    space."""
    names = list(names)
    roomy = [n for n in names if not low(n, status)]
    if len(roomy) == len(names):
        return names, []
    notes = ["%s: skipped, disk low (%s, %s)" % (n, gb(n, status), under()) for n in names if n not in roomy]
    if roomy:
        return roomy, notes
    best = most_free(names, status)
    return [best], ["every candidate's disk is low (%s free): taking %s, which has the most (%s) – free space there"
                    % (under(), best, gb(best, status))]


def dashboard_status(url=None, timeout=5):
    """name -> machine of the dashboard's /api/status; None: not reachable."""
    url = url or os.environ.get("OCW_DASHBOARD_URL") or "http://127.0.0.1:8765"
    try:
        with urllib.request.urlopen(url + "/api/status", timeout=timeout) as r:
            return {m["name"]: m for m in json.load(r).get("machines", [])}
    except Exception:  # noqa: BLE001 – unknown counts as room
        return None


def main(argv) -> int:
    if len(argv) != 2 or argv[0] != "warn":
        print("usage: disk_room.py warn MACHINE", file=sys.stderr)
        return 2
    n, status = argv[1], dashboard_status(timeout=2)
    if low(n, status):
        print("remote.sh: warning: %s's disk is low (%s, %s): running there anyway, as named" % (n, gb(n, status), under()),
              file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
