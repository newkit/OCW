#!/usr/bin/env bash
# Build and test on a remote machine from config/machines.toml (see config/README.md).
#
#   scripts/remote.sh MACHINE sync           copy the working tree (tracked and
#                                            untracked, git-ignored files excluded)
#   scripts/remote.sh MACHINE run CMD...     sync, then run CMD in the checkout
#                                            (with ~/.cargo/env sourced); copies
#                                            Cargo.lock back afterwards
#   scripts/remote.sh MACHINE ssh [CMD...]   plain ssh (no sync)
#   scripts/remote.sh MACHINE fetch REMOTE_PATH LOCAL_DIR [RSYNC_OPT...]
#                                            copy files back (e.g. test-output/);
#                                            Linux/macOS: options for rsync
#                                            (--include/--exclude, --delete)
#   scripts/remote.sh MACHINE put LOCAL_FILE... REMOTE_DIR
#                                            copy files (also git-ignored ones,
#                                            e.g. logs, data) into REMOTE_DIR of
#                                            the checkout (no sync)
#   scripts/remote.sh MACHINE field KEY      print the machine's KEY from
#                                            machines.toml (os, slots, …; for
#                                            scripts: never log `host`)
#   scripts/remote.sh MACHINE enabled        exit 0 if the machine is enabled
#                                            for building, else print why not
#                                            and exit 3 (no ssh)
#   scripts/remote.sh MACHINE slots          print its effective build slots
#   scripts/remote.sh MACHINE priority       print the build priority a run
#                                            gets there, where it comes from
#                                            and its prefix
#   scripts/remote.sh MACHINE checkout       print the checkout a run there
#                                            uses (branch, OCW_REMOTE_DIR,
#                                            OCW_REMOTE_CHECKOUT, OCW_REMOTE_MERGE,
#                                            OCW_REMOTE_TREE applied; no ssh)
#   scripts/remote.sh MACHINE class CMD...   print the run class CMD gets
#                                            (merge, long or normal; no ssh)
#   scripts/remote.sh MACHINE memory CMD...  print the memory rules a run of CMD
#                                            gets there (no ssh)
#
# Deploy servers (role "deploy" in machines.toml, spec 11.6; the deploy kit
# is in the private repository, ../ocw-server) never build or test: `run` and `sync` are
# refused there (exit 3, also with OCW_REMOTE_DEPLOY=1), `enabled` says so
# (exit 3), `slots` prints 0; `ssh`, `field`, `fetch` and `put` work, with
# paths relative to its `data_root` (default /srv/ocw) instead of a
# checkout. The deploy kit (ocw-server's scripts/deploy-server.sh) is how
# anything gets there.
#
# Machines are enabled/disabled for building and their build slots set in
# the build dashboard (v2.66, spec §11.2): config/build-machines.toml
# (git-ignored, written by tools/build-dashboard/build_machines.py; same
# [[machine]] format as machines.toml, which stays untouched). `run` and
# `sync` refuse a machine with `enabled = false` (exit 3) before anything is
# copied; ssh, field, fetch and put stay allowed, and so do deploys:
# scripts/deploy-test.sh sets OCW_REMOTE_DEPLOY=1 (kiosks on disabled
# machines still get new builds). Its `slots` wins over machines.toml.
#
# On a branch other than main the remote checkout is REPO_PATH-BRANCH.
#
# Fixed, warm checkouts (spec 11.2 *Faster merges*, decided 2026-12-15):
# OCW_REMOTE_CHECKOUT=NAME runs in REPO_PATH-NAME whatever the branch is
# (OCW_REMOTE_DIR still wins), so a checkout that many branches use one
# after the other keeps its target/ warm. The stale-file list (.ocw-sync/,
# below) makes the tree there exactly the synced one, whichever branch was
# synced before. OCW_REMOTE_MERGE=1 marks a merge check (scripts/merge-check.sh):
# it implies OCW_REMOTE_CHECKOUT=merge (REPO_PATH-merge, one per machine,
# never cleaned by the janitor or remote-gc.sh), the cargo jobs of the main
# checkout (all cores; 6 on the Mac; a machine's `jobs` still caps them) and
# on Linux its own build slot, the merge slot (/tmp/ocw-build-slot-merge.lock,
# one per machine: merge runs there wait only for each other, never behind
# the normal slots' queue). On macOS and Windows a merge run takes a normal
# slot (the Mac is the user's own computer: no extra build there).
# Run classes (the task marker's "kind"): merge, long or normal.
# OCW_REMOTE_CLASS=long|normal sets it; by default a command is long when
# it names a perf, soak, video, bisect, render or multiplayer run
# (long_re). A long run does not start while a merge check runs or waits on
# the machine (a live task marker of kind merge): it waits (state waiting,
# "hold":"merge") and starts when the merge runs are over; it holds no slot
# meanwhile and does not hold up the normal queue.
#
# Files are copied with rsync; config/ (machine config, keys) is never sent.
# The tree is taken as it is when remote.sh is called (a snapshot), and a
# run copies that snapshot once it has its build slot; files are compared by
# content, and changed ones get the time of the copy (see snapshot_tree,
# rsync_sync_opts, with_sync). Files removed or moved away here are deleted
# there too: each sync keeps the list of the files it sent in the checkout's
# .ocw-sync/ and deletes the files of the previous list that are gone from
# the new one – nothing else (build outputs, git-ignored files, target/,
# data/, test-output/, config/ stay; see stale_sh). A checkout's first sync
# (no list there yet, e.g. seeded from an older checkout) deletes the files
# of its source directories that are not in the tree here (see sweep_dirs).
#
# Memory guard (spec 11.2 *Memory guard*; leela swapped itself to a standstill
# on 2026-12-24): slots limit the number of runs, this their memory.
#   Start condition (Linux): a run that could take its slot starts only while
#   the machine has room – MemAvailable at least `mem_start_min_gb` (default a
#   fifth of the memory, 2 to 8 GB; half more while less than
#   `mem_swap_min_pct` % of the swap is free, and once more for every run that
#   started in the last minute, whose memory does not show yet), and tasks
#   stalled on memory at most `mem_pressure_max` % of the last 10 s (full
#   avg10 of /proc/pressure/memory). Else it waits without a slot (state
#   waiting, "hold":"memory", the reason in "why"); after
#   `mem_wait_max_min` minutes (default 60) it ends with exit 75. Deploys
#   (OCW_REMOTE_DEPLOY=1) and light commands (is_light: only ls, grep, git,
#   cargo fmt, …) never wait for memory, nor behind a run that does.
#   Ceiling (Linux with user systemd): the job runs in its own scope with
#   MemoryMax `job_mem_max_gb` (default 80 % of the memory) and MemorySwapMax
#   `job_swap_max_gb` (default 2, at most the ceiling); passing it ends only that job, with a
#   message. World builds (world_re) get the scope but no ceiling.
#   Per call: OCW_REMOTE_MEM_MIN=GB (0: no start condition),
#   OCW_REMOTE_MEM_WAIT=MINUTES, OCW_REMOTE_MEM_MAX=GB|off. GB also as 500M.
# When remote.sh here ends, however it ends, the run there ends too with its
# whole process tree (watch_sh; TERM, KILL after 10 s): its ssh gets a signal
# when remote.sh dies (setpriv --pdeathsig), and the run's watcher sees that
# the ssh session is gone. sshd alone never tells a command without a
# terminal. Daemons a run leaves behind when it ends normally stay.
#
# Each `run` leaves a task marker on the machine while it runs (read by
# tools/build-dashboard): a JSON file PID-START.json in /tmp/ocw-tasks/
# (Windows: %TEMP%\ocw-tasks\) with the checkout, branch, command (shortened),
# start time, the remote shell's PID, an optional label (OCW_REMOTE_LABEL), its state (waiting for a build slot,
# running in slot N) and since when, and the machine's slot count. The run removes it when it ends; markers whose PID is gone
# (killed runs) are ignored by the dashboard and swept by the next run.
#
# Two build accounts on one Linux machine (spec 11.2, scripts/remote-tasks.sh)
# share its slots: a lock file is opened for reading only, which is all flock
# needs, whoever made it; task files go to /tmp/ocw-tasks where this account
# may write there, else to /tmp/ocw-tasks-UID, and every reader reads all of
# them. Nothing of another account is changed, deleted or followed through a
# symlink. An older remote.sh cannot open a lock file of another account
# (it opens for writing), so no run here leaves a slot to a waiting one.
#
# Another checkout (the private hosting repository, newkit/ocw-server, its
# CLAUDE.md): OCW_REMOTE_TREE=DIR syncs and builds DIR instead of this tree,
# with this checkout's machine config, slots and priorities – on the
# machine into the sibling of repo_path named like DIR (~/src/ocw-server,
# D:\src\ocw-server; a branch other than main: NAME-BRANCH, as for OCW).
# Its runs are logged in DIR's own test-output/build-log/ (git-ignored),
# never in OCW's (the art project shows only their count; spec 11.6).
#   OCW_REMOTE_TREE=/home/claude/src/ocw-server scripts/remote.sh marge run 'cargo test --workspace'
set -euo pipefail
ocw_root=$(cd "$(dirname "$0")/.." && pwd)
other_tree=""
if [ -n "${OCW_REMOTE_TREE:-}" ]; then
  other_tree=$(cd "$OCW_REMOTE_TREE" 2>/dev/null && pwd) || { echo "remote.sh: OCW_REMOTE_TREE=$OCW_REMOTE_TREE is not a directory" >&2; exit 1; }
  cd "$other_tree"
else
  cd "$ocw_root"
fi
snap_dir=""
trap 'if [ -n "$snap_dir" ]; then rm -rf "$snap_dir"; fi' EXIT

machine=${1:?usage: remote.sh MACHINE sync|run|ssh|fetch|put|field|enabled|slots|priority ...}; shift
action=${1:?usage: remote.sh MACHINE sync|run|ssh|fetch|put|field|enabled|slots|priority ...}; shift

# config/ is git-ignored, so another worktree uses the main checkout's copy.
# OCW_REMOTE_CONFIG names another config directory (scripts/test-remote.sh).
config_dir=${OCW_REMOTE_CONFIG:-$ocw_root/config}
if [ ! -f "$config_dir/machines.toml" ] && [ -z "${OCW_REMOTE_CONFIG:-}" ]; then
  common=$(git -C "$ocw_root" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)
  [ -n "$common" ] && config_dir="$(dirname "$common")/config"
fi
conf=$config_dir/machines.toml
[ -f "$conf" ] || { echo "$conf missing (copy config/machines.example.toml)" >&2; exit 1; }
# Absolute, because the sync runs from inside the snapshot directory.
config_dir=$(cd "$config_dir" && pwd)
conf=$config_dir/machines.toml

