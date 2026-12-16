#!/usr/bin/env bash
# PC VR from Linux to a Meta Quest through WiVRn (spec 14 Phase 11, the
# WiVRn row): WiVRn is an open-source OpenXR runtime (built on Monado) that
# encodes the app's frames on the PC's GPU and streams them to the WiVRn app
# on the headset – over Wi-Fi (found by mDNS) or over USB (adb). Meta Quest
# Link is Windows-only; this is the Linux path.
#
#   scripts/vr-wivrn.sh start           start the WiVRn server (if it is not running) and show the pairing PIN
#   scripts/vr-wivrn.sh status          install, version, server, headset, mDNS, port, USB
#   scripts/vr-wivrn.sh stop            stop the server this script started
#   scripts/vr-wivrn.sh run [ARGS…]     start the server, the USB link if a Quest is on USB, wait for the
#                                       headset, then `ocw-desktop --vr ARGS…` with XR_RUNTIME_JSON at WiVRn
#   scripts/vr-wivrn.sh usb             only the USB link: adb reverse tcp:9757 + start the headset app
#   scripts/vr-wivrn.sh check           the headless check of `make test-vr-wivrn` (no headset; exit 0 = ok
#                                       or skipped because WiVRn or the OpenXR loader is missing)
#
# WiVRn is never made the system's active OpenXR runtime: the server runs
# with --no-manage-active-runtime and each run selects it by XR_RUNTIME_JSON,
# so Monado (`make test-vr-monado`) and the other runtimes stay as they are.
# Nothing is autostarted. Install: `make deps-vr-wivrn` (the Flathub
# Flatpak io.github.wivrn.wivrn for the user, no root).
#
# Environment (all optional):
#   OCW_WIVRN_JSON     the runtime manifest (default: found from the install)
#   OCW_WIVRN_WAIT     seconds `run` waits for the headset (default 600; 0 = do not wait)
#   OCW_DESKTOP        the ocw-desktop binary for `run` (default: build target/release with --features vr)
#   OCW_WIVRN_KEEP=1   `run` leaves the server running when the app ends
#   OCW_VR_FRESH=DIR   `run` gives ocw-desktop fresh config / data / cache / state dirs under DIR
#                      (test and render runs); WiVRn itself always uses the account's own dirs
#
# WiVRn (the Flatpak install, its pairing keys) lives in the account's own
# XDG dirs: every flatpak / wivrn-server call drops XDG_DATA_HOME,
# XDG_CONFIG_HOME, XDG_CACHE_HOME and XDG_STATE_HOME, so a caller that points
# them at a scratch dir for the app still finds and runs WiVRn. Only
# ocw-desktop gets the caller's (or OCW_VR_FRESH's) dirs.
set -euo pipefail
cd "$(dirname "$0")/.."

FLATPAK_ID=io.github.wivrn.wivrn
BUS_NAME=io.github.wivrn.Server
BUS_PATH=/io/github/wivrn/Server
PORT=9757
state=${XDG_RUNTIME_DIR:-$HOME/.cache}/ocw-wivrn
mkdir -p "$state"
log=$state/server.log
pidfile=$state/server.pid

say() { echo "vr-wivrn: $*"; }
die() { echo "vr-wivrn: $*" >&2; exit 1; }

# --- the install -----------------------------------------------------------

# WiVRn's commands run with the account's own XDG dirs (see the top).
own=(env -u XDG_DATA_HOME -u XDG_CONFIG_HOME -u XDG_CACHE_HOME -u XDG_STATE_HOME)

kind=""        # flatpak-user | flatpak-system | native
server_cmd=()
runtime_json=""
version=""

