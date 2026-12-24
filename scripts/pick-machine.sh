#!/bin/sh
# Print the least busy Linux build machine (CLAUDE.md "Pick the least busy
# Linux build machine", user 2026-12-09): of the candidates (default: marge
# leela ct5000 ocw-ibg-build paris) the one that is enabled and online with the fewest jobs, counting
# running and queued ones (the build dashboard's /api/status queue: used +
# waiting), ties broken by the order given. Falls back to the first candidate
# when the dashboard cannot be reached.
#   scripts/pick-machine.sh            -> marge, leela, ct5000, ocw-ibg-build or paris
#   scripts/pick-machine.sh -v         -> also the jobs of each candidate (stderr)
#   scripts/pick-machine.sh leela marge
#   scripts/pick-machine.sh --long     -> for a long job (perf, video, bisect,
#                                         renders): a machine where no merge
#                                         check runs, if there is one (spec
#                                         11.2 *Faster merges*; remote.sh holds
#                                         a long job back there anyway)
#   scripts/pick-machine.sh --heavy    -> for CPU-heavy work (world builds, the
#                                         nightly check, traced runs, large
#                                         regions; --long counts as heavy): on
#                                         equal jobs a machine with `heavy =
#                                         true` in machines.toml wins (the big
#                                         builders: ct5000 before
#                                         ocw-ibg-build, by the order above)
#   scripts/pick-machine.sh --no-slow-link -> leave out machines with `slow_link
#                                         = true` (ct5000, ocw-ibg-build:
#                                         slow to and from deb): for runs whose pictures,
#                                         videos or large test-output/ must
#                                         come back to deb in bulk
# A machine with `no_gpu = true` (ct5000, ocw-ibg-build, paris) is left out by --no-slow-link and
# --long (pictures, videos, perf), one with less than 24 GB (`ram_gb`) by
# --heavy and --long.
# `slow_link`, `no_gpu`, `ram_gb` and `heavy` are read from machines.toml (remote.sh MACHINE
# field KEY), never from the machine's name.
# A running merge check counts as a job (it holds the machine's merge slot).
# A machine whose checkouts' disk has less than 25 GB free (scripts/disk_room.py,
# OCW_MIN_FREE_GB) is not picked while another candidate has room; if all are
# low, the one with the most free space, with a warning (spec 11.2 *No new
# jobs on a full disk*). An unknown value counts as room. -v prints the free
# space and why a machine was skipped.
# A machine short of memory right now (scripts/mem_room.py: remote.sh's start
# condition on the dashboard's last numbers) is not picked while another
# candidate has room; if all are short, the choice is as usual, with a warning
# (the run then waits there; spec 11.2 *Memory guard*).
# OCW_DASHBOARD_URL overrides the dashboard (default http://127.0.0.1:8765).
verbose=0; long=0; heavy=0; noslow=0
while :; do
  case "${1:-}" in
    -v) verbose=1; shift ;;
    --long) long=1; heavy=1; shift ;;
    --heavy) heavy=1; shift ;;
    --no-slow-link) noslow=1; shift ;;
    *) break ;;
  esac
