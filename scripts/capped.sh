#!/usr/bin/env bash
# Runs a heavy local job in its own memory-capped systemd unit, so an
# overrun kills only that job and not the whole Claude session (deb ran out
# of memory on 2026-12-10 00:25: a local video render beside the session's
# agents took the session's scope to 14.6 GB plus swap).
#
#   scripts/capped.sh [--max 6G] [--name LABEL] -- CMD ...
#
# Runs CMD with `systemd-run --user --scope -p MemoryMax=6G -p MemorySwapMax=1G`
# and oom_score_adj 500 (set by a small wrapper: scopes lack the property) and returns its exit code. When the job is killed
# for memory (signal 9 / exit 137) it says so. Where `systemd-run --user` is
# missing or has no user manager (build machines, macOS) it runs CMD plainly,
# with a note. OCW_CAPPED_FORCE_PLAIN=1 forces the plain path, OCW_CAPPED_SWAP=SIZE changes the swap cap (tests).
set -uo pipefail
max=6G name=job
while [ $# -gt 0 ]; do
  case "$1" in
    --max) max=${2:?--max needs a size}; shift 2 ;;
    --name) name=${2:?--name needs a label}; shift 2 ;;
    --) shift; break ;;
    -h|--help) sed -n '2,13p' "$0"; exit 0 ;;
    *) break ;;
  esac
done
[ $# -gt 0 ] || { echo "capped.sh: no command (usage: capped.sh [--max 6G] [--name LABEL] -- CMD ...)" >&2; exit 2; }

if [ "${OCW_CAPPED_FORCE_PLAIN:-0}" != 1 ] && command -v systemd-run >/dev/null 2>&1 \
   && systemd-run --user --scope --quiet true >/dev/null 2>&1; then
  unit="ocw-capped-$name-$$"
  # a scope has no OOMScoreAdjust property: the wrapper sets it (raising is allowed)
  systemd-run --user --scope --quiet --unit="$unit" -p MemoryMax="$max" -p MemorySwapMax="${OCW_CAPPED_SWAP:-1G}" -- \
    sh -c 'echo 500 >/proc/self/oom_score_adj 2>/dev/null; exec "$@"' capped "$@"
  rc=$?
  if [ $rc -eq 137 ] || [ $rc -eq 9 ]; then
    echo "capped.sh: '$name' was killed (exit $rc), most likely for passing its memory cap of $max; only it was stopped. Raise --max or move the job to a build machine." >&2
  fi
  exit $rc
fi
echo "capped.sh: no systemd-run --user here; running '$name' without a memory cap" >&2
exec "$@"
