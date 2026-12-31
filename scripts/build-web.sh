#!/usr/bin/env bash
# Builds the browser app (spec §14 Phase 10, B1 / B7 / B8a) into target/web/:
#   ocw_web_bg.wasm, ocw_web.js                 the WebGPU build
#   ocw_web_webgl2_bg.wasm, ocw_web_webgl2.js   the WebGL 2 build (B7)
#   ocw_web_webxr_bg.wasm, ocw_web_webxr.js     the WebXR build (spec §14
#                                               Phase 14, 14I W1: WebGL 2
#                                               with the feature webxr; only
#                                               with WEB_GPU=…webxr, `make web-xr`)
#   index.html (loads the one the browser can run), config.json (the page
#   configuration, B8a), sizes.txt,
#   ocw-voice.js and livekit-client.umd.js (voice, B5), ocw-gpu.js (the GPU
#   choice and the WebGPU watchdog, B7), ocw-log.js (the page log, 10G),
#   ocw-xr.js (the WebXR session, 14I), ocw-profile.js (the VR profile),
#   ocw-net-worker.js (WebTransport read off the render thread, 10G),
#   ocw-room-wait.js (waiting for a ride's room, spec 6.2),
#   ocw-old-maps.js (links to maps that are gone, spec 4.7.5),
#   ocw-junction.js (the junction choice is never covered, spec 2.2.1),
#   ocw-here.js (the location button, spec 3.2.9), ocw-look.js (look around with the phone),
#   materials/ (the material library's texture set, spec 4.6 *The browser's
#   texture set*: assets/materials-web/, made by
#   `scripts/fetch-materials.sh --web`; --preview makes it, the other
#   builds take it when it is there; without it the surfaces stay flat)
#
#   scripts/build-web.sh            the `web-release` profile (release, size-optimised)
#   scripts/build-web.sh --preview  the public preview (B8a, `make web-preview`)
#                                   into target/web-preview/: the
#                                   `web-preview-release` profile (fat LTO,
#                                   one codegen unit), the
#                                   `preview` feature (worlds signed by the web
#                                   preview's root only), wasm-opt required
#                                   (scripts/fetch-binaryen.sh), LiveKit's
#                                   JS SDK (voice on the public server)
#   WEB_PROFILE=dev scripts/build-web.sh   a quick debug build
#   WEB_GPU=webgpu scripts/build-web.sh    only one of the builds (webgpu,
#                                          webgl2, webxr; default: webgpu
#                                          and webgl2)
#   WEB_APP=workshop scripts/build-web.sh  the workshop app (spec 14 Phase 4,
#                                          4Q; `make workshop-web`) into
#                                          target/web-workshop/ (with --preview:
#                                          target/web-preview-workshop/):
#                                          ocw_workshop[_webgl2]_bg.wasm, its
#                                          index.html, ocw-gpu.js, the logo
#   WEB_KEEP_NAMES=1                       keep the name section (CPU profiles)
#   WEB_FEATURES=heap-map                  more features of the app (heap-map:
#                                          scripts/web-heap-map.py's build)
#   WEB_OUT=DIR, WEB_WASM_OPT="-O3"        another output directory, other
#                                          wasm-opt passes (default: -Oz for
#                                          the preview, -Os otherwise; off:
#                                          none)
#
# WebAssembly SIMD in both builds (spec 14 Phase 10, Q10 (a)): the target's
# rustflags in .cargo/config.toml (`+simd128`); a RUSTFLAGS in the
# environment replaces them, so the flag is added to it. Every release
# build checks that cargo's module uses SIMD (scripts/wasm_features.py); the
# page tells a browser without it that it is too old (ocw-gpu.js `simd`).
# After optimisation, scripts/wasm_simd_calls.py protects the release
# modules against incorrect SIMD inlining in WebKit (10G).
#
# Bevy chooses WebGPU or WebGL 2 when it is compiled (its shaders, limits
# and bind group layouts differ), so there are two modules: the `webgpu` /
# `webgl2` features of ocw-web.
#
# Toolchain: the rustup target wasm32-unknown-unknown (rust-toolchain.toml)
# and wasm-bindgen-cli of exactly the wasm-bindgen version in Cargo.lock:
#   cargo install wasm-bindgen-cli --version <version> --locked
# (`make deps-web` does that). wasm-opt (binaryen) runs on every release
# build (scripts/fetch-binaryen.sh fetches the pinned release when none is
# installed; required for --preview, else skipped with a warning when it
# cannot be had).
set -euo pipefail
# macOS runs this with bash 3.2 and BSD tools: no associative arrays or
# mapfile, no `stat -c`, and an empty array only as ${a[@]+"${a[@]}"}.
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

