#!/usr/bin/env bash
# Screenshots of the OCW folder's pages (spec 3.2.4a) into
# test-output/ocw-home/: Settings -> Account -> Folders, the move question
# after choosing another folder, the first start's question. Every run uses
# a scratch home folder with made-up data – never the build account's own
# config, rides or activities. Linux (X11, Xvfb); run on a build machine:
#   scripts/remote.sh marge run 'scripts/ocw-home-shots.sh'
set -euo pipefail
cd "$(dirname "$0")/.."
out=test-output/ocw-home
mkdir -p "$out"
scratch=$(mktemp -d "${TMPDIR:-/tmp}/ocw-home-shots.XXXXXX")
trap 'rm -rf "$scratch"' EXIT
real_home=$HOME
# Cargo and rustup stay the build account's while HOME is a scratch folder.
export CARGO_HOME=${CARGO_HOME:-$real_home/.cargo}
export RUSTUP_HOME=${RUSTUP_HOME:-$real_home/.rustup}
export SCCACHE_DIR=${SCCACHE_DIR:-$real_home/.cache/sccache}
export PATH=$CARGO_HOME/bin:$PATH
export OCW_AUDIO=off
unset OCW_HOME OCW_CONFIG_DIR OCW_DATA_DIR OCW_ACTIVITIES_DIR
# These runs are about where the app finds its folders: a scratch HOME
# instead of folders of their own (scripts/lib-test-folders.sh).
export OCW_TEST_FOLDERS=home
drive=.claude/skills/run-ocw/drive.sh
commit=$(git rev-parse --short HEAD 2>/dev/null || echo unknown)

# Runs drive.sh with HOME and the XDG folders in `$1`.
shot() {
  local home=$1 name=$2
  shift 2
  mkdir -p "$home"
  HOME=$home XDG_CONFIG_HOME=$home/.config XDG_DATA_HOME=$home/.local/share \
    "$drive" shot "$out/$name.jpg" 8 -- --virtual --name "Bea Climber" "$@"
  echo "| $(date +%F) | $commit | $(hostname -s) | X11 | ocw-home | [$name.jpg]($name.jpg) | $*" >>"$out/index.md"
}

[ -f "$out/index.md" ] || printf '| date | commit | machine | window | run | file | app arguments |\n|---|---|---|---|---|---|---|\n' >"$out/index.md"

# Build once with the real home (the scratch runs then only start it).
cargo build -p ocw-desktop

# 1. A fresh OCW folder: Settings -> Account -> Folders.
h1=$scratch/fresh
mkdir -p "$h1/OCW/config"
shot "$h1" folders --cmd "menu folders"

# 2. Another folder chosen: "Move your data?".
shot "$h1" move-question --cmd "files.home \"$h1/Rides OCW\""

# 3. Data in the old places (made-up): the first start's question.
h3=$scratch/old
mkdir -p "$h3/.config/ocw" "$h3/.local/share/ocw/routes" \
  "$h3/Activities/OCW/2026-11-18 Puerto de la Cruz"
printf '[settings.audio]\nmaster = 40\n' >"$h3/.config/ocw/ocw.toml"
printf 'route' >"$h3/.local/share/ocw/routes/ada-loop.ocwroute"
printf 'FIT' >"$h3/Activities/OCW/2026-11-18 Puerto de la Cruz/OCW 2026-11-18 10-05 Puerto de la Cruz.fit"
shot "$h3" migrate-question --cmd "files.migrate ask"
# Nothing was moved by the screenshot.
test -f "$h3/.config/ocw/ocw.toml"
ls -la "$out"
