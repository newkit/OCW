#!/usr/bin/env bash
# The logic of scripts/vr-wivrn.sh without WiVRn, a headset or a GPU: stub
# `flatpak`, `busctl`, `adb` and `ocw-desktop` on PATH, nothing real starts.
#
# Regression (2026-12-16, a live run on leela): with XDG_DATA_HOME pointing
# at a fresh scratch dir (test and render runs use fresh dirs for the app),
# `vr-wivrn.sh run` said "WiVRn is not installed", because a `flatpak --user`
# install lives under XDG_DATA_HOME/flatpak. WiVRn must be found and run
# with the account's own dirs; only ocw-desktop gets the scratch dirs
# (the caller's, or OCW_VR_FRESH's).
#
# Usage: scripts/test-vr-wivrn-script.sh   (any Linux machine; part of make test-vr-wivrn)
set -euo pipefail
cd "$(dirname "$0")/.."
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
stub=$scratch/bin
mkdir -p "$stub" "$scratch/runtime"
loc=$scratch/flatpak/app/io.github.wivrn.wivrn/x86_64/stable/0123abcd
mkdir -p "$loc/files/share/openxr/1"
echo '{}' >"$loc/files/share/openxr/1/openxr_wivrn.json"

# flatpak: the user install is only visible without an XDG_DATA_HOME
# override (as with a real `flatpak --user` under ~/.local/share/flatpak).
cat >"$stub/flatpak" <<EOF
#!/bin/sh
echo "flatpak \$* XDG_DATA_HOME=\${XDG_DATA_HOME-unset}" >>"$scratch/calls.log"
[ -n "\${XDG_DATA_HOME+x}" ] && exit 1
case "\$1 \$2" in
  "info --user") echo "$loc" ;;
  "info --system") exit 1 ;;
  "run --user") echo "WiVRn version 26.11" ;;
  *) exit 1 ;;
esac
EOF
# busctl: a server that runs, a headset that is connected.
cat >"$stub/busctl" <<'EOF'
#!/bin/sh
case "$*" in
  *HeadsetConnected*) echo "b true" ;;
  *Pin*) echo 's "123456"' ;;
  *) echo "b false" ;;
esac
EOF
# adb: nothing on USB.
printf '#!/bin/sh\necho "error: no devices/emulators found" >&2\nexit 1\n' >"$stub/adb"
# ocw-desktop: records its environment and arguments.
cat >"$stub/ocw-desktop" <<EOF
#!/bin/sh
{ echo "args=\$*"; echo "XR_RUNTIME_JSON=\$XR_RUNTIME_JSON"; echo "XDG_DATA_HOME=\${XDG_DATA_HOME-unset}"; echo "XDG_CONFIG_HOME=\${XDG_CONFIG_HOME-unset}"; } >"$scratch/desktop.env"
EOF
chmod +x "$stub"/*

fail=0
check() { # DESCRIPTION, then the condition
  local what=$1; shift
  if "$@"; then echo "ok: $what"; else echo "FAIL: $what"; fail=1; fi
}
run_script() {
  env PATH="$stub:$PATH" XDG_RUNTIME_DIR="$scratch/runtime" DISPLAY=:99 \
    OCW_DESKTOP="$stub/ocw-desktop" OCW_WIVRN_TEST_NO_LOADER_CHECK=1 "$@"
}

# 1. status with a scratch XDG_DATA_HOME still finds the user Flatpak.
out=$(run_script XDG_DATA_HOME="$scratch/fresh-data" XDG_CONFIG_HOME="$scratch/fresh-config" scripts/vr-wivrn.sh status 2>&1 || true)
check "status finds the user Flatpak under a scratch XDG_DATA_HOME" grep -q "WiVRn: 26.11 (flatpak-user)" <<<"$out"
check "no flatpak call saw the scratch XDG_DATA_HOME" bash -c "! grep -q 'XDG_DATA_HOME=$scratch/fresh-data' '$scratch/calls.log'"

# 2. run with the caller's scratch dirs: ocw-desktop gets them, WiVRn not.
out=$(run_script XDG_DATA_HOME="$scratch/fresh-data" scripts/vr-wivrn.sh run --virtual 2>&1) || { echo "$out"; fail=1; }
check "run starts ocw-desktop --vr with the arguments" grep -q "^args=--vr --virtual$" "$scratch/desktop.env"
check "ocw-desktop gets WiVRn's runtime file" grep -q "^XR_RUNTIME_JSON=$loc/files/share/openxr/1/openxr_wivrn.json$" "$scratch/desktop.env"
check "ocw-desktop keeps the caller's scratch XDG_DATA_HOME" grep -q "^XDG_DATA_HOME=$scratch/fresh-data$" "$scratch/desktop.env"

# 3. OCW_VR_FRESH=DIR: fresh dirs for ocw-desktop only.
rm -f "$scratch/desktop.env"
out=$(run_script OCW_VR_FRESH="$scratch/vr-fresh" scripts/vr-wivrn.sh run 2>&1) || { echo "$out"; fail=1; }
check "OCW_VR_FRESH gives ocw-desktop a fresh data dir" grep -q "^XDG_DATA_HOME=$scratch/vr-fresh/data$" "$scratch/desktop.env"
check "OCW_VR_FRESH gives ocw-desktop a fresh config dir" grep -q "^XDG_CONFIG_HOME=$scratch/vr-fresh/config$" "$scratch/desktop.env"
check "OCW_VR_FRESH made the dirs" test -d "$scratch/vr-fresh/state"
check "no flatpak call saw the fresh dirs" bash -c "! grep -q 'vr-fresh' '$scratch/calls.log'"

if [ "$fail" = 0 ]; then echo "test-vr-wivrn-script: ok"; else echo "test-vr-wivrn-script: FAILED"; fi
exit $fail
