#!/usr/bin/env bash
# The macOS kiosk's deploy (spec 11.3 *Kiosks*): what `scripts/deploy-test.sh
# MACHINE` runs for a macOS machine (os = "macos" in config/machines.toml).
#
#   scripts/deploy-test.sh macos        (or scripts/deploy-test-macos.sh macos)
#
# On the machine, in the build account (the kiosk runs there, user
# 2026-12-19), through `scripts/remote.sh run` (its dashboard priority):
# 1. the app bundle at this checkout's commit (scripts/build-macos-app.sh:
#    Open Cycling World.app, ad-hoc signed, with the material library); with
#    voice (--features ocw-desktop/voice) when scripts/find-clang.sh finds a
#    working C++ compiler, else without it (said in the output);
# 2. a stage with the bundle, scripts/ocw-kiosk-macos.sh, scripts/kiosk-macos.env
#    and ocw-desktop.args (show mode, scripts/kiosk-show.args, and the show
#    rider's look `character --seeded N`, OCW_KIOSK_SHOW_RIDER, default 2);
# 3. `ocw-kiosk-macos.sh deploy`: copied into OCW_DEPLOY_DIR (default
#    ~/ocw-kiosk), checked (`--version`, the signature), then switched to
#    atomically; the previous build is kept (`ocw-kiosk-macos.sh rollback`).
# A running kiosk restarts the app on the new build. The deploy never starts
# a stopped kiosk: `ocw-kiosk-macos.sh install` does (printed at the end).
#
# Environment: OCW_DEPLOY_DIR, OCW_KIOSK_SHOW_RIDER, OCW_KIOSK_ARGS (replaces
# ocw-desktop.args), OCW_DEPLOY_VOICE (auto, 1 or 0; default auto),
# OCW_DEPLOY_DIRTY=1 (deploy uncommitted changes).
set -euo pipefail
cd "$(dirname "$0")/.."
machine=${1:?usage: deploy-test-macos.sh MACHINE}
if [ "${OCW_DEPLOY_DIRTY:-0}" != 1 ] && [ -n "$(git status --porcelain --untracked-files=no)" ]; then
  echo "deploy-test-macos.sh: uncommitted changes in tracked files – commit (and push) first, or OCW_DEPLOY_DIRTY=1:" >&2
  git status --short --untracked-files=no >&2
  exit 2
fi
version="$(scripts/build-id.sh) $(date '+%F %T')"
sha=$(git rev-parse --short HEAD)
show_rider=${OCW_KIOSK_SHOW_RIDER:-2}
case "$show_rider" in '' | *[!0-9]*) echo "OCW_KIOSK_SHOW_RIDER: a number" >&2; exit 2 ;; esac
voice=${OCW_DEPLOY_VOICE:-auto}
case "$voice" in auto | 0 | 1) ;; *) echo "OCW_DEPLOY_VOICE: auto, 1 or 0" >&2; exit 2 ;; esac
# shellcheck disable=SC2016 # expanded on the machine
dir_q=${OCW_DEPLOY_DIR:-'$HOME/ocw-kiosk'}
args_set=${OCW_KIOSK_ARGS+set}
args_b64=$(printf '%s' "${OCW_KIOSK_ARGS-}" | base64 -w0)

# One POSIX shell script on the machine (its login shell is zsh: run it
# under /bin/bash, sent as base64 in one line).
script=$(cat <<SH
set -euo pipefail
D="$dir_q"
voice=$voice
if [ "\$voice" = auto ]; then
  if scripts/find-clang.sh >/dev/null; then voice=1; else voice=0; fi
fi
if [ "\$voice" = 1 ]; then
  echo '== voice: on (scripts/find-clang.sh found a working C++ compiler)'
  OCW_SHA=$sha OCW_FEATURES=ocw-desktop/voice scripts/build-macos-app.sh target/macos-kiosk
else
  echo '== voice: OFF (scripts/find-clang.sh: no working C++ compiler - the Command Line Tools headers; see above)'
  OCW_SHA=$sha scripts/build-macos-app.sh target/macos-kiosk
fi
st=target/macos-kiosk/stage
rm -rf "\$st" && mkdir -p "\$st"
ditto "target/macos-kiosk/Open Cycling World.app" "\$st/Open Cycling World.app"
cp scripts/ocw-kiosk-macos.sh scripts/kiosk-macos.env "\$st/"
if [ '$args_set' = set ]; then
  echo '$args_b64' | base64 -D >"\$st/ocw-desktop.args"
else
  { echo '# Written by scripts/deploy-test-macos.sh: the kiosk show mode (scripts/kiosk-show.args)'
    grep -v '^#' scripts/kiosk-show.args
    echo '--cmd "character --seeded $show_rider"'; } >"\$st/ocw-desktop.args"
fi
echo "voice: \$([ "\$voice" = 1 ] && echo on || echo off)" >"\$st/voice.txt"
OCW_AUDIO=off OCW_KIOSK_DIR="\$D" /bin/bash scripts/ocw-kiosk-macos.sh deploy --stage "\$st" --version "$version"
echo "== voice: \$([ "\$voice" = 1 ] && echo on || echo off)"
echo "default arguments (\$D/ocw-desktop.args):"; grep -v '^#' "\$D/ocw-desktop.args" | sed 's/^/  /'
rm -rf "\$st"
SH
)
echo "== build and install on $machine (commit $sha)"
OCW_REMOTE_DEPLOY=1 scripts/remote.sh "$machine" run "echo $(printf '%s' "$script" | base64 -w0) | base64 -D | /bin/bash"
cat <<EOT
== installed in the build account's ~/ocw-kiosk on $machine
The kiosk (in the build account; a deploy never starts it):
  start:  scripts/remote.sh $machine ssh '~/ocw-kiosk/ocw-kiosk-macos.sh install'   (first time; later: start)
  stop:   scripts/remote.sh $machine ssh '~/ocw-kiosk/ocw-kiosk-macos.sh stop'
  status: scripts/remote.sh $machine ssh '~/ocw-kiosk/ocw-kiosk-macos.sh status'
EOT
