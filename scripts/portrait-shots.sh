#!/usr/bin/env bash
# Portrait pictures (spec 9.2.1 P1) on lavapipe: varied seeded looks
# (made-up riders), each transparent and on the account page's light and
# dark backdrops, into test-output/portrait/shots/.
set -uo pipefail
cd "$(dirname "$0")/.."
export WGPU_BACKEND=vulkan WGPU_ADAPTER_NAME=llvmpipe RUST_LOG=warn
icd=$(find /usr/share/vulkan/icd.d -name 'lvp_icd*.json' | head -n 1)
[ -n "$icd" ] && export VK_ICD_FILENAMES=$icd VK_DRIVER_FILES=$icd
B=target/release/ocw-portrait
O=test-output/portrait/shots
rm -rf "$O"
mkdir -p "$O"
shot() { # name, render args...
  local name=$1
  shift
  local d=$O/$name
  mkdir -p "$d"
  "$B" render "$@" --out "$d" | grep -E '^portrait|since' | sed "s/^/$name: /"
  local p
  p=$(find "$d" -name '*-512.png' | head -n 1)
  "$B" backdrop "$p" "$O/$name-light.png"
  "$B" backdrop "$p" "$O/$name-dark.png" --dark
  cp "$p" "$O/$name-transparent.png"
}
for s in 4 5 6 7 8 9; do shot "seed-$s" --seed "$s" --helmet-off; done
shot seed-5-helmet --seed 5 --kit helmet-aero-road
shot seed-7-cap --seed 7 --helmet-off --kit cap-cotton,jersey-long-sleeve
ls "$O"