find_wivrn() {
  local loc=""
  if command -v flatpak >/dev/null 2>&1; then
    if loc=$("${own[@]}" flatpak info --user --show-location "$FLATPAK_ID" 2>/dev/null); then
      kind=flatpak-user
      server_cmd=("${own[@]}" flatpak run --user --command=wivrn-server "$FLATPAK_ID")
    elif loc=$("${own[@]}" flatpak info --system --show-location "$FLATPAK_ID" 2>/dev/null); then
      kind=flatpak-system
      server_cmd=("${own[@]}" flatpak run --system --command=wivrn-server "$FLATPAK_ID")
    fi
  fi
  if [ -n "$kind" ]; then
    runtime_json=$loc/files/share/openxr/1/openxr_wivrn.json
    # The stable path (`current/active`) survives Flatpak updates.
    local stable
    # $loc is …/app/ID/ARCH/BRANCH/COMMIT; …/app/ID/current/active follows updates.
    stable=$(dirname "$(dirname "$(dirname "$loc")")")/current/active/files/share/openxr/1/openxr_wivrn.json
    [ -f "$stable" ] && runtime_json=$stable
  elif command -v wivrn-server >/dev/null 2>&1; then
    kind=native
    server_cmd=("${own[@]}" wivrn-server)
    for f in /usr/share/openxr/1/openxr_wivrn.json /usr/local/share/openxr/1/openxr_wivrn.json \
      "$HOME/.local/share/openxr/1/openxr_wivrn.json"; do
      if [ -f "$f" ]; then runtime_json=$f; break; fi
    done
  fi
  [ -n "${OCW_WIVRN_JSON:-}" ] && runtime_json=$OCW_WIVRN_JSON
  if [ -n "$kind" ]; then
    version=$("${server_cmd[@]}" --version 2>/dev/null | sed -n 's/^WiVRn version //p' | head -1)
  fi
  return 0
}

need_wivrn() {
  [ -n "$kind" ] || die "WiVRn is not installed: make deps-vr-wivrn (Flatpak $FLATPAK_ID, no root)"
  [ -f "$runtime_json" ] || die "no WiVRn runtime manifest (openxr_wivrn.json); set OCW_WIVRN_JSON"
}