# Where the task files are (functions for the machine, see that file).
tasks_sh="ocw_tmp=/tmp; $(grep -v '^#' "$ocw_root/scripts/remote-tasks.sh")"
tasks_sh=${tasks_sh//$'\n'/ }

# Minimal TOML lookup: key of the [[machine]] block with name = MACHINE,
# falling back to [defaults]. `field KEY [FILE]` (default machines.toml).
field() {
  awk -v want="$machine" -v key="$1" '
    /^\[\[machine\]\]/ { inm=1; ind=0; cur=""; next }
    /^\[defaults\]/   { ind=1; inm=0; next }
    /^\[/             { inm=0; ind=0 }
    {
      line=$0; sub(/#.*/, "", line)
      if (match(line, /^[ \t]*[a-z_]+[ \t]*=/)) {
        k=line; sub(/[ \t]*=.*/, "", k); gsub(/[ \t]/, "", k)
        v=line; sub(/^[^=]*=[ \t]*/, "", v); gsub(/^"|"[ \t]*$/, "", v)
        if (inm && k=="name") cur=v
        if (inm && k==key) vals[cur]=v
        if (ind && k==key) def=v
      }
    }
    END { if (want in vals) print vals[want]; else print def }' "${2:-$conf}"
}

# The dashboard's settings (see the top): `ofield KEY` from
# build-machines.toml, empty when it or the key is missing; `ounesc`
# undoes its string escapes (\u0023 for #, \" and \\).
over=${OCW_BUILD_MACHINES:-$config_dir/build-machines.toml}  # OCW_BUILD_MACHINES: a scratch file for tests
ofield() { if [ -f "$over" ]; then field "$1" "$over"; fi; }
ounesc() { local s=$1 b='\' q='"' h='#'; s=${s//"${b}u0023"/"$h"}; s=${s//"$b$q"/"$q"}; s=${s//"$b$b"/"$b"}; printf '%s' "$s"; }
build_enabled=$(ofield enabled)
build_reason=$(ounesc "$(ofield reason)")
# Role "deploy" (a word of `roles`): a deploy server, never a build machine.
deploy_role=0
if printf '%s' "$(field roles)" | grep -qiE '(^|[^A-Za-z_])deploy([^A-Za-z_]|$)'; then deploy_role=1; fi
# `run` and `sync` on a disabled machine: refused (exit 3), unless a deploy.
# On a deploy server always (no build, no test, no checkout there).
refuse_disabled() {
  if [ "$deploy_role" = 1 ]; then
    echo "remote.sh: $machine is a deploy server (role deploy): it never builds or tests – use the deploy kit (ocw-server/scripts/deploy-server.sh)" >&2
    exit 3
  fi
  [ "$build_enabled" = false ] || return 0
  local why=""
  [ -n "$build_reason" ] && why=" ($build_reason)"
  if [ "${OCW_REMOTE_DEPLOY:-0}" = 1 ]; then
    echo "remote.sh: $machine is disabled for building$why; allowed for a deploy (OCW_REMOTE_DEPLOY=1)" >&2
    return 0
  fi
  echo "remote.sh: $machine is disabled for building$why – enable it in the build dashboard" >&2
  exit 3
}

host=$(field host); user=$(field user); port=$(field port)
key=$(field identity_file); ssh_dir=$(field ssh_dir); repo=$(field repo_path)
if [ -n "$other_tree" ] && [ -n "$repo" ]; then
  # The sibling of repo_path named like the other tree.
  sep=/; case "$repo" in *\\*) sep='\' ;; esac
  repo="${repo%[/\\]*}$sep$(basename "$other_tree")"
fi
main_repo=$repo
timeout_s=$(field connect_timeout_s); os=$(field os)
[ -n "$host" ] || { echo "machine '$machine' not found in $conf" >&2; exit 1; }
# A deploy entry not filled in yet (enabled = false in machines.toml, or a
# placeholder host / user / key: TODO, *.example.org, *.invalid): nothing
# tries to reach it (ssh, fetch, put exit 3); field still works.
deploy_unset=""
if [ "$deploy_role" = 1 ]; then
  if [ "$(field enabled)" = false ]; then deploy_unset="enabled = false in machines.toml"
  elif printf '%s' "$host" | grep -qiE 'todo|\.invalid$|(^|\.)example\.(org|com|net)$|^(192\.0\.2|198\.51\.100|203\.0\.113)\.'; then deploy_unset="the host is a placeholder"
  elif printf '%s %s' "$user" "$key" | grep -qi todo; then deploy_unset="user or key is a placeholder"
  fi
fi
refuse_unset() {
  [ -z "$deploy_unset" ] && return 0
  echo "remote.sh: $machine (deploy server) is not set up yet ($deploy_unset)" >&2
  exit 3
}
case "$key" in /*) ;; *) key="$config_dir/${ssh_dir:-ssh}/$key" ;; esac
# Branches other than main get their own checkout on the machine, so parallel
# work (e.g. a running benchmark) is not disturbed. OCW_REMOTE_DIR overrides.
branch=$(git rev-parse --abbrev-ref HEAD 2>/dev/null || echo main)
# The run class (see the top): merge from OCW_REMOTE_MERGE=1, else
# OCW_REMOTE_CLASS, else decided from the command in `run` (run_class_of).
run_class=${OCW_REMOTE_CLASS:-}
case "$run_class" in '' | merge | long | normal) ;; *) echo "remote.sh: OCW_REMOTE_CLASS=$run_class is not merge, long or normal" >&2; exit 2 ;; esac
[ "${OCW_REMOTE_MERGE:-0}" = 1 ] && run_class=merge
checkout_name=${OCW_REMOTE_CHECKOUT:-}
if [ "$run_class" = merge ] && [ -z "$checkout_name" ]; then checkout_name=merge; fi
if [ -n "$checkout_name" ]; then
  case "$checkout_name" in
    HEAD | . | .. | *[!A-Za-z0-9._+-]*) echo "remote.sh: OCW_REMOTE_CHECKOUT=$checkout_name is not a plain checkout name" >&2; exit 2 ;;
  esac
fi
if [ "$deploy_role" = 1 ]; then
  # fetch / put work below its data root; there is no checkout.
  repo=$(field data_root); repo=${repo:-/srv/ocw}; main_repo=$repo
elif [ -n "${OCW_REMOTE_DIR:-}" ]; then
  repo=$OCW_REMOTE_DIR
elif [ -n "$checkout_name" ]; then
  repo="$repo-$checkout_name"
elif [ "$branch" != "main" ]; then
  repo="$repo-${branch//\//-}"
fi
# Branch checkouts build from scratch (own target/); several agents doing
# that at once overload the machine, so they get fewer parallel jobs.
# OCW_REMOTE_JOBS overrides on any branch (empty = cargo's default, all cores). A machine's
# `jobs` in machines.toml caps both (e.g. 2 on the 8 GB Windows machine,
# where each MSVC link of a Bevy binary takes ~5 GB).
jobs_env=""
machine_jobs=$(field jobs)
# The Mac is the user's own computer (spec 11.2 *Build priority*): without
# `jobs` its main checkout leaves 2 of its 8 cores free (-j 6).
main_default_jobs=""
[ "$os" = macos ] && main_default_jobs=6
if [ "$branch" != "main" ] && [ "$run_class" != merge ]; then
  jobs=${OCW_REMOTE_JOBS-${machine_jobs:-4}}
else
  jobs=${OCW_REMOTE_JOBS-${machine_jobs:-$main_default_jobs}}
fi
[ -n "$jobs" ] && jobs_env="CARGO_BUILD_JOBS=$jobs "

# Build priority (spec 11.2 *Build priority*; user, 2026-12-02: "reduce the
# priority of the build jobs on macos … so that the computer stays
# usable"): everything a `run` starts – cargo, rustc, sccache, the linker,
# test binaries, browsers – runs with a lower CPU and I/O priority, which
# every child inherits. `priority` in machines.toml (OCW_REMOTE_PRIORITY
# per call): normal (unchanged) | low | background; default low on macOS,
# normal elsewhere. `nice` (0-19) overrides the nice value (low 15,
# background 19).
#   macOS    low: taskpolicy -c utility -d throttle nice -n 15 (QoS clamp
#            utility: yields to interactive apps; disk I/O throttled)
#            background: -c background (efficiency cores only: much slower)
#   Linux    nice -n N ionice -c3 (idle I/O class, when ionice exists)
#   Windows  priority class BelowNormal (low) / Idle (background) of the
#            run's PowerShell, inherited by the processes it starts
# Linux/macOS: the run's remote shell re-executes itself under the prefix
# (`exec`), so its PID – the task marker's PID, the session's process
# group – stays the same and killing the task still kills the build.
# Precedence (dashboard 1.18.0, spec 11.2 *Build priority*): OCW_REMOTE_PRIORITY
# per call > the dashboard's choice (`priority` / `nice` of the machine in
# build-machines.toml) > machines.toml > the OS default. A dashboard `nice`
# without a `priority` keeps the machines.toml / OS level; with a
# `priority` and no `nice`, the level's own nice value applies (machines.toml's
# `nice` belongs to machines.toml's level). OCW_REMOTE_NICE overrides the nice.
dash_prio=$(ofield priority); dash_nice=$(ofield nice)
priority=""; prio_nice=""; prio_source=""
if [ -n "${OCW_REMOTE_PRIORITY:-}" ]; then
  priority=$OCW_REMOTE_PRIORITY; prio_source="OCW_REMOTE_PRIORITY"
  if [ -n "$dash_prio" ]; then prio_nice=$dash_nice; else prio_nice=$(field nice); fi
elif [ -n "$dash_prio" ]; then
  priority=$dash_prio; prio_nice=$dash_nice; prio_source=dashboard
elif [ -n "$dash_nice" ]; then
  priority=$(field priority); prio_nice=$dash_nice; prio_source=dashboard
  [ -n "$priority" ] || { if [ "$os" = macos ]; then priority=low; else priority=normal; fi; }
else
  priority=$(field priority); prio_nice=$(field nice); prio_source=machines.toml
fi
if [ -z "$priority" ]; then
  if [ "$os" = macos ]; then priority=low; else priority=normal; fi
  prio_source=default
fi
[ -n "${OCW_REMOTE_NICE:-}" ] && prio_nice=$OCW_REMOTE_NICE
prio_err=""
case "$priority" in
  normal | low | background) ;;
  *) prio_err="priority '$priority' is not one of normal, low, background" ;;
esac
case "$prio_nice" in
  '') if [ "$priority" = background ]; then prio_nice=19; else prio_nice=15; fi ;;
  *[!0-9]* | ???*) prio_err="nice '$prio_nice' is not 0-19" ;;
  *) [ "$prio_nice" -le 19 ] || prio_err="nice '$prio_nice' is not 0-19" ;;
esac
# A wrong setting stops `run` (exit 2) before anything is copied; ssh,
# field, fetch and put do not care.
prio_check() { [ -z "$prio_err" ] && return 0; echo "remote.sh: $machine: $prio_err (build dashboard / machines.toml / OCW_REMOTE_PRIORITY)" >&2; exit 2; }
# The POSIX prefix (empty for normal and on Windows).
prio_prefix() {
  [ "$priority" = normal ] && return 0
  case "$os" in
    macos)
      local clamp=utility
      [ "$priority" = background ] && clamp=background
      printf '/usr/sbin/taskpolicy -c %s -d throttle /usr/bin/nice -n %s' "$clamp" "$prio_nice" ;;
    windows) ;;
    *) printf 'nice -n %s $ocw_io' "$prio_nice" ;;
  esac
}
# The PowerShell statement that lowers the run's priority class.
prio_ps() {
  [ "$os" = windows ] || return 0
  case "$priority" in
    low) printf "try { (Get-Process -Id \$PID).PriorityClass = 'BelowNormal' } catch {}; " ;;
    background) printf "try { (Get-Process -Id \$PID).PriorityClass = 'Idle' } catch {}; " ;;
  esac
}
# The remote command of a Linux/macOS run: SCRIPT itself for normal, else
# SCRIPT run by the machine's shell (bash; zsh on the Mac) under the prefix,
# exec'd in place. Linux takes ionice only where it is installed.
prio_wrap() {
  local p sh
  p=$(prio_prefix)
  if [ -z "$p" ]; then printf '%s' "$1"; return 0; fi
  sh=$(field shell)
  case "$sh" in bash | zsh | sh) ;; *) if [ "$os" = macos ]; then sh=zsh; else sh=bash; fi ;; esac
  [ "$os" = macos ] && sh=/bin/$sh
  if [ "$os" = macos ]; then
    printf 'exec %s %s -c %s' "$p" "$sh" "$(shq "$1")"
  else
    printf 'ocw_io=; command -v ionice >/dev/null 2>&1 && ocw_io="ionice -c3"; exec %s %s -c %s' "$p" "$sh" "$(shq "$1")"
  fi
}

# Compiler cache (spec §11.2): with sccache in ~/.local/bin on the machine
# (`make deps-sccache`; Windows: %USERPROFILE%\.local\bin\sccache.exe,
# `make deps-sccache-windows`), every checkout there shares one cache, so a new
# agent checkout takes Bevy and the other dependencies from it instead of
# compiling them (workspace crates of debug builds are incremental and
# compiled as before). Cache size: the machine's `sccache_size` in
# machines.toml (default 30G). The checkout's own path is a base directory
# (SCCACHE_BASEDIRS, hashed in the client: SCCACHE_CLIENT_SIDE=1), so
# crates whose arguments or environment name it (OUT_DIR of build scripts,
# and everything built on them) hit across checkouts too. OCW_SCCACHE=0
# turns it off.
# Build directory per feature set (spec §11.2), opt-in (OCW_CARGO_SPLIT=1):
# scripts/cargo-shim/cargo first on PATH gives cargo calls with the voice
# feature their own build-dir (the Makefile keeps it first too, via
# OCW_CARGO_SHIM). Measured on marge on 2026-11-13: alternating plain and
# voice clippy runs in one target/ took 0.5-0.7 s each after the first two
# (cargo 1.99 keeps both feature sets' artefacts side by side), while the
# split built the shared dependencies twice (+63 s, +2.3 GB), so it is off.
shim_sh=""
if [ "${OCW_CARGO_SPLIT:-0}" = 1 ]; then
  shim_sh="if [ -x scripts/cargo-shim/cargo ]; then export OCW_CARGO_SHIM=\$PWD/scripts/cargo-shim PATH=\$PWD/scripts/cargo-shim:\$PATH; fi; "
fi
sccache_sh=""
sccache_size=$(field sccache_size)
if [ "${OCW_SCCACHE:-1}" != 0 ]; then
  sccache_sh="if [ -x \$HOME/.local/bin/sccache ]; then export RUSTC_WRAPPER=\$HOME/.local/bin/sccache SCCACHE_CACHE_SIZE=${sccache_size:-30G} SCCACHE_CLIENT_SIDE=1 SCCACHE_BASEDIRS=\$PWD; fi; "
fi

# The fixed warm checkouts (merge, nightly, trace, HEAD) build without
# incremental compilation (spec 11.2 *Warm checkouts stay small*; user,
# 2026-12-18: leela's OCW-merge/target reached 177 GB, 81 GB of it
# incremental): CARGO_INCREMENTAL=0 there, so sccache caches those builds
# too (it never caches incremental ones). Agents' own checkouts keep
# incremental builds.
# Every cargo build, check, clippy, test and nextest run of a run writes its
# timing report (scripts/cargo-timing/cargo, first on PATH; spec 11.2 *Every
# run records its profile*) and, at the end, build_profile.py profile prints
# the run's profile as one "@@ocw-profile {json}" line (log_end records it
# in runs.jsonl). OCW_TIMINGS=0 turns it off. Linux and macOS only; a
# failure of any of it is ignored.
tim_sh=""; prof_start_sh=""; prof_end_sh=""
if [ "${OCW_TIMINGS:-1}" != 0 ] && [ "$os" != windows ]; then
  tim_sh="if [ -x scripts/cargo-timing/cargo ]; then export PATH=\$PWD/scripts/cargo-timing:\$PATH; fi; "
  prof_start_sh="ocw_pt=\$(date +%s); "
  prof_end_sh="; ocw_prc=\$?; { command -v python3 >/dev/null 2>&1 && python3 scripts/build_profile.py profile \"\${CARGO_TARGET_DIR:-target}\" \"\$ocw_pt\"; } 2>/dev/null || true; exit \$ocw_prc"
fi
incr_sh=""; incr_ps=""; incremental_off=0
case "${checkout_name:-}:$branch" in
  merge:* | nightly:* | trace:* | HEAD:* | :HEAD) incremental_off=1 ;;
esac
# incr_ps is the same for run_windows: without it Win11Builder's OCW-HEAD kept
# 98 GB of incremental data and its disk ran full (2026-12-22).
[ "$incremental_off" = 1 ] && incr_sh="export CARGO_INCREMENTAL=0; " incr_ps="\$env:CARGO_INCREMENTAL='0'; "

# No sound on real speakers, no real microphones (spec 11.4 *Tests are local
# and self-contained*; user, 2026-12-05: a test's sound reached an AirPlay
# speaker on the LAN through leela's PipeWire). Every run exports
# OCW_AUDIO=off: the apps use their null audio backends (ocw_core::audio_env),
# the test scripts mute Chromium (--mute-audio). On Linux the run's PulseAudio
# and PipeWire clients also find no sound server (PULSE_SERVER,
# PIPEWIRE_REMOTE pointing nowhere): ALSA's default device then fails instead
# of playing. Only an explicit OCW_AUDIO=on here (a deliberate audio hardware
# test the user asked for) keeps the devices.
if [ "${OCW_AUDIO:-off}" = on ]; then
  audio_sh="export OCW_AUDIO=on; "
  audio_ps="\$env:OCW_AUDIO='on'; "
else
  audio_sh="export OCW_AUDIO=off PULSE_SERVER=unix:/nonexistent/ocw-no-audio PIPEWIRE_REMOTE=ocw-no-audio; "
  audio_ps="\$env:OCW_AUDIO='off'; "
fi

SSH=(ssh -i "$key" -p "${port:-22}" -o IdentitiesOnly=yes -o BatchMode=yes
     -o UserKnownHostsFile="$config_dir/${ssh_dir:-ssh}/known_hosts" -o StrictHostKeyChecking=yes
     -o ConnectTimeout="${timeout_s:-10}")
target="$user@$host"
# TOML basic strings escape backslashes ("B:\\src\\OCW"): unescape for Windows.
if [ "$os" = windows ]; then repo=${repo//\\\\/\\}; fi
# A PowerShell single-quoted string literal.
psq() { local q="'"; printf "'%s'" "${1//$q/$q$q}"; }

# Seeding (spec §11.2): a new checkout (no target/ yet) on Linux or macOS
# starts with a copy-on-write clone of the main checkout's target/debug and
# target/release – `cp --reflink=always` (Btrfs, XFS) or `cp -c` (APFS
# clonefile) – so cargo finds the dependencies built; the clone shares the
# disk blocks until either side rewrites a file, and each checkout keeps its
# own target/ (never shared: cargo locks it for a build, and feature sets
# would overwrite each other). A probe file tells whether the file system
# clones; where it does not (marge's ext4) nothing is copied and sccache
# does the work. Not while a build runs in the main checkout (a half
# written artefact would be cloned). Opt-in (OCW_SEED=1): measured on the
# Mac on 2026-11-13 the clone took 46 s but cargo still rebuilt 358 of 529
# crates (899 s), so it is off until a seed from the same dependency state
# proves faster than sccache alone.
read -r -d '' seed_sh <<'EOF' || true
ocw_seed() { m=$1; r=$2; [ "$m" = "$r" ] && return 0; [ -e "$r/target" ] && return 0; [ -d "$m/target" ] || return 0;
for g in $(ocw_tasks_ls); do ocw_own $g && grep -q '"state":"running"' $g && grep -q "\"checkout\":\"${m##*/}\"" $g && { echo "remote.sh: main checkout busy, no target/ seed" >&2; return 0; }; done;
[ -d $m/target/debug/.fingerprint ] || return 0; probe=$(find $m/target $m/target/debug -maxdepth 1 -type f 2>/dev/null | head -n 1); [ -n "$probe" ] || return 0;
ocw_cpc() { if [ "$(uname -s)" = Darwin ]; then cp -c -Rp "$@"; else cp -a --reflink=always "$@"; fi; };
mkdir -p $r/target.seed; ocw_cpc $probe $r/target.seed/ 2>/dev/null || { rm -rf $r/target.seed; echo "remote.sh: no copy-on-write clones here, no target/ seed (sccache only)" >&2; return 0; };
t0=$(date +%s); for d in debug release build-voice; do [ -d $m/target/$d ] && ocw_cpc $m/target/$d $r/target.seed/ 2>/dev/null; done;
mv $r/target.seed $r/target && echo "remote.sh: target/ seeded from the main checkout (copy-on-write) in $(($(date +%s) - t0)) s" >&2; };
EOF

# Snapshot at invocation (v2.63, spec §11.2): `run` and `sync` copy the
# working tree (tracked and untracked files, git-ignored ones and config/
# excluded) into a temporary directory the moment they are invoked; a run
# that then waits for a build slot syncs that snapshot once it has the slot
# (before, it synced whatever the tree was, and a run invoked during a merge
# in the main checkout could build a half-merged tree – or a later run's
# sync overwrote the remote checkout while an earlier one waited). Files:
# $snap_dir/list (all paths, also deleted ones), present (the existing
# ones), tree/ (their copies). Removed when remote.sh exits.
snapshot_tree() {
  snap_dir=$(mktemp -d "${TMPDIR:-/tmp}/ocw-snap.XXXXXX")
  { git ls-files -co --exclude-standard | grep -v '^config/' || true; } >"$snap_dir/list"
  local f
  while IFS= read -r f; do if [ -e "$f" ]; then printf '%s\n' "$f"; fi; done <"$snap_dir/list" >"$snap_dir/present"
  mkdir "$snap_dir/tree"
  tar -cf - -T "$snap_dir/present" | tar -xf - -C "$snap_dir/tree"
}

# Copying without the source mtimes (v2.63): rsync -a kept them, so a file
# replaced by an older version (a branch switch, a revert, an older
# snapshot) arrived with an mtime older than the build that had already
# compiled the newer one, and cargo kept the stale artefact. Now files are
# compared by content (--checksum, no -t): unchanged files are not touched,
# changed ones get the time of the copy, so cargo rebuilds exactly them.
rsync_sync_opts=(-rlpgoD --checksum)

# Stale files (spec 11.2): the file lists above only name what is in the
# tree now, so a file removed or moved away here (`git mv a/x.rs b/x.rs`)
# stayed in the machine's checkout and could break its build ("module found
# at both workshop.rs and workshop/mod.rs"). Each sync now leaves the list
# of the files it sent in the checkout's .ocw-sync/synced.txt (Windows: the
# paths of .ocw-sync\manifest.tsv) and, before copying, deletes there
# exactly the files of the previous list that are not in the new one. Only
# those: nothing an earlier sync did not send (build outputs, git-ignored
# files), never under config/, target/, data/, test-output/, .git/ or
# .ocw-sync/; absolute paths and paths with `..` are refused, and so are
# files reached through a symlinked directory leading out of the checkout;
# only files and symlinks are deleted, never directories, except those left
# empty by it (up to the checkout). Deleting before the copy keeps a
# case-only rename right on macOS / Windows (the old name is the new file
# there: deleted, then sent again). No extra ssh call: Linux / macOS run it
# in the `mkdir` call (stdin: the new list), Windows reads the old list with
# the manifest and deletes in the call that already removed deleted files.
#
# First sync of a checkout (no list there yet, v7.00): new checkouts are
# often seeded from an older one (a copied or reused directory), and the
# files of that older tree survived – an old apps/desktop/src/workshop/
# broke builds in OCW-HEAD (marge, the Mac) and OCW-merge-ios (leela) on
# 2026-11-27/28. So the first sync sweeps the source directories the sync
# owns (sweep_dirs; not the top level, artwork/, assets/, worlds/ or
# .claude/): every file there that is not in the snapshot's list is deleted
# – except under a directory or with a name of sweep_skip (target,
# node_modules, caches, …) and files git ignores here (`check-ignore
# --no-index`: __pycache__/, *.png, keys, …), so outputs tools write into
# source directories stay (a survey of every synced checkout on marge,
# leela and the Mac on 2026-11-28 found none besides stale sources). The
# machine lists the candidates in the same call (@@ocw-found), this side
# filters them (sweep_candidates), and a second call – only on a first sync
# with candidates – deletes them with the rules of stale files (and only
# inside sweep_dirs, never a file just sent). More than sweep_max
# candidates delete nothing (a wrong OCW_REMOTE_DIR); OCW_FIRST_SWEEP=0
# turns the sweep off. Before the copy, like the stale files.
sweep_dirs="apps crates services scripts proto tools vendor deploy packaging docs web .cargo .github"
sweep_skip="target node_modules __pycache__ .venv venv .git .ocw-sync .pytest_cache .mypy_cache .cache .DS_Store"
sweep_max=2000
# The machine side for Linux / macOS (POSIX sh, run as `sh -c '…' x REPO
# [sweep]`, so no single quotes in it; stale_script fills in @DIRS@ and
# @SKIP@): prints "@@ocw-stale first" and an "@@ocw-found PATH" line per
# sweep candidate, or "@@ocw-stale removed N refused M: FIRST-NAMES"; with
# `sweep` (stdin: the paths to delete) "@@ocw-stale swept N refused M:
# FIRST-NAMES".
read -r -d '' stale_sh <<'EOF' || true
cd "$1" || exit 1
mkdir -p .ocw-sync || exit 1
root=$(pwd -P); n=0; bad=0; names=""
ocw_owned() {
  for d in @DIRS@; do
    case "$1" in "$d"/*) ;; *) continue ;; esac
    for s in @SKIP@; do case "/$1/" in */"$s"/*) return 1 ;; esac; done
    return 0
  done
  return 1
}
ocw_rm() {
  while IFS= read -r p; do
    case "$p" in
      ""|/*|..|../*|*/..|*/../*) bad=$((bad + 1)); continue ;;
      config|config/*|target|target/*|data|data/*|test-output|test-output/*|.git|.git/*|.ocw-sync|.ocw-sync/*) continue ;;
    esac
    if [ "$2" = sweep ]; then ocw_owned "$p" || continue; fi
    [ -f "$p" ] || [ -L "$p" ] || continue
    d=$(dirname "$p")
    real=$(cd "$d" 2>/dev/null && pwd -P) || continue
    case "$real/" in "$root"/*) ;; *) bad=$((bad + 1)); continue ;; esac
    rm -f "$p" || continue
    n=$((n + 1)); if [ $n -le 5 ]; then names="$names $p"; fi
    while [ "$d" != . ] && rmdir "$d" 2>/dev/null; do d=$(dirname "$d"); done
  done <"$1"
}
if [ "$2" = sweep ]; then
  [ -f .ocw-sync/synced.txt ] || exit 1
  cat >.ocw-sync/sweep || exit 1
  LC_ALL=C sort -u .ocw-sync/synced.txt >.ocw-sync/sent.sorted
  LC_ALL=C sort -u .ocw-sync/sweep | LC_ALL=C comm -23 - .ocw-sync/sent.sorted >.ocw-sync/stale
  ocw_rm .ocw-sync/stale sweep
  rm -f .ocw-sync/sweep .ocw-sync/sent.sorted .ocw-sync/stale
  echo "@@ocw-stale swept $n refused $bad:$names"; exit 0
fi
cat >.ocw-sync/synced.new || exit 1
LC_ALL=C sort -u .ocw-sync/synced.new >.ocw-sync/new.sorted
if [ ! -f .ocw-sync/synced.txt ]; then
  mv .ocw-sync/synced.new .ocw-sync/synced.txt; echo "@@ocw-stale first"
  for d in @DIRS@; do
    if [ -d "$d" ] && [ ! -L "$d" ]; then find "$d" \( -name target -o -name node_modules -o -name .git \) -prune -o \( -type f -o -type l \) -print; fi
  done | LC_ALL=C sort -u | LC_ALL=C comm -23 - .ocw-sync/new.sorted | while IFS= read -r p; do
    if ocw_owned "$p"; then echo "@@ocw-found $p"; fi
  done
  rm -f .ocw-sync/new.sorted; exit 0
fi
LC_ALL=C sort -u .ocw-sync/synced.txt | LC_ALL=C comm -23 - .ocw-sync/new.sorted >.ocw-sync/stale
ocw_rm .ocw-sync/stale
mv .ocw-sync/synced.new .ocw-sync/synced.txt; rm -f .ocw-sync/new.sorted .ocw-sync/stale
echo "@@ocw-stale removed $n refused $bad:$names"
EOF
stale_script() { local s=${stale_sh//@DIRS@/$sweep_dirs}; printf '%s' "${s//@SKIP@/$sweep_skip}"; }

# `stale_report OUTPUT`: a line on stderr for the machine's report
# ("@@ocw-stale …" from stale_sh, "@@ocw-sync removed|first …" from the
# Windows side, "swept" from the first sync's sweep); nothing when nothing
# was deleted.
stale_report() {
  local l n bad names what="stale file(s) there (removed or moved away here)"
  l=$(printf '%s\n' "$1" | tr -d '\r' | grep -m1 -E '^@@ocw-(stale|sync) (first|removed|swept)' || true)
  case "$l" in
    *" first")
      echo "remote.sh: first sync of this checkout with a file list (.ocw-sync/): its source directories are checked for files of an older tree" >&2 ;;
    *" removed "* | *" swept "*)
      case "$l" in *" swept "*) what="file(s) there that are not in this tree (first sync: left from an older tree)" ;; esac
      l=${l#@@ocw-* }; l=${l#* }; n=${l%% *}; l=${l#* refused }; bad=${l%%:*}; names=${l#*:}
      if [ "${n:-0}" != 0 ]; then
        echo "remote.sh: deleted $n $what:$names$([ "$n" -gt 5 ] && echo ' …')" >&2
      fi
      if [ "${bad:-0}" != 0 ]; then
        echo "remote.sh: refused $bad stale path(s) leading out of the checkout (absolute, .., symlinked directory)" >&2
      fi ;;
  esac
  return 0
}

# `sweep_candidates FOUND`: the paths of FOUND (files in the machine's
# source directories that are not in the snapshot) the first sync deletes
# there: not in the snapshot's list, inside sweep_dirs, no sweep_skip
# component, not ignored by git here, and by the path rules of stale_paths
# (refused ones dropped). None (and a line on stderr) when there are more
# than sweep_max.
sweep_candidates() {
  local c k
  c=$(stale_paths "$1" "$snap_dir/list" | while IFS= read -r p; do
    case "$p" in '!'*) continue ;; esac
    ok=0
    for d in $sweep_dirs; do case "$p" in "$d"/*) ok=1 ;; esac; done
    for s in $sweep_skip; do case "/$p/" in */"$s"/*) ok=0 ;; esac; done
    if [ $ok = 1 ]; then printf '%s\n' "$p"; fi
  done)
  [ -n "$c" ] || return 0
  c=$(printf '%s\n' "$c" | grep -vxF -f <(printf '%s\n' "$c" | git check-ignore --no-index --stdin || true) || true)
  [ -n "$c" ] || return 0
  k=$(printf '%s\n' "$c" | wc -l | tr -d ' ')
  if [ "$k" -gt "$sweep_max" ]; then
    echo "remote.sh: first sync: $k files there are not in this tree – more than $sweep_max, so none deleted (the right checkout?)" >&2
    return 0
  fi
  printf '%s\n' "$c"
}

sync_tree() {
  if [ "$os" = windows ]; then
    sync_tree_windows
    return
  fi
  local out stale_cmd="sh -c '$(stale_script)' ocw-stale $repo"
  if [ "${OCW_SEED:-0}" = 1 ]; then
    out=$("${SSH[@]}" "$target" "$tasks_sh ${seed_sh//$'\n'/ } mkdir -p $repo && ocw_seed $main_repo $repo && $stale_cmd" <"$snap_dir/present") || return 1
  else
    out=$("${SSH[@]}" "$target" "mkdir -p $repo && $stale_cmd" <"$snap_dir/present") || return 1
  fi
  stale_report "$out"
  # The first sync's sweep (see sweep_dirs): before the copy.
  if [ "${OCW_FIRST_SWEEP:-1}" != 0 ] && printf '%s\n' "$out" | grep -qx '@@ocw-stale first'; then
    printf '%s\n' "$out" | sed -n 's/^@@ocw-found //p' >"$snap_dir/found"
    sweep_candidates "$snap_dir/found" >"$snap_dir/sweep"
    if [ -s "$snap_dir/sweep" ]; then
      out=$("${SSH[@]}" "$target" "$stale_cmd sweep" <"$snap_dir/sweep") || return 1
      stale_report "$out"
    fi
  fi
  if [ "$os" = macos ]; then
    # macOS ships openrsync, which lacks --delete-missing-args: send only the
    # files that exist and delete tracked files removed here with rm.
    local missing=() f
    while IFS= read -r f; do [ -e "$snap_dir/tree/$f" ] || missing+=("'${f//\'/\'\\\'\'}'"); done <"$snap_dir/list"
    if [ ${#missing[@]} -gt 0 ]; then
      "${SSH[@]}" "$target" "cd $repo && rm -f ${missing[*]}"
    fi
    (cd "$snap_dir/tree" && rsync "${rsync_sync_opts[@]}" --files-from="$snap_dir/present" -e "${SSH[*]}" ./ "$target:$repo/")
    return
  fi
  (cd "$snap_dir/tree" && rsync "${rsync_sync_opts[@]}" --delete-missing-args --files-from="$snap_dir/list" \
    -e "${SSH[*]}" ./ "$target:$repo/")
}

# A PowerShell script as an encoded command (no quoting issues).
ps_encoded() { printf 'powershell -NoProfile -NonInteractive -EncodedCommand %s' "$(printf '%s' "$1" | iconv -f utf-8 -t utf-16le | base64 -w0)"; }

# Windows sync state: $repo\.ocw-sync\manifest.tsv holds a header naming the
# checkout ("# ocw-sync v2<TAB>REPO") and, per file sent, its SHA-1 and the
# size and mtime (ticks) it got there. This prints "sha<TAB>path" for the
# entries whose file still exists there, unchanged, then "@@prev-list" and
# "@@prev<TAB>path" for every entry (the previous sync's files, for the
# stale files, see stale_sh); a manifest without that header (another
# checkout's, or the format before v2.94) counts as none (no @@prev-list).
read -r -d '' win_manifest_ps <<'EOF' || true
$r = @REPO@; $m = Join-Path $r '.ocw-sync\manifest.tsv'
if (Test-Path -LiteralPath $m) {
  $ls = [IO.File]::ReadAllLines($m)
  if ($ls.Count -gt 0 -and $ls[0] -eq ('# ocw-sync v2' + [char]9 + $r)) {
    $prev = New-Object Collections.Generic.List[string]
    for ($i = 1; $i -lt $ls.Count; $i++) {
      $p = $ls[$i].Split([char]9, 4); if ($p.Count -lt 4) { continue }
      $prev.Add($p[3])
      $fi = New-Object IO.FileInfo (Join-Path $r $p[3])
      if ($fi.Exists -and $fi.Length -eq [int64]$p[1] -and $fi.LastWriteTimeUtc.Ticks -eq [int64]$p[2]) { [Console]::Out.WriteLine($p[0] + [char]9 + $p[3]) }
    }
    [Console]::Out.WriteLine('@@prev-list'); foreach ($p in $prev) { [Console]::Out.WriteLine('@@prev' + [char]9 + $p) }
  }
}
EOF
# Deleting files there (Windows): the paths (relative, one per line) of
# files deleted here and of stale files (see stale_sh) replace @PATHS@ in a
# literal here-string. Only files (no directories) inside the checkout, not
# reached through a junction or symlinked directory; directories left empty
# are removed up to the checkout. Prints "@@ocw-sync removed N refused M:
# FIRST-NAMES" (N counts the stale files only, @STALE@ of them come first).
read -r -d '' win_remove_ps <<'EOF' || true
$ProgressPreference = 'SilentlyContinue'; $r = @REPO@; $root = [IO.Path]::GetFullPath($r).TrimEnd('\') + '\'; $ns = @STALE@; $n = 0; $bad = 0; $i = 0; $names = ''
$ps = @'
@PATHS@
'@ -split "`n"
foreach ($p in $ps) {
  $p = $p.TrimEnd("`r"); if (-not $p) { continue }; $i++
  $f = [IO.Path]::GetFullPath((Join-Path $r $p))
  if (-not $f.StartsWith($root, [StringComparison]::OrdinalIgnoreCase)) { $bad++; continue }
  if (-not (Test-Path -LiteralPath $f -PathType Leaf)) { continue }
  $d = Split-Path -Parent $f; $ok = $true
  for ($q = $d; $q.Length -ge $root.Length; $q = Split-Path -Parent $q) { if ((Get-Item -LiteralPath $q -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { $ok = $false; break } }
  if (-not $ok) { $bad++; continue }
  Remove-Item -Force -LiteralPath $f -ErrorAction SilentlyContinue; if (Test-Path -LiteralPath $f) { continue }
  if ($i -le $ns) { $n++; if ($n -le 5) { $names += ' ' + $p } }
  for ($q = $d; $q.Length -ge $root.Length; $q = Split-Path -Parent $q) { if (@(Get-ChildItem -LiteralPath $q -Force).Count -gt 0) { break }; Remove-Item -Force -LiteralPath $q }
}
[Console]::Out.WriteLine('@@ocw-sync removed ' + $n + ' refused ' + $bad + ':' + $names)
EOF
# The first sync's sweep on Windows (see sweep_dirs): prints "@@found<TAB>
# PATH" (forward slashes) for every file under the checkout's sweep_dirs
# (@DIRS@: 'apps','crates',…), not descending into junctions or symlinked
# directories, skipping the names of sweep_skip (@SKIP@); this side filters
# them (sweep_candidates) and deletes them with win_remove_ps.
read -r -d '' win_list_ps <<'EOF' || true
$r = @REPO@; $root = [IO.Path]::GetFullPath($r).TrimEnd('\') + '\'; $skip = @(@SKIP@); $rp = [IO.FileAttributes]::ReparsePoint
function L($d) {
  foreach ($e in [IO.Directory]::EnumerateFileSystemEntries($d)) {
    if ($skip -contains [IO.Path]::GetFileName($e)) { continue }
    $a = [IO.File]::GetAttributes($e)
    if ($a -band [IO.FileAttributes]::Directory) { if (-not ($a -band $rp)) { L $e } } else { [Console]::Out.WriteLine('@@found' + [char]9 + $e.Substring($root.Length).Replace('\', '/')) }
  }
}
foreach ($d in @(@DIRS@)) { $p = Join-Path $root $d; if ([IO.Directory]::Exists($p) -and -not ([IO.File]::GetAttributes($p) -band $rp)) { L $p } }
EOF
win_list_script() {
  local s=${win_list_ps//@REPO@/"$(psq "$repo")"} d k="" v=""
  for d in $sweep_dirs; do k+="${k:+,}'$d'"; done
  for d in $sweep_skip; do v+="${v:+,}'$d'"; done
  s=${s//@DIRS@/$k}; printf '%s' "${s//@SKIP@/$v}"
}
# `stale_paths PREV NEW`: the paths of PREV that are not in NEW and may be
# deleted there (the rules of stale_sh; Windows also refuses drive letters,
# backslashes and a leading '@ that would end the here-string). Prints
# "!REFUSED" lines for refused ones.
stale_paths() {
  LC_ALL=C comm -23 <(LC_ALL=C sort -u "$1") <(LC_ALL=C sort -u "$2") | while IFS= read -r p; do
    case "$p" in
      ""|/*|[A-Za-z]:*|*\\*|"'@"*|..|../*|*/..|*/../*) printf '!%s\n' "$p" ;;
      config|config/*|target|target/*|data|data/*|test-output|test-output/*|.git|.git/*|.ocw-sync|.ocw-sync/*) ;;
      *) printf '%s\n' "$p" ;;
    esac
  done
}
# After a successful extraction: the new manifest from .ocw-sync\incoming.tsv
# (sha<TAB>path of every file of the snapshot) and the files' size and mtime
# there now. Files of the snapshot that are not there are left out and
# reported ("@@ocw-sync missing N: ..."); sync_tree_windows then sends the
# whole tree once.
read -r -d '' win_manifest_write_ps <<'EOF' || true
$r = @REPO@; $d = Join-Path $r '.ocw-sync'; $in = Join-Path $d 'incoming.tsv'
if (-not (Test-Path -LiteralPath $in)) { [Console]::Out.WriteLine('@@ocw-sync tar failed: no incoming.tsv'); exit 1 }
$sb = New-Object Text.StringBuilder; [void]$sb.Append('# ocw-sync v2' + [char]9 + $r + [char]10)
$miss = New-Object Collections.Generic.List[string]
foreach ($l in [IO.File]::ReadAllLines($in)) {
  $p = $l.Split([char]9, 2); if ($p.Count -lt 2) { continue }
  $fi = New-Object IO.FileInfo (Join-Path $r $p[1])
  if ($fi.Exists) { [void]$sb.Append($p[0] + [char]9 + $fi.Length + [char]9 + $fi.LastWriteTimeUtc.Ticks + [char]9 + $p[1] + [char]10) } else { $miss.Add($p[1]) }
}
[IO.File]::WriteAllText((Join-Path $d 'manifest.tsv'), $sb.ToString()); Remove-Item -LiteralPath $in
if ($miss.Count -gt 0) { [Console]::Out.WriteLine('@@ocw-sync missing ' + $miss.Count + ': ' + (@($miss | Select-Object -First 5) -join ' ')) }
EOF

# The files of the snapshot whose content is not (known to be) on the
# machine: `win_changed VALID HASHES` prints the paths of the HASHES lines
# (sha<TAB>path) that are not in VALID (the same format, from the machine).
# VALID is read with getline: the `NR == FNR` idiom took HASHES for VALID
# when VALID was empty (a new checkout), so nothing was sent (v2.94).
win_changed() { awk -F '\t' -v vf="$1" 'BEGIN { while ((getline l < vf) > 0) v[l] = 1; close(vf) } !($0 in v) { print $2 }' "$2"; }

# `win_send LIST`: sends the snapshot's files in LIST as a tar stream and
# writes the manifest there – only if tar.exe succeeded (else incoming.tsv
# is removed and the manifest stays as it was). Prints the machine's
# "@@ocw-sync ..." report lines; fails when the extraction failed.
win_send() {
  local out rc=0
  out=$( (cd "$snap_dir/tree" && tar -cf - -T "$1") |
    "${SSH[@]}" "$target" "tar -xmf - -C $(psq "$repo"); if (\$LASTEXITCODE -ne 0) { '@@ocw-sync tar failed: exit ' + \$LASTEXITCODE; Remove-Item -Force -ErrorAction SilentlyContinue -LiteralPath (Join-Path $(psq "$repo") '.ocw-sync\\incoming.tsv'); exit 1 }; $(ps_encoded "${win_manifest_write_ps//@REPO@/"$(psq "$repo")"}")" |
    tr -d '\r') || rc=$?
  printf '%s\n' "$out" | grep '^@@ocw-sync' || true
  case "$out" in *"@@ocw-sync tar failed"*) return 1 ;; esac
  return "$rc"
}

# Windows has no rsync; its built-in tar.exe unpacks a tar stream. Only
# files whose content differs from what the manifest says is there (same
# size and mtime, the file still existing) are sent, and unpacked with -m
# (mtime = now) for the same reason as rsync_sync_opts. The first sync into
# a checkout sends everything (it has no manifest yet). Files deleted here
# are removed there with Remove-Item. Safety net (v2.94): when files of the
# snapshot (e.g. Cargo.toml, rust-toolchain.toml) are missing there after
# the sync, the whole tree is sent once more; still missing = failed sync.
sync_tree_windows() {
  "${SSH[@]}" "$target" "New-Item -ItemType Directory -Force -Path $(psq "$repo") | Out-Null" || return 1
  local f out ps bad=0 ns
  "${SSH[@]}" "$target" "$(ps_encoded "${win_manifest_ps//@REPO@/"$(psq "$repo")"}")" | tr -d '\r' >"$snap_dir/manifest" || : >"$snap_dir/manifest"
  grep -v '^@@prev' "$snap_dir/manifest" >"$snap_dir/valid" || true
  # The previous sync's files that are gone now (stale), then the files
  # deleted here (in the index, not in the tree), in one call.
  : >"$snap_dir/remove"
  if grep -qx '@@prev-list' "$snap_dir/manifest"; then
    grep '^@@prev	' "$snap_dir/manifest" | cut -f2- >"$snap_dir/prev" || true
    stale_paths "$snap_dir/prev" "$snap_dir/present" >"$snap_dir/stale"
    bad=$(grep -c '^!' "$snap_dir/stale" || true)
    grep -v '^!' "$snap_dir/stale" >"$snap_dir/remove" || true
  else
    stale_report "@@ocw-sync first"
    # The first sync's sweep (see sweep_dirs), in chunks of 100 like below.
    if [ "${OCW_FIRST_SWEEP:-1}" != 0 ]; then
      "${SSH[@]}" "$target" "$(ps_encoded "$(win_list_script)")" | tr -d '\r' | sed -n 's/^@@found	//p' >"$snap_dir/found" || : >"$snap_dir/found"
      sweep_candidates "$snap_dir/found" >"$snap_dir/sweep"
      local sa=0 st
      st=$(wc -l <"$snap_dir/sweep")
      while [ "$sa" -lt "$st" ]; do
        ps=${win_remove_ps//@REPO@/"$(psq "$repo")"}; ps=${ps//@STALE@/100}
        out=$("${SSH[@]}" "$target" "$(ps_encoded "${ps//@PATHS@/"$(tail -n +$((sa + 1)) "$snap_dir/sweep" | head -n 100)"}")" | tr -d '\r') || true
        stale_report "${out//@@ocw-sync removed/@@ocw-sync swept}"
        sa=$((sa + 100))
      done
    fi
  fi
  ns=$(wc -l <"$snap_dir/remove")
  while IFS= read -r f; do
    [ -e "$snap_dir/tree/$f" ] || case "$f" in *\\*|"'@"*|..|../*|*/..|*/../*) ;; *) printf '%s\n' "$f" ;; esac
  done <"$snap_dir/list" >>"$snap_dir/remove"
  # In chunks of 100 paths (the Windows command line holds 32767 characters).
  local at=0 total k
  total=$(wc -l <"$snap_dir/remove")
  while [ "$at" -lt "$total" ]; do
    k=$((ns - at)); [ "$k" -lt 0 ] && k=0; [ "$k" -gt 100 ] && k=100
    ps=${win_remove_ps//@REPO@/"$(psq "$repo")"}; ps=${ps//@STALE@/$k}
    out=$("${SSH[@]}" "$target" "$(ps_encoded "${ps//@PATHS@/"$(tail -n +$((at + 1)) "$snap_dir/remove" | head -n 100)"}")" | tr -d '\r') || true
    stale_report "$out"
    at=$((at + 100))
  done
  [ "$bad" = 0 ] || echo "remote.sh: refused $bad stale path(s) leading out of the checkout (absolute, .., drive letter)" >&2
  (cd "$snap_dir/tree" && tr '\n' '\0' <"$snap_dir/present" | xargs -0 -r sha1sum) |
    sed 's/^\([0-9a-f]*\) [ *]/\1\t/' >"$snap_dir/hashes"
  mkdir -p "$snap_dir/tree/.ocw-sync"
  cp "$snap_dir/hashes" "$snap_dir/tree/.ocw-sync/incoming.tsv"
  { win_changed "$snap_dir/valid" "$snap_dir/hashes"; echo .ocw-sync/incoming.tsv; } >"$snap_dir/send"
  echo "remote.sh: sending $(($(wc -l <"$snap_dir/send") - 1)) changed of $(wc -l <"$snap_dir/present") files" >&2
  out=$(win_send "$snap_dir/send") || { echo "remote.sh: unpacking the tree there failed${out:+ ($out)}; manifest not updated" >&2; return 1; }
  case "$out" in
    *"@@ocw-sync missing"*)
      echo "remote.sh: ${out#*@@ocw-sync } after the sync: sending the whole tree" >&2
      { cat "$snap_dir/present"; echo .ocw-sync/incoming.tsv; } >"$snap_dir/send"
      out=$(win_send "$snap_dir/send") || { echo "remote.sh: unpacking the tree there failed${out:+ ($out)}" >&2; return 1; }
      case "$out" in *"@@ocw-sync missing"*) echo "remote.sh: still ${out#*@@ocw-sync } after a full send" >&2; return 1 ;; esac
      ;;
  esac
}

# Dev profile change (spec §11.2, v2.63): when the [profile.dev] /
# [profile.test] sections of Cargo.toml change, cargo builds everything anew
# and keeps the old artefacts next to the new ones; then target/debug is
# removed once, before the build. The hash of those sections is kept in
# .ocw-profile-hash next to target/. Not while another run of the same
# checkout is running; the first run only records the hash. OCW_PROFILE_SWEEP=0
# turns it off. Logged to the build log's janitor.jsonl.
profile_hash() {
  awk '/^\[/ { p = ($0 ~ /^\[profile\.(dev|test)[].]/) } p' "$snap_dir/tree/Cargo.toml" 2>/dev/null | cksum | awk '{ print $1 }'
}
profile_check() { # REMOTE_PID (of the run, its own marker is skipped)
  [ "${OCW_PROFILE_SWEEP:-1}" = 0 ] && return 0
  [ -f "$snap_dir/tree/Cargo.toml" ] || return 0
  local h out kb
  h=$(profile_hash)
  if [ "$os" = windows ]; then
    out=$("${SSH[@]}" "$target" "$(ps_encoded "\$ErrorActionPreference = 'SilentlyContinue'; Set-Location -LiteralPath $(psq "$repo"); \$h = '$h'; \$f = '.ocw-profile-hash'; \$old = if (Test-Path -LiteralPath \$f) { ([IO.File]::ReadAllText(\$f)).Trim() } else { '' }; if (\$old -eq \$h) { exit 0 }; if (\$old -and (Test-Path -LiteralPath 'target\\debug')) { \$busy = @(Get-ChildItem -LiteralPath (Join-Path \$env:TEMP 'ocw-tasks') -Filter '*.json' | Where-Object { \$_.BaseName -notlike '$1-*' -and (Get-Process -Id (\$_.BaseName -split '-')[0]) -and ((Get-Content -Raw -LiteralPath \$_.FullName) -match ('\"checkout\":\"' + $(psq "$checkout_dir") + '\"')) -and ((Get-Content -Raw -LiteralPath \$_.FullName) -match '\"state\":\"running\"') }); if (\$busy.Count) { '@@profile busy'; exit 0 }; \$kb = [int64](((Get-ChildItem -LiteralPath 'target\\debug' -Recurse -File -Force | Measure-Object Length -Sum).Sum) / 1KB); Rename-Item -LiteralPath 'target\\debug' -NewName ('debug.ocw-profile.' + \$PID); Remove-Item -Recurse -Force -LiteralPath ('target\\debug.ocw-profile.' + \$PID); '@@profile removed ' + \$kb }; [IO.File]::WriteAllText(\$f, \$h)")" </dev/null 2>/dev/null | tr -d '\r') || return 0
  else
    out=$("${SSH[@]}" "$target" "$tasks_sh cd $repo 2>/dev/null || exit 0; h=$h; old=\$(cat .ocw-profile-hash 2>/dev/null); [ \"\$old\" = \"\$h\" ] && exit 0; if [ -n \"\$old\" ] && [ -d target/debug ]; then for g in \$(ocw_tasks_ls); do ocw_own \$g || continue; q=\${g##*/}; q=\${q%%-*}; [ \"\$q\" = '$1' ] && continue; grep -q '\"checkout\":\"$checkout_dir\"' \$g && grep -q '\"state\":\"running\"' \$g && ps -p \$q >/dev/null 2>&1 && { echo '@@profile busy'; exit 0; }; done; kb=\$(du -sk target/debug | cut -f1); mv target/debug target/debug.ocw-profile.\$\$ && rm -rf target/debug.ocw-profile.\$\$ && echo \"@@profile removed \$kb\"; fi; echo \$h >.ocw-profile-hash" </dev/null 2>/dev/null) || return 0
  fi
  case "$out" in
    *"@@profile removed"*)
      kb=${out##*@@profile removed }; kb=${kb//[!0-9]/}
      echo "remote.sh: dev profile changed in Cargo.toml: removed target/debug ($((${kb:-0} / 1048576)) GB) before building" >&2
      janitor_log "$checkout_dir/target/debug" "${kb:-0}" "dev profile changed in Cargo.toml" ;;
    *"@@profile busy"*) echo "remote.sh: dev profile changed, but another run of this checkout is building: target/debug kept" >&2 ;;
  esac
}

