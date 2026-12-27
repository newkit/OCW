#!/usr/bin/env bash
# The macOS jobs of .github/workflows/ci.yml on our own Mac, for when GitHub
# has no machine for them (spec 11.2 *GitHub's CI is watched*; ci-status.sh
# exit 4). Not a self-hosted runner: the repository is public.
#
#   scripts/ci-mac-local.sh [SHA]      default: origin/main
#
# Runs the clippy of "build-check (macos-latest)" and the app build of
# "macos-app" through scripts/remote.sh macos run, from a clean detached
# worktree of that commit (never the main checkout), and records the result
# in the main checkout's test-output/checks/mac-local/<sha>.json, which
# ci-status.sh and the dashboard read.
# Exit: 0 passed, 1 failed, 2 nothing was checked and nothing recorded (the
#       Mac is disabled or offline, or the run did not start or finish).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
main=$(dirname "$(git -C "$root" rev-parse --path-format=absolute --git-common-dir)")
nothing() { echo "ci-mac-local: $1 – nothing checked, nothing recorded" >&2; exit 2; }

[ $# -le 1 ] || nothing "usage: ci-mac-local.sh [SHA]"
if [ $# = 0 ]; then
  git -C "$root" fetch -q origin main || nothing "origin could not be asked for main"
fi
sha=$(git -C "$root" rev-parse --verify --quiet "${1:-origin/main}^{commit}") || nothing "unknown commit ${1:-origin/main}"

tmp=${TMPDIR:-$HOME/tmp}
case $tmp in /tmp | /tmp/*) tmp=$HOME/tmp ;; esac  # never /tmp (CLAUDE.md)
mkdir -p "$tmp"
exec 9>"$tmp/ocw-mac-check.lock"
flock -n 9 || nothing "another ci-mac-local.sh is running"
wt=$tmp/ocw-mac-check
if [ -e "$wt/.git" ]; then
  git -C "$wt" checkout -q --force --detach "$sha" && git -C "$wt" clean -qfd || nothing "the worktree $wt could not be reset"
else
  git -C "$root" worktree prune
  git -C "$root" worktree add -q --force --detach "$wt" "$sha" || nothing "no worktree of $sha"
fi
# The model files are Git LFS objects; pointers would fail the build.
if [ -n "$(git -C "$wt" lfs ls-files 2>/dev/null)" ]; then
  git -C "$wt" lfs pull || nothing "git lfs pull failed"
fi

remote=$wt/scripts/remote.sh
"$remote" macos enabled || nothing "the Mac is disabled for building"
out=$tmp/ocw-mac-check.log
# As the jobs run it: ci.yml's env, then both, each with its own exit code.
cmd="export CARGO_TERM_COLOR=always RUSTFLAGS='-D warnings'
cargo clippy --workspace --all-targets; clippy=\$?
scripts/build-macos-app.sh target/macos; app=\$?
echo \"@@ocw-mac-local clippy=\$clippy app=\$app\""
code=0
(cd "$wt" && OCW_REMOTE_CHECKOUT=mac-check "$remote" macos run "$cmd") 2>&1 | tee "$out" || code=$?
case $code in
  3) nothing "the Mac is disabled (remote.sh exit 3)" ;;
  75) nothing "the Mac had no room to start the run (remote.sh exit 75)" ;;
  255) nothing "the Mac is offline or the connection broke (remote.sh exit 255)" ;;
esac
line=$(grep -E '^@@ocw-mac-local clippy=[0-9]+ app=[0-9]+' "$out" | tail -n 1) \
  || nothing "the run did not finish (remote.sh exit $code)"
clippy=${line#*clippy=}; clippy=${clippy%% *}
app=${line##*app=}; app=${app%%[!0-9]*}
result=pass
[ "$clippy" = 0 ] && [ "$app" = 0 ] || result=fail

if [ -n "${OCW_CI_STATUS_DIR:-}" ]; then dir=$(dirname "$OCW_CI_STATUS_DIR"); else dir=$main/test-output; fi
dir=$dir/checks/mac-local
mkdir -p "$dir"
printf '{"sha": "%s", "result": "%s", "clippy_exit": %s, "app_exit": %s, "time": "%s"}\n' \
  "$sha" "$result" "$clippy" "$app" "$(date -Iseconds)" >"$dir/$sha.json.tmp"
mv "$dir/$sha.json.tmp" "$dir/$sha.json"
echo "ci-mac-local: ${result}ed on our own Mac: ${sha:0:10} (clippy exit $clippy, app build exit $app)"
[ "$result" = pass ]
