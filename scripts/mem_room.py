#!/usr/bin/env python3
"""Room in the build machines' memory (spec 11.2 *Memory guard*): whether a
machine is short of memory right now, from the dashboard's /api/status – the
same rule as `ocw_mem` in scripts/remote.sh, which holds a run back on the
machine itself (test-remote.sh compares the two). scripts/pick-machine.sh
leaves a short machine out while another candidate has room; unknown numbers
count as room.
"""

MB = 1024 ** 2
GB = 1024 ** 3
MIN_SHARE, MIN_LOW, MIN_HIGH = 0.2, 2 * GB, 8 * GB  # the default of mem_start_min_gb
SWAP_MIN_PCT = 10   # mem_swap_min_pct
PRESSURE_MAX = 10   # mem_pressure_max


def need_bytes(total, swap_total=0, swap_free=0, min_gb=None, swap_min_pct=SWAP_MIN_PCT) -> float:
    """The free memory a new run needs: half more with the swap nearly full
    (a swap under 1 GB does not count)."""
    need = min_gb * GB if min_gb is not None else min(max(total * MIN_SHARE, MIN_LOW), MIN_HIGH)
    full = swap_total >= GB and swap_free < swap_total * swap_min_pct / 100
    return need * 1.5 if full else need


def short(m, min_gb=None, swap_min_pct=SWAP_MIN_PCT, pressure_max=PRESSURE_MAX):
    """Why the machine `m` (of /api/status) is short of memory; None: it has
    room, its start condition is off (min_gb 0) or its numbers are unknown."""
    m = m or {}
    total, used = m.get("mem_total"), m.get("mem_used")
    if m.get("os", "linux") != "linux" or not total or used is None or min_gb == 0:
        return None
    st = m.get("swap_total") or 0
    need = need_bytes(total, st, st - (m.get("swap_used") or 0), min_gb, swap_min_pct)
    if total - used < need:
        return "%.1f GB of memory free, %.1f GB needed" % ((total - used) / GB, need / GB)
    if (m.get("mem_pressure") or 0) > pressure_max:
        return "memory pressure %.0f %%" % m["mem_pressure"]
    return None


def number(text):
    """A setting's value as remote.sh reads it ("6", "6.5", "6G", "500M") in
    GB; None when empty or not one."""
    t = (text or "").strip().upper()
    try:
        return float(t[:-1]) / 1024 if t.endswith("M") else float(t.rstrip("G"))
    except ValueError:
        return None


def settings(text: str) -> dict:
    """pick-machine.sh's list "NAME=MIN_GB,SWAP_PCT,PRESSURE …" (empty: the
    default) -> name -> keyword arguments of short()."""
    out = {}
    for w in (text or "").split():
        name, _, v = w.partition("=")
        a = [number(x) for x in (v.split(",") + ["", "", ""])[:3]]
        out[name] = {"min_gb": a[0], "swap_min_pct": SWAP_MIN_PCT if a[1] is None else a[1],
                     "pressure_max": PRESSURE_MAX if a[2] is None else a[2]}
    return out