# Which app (4Q): the browser app (ocw-web) or the workshop app.
app=${WEB_APP:-web}
case $app in
  web) crate=ocw-web; base=ocw_web; suffix= ;;
  workshop) crate=ocw-workshop; base=ocw_workshop; suffix=-workshop ;;
  *) echo "WEB_APP: unknown $app (web, workshop)" >&2; exit 2 ;;
esac

preview=0
case ${1:-} in
  --preview) preview=1 ;;
  "") ;;
  *) echo "usage: scripts/build-web.sh [--preview]" >&2; exit 2 ;;
esac
if [ $preview = 1 ]; then
  profile=${WEB_PROFILE:-web-preview-release}
  out=${WEB_OUT:-target/web-preview$suffix}
  # The preview's trust roots are the browser app's (the workshop app
  # loads no worlds).
  features=,preview
  [ "$app" = workshop ] && features=
  opt_default=-Oz
else
  profile=${WEB_PROFILE:-web-release}
  # The old name of the profile (before v3.37).
  [ "$profile" = web ] && profile=web-release
  out=${WEB_OUT:-target/web$suffix}
  features=
  opt_default=-Os
fi
gpus=${WEB_GPU:-webgpu webgl2}
opt_passes=${WEB_WASM_OPT:-$opt_default}
# The version wasm-bindgen-cli must have: the crate's in Cargo.lock.
want=$(awk '/^name = "wasm-bindgen"$/ { getline; gsub(/version = |"/, ""); print; exit }' Cargo.lock)
have=$(wasm-bindgen --version 2>/dev/null | awk '{ print $2 }' || true)
if [ "$have" != "$want" ]; then
  echo "wasm-bindgen-cli $want needed (found: ${have:-none}):" >&2
  echo "  cargo install wasm-bindgen-cli --version $want --locked   (or: make deps-web)" >&2
  exit 1
fi

# wasm-opt: required for the preview, else used when it can be had (the
# pinned binaryen when none is installed).
wasm_opt=
if [ "$opt_passes" = off ]; then
  :
elif [ $preview = 1 ]; then
  wasm_opt=$(scripts/fetch-binaryen.sh)
elif [ "$profile" != dev ]; then
  # The pinned binaryen when none is installed (10G *Memory on phones*: the
  # test machines' modules were served without wasm-opt, a quarter bigger
  # than what the preview serves); without it the build goes on unoptimised.
  wasm_opt=$(scripts/fetch-binaryen.sh 2>/dev/null) ||
    { wasm_opt=; echo "warning: no wasm-opt (scripts/fetch-binaryen.sh failed): module not optimised" >&2; }
fi

if [ -n "${RUSTFLAGS:-}" ] && [[ "$RUSTFLAGS" != *simd128* ]]; then
  export RUSTFLAGS="$RUSTFLAGS -C target-feature=+simd128"
fi

t0=$(date +%s)
dir=$profile
[ "$profile" = dev ] && dir=debug
wasm=target/wasm32-unknown-unknown/$dir/$base.wasm

