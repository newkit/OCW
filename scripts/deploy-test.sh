#!/usr/bin/env bash
# Builds the desktop app (release; also ocw-server, ocw-studio, world-builder,
# ocw-bot and ocw-portrait) on a test machine and deploys it to
# /var/tmp/ocw there, where ocw-kiosk.sh picks it up and restarts the app.
#
#   scripts/deploy-test.sh MACHINE      (machine from config/machines.toml)
#
# A Windows machine (os = "windows", e.g. Weela with the Meta Quest) gets
# the VR kiosk instead: scripts/deploy-test-windows.sh (a `--features vr`
# build, the OpenXR loader, the materials and the kiosk's world into
# %LOCALAPPDATA%\OCW\kiosk for scripts/ocw-kiosk.ps1; spec §14 Phase 11, 11I).
# A macOS machine (os = "macos", the Mac) gets scripts/deploy-test-macos.sh:
# the app bundle into the build account's ~/ocw-kiosk for
# scripts/ocw-kiosk-macos.sh (a LaunchAgent in that account; spec 11.3).
#
# The world packages built on the machine are installed too, all side by
# side in the install directory with their manifests and route files (the
# app joins neighbouring packages of one folder, and its world list shows
# them): data/pilot/liechtenstein.ocwpkg (scripts/build-liechtenstein.sh;
# built here if it is missing and the pilot data is there) and the Black
# Forest packages data/blackforest/blackforest*.ocwpkg
# (scripts/build-blackforest.sh, never built by a deploy: 10 minutes) and
# Tenerife, data/tenerife/tenerife.ocwpkg (scripts/build-tenerife.sh, not
# built by a deploy either) and Andorra, data/andorra/andorra.ocwpkg
# (scripts/build-andorra.sh, likewise). The data comes from the deploying checkout's
# data/ or OCW_WORLD_DATA.
# ocw-desktop.args beside the binary makes the app load the kiosk's world
# (`--world`, `--route`, see config/README.md).
# kiosk.env (from scripts/kiosk.env) holds the kiosk's settings: it joins the
# public game server, the deploy server (OCW_KIOSK_SERVER=remote, spec 11.5, 11.6 Q1); kiosk-local.env
# beside it (never written by a deploy) overrides them on one machine. A
# deploy never starts a stopped kiosk.
#
# The material library (scripts/fetch-materials.sh, spec §4.6) goes to
# /var/tmp/ocw/materials beside the binary, LiveKit's voice server
# (scripts/fetch-livekit-server.sh, spec §7.1.8) to /var/tmp/ocw/livekit-server.
#
# Environment:
#   OCW_DEPLOY_DIR   install directory on the machine (default /var/tmp/ocw)
#   OCW_DEPLOY_WORLD 0: no world packages; rebuild: build the Liechtenstein
#                    package again before installing (default: install what
#                    is built)
#   OCW_WORLD_DATA   folder with pilot/, blackforest/, tenerife/ and andorra/ on the machine
#                    (default: data/ of the deploying checkout)
#   OCW_KIOSK_WORLD  the kiosk's world: liechtenstein, blackforest (the
#                    north package if it is installed, else the south one),
#                    tenerife or andorra. Default: keep the world the kiosk has now (from
#                    its ocw-desktop.args), else liechtenstein.
#   OCW_KIOSK_ROUTE  its route (default: Liechtenstein: the package's first
#                    route; Black Forest north: "Baden-Baden - Mummelsee",
#                    south: "Freiburg - Schauinsland"; Tenerife: "Puerto de la
#                    Cruz - Teide"; Andorra: "Ordino - Arcalís")
#   OCW_KIOSK_SHOW_RIDER  the show rider's seeded look (`character --seeded N`,
#                    4S F5; default by world: Black Forest 0, Tenerife 1,
#                    Liechtenstein 2, Andorra 3 – 0/1 and 2/3 are a woman
#                    and a man)
#   OCW_KIOSK_ARGS   content of ocw-desktop.args (overrides the two above;
#                    "" writes an empty file)
#
# Every file is replaced atomically (copy, then rename), the binary last,
# so a running kiosk restarts once, with everything in place, and never
# starts a half-written file.
set -euo pipefail
cd "$(dirname "$0")/.."
machine=${1:?usage: deploy-test.sh MACHINE}
# Same commit id as the build id in the HUD (remote.sh passes it to the build).
version="$(scripts/build-id.sh) $(date '+%F %T')"
# The deploy log for the art project (OCW-ART's ART-PROJECT.md §2.7): one JSON line
# per deploy in the main checkout's test-output/build-log/DAY/deploys.jsonl
# (start, end, machine, commit, exit). OCW_BUILD_LOG=0 turns it off.
deploy_start=$(date --iso-8601=seconds)
deploy_log() {
  local rc=$? common root
  [ "${OCW_BUILD_LOG:-1}" = 0 ] && return 0
  common=$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null) || return 0
  root="$(dirname "$common")/test-output/build-log/$(date +%Y-%m-%d)"
  mkdir -p "$root" 2>/dev/null || return 0
  printf '{"start":"%s","end":"%s","machine":"%s","commit":"%s","exit":%s}\n' "$deploy_start" \
    "$(date --iso-8601=seconds)" "$machine" "$(scripts/build-id.sh 2>/dev/null)" "$rc" >>"$root/deploys.jsonl" || true
}
trap deploy_log EXIT
case "$(scripts/remote.sh "$machine" field os 2>/dev/null)" in
  windows) scripts/deploy-test-windows.sh "$machine"; exit 0 ;;
  macos) scripts/deploy-test-macos.sh "$machine"; exit 0 ;;