# The OpenXR loader (libopenxr_loader.so.1) the app opens.
have_loader() {
  local ldconfig_bin found
  ldconfig_bin=$(command -v ldconfig || command -v /sbin/ldconfig || command -v /usr/sbin/ldconfig || true)
  # Collected first: `… | grep -q` under pipefail fails when grep stops early.
  found=$({ [ -n "$ldconfig_bin" ] && "$ldconfig_bin" -p 2>/dev/null
    ls /usr/lib/*/libopenxr_loader.so.1 /usr/lib64/libopenxr_loader.so.1 /usr/lib/libopenxr_loader.so.1 2>/dev/null
  } || true)
  [[ $found == *libopenxr_loader.so.1* ]]
}

# --- the server -------------------------------------------------------------

prop() { # NAME → the value of a server property on the session bus ("" if none)
  busctl --user get-property "$BUS_NAME" "$BUS_PATH" "$BUS_NAME" "$1" 2>/dev/null | sed -E 's/^[a-z]+ //; s/^"(.*)"$/\1/'
}
running() { [ -n "$(prop HeadsetConnected)" ]; }
headset() { [ "$(prop HeadsetConnected)" = true ]; }
listening() { ss -ltn 2>/dev/null | awk '{print $4}' | grep -qE "[:.]$PORT\$"; }
published() { # this host's _wivrn._tcp service on mDNS
  command -v avahi-browse >/dev/null 2>&1 || return 2
  timeout 5 avahi-browse -tp _wivrn._tcp 2>/dev/null | grep -q ";$(hostname -s);_wivrn._tcp;"
}
ours() { [ -f "$pidfile" ] && kill -0 "$(cat "$pidfile")" 2>/dev/null; }

start() {
  need_wivrn
  if running; then
    say "the WiVRn server is already running$(ours && echo " (started by this script)" || echo " (started elsewhere – left alone by stop)")"
  else
    [ -n "${DBUS_SESSION_BUS_ADDRESS:-}" ] || [ -S "${XDG_RUNTIME_DIR:-/nonexistent}/bus" ] ||
      die "no D-Bus session bus (XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-unset}); WiVRn needs one"
    say "starting the WiVRn server $version ($kind) – log: $log"
    # Never the active runtime: apps pick WiVRn by XR_RUNTIME_JSON.
    nohup "${server_cmd[@]}" --no-manage-active-runtime </dev/null >"$log" 2>&1 &
    echo $! >"$pidfile"
    local i
    for i in $(seq 1 40); do
      running && break
      kill -0 "$(cat "$pidfile")" 2>/dev/null || { cat "$log" >&2; rm -f "$pidfile"; die "the server ended at its start"; }
      sleep 0.25
    done
    running || { cat "$log" >&2; die "the server did not appear on the session bus within 10 s"; }
  fi
  local pin
  pin=$(prop Pin)
  [ -n "$pin" ] && say "pairing PIN (enter it in the WiVRn app on the headset the first time): $pin"
  return 0
}

stop() {
  if ! ours; then
    rm -f "$pidfile"
    if running; then say "a WiVRn server runs, but this script did not start it: left alone"
    else say "no server started by this script"; fi
    return 0
  fi
  local pid i
  pid=$(cat "$pidfile")
  busctl --user call "$BUS_NAME" "$BUS_PATH" "$BUS_NAME" Quit >/dev/null 2>&1 || true
  for i in $(seq 1 12); do
    running || break
    sleep 0.25
  done
  if running || kill -0 "$pid" 2>/dev/null; then
    case $kind in
      flatpak-*) "${own[@]}" flatpak kill "$FLATPAK_ID" 2>/dev/null || true ;;
    esac
    kill "$pid" 2>/dev/null || true
    sleep 1
  fi
  rm -f "$pidfile"
  if running; then die "the server is still running"; fi
  say "WiVRn server stopped"
}

status() {
  if [ -z "$kind" ]; then
    say "WiVRn: not installed (make deps-vr-wivrn)"
  else
    say "WiVRn: $version ($kind)"
    say "runtime manifest: $runtime_json$([ -f "$runtime_json" ] || echo ' (missing!)')"
  fi
  if have_loader; then say "OpenXR loader: found"
  else say "OpenXR loader: missing (libopenxr_loader.so.1: make deps-vr-linux)"; fi
  say "system's active OpenXR runtime: $(readlink -e "${XDG_CONFIG_HOME:-$HOME/.config}/openxr/1/active_runtime.json" 2>/dev/null ||
    readlink -e /etc/xdg/openxr/1/active_runtime.json 2>/dev/null || echo none) (not changed by this script)"
  if running; then
    say "server: running$(ours && echo ' (started by this script)'), headset connected: $(prop HeadsetConnected), session: $(prop SessionRunning), PIN: $(prop Pin)"
    if listening; then say "port $PORT/tcp: listening"; else say "port $PORT/tcp: not listening"; fi
    if published; then say "mDNS: _wivrn._tcp published as $(hostname -s)"; else say "mDNS: not seen (avahi-daemon running?)"; fi
  else
    say "server: not running (scripts/vr-wivrn.sh start)"
  fi
  if command -v adb >/dev/null 2>&1; then
    local n
    n=$({ adb devices 2>/dev/null || true; } | awk 'NR>1 && $2=="device"' | wc -l)
    say "USB: $n Android device(s) in adb$([ "$n" -gt 0 ] && echo " – WiVRn app: $(quest_app || echo 'not installed')")"
  else
    say "USB: adb not installed (only needed for the cable mode)"
  fi
}

# --- USB (adb) --------------------------------------------------------------

quest_app() { # the installed WiVRn app's package name on the headset
  local p
  for p in org.meumeu.wivrn org.meumeu.wivrn.github org.meumeu.wivrn.github.nightly org.meumeu.wivrn.github.testing org.meumeu.wivrn.local; do
    if adb shell pm list packages "$p" 2>/dev/null | tr -d '\r' | grep -qx "package:$p"; then echo "$p"; return 0; fi
  done
  return 1
}

usb() { # 0 = linked over USB, 1 = no headset on USB
  command -v adb >/dev/null 2>&1 || return 1
  local st
  st=$(adb get-state 2>&1 | tr -d '\r' || true)
  case $st in
    device) ;;
    *unauthorized*) say "USB: the headset asks to allow USB debugging – confirm it in the headset, then run again"; return 1 ;;
    *permissions*) say "USB: no permission for the USB device (udev rule / plugdev group); using Wi-Fi"; return 1 ;;
    *) return 1 ;;
  esac
  local app
  app=$(quest_app) || { say "USB: a device is on adb, but the WiVRn app is not installed on it"; return 1; }
  adb reverse tcp:$PORT tcp:$PORT >/dev/null
  adb shell am start -a android.intent.action.VIEW -d "wivrn+tcp://localhost" "$app" >/dev/null
  say "USB: adb reverse tcp:$PORT, started $app on the headset (wivrn+tcp://localhost)"
}

# --- run --------------------------------------------------------------------

desktop_bin() {
  if [ -n "${OCW_DESKTOP:-}" ]; then echo "$OCW_DESKTOP"; return; fi
  # shellcheck disable=SC1091
  source "$HOME/.cargo/env" 2>/dev/null || true
  cargo build --release -p ocw-desktop --features vr >&2
  echo target/release/ocw-desktop
}

run() {
  find_wivrn
  need_wivrn
  [ "${OCW_WIVRN_TEST_NO_LOADER_CHECK:-0}" = 1 ] || have_loader ||
    die "no OpenXR loader (libopenxr_loader.so.1): make deps-vr-linux"
  local bin
  bin=$(desktop_bin)
  start
  usb || say "Wi-Fi: open the WiVRn app on the Quest (same network) and pick $(hostname -s) – it is published by mDNS"
  local wait=${OCW_WIVRN_WAIT:-600} t=0
  if [ "$wait" != 0 ] && ! headset; then
    say "waiting up to $wait s for the headset to connect…"
    while ! headset; do
      [ "$t" -ge "$wait" ] && { [ "${OCW_WIVRN_KEEP:-0}" = 1 ] || stop; die "no headset connected within $wait s"; }
      sleep 1; t=$((t + 1))
    done
  fi
  headset && say "headset connected"
  local code=0 x=()
  # Without a display (e.g. over ssh) the monitor's mirror goes to Xvfb;
  # the headset still gets the GPU-rendered frames.
  if [ -z "${DISPLAY:-}" ] && [ -z "${WAYLAND_DISPLAY:-}" ]; then
    command -v xvfb-run >/dev/null 2>&1 || die "no display and no xvfb-run"
    x=(xvfb-run -a -s "-screen 0 1280x720x24")
    say "no display: the mirror window runs on Xvfb"
  fi
  say "ocw-desktop --vr $* (XR_RUNTIME_JSON=$runtime_json)"
  local fresh=()
  if [ -n "${OCW_VR_FRESH:-}" ]; then
    local d
    for d in config data cache state; do mkdir -p "$OCW_VR_FRESH/$d"; done
    fresh=(env "XDG_CONFIG_HOME=$OCW_VR_FRESH/config" "XDG_DATA_HOME=$OCW_VR_FRESH/data"
      "XDG_CACHE_HOME=$OCW_VR_FRESH/cache" "XDG_STATE_HOME=$OCW_VR_FRESH/state")
    say "fresh config / data dirs for ocw-desktop under $OCW_VR_FRESH"
  fi
  XR_RUNTIME_JSON=$runtime_json "${fresh[@]}" "${x[@]}" "$bin" --vr "$@" || code=$?
  [ "${OCW_WIVRN_KEEP:-0}" = 1 ] || stop
  return $code
}

# --- check (make test-vr-wivrn) ----------------------------------------------

check() {
  find_wivrn
  local missing=()
  [ -n "$kind" ] || missing+=("WiVRn (make deps-vr-wivrn)")
  have_loader || missing+=("the OpenXR loader (make deps-vr-linux)")
  command -v busctl >/dev/null 2>&1 || missing+=("busctl (systemd)")
  command -v python3 >/dev/null 2>&1 || missing+=("python3")
  if [ ${#missing[@]} -gt 0 ]; then
    say "test skipped – missing: ${missing[*]}"
    return 0
  fi
  [ -n "${XDG_RUNTIME_DIR:-}" ] && [ -S "$XDG_RUNTIME_DIR/bus" ] || { say "test skipped – no D-Bus session bus"; return 0; }
  need_wivrn
  local out=test-output/vr-wivrn fail=0
  mkdir -p "$out"
  # Stop only a server this check started (a running one is left alone).
  if ! running; then start; trap 'stop' EXIT; fi
  # Never disturb a ride: with a headset connected an OpenXR probe would
  # join the live session.
  if headset; then
    say "test skipped – a headset is connected to the running server (a live session)"
    return 0
  fi
  say "WiVRn $version ($kind), manifest $runtime_json"
  [ "$(prop HeadsetConnected)" = false ] || [ "$(prop HeadsetConnected)" = true ] || { say "FAIL: no answer on D-Bus"; fail=1; }
  [ -n "$(prop Pin)" ] || [ "$(prop PairingEnabled)" = false ] || { say "FAIL: no pairing PIN"; fail=1; }
  local i
  for i in $(seq 1 20); do listening && break; sleep 0.25; done
  if listening; then say "ok: listening on $PORT/tcp"; else say "FAIL: nothing listens on $PORT/tcp"; fail=1; fi
  if published; then say "ok: mDNS _wivrn._tcp published"
  else
    case $? in
      2) say "note: avahi-browse missing, mDNS not checked" ;;
      *) say "FAIL: _wivrn._tcp not seen on mDNS (avahi-daemon?)"; fail=1 ;;
    esac
  fi
  # The OpenXR loader finds and loads the runtime through XR_RUNTIME_JSON.
  # Without a headset WiVRn holds xrCreateInstance until one connects, so a
  # probe still waiting after 5 s means "runtime found, waiting for the
  # headset"; a quick error (XR_ERROR_RUNTIME_UNAVAILABLE) is a failure.
  local pcode=0
  XR_LOADER_DEBUG=info XR_RUNTIME_JSON=$runtime_json timeout 5 python3 -I scripts/openxr-probe.py \
    >"$out/probe.log" 2>&1 || pcode=$?
  if grep -q "LoadRuntime succeeded" "$out/probe.log"; then say "ok: the OpenXR loader loaded WiVRn through XR_RUNTIME_JSON"
  else say "FAIL: the loader did not load WiVRn (see $out/probe.log)"; fail=1; fi
  case $pcode in
    124) say "ok: xrCreateInstance waits for a headset (none connected)" ;;
    0 | 2) say "ok: $(grep -E '^(runtime|system):' "$out/probe.log" | tr '\n' ' ')" ;;
    *) say "FAIL: the probe ended with $pcode: $(grep -E 'failed|ERROR' "$out/probe.log" | head -2 | tr '\n' ' ')"; fail=1 ;;
  esac
  if [ "$fail" = 0 ]; then say "test-vr-wivrn: ok"; else say "test-vr-wivrn: FAILED"; fi
  return $fail
}

cmd=${1:-status}
[ $# -gt 0 ] && shift
case $cmd in
  start) find_wivrn; start ;;
  stop) find_wivrn; stop ;;
  status) find_wivrn; status ;;
  run) run "$@" ;;
  usb) find_wivrn; usb || die "no headset with the WiVRn app on USB" ;;
  check) check ;;
  -h | --help | help) sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//' ;;
  *) die "unknown command $cmd (start|status|stop|run|usb|check)" ;;
esac