# A fresh build, but the published worlds (`make web-worlds`) stay.
mkdir -p "$out"
find "$out" -mindepth 1 -maxdepth 1 ! -name worlds -exec rm -rf {} +
# The name section (function names for the console's stack traces) is
# 60 % of the module: only debug builds keep it.
strip=(--remove-name-section --remove-producers-section)
[ "$profile" = dev ] && strip=()
# WEB_KEEP_NAMES=1: keep them in a release build too (a CPU profile of the
# page with function names, 10G *Draws by kind*; wasm-opt keeps them, -g).
[ -n "${WEB_KEEP_NAMES:-}" ] && strip=()
# A file's size in bytes (BSD wc pads it with spaces).
size() { echo $(( $(wc -c < "$1") )); }
names=()
before=() # each module's size before wasm-opt, in the order of names
for gpu in $gpus; do
  case $gpu in
    webgpu) name=$base ;;
    webgl2) name=${base}_webgl2 ;;
    webxr) [ "$app" = web ] || { echo "WEB_GPU=webxr: only the browser app" >&2; exit 1; }
      name=ocw_web_webxr ;;
    *) echo "WEB_GPU: unknown $gpu (webgpu, webgl2, webxr)" >&2; exit 1 ;;
  esac
  # The WebXR build is WebGL 2 with the session's eyes (14I W1).
  feat=$gpu
  [ "$gpu" = webxr ] && feat=webgl2,webxr
  t1=$(date +%s)
  cargo build -p "$crate" --target wasm32-unknown-unknown --profile "$profile" --features "$feat$features${WEB_FEATURES:+,$WEB_FEATURES}"
  # Q10 (a): the module uses SIMD (else a stray RUSTFLAGS / config dropped it).
  if [ "$profile" != dev ]; then
    python3 -I scripts/wasm_features.py "$wasm" --require simd128 >/dev/null
  fi
  # Both builds write the same file: bind each before the next build.
  wasm-bindgen --target web --no-typescript ${strip[@]+"${strip[@]}"} --out-name "$name" --out-dir "$out" "$wasm"
  before+=("$(size "$out/${name}_bg.wasm")")
  if [ -n "$wasm_opt" ]; then
    t2=$(date +%s)
    # The features rustc's wasm32 target enables (wasm-opt refuses a
    # module that uses one it was not told about).
    "$wasm_opt" $opt_passes --enable-bulk-memory --enable-nontrapping-float-to-int \
      --enable-sign-ext --enable-mutable-globals --enable-reference-types --enable-multivalue \
      --enable-simd ${WEB_KEEP_NAMES:+-g} -o "$out/${name}_bg.wasm" "$out/${name}_bg.wasm"
    echo "$gpu: wasm-opt $opt_passes $(( $(date +%s) - t2 )) s"
  fi
  # Safari's compiler breaks callers of small SIMD functions (10G *Safari
  # and small SIMD functions*); after wasm-opt, which removes the tails.
  if [ "$profile" != dev ]; then
    python3 -I scripts/wasm_simd_calls.py "$out/${name}_bg.wasm"
  fi
  echo "$gpu: $(( $(date +%s) - t1 )) s"
  names+=("$name")
done
if [ "$app" = workshop ]; then
  # The workshop app's page (4Q): its index.html and manifest, the browser
  # app's GPU choice, its own logo; no voice, worlds or XR.
  cp apps/workshop/web/index.html apps/workshop/web/manifest.webmanifest apps/web/web/ocw-gpu.js \
    artwork/logos/ocw-workshop.svg "$out/"
  [ -f artwork/logos/ocw-workshop-256.png ] && cp artwork/logos/ocw-workshop-256.png "$out/"
  if [ $preview = 1 ]; then
    printf '{\n  "channel": "preview",\n  "signin": ""\n}\n' > "$out/config.json"
  else
    printf '{\n  "channel": "dev"\n}\n' > "$out/config.json"
  fi
else
cp apps/web/web/index.html apps/web/web/ocw-voice.js apps/web/web/ocw-gpu.js apps/web/web/ocw-log.js apps/web/web/ocw-xr.js apps/web/web/ocw-profile.js apps/web/web/ocw-net-worker.js apps/web/web/ocw-room-wait.js apps/web/web/ocw-old-maps.js apps/web/web/ocw-junction.js apps/web/web/ocw-here.js apps/web/web/ocw-look.js artwork/logos/ocw.svg "$out/"
# Add to Home Screen (spec 3.2.3): the web app manifest and its icons (the
# Apple touch icon is ocw-256.png).
cp apps/web/web/manifest.webmanifest artwork/logos/ocw-256.png artwork/logos/ocw-512.png "$out/"
# The headings' open font for the page itself (spec 3.2.7 *Brand font*;
# the brand font is never part of the site).
mkdir -p "$out/fonts"
cp crates/ocw-render/assets/fonts/Oswald-Bold.ttf "$out/fonts/"
# The material library's textures: linked where the file system can.
if [ $preview = 1 ]; then
  scripts/fetch-materials.sh --web
