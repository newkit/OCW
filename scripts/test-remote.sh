#!/usr/bin/env bash
# Tests pieces of scripts/remote.sh that run on the build machines, locally
# (no machine needed): the first-come-first-served rule of the build slots
# (`ocw_older` against fake task markers), remote-gc.sh's choice of the
# checkouts to clean (the shared cleanup rules), the tree copy (snapshot at invocation, content-based
# sync without source mtimes, the slot/sync handshake, the Windows manifest
# diff) and the build log's cargo numbers (scripts/build_profile.py, also its own unit tests).
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD
fail=0
check() { if [ "$1" = "$2" ]; then echo "ok   $3"; else echo "FAIL $3 (got $1, want $2)"; fail=1; fi; }

# The remote shell function, as remote.sh joins it into one line.
fn=$(awk '/^read -r -d .. slot_fifo/ { f = 1; next } f && /^EOF/ { exit } f' scripts/remote.sh | tr '\n' ' ')
[ -n "$fn" ] || { echo "FAIL: slot_fifo not found in remote.sh"; exit 1; }
ocw_tmp=$(mktemp -d); ocw_d=$ocw_tmp/ocw-tasks; mkdir "$ocw_d"
eval "$(grep -v '^#' scripts/remote-tasks.sh)"
sleep 60 & live=$!
trap 'kill $live 2>/dev/null || true; rm -rf "$ocw_tmp"' EXIT
ocw_t0=1000
ocw_f=$ocw_d/$$-1000.json
eval "$fn"
marker() { # pid state start
  printf '{"v":1,"pid":%s,"state":"%s","slot":null,"start":%s,"since":1}\n' "$1" "$2" "$3" >"$ocw_d/$1-$3.json"
}
older() { if ocw_older; then echo yes; else echo no; fi; }
marker $$ waiting 1000
check "$(older)" no "alone: take a free slot"
marker "$live" running 900
check "$(older)" no "an older running task does not count"
marker "$live" waiting 1100
check "$(older)" no "a younger waiting run goes after this one"
marker 999999 waiting 900
check "$(older)" no "an older waiting marker of a dead process is ignored"
marker "$live" waiting 950
check "$(older)" yes "an older waiting run goes first"
rm -f "$ocw_d"/*.json
marker $$ waiting 1000
if [ "$live" -lt $$ ]; then want=yes; else want=no; fi
marker "$live" waiting 1000
check "$(older)" $want "same second: the lower PID goes first"

# The merge slot's queue and the long runs held back by a merge check
# (spec 11.2 *Faster merges*): separate queues, held runs in neither.
kmarker() { # pid state start extra-json
  printf '{"v":1,"pid":%s,"state":"%s","slot":null,"start":%s,"since":1,%s}\n' "$1" "$2" "$3" "$4" >"$ocw_d/$1-$3.json"
}
rm -f "$ocw_d"/*.json
ocw_q=
marker $$ waiting 1000
kmarker "$live" waiting 900 '"hold":"merge","kind":"long","q":""'
check "$(older)" no "fifo: an older long run held back by a merge check does not hold up the queue"
kmarker "$live" waiting 900 '"hold":"","kind":"merge","q":"merge"'
check "$(older)" no "fifo: an older run waiting for the merge slot is not in the normal queue"
ocw_q=merge
check "$(older)" yes "fifo: ... but in the merge slot's queue"
kmarker "$live" waiting 900 '"hold":"","kind":"normal","q":""'
check "$(older)" no "fifo: a merge run does not wait behind the normal queue"
ocw_q=
mbusy() { if ocw_mbusy; then echo yes; else echo no; fi; }
rm -f "$ocw_d"/*.json
marker $$ waiting 1000
check "$(mbusy)" no "merge busy: no merge run"
kmarker "$live" running 900 '"kind":"normal","q":""'
check "$(mbusy)" no "merge busy: a normal run is no merge check"
kmarker 999999 running 900 '"kind":"merge","q":"merge"'
check "$(mbusy)" no "merge busy: the marker of a dead merge run is ignored"
kmarker "$live" running 900 '"kind":"merge","q":"merge"'
check "$(mbusy)" yes "merge busy: a running merge check"
kmarker "$live" waiting 900 '"kind":"merge","q":"merge"'
check "$(mbusy)" yes "merge busy: a waiting merge check too"
rm -f "$ocw_d"/*.json

# remote-gc.sh: which checkouts lose their target/ – the rule set shared with
# the dashboard's janitor (tools/build-dashboard/cleanup_rules.py): the rules
# over made-up listings, the git facts of a scratch repo, the POSIX snippets
# against a scratch directory, the PowerShell snippets as text.
if PYTHONDONTWRITEBYTECODE=1 python3 tools/build-dashboard/test_cleanup_rules.py >"$ocw_d/gc.log" 2>&1; then
  echo "ok   gc: cleanup rules ($(sed -n 's/^Ran \([0-9]*\) tests.*/\1/p' "$ocw_d/gc.log") tests)"
else
  cat "$ocw_d/gc.log"; echo "FAIL gc: cleanup rules"; fail=1
fi
rm -f "$ocw_d/gc.log"
check "$(scripts/remote-gc.sh --help | grep -oE 'OCW_GC_[A-Z0-9_]+' | sort -u | wc -l)" 15 "gc: --help lists the thresholds"

# remote.sh's tree copy (v2.63): the snapshot taken at invocation, the
# content-based rsync without source mtimes, the slot/sync handshake and the
# Windows manifest diff – run locally against scratch directories.
fns=""
for f in snapshot_tree win_changed with_sync sync_watch profile_hash profile_check janitor_log json_str; do
  fns+=$(awk -v f="$f" '$0 ~ "^" f "\\(\\) \\{" { p = 1; print; if ($0 ~ /\}[ \t]*$/) exit; next } p { print } p && /^}/ { exit }' scripts/remote.sh)$'\n'
done
fns+=$(grep '^rsync_sync_opts=' scripts/remote.sh)$'\n'
s=$(mktemp -d)
(
  set -e
  eval "$fns"
  cd "$s"
  gq() { git -c user.name=t -c user.email=t@t "$@"; }
  gq init -q -b main src && cd src
  mkdir -p crates/a config
  echo "new code" >crates/a/lib.rs; echo same >same.txt; echo secret >config/machines.toml; echo gone >gone.txt
  printf 'config/\n' >.gitignore
  gq add -A && gq commit -q -m one
  echo untracked >extra.txt; rm gone.txt
  snapshot_tree
  check "$(LC_ALL=C sort "$snap_dir/list" | tr '\n' ' ')" ".gitignore crates/a/lib.rs extra.txt gone.txt same.txt " "snapshot: tracked + untracked, config/ left out"
  check "$(cat "$snap_dir/tree/crates/a/lib.rs")" "new code" "snapshot: content copied"
  echo "edited after the invocation" >crates/a/lib.rs
  check "$(cat "$snap_dir/tree/crates/a/lib.rs")" "new code" "snapshot: later edits (a merge) do not reach it"
  check "$([ -e "$snap_dir/tree/gone.txt" ] && echo yes || echo no)" no "snapshot: deleted files only in the list"
  # The machine's checkout, built at "build time" B after the newer file.
  dst=$s/dst; mkdir -p "$dst/crates/a"
  echo "newer code" >"$dst/crates/a/lib.rs"; echo same >"$dst/same.txt"; echo x >"$dst/gone.txt"
  touch -d '2024-01-02 00:00' "$dst/crates/a/lib.rs" "$dst/same.txt"
  # The snapshot's lib.rs is older content with an older mtime (a revert).
  touch -d '2023-06-01 00:00' "$snap_dir/tree/crates/a/lib.rs"
  (cd "$snap_dir/tree" && rsync "${rsync_sync_opts[@]}" --delete-missing-args --files-from="$snap_dir/list" ./ "$dst/")
  check "$(cat "$dst/crates/a/lib.rs")" "new code" "sync: the snapshot's content arrives"
  check "$([ "$(stat -c %Y "$dst/crates/a/lib.rs")" -gt "$(date -d '2024-01-02' +%s)" ] && echo fresh || echo stale)" fresh \
    "sync: a changed file gets the copy's time, not its older source mtime (cargo rebuilds it)"
  check "$(stat -c %Y "$dst/same.txt")" "$(date -d '2024-01-02 00:00' +%s)" "sync: unchanged files are not touched (no rebuild)"
  check "$([ -e "$dst/gone.txt" ] && echo yes || echo no)" no "sync: files deleted here are deleted there"
  check "$([ -e "$dst/config" ] && echo yes || echo no)" no "sync: config/ is never sent"
  # The dev profile check: the hash follows [profile.dev*] / [profile.test]
  # only; a change removes the checkout's target/debug once (here a scratch
  # "machine": SSH=(bash) and target=-c run the remote command locally).
  printf '[package]\nname = "x"\n[profile.dev]\ndebug = 1\n[profile.release]\nlto = true\n' >"$snap_dir/tree/Cargo.toml"
  h1=$(profile_hash)
  sed -i 's/lto = true/lto = false/' "$snap_dir/tree/Cargo.toml"
  check "$(profile_hash)" "$h1" "profile: a release-profile change does not count"
  tasks_sh="ocw_tmp=$s; $(grep -v '^#' "$root/scripts/remote-tasks.sh")"
  os=linux SSH=(bash) target=-c repo=$s/machine checkout_dir=OCW-test-profile-$$ machine=testbox log_root=$s/log
  mkdir -p "$repo/target/debug" "$repo/target/release"; echo x >"$repo/target/debug/a"
  profile_check 1 2>/dev/null
  check "$(cat "$repo/.ocw-profile-hash")/$([ -d "$repo/target/debug" ] && echo kept)" "$h1/kept" "profile: the first run only records the hash"
  sed -i 's/debug = 1/debug = 2/' "$snap_dir/tree/Cargo.toml"
  check "$([ "$(profile_hash)" != "$h1" ] && echo changed)" changed "profile: a dev-profile change changes the hash"
  profile_check 1 2>/dev/null
  check "$([ -d "$repo/target/debug" ] && echo kept || echo removed)/$([ -d "$repo/target/release" ] && echo release-kept)" \
    "removed/release-kept" "profile: changed dev profile removes target/debug only"
  check "$(grep -c '"kind":"profile"' "$s"/log/*/janitor.jsonl)" 1 "profile: the deletion is logged to janitor.jsonl"
  # Regression (Win11Builder, 2026-11-13): the remote files were touched
  # into the future to force a rebuild, a build ran, then newer content came
  # with an OLDER local mtime (merge time). The changed file must end up
  # newer than that build, whatever the remote mtime was before.
  echo "content before the merge" >"$dst/crates/a/lib.rs"
  touch -d '+1 day' "$dst/crates/a/lib.rs" "$dst/same.txt"
  echo dep-info >"$dst/build.d"; touch -d '-5 seconds' "$dst/build.d"   # the build after the touch
  same_before=$(stat -c %Y "$dst/same.txt")
  echo "merged content: the new field" >"$snap_dir/tree/crates/a/lib.rs"
  touch -d '2022-03-01 00:00' "$snap_dir/tree/crates/a/lib.rs"
  (cd "$snap_dir/tree" && rsync "${rsync_sync_opts[@]}" --delete-missing-args --files-from="$snap_dir/list" ./ "$dst/")
  check "$(cat "$dst/crates/a/lib.rs")" "merged content: the new field" "regression: future-touched remote file gets the new content"
  check "$([ "$dst/crates/a/lib.rs" -nt "$dst/build.d" ] && echo rebuild || echo stale)" rebuild \
    "regression: changed file newer than the last build despite an older local mtime (cargo rebuilds)"
  check "$([ "$(stat -c %Y "$dst/crates/a/lib.rs")" -le "$(date +%s)" ] && echo now || echo future)" now \
    "regression: changed file gets the time of the copy, not the future one"
  check "$(stat -c %Y "$dst/same.txt")" "$same_before" "regression: unchanged files keep their mtime (no rebuild)"
  # Windows: the manifest diff.
  printf 'aaa\tcrates/a/lib.rs\nbbb\tsame.txt\n' >"$s/valid"
  printf 'ccc\tcrates/a/lib.rs\nbbb\tsame.txt\nddd\textra.txt\n' >"$s/hashes"
  check "$(win_changed "$s/valid" "$s/hashes" | tr '\n' ' ')" "crates/a/lib.rs extra.txt " "windows: only changed and new files are sent"
  # A file touched on the machine no longer matches its manifest entry
  # (size and mtime), so the machine leaves it out of VALID: it is sent
  # again and unpacked with tar -m (mtime = now), never trusted by mtime.
  printf 'aaa\tcrates/a/lib.rs\n' >"$s/valid"
  check "$(win_changed "$s/valid" "$s/hashes" | tr '\n' ' ')" "crates/a/lib.rs same.txt extra.txt " \
    "windows: a file touched there is re-sent with the time of the copy"
  # Regression (2026-11-14): a new checkout has no manifest, so VALID is
  # empty; every file must be sent (NR == FNR sent none).
  : >"$s/valid"
  check "$(win_changed "$s/valid" "$s/hashes" | tr '\n' ' ')" "crates/a/lib.rs same.txt extra.txt " \
    "regression: windows: a new checkout (empty manifest) gets every file"
  # Windows extraction, simulated with GNU tar (same -m): the changed file
  # (older local mtime) unpacks with the time of the copy, newer than the
  # build; files not sent keep their time.
  w=$s/win; mkdir -p "$w/crates/a"; echo old >"$w/crates/a/lib.rs"; echo same >"$w/same.txt"
  touch -d '+1 day' "$w/crates/a/lib.rs"; touch -d '2024-01-02 00:00' "$w/same.txt"
  echo d >"$w/build.d"; touch -d '-5 seconds' "$w/build.d"
  (cd "$snap_dir/tree" && tar -cf - crates/a/lib.rs) | tar -xmf - -C "$w"
  check "$(cat "$w/crates/a/lib.rs")/$([ "$w/crates/a/lib.rs" -nt "$w/build.d" ] && echo rebuild)/$([ "$(stat -c %Y "$w/crates/a/lib.rs")" -le "$(date +%s)" ] && echo now)" \
    "merged content: the new field/rebuild/now" "windows (simulated tar -m): changed file newer than the build, not in the future"
  check "$(stat -c %Y "$w/same.txt")" "$(date -d '2024-01-02 00:00' +%s)" "windows (simulated): unsent files untouched"
  # The handshake: the "remote" prints @@ocw-sync once it has its slot,
  # the sync runs then (not before), the remote gets "go" and runs on.
  sync_tree() { echo "sync at $(cat "$s/clock")" >>"$s/synced"; }
  profile_check() { :; }
  echo before-slot >"$s/clock"
  out=$(with_sync bash -c "echo waiting; echo after-slot >'$s/clock'; echo '@@ocw-sync 42'; read -r g; echo \"got \$g\"; read -r more || echo eof; printf tail")
  check "$(printf '%s' "$out" | tr '\n' '|')" "waiting|got go|eof|tail" "handshake: output passes through, stdin gets go, then EOF"
  check "$(cat "$s/synced")" "sync at after-slot" "handshake: the tree is synced once, after the slot is taken"
  check "$([ -s "$snap_dir/sync_s" ] && echo yes || echo no)" yes "handshake: sync time recorded for the build log"
  rm -f "$s/synced"
  out=$(with_sync bash -c 'echo no-handshake; exit 3') && rc=0 || rc=$?
  check "$out/$rc/$([ -e "$s/synced" ] && echo synced || echo none)" "no-handshake/3/none" "handshake: exit code kept, no sync when not asked"
  sync_tree() { return 1; }
  out=$(with_sync bash -c "echo '@@ocw-sync 1'; read -r g; echo \"got \$g\"")
  check "$out" "got fail" "handshake: a failed sync answers fail"
  rm -rf "$snap_dir"
  [ "$fail" = 0 ]
) || fail=1
rm -rf "$s"

