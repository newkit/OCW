#!/usr/bin/env bash
# Settings -> Trainer -> Heart-rate sensor without hardware (spec 3.4.2): runs the
# desktop app headless (drive.sh, X11 or Wayland) with a simulated ANT stick
# (`--ant-sim`) and a simulated Bluetooth stack (`--ble-sim`, so no real
# device in range is touched) and screenshots each step, in three runs with
# three different riders (look, kit, bike):
#
#   A  the key is set: Settings with its Heart-rate sensor item, the page
#      unpaired, Discover with ANT+ and Bluetooth straps found at once, a
#      found ANT+ strap's page, paired (state, heart rate), the ride's HUD;
#   B  no ANT+ key: the page says so (and where the how-to is), Discover
#      finds the Bluetooth strap only; paired over Bluetooth;
#   C  a paired Bluetooth strap reconnects at the start: its page, in a
#      phone-sized portrait window.
#
#   scripts/test-hr-sensor.sh [shot|shot-wayland] [OUT_DIR]
#
# Each run has its own config and data directories (OCW_CONFIG_DIR,
# OCW_DATA_DIR). The network key is the made-up test key, not the ANT+ key
# (the simulated stick takes any key; the ANT+ key is never in this
# repository, spec 14 Phase 17 Q1 (b)).
set -euo pipefail
export LC_NUMERIC=C
cd "$(dirname "$0")/.."
mode=${1:-shot}
out=${2:-${TMPDIR:-/tmp}/ocw-hr-sensor}
rm -rf "$out"
mkdir -p "$out"
export OCW_SIZE=${OCW_SIZE:-1600x900}
KEY="0A1B2C3D4E5F6071" # made up (ocw_devices::ant::NetworkKey::TEST)
BLE="Made-up HR 0002:-58:77,Made-up Arm Band:-71:64"

# run NAME RIDERS_TOML SECRETS DEVICES_TOML SECONDS ARGS... (the timeline
# in the global array `at`).
run() {
  local name=$1 riders=$2 secrets=$3 devices=$4 secs=$5
  shift 5
  local dir="$out/$name"
  mkdir -p "$dir/config" "$dir/data"
  printf '%s' "$riders" >"$dir/config/riders.toml"
  if [ -n "$secrets" ]; then
    printf '%s' "$secrets" >"$dir/config/secrets.toml"
    chmod 600 "$dir/config/secrets.toml"
  fi
  if [ -n "$devices" ]; then printf '%s' "$devices" >"$dir/config/devices.toml"; fi
  OCW_CONFIG_DIR="$dir/config" OCW_DATA_DIR="$dir/data" \
    .claude/skills/run-ocw/drive.sh "$mode" "$out/$name-end.jpg" "$secs" -- \
    --bots 2 "$@" "${at[@]}" >"$dir/drive.txt" 2>&1 || {
    tail -40 "$dir/drive.txt"
    return 1
  }
  grep -hE "ANT|ant\.|hr\.|heart|devices|window system" "$dir/drive.txt" | grep -v "$KEY" | tail -30 || true
}

# A: Bea Climber – slim, auburn hair, gravel bike in green, chevron kit.
at=(
  --at "2=menu open"
  # Resume, Ride, World, Workshop, Navi, Settings.
  --at "2.4=menu down" --at "2.6=menu down" --at "2.8=menu down" --at "3.0=menu down" --at "3.2=menu down"
  --at "3.5=menu select"
  # Account, Controls, Trainer, Audio, Display, Heart-rate sensor.
  --at "3.9=menu down" --at "4.1=menu down" --at "4.3=menu down" --at "4.5=menu down" --at "4.7=menu down"
  --at "5.5=screenshot $out/A-1-settings.png"
  --at "6=menu select"
  --at "7=screenshot $out/A-2-unpaired.png"
  # Discover sensors: the scan of ANT+ and Bluetooth, the list.
  --at "7.5=menu select"
  --at "11=screenshot $out/A-3-discover-mixed.png"
  --at "11.5=menu hr-sensor 1"
  --at "12.5=screenshot $out/A-4-found-sensor.png"
  --at "13=hr.pair ant:120:23456:1"
  --at "13.2=menu hr"
  --at "17=screenshot $out/A-5-paired-ant.png"
  --at "17.5=hr.status"
  --at "18=menu close"
  --at "21=screenshot $out/A-6-ride-hud.png"
)
run A "active = \"Bea Climber\"
[[rider]]
name = \"Bea Climber\"
weight_kg = 58.0
height_cm = 166.0
bike = \"gravel\"
frame_color = \"#2E7D32\"
jersey_color = \"#FDD835\"
kit = \"chevrons\"
kit_second = \"#1E1E22\"
helmet_color = \"#E53935\"
body_build = \"slim\"
skin = 2
hair = 3
hair_color = \"#8D3B1F\"
glasses = 1
" "[ant]
network_key = \"$KEY\"
" "" 120 --ant-sim "hr:23456:128,hr:34567:141" --ble-sim "$BLE"

# B: Cem Sprinter – strong, dark skin, short black hair, road bike in red.
at=(
  --at "2=menu hr"
  --at "3=screenshot $out/B-1-no-ant-key.png"
  --at "3.5=hr.scan"
  --at "3.7=menu hr-scan"
  --at "6.5=screenshot $out/B-2-discover-bluetooth-only.png"
  --at "7=hr.pair 1"
  --at "7.2=menu hr"
  --at "11=screenshot $out/B-3-paired-bluetooth.png"
)
run B "active = \"Cem Sprinter\"
[[rider]]
name = \"Cem Sprinter\"
weight_kg = 86.0
height_cm = 188.0
bike = \"road-aero\"
frame_color = \"#C62828\"
jersey_color = \"#1565C0\"
kit = \"band\"
kit_second = \"#FFFFFF\"
helmet_color = \"#111111\"
body_build = \"strong\"
skin = 8
hair = 1
hair_color = \"#141414\"
" "" "" 70 --ant-sim "hr:23456:128" --ble-sim "$BLE"

# C: Dee Tempo – the paired Bluetooth strap reconnects at the start; a
# phone-sized portrait window.
at=(
  --at "4=menu hr"
  --at "8=screenshot $out/C-1-reconnected-portrait.png"
)
OCW_SIZE=540x1170 run C "active = \"Dee Tempo\"
[[rider]]
name = \"Dee Tempo\"
weight_kg = 67.0
height_cm = 175.0
bike = \"tt\"
frame_color = \"#6A1B9A\"
jersey_color = \"#FF7043\"
kit = \"gradient\"
kit_second = \"#6A1B9A\"
helmet_color = \"#F2F2EE\"
skin = 5
hair = 5
hair_color = \"#D9B26F\"
glasses = 2
" "" "heart_rate = \"sim/dev_00_00_00_00_01_01\"

[[device]]
id = \"sim/dev_00_00_00_00_01_01\"
name = \"Made-up HR 0002\"
kind = \"hr\"
" 50 --no-ant --ble-sim "$BLE"

ls "$out"