esac
dir=${OCW_DEPLOY_DIR:-/var/tmp/ocw}
world=${OCW_DEPLOY_WORLD:-1}
data=${OCW_WORLD_DATA:-data}
kiosk_world=${OCW_KIOSK_WORLD:-keep}
case "$kiosk_world" in liechtenstein|blackforest|tenerife|andorra|keep) ;; *) echo "OCW_KIOSK_WORLD: liechtenstein, blackforest, tenerife or andorra" >&2; exit 2 ;; esac
route_b64=$(printf '%s' "${OCW_KIOSK_ROUTE-}" | base64 -w0)
show_rider=${OCW_KIOSK_SHOW_RIDER:-}
case "$show_rider" in ''|*[!0-9]*) [ -z "$show_rider" ] || { echo "OCW_KIOSK_SHOW_RIDER: a number" >&2; exit 2; } ;; esac
args_set=${OCW_KIOSK_ARGS+set}
args_b64=$(printf '%s' "${OCW_KIOSK_ARGS-}" | base64 -w0)
# A deploy is allowed on a machine disabled for building in the build
# dashboard (its kiosk still gets new builds): OCW_REMOTE_DEPLOY=1.
OCW_REMOTE_DEPLOY=1 scripts/remote.sh "$machine" run "
  set -e
  D=$(printf '%q' "$dir")
  put() { install -m \$1 \"\$2\" \"\$D/.\$3.new\" && mv -f \"\$D/.\$3.new\" \"\$D/\$3\"; }
  # Voice chat (spec §7) where clang 21 is installed (its bindings need it).
  if command -v clang++-21 >/dev/null; then
    CC=clang-21 CXX=clang++-21 cargo build -q --release -p ocw-desktop --features voice
  else
    cargo build -q --release -p ocw-desktop
  fi
  # The kiosk's game server (ocw-kiosk.sh starts it; user 2026-11-15).
  cargo build -q --release -p ocw-server
  # The other binaries of the workspace (user 2026-12-11): the editor, the
  # world builder, the bot client and the portrait worker (when it builds here).
  cargo build -q --release -p ocw-studio -p world-builder -p ocw-bot
  PORTRAIT=0
  if cargo build -q --release -p ocw-portrait; then PORTRAIT=1; else echo 'ocw-portrait does not build here: skipped'; fi
  W=$(printf '%q' "$data")
  if [ '$world' != 0 ] && { [ '$world' = rebuild ] || [ ! -f \"\$W/pilot/liechtenstein.ocwpkg\" ]; } && [ -f \"\$W/pilot/liechtenstein.osm.pbf\" ]; then
    echo 'building the pilot world package'
    if [ \"\$W\" = data ]; then scripts/build-liechtenstein.sh > /dev/null; else echo \"(not in \$W: build it there)\"; fi
  fi
  mkdir -p \"\$D\" && chmod 755 \"\$D\"
  # The steering log's folder (spec 5.2.1): sticky and world-writable like
  # /tmp, so the desktop user's app writes and the build account reads; its
  # files are kept by every deploy (nothing here deletes logs/).
  mkdir -p \"\$D/logs\" && chmod 1777 \"\$D/logs\"
  put 755 scripts/ocw-kiosk.sh ocw-kiosk.sh
  # The kiosk's settings (join the public server, the deploy server since 2026-11-29; machine-local
  # changes in kiosk-local.env, kept).
  put 644 scripts/kiosk.env kiosk.env
  [ -f \"\$D/devices.toml\" ] || { [ -f /tmp/ocw/kickr/devices.toml ] && install -m 644 /tmp/ocw/kickr/devices.toml \"\$D/devices.toml\"; } || true
  # The local config folder (~/.config/ocw, user 2026-11-17): the remembered
  # devices live there (not under /tmp, which a reboot empties; the app moves
  # devices.toml into ocw.toml [devices], spec 3.2.4), and an example
  # secrets.toml is put there once (values commented out = Strava off).
  C=\${XDG_CONFIG_HOME:-\$HOME/.config}/ocw
  mkdir -p \"\$C\"
  if [ ! -f \"\$C/devices.toml\" ] && ! grep -qs '^\\[\\[devices\\.device\\]\\]' \"\$C/ocw.toml\"; then
    for f in /tmp/ocw/kickr/devices.toml \"\$D/devices.toml\"; do
      [ -f \"\$f\" ] && install -m 600 \"\$f\" \"\$C/devices.toml\" && echo \"devices: \$C/devices.toml\" && break
    done || true
  fi
  [ -f \"\$C/secrets.toml\" ] || [ -f \"\$C/strava.toml\" ] || { install -m 600 packaging/secrets.example.toml \"\$C/secrets.toml\" && echo \"example secrets (Strava): \$C/secrets.toml\"; }
  [ -f \"\$D/kiosk-local.args\" ] && [ -f \"\$C/devices.toml\" ] && \\
    sed -i \"s#^--devices-file /tmp/ocw/kickr/devices.toml\\\$#--devices-file \$C/devices.toml#\" \"\$D/kiosk-local.args\" || true
  echo '$version' > \"\$D/VERSION.new\" && chmod 644 \"\$D/VERSION.new\" && mv -f \"\$D/VERSION.new\" \"\$D/VERSION\"
  if [ '$world' != 0 ]; then
    for r in \"\$W\"/pilot/*.route \"\$W\"/pilot/*.ocwpkg \"\$W\"/pilot/*.ocwpkg.manifest.json \\
             \"\$W\"/blackforest/*.route \"\$W\"/blackforest/blackforest*.ocwpkg \"\$W\"/blackforest/blackforest*.ocwpkg.manifest.json \\
             \"\$W\"/tenerife/*.route \"\$W\"/tenerife/tenerife.ocwpkg \"\$W\"/tenerife/tenerife.ocwpkg.manifest.json \\
             \"\$W\"/andorra/*.route \"\$W\"/andorra/andorra.ocwpkg \"\$W\"/andorra/andorra.ocwpkg.manifest.json; do
      [ -f \"\$r\" ] && put 644 \"\$r\" \"\$(basename \"\$r\")\"
    done
  fi
  route=\$(echo '$route_b64' | base64 -d)
  kw='$kiosk_world'
  if [ \"\$kw\" = keep ]; then
    if grep -q '^--world .*blackforest' \"\$D/ocw-desktop.args\" 2>/dev/null; then kw=blackforest
    elif grep -q '^--world .*tenerife' \"\$D/ocw-desktop.args\" 2>/dev/null; then kw=tenerife
    elif grep -q '^--world .*andorra' \"\$D/ocw-desktop.args\" 2>/dev/null; then kw=andorra; else kw=liechtenstein; fi
  fi
  if [ '$args_set' = set ]; then
    echo '$args_b64' | base64 -d > \"\$D/.args.tmp\"
  elif [ \"\$kw\" = blackforest ] && [ -f \"\$D/blackforest-north.ocwpkg\" ]; then
    printf '%s\\n' '# Black Forest north (OCW_KIOSK_WORLD=blackforest)' \"--world \$D/blackforest-north.ocwpkg\" \"--route \\\"\${route:-Baden-Baden - Mummelsee}\\\"\" > \"\$D/.args.tmp\"
  elif [ \"\$kw\" = tenerife ] && [ -f \"\$D/tenerife.ocwpkg\" ]; then
    printf '%s\\n' '# Tenerife (OCW_KIOSK_WORLD=tenerife)' \"--world \$D/tenerife.ocwpkg\" \"--route \\\"\${route:-Puerto de la Cruz - Teide}\\\"\" > \"\$D/.args.tmp\"
  elif [ \"\$kw\" = andorra ] && [ -f \"\$D/andorra.ocwpkg\" ]; then
    printf '%s\\n' '# Andorra (OCW_KIOSK_WORLD=andorra)' \"--world \$D/andorra.ocwpkg\" \"--route \\\"\${route:-Ordino - Arcalís}\\\"\" > \"\$D/.args.tmp\"
  elif [ \"\$kw\" = blackforest ] && [ -f \"\$D/blackforest.ocwpkg\" ]; then
    printf '%s\\n' '# Black Forest south (OCW_KIOSK_WORLD=blackforest)' \"--world \$D/blackforest.ocwpkg\" \"--route \\\"\${route:-Freiburg - Schauinsland}\\\"\" > \"\$D/.args.tmp\"
  elif [ -f \"\$D/liechtenstein.ocwpkg\" ]; then
    sed \"s|@DIR@|\$D|g\" scripts/kiosk.args > \"\$D/.args.tmp\"
    [ -z \"\$route\" ] || printf '%s\\n' \"--route \\\"\$route\\\"\" >> \"\$D/.args.tmp\"
  else
    # No world here: the built-in route, never the start room (spec 3.2.8).
    printf '%s\\n' '# the built-in test route' '--start-choice local' > \"\$D/.args.tmp\"
  fi
  # Show mode (scripts/kiosk-show.args: virtual trainer at 500 W) for every world.
  # Machine-local additions (kept across deploys): \$D/kiosk-local.args, e.g. the
  # trainer at marge (--devices-file …). With a devices file there the show
  # mode's virtual trainer (--virtual, --power) is left out, so the real
  # trainer rides.
  if [ '$args_set' != set ] && [ -f \"\$D/.args.tmp\" ]; then
    if grep -q '^--devices-file' \"\$D/kiosk-local.args\" 2>/dev/null; then
      grep -v '^#' scripts/kiosk-show.args | grep -vE '^--(virtual|power)' >> \"\$D/.args.tmp\"
    else
      grep -v '^#' scripts/kiosk-show.args >> \"\$D/.args.tmp\"
    fi
    # The show rider's seeded look (spec 14 Phase 4, 4S F5): one number per
    # kiosk world, so marge's (Black Forest, 0) and leela's (Tenerife, 1) are
    # one woman and one man (show riders pair up: 0/1, 2/3).
    sr='$show_rider'
    if [ -z \"\$sr\" ]; then
      case \"\$kw\" in blackforest) sr=0 ;; tenerife) sr=1 ;; liechtenstein) sr=2 ;; *) sr=3 ;; esac
    fi
    printf '%s\\n' \"--cmd \\\"character --seeded \$sr\\\"\" >> \"\$D/.args.tmp\"
    [ -f \"\$D/kiosk-local.args\" ] && grep -v '^#' \"\$D/kiosk-local.args\" >> \"\$D/.args.tmp\"
  fi
  true
  if [ -f \"\$D/.args.tmp\" ]; then
    chmod 644 \"\$D/.args.tmp\" && mv -f \"\$D/.args.tmp\" \"\$D/ocw-desktop.args\"
    echo \"default arguments (\$D/ocw-desktop.args):\"; grep -v '^#' \"\$D/ocw-desktop.args\" | sed 's/^/  /'
  fi
  # Material library (spec §4.6) beside the binary, before it (the kiosk
  # restarts on the binary).
  OCW_MATERIALS_OPTIONAL=1 scripts/install-materials.sh \"\$D/materials\"
  # The voice server next to ocw-server (spec §7.1.8): the kiosk's game
  # server finds it there and starts it (pinned, SHA-256 checked, fetched
  # once into target/voice-vendor/). Without it the kiosk rides without voice.
  if scripts/fetch-livekit-server.sh '' target/voice-server/kiosk > /dev/null; then
    put 755 target/voice-server/kiosk/livekit-server livekit-server
    put 644 target/voice-server/kiosk/livekit-server.LICENSE.txt livekit-server.LICENSE.txt
  else
    echo 'livekit-server not fetched: the kiosk game server runs without voice'
  fi
  put 755 target/release/ocw-server ocw-server
  for b in ocw-studio world-builder ocw-bot; do put 755 target/release/\$b \$b; done
  [ \"\$PORTRAIT\" = 1 ] && put 755 target/release/ocw-portrait ocw-portrait || true
  put 755 target/release/ocw-desktop ocw-desktop
  echo \"deployed \$(cat \"\$D/VERSION\") to \$D\"
"
