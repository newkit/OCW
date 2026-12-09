#!/bin/sh
# Print the least busy Linux build machine (CLAUDE.md "Pick the least busy
# Linux build machine", user 2026-12-09): of the candidates (default: marge
# leela) the one that is enabled and online with the fewest jobs, counting
# running and queued ones (the build dashboard's /api/status queue: used +
# waiting), ties broken by the order given. Falls back to the first candidate
# when the dashboard cannot be reached.
#   scripts/pick-machine.sh            -> marge or leela
#   scripts/pick-machine.sh -v         -> also the jobs of each candidate (stderr)
#   scripts/pick-machine.sh leela marge
# OCW_DASHBOARD_URL overrides the dashboard (default http://127.0.0.1:8765).
verbose=0
[ "$1" = "-v" ] && { verbose=1; shift; }
[ $# -eq 0 ] && set -- marge leela
url=${OCW_DASHBOARD_URL:-http://127.0.0.1:8765}
status=$(curl -s --max-time 5 "$url/api/status" 2>/dev/null)
if [ -z "$status" ]; then
  [ $verbose = 1 ] && echo "pick-machine: dashboard not reachable, taking $1" >&2
  echo "$1"
  exit 0
fi
printf '%s' "$status" | python3 -c '
import json, sys
verbose, names = sys.argv[1] == "1", sys.argv[2:]
d = json.load(sys.stdin)
by = {m["name"]: m for m in d.get("machines", [])}
best = None
for i, n in enumerate(names):
    m = by.get(n)
    if not m or not m.get("online") or not m.get("enabled", True):
        if verbose:
            print(f"{n}: not available", file=sys.stderr)
        continue
    q = m.get("queue") or {}
    jobs = int(q.get("used", 0)) + int(q.get("waiting", 0))
    if verbose:
        print("%s: %s running, %s queued, %s slots" % (n, q.get("used", 0), q.get("waiting", 0), q.get("total", m.get("slots"))), file=sys.stderr)
    if best is None or jobs < best[0]:
        best = (jobs, n)
print(best[1] if best else names[0])
' "$verbose" "$@"
