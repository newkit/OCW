#!/usr/bin/env bash
# The full runs of "merge checks run only what changed", stage 2 (spec 11.2
# *Only what changed*; decided 2026-12-18: P2 (c), P3 (a)), at origin/main.
# No timer (CLAUDE.md: timers only when the user asks): the coordinator
# starts them – the nightly run once a day (like windows-catchup.sh), the
# traced run once a week.
#
#   scripts/check-nightly.sh run [--plan]     the nightly full run without
#       skipping: scripts/merge-check.sh --nightly at origin/main – the least
#       busy of marge, leela, ct5000 and ocw-ibg-build (a tie goes to the `heavy` one; both test halves), the Mac's parts (lint,
#       wasm) when it is online; passes recorded as usual; a unit that fails
#       with the fingerprint of a recorded pass is a skip bug
#       (test-output/checks/skip-bugs.jsonl, the build dashboard's Checks
#       panel). make check-nightly.
#   scripts/check-nightly.sh trace [--machine M] [--plan]   the traced weekly
#       run: scripts/check_trace.py run at origin/main; unknown reads fail it
#       and print a ready-to-paste [inputs] entry; apply it in a branch with
#       `scripts/check_trace.py compare latest --update` and commit it after
#       a review. make check-trace.
#   scripts/check-nightly.sh status           the last results
#
# Both use a detached worktree of the main checkout at origin/main
# (.claude/worktrees/check-nightly, reused, forced onto the commit, `git lfs
# pull` for the model files) and one lock, so they never run at once.
set -uo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
cd "$here" || exit 1
REPO=$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")
WT=${OCW_CHECK_NIGHTLY_TREE:-$REPO/.claude/worktrees/check-nightly}
RD=${OCW_CHECK_RECORDS:-$REPO/test-output/checks}
mkdir -p "$RD"

prepare_tree() { # REF: the worktree $WT exactly at REF (local changes dropped)
  local want got
  want=$(git rev-parse --verify "$1^{commit}") || { echo "check-nightly: no commit $1" >&2; return 1; }
  if [ -e "$WT/.git" ]; then
    git -C "$WT" checkout -q -f --detach "$want" && git -C "$WT" reset -q --hard "$want" \
      && git -C "$WT" clean -q -fd -e test-output/ \
      || { echo "check-nightly: checkout of ${want:0:10} in $WT failed" >&2; return 1; }
  else
    git worktree add -q -f --detach "$WT" "$want" \
      || { echo "check-nightly: worktree add of ${want:0:10} in $WT failed" >&2; return 1; }
  fi
  got=$(git -C "$WT" rev-parse HEAD) || return 1
  [ "$got" = "$want" ] || { echo "check-nightly: $WT is at ${got:0:10}, not ${want:0:10}" >&2; return 1; }
  git -C "$WT" lfs pull >/dev/null 2>&1
  if [ "$(head -c 4 "$WT/artwork/3dmodels/riders/rider-body.glb" 2>/dev/null)" != glTF ]; then
    echo "check-nightly: git lfs pull failed in $WT (model files are pointers)" >&2; return 1
  fi
}

at_main() { # CMD...: run CMD in the worktree at origin/main, under the lock
  exec 9>"$RD/check-nightly.lock"
  flock -n 9 || { echo "check-nightly: another run holds $RD/check-nightly.lock"; exit 0; }
  git fetch -q origin || { echo "check-nightly: git fetch failed" >&2; exit 1; }
  prepare_tree origin/main || exit 1
  echo "check-nightly: $(git -C "$WT" log -1 --format='%h %s' | cut -c1-90)"
  (cd "$WT" && OCW_REMOTE_DIR= OCW_CHECK_RECORDS="$RD" "$@")
  rc=$?
  git -C "$WT" checkout -q -f -- . 2>/dev/null || true # Cargo.lock copied back from a machine
  return $rc
}

cmd=${1:-status}; shift || true
case "$cmd" in
  run) at_main scripts/merge-check.sh --nightly "$@"; exit $? ;;
  trace) at_main python3 scripts/check_trace.py run "$@"; exit $? ;;
  status)
    for f in nightly/latest.json trace/latest.json; do
      if [ -f "$RD/$f" ]; then
        python3 -c 'import json,sys; r=json.load(open(sys.argv[1])); print("%-8s %s %s exit %s %s" % (sys.argv[2], r.get("time"), (r.get("head") or "")[:10], r.get("exit"), r.get("status") or ("%d skip bug(s)" % r.get("skip_bugs", 0))))' "$RD/$f" "${f%%/*}"
      else
        echo "${f%%/*}: no run yet"
      fi
    done
    [ -s "$RD/skip-bugs.jsonl" ] && echo "skip bugs: $(wc -l <"$RD/skip-bugs.jsonl") recorded ($RD/skip-bugs.jsonl)"
    exit 0 ;;
  *) sed -n '2,25p' "$0"; exit 2 ;;
esac
