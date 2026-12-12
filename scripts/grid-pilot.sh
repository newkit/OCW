#!/usr/bin/env bash
# The streaming pilot (spec 4.7.4 *Streaming pilot*, decision of 2026-12-12):
# Liechtenstein on the global grid, built with today's build rules, signed
# with a made-up TEST root, served from a local files site on a build
# machine (marge) and ridden there beside the package worlds. A test build:
# never published, never sent to the deploy server or a kiosk.
#
#   scripts/remote.sh marge run 'scripts/grid-pilot.sh build'
#   scripts/remote.sh marge run 'scripts/grid-pilot.sh install'
#
# build     builds the Liechtenstein package in UTM with today's rules
#           (the recipe of scripts/build-liechtenstein.sh: swissALTI3D where
#           it is there, the route Vaduz - Malbun, forest, vegetation;
#           `--invariants report`), cuts it into a grid version
#           (`world-builder grid`), adds its far view's pyramid
#           (`world-builder lod`, SRTM + ESA WorldCover from
#           data/far-sources), signs the root with the pilot's test key
#           (made on first use in $P/keys/: "OCW grid pilot test root (made
#           up)", never a release key) and points `latest` at it.
# install   installs what serves and rides it: the world-builder binary and
#           a systemd user unit `ocw-grid-pilot.service` serving $P/site
#           (`world-builder serve`, ranges, on 127.0.0.1:$PORT; the build
#           account's linger is switched on so it survives logout), and in
#           $SHARE (world-readable, for the desktop's user): the test root's
#           public key and the launcher `ocw-grid-pilot.sh`.
# serve     serves $P/site in the foreground (what the unit runs).
# status    the unit, `latest` and what the site answers.
# launcher  prints the launcher that install writes (for the tests).
#
# The pilot's desktop build goes beside the kiosk's, not over it (the kiosk
# keeps its own build and world and is never started by this):
#   OCW_DEPLOY_DIR=/var/tmp/ocw-grid-pilot/app OCW_DEPLOY_WORLD=0 scripts/deploy-test.sh marge
# The launcher ($SHARE/ocw-grid-pilot.sh) starts that app ($SHARE/app/
# ocw-desktop; the package worlds of /var/tmp/ocw are listed too) without
# the argument file beside it, trusting the test root, with the pilot listed in
# World -> Change world as "Liechtenstein (streaming pilot)":
#   ocw-grid-pilot.sh          starts on the Liechtenstein package; switch in the World menu
#   ocw-grid-pilot.sh ride     rides the pilot at once (route Vaduz - Malbun)
#   ocw-grid-pilot.sh ARGS...  more ocw-desktop arguments after these
#
# Environment: OCW_GRID_PILOT ($P, default ~/ocw-grid-pilot),
# OCW_GRID_PILOT_SHARE ($SHARE, default /var/tmp/ocw-grid-pilot),
# OCW_GRID_PILOT_PORT ($PORT, default 47890), OCW_GRID_DATA (the data folder
# with pilot/, default ~/src/OCW/data), OCW_FAR_DATA (default
# ~/src/OCW/data/far-sources), OCW_DESKTOP (default $SHARE/app/ocw-desktop).
set -euo pipefail
cd "$(dirname "$0")/.."
P=${OCW_GRID_PILOT:-$HOME/ocw-grid-pilot}
SHARE=${OCW_GRID_PILOT_SHARE:-/var/tmp/ocw-grid-pilot}
PORT=${OCW_GRID_PILOT_PORT:-47890}
D=${OCW_GRID_DATA:-$HOME/src/OCW/data}/pilot
FAR=${OCW_FAR_DATA:-$HOME/src/OCW/data/far-sources}
DESKTOP=${OCW_DESKTOP:-$SHARE/app/ocw-desktop}
NAME="Liechtenstein (streaming pilot)"
URL="http://127.0.0.1:$PORT/grid/latest"
ROUTE="Vaduz - Malbun"
UNIT=ocw-grid-pilot.service
what=${1:-build}