# One line in the build log's janitor.jsonl (like the dashboard's janitor).
janitor_log() { # path kb reason
  [ "${OCW_BUILD_LOG:-1}" = 0 ] && return 0
  local d t
  d="$log_root/$(date +%Y-%m-%d)"
  mkdir -p "$d" 2>/dev/null || return 0
  t=$(date --iso-8601=seconds 2>/dev/null || date +%Y-%m-%dT%H:%M:%S%z)
  printf '{"action":"delete","bytes":%s,"kind":"profile","machine":%s,"mode":"on","path":%s,"reason":%s,"source":"remote.sh","time":%s}\n' \
    "$(($2 * 1024))" "$(json_str "$machine")" "$(json_str "$1")" "$(json_str "$3")" "$(json_str "$t")" >>"$d/janitor.jsonl"
}

# The sync handshake: `with_sync CMD...` runs CMD (the run's ssh) with its
# stdin from a FIFO. The remote side prints "@@ocw-sync PID" once it holds
# its build slot and waits for a line on stdin; sync_watch (reading CMD's
# stdout) then syncs the snapshot, checks the dev profile and answers "go"
# (or "fail"), and passes everything else through. stdin is closed after
# the answer, so the command itself reads EOF as before.
with_sync() {
  local fifo=$snap_dir/go rc
  rm -f "$fifo"
  mkfifo "$fifo"
  set +e
  "$@" <"$fifo" | sync_watch "$fifo"
  rc=${PIPESTATUS[0]}
  set -e
  rm -f "$fifo"
  return "$rc"
}
sync_watch() {
  local fifo=$1 line ok t0
  exec 3>"$fifo"
  while IFS= read -r line; do
    case "$line" in
      "@@ocw-sync"*)
        t0=$(date +%s.%N)
        ok=go
        sync_tree </dev/null >&2 || ok=fail
        if [ "$ok" = go ]; then profile_check "${line#@@ocw-sync }" </dev/null >&2 || true; fi
        LC_ALL=C awk -v a="$t0" -v b="$(date +%s.%N)" 'BEGIN { printf "%.1f", b - a }' >"$snap_dir/sync_s"
        printf '%s\n' "$ok" >&3
        exec 3>&-
        cat
        return 0
        ;;
      *) printf '%s\n' "$line" ;;
    esac
  done
  if [ -n "$line" ]; then printf '%s' "$line"; fi
  exec 3>&-
}

