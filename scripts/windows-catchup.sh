#!/usr/bin/env bash
# Windows after the push, once a day (spec 11.2 *Faster merges*, decided
# 2026-12-15): merge agents no longer run `cargo test --workspace` on
# Windows before pushing. They note each pushed merge that changes Rust code
# here (`add`), and once a day – or at the end of a batch of merges – the
# coordinator runs the Windows tests once on the current origin/main
# (`run`), which covers every noted merge main contains. A Windows-only
# failure gets a fix commit (then `run` again). No timer: the coordinator
# starts it. Release builds run on Windows as before.
#
#   scripts/windows-catchup.sh add [SHA [NAME]]  note a pushed merge (default:
#                                    origin/main, named by its subject); one
#                                    that changes no Rust code (*.rs, Cargo.*,
#                                    proto/, build scripts, assets, …) is
#                                    skipped with a note
#   scripts/windows-catchup.sh status            pending merges, the last runs
#   scripts/windows-catchup.sh run [--force] [--machine NAME]
#                                    `cargo test --workspace` on NAME (default
#                                    Win11Builder) at origin/main, for every
#                                    pending merge main contains; on success
#                                    covered.txt records them; on a failure
#                                    they stay pending; nothing pending:
#                                    nothing to do (--force runs anyway)
#
# State in $OCW_WIN_CATCHUP (default /home/claude/tmp/win-catchup; the
# formats of the coordinator's earlier win-catchup.sh there, which this
# replaces):
#   pending.txt  "SHA NAME" per noted merge ('#' lines are comments)
#   covered.txt  "SHA NAME main=TESTED rc=0" per merge a passing run covered
#   results.log  START / PASS / FAIL / LOST lines
#   run-TESTED.log  the run's output; lock: one run at a time
# The run builds a detached worktree at origin/main
# (.claude/worktrees/win-catchup of the main checkout, reused, `git lfs pull`
# for the model files), which remote.sh syncs to the machine's OCW-HEAD
# checkout (detached builds; only a size cap on its target/, so it stays warm) with one
# cargo job and without sccache (the settings the Windows runs proved with:
# the MSVC linker runs out of memory with more), at most 8 h. The worktree is
# forced onto the commit (local changes dropped) and verified; a failure aborts
# the run with nothing recorded.
set -uo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
D=${OCW_WIN_CATCHUP:-/home/claude/tmp/win-catchup}
mkdir -p "$D"
touch "$D/pending.txt" "$D/covered.txt"
cd "$here" || exit 1
REPO=$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")
WT=${OCW_WIN_CATCHUP_TREE:-$REPO/.claude/worktrees/win-catchup}
log() { echo "$(date '+%F %T') $*" >>"$D/results.log"; }