wb() {
  cargo build -q --release -p world-builder
  local t
  t=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
  WB="$t/release/world-builder"
}

build() {
  wb
  for f in liechtenstein.osm.pbf liechtenstein.poly N47E009.hgt; do
    [ -f "$D/$f" ] || { echo "$D/$f missing (scripts/fetch-pilot.sh)" >&2; exit 1; }
  done
  local src=(--pbf "$D/liechtenstein.osm.pbf" --poly "$D/liechtenstein.poly" --hgt "$D/N47E009.hgt")
  local attr=()
  if compgen -G "$D/swissalti3d/*.tif" > /dev/null; then
    src+=(--dem "$D/swissalti3d")
    attr=(--dem-attribution swissalti3d --dem-attribution srtm)
  fi
  local b=$P/build pkg=$P/build/liechtenstein.ocwpkg
  mkdir -p "$b"
  local t0=$SECONDS
  "$WB" --invariants report package "${src[@]}" --name "$NAME" "${attr[@]}" \
    --projection utm --out "$pkg"
  "$WB" --invariants report route --world "$pkg" --name "$ROUTE" --from 47.1395,9.5220 --to 47.1013,9.6094
  if [ -f "$D/forest/index.json" ]; then
    if grep -qx liechtenstein.ocwpkg "$D/imagery/packages.txt" 2>/dev/null; then
      "$WB" --invariants report calibrate --world "$pkg" --imagery "$D/imagery" --pbf "$D/liechtenstein.osm.pbf" \
        --season-cells 50 --forest "$D/forest"
    else
      "$WB" --invariants report forest --world "$pkg" --forest "$D/forest"
    fi
  fi
  local veg=(--pbf "$D/liechtenstein.osm.pbf")
  [ -f "$D/crops/index.json" ] && veg+=(--crops "$D/crops")
  "$WB" --invariants report vegetation --world "$pkg" "${veg[@]}"
  "$WB" --invariants report routes --world "$pkg"
  echo "package: $((SECONDS - t0)) s"
  local v
  v=pilot-li-$(date +%Y%m%d-%H%M)
  local g=$P/site/grid
  mkdir -p "$g"
  rm -rf "${g:?}/$v"
  t0=$SECONDS
  "$WB" --invariants report grid --world "$pkg" --out "$g/$v" --version "$v" | tail -3
  "$WB" --invariants report lod --world "$pkg" --dem "$FAR/srtm" --cover "$FAR/worldcover" --out "$g/$v" --version "$v" | tail -3
  local k=$P/keys
  if [ ! -f "$k/pilot.key" ]; then
    mkdir -p "$k"
    chmod 700 "$k"
    "$WB" --invariants report keys init-root --name "OCW grid pilot test root (made up)" --dir "$k"
    "$WB" --invariants report keys new-signing --name "grid pilot test builds" --root "$k/root.key" --out "$k/pilot.key"
  fi
  "$WB" --invariants report grid-root "$g/$v" --key "$k/pilot.key" --latest
  echo "grid: $((SECONDS - t0)) s"
  summary "$g/$v"
}

summary() { # VERSION_DIR
  local d=$1
  echo "version $(basename "$d"): $(find "$d/tiles" -type f | wc -l) tiles, $(find "$d/blocks" -type f | wc -l) graph blocks, $(find "$d/lod" -type f 2>/dev/null | wc -l) far-view tiles, $(find "$d/manifests" -type f | wc -l) manifests"
  du -sh "$d" "$d/tiles" "$d/blocks" "$d/lod" 2>/dev/null || true
}