# Stale files (spec 11.2): sync_tree end to end for Linux and macOS against
# a local scratch "machine" – `ssh` is a script that runs the command with
# bash (also rsync's remote side). A file moved away here disappears there
# (with its emptied directory); untracked build outputs, git-ignored files
# and anything an earlier sync did not send stay; `..`, absolute paths,
# config/, target/ and paths through a symlinked directory are never
# deleted; the first sync deletes nothing.
for st_os in linux macos; do
  (
    set -e
    sf=""
    for f in snapshot_tree stale_report stale_script stale_paths sweep_candidates sync_tree; do
      sf+=$(awk -v f="$f" '$0 ~ "^" f "\\(\\) \\{" { p = 1; print; if ($0 ~ /\}[ \t]*$/) exit; next } p { print } p && /^}/ { exit }' scripts/remote.sh)$'\n'
    done
    sf+=$(awk '/^read -r -d .. stale_sh / { p = 1 } p { print } p && /^EOF/ { exit }' scripts/remote.sh)$'\n'
    sf+=$(grep -E '^(rsync_sync_opts|sweep_dirs|sweep_skip|sweep_max)=' scripts/remote.sh)$'\n'
    eval "$sf"
    check "$(stale_script | grep -c "'" || true)" 0 "stale ($st_os): the machine script has no single quote (sh -c '…')"
    check "$(stale_script | grep -c '@DIRS@\|@SKIP@' || true)" 0 "stale ($st_os): the sweep's directories and names are filled in"
    x=$(mktemp -d)
    trap 'rm -rf "$x"' EXIT
    printf '#!/usr/bin/env bash\nshift; exec bash -c "$*"\n' >"$x/fake-ssh"; chmod +x "$x/fake-ssh"
    os=$st_os SSH=("$x/fake-ssh") target=fake repo=$x/machine
    mkdir -p "$x/outside"; echo keep >"$x/outside/victim.txt"; echo keep >"$x/outside.txt"
    cd "$x"
    gq() { git -c user.name=t -c user.email=t@t "$@"; }
    gq init -q -b main src && cd src
    mkdir -p apps/desktop/src crates/ocw-ui/src
    echo "mod workshop;" >apps/desktop/src/main.rs; echo "pub fn w() {}" >apps/desktop/src/workshop.rs
    mkdir -p apps/desktop/src/workshop; echo "pub fn p() {}" >apps/desktop/src/workshop/parts.rs
    echo keep >keep.txt; printf '*.log\n' >.gitignore; echo local >notes.log
    gq add -A && gq commit -q -m one
    log=$x/log
    snapshot_tree; sync_tree 2>"$log"; rm -rf "$snap_dir"
    check "$(grep -c 'first sync of this checkout' "$log")/$(cat "$repo/.ocw-sync/synced.txt" | wc -l)" "1/5" "stale ($st_os): the first sync notes it and records the files sent"
    check "$([ -e "$repo/notes.log" ] && echo sent || echo not)" not "stale ($st_os): git-ignored files are not sent"
    # The machine's own files: a build output, a git-ignored log, a file
    # no sync sent, a file in config/.
    mkdir -p "$repo/target/debug" "$repo/config"; echo bin >"$repo/target/debug/ocw"; echo log >"$repo/notes.log"
    echo mine >"$repo/remote-only.txt"; echo secret >"$repo/config/machines.toml"
    gq mv apps/desktop/src/workshop.rs apps/desktop/src/workshop/mod.rs
    gq mv apps/desktop/src/workshop crates/ocw-ui/src/workshop
    gq commit -q -m move
    snapshot_tree; sync_tree 2>"$log"; rm -rf "$snap_dir"
    check "$(cd "$repo" && ls apps/desktop/src/workshop.rs apps/desktop/src/workshop/parts.rs 2>/dev/null | wc -l)/$(cat "$repo/crates/ocw-ui/src/workshop/mod.rs")" \
      "0/pub fn w() {}" "stale ($st_os): files moved away here are deleted there, the new ones arrive"
    check "$([ -d "$repo/apps/desktop/src/workshop" ] && echo left || echo gone)/$([ -f "$repo/apps/desktop/src/main.rs" ] && echo main)" \
      "gone/main" "stale ($st_os): the emptied directory is removed, its parent with files stays"
    check "$(grep -c 'deleted 2 stale file(s) there' "$log")" 1 "stale ($st_os): the deletion is reported"
    check "$(cd "$repo" && cat target/debug/ocw notes.log remote-only.txt config/machines.toml | tr '\n' ' ')" "bin log mine secret " \
      "stale ($st_os): build outputs, git-ignored and never-sent files and config/ stay"
    # A tampered list: only the safe path goes.
    ln -s "$x/outside" "$repo/link"
    echo x >"$repo/fake-old.txt"
    printf '%s\n' ../outside.txt "$x/outside.txt" link/victim.txt config/machines.toml target/debug/ocw fake-old.txt >>"$repo/.ocw-sync/synced.txt"
    snapshot_tree; sync_tree 2>"$log"; rm -rf "$snap_dir"
    check "$(cat "$x/outside.txt" "$x/outside/victim.txt" "$repo/config/machines.toml" "$repo/target/debug/ocw" | tr '\n' ' ')$([ -e "$repo/fake-old.txt" ] && echo kept || echo deleted)" \
      "keep keep secret bin deleted" "stale ($st_os): .., absolute, symlinked-directory, config/ and target/ paths are never deleted"
    check "$(grep -c 'refused 3 stale path' "$log")/$(grep -c 'deleted 1 stale' "$log")" 1/1 "stale ($st_os): the refused paths are reported"
    snapshot_tree; sync_tree 2>"$log"; rm -rf "$snap_dir"
    check "$(wc -c <"$log" | tr -d ' ')" 0 "stale ($st_os): nothing to delete, nothing said"
    # First sync of a checkout seeded from an older tree (v7.00; OCW-HEAD
    # and OCW-merge-ios, 2026-11-27/28: an old apps/desktop/src/workshop/
    # next to workshop.rs): the stale source files of the source
    # directories go, build outputs, data, caches, git-ignored files, the
    # top level and the directories the sync does not own stay.
    repo=$x/seeded
    mkdir -p "$repo/apps/desktop/src/workshop" "$repo/target/debug" "$repo/data/pilot" "$repo/test-output" "$repo/config" \
      "$repo/tools/x/__pycache__" "$repo/tools/x/node_modules/m" "$repo/crates/old/src" "$repo/artwork/old" "$repo/worlds/old" "$repo/crates/ocw-ui/src/workshop"
    echo "pub fn old() {}" >"$repo/apps/desktop/src/workshop/mod.rs"; echo "pub fn old() {}" >"$repo/crates/old/src/lib.rs"
    echo "pub fn w0() {}" >"$repo/crates/ocw-ui/src/workshop/mod.rs"
    echo bin >"$repo/target/debug/ocw"; echo pkg >"$repo/data/pilot/p.ocw"; echo shot >"$repo/test-output/a.txt"; echo s >"$repo/config/machines.toml"
    echo pyc >"$repo/tools/x/__pycache__/a.pyc"; echo js >"$repo/tools/x/node_modules/m/i.js"; echo log >"$repo/crates/old/build.log"
    echo top >"$repo/release.txt"; echo art >"$repo/artwork/old/a.glb"; echo w >"$repo/worlds/old/p.toml"
    ln -s "$x/outside" "$repo/scripts"
    snapshot_tree; sync_tree 2>"$log"; rm -rf "$snap_dir"
    check "$(cd "$repo" && ls apps/desktop/src/workshop/mod.rs crates/old/src/lib.rs 2>/dev/null | wc -l)/$([ -d "$repo/apps/desktop/src/workshop" ] && echo left || echo gone)/$(cat "$repo/crates/ocw-ui/src/workshop/mod.rs" "$repo/apps/desktop/src/main.rs" | tr '\n' ' ')" \
      "0/gone/pub fn w() {} mod workshop; " "stale ($st_os): the first sync deletes the stale source files of an older tree, then the tree arrives"
    check "$(cd "$repo" && cat target/debug/ocw data/pilot/p.ocw test-output/a.txt config/machines.toml tools/x/__pycache__/a.pyc tools/x/node_modules/m/i.js crates/old/build.log release.txt artwork/old/a.glb worlds/old/p.toml "$x/outside/victim.txt" | tr '\n' ' ')" \
      "bin pkg shot s pyc js log top art w keep " "stale ($st_os): the first sync keeps target/, data/, test-output/, config/, caches, git-ignored files, the top level, artwork/, worlds/ and symlinked directories"
    check "$(grep -c 'first sync of this checkout' "$log")/$(grep -c 'deleted 2 file(s) there that are not in this tree (first sync: left from an older tree): apps/desktop/src/workshop/mod.rs crates/old/src/lib.rs$' "$log")" \
      "1/1" "stale ($st_os): the sweep is reported with its count and paths"
    mkdir -p "$repo/crates/old/src"; echo "pub fn old() {}" >"$repo/crates/old/src/lib.rs"
    snapshot_tree; sync_tree 2>"$log"; rm -rf "$snap_dir"
    check "$(cat "$repo/crates/old/src/lib.rs")/$(wc -c <"$log" | tr -d ' ')" "pub fn old() {}/0" \
      "stale ($st_os): a later sync deletes only the previous list's files (a file no sync sent stays)"
    # Turned off, and refused when there are too many (a wrong checkout).
    rm -rf "$x/seeded"; mkdir -p "$repo/crates/old/src"; echo o >"$repo/crates/old/src/lib.rs"
    snapshot_tree; OCW_FIRST_SWEEP=0 sync_tree 2>"$log"; rm -rf "$snap_dir"
    check "$(cat "$repo/crates/old/src/lib.rs")" o "stale ($st_os): OCW_FIRST_SWEEP=0 sweeps nothing"
    rm -rf "$x/seeded"; mkdir -p "$repo/crates/old/src"; echo o >"$repo/crates/old/src/lib.rs"; echo o >"$repo/crates/old/src/b.rs"
    sweep_max=1
    snapshot_tree; sync_tree 2>"$log"; rm -rf "$snap_dir"
    sweep_max=2000
    check "$(cat "$repo/crates/old/src/lib.rs")/$(grep -c '2 files there are not in this tree – more than 1, so none deleted' "$log")" o/1 \
      "stale ($st_os): more than sweep_max candidates delete nothing"
    [ "$fail" = 0 ]
  ) || fail=1
