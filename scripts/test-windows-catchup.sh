#!/usr/bin/env bash
# Tests of scripts/windows-catchup.sh's scratch worktree (spec 11.2 *Faster
# merges*): a dirty Cargo.lock must not stop the checkout, a failed checkout
# must fail the script, and HEAD must be the commit asked for. A temp repo, no
# Windows machine, state in a temp dir.
set -uo pipefail
src=$(cd "$(dirname "$0")" && pwd)
T=$(mktemp -d "${TMPDIR:-/home/claude/tmp}/wc-test.XXXXXX")
trap 'rm -rf "$T"' EXIT
fail=0
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; fail=1; }

R=$T/repo
git init -q "$R"
git -C "$R" config user.email t@example.invalid; git -C "$R" config user.name Tester
mkdir "$R/scripts"; cp "$src/windows-catchup.sh" "$R/scripts/"
echo old >"$R/Cargo.lock"; git -C "$R" add -A; git -C "$R" commit -qm one
c1=$(git -C "$R" rev-parse HEAD)
echo new >"$R/Cargo.lock"; echo x >"$R/other.txt"; git -C "$R" add -A; git -C "$R" commit -qm two
c2=$(git -C "$R" rev-parse HEAD)
export OCW_WIN_CATCHUP=$T/state OCW_WIN_CATCHUP_TREE=$T/wt
mkdir -p "$OCW_WIN_CATCHUP"
wc() { (cd "$R" && scripts/windows-catchup.sh "$@"); }

wc prepare "$c1" >/dev/null 2>&1 && [ "$(git -C "$T/wt" rev-parse HEAD)" = "$c1" ] && ok "creates the worktree at the commit" || bad "creates the worktree"

# dirty Cargo.lock (as copied back from Windows) and a dirty tracked file
echo "from windows" >"$T/wt/Cargo.lock"; echo junk >"$T/wt/other.txt" 2>/dev/null
wc prepare "$c2" >/dev/null 2>&1; rc=$?
[ $rc = 0 ] && [ "$(git -C "$T/wt" rev-parse HEAD)" = "$c2" ] && [ "$(command cat "$T/wt/Cargo.lock")" = new ] \
  && ok "dirty Cargo.lock: checkout still lands on the right commit" || bad "dirty Cargo.lock (rc=$rc)"

# a checkout that fails: unknown commit, then a broken worktree
before=$(command cat "$OCW_WIN_CATCHUP/covered.txt" 2>/dev/null | md5sum)
wc prepare deadbeefdeadbeef >/dev/null 2>&1; rc=$?
[ $rc != 0 ] && ok "unknown commit: non-zero exit" || bad "unknown commit exits $rc"
rm -f "$T/wt/.git"; echo "gitdir: $T/nowhere" >"$T/wt/.git"
wc prepare "$c1" >/dev/null 2>&1; rc=$?
[ $rc != 0 ] && ok "failed checkout: non-zero exit" || bad "failed checkout exits $rc"
after=$(command cat "$OCW_WIN_CATCHUP/covered.txt" 2>/dev/null | md5sum)
[ "$before" = "$after" ] && ok "covered.txt unchanged" || bad "covered.txt changed"
exit $fail