# Build slots: at most N commands run at once on a machine, because many
# parallel builds of the Bevy app (~4-5 GB each) run it out of memory.
# N = OCW_REMOTE_SLOTS, else the machine's `slots` in build-machines.toml
# (set in the build dashboard), else its `slots` in machines.toml (or
# [defaults] slots), else per OS: linux 2, windows 1, macos 1. 0 = no limit.
# A changed N applies to runs started afterwards: they try slots 1..N, while
# a running one keeps the slot it holds (also one above a lowered N; its
# lock file or directory just stays unused once it ends).
# A run that finds all slots taken marks itself "waiting" and polls every
# second, taking whichever slot frees first – in order of arrival: while an
# older run (by its task marker's start, then PID) is still waiting, a
# waiting run leaves the free slot to it (Linux/macOS; before v2.59 the
# first poll won, and a run could wait 20 min while later ones went
# ahead). Linux: flock on
# /tmp/ocw-build-slot-N.lock (shared by every account); macOS (no flock): atomic mkdir of
# /tmp/ocw-build-slot-N.d holding the owner's PID (taken over when that PID
# is gone); Windows: %TEMP%\ocw-tasks\slot-N.lock opened exclusively.
case "$os" in windows | macos) default_slots=1 ;; *) default_slots=2 ;; esac
uint_or_empty() { case "$1" in '' | *[!0-9]*) ;; *) printf '%s' "$1" ;; esac; }
over_slots=$(uint_or_empty "$(ofield slots)")
conf_slots=$(uint_or_empty "$(field slots)")
slots=$(uint_or_empty "${OCW_REMOTE_SLOTS:-}")
slots=${slots:-${over_slots:-${conf_slots:-$default_slots}}}
if [ "$deploy_role" = 1 ]; then slots=0; fi
slot_list=""
for ((i = 1; i <= slots; i++)); do slot_list+="$i "; done
checkout_dir=${repo##*[\\/]}

# The run class of CMD (see the top) when neither OCW_REMOTE_MERGE nor
# OCW_REMOTE_CLASS set it: long for the runs that keep a machine busy for a
# long time – frame-rate and soak tests, videos and captures, bisects,
# scene renders, the multiplayer and network-profile tests – else normal.
long_re='test-perf|test-web-perf|test-soak|perf-baseline|perf_baseline|test-video|--capture|bisect|render-scenes|render_scenes|test-multiplayer|test-net-profiles'
run_class_of() {
  [ -n "$run_class" ] && return 0
  if printf '%s' "$*" | grep -qE -- "$long_re"; then run_class=long; else run_class=normal; fi
}

# The memory rules of a run (see the top, *Memory guard*), in MB; -1 = the
# default from the machine's memory, worked out there.
mb_of() { # GB, 6.5, 6G or 500M -> MB; fails on anything else
  printf '%s\n' "$1" | LC_ALL=C awk '/^[0-9]+(\.[0-9]+)?[GgMm]?$/ { m = ($0 ~ /[Mm]$/) ? 1 : 1024; printf "%d", $0 * m; ok = 1 } END { exit !ok }'
}
world_re='world-builder|two-pass|worldgen|scripts/[a-z0-9-]*build-?[a-z0-9-]*\.sh'
# Commands made only of these never wait for memory. Anything not understood
# (a substitution, a script, another program) counts as heavy.
light_re='^(\[|:|awk|basename|cat|cd|chmod|cmp|cp|cut|date|df|diff|dirname|du|echo|exit|export|false|file|find|free|git|grep|head|hostname|id|ln|ls|md5sum|mkdir|mv|nproc|printf|ps|pwd|readlink|rm|sed|set|sha256sum|sleep|sort|stat|tail|test|touch|tr|true|uname|uniq|uptime|wc|which|cargo fmt|python3 scripts/spec_version\.py)( |$)'
is_light() {
  case "$*" in '' | *'`'* | *'$('* | *'<('* | *-exec* | *'<<'*) return 1 ;; esac
  ! printf '%s\n' "$*" | sed -E 's/[0-9]*>&[0-9]+//g; s/&&|\|\||[;|&]/\n/g' | sed -E 's/^[ \t({]+//; s/[ \t)}]+$//' | grep -v '^$' | grep -qvE "$light_re"
}
memory_rules() { # CMD...: sets mem_min mem_wait mem_swap mem_psi mem_max mem_swapmax mem_light
  local v k
  mem_light=0; mem_min=-1; mem_max=-1
  mem_wait=$(field mem_wait_max_min); mem_wait=${OCW_REMOTE_MEM_WAIT:-${mem_wait:-60}}
  mem_swap=$(field mem_swap_min_pct); mem_swap=${mem_swap:-10}
  mem_psi=$(field mem_pressure_max); mem_psi=${mem_psi:-10}
  for k in "$mem_wait" "$mem_swap" "$mem_psi"; do
    case "$k" in '' | *[!0-9]*) echo "remote.sh: $machine: '$k' is not a whole number (mem_wait_max_min, mem_swap_min_pct, mem_pressure_max, OCW_REMOTE_MEM_WAIT)" >&2; exit 2 ;; esac
  done
  v=${OCW_REMOTE_MEM_MIN:-$(field mem_start_min_gb)}
  if [ -n "$v" ]; then mem_min=$(mb_of "$v") || { echo "remote.sh: $machine: '$v' is not a size in GB (mem_start_min_gb / OCW_REMOTE_MEM_MIN)" >&2; exit 2; }; fi
  if [ "$mem_min" = 0 ] || [ "${OCW_REMOTE_DEPLOY:-0}" = 1 ] || is_light "$@"; then mem_light=1; fi
  v=${OCW_REMOTE_MEM_MAX:-}
  if [ -z "$v" ]; then
    if printf '%s %s' "${OCW_REMOTE_LABEL:-}" "$*" | grep -qE -- "$world_re|world build"; then v=off; else v=$(field job_mem_max_gb); fi
  fi
  if [ "$v" = off ] || [ "$v" = 0 ]; then mem_max=off
  elif [ -n "$v" ]; then mem_max=$(mb_of "$v") || { echo "remote.sh: $machine: '$v' is not a size in GB or off (job_mem_max_gb / OCW_REMOTE_MEM_MAX)" >&2; exit 2; }; fi
  v=$(field job_swap_max_gb); mem_swapmax=$(mb_of "${v:-2}") || { echo "remote.sh: $machine: job_swap_max_gb '$v' is not a size in GB" >&2; exit 2; }
}