# The launcher that install writes to $SHARE/ocw-grid-pilot.sh (printed;
# checked by ocw-desktop's test grid_pilot_launcher_rides_the_virtual_trainer).
launcher() {
  cat <<EOF
#!/bin/sh
# Starts the installed OCW test build with the streaming pilot (spec 4.7.4
# *Streaming pilot*): "$NAME" in World -> Change world, streamed from
# $URL (the service $UNIT of the build account).
#   ocw-grid-pilot.sh          starts on the Liechtenstein package; switch in the World menu
#   ocw-grid-pilot.sh ride     rides the pilot at once (route $ROUTE)
#   ocw-grid-pilot.sh ARGS...  more ocw-desktop arguments after these
# The test root's key is trusted only for this run (--trust-root); the
# kiosk's argument file is not read (--no-args-file).
# Power: the virtual trainer, whose power Up / Down change (--virtual), even
# when the desktop user's devices.toml remembers a trainer: with a trainer
# that sends power, Up only ends the brake (spec 3.2 *Power source and the
# power keys*). OCW_GRID_PILOT_DEVICES=remembered rides on the remembered
# devices (trainer, power meter, heart rate) instead.
DESKTOP=\${OCW_DESKTOP:-$DESKTOP}
PILOT="$NAME|$URL|$ROUTE"
POWER=--virtual
[ "\${OCW_GRID_PILOT_DEVICES:-virtual}" = remembered ] && POWER=
if [ "\${1:-}" = ride ]; then
  shift
  exec "\$DESKTOP" --no-args-file --trust-root "$SHARE/pilot-root.pub.json" --streamed-world "\$PILOT" \\
    \$POWER --world "$URL" --route "$ROUTE" "\$@"
fi
exec "\$DESKTOP" --no-args-file --trust-root "$SHARE/pilot-root.pub.json" --streamed-world "\$PILOT" \\
  \$POWER --world /var/tmp/ocw/liechtenstein.ocwpkg --route "$ROUTE" "\$@"
EOF
}

install() {
  wb
  [ -f "$P/site/grid/latest" ] || { echo "no grid version in $P/site/grid (run: $0 build)" >&2; exit 1; }
  mkdir -p "$P/bin" "$HOME/.config/systemd/user" "$SHARE"
  cp "$WB" "$P/bin/world-builder.new" && mv -f "$P/bin/world-builder.new" "$P/bin/world-builder"
  cat > "$HOME/.config/systemd/user/$UNIT" <<EOF
[Unit]
Description=OCW streaming pilot: Liechtenstein on the grid over HTTP (test build, loopback only; spec 4.7.4)
After=network.target

[Service]
ExecStart=$P/bin/world-builder serve $P/site --bind 127.0.0.1:$PORT
Restart=on-failure
RestartSec=5

[Install]
WantedBy=default.target
EOF
  systemctl --user daemon-reload
  systemctl --user enable "$UNIT"
  systemctl --user restart "$UNIT"
  loginctl enable-linger "$(id -un)" 2>/dev/null ||
    echo "warning: could not switch on linger for $(id -un): the service stops when the account's last session ends" >&2
  cp "$P/keys/root.pub.json" "$SHARE/pilot-root.pub.json.new" && mv -f "$SHARE/pilot-root.pub.json.new" "$SHARE/pilot-root.pub.json"
  launcher > "$SHARE/ocw-grid-pilot.sh.new"
  chmod 755 "$SHARE/ocw-grid-pilot.sh.new"
  mv -f "$SHARE/ocw-grid-pilot.sh.new" "$SHARE/ocw-grid-pilot.sh"
  chmod 755 "$SHARE"
  status
}

status() {
  systemctl --user --no-pager status "$UNIT" | head -5 || true
  loginctl show-user "$(id -un)" -p Linger || true
  echo "latest: $(cat "$P/site/grid/latest" 2>/dev/null || echo none)"
  curl -sS -o /dev/null -w "GET $URL -> %{http_code}, %{size_download} bytes\n" "$URL" || true
  ls -la "$SHARE" 2>/dev/null || true
}

case $what in
build) build ;;
install) install ;;
serve) exec "$P/bin/world-builder" serve "$P/site" --bind "127.0.0.1:$PORT" ;;
status) status ;;
launcher) launcher ;;
summary) summary "$P/site/grid/$(cat "$P/site/grid/latest")" ;;
*)
  echo "usage: $0 build|install|serve|status|summary|launcher" >&2
  exit 2
  ;;
esac