done

# The Windows sync end to end (v2.94) against a simulated machine: `ssh`
# is a bash function that plays the PowerShell side – the manifest check
# (header naming the checkout, file exists with the manifest's size and
# mtime) and, after GNU tar -xm, the manifest write (only when tar
# succeeded, missing files reported) – in a scratch directory. It checks
# that the encoded scripts it stands in for are remote.sh's. Regression
# (Win11Builder, 2026-11-14): a new agent checkout got "sending 0 changed
# of 397 files" and stayed empty (only .ocw-sync, .ocw-last-run), because
# win_changed's `NR == FNR` read the hashes as the valid list when the
# machine's list was empty. Manual live test: see the end of this block.
(
  set -e
  wf=""
  for f in psq ps_encoded snapshot_tree win_changed win_send stale_paths stale_report sweep_candidates win_list_script sync_tree_windows; do
    wf+=$(awk -v f="$f" '$0 ~ "^" f "\\(\\) \\{" { p = 1; print; if ($0 ~ /\}[ \t]*$/) exit; next } p { print } p && /^}/ { exit }' scripts/remote.sh)$'\n'
  done
  for v in win_manifest_ps win_manifest_write_ps win_remove_ps win_list_ps; do
    wf+=$(awk -v v="$v" '$0 ~ "^read -r -d .. " v " " { p = 1 } p { print } p && /^EOF/ { exit }' scripts/remote.sh)$'\n'
  done
  wf+=$(grep -E '^(sweep_dirs|sweep_skip|sweep_max)=' scripts/remote.sh)$'\n'
  eval "$wf"
  x=$(mktemp -d)
  trap 'rm -rf "$x"' EXIT
  repo='B:\src\OCW-test' root=$x/machine target=win SSH=(fake_ssh) machine=testwin
  decode() { printf '%s' "${1##*-EncodedCommand }" | sed 's/[^A-Za-z0-9+/=].*//' | base64 -d | iconv -f utf-16le -t utf-8; }
  fstat() { stat -c '%s	%Y' "$1"; }
  fake_ssh() {
    shift
    local c=$1 l sha size mt p
    case "$c" in
      New-Item*) mkdir -p "$root" ;;
      Set-Location*) ;;
      tar\ -xmf*)
        [ "$(decode "$c")" = "${win_manifest_write_ps//@REPO@/"$(psq "$repo")"}" ] || { echo "fake: not the write script" >&2; return 9; }
        if [ -e "$x/tar-fail" ]; then cat >/dev/null; rm -f "$root/.ocw-sync/incoming.tsv"; echo '@@ocw-sync tar failed: exit 1'; return 1; fi
        tar -xmf - -C "$root"
        if [ -e "$x/drop" ]; then rm -f "$root/$(cat "$x/drop")"; [ -e "$x/drop-always" ] || rm -f "$x/drop"; fi
        local miss=0 hdr
        hdr=$(printf '# ocw-sync v2\t%s' "$repo")
        { printf '%s\n' "$hdr"
          while IFS=$'\t' read -r sha p; do
            if [ -e "$root/$p" ]; then printf '%s\t%s\t%s\t%s\n' "$sha" "$(fstat "$root/$p" | cut -f1)" "$(fstat "$root/$p" | cut -f2)" "$p"; else miss=$((miss + 1)); fi
          done <"$root/.ocw-sync/incoming.tsv"
          [ $miss = 0 ] || echo "@@missing $miss" >"$x/missing"
        } >"$root/.ocw-sync/manifest.tsv.new"
        mv "$root/.ocw-sync/manifest.tsv.new" "$root/.ocw-sync/manifest.tsv"; rm "$root/.ocw-sync/incoming.tsv"
        if [ -e "$x/missing" ]; then printf '@@ocw-sync missing %s: ...\r\n' "$(cut -d' ' -f2 "$x/missing")"; rm "$x/missing"; fi
        ;;
      powershell*)
        local dc ns paths ps n=0 bad=0 i=0 names="" d
        dc=$(decode "$c")
        if [ "$dc" = "$(win_list_script)" ]; then
          # The first sync's listing: files under the sweep directories,
          # skipped names left out.
          for d in $sweep_dirs; do
            [ -d "$root/$d" ] && [ ! -L "$root/$d" ] || continue
            (cd "$root" && find "$d" \( -name target -o -name node_modules -o -name __pycache__ \) -prune -o -type f -print) | while IFS= read -r p; do printf '@@found\t%s\r\n' "$p"; done
          done
          return 0
        fi
        if [ "$dc" != "${win_manifest_ps//@REPO@/"$(psq "$repo")"}" ]; then
          # The remove script: its paths and stale count, checked against
          # remote.sh's template, then played (files only, inside root).
          ns=$(printf '%s\n' "$dc" | sed -n '1s/.*\$ns = \([0-9]*\);.*/\1/p')
          paths=$(printf '%s\n' "$dc" | awk '/^'"'"'@ -split/ { p = 0 } p { print } /^\$ps = @'"'"'$/ { p = 1 }')
          ps=${win_remove_ps//@REPO@/"$(psq "$repo")"}; ps=${ps//@STALE@/$ns}
          [ -n "$ns" ] && [ "$dc" = "${ps//@PATHS@/$paths}" ] || { echo "fake: not the manifest or remove script" >&2; return 9; }
          echo "$paths" >>"$x/removed-paths"
          while IFS= read -r p; do
            [ -n "$p" ] || continue; i=$((i + 1))
            case "$p" in /*|*..*) bad=$((bad + 1)); continue ;; esac
            [ -f "$root/$p" ] || continue
            rm -f "$root/$p"
            if [ $i -le "$ns" ]; then n=$((n + 1)); names="$names $p"; fi
            d=$(dirname "$p"); while [ "$d" != . ] && rmdir "$root/$d" 2>/dev/null; do d=$(dirname "$d"); done
          done <<<"$paths"
          printf '@@ocw-sync removed %s refused %s:%s\r\n' "$n" "$bad" "$names"
          return 0
        fi
        local m=$root/.ocw-sync/manifest.tsv
        [ -f "$m" ] || return 0
        [ "$(head -n 1 "$m")" = "$(printf '# ocw-sync v2\t%s' "$repo")" ] || return 0
        tail -n +2 "$m" | while IFS=$'\t' read -r sha size mt p; do
          if [ -e "$root/$p" ] && [ "$(fstat "$root/$p")" = "$size	$mt" ]; then printf '%s\t%s\r\n' "$sha" "$p"; fi
        done
        printf '@@prev-list\r\n'
        tail -n +2 "$m" | cut -f4 | while IFS= read -r p; do printf '@@prev\t%s\r\n' "$p"; done
        ;;
      *) echo "fake: unexpected command $c" >&2; return 9 ;;
    esac
  }
  cd "$x"
  git -c user.name=t -c user.email=t@t init -q -b main src && cd src
  mkdir -p crates/a
  echo '[workspace]' >Cargo.toml; echo '[toolchain]' >rust-toolchain.toml; echo code >crates/a/lib.rs; echo z >zz.txt
  git add -A
  snapshot_tree
  sync() { rm -rf "$snap_dir/tree/.ocw-sync"; sync_tree_windows 2>"$x/log"; }
  sent() { grep -o 'sending [0-9]* changed of [0-9]* files' "$x/log"; }
  check "$(win_changed /dev/null <(printf 'a\tx\nb\ty\n') | tr '\n' ' ')" "x y " "windows regression: an empty valid list sends every file"
  sync
  check "$(sent)/$(cd "$root" && ls Cargo.toml rust-toolchain.toml crates/a/lib.rs zz.txt 2>/dev/null | wc -l)" "sending 4 changed of 4 files/4" "windows: a new checkout gets the whole tree"
  check "$(head -n 1 "$root/.ocw-sync/manifest.tsv" | cut -f2)/$(($(wc -l <"$root/.ocw-sync/manifest.tsv") - 1))/$([ -e "$root/.ocw-sync/incoming.tsv" ] && echo left || echo gone)" \
    'B:\src\OCW-test/4/gone' "windows: the manifest names its checkout and lists every file"
  sync
  check "$(sent)" "sending 0 changed of 4 files" "windows: a second sync sends nothing"
  rm "$root/crates/a/lib.rs" "$root/Cargo.toml"
  sync
  check "$(sent)/$(cat "$root/crates/a/lib.rs")/$([ -e "$root/Cargo.toml" ] && echo there)" "sending 2 changed of 4 files/code/there" "windows: files deleted there are re-sent"
  # Stale state: a manifest of another checkout (a copied directory) or of
  # the format before v2.94 is not trusted, even with the files there.
  for stale in other headerless empty; do
    case $stale in
      other) sed -i '1s/.*/# ocw-sync v2\tB:\\src\\OCW-other/' "$root/.ocw-sync/manifest.tsv" ;;
      headerless) sed -i '1d' "$root/.ocw-sync/manifest.tsv" ;;
      empty) rm -rf "$root"; mkdir -p "$root/.ocw-sync"; : >"$root/.ocw-sync/manifest.tsv"; : >"$root/.ocw-last-run" ;;
    esac
    sync
    check "$(sent)/$(cd "$root" && ls Cargo.toml rust-toolchain.toml 2>/dev/null | wc -l)" "sending 4 changed of 4 files/2" "windows: a stale .ocw-sync ($stale manifest) means a full send"
  done
  cp "$root/.ocw-sync/manifest.tsv" "$x/manifest.before"
  echo changed >"$snap_dir/tree/zz.txt"
  : >"$x/tar-fail"
  sync && rc=0 || rc=$?
  rm "$x/tar-fail"
  check "$rc/$(cmp -s "$x/manifest.before" "$root/.ocw-sync/manifest.tsv" && echo kept)/$([ -e "$root/.ocw-sync/incoming.tsv" ] && echo left || echo none)/$(grep -c 'manifest not updated' "$x/log")" \
    "1/kept/none/1" "windows: a failed extraction fails the sync and leaves the manifest as it was"
  echo Cargo.toml >"$x/drop"
  rm "$root/rust-toolchain.toml"
  sync && rc=0 || rc=$?
  check "$rc/$(grep -c 'sending the whole tree' "$x/log")/$(cd "$root" && ls Cargo.toml rust-toolchain.toml 2>/dev/null | wc -l)/$(cat "$root/zz.txt")" "0/1/2/changed" \
    "windows safety net: Cargo.toml missing after the sync sends the whole tree once"
  echo Cargo.toml >"$x/drop"; : >"$x/drop-always"
  sync && rc=0 || rc=$?
  check "$rc/$(grep -c 'still missing 1' "$x/log")" "1/1" "windows safety net: still missing after the full send fails the sync"
  rm -f "$x/drop" "$x/drop-always"
  # Stale files on Windows: the previous manifest's files that are gone
  # here are deleted there (emptied directories too); the machine's own
  # files stay; tampered manifest paths are refused before anything is sent.
  rm -rf "$snap_dir"; snapshot_tree; sync
  mkdir -p "$root/target/debug" "$root/config"; echo bin >"$root/target/debug/ocw.exe"; echo mine >"$root/remote-only.txt"; echo s >"$root/config/machines.toml"
  git mv crates/a/lib.rs crates/b.rs
  rm -rf "$snap_dir"; snapshot_tree; : >"$x/removed-paths"; sync
  check "$([ -e "$root/crates/a" ] && echo left || echo gone)/$(cat "$root/crates/b.rs")/$(grep -c 'deleted 1 stale file(s) there (removed or moved away here): crates/a/lib.rs' "$x/log")" \
    "gone/code/1" "windows stale: a moved file is deleted there with its emptied directory"
  check "$(cat "$root/target/debug/ocw.exe" "$root/remote-only.txt" "$root/config/machines.toml" | tr '\n' ' ')" "bin mine s " \
    "windows stale: build outputs, never-sent files and config/ stay"
  printf 'x\t1\t1\t%s\n' ../outside.txt 'C:/Windows/x.txt' 'crates\..\..\y' config/machines.toml target/debug/ocw.exe >>"$root/.ocw-sync/manifest.tsv"
  : >"$x/removed-paths"; sync
  check "$(grep -c 'refused 3 stale path' "$x/log")/$(grep -cE 'outside|Windows|config|target|y$' "$x/removed-paths")/$(cat "$root/config/machines.toml" "$root/target/debug/ocw.exe" | tr '\n' ' ')" \
    "1/0/s bin " "windows stale: .., drive-letter, backslash, config/ and target/ paths are never sent to the machine"
  check "$(grep -c 'first sync of this checkout' "$x/log")" 0 "windows stale: a checkout with a manifest is no first sync"
  rm -rf "$root"; sync
  check "$(grep -c 'first sync of this checkout' "$x/log")/$(grep -c 'deleted' "$x/log")" 1/0 "windows stale: a new checkout deletes nothing and says so"
  # A checkout seeded from an older tree (v7.00): its first sync deletes the
  # stale source files, target/, data/, caches and the top level stay.
  rm -rf "$root"; mkdir -p "$root/apps/desktop/src/workshop" "$root/target/debug" "$root/data/pilot" "$root/crates/a" "$root/tools/x/__pycache__"
  echo old >"$root/apps/desktop/src/workshop/mod.rs"; echo old >"$root/crates/a/old.rs"; echo bin >"$root/target/debug/ocw.exe"; echo pkg >"$root/data/pilot/p.ocw"
  echo pyc >"$root/tools/x/__pycache__/a.pyc"; echo top >"$root/release.txt"
  sync
  check "$(cd "$root" && ls apps/desktop/src/workshop/mod.rs crates/a/old.rs 2>/dev/null | wc -l)/$([ -d "$root/apps" ] && echo left || echo gone)/$(cat "$root/crates/b.rs" "$root/target/debug/ocw.exe" "$root/data/pilot/p.ocw" "$root/tools/x/__pycache__/a.pyc" "$root/release.txt" | tr '\n' ' ')" \
    "0/gone/code bin pkg pyc top " "windows stale: the first sync deletes an older tree's stale source files, target/, data/, caches and the top level stay"
  check "$(grep -c 'deleted 2 file(s) there that are not in this tree (first sync: left from an older tree): apps/desktop/src/workshop/mod.rs crates/a/old.rs$' "$x/log")" 1 \
    "windows stale: the sweep is reported with its count and paths"
  mkdir -p "$root/crates/a"; echo old >"$root/crates/a/old.rs"; sync
  check "$(cat "$root/crates/a/old.rs")/$(grep -c 'first sync' "$x/log")" old/0 "windows stale: a later sync sweeps nothing"
  rm -rf "$snap_dir"
  [ "$fail" = 0 ]
) || fail=1
# Manual live test (Win11Builder): from a branch with a fresh checkout name,
#   OCW_REMOTE_DIR='B:\src\OCW-synctest' scripts/remote.sh Win11Builder run 'Get-ChildItem -Recurse -File | Measure-Object | % Count'
# (first run: "sending N changed of N files", the count matches), again
# ("sending 0 changed"), then delete Cargo.toml and a source file there with
# `scripts/remote.sh Win11Builder ssh` and run once more (both re-sent);
# finally `cargo check -p ocw-core` there and remove the directory.

