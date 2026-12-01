#!/usr/bin/env bash
# The portrait scene's golden images (spec 9.2.1 P1): renders the three
# seeded looks with `ocw-portrait render --seed N --helmet-off` on Mesa's
# software Vulkan (lavapipe – the deploy server's renderer, the GPU
# unused), each twice (the same look twice must give the same pixels),
# and compares them with assets/test/portrait-golden/seed-N-512.png: at
# most 2 % of the pixels may differ by more than 8 levels (lavapipe and
# GPUs differ a little). Also prints the time and the peak memory of every
# run (the P1 measurement).
#
#   scripts/test-portrait.sh            # make test-portrait
#   UPDATE=1 scripts/test-portrait.sh   # take the new renderings as golden
#   OCW_PORTRAIT_GPU=1 ...              # on the GPU instead of lavapipe
set -euo pipefail
cd "$(dirname "$0")/.."
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
CARGO=${CARGO:-cargo}
OUT=${OUT:-test-output/portrait/golden-run}
GOLD=assets/test/portrait-golden

export WGPU_BACKEND=vulkan RUST_LOG=${RUST_LOG:-info,wgpu=warn,naga=warn}
if [ "${OCW_PORTRAIT_GPU:-0}" != 1 ]; then
  # Only Mesa's lavapipe is loaded: the GPU is not touched at all.
  icd=$(find /usr/share/vulkan/icd.d /etc/vulkan/icd.d -name 'lvp_icd*.json' 2>/dev/null | head -n 1 || true)
  if [ -n "$icd" ]; then
    export VK_ICD_FILENAMES=$icd VK_DRIVER_FILES=$icd
  fi
  export WGPU_ADAPTER_NAME=${WGPU_ADAPTER_NAME:-llvmpipe}
fi

$CARGO build --release -p ocw-portrait
BIN=target/release/ocw-portrait
mkdir -p "$OUT"
fail=0
for s in 1 2 3; do
  dir=$OUT/seed-$s
  rm -rf "$dir"
  mkdir -p "$dir"
  # ocw-portrait prints each rendering's time, the time since its start,
  # its peak memory and threads.
  if ! "$BIN" render --seed "$s" --helmet-off --repeat 3 --out "$dir" >"$dir/out.txt" 2>"$dir/log.txt"; then
    echo "seed $s: the rendering failed (or two renderings differ):"
    tail -n 20 "$dir/log.txt"
    fail=1
    continue
  fi
  grep -E '^portrait|since the start' "$dir/out.txt" | sed "s/^/seed $s: /"
  grep -iE 'AdapterInfo|adapter' "$dir/log.txt" | head -n 1 | sed "s/^/seed $s: /"
  new=$(find "$dir" -name '*-512.png' | head -n 1)
  golden=$GOLD/seed-$s-512.png
  if [ "${UPDATE:-0}" = 1 ]; then
    mkdir -p "$GOLD"
    cp "$new" "$golden"
    echo "seed $s: golden image updated ($golden)"
  elif [ ! -f "$golden" ]; then
    echo "seed $s: no golden image $golden (UPDATE=1 makes it)"
    fail=1
  elif ! "$BIN" compare "$golden" "$new"; then
    fail=1
  fi
done
if [ "$fail" = 0 ]; then
  echo "portrait golden images: OK"
else
  echo "portrait golden images: FAILED"
fi
# The worker's hand-over against a fake accounts service (P4).
if ! python3 scripts/test-portrait-worker.py --bin "$BIN" --out "$OUT/worker"; then
  fail=1
fi
exit "$fail"