fi
materials_key=
if [ -f assets/materials-web/index.json ]; then
  mkdir -p "$out/materials"
  cp -rl assets/materials-web/. "$out/materials/" 2>/dev/null || cp -r assets/materials-web/. "$out/materials/"
  materials_key='  "materials": "materials/",\n'
else
  echo "note: no assets/materials-web/ (scripts/fetch-materials.sh --web): the page draws flat surfaces"
fi
# The page configuration (B8a): the dev server's page keeps every option
# (no server / voice / sign-in keys); the preview's site assembly
# (scripts/web-preview-site.py) writes its own with the worlds and rides.
if [ $preview = 1 ]; then
  printf '{\n  "channel": "preview",\n  "worlds": "worlds/",\n'"$materials_key"'  "server": "",\n  "voice": "",\n  "signin": ""\n}\n' > "$out/config.json"
  # Voice with the public server (spec 11.5): the site rides together on
  # it with voice, so the preview needs LiveKit's JS SDK too (required).
  scripts/fetch-livekit-client.sh "$out"
else
  printf '{\n  "channel": "dev",\n'"$materials_key"'  "worlds": "worlds/"\n}\n' > "$out/config.json"
  # Voice (B5): LiveKit's JS SDK, pinned and hash-checked; without it the
  # page rides on, voice says "unavailable".
  scripts/fetch-livekit-client.sh "$out" ||
    echo "warning: livekit-client not fetched: voice is unavailable in this build" >&2
fi
fi

# Sizes (spec §14 Phase 10, 10C: ≤ 30 MB compressed).
mib() { case $1 in n/a) echo n/a ;; *) awk -v b="$1" 'BEGIN { printf "%.1f MiB", b / 1048576 }' ;; esac; }
{
  echo "profile: $profile${features:+ (features$features)}"
  [ -n "$wasm_opt" ] && echo "wasm-opt: $("$wasm_opt" --version) $opt_passes"
  echo "wasm features: +simd128 (Q10 (a); the page checks SIMD before it loads a module)"
  [ "$profile" != dev ] && echo "small SIMD functions: padded (WebKit bug 316918, scripts/wasm_simd_calls.py)"
  for i in "${!names[@]}"; do
    name=${names[$i]}
    bin=$out/${name}_bg.wasm
    raw=$(size "$bin")
    gz=$(( $(gzip -9 -c "$bin" | wc -c) ))
    br=$(python3 -I -c 'import sys
try:
    import brotli
except ImportError:
    print("n/a"); sys.exit()
print(len(brotli.compress(open(sys.argv[1], "rb").read(), quality=11)))' "$bin" 2>/dev/null || echo n/a)
    [ "$br" = n/a ] && command -v brotli >/dev/null && br=$(( $(brotli -c -q 11 "$bin" | wc -c) ))
    [ -n "$wasm_opt" ] && echo "${name}_bg.wasm before wasm-opt: ${before[$i]} bytes ($(mib "${before[$i]}"))"
    echo "${name}_bg.wasm raw: $raw bytes ($(mib "$raw"))"
    echo "${name}_bg.wasm gzip -9: $gz bytes ($(mib "$gz"))"
    echo "${name}_bg.wasm brotli -q 11: $br bytes ($(mib "$br"))"
    echo "$name.js: $(size "$out/$name.js") bytes"
  done
  echo "build: $(( $(date +%s) - t0 )) s"
} | tee "$out/sizes.txt"
if [ $preview = 1 ]; then
  echo "built $out/ (the site: make web-preview-site)"
elif [ "$app" = workshop ]; then
  echo "built $out/ (serve it: make workshop-web-serve)"
else
  echo "built $out/ (serve it: make web-serve)"
fi