# The Windows run wrapper as remote.sh assembles it (no Windows needed):
# placeholders filled, braces balanced, the sync step chosen.
(
  eval "$(awk '/^psq\(\) \{/' scripts/remote.sh)"
  for f in short_cmd run_windows prio_ps; do
    eval "$(awk -v f="$f" '$0 ~ "^" f "\\(\\) \\{" { p = 1 } p { print } p && /^}/ { exit }' scripts/remote.sh)"
  done
  eval "$(awk '/^read -r -d .. marker_ps/ { p = 1 } p { print } p && /^EOF/ { exit }' scripts/remote.sh)"
  SSH=(printf '%s\n') target="" repo='B:\src\OCW-x' checkout_dir=OCW-x branch=b slots=1 jobs_env="" build_id=id os=windows priority=normal audio_ps="" run_class=merge
  for mode in default handshake; do
    if [ $mode = handshake ]; then win_sync_ps="[Console]::Out.WriteLine('@@ocw-sync ' + \$PID); \$ocwGo = [Console]::In.ReadLine();"; else win_sync_ps="\$ocwGo = 'go';"; fi
    ps=$(run_windows cargo test)
    opens=$(printf '%s' "$ps" | tr -cd '{' | wc -c); closes=$(printf '%s' "$ps" | tr -cd '}' | wc -c)
    check "$(printf '%s' "$ps" | grep -c '@[A-Z][A-Z]*@')/$opens" "0/$closes" "windows wrapper ($mode): placeholders filled, braces balanced"
  done
  check "$(printf '%s' "$ps" | grep -c "ReadLine")" 1 "windows wrapper: the handshake only when asked for"
  check "$(printf '%s' "$ps" | grep -c "kind = 'merge'")" 1 "windows wrapper: the marker names the run class"
  # The fixed checkouts build without incremental data on Windows too: the
  # lines of remote.sh that decide it, then the wrapper they end up in.
  incr() { # CHECKOUT_NAME BRANCH -> how often the wrapper turns incremental off
    ( checkout_name=$1 branch=$2
      eval "$(awk '/^incr_sh=""/ { p = 1 } p { print } p && /^\[ "\$incremental_off" = 1 \]/ { exit }' scripts/remote.sh)"
      run_windows cargo test | grep -c "env:CARGO_INCREMENTAL='0'" )
  }
  check "$(incr "" HEAD)/$(incr HEAD b)/$(incr merge b)" 1/1/1 "regression: windows wrapper: OCW-HEAD and the merge checkout build without incremental data"
  check "$(incr "" b)/$(incr x b)" 0/0 "windows wrapper: agents' checkouts keep incremental builds"
  [ "$fail" = 0 ]
) || fail=1

# No new jobs on a full disk (spec 11.2): pick-machine.sh and remote.sh's
# warning against a made-up /api/status served from a file (curl and Python
# both read file://).
(
  d=$(mktemp -d)
  trap 'rm -rf "$d"' EXIT
  mkdir "$d/api"
  for n in marge leela ocw-ibg-build; do
    printf '[[machine]]\nname = "%s"\nos = "linux"\nhost = "%s.invalid"\n' "$n" "$n"
  done >"$d/machines.toml"
  status() { # FREE_GB JOBS, for marge, leela and ocw-ibg-build (- = unknown)
    python3 - "$@" >"$d/api/status" <<'EOF'
import json, sys
ms = []
for n, free, jobs in zip(("marge", "leela", "ocw-ibg-build"), sys.argv[1::2], sys.argv[2::2]):
    m = {"name": n, "online": True, "enabled": True, "queue": {"used": int(jobs), "waiting": 0, "total": 2}}
    if free != "-":
        m["disk_free"] = int(free) * 1024 ** 3
    ms.append(m)
print(json.dumps({"machines": ms}))
EOF
  }
  export OCW_DASHBOARD_URL="file://$d" OCW_REMOTE_CONFIG="$d" OCW_BUILD_LOG=0
  unset OCW_MIN_FREE_GB OCW_DISK_FULL
  P() { scripts/pick-machine.sh "$@" 2>"$d/err"; }
  status 100 2 90 0 80 1
  check "$(P)" leela "pick disk: all have room: the fewest jobs"
  status 100 2 10 0 80 1
  check "$(P -v)" ocw-ibg-build "pick disk: a low machine is not picked"
  check "$(grep -c '^leela: .*10 GB free – skipped: disk low (under 25 GB)' "$d/err")" 1 "pick disk: -v says why"
  check "$(grep -c '^marge: .*100 GB free$' "$d/err")" 1 "pick disk: -v prints the free space"
  check "$(OCW_MIN_FREE_GB=5 P)" leela "pick disk: OCW_MIN_FREE_GB"
  status 8 0 20 3 12 1
  check "$(P)" leela "pick disk: all low: the most free space"
  check "$(grep -c "every candidate's disk is low.*taking leela" "$d/err")" 1 "pick disk: all low: warns without -v"
  status - 2 10 0 - 3
  check "$(P)" marge "pick disk: unknown free space counts as room"
  check "$(OCW_DASHBOARD_URL=file://$d/none P)" marge "pick disk: no dashboard: the first candidate"
  # A small machine without a GPU (paris): any normal job, never pictures,
  # perf runs or world builds. (The status names it like the third one here.)
  printf '[[machine]]\nname = "marge"\nos = "linux"\nhost = "marge.invalid"\nram_gb = 32\n[[machine]]\nname = "ocw-ibg-build"\nos = "linux"\nhost = "x.invalid"\nram_gb = 16\nno_gpu = true\n' >"$d/machines.toml"
  status 100 3 100 9 100 0
  small() { P -v "$@" marge ocw-ibg-build; }
  check "$(small)" ocw-ibg-build "pick small: a normal job goes there"
  check "$(small --no-slow-link)/$(grep -c '^ocw-ibg-build: left out (no GPU)' "$d/err")" marge/1 "pick small: no pictures without a GPU"
  check "$(small --long)" marge "pick small: no perf runs without a GPU"
  check "$(small --heavy)/$(grep -c '^ocw-ibg-build: left out (16 GB of memory)' "$d/err")" marge/1 "pick small: no world builds with 16 GB"
  # Two heavy machines (ct5000 takes over from ocw-ibg-build): on equal
  # jobs the default order puts ct5000 first.
  for n in ct5000 ocw-ibg-build; do
    printf '[[machine]]\nname = "%s"\nos = "linux"\nhost = "x.invalid"\nheavy = true\n' "$n"
  done >"$d/machines.toml"
  python3 -c '
import json
q = {"used": 0, "waiting": 0, "total": 2}
ns = ("marge", "leela", "ct5000", "ocw-ibg-build", "paris")
print(json.dumps({"machines": [{"name": n, "online": True, "enabled": True, "queue": q} for n in ns]}))
' >"$d/api/status"
  check "$(P --heavy)/$(P --long)" ct5000/ct5000 "pick heavy: ct5000 before ocw-ibg-build on equal jobs"
  status 100 0 10 0 80 0
  warn() { python3 scripts/disk_room.py warn "$1" 2>&1; }
  check "$(warn leela | grep -c "^remote.sh: warning: leela's disk is low (10 GB free")" 1 "disk warning: a low machine"
  check "$(warn marge)" "" "disk warning: silent with room"
  check "$(grep -c 'disk_room.py" warn "$machine" || true' scripts/remote.sh)" 1 "disk warning: remote.sh run calls it and goes on"
  [ "$fail" = 0 ]
) || fail=1

# The memory guard (spec 11.2 *Memory guard*; leela, 2026-12-24): the start
# condition against made-up /proc files – the same answers as mem_room.py,
# which pick-machine.sh asks –, the hold (no slot meanwhile, light runs
# pass, giving up), the settings, and pick-machine.sh's choice.
(
  d=$(mktemp -d)
  bg=""
  trap 'for p in $bg; do kill $p 2>/dev/null || true; done; rm -rf "$d"' EXIT
  sh_of() { awk -v n="$1" '$0 ~ "^read -r -d .. " n " " { f = 1; next } f && /^EOF/ { exit } f' scripts/remote.sh; }
  tasks_sh=$(grep -v '^#' scripts/remote-tasks.sh)
  eval "$tasks_sh"; eval "$(sh_of mem_sh)"
  ln -s "$d/ocw-tasks" "$d/tasks"  # the tests' short name of the folder
  ocw_tmp=$d ocw_f=$d/tasks/own.json ocw_proc=$d/proc ocw_light=0 ocw_mmin=-1 ocw_msp=10 ocw_mpm=10
  mkdir -p "$d/ocw-tasks" "$d/proc/pressure"
  meminfo() { # TOTAL_GB AVAILABLE_GB SWAP_GB SWAPFREE_GB PSI
    awk -v t="$1" -v a="$2" -v s="$3" -v f="$4" 'BEGIN { k = 1048576; printf "MemTotal: %d kB\nMemAvailable: %d kB\nSwapTotal: %d kB\nSwapFree: %d kB\n", t * k, a * k, s * k, f * k }' >"$d/proc/meminfo"
    printf 'some avg10=90.00 avg60=0.00 avg300=0.00 total=1\nfull avg10=%s avg60=0.00 avg300=0.00 total=1\n' "$5" >"$d/proc/pressure/memory"
  }
  mem() { if ocw_mem; then echo room; else echo short; fi; }
  py() { python3 - "$@" <<'EOF'
import sys
sys.dont_write_bytecode = True
sys.path.insert(0, "scripts")
import mem_room
t, a, s, f, p, m = (float(x) for x in sys.argv[1:7])
g = mem_room.GB
print("short" if mem_room.short({"mem_total": t * g, "mem_used": (t - a) * g, "swap_total": s * g, "swap_used": (s - f) * g,
                                 "mem_pressure": p}, None if m < 0 else m) else "room")
EOF
  }
  while read -r t a s f p m want what; do
    meminfo "$t" "$a" "$s" "$f" "$p"
    ocw_mmin=-1; [ "$m" = -1 ] || ocw_mmin=$((m * 1024))
    check "$(mem)/$(py "$t" "$a" "$s" "$f" "$p" "$m")" "$want/$want" "memory: $what (remote.sh / mem_room.py)"
  done <<'EOF'
30.6 2.4 12 0 0 -1 short leela at 18:24 on 2026-12-24, before the third run
30.6 13 12 8.6 0 -1 room leela the evening after
30.6 7 12 6 0 -1 room a fifth of the memory is free
30.6 7 12 0.5 0 -1 short the same with the swap nearly full
30.6 9.5 12 0.5 0 -1 room a full swap alone holds nothing back
31 6 0 0 0 -1 short no swap: a fifth all the same
31 7 0.95 0 0 -1 room a tiny swap does not count
62 9 7 7 0 -1 room at most 8 GB for a big machine
8 1.8 0 0 0 -1 short at least 2 GB for a small one
30.6 20 12 12 35 -1 short memory pressure
30.6 5 12 12 0 4 room mem_start_min_gb
EOF
  meminfo 30 7 0 0 0; ocw_mmin=-1
  sleep 60 & live=$!; bg="$bg $live"
  printf '{"v":1,"pid":%s,"state":"running","slot":1,"start":1,"since":%s,"light":0}\n' "$live" "$(date +%s)" >"$d/tasks/$live-1.json"
  check "$(mem)" short "memory: a run that just started counts once more"
  ocw_mem || true; check "$ocw_why" "7.0 GB of memory free, 12.0 GB needed, 1 other just started" "memory: the reason"
  printf '{"v":1,"pid":%s,"state":"running","slot":1,"start":1,"since":%s,"light":0}\n' "$live" "$(($(date +%s) - 90))" >"$d/tasks/$live-1.json"
  check "$(mem)" room "memory: ... for a minute"
  rm -f "$d"/tasks/*.json

  # The wait itself: slot_wait with the flock slots and the marker, moved
  # into the scratch directory.
  prelude="ocw_tmp=$d; $tasks_sh $(sh_of marker_sh; sh_of slot_take_flock; sh_of slot_fifo; sh_of mem_sh; sh_of slot_wait)"
  prelude=${prelude//@SLOTS@/1}
  waiter() { # NAME LIGHT WAIT_MIN: writes $d/NAME.got once it has the slot
    bash -c "ocw_meta='\"light\":$2'; ocw_proc=$d/proc ocw_mpoll=0.2; $prelude
      ocw_q=; ocw_light=$2; ocw_mmin=-1; ocw_msp=10; ocw_mpm=10; ocw_mwait=$3; ocw_slot; ocw_mark running \$ocw_n; echo \$ocw_n >$d/$1.got; sleep 1" 2>"$d/$1.err" &
  }
  until_file() { for _ in $(seq 80); do [ -s "$1" ] && return 0; sleep 0.1; done; return 1; }
  if command -v flock >/dev/null; then
    meminfo 30 1 0 0 0
    waiter heavy 0 5; w=$!; bg="$bg $w"
    until_file "$d/heavy.err" || true
    check "$(grep -c '^remote.sh: this machine is short of memory (1.0 GB of memory free, 6.0 GB needed): waiting until there is room, at most 5 min$' "$d/heavy.err")" 1 "hold: says why it waits"
    check "$(cat "$d"/tasks/*.json | grep -c '"state":"waiting".*"hold":"memory","why":"1.0 GB of memory free, 6.0 GB needed"')" 1 "hold: the marker says so"
    check "$(flock -n "$d/ocw-build-slot-1.lock" true && echo free)" free "hold: no slot is held meanwhile"
    sleep 1.1
    waiter light 1 5; l=$!; bg="$bg $l"
    check "$(until_file "$d/light.got" && cat "$d/light.got")/$([ -e "$d/heavy.got" ] || echo waits)" 1/waits "hold: a light run passes it"
    wait "$l" || true
    meminfo 30 20 0 0 0
    check "$(until_file "$d/heavy.got" && cat "$d/heavy.got")" 1 "hold: starts when there is room"
    check "$(grep -c '^remote.sh: got build slot 1 after' "$d/heavy.err")" 1 "hold: and says so"
    wait "$w" || true
    meminfo 30 1 0 0 0
    rc=0; waiter gone 0 0; wait $! || rc=$?
    check "$rc/$(grep -c '^remote.sh: gave up: still short of memory after 0 min' "$d/gone.err")/$([ -e "$d/gone.got" ] || echo not-run)" 75/1/not-run "hold: ends with exit 75 and a message after the longest wait"
    check "$(find "$d/ocw-tasks" -name '*.json' | wc -l | tr -d ' ')" 0 "hold: no marker left"
  fi

  # Settings, light commands, world builds.
  printf '[[machine]]\nname = "a"\nos = "linux"\nhost = "a.invalid"\n[[machine]]\nname = "b"\nos = "linux"\nhost = "b.invalid"\nmem_start_min_gb = 5\nmem_wait_max_min = 7\nmem_pressure_max = 20\njob_mem_max_gb = 12.5\njob_swap_max_gb = 1\n' >"$d/machines.toml"
  export OCW_REMOTE_CONFIG="$d" OCW_BUILD_LOG=0
  M() { scripts/remote.sh "$@" 2>&1; }
  check "$(M a memory cargo test)" "starts with a fifth of the memory (2 to 8 GB) free, pressure up to 10 %, waits up to 60 min; ceiling 80 % of the memory, 2048 MB of swap" "settings: the defaults"
  check "$(M b memory cargo test)" "starts with 5120 MB free, pressure up to 20 %, waits up to 7 min; ceiling 12800 MB, 1024 MB of swap" "settings: machines.toml"
  check "$(OCW_REMOTE_MEM_MIN=500M OCW_REMOTE_MEM_WAIT=1 OCW_REMOTE_MEM_MAX=off M b memory cargo test)" "starts with 500 MB free, pressure up to 20 %, waits up to 1 min; ceiling off" "settings: per call"
  check "$(OCW_REMOTE_MEM_MIN=lots M a memory cargo test | grep -c 'is not a size in GB')" 1 "settings: a wrong size is refused"
  start() { M a memory "$1" | sed 's/ .*//; s/$//' | tr -d '\n'; M a memory "$1" | grep -q '^starts at once' && echo ' at once' || echo ' waits'; }
  for c in 'ls -la target; df -h | tail -2' 'cargo fmt --all -- --check 2>&1 | tail -3' 'cd x && git log -1' 'test -f a || echo no'; do check "$(start "$c")" "starts at once" "light: $c"; done
  for c in 'cargo test -p ocw-sim' 'echo $(cargo build)' 'cd x && ./run.sh' 'ls; make web' 'find . -exec cargo build \;' 'python3 a.py'; do check "$(start "$c")" "starts waits" "not light: $c"; done
  check "$(OCW_REMOTE_DEPLOY=1 M a memory cargo build --release)" "starts at once; ceiling 80 % of the memory, 2048 MB of swap" "light: a deploy never waits for memory"
  for c in 'target/release/world-builder package x' 'scripts/two-pass/step.sh x piece r0c0' 'scripts/build-tenerife.sh'; do check "$(M a memory "$c" | sed 's/.*; //')" "ceiling off" "no ceiling: $c"; done

  # pick-machine.sh leaves a machine short of memory out.
  mkdir "$d/api"; printf '[[machine]]\nname = "marge"\nos = "linux"\nhost = "m.invalid"\n[[machine]]\nname = "leela"\nos = "linux"\nhost = "l.invalid"\n' >"$d/machines.toml"
  pick() { # MARGE_AVAILABLE_GB LEELA_AVAILABLE_GB (marge has two jobs, leela none)
    python3 -c '
import json, sys
g = 1024 ** 3
print(json.dumps({"machines": [{"name": n, "os": "linux", "online": True, "enabled": True, "disk_free": 99 * g, "mem_total": 30 * g,
    "mem_used": (30 - float(a)) * g, "queue": {"used": j, "waiting": 0, "total": 2}} for n, a, j in (("marge", sys.argv[1], 2), ("leela", sys.argv[2], 0))]}))
' "$1" "$2" >"$d/api/status"
    OCW_DASHBOARD_URL="file://$d" scripts/pick-machine.sh -v marge leela 2>"$d/err"
  }
  check "$(pick 20 20)" leela "pick memory: both have room: the fewest jobs"
  check "$(pick 20 2.3)/$(grep -c '^leela: .*skipped: 2.3 GB of memory free, 6.0 GB needed$' "$d/err")" marge/1 "pick memory: a short machine is not picked, -v says why"
  check "$(pick 3 2.3)/$(grep -c 'every candidate is short of memory' "$d/err")" leela/1 "pick memory: all short: as usual, with a warning"
  printf '[[machine]]\nname = "marge"\nos = "linux"\nhost = "m.invalid"\n[[machine]]\nname = "leela"\nos = "linux"\nhost = "l.invalid"\nmem_start_min_gb = 2\n' >"$d/machines.toml"
  check "$(pick 20 2.3)" leela "pick memory: the machine's own mem_start_min_gb counts"
  [ "$fail" = 0 ]
) || fail=1

# A whole run against a local stand-in for a machine: `ssh` runs the command
# in a session of its own and, like sshd, never tells it that the connection
# is gone. Regression (2026-12-24): a perf test went on for ten minutes on
# leela after its remote.sh on deb had been ended – ssh lived on here, and
# the run there. Now both end, with the whole process tree, also when
# remote.sh gets a KILL; with and without user systemd there.
if [ "$(uname)" = Linux ] && command -v setsid >/dev/null && command -v setpriv >/dev/null; then
(
  d=$(mktemp -d)
  trap 'for f in "$d"/pid.*; do [ -e "$f" ] && kill -KILL "$(cat "$f")" 2>/dev/null || true; done; rm -rf "$d"' EXIT
  mkdir -p "$d/bin" "$d/home/.cargo" "$d/config" "$d/tree" "$d/plain"
  : >"$d/home/.cargo/env"
  cat >"$d/bin/ssh" <<EOF
#!/bin/bash
while [ \$# -gt 0 ]; do case "\$1" in -i | -p | -o | -l) shift 2 ;; -*) shift ;; *) break ;; esac; done
shift
cmd="\$*"; cmd=\${cmd//ocw_tmp=\/tmp;/ocw_tmp=$d;}
export HOME=$d/home OCW_WATCH_S=0.3
[ -e $d/no-systemd ] && export PATH=$d/plain:\$PATH
setsid -w bash -c "\$cmd"
EOF
  printf '#!/bin/sh\nexit 1\n' >"$d/plain/systemd-run"
  chmod +x "$d/bin/ssh" "$d/plain/systemd-run"
  printf '[[machine]]\nname = "box"\nos = "linux"\nhost = "box.invalid"\nuser = "u"\nidentity_file = "k"\nrepo_path = "%s/there/OCW"\nmem_start_min_gb = 0\n' "$d" >"$d/config/machines.toml"
  (cd "$d/tree" && git init -q -b main && echo x >a.txt && git add -A && git -c user.name=t -c user.email=t@t commit -q -m one)
  export OCW_REMOTE_CONFIG="$d/config" OCW_REMOTE_TREE="$d/tree" OCW_BUILD_LOG=0 PATH="$d/bin:$PATH"
  R() { scripts/remote.sh box run "$@"; }
  alive() { local n=0 f; for f in "$d"/pid.*; do if [ -e "$f" ] && kill -0 "$(cat "$f")" 2>/dev/null; then n=$((n + 1)); fi; done; echo $n; }
  job="trap '' TERM; sleep 100 & echo \$! >$d/pid.a; setsid sleep 100 & echo \$! >$d/pid.b; python3 -c 'import signal, time; signal.signal(15, signal.SIG_IGN); time.sleep(100)' & echo \$! >$d/pid.c; wait; wait; sleep 100"
  modes=plain
  if systemd-run --user --scope --quiet true >/dev/null 2>&1; then modes="scope plain"
  else echo "skip run: no user systemd here, only the plain path is tested"; fi
  for mode in $modes; do
    if [ $mode = plain ]; then : >"$d/no-systemd"; else rm -f "$d/no-systemd"; fi
    rc=0; out=$(R 'echo "it'"'"'s $((1 + 1))"; cat; exit 7' 2>"$d/err") || rc=$?
    check "$out/$rc" "it's 2/7" "run ($mode): output, quoting and exit code"
    check "$(R 'v=1; false | true; echo "${PIPESTATUS[0]}${v}${none:-3}$v"' 2>/dev/null)" 1131 "run ($mode): the command's own variables reach its shell"
    check "$(grep -c 'no user systemd on this machine: the job runs without a memory ceiling' "$d/err")" "$([ $mode = plain ] && echo 1 || echo 0)" "run ($mode): a missing ceiling is said once"
    check "$(R 'grep SigIgn /proc/self/status' 2>/dev/null | tr -d '\t ')" "SigIgn:$(sed -n 's/^SigIgn:[ \t]*//p' /proc/self/status)" "run ($mode): the job ignores no signal it did not before"
    R 'nohup sleep 100 >/dev/null 2>&1 & echo $! >'"$d/pid.d" >/dev/null 2>&1
    sleep 1
    check "$(alive)" 1 "run ($mode): what a finished run leaves in the background stays"
    kill "$(cat "$d/pid.d")"; rm -f "$d/pid.d"
    for sig in TERM KILL; do
      rm -f "$d"/pid.*
      scripts/remote.sh box run "$job" >/dev/null 2>&1 & client=$!
      for _ in $(seq 100); do [ -s "$d/pid.c" ] && break; sleep 0.1; done
      sleep 0.3
      before=$(alive)
      kill -$sig $client; wait $client 2>/dev/null || true
      for _ in $(seq 160); do [ "$(alive)" = 0 ] && [ -z "$(find "$d/ocw-tasks" -name '*.json')" ] && break; sleep 0.1; done
      check "$before/$(alive)" 3/0 "client gone ($mode, $sig): the run's whole process tree ends"
      check "$(find "$d/ocw-tasks" -name '*.json' | wc -l | tr -d ' ')/$(flock -n "$d/ocw-build-slot-1.lock" true && echo free)" 0/free "client gone ($mode, $sig): marker and slot are free"
    done
    if [ $mode = scope ]; then
      rc=0; OCW_REMOTE_MEM_MAX=60M R 'python3 -c "
b = [bytearray(b\"x\" * (10 << 20)) for i in range(30)]
print(\"not reached\")"; echo after' >"$d/out" 2>"$d/err" || rc=$?
      check "$rc/$(cat "$d/out")/$(grep -c '^remote.sh: this job was ended for its memory: it passed its ceiling of 60 MB (and 60 MB of swap)' "$d/err")" 137//1 "ceiling: ends the whole job, with a clear message"
      check "$(R 'cat "/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)/memory.max"' 2>/dev/null)" "$(awk '$1 == "MemTotal:" { printf "%d", int($2 * 0.8 / 1024) * 1048576 }' /proc/meminfo)" "ceiling: 80 % of the memory by default"
      check "$(OCW_REMOTE_LABEL="world build x" R 'cat "/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)/memory.max"' 2>/dev/null)" max "ceiling: none for a world build"
    fi
  done
  [ "$fail" = 0 ]
) || fail=1
fi

# Machines enabled/disabled and build slots from the dashboard (v2.66):
# config/build-machines.toml against a scratch config (OCW_REMOTE_CONFIG;
# the hosts are .invalid, so nothing reaches a machine).
(
  c=$(mktemp -d)
  trap 'rm -rf "$c"' EXIT
  cat >"$c/machines.toml" <<'EOF'
[defaults]
connect_timeout_s = 2

[[machine]]
name = "testbox"
os = "linux"
host = "testbox.invalid"
slots = 3

[[machine]]
name = "offbox"
os = "linux"
host = "offbox.invalid"

[[machine]]
name = "macbox"
os = "macos"
host = "macbox.invalid"

[[machine]]
name = "plainbox"
os = "linux"
host = "plainbox.invalid"
slots = 3
EOF
  R() { OCW_BUILD_LOG=0 OCW_REMOTE_CONFIG=$c scripts/remote.sh "$@"; }
  check "$(R testbox slots)" 3 "slots: machines.toml without an override file"
  cat >"$c/build-machines.toml" <<'EOF'
# written by the dashboard
[[machine]]
name = "testbox"
enabled = true
slots = 5

[[machine]]
name = "offbox"
enabled = false
slots = 2
reason = "kiosk only \u0023 \"user\""

[[machine]]
name = "macbox"
enabled = true
EOF
  check "$(R testbox slots)" 5 "slots: the dashboard's count wins over machines.toml"
  check "$(OCW_REMOTE_SLOTS=1 R testbox slots)" 1 "slots: OCW_REMOTE_SLOTS wins over the dashboard"
  check "$(OCW_REMOTE_SLOTS=0 R testbox slots)" 0 "slots: OCW_REMOTE_SLOTS=0 (no limit) still works"
  check "$(R macbox slots)" 1 "slots: an entry without slots keeps the OS default (macos 1)"
  check "$(R plainbox slots)" 3 "slots: a machine without an entry keeps machines.toml"
  check "$(R testbox enabled >/dev/null 2>&1; echo $?)" 0 "enabled: exit 0"
  out=$(R offbox enabled 2>&1) && rc=0 || rc=$?
  check "$rc/$out" '3/offbox is disabled for building (kiosk only # "user")' "enabled: a disabled machine exits 3 with its reason"
  t0=$(date +%s)
  out=$(R offbox run 'echo should-not-run' 2>&1) && rc=0 || rc=$?
  check "$rc" 3 "run: refused on a disabled machine (exit 3)"
  check "$(printf '%s' "$out" | grep -c 'offbox is disabled for building (kiosk only # "user") – enable it in the build dashboard')" 1 \
    "run: the message names the machine, the reason and the dashboard"
  check "$(printf '%s' "$out" | grep -c should-not-run)/$(( $(date +%s) - t0 < 5 ))" 0/1 "run: refused at once, nothing run"
  out=$(R offbox sync 2>&1) && rc=0 || rc=$?
  check "$rc" 3 "sync: refused on a disabled machine (exit 3)"
  out=$(OCW_REMOTE_DEPLOY=1 R offbox sync 2>&1) && rc=0 || rc=$?
  check "$([ "$rc" != 3 ] && echo passed)/$(printf '%s' "$out" | grep -c 'allowed for a deploy')" passed/1 \
    "deploy (OCW_REMOTE_DEPLOY=1): a disabled machine is let through (then ssh fails on the .invalid host)"
  check "$(R offbox field os)" linux "field: allowed on a disabled machine"
  check "$(grep -c 'OCW_REMOTE_DEPLOY=1 scripts/remote.sh' scripts/deploy-test.sh)" 1 "deploy-test.sh sets OCW_REMOTE_DEPLOY=1"
  [ "$fail" = 0 ]
) || fail=1

# Another checkout (OCW_REMOTE_TREE, the private hosting repository): the
# machine's checkout is the sibling of repo_path named like the tree, on
# Linux and Windows; a missing tree is refused before anything runs.
(
  c=$(mktemp -d); t=$(mktemp -d)
  trap 'rm -rf "$c" "$t"' EXIT
  mkdir -p "$t/ocw-server"
  cat >"$c/machines.toml" <<'EOF'
[[machine]]
name = "lin"
os = "linux"
host = "lin.invalid"
repo_path = "/home/b/src/OCW"

[[machine]]
name = "win"
os = "windows"
host = "win.invalid"
repo_path = "D:\\src\\OCW"
EOF
  R() { OCW_BUILD_LOG=0 OCW_REMOTE_CONFIG=$c OCW_REMOTE_DIR= OCW_REMOTE_TREE=$t/$1 scripts/remote.sh "$2" checkout; }
  check "$(R ocw-server lin)" /home/b/src/ocw-server "tree: the Linux checkout is repo_path's sibling named like the tree"
  check "$(R ocw-server win)" 'D:\src\ocw-server' "tree: the Windows checkout too"
  # The fixed warm checkouts (OCW_REMOTE_CHECKOUT, OCW_REMOTE_MERGE) and
  # the run classes.
  C() { env OCW_BUILD_LOG=0 OCW_REMOTE_CONFIG=$c OCW_REMOTE_DIR= OCW_REMOTE_TREE= OCW_REMOTE_CHECKOUT= OCW_REMOTE_MERGE= OCW_REMOTE_CLASS= "$@"; }
  check "$(C OCW_REMOTE_CHECKOUT=merge scripts/remote.sh lin checkout)" /home/b/src/OCW-merge "checkout: OCW_REMOTE_CHECKOUT names a fixed checkout"
  check "$(C OCW_REMOTE_MERGE=1 scripts/remote.sh lin checkout)" /home/b/src/OCW-merge "checkout: a merge run uses REPO-merge"
  check "$(C OCW_REMOTE_MERGE=1 scripts/remote.sh win checkout)" 'D:\src\OCW-merge' "checkout: on Windows too"
  check "$(C OCW_REMOTE_MERGE=1 OCW_REMOTE_CHECKOUT=x scripts/remote.sh lin checkout)" /home/b/src/OCW-x "checkout: OCW_REMOTE_CHECKOUT wins over the merge default"
  check "$(C OCW_REMOTE_MERGE=1 OCW_REMOTE_DIR=/d/e scripts/remote.sh lin checkout)" /d/e "checkout: OCW_REMOTE_DIR wins"
  # No incremental compilation in the fixed checkouts (spec 11.2 *Warm checkouts stay small*).
  check "$(C OCW_REMOTE_MERGE=1 scripts/remote.sh lin incremental)" "off (CARGO_INCREMENTAL=0)" "incremental: a merge run builds without it"
  check "$(C OCW_REMOTE_CHECKOUT=nightly scripts/remote.sh lin incremental)" "off (CARGO_INCREMENTAL=0)" "incremental: the nightly checkout too"
  check "$(C OCW_REMOTE_CHECKOUT=trace scripts/remote.sh lin incremental)" "off (CARGO_INCREMENTAL=0)" "incremental: the trace checkout too"
  check "$(C OCW_REMOTE_CHECKOUT=x scripts/remote.sh lin incremental)" default "incremental: another checkout keeps it"
  check "$(C scripts/remote.sh lin incremental)" default "incremental: the default run keeps it"
  for bad in HEAD a/b '..' 'x y'; do
    out=$(C OCW_REMOTE_CHECKOUT="$bad" scripts/remote.sh lin checkout 2>&1) && rc=0 || rc=$?
    check "$rc" 2 "checkout: '$bad' is refused"
  done
  check "$(C scripts/remote.sh lin class make test-perf)" long "class: a perf run is long"
  check "$(C scripts/remote.sh lin class 'scripts/render-scenes.sh --only x')" long "class: a scene render is long"
  check "$(C scripts/remote.sh lin class cargo test --workspace)" normal "class: a test run is normal"
  check "$(C OCW_REMOTE_CLASS=long scripts/remote.sh lin class cargo test)" long "class: OCW_REMOTE_CLASS sets it"
  check "$(C OCW_REMOTE_MERGE=1 scripts/remote.sh lin class make test-video)" merge "class: a merge run is merge"
  out=$(C OCW_REMOTE_CLASS=huge scripts/remote.sh lin class x 2>&1) && rc=0 || rc=$?
  check "$rc" 2 "class: an unknown class is refused"
  out=$(R missing lin 2>&1) && rc=0 || rc=$?
  check "$rc/$(printf '%s' "$out" | grep -c 'is not a directory')" 1/1 "tree: a missing tree is refused"
) || fail=1

# Deploy servers (role "deploy", spec 11.6): never a build or test machine –
# run and sync refused (also as a deploy, also when the dashboard's file
# says enabled), enabled exits 3, no slots; field works.
(
  c=$(mktemp -d)
  trap 'rm -rf "$c"' EXIT
  cat >"$c/machines.toml" <<'EOF'
[defaults]
connect_timeout_s = 2
slots = 4

[[machine]]
name = "pubbox"
os = "linux"
roles = ["deploy"]
host = "pubbox.invalid"
data_root = "/srv/ocw-test"
game_domain = "play.example.invalid"

[[machine]]
name = "deployish"
os = "linux"
roles = ["build", "deployment-notes"]
host = "deployish.invalid"
EOF
  cat >"$c/build-machines.toml" <<'EOF'
[[machine]]
name = "pubbox"
enabled = true
slots = 3
EOF
  R() { OCW_BUILD_LOG=0 OCW_REMOTE_CONFIG=$c scripts/remote.sh "$@"; }
  out=$(R pubbox enabled 2>&1) && rc=0 || rc=$?
  check "$rc/$out" "3/pubbox is a deploy server: never enabled for building or testing" "deploy: enabled exits 3 even when the dashboard's file says enabled"
  check "$(R pubbox slots)" 0 "deploy: no build slots (the file's 3 and [defaults] 4 ignored)"
  for act in run sync; do
    t0=$(date +%s)
    out=$(R pubbox $act 'echo should-not-run' 2>&1) && rc=0 || rc=$?
    check "$rc/$(printf '%s' "$out" | grep -c 'is a deploy server (role deploy): it never builds or tests')/$(printf '%s' "$out" | grep -c should-not-run)/$(( $(date +%s) - t0 < 5 ))" 3/1/0/1 \
      "deploy: $act refused at once (exit 3), nothing run"
    out=$(OCW_REMOTE_DEPLOY=1 R pubbox $act 'echo x' 2>&1) && rc=0 || rc=$?
    check "$rc" 3 "deploy: $act refused with OCW_REMOTE_DEPLOY=1 too"
  done
  check "$(R pubbox field data_root)" /srv/ocw-test "deploy: field works (data_root)"
  check "$(R deployish enabled >/dev/null 2>&1; echo $?)" 0 "deploy: only the whole word deploy is the role (deployment-notes is not)"
  # Not set up yet (a placeholder host, or enabled = false): nothing is tried.
  for act in "ssh true" "fetch x $c/f" "put $c/machines.toml x"; do
    out=$(R pubbox $act 2>&1) && rc=0 || rc=$?
    check "$rc/$(printf '%s' "$out" | grep -c 'not set up yet (the host is a placeholder)')" 3/1 "deploy: ${act%% *} refused while the host is a placeholder"
  done
  cat >>"$c/machines.toml" <<'EOF'

[[machine]]
name = "offdeploy"
os = "linux"
roles = ["deploy"]
enabled = false
host = "offdeploy.test"

[[machine]]
name = "portbox"
os = "linux"
roles = ["deploy"]
host = "portbox.test"
port = 2222
user = "ocw-deploy"
identity_file = "deploy_key"
data_root = "/srv/ocw-test"
EOF
  out=$(R offdeploy ssh true 2>&1) && rc=0 || rc=$?
  check "$rc/$(printf '%s' "$out" | grep -c 'not set up yet (enabled = false in machines.toml)')" 3/1 "deploy: ssh refused with enabled = false"
  # A non-standard SSH port reaches ssh, rsync's -e and the tar stream of put
  # (fake ssh and rsync that record their arguments).
  fk=$c/fake; mkdir -p "$fk"
  printf '#!/bin/sh\nprintf "%%s\\n" "ssh $*" >>"%s/args"\ncat >/dev/null\n' "$fk" >"$fk/ssh"
  printf '#!/bin/sh\nprintf "%%s\\n" "rsync $*" >>"%s/args"\n' "$fk" >"$fk/rsync"
  chmod +x "$fk/ssh" "$fk/rsync"
  P() { PATH=$fk:$PATH R "$@"; }
  P portbox ssh 'echo hi' </dev/null
  check "$(grep -c -- '^ssh .*-p 2222 .*ocw-deploy@portbox.test echo hi' "$fk/args")" 1 "port: ssh uses port 2222"
  : >"$fk/args"; P portbox fetch www/x "$c/got"
  check "$(grep -c -- "^rsync -a -e ssh .*-p 2222 .*ocw-deploy@portbox.test:/srv/ocw-test/www/x $c/got/" "$fk/args")" 1 "port: fetch's rsync -e has -p 2222 and the data root"
  : >"$fk/args"; P portbox put "$c/machines.toml" incoming
  check "$(grep -c -- "^ssh .*-p 2222 .*ocw-deploy@portbox.test mkdir -p /srv/ocw-test/'incoming'" "$fk/args")" 1 "port: put's tar stream goes over ssh -p 2222 into the data root"
  [ "$fail" = 0 ]
) || fail=1

# A lowered slot count: a run that still holds slot 3 after N went from 3
# to 2 keeps it; new runs only try slots 1..2 (the flock functions of
# remote.sh, their lock files moved into a scratch directory).
if command -v flock >/dev/null; then
  (
    sl=$(mktemp -d)
    hold() { (exec 9>"$sl/ocw-build-slot-$1.lock"; flock -n 9 && : >"$sl/held-$1"; exec sleep 30) & }
    hold 3; h3=$!; hold 1; h1=$!
    trap 'kill $h1 $h3 ${h2:-} 2>/dev/null; rm -rf "$sl"' EXIT
    for _ in $(seq 50); do [ -e "$sl/held-1" ] && [ -e "$sl/held-3" ] && break; sleep 0.1; done
    eval "$(awk '/^read -r -d .. slot_take_flock/ { f = 1; next } f && /^EOF/ { exit } f' scripts/remote.sh)"; ocw_tmp=$sl
    first() { (for s in $1; do ocw_take "$s" && { echo "$s"; exit 0; }; done; echo none); }
    check "$(first "1 2")" 2 "lowered slots: a new run takes the free slot 2 of 1..2"
    hold 2; h2=$!
    for _ in $(seq 50); do [ -e "$sl/held-2" ] && break; sleep 0.1; done
    check "$(first "1 2")" none "lowered slots: all of 1..2 taken, the run waits (slot 3 is not used)"
    kill $h3 2>/dev/null; wait $h3 2>/dev/null || true
    check "$(first "1 2")" none "lowered slots: the old slot-3 run ends normally, nothing changes for 1..2"
    kill $h1 2>/dev/null; wait $h1 2>/dev/null || true
    check "$(first "1 2")" 1 "lowered slots: a freed slot 1 is taken"
    [ "$fail" = 0 ]
  ) || fail=1
fi

# Two build accounts on one machine (spec 11.2; 2026-12-28: the other one's
# lock of slot 1 and its /tmp/ocw-tasks gave "Permission denied", no task file
# was written and the dashboard saw no job there). Another account's file is a
# read-only one here, and ocw_own is told who owns what.
if command -v flock >/dev/null && [ "$(id -u)" != 0 ]; then
  (
    d=$(mktemp -d); bg=""
    trap 'for p in $bg; do kill $p 2>/dev/null || true; done; chmod -R u+w "$d"; rm -rf "$d"' EXIT
    sh_of() { awk -v n="$1" '$0 ~ "^read -r -d .. " n " " { f = 1; next } f && /^EOF/ { exit } f' scripts/remote.sh; }
    fns="$(grep -v '^#' scripts/remote-tasks.sh)
ocw_own() { case \"\$1\" in *theirs* | $d/*/ocw-tasks | $d/*/ocw-tasks/*) [ -e $d/shared-is-ours ] ;; *) [ -O \"\$1\" ] ;; esac; };"
    fns=${fns//\\\"/\"}; fns=${fns//\\\$/\$}
    run() { # TMP CODE: with remote.sh's functions, /tmp being TMP
      bash -c "ocw_tmp=$1; $fns
$(sh_of slot_take_flock)
$(sh_of slot_fifo)
$2"; }
    mode() { stat -c %a "$1"; }

    # locks
    t=$d/locks; mkdir "$t"; : >"$t/ocw-build-slot-1.lock"; chmod 444 "$t/ocw-build-slot-1.lock"
    check "$(run "$t" 'ocw_take 1 && echo got; flock -n $ocw_tmp/ocw-build-slot-1.lock true || echo held' 2>&1 | tr '\n' ' ')" "got held " "accounts: another one's read-only lock file is locked all the same"
    (exec 9<"$t/ocw-build-slot-1.lock"; flock -n 9 && : >"$t/held"; exec sleep 30) & bg="$bg $!"
    for _ in $(seq 50); do [ -e "$t/held" ] && break; sleep 0.1; done
    check "$(run "$t" 'ocw_take 1; echo $?; ocw_take merge; echo $?' 2>&1 | tr '\n' ' ')" "1 0 " "accounts: a slot the other one holds is taken for us; the merge slot has a lock of its own"
    check "$(mode "$t/ocw-build-slot-merge.lock")" 666 "accounts: a new lock file is for every account"
    echo keep >"$t/precious"; ln -s "$t/precious" "$t/ocw-build-slot-2.lock"; ln -s "$t/nowhere" "$t/ocw-build-slot-3.lock"; mkfifo "$t/ocw-build-slot-4.lock"
    check "$(run "$t" 'for s in 2 3 4 2; do ocw_take $s; echo $?; done' 2>"$d/err" | tr '\n' ' ')$(cat "$t/precious")$([ -e "$t/nowhere" ] || echo -none)" "2 2 2 2 keep-none" "accounts: a lock that is a symlink or no file is left out, nothing is written through it"
    check "$(grep -c 'cannot be used (a symlink, no plain file or not readable): slot left out' "$d/err")" 3 "accounts: and said once for each"
    waits=$(sh_of slot_wait)
    rc=0; run "$t" "ocw_mem() { :; }; ${waits//@SLOTS@/2 3} ocw_t0=1; ocw_f=x; ocw_mark() { :; }; ocw_slot; echo ran" >"$d/out" 2>"$d/err" || rc=$?
    check "$rc/$(cat "$d/out")/$(grep -c 'gave up: no lock file of a build slot can be used' "$d/err")" 75//1 "accounts: no usable lock at all: ends with exit 75, nothing is run"

    # the task folder
    t=$d/new; mkdir "$t"; : >"$d/shared-is-ours"
    check "$(run "$t" ocw_tasks_dir)/$(mode "$t/ocw-tasks")" "$t/ocw-tasks/1777" "accounts: a new task folder is for every account, like /tmp"
    chmod 755 "$t/ocw-tasks"
    check "$(run "$t" ocw_tasks_dir)/$(mode "$t/ocw-tasks")" "$t/ocw-tasks/1777" "accounts: our own folder of an older remote.sh is opened to the others"
    rm "$d/shared-is-ours"; chmod 555 "$t/ocw-tasks"
    check "$(run "$t" ocw_tasks_dir)/$(mode "$t/ocw-tasks")/$(mode "$t/ocw-tasks-$(id -u)")" "$t/ocw-tasks-$(id -u)/555/755" "accounts: the other one's folder is left alone, ours lies beside it"
    t=$d/links; mkdir "$t" "$t/elsewhere"; ln -s "$t/elsewhere" "$t/ocw-tasks"; ln -s "$t/elsewhere" "$t/ocw-tasks-$(id -u)"
    check "$(run "$t" 'ocw_tasks_dir || echo none')" none "accounts: never a folder behind a symlink"
    t=$d/twice; mkdir "$t" "$t/ocw-tasks" "$t/ocw-tasks-77" "$t/ocw-tasks-other"
    for f in ocw-tasks/1-1 ocw-tasks-77/2-1 ocw-tasks-other/3-1; do echo '{}' >"$t/$f.json"; done; ln -s "$t/ocw-tasks/1-1.json" "$t/ocw-tasks-77/4-1.json"
    check "$(run "$t" ocw_tasks_ls | sed 's|.*/||' | sort | tr '\n' ' ')" "1-1.json 2-1.json " "accounts: the task files of all are read, no symlinks"

    # a whole prelude beside a folder and a lock of the other account
    t=$d/run; mkdir "$t" "$t/ocw-tasks"; : >"$t/ocw-build-slot-1.lock"; chmod 444 "$t/ocw-build-slot-1.lock"
    echo '{"state":"running"}' >"$t/ocw-tasks/999999999-1.json"; chmod 555 "$t/ocw-tasks"
    check "$(run "$t" "ocw_meta='\"slots\":2,\"share\":1'; $(sh_of marker_sh)
      ocw_take 1; ocw_mark running 1; cat \$ocw_tmp/ocw-tasks-*/*.json | grep -c '\"state\":\"running\",\"slot\":1'; stat -c %a \$ocw_f" 2>&1 | tr '\n' ' ')" "1 644 " "accounts: a run beside them writes its task file, without an error"
    check "$(find "$t" -name '*.json' | sed "s|$t/||")" ocw-tasks/999999999-1.json "accounts: ours is gone after the run, the other's dead one is not ours to delete"
    chmod 755 "$t/ocw-tasks"

    # whose turn it is
    t=$d/turn; mkdir "$t" "$t/ocw-tasks" "$t/ocw-tasks-77"
    sleep 30 & live=$!; bg="$bg $live"
    turn() { # FOLDER MARKER_FIELDS QUEUE: does a waiting run of ours with 2 slots leave the slot to it?
      rm -f "$t"/ocw-tasks*/*.json; echo "{\"pid\":$live,\"state\":\"waiting\",\"start\":5,\"hold\":\"\",$2}" >"$t/$1/$live-5.json"
      run "$t" "ocw_f=x/9-9.json; ocw_t0=9; ocw_ns=2; ocw_q=$3; ocw_older && echo theirs-first || echo ours"; }
    check "$(turn ocw-tasks '"slots":2,"q":"","share":1' '')" theirs-first "turn: an older run of the other account goes first"
    check "$(turn ocw-tasks '"slots":2,"q":""' '')" ours "turn: not one of an older remote.sh, which cannot open our lock files"
    check "$(turn ocw-tasks '"slots":1,"q":"","share":1' '')" ours "turn: not one that tries fewer slots"
    check "$(turn ocw-tasks '"slots":1,"q":"merge","share":1' merge)" theirs-first "turn: in the one merge slot the older merge check goes first"
    check "$(turn ocw-tasks-77 '"slots":1,"q":""' '')" theirs-first "turn: our own older runs always do"
    [ "$fail" = 0 ]
  ) || fail=1
fi

# Build priority (spec 11.2 *Build priority*, v8.08): the setting per
# machine (machines.toml `priority` / `nice`, OCW_REMOTE_PRIORITY), the
# exact prefix per OS, `normal` leaves the command untouched, and a run
# wrapped locally (Linux) really runs niced with idle I/O, keeps its task
# marker under its own PID, and killing the task's process group kills
# the niced build.
(
  c=$(mktemp -d)
  trap 'rm -rf "$c"' EXIT
  cat >"$c/machines.toml" <<'EOF'
[defaults]
connect_timeout_s = 2

[[machine]]
name = "macbox"
os = "macos"
host = "macbox.invalid"
shell = "zsh"

[[machine]]
name = "quietmac"
os = "macos"
host = "quietmac.invalid"
priority = "background"
jobs = 4

[[machine]]
name = "normalmac"
os = "macos"
host = "normalmac.invalid"
priority = "normal"

[[machine]]
name = "linbox"
os = "linux"
host = "linbox.invalid"

[[machine]]
name = "lowlin"
os = "linux"
host = "lowlin.invalid"
priority = "low"
nice = 10

[[machine]]
name = "winbox"
os = "windows"
host = "winbox.invalid"
priority = "low"

[[machine]]
name = "badbox"
os = "linux"
host = "badbox.invalid"
priority = "lowest"

[[machine]]
name = "dashlin"
os = "linux"
host = "dashlin.invalid"
priority = "low"
nice = 10

[[machine]]
name = "nicelin"
os = "linux"
host = "nicelin.invalid"
priority = "low"
nice = 10

[[machine]]
name = "dashmac"
os = "macos"
host = "dashmac.invalid"
EOF
  # The dashboard's choice (build-machines.toml, dashboard 1.18.0): wins over
  # machines.toml and the OS default; a `nice` alone keeps the level.
  cat >"$c/build-machines.toml" <<'EOF'
[[machine]]
name = "dashlin"
enabled = true
priority = "background"
nice = 17

[[machine]]
name = "nicelin"
enabled = true
nice = 3

[[machine]]
name = "dashmac"
enabled = true
priority = "normal"
EOF
  R() { OCW_BUILD_LOG=0 OCW_REMOTE_CONFIG=$c scripts/remote.sh "$@"; }
  check "$(R macbox priority)" "low (source: default): /usr/sbin/taskpolicy -c utility -d throttle /usr/bin/nice -n 15" \
    "priority: macOS default is low – QoS utility, I/O throttled, nice 15"
  check "$(R quietmac priority)" "background (source: machines.toml): /usr/sbin/taskpolicy -c background -d throttle /usr/bin/nice -n 19" \
    "priority: macOS background – efficiency cores, nice 19"
  check "$(R normalmac priority)" "normal (source: machines.toml)" "priority: normal on a Mac leaves runs unchanged"
  check "$(R linbox priority)" "normal (source: default)" "priority: Linux default is normal (build machines)"
  check "$(R lowlin priority)" 'low (source: machines.toml): nice -n 10 $ocw_io' "priority: Linux low with nice 10 (ionice -c3 where installed)"
  check "$(R winbox priority)" "low (source: machines.toml): try { (Get-Process -Id \$PID).PriorityClass = 'BelowNormal' } catch {}; " \
    "priority: Windows low = priority class BelowNormal"
  check "$(OCW_REMOTE_PRIORITY=background R winbox priority | grep -c "'Idle'")" 1 "priority: Windows background = Idle"
  check "$(OCW_REMOTE_PRIORITY=normal R macbox priority)" "normal (source: OCW_REMOTE_PRIORITY)" "priority: OCW_REMOTE_PRIORITY wins over the default"
  out=$(R badbox priority 2>&1) && rc=0 || rc=$?
  check "$rc/$(printf '%s' "$out" | grep -c "priority 'lowest' is not one of normal, low, background")" 2/1 "priority: a wrong value is refused (exit 2)"
  out=$(R badbox run 'echo should-not-run' 2>&1) && rc=0 || rc=$?
  check "$rc/$(printf '%s' "$out" | grep -c should-not-run)" 2/0 "run: a wrong priority stops the run before anything is copied"
  check "$(R badbox field os)" linux "field: works with a wrong priority"
  check "$(OCW_REMOTE_PRIORITY=x R macbox priority 2>/dev/null; echo $?)" 2 "priority: a wrong OCW_REMOTE_PRIORITY is refused"
  check "$(R dashlin priority)" 'background (source: dashboard): nice -n 17 $ocw_io' "priority: the dashboard's choice wins over machines.toml (level and nice)"
  check "$(R nicelin priority)" 'low (source: dashboard): nice -n 3 $ocw_io' "priority: a dashboard nice alone keeps machines.toml's level"
  check "$(R dashmac priority)" "normal (source: dashboard)" "priority: the dashboard's normal beats the Mac's default low"
  check "$(OCW_REMOTE_PRIORITY=low R dashmac priority | head -c 33)" "low (source: OCW_REMOTE_PRIORITY)" "priority: OCW_REMOTE_PRIORITY wins over the dashboard"
  check "$(OCW_REMOTE_NICE=5 R dashlin priority)" 'background (source: dashboard): nice -n 5 $ocw_io' "priority: OCW_REMOTE_NICE overrides the nice value"
  check "$(R dashlin slots)" 2 "priority: a dashboard entry without slots leaves the slot count alone"

  # prio_wrap / prio_ps as remote.sh uses them (functions taken from it).
  fns=""
  for f in field shq prio_prefix prio_ps prio_wrap psq short_cmd run_windows; do
    fns+=$(awk -v f="$f" '$0 ~ "^" f "\\(\\) \\{" { p = 1; print; if ($0 ~ /\}[ \t]*$/) exit; next } p { print } p && /^}/ { exit }' scripts/remote.sh)$'\n'
  done
  eval "$fns"
  conf=$c/machines.toml
  script=$(cat <<'EOS'
ocw_meta='{"a":"it'\''s"}'; echo "$ocw_meta" "a\$b" $((1 + 1))
EOS
)
  machine=normalmac os=macos priority=normal prio_nice=15
  check "$(prio_wrap "$script")" "$script" "wrap: normal = the command unchanged"
  machine=macbox os=macos priority=low prio_nice=15
  check "$(prio_wrap "$script")" "exec /usr/sbin/taskpolicy -c utility -d throttle /usr/bin/nice -n 15 /bin/zsh -c $(shq "$script")" \
    "wrap: macOS low – exec'd in place (same PID) under zsh"
  machine=lowlin os=linux priority=low prio_nice=10
  check "$(prio_wrap "$script")" "ocw_io=; command -v ionice >/dev/null 2>&1 && ocw_io=\"ionice -c3\"; exec nice -n 10 \$ocw_io bash -c $(shq "$script")" \
    "wrap: Linux low – nice and ionice -c3, exec'd under bash"
  check "$(bash -c "$(prio_wrap "$script")")" '{"a":"it'"'"'s"} a$b 2' "wrap: quoting survives (the wrapped script prints the same)"
  machine=winbox os=windows priority=low prio_nice=15
  eval "$(awk '/^read -r -d .. marker_ps/ { p = 1 } p { print } p && /^EOF/ { exit }' scripts/remote.sh)"
  SSH=(printf '%s\n') target="" repo='B:\src\OCW-x' checkout_dir=OCW-x branch=b slots=1 jobs_env="" build_id=id win_sync_ps="\$ocwGo = 'go';" audio_ps="" run_class=normal
  ps=$(run_windows cargo test)
  check "$(printf '%s' "$ps" | grep -c "^try { (Get-Process -Id \$PID).PriorityClass = 'BelowNormal' } catch {}; \$ocwD = ")" 1 \
    "windows wrapper: BelowNormal set first, so the slot wait and cargo inherit it"
  opens=$(printf '%s' "$ps" | tr -cd '{' | wc -c); closes=$(printf '%s' "$ps" | tr -cd '}' | wc -c)
  check "$opens" "$closes" "windows wrapper with priority: braces balanced"
  priority=normal
  check "$(run_windows cargo test | grep -c PriorityClass)" 0 "windows wrapper: normal sets no priority class"

  # A run wrapped locally (Linux; the remote shell's prelude with a scratch
  # marker directory): the build (sleep) runs at nice 10 with idle I/O, the
  # marker carries the exec'd shell's PID, a kill of the task's process
  # group ends the niced child and removes the marker.
  if [ "$(uname)" = Linux ] && command -v setsid >/dev/null; then
    machine=lowlin os=linux priority=low prio_nice=10
    d=$c/ocw-tasks; mkdir -p "$d"
    msh=$(awk '/^read -r -d .. marker_sh/ { p = 1; next } p && /^EOF/ { exit } p' scripts/remote.sh | tr '\n' ' ')
    msh="ocw_tmp=$c; $(grep -v '^#' scripts/remote-tasks.sh | tr '\n' ' ') $msh"
    want_ni=$(($(nice) + 10)); [ "$want_ni" -gt 19 ] && want_ni=19  # a build machine may run this test niced itself
    run_sh="ocw_meta='\"slots\":1'; $msh ocw_mark running 1; sleep 60 & echo \$! >$c/child; wait \$!"
    setsid bash -c "$(prio_wrap "$run_sh")" </dev/null >/dev/null 2>&1 &
    lead=$!
    for _ in $(seq 50); do [ -s "$c/child" ] && [ -n "$(find "$d" -name '*.json')" ] && break; sleep 0.1; done
    child=$(cat "$c/child" 2>/dev/null || echo 0)
    mk=$(find "$d" -name '*.json' | head -1)
    check "$(basename "${mk:-none}" | cut -d- -f1)" "$lead" "run: the task marker keeps the PID of the shell ssh started (exec in place)"
    check "$(ps -o ni= -p "$lead" | tr -d ' ')/$(ps -o ni= -p "$child" | tr -d ' ')" "$want_ni/$want_ni" "run: the shell and its children run 10 nicer than the caller (at most 19)"
    if command -v ionice >/dev/null; then
      check "$(ionice -p "$child" 2>/dev/null)" idle "run: the children's I/O class is idle"
    fi
    check "$(ps -o pgid= -p "$child" | tr -d ' ')" "$lead" "run: the niced child is in the task's process group"
    kill -TERM -- "-$lead" 2>/dev/null || true
    for _ in $(seq 50); do kill -0 "$lead" 2>/dev/null || break; sleep 0.1; done
    check "$(kill -0 "$child" 2>/dev/null && echo alive || echo gone)/$(find "$d" -name '*.json' | wc -l | tr -d ' ')" gone/0 \
      "cancel: killing the task's process group kills the niced build, the marker is removed"
  fi
  [ "$fail" = 0 ]
) || fail=1

# A daemon a job starts must not keep the slot: the lock fd is closed for the
# job (`{ CMD } 9>&-` in remote.sh), so the slot is free when the job's shell ends.
if command -v flock >/dev/null; then
  grep -q '^} 9>&- )' scripts/remote.sh && echo "ok   slot: remote.sh runs the job with the lock fd closed" ||
    { echo "FAIL slot: remote.sh does not close fd 9 for the job"; fail=1; }
  take=$(awk '/^read -r -d .. slot_take_flock/ { f = 1; next } f && /^EOF/ { exit } f' scripts/remote.sh | tr '\n' ' ')
  sl=$(mktemp -d)
  take="ocw_tmp=$sl; $take"
  bash -c "$take ocw_take 1 && { sleep 300 &
disown; } 9>&-" >/dev/null 2>&1
  if flock -n "$sl/ocw-build-slot-1.lock" true; then echo "ok   slot: free after the job ended, though its daemon lives on"
  else echo "FAIL slot: a daemon kept the slot lock"; fail=1; fi
  pkill -f 'sleep 300' -P 1 2>/dev/null || true
  rm -rf "$sl"
fi

python3 scripts/test_build_profile.py >/dev/null 2>&1 && echo "ok   build_profile.py unit tests" ||
  { echo "FAIL build_profile.py unit tests (python3 scripts/test_build_profile.py)"; fail=1; }
python3 scripts/test_build_trends.py >/dev/null 2>&1 && python3 scripts/test_cargo_timing.py >/dev/null 2>&1 &&
  python3 tools/build-dashboard/test_build_times.py >/dev/null 2>&1 && echo "ok   build_trends.py, cargo-timing shim, Build times card unit tests" ||
  { echo "FAIL build time profile unit tests (scripts/test_build_trends.py, test_cargo_timing.py, tools/build-dashboard/test_build_times.py)"; fail=1; }
python3 scripts/test_web_scripts.py >/dev/null 2>&1 && echo "ok   web-serve.py, web_browser.py, test-web-readme.py unit tests" ||
  { echo "FAIL web script unit tests (python3 scripts/test_web_scripts.py)"; fail=1; }
exit $fail