done
[ $# -eq 0 ] && set -- marge leela ct5000 ocw-ibg-build paris
here=$(cd "$(dirname "$0")" && pwd)
cands=""; heavyset=""; memset=""
for n in "$@"; do
  if [ $noslow = 1 ] && [ "$("$here/remote.sh" "$n" field slow_link 2>/dev/null)" = true ]; then
    [ $verbose = 1 ] && echo "$n: left out (slow link)" >&2
    continue
  fi
  # --no-slow-link (pictures come back) and --long (perf, video, renders) need a GPU.
  if { [ $noslow = 1 ] || [ $long = 1 ]; } && [ "$("$here/remote.sh" "$n" field no_gpu 2>/dev/null)" = true ]; then
    [ $verbose = 1 ] && echo "$n: left out (no GPU)" >&2
    continue
  fi
  # --heavy: a world build or a traced run needs more than a small machine has.
  ram=$("$here/remote.sh" "$n" field ram_gb 2>/dev/null)
  if [ $heavy = 1 ] && case $ram in ''|*[!0-9]*) false ;; *) [ "$ram" -lt 24 ] ;; esac; then
    [ $verbose = 1 ] && echo "$n: left out ($ram GB of memory)" >&2
    continue
  fi
  cands="$cands $n"
  [ "$("$here/remote.sh" "$n" field heavy 2>/dev/null)" = true ] && heavyset="$heavyset $n"
  memset="$memset $n=$("$here/remote.sh" "$n" field mem_start_min_gb 2>/dev/null),$("$here/remote.sh" "$n" field mem_swap_min_pct 2>/dev/null),$("$here/remote.sh" "$n" field mem_pressure_max 2>/dev/null)"
done
[ -z "$cands" ] && { echo "pick-machine: every candidate has a slow link or no GPU" >&2; exit 1; }
set -- $cands
url=${OCW_DASHBOARD_URL:-http://127.0.0.1:8765}
status=$(curl -s --max-time 5 "$url/api/status" 2>/dev/null)
if [ -z "$status" ]; then
  [ $verbose = 1 ] && echo "pick-machine: dashboard not reachable, taking $1" >&2
  echo "$1"
  exit 0
fi
printf '%s' "$status" | OCW_PICK_HEAVY="$heavyset" OCW_PICK_MEM="$memset" OCW_PICK_DIR="$here" PYTHONDONTWRITEBYTECODE=1 python3 -c '
import json, os, sys
sys.path.insert(0, os.environ["OCW_PICK_DIR"])
import disk_room, mem_room
verbose, long, heavy, names = sys.argv[1] == "1", sys.argv[2] == "1", sys.argv[3] == "1", sys.argv[4:]
big = set(os.environ.get("OCW_PICK_HEAVY", "").split())
d = json.load(sys.stdin)
by = {m["name"]: m for m in d.get("machines", [])}
usable = [n for n in names if (by.get(n) or {}).get("online") and by[n].get("enabled", True)]
roomy, notes = disk_room.with_room(usable, by)
rules = mem_room.settings(os.environ.get("OCW_PICK_MEM", ""))
short = {n: mem_room.short(by[n], **rules.get(n, {})) for n in usable}
if any(not short[n] for n in roomy):
    roomy = [n for n in roomy if not short[n]]
elif roomy:
    print("pick-machine: every candidate is short of memory: the run waits there until there is room", file=sys.stderr)
best = None
for i, n in enumerate(names):
    m = by.get(n)
    if not m or not m.get("online") or not m.get("enabled", True):
        if verbose:
            print(f"{n}: not available", file=sys.stderr)
        continue
    q = m.get("queue") or {}
    merge = len(q.get("merge") or [])
    jobs = int(q.get("used", 0)) + int(q.get("waiting", 0)) + merge
    if verbose:
        skipped = "" if n in roomy else " – skipped: disk low (%s)" % disk_room.under() if disk_room.low(n, by) else " – skipped: " + str(short[n])
        print("%s: %s running, %s queued, %s slots%s, %s%s" % (n, q.get("used", 0), q.get("waiting", 0), q.get("total", m.get("slots")),
              ", merge check running" if merge else "", disk_room.gb(n, by), skipped), file=sys.stderr)
    if n not in roomy:
        continue
    # a long job avoids a merge check first; equal jobs: heavy work goes to a heavy machine
    key = (1 if long and merge else 0, jobs, 0 if heavy and n in big else 1)
    if best is None or key < best[0]:
        best = (key, n)
if usable and all(disk_room.low(n, by) for n in usable):
    print("pick-machine: " + notes[-1], file=sys.stderr)
print(best[1] if best else names[0])
' "$verbose" "$long" "$heavy" "$@"