# Paths whose change can change what Windows builds or tests.
rust_re='(\.rs$|(^|/)Cargo\.(toml|lock)$|^proto/|(^|/)build\.rs$|^rust-toolchain|^\.cargo/|^assets/|^artwork/3dmodels/|^crates/[^/]+/(tests|testdata|data)/|^apps/[^/]+/(tests|data)/|^services/)'
changes_rust() { # SHA: does it (against its first parent) touch Rust code?
  local base
  base=$(git rev-parse -q --verify "$1^1" 2>/dev/null) || return 0
  git diff --name-only "$base" "$1" | grep -qE "$rust_re"
}
# in FILE... SHA: a line's first field (full or abbreviated, 7+) names SHA's commit.
in_list() { local sha=$1; shift; awk -v s="$sha" '$1 !~ /^#/ && length($1) >= 7 && (index(s, $1) == 1 || index($1, s) == 1) { f = 1 } END { exit !f }' "$@"; }
noted() { in_list "$1" "$D/pending.txt" "$D/covered.txt"; }
# The two lists are append-only. A passing run records coverage even
# for a note written with a shorter id. Match either prefix as in in_list.
pending() {
  awk '
    /^[[:space:]]*(#|$)/ { next }
    FILENAME == ARGV[1] {
      if (length($1) >= 7) {
        k = substr($1, 1, 7)
        covered[k] = covered[k] " " $1
      }
      next
    }
    function seen(sha, ids, i) {
      split(covered[substr(sha, 1, 7)], ids)
      for (i in ids)
        if (index(sha, ids[i]) == 1 || index(ids[i], sha) == 1) return 1
      return 0
    }
    !seen($1)
  ' "$D/covered.txt" "$D/pending.txt"
}

# prepare_tree REF: the scratch worktree $WT on exactly REF (detached). The tree
# is dedicated to this script and remote.sh copies Cargo.lock back into it from
# Windows, so local changes are thrown away (checkout -f + reset --hard); a
# failed checkout or a HEAD that is not REF is an error (2026-12-16: a dirty
# Cargo.lock made the plain checkout fail, the old commit was tested and the
# merges were recorded as covered at the new one).
prepare_tree() {
  local want got
  want=$(git rev-parse --verify "$1^{commit}") || { echo "windows-catchup: no commit $1" >&2; return 1; }
  if [ -e "$WT/.git" ]; then
    git -C "$WT" checkout -q -f --detach "$want" && git -C "$WT" reset -q --hard "$want" \
      || { echo "windows-catchup: checkout of ${want:0:10} in $WT failed" >&2; return 1; }
  else
    git worktree add -q -f --detach "$WT" "$want" \
      || { echo "windows-catchup: worktree add of ${want:0:10} in $WT failed" >&2; return 1; }
  fi
  got=$(git -C "$WT" rev-parse HEAD) || return 1
  [ "$got" = "$want" ] || { echo "windows-catchup: $WT is at ${got:0:10}, not ${want:0:10}" >&2; return 1; }
}

cmd=${1:-status}; shift || true
case "$cmd" in
  add)
    git fetch -q origin main 2>/dev/null || true
    sha=$(git rev-parse --verify "${1:-origin/main}^{commit}") || exit 2
    name=${2:-$(git log -1 --format=%s "$sha" | cut -c1-80)}
    if noted "$sha"; then echo "windows-catchup: ${sha:0:10} already noted"; exit 0; fi
    if ! changes_rust "$sha"; then echo "windows-catchup: ${sha:0:10} changes no Rust code: no Windows run needed"; exit 0; fi
    printf '%s %s\n' "$sha" "$name" >>"$D/pending.txt"
    echo "windows-catchup: ${sha:0:10} pending ($(pending | grep -c .) in all)" ;;
  status)
    pending | awk '
      {
        sub(/^[[:space:]]+/, "")
        notes[NR] = "  " substr($1, 1, 10) substr($0, length($1) + 1)
      }
      END {
        print "windows-catchup: " NR " merge(s) pending a Windows run"
        for (i = 1; i <= NR; i++) print notes[i]
      }'
    [ -s "$D/results.log" ] && { echo "last runs:"; tail -n 4 "$D/results.log" | sed 's/^/  /'; }
    exit 0 ;;
  prepare) # REF: (used by run, and by the tests) put the scratch worktree on REF
    prepare_tree "${1:?prepare REF}"; exit $? ;;
  run)
    machine=Win11Builder force=0
    while [ $# -gt 0 ]; do
      case "$1" in
        --force) force=1 ;;
        --machine) machine=$2; shift ;;
        *) echo "windows-catchup: unknown option $1" >&2; exit 2 ;;
      esac
      shift
    done
    exec 9>"$D/lock"
    flock -n 9 || { echo "windows-catchup: another run holds $D/lock"; exit 0; }
    git fetch -q origin || { echo "windows-catchup: git fetch failed" >&2; exit 1; }
    todo=()
    while read -r sha name; do
      git merge-base --is-ancestor "$sha" origin/main 2>/dev/null && todo+=("$sha $name")
    done < <(pending)
    if [ ${#todo[@]} -eq 0 ] && [ $force = 0 ]; then echo "windows-catchup: nothing pending in origin/main"; exit 0; fi
    scripts/remote.sh "$machine" enabled || exit 3
    if ! timeout 30 scripts/remote.sh "$machine" ssh 'echo up' >/dev/null 2>&1; then
      echo "$(date '+%F %T') $machine unreachable, ${#todo[@]} waiting" >"$D/last-probe"
      echo "windows-catchup: $machine unreachable; ${#todo[@]} merge(s) wait"; exit 3
    fi
    main=$(git rev-parse --short origin/main)
    prepare_tree "$main" || { log "ABORT main $main: the worktree is not at the commit to test"; exit 1; }
    git -C "$WT" lfs pull >/dev/null 2>&1
    if [ "$(head -c 4 "$WT/artwork/3dmodels/riders/rider-body.glb" 2>/dev/null)" != glTF ]; then
      echo "windows-catchup: git lfs pull failed in $WT (model files are pointers)" >&2; exit 1
    fi
    log "START Windows cargo test --workspace on main $main for: $(printf '%s, ' "${todo[@]}")"
    echo "windows-catchup: cargo test --workspace on $machine at $main for ${#todo[@]} merge(s); log $D/run-$main.log"
    t0=$(date +%s)
    (cd "$WT" && OCW_REMOTE_DIR= OCW_REMOTE_CHECKOUT= OCW_REMOTE_JOBS=1 OCW_SCCACHE=0 OCW_AUDIO=off OCW_REMOTE_LABEL="Windows catch-up ${main:0:8}" \
      timeout 8h scripts/remote.sh "$machine" run 'cargo test --workspace --no-fail-fast') >"$D/run-$main.log" 2>&1
    rc=$?
    secs=$(($(date +%s) - t0))
    git -C "$WT" checkout -q -f -- . 2>/dev/null || true # Cargo.lock etc. copied back from the machine
    fails=$(grep -cE '^test .* FAILED$|test result: FAILED' "$D/run-$main.log")
    oks=$(grep -c 'test result: ok' "$D/run-$main.log")
    if [ $rc -eq 255 ] || { [ $rc -ne 0 ] && [ "$oks" -eq 0 ] && [ "$fails" -eq 0 ]; }; then
      log "LOST main $main rc=$rc (connection lost or no test ran); will retry"
      echo "windows-catchup: no test ran (exit $rc, connection lost?): run again"; exit 1
    fi
    if [ $rc -ne 0 ]; then
      log "FAIL main $main rc=$rc failed=$fails ok-groups=$oks log=$D/run-$main.log"
      grep -E '^test .* FAILED$|^error(\[|:)' "$D/run-$main.log" | head -n 20
      echo "windows-catchup: FAILED after $secs s: the merges stay pending – fix (a fix commit) and run again"
      exit "$rc"
    fi
    for t in "${todo[@]}"; do echo "${t%% *} ${t#* } main=$main rc=0" >>"$D/covered.txt"; done
    log "PASS main $main rc=0 ok-groups=$oks seconds=$secs"
    echo "windows-catchup: passed in $secs s; ${#todo[@]} merge(s) covered" ;;
  *)
    sed -n '2,37p' "$0"; exit 2 ;;
esac