# The command for task markers: one line, at most 200 characters.
short_cmd() {
  local c
  c=$(printf '%s' "$*" | tr '\000-\037' ' ')
  [ ${#c} -gt 200 ] && c="${c:0:197}..."
  printf '%s' "$c"
}
# The task label (OCW_REMOTE_LABEL: what the job is, shown by the build
# dashboard instead of the command's start): one line, at most 120 characters.
task_label() {
  local c
  c=$(printf '%s' "${OCW_REMOTE_LABEL:-}" | tr '\000-\037' ' ')
  [ ${#c} -gt 120 ] && c="${c:0:117}..."
  printf '%s' "$c"
}
# A JSON string literal (input without control characters).
# (Replacements are quoted: bash 5.2's patsub_replacement treats & and \.)
json_str() { local b='\' q='"' s; s=${1//"$b"/"$b$b"}; printf '"%s"' "${s//"$q"/"$b$q"}"; }
# A POSIX shell single-quoted literal.
shq() { local q="'" r="'\\''"; printf "'%s'" "${1//"$q"/"$r"}"; }

# Prelude of a run on Linux/macOS (bash or zsh, joined into one line):
# `ocw_mark STATE [SLOT]` writes the task marker, the EXIT trap removes it
# (and frees a macOS slot dir, $ocw_ld), markers of dead PIDs are swept.
# POSIX sh only: the remote shell is bash on Linux, zsh on macOS.
read -r -d '' marker_sh <<'EOF' || true
ocw_d=$(ocw_tasks_dir); [ -n "$ocw_d" ] || { ocw_d=/dev/null/none; echo 'remote.sh: no folder for the task file can be used in /tmp on this machine: the dashboard does not see this run' >&2; };
ocw_t0=$(date +%s); ocw_f=$ocw_d/$$-$ocw_t0.json;
for g in $(ocw_tasks_ls); do ocw_own $g || continue; p=${g##*/}; ps -p ${p%%-*} >/dev/null 2>&1 || rm -f $g; done;
ocw_hold=; ocw_why=; ocw_mark() { rm -f $ocw_f.tmp 2>/dev/null; ( umask 022; set -o noclobber; printf '{"v":1,"pid":%s,"state":"%s","slot":%s,"start":%s,"since":%s,"hold":"%s","why":"%s",%s}\n' $$ $1 ${2:-null} $ocw_t0 $(date +%s) "$ocw_hold" "$ocw_why" "$ocw_meta" >$ocw_f.tmp ) 2>/dev/null && mv -f $ocw_f.tmp $ocw_f; };
ocw_ld=; trap 'rm -f $ocw_f $ocw_f.tmp; [ -n "$ocw_ld" ] && [ "$(cat $ocw_ld/pid 2>/dev/null)" = "$$" ] && rm -rf $ocw_ld; :' EXIT; trap 'exit 129' HUP; trap 'exit 130' INT; trap 'exit 143' TERM;
EOF

# A run on Windows (PowerShell, joined into one line): task marker, build
# slot (lock files opened with FileShare None, polled while all are taken),
# the command (@RUN@), marker removed in finally. Exit code: that of the last
# native program (cargo ...), else 1 if the last PowerShell command failed
# ($LASTEXITCODE alone gave 0 for a failed cmdlet such as Get-Item).
read -r -d '' marker_ps <<'EOF' || true
$ocwD = Join-Path $env:TEMP 'ocw-tasks'; [void](New-Item -ItemType Directory -Force -Path $ocwD);
$ocwT0 = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds(); $ocwF = Join-Path $ocwD ('' + $PID + '-' + $ocwT0 + '.json');
Get-ChildItem -LiteralPath $ocwD -Filter '*.json' | ForEach-Object { if (-not (Get-Process -Id ($_.BaseName -split '-')[0] -ErrorAction SilentlyContinue)) { Remove-Item -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue } };
function ocwMark($st, $sl) { $m = [ordered]@{ v = 1; pid = $PID; state = $st; slot = $sl; start = $ocwT0; since = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds(); slots = @SLOTS@; checkout = @CHECKOUT@; branch = @BRANCH@; command = @CMD@; label = @LABEL@; kind = @KIND@; os = 'windows' }; [IO.File]::WriteAllText($ocwF + '.tmp', ($m | ConvertTo-Json -Compress)); Move-Item -Force -LiteralPath ($ocwF + '.tmp') -Destination $ocwF };
$ocwRc = 0; $ocwLock = $null; $ocwSlot = $null; $ocwWarn = $false;
try {
if (@SLOTS@ -gt 0) { while (-not $ocwLock) { foreach ($s in 1..@SLOTS@) { try { $ocwLock = [IO.File]::Open((Join-Path $ocwD ('slot-' + $s + '.lock')), 'OpenOrCreate', 'ReadWrite', 'None'); $ocwSlot = $s; break } catch {} }; if (-not $ocwLock) { if (-not $ocwWarn) { ocwMark 'waiting' $null; [Console]::Error.WriteLine('remote.sh: waiting for a free build slot'); $ocwWarn = $true }; Start-Sleep -Milliseconds 1000 } }; if ($ocwWarn) { [Console]::Error.WriteLine('remote.sh: got build slot ' + $ocwSlot + ' after ' + ([DateTimeOffset]::UtcNow.ToUnixTimeSeconds() - $ocwT0) + ' s') } };
ocwMark 'running' $ocwSlot;
@SYNC@
if ($ocwGo -ne 'go') { [Console]::Error.WriteLine('remote.sh: tree sync failed'); $ocwRc = 1 } else {
@RUN@; $ocwRc = if ($null -ne $LASTEXITCODE) { $LASTEXITCODE } elseif ($ocwOk) { 0 } else { 1 } }
} finally { if ($ocwLock) { $ocwLock.Dispose() }; Remove-Item -Force -ErrorAction SilentlyContinue -LiteralPath $ocwF, ($ocwF + '.tmp') };
exit $ocwRc
EOF

# Linux: flock(1) on a lock file per slot, held on fd 9 by the run's shell
# (the kernel drops it when the shell dies). Opened for reading: the file may
# be another account's, and even one everybody may write to cannot be opened
# with `>` in /tmp then (fs.protected_regular). A new one is made without
# following anything (noclobber) and for every account. A lock that is a
# symlink, no plain file or not readable is said once and left out (ocw_take
# returns 2). The job runs in `{ CMD } 9>&-`,
# so it and the daemons it starts never inherit the lock: the slot is free
# when the job's shell ends, even if a daemon (adb server, Xvfb, ...) lives on.
read -r -d '' slot_take_flock <<'EOF' || true
ocw_bad=; ocw_take() { ocw_l=$ocw_tmp/ocw-build-slot-$1.lock;
[ -e $ocw_l ] || [ -L $ocw_l ] || ( umask 000; set -o noclobber; : >$ocw_l ) 2>/dev/null;
if [ -L $ocw_l ] || [ ! -f $ocw_l ] || [ ! -r $ocw_l ]; then case " $ocw_bad " in *" $1 "*) ;; *) ocw_bad="$ocw_bad $1"; echo "remote.sh: the lock file of build slot $1 on this machine cannot be used (a symlink, no plain file or not readable): slot left out" >&2 ;; esac; return 2; fi;
exec 9<$ocw_l && flock -n 9 && [ $ocw_l -ef /proc/self/fd/9 ] && [ ! -L $ocw_l ]; };
ocw_free() { exec 9>&-; };
EOF

# First come, first served: `ocw_older` is true while a live run that
# started earlier (or in the same second with a lower PID) is waiting – in
# the same queue: the merge slot's queue ("q":"merge", ocw_q=merge) and the
# normal slots' queue are separate, and a long run held back by a merge
# check ("hold":"merge") is in neither; a light run (ocw_light=1) does not
# wait behind one held for memory. Another account's run counts only if it
# could take the slot that is free here: its remote.sh shares lock files
# ("share":1) and it tries at least as many slots. `ocw_mbusy` is true while a live
# run of kind merge (running or waiting) has a marker on the machine.
read -r -d '' slot_fifo <<'EOF' || true
ocw_older() { for g in $(ocw_tasks_ls); do [ "${g##*/}" = "${ocw_f##*/}" ] && continue;
grep -q '"state":"waiting"' $g 2>/dev/null || continue;
grep -q '"hold":"merge"' $g 2>/dev/null && continue;
[ "${ocw_light:-0}" = 1 ] && grep -q '"hold":"memory"' $g 2>/dev/null && continue;
if grep -q '"q":"merge"' $g 2>/dev/null; then [ "${ocw_q:-}" = merge ] || continue; else [ "${ocw_q:-}" = merge ] && continue; fi;
if ! ocw_own $g; then grep -q '"share":1[,}]' $g 2>/dev/null || continue;
if [ "${ocw_q:-}" != merge ]; then ocw_gn=$(sed -n 's/.*"slots":\([0-9]*\).*/\1/p' $g); [ "${ocw_gn:-0}" -ge "${ocw_ns:-0}" ] || continue; fi; fi;
ocw_gs=$(sed -n 's/.*"start":\([0-9]*\).*/\1/p' $g); ocw_gp=${g##*/}; ocw_gp=${ocw_gp%%-*}; [ -n "$ocw_gs" ] || continue;
if [ $ocw_gs -lt $ocw_t0 ] || { [ $ocw_gs -eq $ocw_t0 ] && [ $ocw_gp -lt $$ ]; }; then ps -p $ocw_gp >/dev/null 2>&1 && return 0; fi;
done; return 1; };
ocw_mbusy() { for g in $(ocw_tasks_ls); do [ "${g##*/}" = "${ocw_f##*/}" ] && continue;
grep -q '"kind":"merge"' $g 2>/dev/null || continue; ocw_gp=${g##*/}; ps -p ${ocw_gp%%-*} >/dev/null 2>&1 && return 0;
done; return 1; };
EOF

# The start condition: `ocw_mem` is true while the machine has room for one
# more run (see the top, *Memory guard*); else the reason is in ocw_why.
# The same rule as scripts/mem_room.py (pick-machine.sh), tested against it.
# No /proc/meminfo (macOS): always room.
read -r -d '' mem_sh <<'EOF' || true
ocw_mem() { ocw_why=; [ "${ocw_light:-0}" = 1 ] && return 0; [ -r ${ocw_proc:=/proc}/meminfo ] || return 0;
ocw_new=0; ocw_now=$(date +%s); for g in $(ocw_tasks_ls); do [ "${g##*/}" = "${ocw_f##*/}" ] && continue;
grep -q '"state":"running"' $g 2>/dev/null || continue; grep -q '"light":1' $g 2>/dev/null && continue;
ocw_gs=$(sed -n 's/.*"since":\([0-9]*\).*/\1/p' $g); [ -n "$ocw_gs" ] && [ $((ocw_now - ocw_gs)) -lt 60 ] || continue;
ocw_gp=${g##*/}; ps -p ${ocw_gp%%-*} >/dev/null 2>&1 && ocw_new=$((ocw_new + 1)); done;
ocw_why=$(cat $ocw_proc/meminfo $ocw_proc/pressure/memory 2>/dev/null | LC_ALL=C awk -v min=$ocw_mmin -v sp=$ocw_msp -v pm=$ocw_mpm -v new=$ocw_new '
$1 == "MemTotal:" { t = $2 / 1024 } $1 == "MemAvailable:" { a = $2 / 1024; ok = 1 } $1 == "SwapTotal:" { st = $2 / 1024 } $1 == "SwapFree:" { sf = $2 / 1024 }
$1 == "full" { split($2, f, "="); psi = f[2] + 0 }
END { if (!ok || !t) exit; if (min < 0) { min = t / 5; if (min < 2048) min = 2048; if (min > 8192) min = 8192 }; need = min; why = "";
if (st >= 1024 && sf < st * sp / 100) { need = min * 1.5; why = ", the swap is full" }; if (new > 0) { need += min * new; why = why ", " new " other just started" };
if (a < need) printf "%.1f GB of memory free, %.1f GB needed%s", a / 1024, need / 1024, why; else if (psi > pm) printf "memory pressure %.0f %%, at most %.0f %% allowed", psi, pm }');
[ -z "$ocw_why" ]; };
EOF

# `ocw_slot` tries all slots (@SLOTS@) until one is free and the machine has
# room, once a second (every 5 s while it is held for memory). A waiting run
# whose ssh session is gone (remote.sh ended; the shell's parent sshd ended)
# gives up instead of running later. A run that waited prints "remote.sh: got
# build slot N after S s" (the build log's wait_s). ocw_h says what holds the
# run back: merge (a long run, while a merge check is on the machine) or
# memory; it holds no slot meanwhile. The merge slot is recorded as slot null
# in the marker (kind merge says which). `any` as slot: no limit (slots = 0).
read -r -d '' slot_wait <<'EOF' || true
ocw_try() { ocw_short=; ocw_some=; for s in @SLOTS@; do if [ $s != any ]; then ocw_take $s; ocw_trc=$?; [ $ocw_trc = 2 ] || ocw_some=1; [ $ocw_trc = 0 ] || continue; fi;
if ocw_mem; then ocw_n=$s; return 0; fi; ocw_some=1; ocw_short=1; break; done; ocw_free;
[ -n "$ocw_some" ] || { echo 'remote.sh: gave up: no lock file of a build slot can be used on this machine. Nothing was run.' >&2; exit 75; }; return 1; };
ocw_hold_set() { ocw_h=$1; ocw_hold=$1; [ "$1" = memory ] || ocw_why=; ocw_mark waiting; };
ocw_slot() { ocw_w=; ocw_h=; ocw_pp=$PPID; ocw_n=; while :; do
if [ -n "${ocw_long:-}" ] && ocw_mbusy; then
if [ "$ocw_h" != merge ]; then ocw_w=1; ocw_hold_set merge; echo 'remote.sh: a merge check runs on this machine: this long job waits until it is over' >&2; fi;
else
if [ "$ocw_h" = merge ]; then ocw_hold_set ''; echo "remote.sh: the merge check is over after $(($(date +%s) - ocw_t0)) s" >&2; fi;
if [ -z "$ocw_w" ] || ! ocw_older; then
if ocw_try; then ocw_hold=; [ -n "$ocw_w" ] && echo "remote.sh: got build slot $ocw_n after $(($(date +%s) - ocw_t0)) s" >&2; return 0; fi;
if [ -n "$ocw_short" ]; then
if [ "$ocw_h" != memory ]; then ocw_w=1; ocw_ms=$(date +%s); echo "remote.sh: this machine is short of memory ($ocw_why): waiting until there is room, at most $ocw_mwait min" >&2; fi;
ocw_hold_set memory;
if [ $(($(date +%s) - ocw_ms)) -ge $((ocw_mwait * 60)) ]; then echo "remote.sh: gave up: still short of memory after $ocw_mwait min ($ocw_why). Nothing was run. Try another machine (scripts/pick-machine.sh) or later; OCW_REMOTE_MEM_WAIT=MINUTES waits longer, OCW_REMOTE_MEM_MIN=GB changes the limit" >&2; exit 75; fi;
elif [ "$ocw_h" = memory ]; then ocw_hold_set ''; fi; fi;
if [ -z "$ocw_w" ]; then ocw_w=1; ocw_mark waiting; echo 'remote.sh: waiting for a free build slot' >&2; fi; fi;
if [ "$ocw_h" = memory ]; then sleep ${ocw_mpoll:-5}; else sleep 1; fi; ps -p $ocw_pp >/dev/null 2>&1 || exit 129; done; };
EOF

# The run's watcher, `sh -c watch_sh ocw-watch RUN PARENT UNIT` beside the
# job (POSIX sh): once RUN (the run's shell) has lost
# its PARENT (the ssh session) it ends every process of the job – those in
# the scope UNIT, RUN's descendants and its process group (so also what a
# nested scope or a daemon took out of one of them) – with TERM, after 10 s
# KILL (also to those whose parent the TERM ended, which hang in no tree any
# more). RUN itself then ends as after any job (marker, slot). The compiler
# cache's server is everybody's: a detached sccache stays.
read -r -d '' watch_sh <<'EOF' || true
r=$1; pp=$2; u=$3
list() {
  c=
  if [ -n "$u" ]; then
    g=$(systemctl --user show -p ControlGroup --value "$u" 2>/dev/null)
    if [ -n "$g" ]; then c=$(cat "/sys/fs/cgroup$g/cgroup.procs" 2>/dev/null | tr '\n' ' '); fi
  fi
  ps -A -o pid= -o ppid= -o pgid= -o comm= | awk -v r="$r" -v w=$$ -v c="$c" '
    BEGIN { n = split(c, a, " "); for (i = 1; i <= n; i++) s[a[i]] = 1 }
    { p[$1] = $2; g[$1] = $3; m[$1] = $4 }
    END { for (i in p) { q = i; k = 0; while ((q in p) && q != r && q != w && k++ < 500) q = p[q]
      if (i == r || q == w) continue
      if (q == r || g[i] == r || ((i in s) && m[i] != "sccache")) print i } }'
}
while sleep "${OCW_WATCH_S:-5}"; do
  [ "$(ps -o ppid= -p "$r" 2>/dev/null | tr -d ' ')" = "$pp" ] && continue
  all=$(list); k=0
  for p in $all; do kill -TERM "$p" 2>/dev/null; done
  while [ $k -lt 10 ]; do
    sleep 1; k=$((k + 1)); all="$all $(list)"; n=0
    for p in $all; do kill -0 "$p" 2>/dev/null && n=1; done
    [ $n = 0 ] && exit 0
  done
  for p in $all; do kill -KILL "$p" 2>/dev/null; done
  exit 0
done
EOF

# `ocw_job` runs $ocw_cmd beside its watcher: on Linux as a bash of its own in
# the scope ocw-job-PID-START with the ceiling (off: only the scope), where
# user systemd answers; else plainly. In the foreground, so signals reach it
# as before (a background job would ignore INT). OOMPolicy=kill: passing the
# ceiling ends the whole job, not its biggest process only. sccache's server
# is started outside the scope, so it neither counts nor dies with a job.
# --expand-environment=no: a new systemd (262 on leela) else replaces every
# ${VAR} in the command before bash sees it (${PIPESTATUS[0]} became empty).
read -r -d '' job_sh <<'EOF' || true
ocw_job() { ocw_u=; ocw_pp=${ocw_pp:-$PPID}; ocw_mc=$ocw_mmax;
if [ "$ocw_os" = linux ]; then
[ -n "${RUSTC_WRAPPER:-}" ] && "$RUSTC_WRAPPER" --start-server </dev/null >/dev/null 2>&1 9>&-;
[ "$ocw_mc" = -1 ] && ocw_mc=$(awk '$1 == "MemTotal:" { printf "%d", $2 * 0.8 / 1024 }' /proc/meminfo);
[ "$ocw_mc" != off ] && [ $ocw_msw -gt $ocw_mc ] && ocw_msw=$ocw_mc;
if command -v systemd-run >/dev/null 2>&1 && systemd-run --user --scope --quiet --expand-environment=no -p OOMPolicy=kill -p MemoryMax=100M -- true </dev/null >/dev/null 2>&1 9>&-; then ocw_u=ocw-job-$$-$ocw_t0.scope;
elif [ "$ocw_mc" != off ]; then echo 'remote.sh: no user systemd on this machine: the job runs without a memory ceiling' >&2; fi; fi;
sh -c "$ocw_watch" ocw-watch $$ $ocw_pp "$ocw_u" </dev/null >/dev/null 2>&1 9>&- & ocw_wd=$!;
if [ -n "$ocw_u" ]; then
if [ "$ocw_mc" = off ]; then systemd-run --user --scope --quiet --expand-environment=no --unit=$ocw_u -- bash -c "$ocw_cmd" 9>&-;
else systemd-run --user --scope --quiet --expand-environment=no --unit=$ocw_u -p OOMPolicy=kill -p MemoryMax=${ocw_mc}M -p MemorySwapMax=${ocw_msw}M -- bash -c "$ocw_cmd" 9>&-; fi;
elif [ "$ocw_os" = linux ]; then bash -c "$ocw_cmd" 9>&-;
else ( eval "$ocw_cmd" ) 9>&-; fi; ocw_jrc=$?;
if [ "$(ps -o ppid= -p $$ | tr -d ' ')" != "$ocw_pp" ]; then exec >/dev/null 2>&1; wait $ocw_wd; exit 129; fi;
{ kill $ocw_wd; wait $ocw_wd; } 2>/dev/null;
if [ $ocw_jrc = 137 ] && [ -n "$ocw_u" ] && [ "$ocw_mc" != off ]; then for i in 1 2 3 4 5 6; do
if [ "$(systemctl --user show -p Result --value $ocw_u 2>/dev/null)" = oom-kill ]; then systemctl --user reset-failed $ocw_u 2>/dev/null;
echo "remote.sh: this job was ended for its memory: it passed its ceiling of $ocw_mc MB (and $ocw_msw MB of swap) on this machine. Only this job was stopped. OCW_REMOTE_MEM_MAX=GB (or off) changes the ceiling for one run" >&2; break; fi; sleep 0.5; done; fi;
return $ocw_jrc; };
EOF

# macOS has no flock(1): a slot is the directory /tmp/ocw-build-slot-N.d
# (mkdir is atomic) with the owner's PID in it. A slot whose owner is gone
# (killed run; or no PID written after a minute) is taken over under a
# second mkdir lock (N.d.take), re-checking that the PID is still the dead
# one; the EXIT trap removes the directory (also after INT/TERM/HUP).
read -r -d '' slot_take_macos <<'EOF' || true
ocw_take() { ocw_s=/tmp/ocw-build-slot-$1.d;
if mkdir $ocw_s 2>/dev/null; then echo $$ >$ocw_s/pid; ocw_ld=$ocw_s; return 0; fi;
ocw_p=$(cat $ocw_s/pid 2>/dev/null);
if [ -n "$ocw_p" ]; then ps -p $ocw_p >/dev/null 2>&1 && return 1;
else [ -n "$(find $ocw_s -maxdepth 0 -mmin +1 2>/dev/null)" ] || return 1; fi;
[ -n "$(find $ocw_s.take -maxdepth 0 -mmin +1 2>/dev/null)" ] && rmdir $ocw_s.take 2>/dev/null;
mkdir $ocw_s.take 2>/dev/null || return 1;
if [ -d $ocw_s ] && [ "$(cat $ocw_s/pid 2>/dev/null)" = "$ocw_p" ]; then echo $$ >$ocw_s/pid; ocw_ld=$ocw_s; rmdir $ocw_s.take; return 0; fi;
rmdir $ocw_s.take; return 1; };
ocw_free() { :; };
EOF

# Runs a command in PowerShell in the checkout: rustup's cargo first on PATH,
# fewer build jobs for branch checkouts.
run_windows() {
  local jobs_num jobs_ps="" ps run
  jobs_num=$(printf '%s' "$jobs_env" | grep -o '[0-9]*' || true)
  [ -n "$jobs_num" ] && jobs_ps="\$env:CARGO_BUILD_JOBS='$jobs_num'; "
  # sccache from %USERPROFILE%\.local\bin (make deps-sccache-windows).
  local sccache_ps=""
  if [ "${OCW_SCCACHE:-1}" != 0 ]; then
    sccache_ps="\$ocwSc = Join-Path \$env:USERPROFILE '.local\\bin\\sccache.exe'; if (Test-Path -LiteralPath \$ocwSc) { \$env:RUSTC_WRAPPER = \$ocwSc; \$env:SCCACHE_CACHE_SIZE = '${sccache_size:-30G}'; \$env:SCCACHE_CLIENT_SIDE = '1'; \$env:SCCACHE_BASEDIRS = (Get-Location).Path }; "
  fi
  # The command runs as a script block (dot-sourced): the wrapper is one
  # line, which a `#` comment in the command would otherwise cut off. It
  # records $? of its last statement in $ocwOk (for the exit code).
  # rustup's cargo: in CARGO_HOME when it was moved off C:
  # (scripts/windows-move-toolchain.ps1), else %USERPROFILE%\.cargo.
  run="Set-Location -LiteralPath $(psq "$repo"); New-Item -ItemType File -Force -Path '.ocw-last-run' | Out-Null; \$ocwCh = if (\$env:CARGO_HOME) { \$env:CARGO_HOME } else { Join-Path \$env:USERPROFILE '.cargo' }; \$env:Path = (Join-Path \$ocwCh 'bin') + ';' + \$env:Path;\$env:OCW_BUILD_ID='${build_id:-}'; ${jobs_ps}${incr_ps:-}${sccache_ps}${audio_ps}. ([scriptblock]::Create($(psq "$*") + [char]10 + '\$ocwOk = \$?'))"
  ps="$(prio_ps)${marker_ps//$'\n'/ }"
  ps=${ps//@CHECKOUT@/"$(psq "$checkout_dir")"}
  ps=${ps//@BRANCH@/"$(psq "$branch")"}
  ps=${ps//@CMD@/"$(psq "$(short_cmd "$@")")"}
  ps=${ps//@KIND@/"$(psq "$run_class")"}
  ps=${ps//@LABEL@/"$(psq "$(task_label)")"}
  ps=${ps//@SLOTS@/"$slots"}
  ps=${ps//@SYNC@/"${win_sync_ps:-\$ocwGo = 'go';}"}
  ps=${ps//@RUN@/"$run"}
  "${SSH[@]}" "$target" "$ps"
}

# Build log for the art project (OCW-ART's ART-PROJECT.md §2): every `run` is
# recorded in the main checkout's test-output/build-log/YYYY-MM-DD/ – one
# JSON line per run in runs.jsonl (machine, command, start, seconds, exit
# code; sync_s = the copy of the tree; from the output, by
# scripts/build_profile.py cargo-log: cargo_s = cargo's summed "Finished …
# in" times, cargo_builds, compiled = crates compiled or checked, wait_s =
# the build-slot wait; null where cargo ran with -q or its output was
# filtered) and the run's output in HHMMSS-MACHINE.log. Host, user and key
# paths are replaced by the machine name before the files are kept.
# OCW_BUILD_LOG=0 turns it off.
log_root="${other_tree:-$(dirname "$config_dir")}/test-output/build-log"
log_start() {
  [ "${OCW_BUILD_LOG:-1}" = 0 ] && return 0
  log_t0=$(date +%s.%N)
  log_iso=$(date --iso-8601=seconds 2>/dev/null || date +%Y-%m-%dT%H:%M:%S%z)
  log_dir="$log_root/$(date +%Y-%m-%d)"
  mkdir -p "$log_dir" 2>/dev/null || return 0
  log_file="$log_dir/$(date +%H%M%S)-$machine-$$.log"
  : >"$log_file"
}
log_end() {
  local rc=$1; shift
  [ "${OCW_BUILD_LOG:-1}" = 0 ] && return 0
  [ -n "${log_file:-}" ] || return 0
  local t1 secs extra=""
  t1=$(date +%s.%N)
  secs=$(awk -v a="$log_t0" -v b="$t1" 'BEGIN { printf "%.1f", b - a }')
  # Mask host, user@host and the key path (they never leave config/).
  if [ -s "$log_file" ]; then
    sed -i -e "s|$user@$host|$machine|g" -e "s|$host|$machine|g" -e "s|$key|<key>|g" "$log_file" 2>/dev/null || true
  fi
  # Cargo's own numbers from the output: {"cargo_s":…,…} without braces.
  extra=$(python3 "$ocw_root/scripts/build_profile.py" cargo-log "$log_file" 2>/dev/null | sed -n 's/^{\(.*\)}$/,\1/p' || true)
  # The run's profile (per-crate compile times, per-test times) from the
  # "@@ocw-profile" line: "timings" and "tests" (null where there is none).
  extra="$extra$(python3 "$ocw_root/scripts/build_profile.py" profile-log "$log_file" 2>/dev/null | sed -n 's/^{\(.*\)}$/,\1/p' || true)"
  # commit: the build id of the tree that ran (short commit, -dirty with
  # uncommitted changes), for the art journal's check results (§2.7).
  printf '{"start":%s,"seconds":%s,"machine":%s,"os":%s,"checkout":%s,"branch":%s,"commit":%s,"command":%s,"exit":%s,"log":%s,"sync_s":%s%s}\n' \
    "$(json_str "$log_iso")" "$secs" "$(json_str "$machine")" "$(json_str "$os")" \
    "$(json_str "$(basename "$PWD")")" "$(json_str "$branch")" \
    "$(json_str "${build_id:-$("$ocw_root/scripts/build-id.sh" "$PWD" 2>/dev/null)}")" "$(json_str "$(short_cmd "$@")")" \
    "$rc" "$(json_str "$(basename "$log_file")")" "${sync_s:-null}" "$extra" >>"$log_dir/runs.jsonl"
}

# Runs "$@" with its stdout and stderr also appended to the run's log file.
logged() {
  if [ -n "${log_file:-}" ] && [ "${OCW_BUILD_LOG:-1}" != 0 ]; then
    "$@" > >(tee -a "$log_file") 2> >(tee -a "$log_file" >&2)
  else
    "$@"
  fi
}

case "$action" in
  sync) refuse_disabled; snapshot_tree; sync_tree ;;
  enabled)
    if [ "$deploy_role" = 1 ]; then
      echo "$machine is a deploy server: never enabled for building or testing"
      exit 3
    fi
    if [ "$build_enabled" = false ]; then
      echo "$machine is disabled for building${build_reason:+ ($build_reason)}"
      exit 3
    fi
    echo "$machine is enabled for building" ;;
  slots) echo "$slots" ;;
  checkout) echo "$repo" ;;
  incremental) if [ "$incremental_off" = 1 ]; then echo "off (CARGO_INCREMENTAL=0)"; else echo "default"; fi ;;
  class) run_class_of "$@"; echo "$run_class" ;;
  memory)
    memory_rules "$@"
    if [ "$os" != linux ]; then echo "none (Linux only)"; exit 0; fi
    if [ "$mem_light" = 1 ]; then w="starts at once"
    else w="starts with $([ "$mem_min" = -1 ] && echo 'a fifth of the memory (2 to 8 GB)' || echo "$mem_min MB") free, pressure up to $mem_psi %, waits up to $mem_wait min"; fi
    echo "$w; ceiling $(case "$mem_max" in off) echo off ;; -1) echo "80 % of the memory, $mem_swapmax MB of swap" ;; *) echo "$mem_max MB, $mem_swapmax MB of swap" ;; esac)" ;;
  priority)
    # The build priority a `run` applies here, and how (see prio_wrap).
    prio_check
    how=$(prio_prefix)$(prio_ps)
    echo "$priority (source: $prio_source)${how:+: $how}" ;;
  run)
    refuse_disabled
    # A full disk refuses nothing for a machine named here: one warning line.
    PYTHONDONTWRITEBYTECODE=1 python3 "$ocw_root/scripts/disk_room.py" warn "$machine" || true
    run_class_of "$@"
    prio_check
    memory_rules "$@"
    log_start
    # The tree as it is now (see snapshot_tree); synced once the run has its
    # build slot (with_sync, sync_watch).
    snapshot_tree
    status=0
    # The remote copy has no .git: pass the commit for the build id
    # (apps/desktop/build.rs, scripts/build-id.sh).
    build_id=$("$ocw_root/scripts/build-id.sh" "$PWD")
    if [ "$os" = windows ]; then
      # The slot-time handshake on Windows is opt-in (OCW_WIN_HANDSHAKE=1):
      # in its first real runs (2026-11-13) the remote side stayed in
      # ReadLine after the sync, and Windows runs could not be tested
      # further. By default the snapshot is synced now, before the run waits
      # for its slot (the content/mtime fix applies either way).
      if [ "${OCW_WIN_HANDSHAKE:-0}" = 1 ]; then
        win_sync_ps="[Console]::Out.WriteLine('@@ocw-sync ' + \$PID); [Console]::Out.Flush(); \$ocwGo = [Console]::In.ReadLine();"
        logged with_sync run_windows "$@" || status=$?
        sync_s=$(cat "$snap_dir/sync_s" 2>/dev/null || true)
      else
        win_sync_ps="\$ocwGo = 'go';"
        sync_t0=$(date +%s.%N)
        logged sync_tree </dev/null || status=$?
        profile_check none </dev/null || true
        sync_s=$(LC_ALL=C awk -v a="$sync_t0" -v b="$(date +%s.%N)" 'BEGIN { printf "%.1f", b - a }')
        if [ "$status" = 0 ]; then logged run_windows "$@" </dev/null || status=$?; fi
      fi
      "${SSH[@]}" "$target" "tar -cf - -C $(psq "$repo") Cargo.lock" 2>/dev/null | tar -xf - 2>/dev/null || true
      log_end "$status" "$@"
      exit "$status"
    fi
    # A merge run on Linux takes the merge slot instead of a normal one (see
    # the top); a long run waits while a merge check is on the machine; with
    # slots = 0 (no limit) only the holds apply.
    slot_q=""; long_sh=""
    if [ "$run_class" = merge ] && [ "$os" = linux ]; then slot_list="merge"; slot_q=merge; fi
    if [ "$run_class" = long ]; then long_sh="ocw_long=1; "; fi
    # Shell functions, joined into one line: `ocw_take N` tries to take slot
    # N, `ocw_slot` waits for one (slot_wait).
    if [ "$os" = macos ]; then take=${slot_take_macos//$'\n'/ }; else take=${slot_take_flock//$'\n'/ }; fi
    waits=${slot_wait//@SLOTS@/${slot_list:-any}}
    slot_guard="$take ${slot_fifo//$'\n'/ } ${mem_sh//$'\n'/ } ${waits//$'\n'/ } ocw_q=$slot_q; ocw_ns=$slots; ocw_light=$mem_light; ocw_mmin=$mem_min; ocw_msp=$mem_swap; ocw_mpm=$mem_psi; ocw_mwait=$mem_wait; ${long_sh}ocw_slot; case \"\$ocw_n\" in merge | any) ocw_n=null ;; esac; "
    label_json=""; [ -n "$(task_label)" ] && label_json="\"label\":$(json_str "$(task_label)"),"
    meta="\"slots\":$slots,\"checkout\":$(json_str "$checkout_dir"),\"branch\":$(json_str "$branch"),\"command\":$(json_str "$(short_cmd "$@")"),${label_json}\"kind\":\"$run_class\",\"q\":\"$slot_q\",\"light\":$mem_light,\"share\":1,\"os\":\"$os\""
    marker="ocw_meta=$(shq "$meta"); $tasks_sh ${marker_sh//$'\n'/ } "
    # After the slot: the handshake (@@ocw-sync, see with_sync), then the
    # command; .ocw-last-run tells the janitor when the checkout was used.
    sync_sh="echo \"@@ocw-sync \$\$\"; read -r ocw_go; [ \"\$ocw_go\" = go ] || { echo 'remote.sh: tree sync failed' >&2; exit 1; }; "
    # The job: the command (its fd 9, the slot's lock, closed) and the run's
    # profile, run by ocw_job in its own scope beside the watcher.
    job_cmd="${prof_start_sh}( { $*
} 9>&- )${prof_end_sh}"
    job="ocw_os=$os; ocw_mmax=$mem_max; ocw_msw=$mem_swapmax; ocw_watch=$(shq "$watch_sh"); ocw_cmd=$(shq "$job_cmd"); ${job_sh//$'\n'/ } "
    # The whole remote script runs under the build priority (prio_wrap).
    remote_sh="${marker}${slot_guard}ocw_mark running \$ocw_n; ${sync_sh}${job}cd $repo && : >.ocw-last-run && . ~/.cargo/env && ${sccache_sh}${incr_sh}${tim_sh}${shim_sh}${audio_sh}export ${jobs_env:-OCW_REMOTE=1} OCW_BUILD_ID='$build_id' && ocw_job"
    # The ssh ends with this script, however it ends (see the top).
    ssh_guard=()
    if command -v setpriv >/dev/null 2>&1; then ssh_guard=(setpriv --pdeathsig TERM --); fi
    logged with_sync ${ssh_guard[@]+"${ssh_guard[@]}"} "${SSH[@]}" "$target" "$(prio_wrap "$remote_sh")" || status=$?
    sync_s=$(cat "$snap_dir/sync_s" 2>/dev/null || true)
    # Builds only happen remotely: bring back a Cargo.lock that cargo
    # updated there (new dependencies), so it can be committed.
    rsync -a -e "${SSH[*]}" "$target:$repo/Cargo.lock" ./Cargo.lock 2>/dev/null || true
    log_end "$status" "$@"
    exit "$status"
    ;;
  ssh) refuse_unset; "${SSH[@]}" "$target" "$@" ;;
  field) field "${1:?usage: remote.sh MACHINE field KEY}" ;;
  put)
    refuse_unset
    [ $# -ge 2 ] || { echo "usage: remote.sh MACHINE put LOCAL_FILE... REMOTE_DIR" >&2; exit 2; }
    dst=${*: -1}
    set -- "${@:1:$#-1}"
    # One tar stream (Windows has tar.exe but no rsync), files flat in dst.
    tar_args=()
    for f in "$@"; do
      [ -f "$f" ] || { echo "$f: no such file" >&2; exit 1; }
      tar_args+=(-C "$(cd "$(dirname "$f")" && pwd)" "$(basename "$f")")
    done
    if [ "$os" = windows ]; then
      tar -cf - "${tar_args[@]}" | "${SSH[@]}" "$target" \
        "\$d = Join-Path $(psq "$repo") $(psq "$dst"); New-Item -ItemType Directory -Force -Path \$d | Out-Null; tar -xf - -C \$d"
    else
      tar -cf - "${tar_args[@]}" | "${SSH[@]}" "$target" "mkdir -p $repo/$(shq "$dst") && tar -xf - -C $repo/$(shq "$dst")"
    fi
    ;;
  fetch)
    refuse_unset
    src=${1:?remote path}; dst=${2:?local dir}; shift 2
    mkdir -p "$dst"
    if [ "$os" = windows ]; then
      "${SSH[@]}" "$target" "tar -cf - -C $(psq "$repo") $(psq "$src")" | tar -xf - -C "$dst"
    else
      rsync -a "$@" -e "${SSH[*]}" "$target:$repo/$src" "$dst/"
    fi
    ;;
  *) echo "unknown action '$action'" >&2; exit 2 ;;
esac
