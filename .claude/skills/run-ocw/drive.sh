#!/usr/bin/env bash
# Drive the Open Cycling World apps headlessly. Run from the repository root.
#
#   drive.sh shot OUT.jpg [DELAY_S] [-- desktop args...]
#       Launch the desktop app on a virtual X11 display (Xvfb, software Vulkan),
#       ride for DELAY_S seconds (default 8), save a screenshot to OUT.jpg, exit.
#       JPEG (quality 90, time and build in EXIF); an OUT.png is lossless PNG
#       (time and build in text chunks).
#       Extra args go to ocw-desktop, e.g. --cmd "teleport 1.2" --cmd "console open".
#       The app log is written next to the screenshot as OUT.log.
#   drive.sh shot-wayland OUT.jpg [DELAY_S] [-- desktop args...]
#       Same, but on a headless Wayland compositor (weston) instead of X11.
#   drive.sh video OUT.mp4 [SECONDS] [-- desktop args...]
#       Record SECONDS (default 6) of riding on X11 as a smooth 25 fps video:
#       the app saves every frame itself with game time advancing exactly
#       1/25 s per frame (--capture), however slowly it renders, and the game
#       sound rendered in step with the frames; ffmpeg encodes (H.264 CRF 18,
#       AAC 192k, creation time and build from the app's metadata.txt).
#       Rides 3 s of game time first. Also writes OUT.jpg (last frame), OUT.log.
#   OCW_CAPTURE_FPS=N records and encodes N fps instead of 25;
#   OCW_CAPTURE_PNG=1 keeps the last frame as a lossless OUT.png too;
#   OCW_VIDEO_TIMEOUT=SECONDS (default 1500) ends a video run that hangs.
#   Every video is checked for flashes (scripts/flash_detect.py, spec 11.4
#   *Flash check*): a patch that blinks for one or two frames and comes
#   back. It warns (the list, VIDEO.flashes.json); OCW_FLASH_CHECK=fail
#   fails the run, OCW_FLASH_CHECK=off skips it.
#   Size: OCW_SIZE=WIDTHxHEIGHT (default 2560x1440) sets the virtual screen
#   and the window, unless the desktop args give --window (then that size).
#   drive.sh video-wayland OUT.mp4 [SECONDS] [-- desktop args...]
#       Same on Wayland (headless weston).
#   Every successful shot/video is also archived (see archive() below) under
#   test-output/YYYY-MM-DD/ with commit and mode in the file name, plus a row
#   in test-output/index.md. OCW_TEST_OUTPUT=DIR changes the folder,
#   OCW_TEST_OUTPUT=off disables archiving.
#   drive.sh spike REPORT.json [-- spike args...]
#       Graphics spike benchmark (apps/spike, release build) on a headless
#       weston with the GPU renderer (real GPU required, e.g. on marge).
#       Writes REPORT.json, REPORT.png (last frame) and REPORT.log; archived.
#   drive.sh spike-video OUT.mp4 [SECONDS] [-- spike args...]
#       Smooth 25 fps video of the spike on the GPU (frame capture: game time
#       advances 1/25 s per frame, so it is not a benchmark). Archived.
#   drive.sh server [args...]
#       Run the headless game server, e.g. --bots 3 --seconds 10 --fast.
#   OCW_HDR=1 (shot, shot-wayland; ocw-desktop): also the picture before the
#       tonemapper, OUT.ocwhdr (linear 16-bit floats with a JSON header, spec
#       11.4 *HDR capture*; scripts/hdr_shot.py reads and compares it). OUT
#       must be a .png; the HUD and the FPS counter are off, so that the two
#       can be compared. It stays next to OUT and is not archived (30 MB at
#       1440p). The run fails when the view is not HDR (simple sky).
#   OCW_SHOT_TIMEOUT=SECONDS (default 300) ends a shot run that hangs.
#   OCW_APP=PATH runs that ocw-desktop binary (nothing is built, not even
#   the spike).
#   OCW_PROFILE=release runs the release build of ocw-desktop instead of the
#   debug build (faster rendering, e.g. for a client that records a real-time
#   video). OCW_FPS=0 hides the FPS counter, which every run shows by default
#   (the real render rate, also during --capture).
#   Folders: every run has its own empty config, data and activities folder
#   (removed at the end), but for those the caller names (OCW_CONFIG_DIR,
#   OCW_DATA_DIR, OCW_ACTIVITIES_DIR, or OCW_HOME for all three): never the
#   account's own settings, trainer, rides and photos (spec 11.4;
#   scripts/lib-test-folders.sh; OCW_TEST_FOLDERS=home with a scratch HOME).
set -euo pipefail
# Scratch (frames of video runs, a weston runtime dir) lives on a disk, not in
# the RAM-backed /tmp of the build machines, and is removed on exit (spec 11.2).
OCW_DRIVE_CLEAN=()
OCW_DRIVE_PIDS=()
mkscratch() { # NAME -> $scratch
  mkdir -p "${OCW_SCRATCH_DIR:-$HOME/.cache/ocw-scratch}"
  scratch=$(mktemp -d "${OCW_SCRATCH_DIR:-$HOME/.cache/ocw-scratch}/$1.XXXXXX")
  OCW_DRIVE_CLEAN+=("$scratch")
}
drive_cleanup() {
  [ -z "${weston_pid:-}" ] || kill "$weston_pid" 2>/dev/null || true
  rm -rf ${OCW_DRIVE_CLEAN[@]+"${OCW_DRIVE_CLEAN[@]}"}
}
trap drive_cleanup EXIT

[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"

APP_ENV=(WGPU_BACKEND=vulkan "RUST_LOG=${RUST_LOG:-info,wgpu=warn,naga=warn}")
# Xvfb has no DRI3, so a hardware Vulkan driver (RADV on marge) cannot present
# to it ("No DRI3 support detected", then no present modes): X11 runs use
# Mesa's lavapipe. Bevy picks the adapter before the window exists, so it
# would otherwise take the GPU whenever the user may open /dev/dri/renderD*.
# WGPU_ADAPTER_NAME=... overrides; OCW_X11_ADAPTER= (empty) leaves the choice to wgpu.
X11_ENV=()
x11_adapter=${WGPU_ADAPTER_NAME:-${OCW_X11_ADAPTER-llvmpipe}}
[ -n "$x11_adapter" ] && X11_ENV=("WGPU_ADAPTER_NAME=$x11_adapter")
# The app: ocw-desktop, or OCW_PACKAGE=ocw-studio for OCW Studio (shot,
# shot-wayland, video and video-wayland: the studio has the same
# --capture; spec §14 Phase 16, 16G).
PKG=${OCW_PACKAGE:-ocw-desktop}
# Test runs never play on a real speaker or open a real microphone (spec
# 11.4): the app's null audio backend (OCW_AUDIO=off, as --no-audio) and no
# sound server for its PulseAudio / PipeWire clients. OCW_AUDIO=on only for
# a deliberate audio hardware test.
if [ "${OCW_AUDIO:-off}" != on ]; then
  export OCW_AUDIO=off PULSE_SERVER=unix:/nonexistent/ocw-no-audio PIPEWIRE_REMOTE=ocw-no-audio
fi
# A run's own config, data and activities folders (spec 11.4).
. "$(dirname "$0")/../../../scripts/lib-test-folders.sh"
run_folders() {
  mkscratch folders
  own_test_folders "$scratch" || exit 2
}
# Debug (default) or release build of the app.
case "${OCW_PROFILE:-debug}" in
  release) BUILD_FLAGS=(--release); APP=./target/release/$PKG ;;
  *) BUILD_FLAGS=(); APP=./target/debug/$PKG ;;
esac
# OCW_APP=PATH runs a saved ocw-desktop binary instead (no build): before /
# after renders with another commit's build, e.g. the deployed main.
if [ -n "${OCW_APP:-}" ]; then
  APP=$OCW_APP
  cargo() { :; }
fi
# The FPS counter (real render rate) and its log line every 5 s, in every
# test picture unless OCW_FPS=0.
FPS_ARGS=(--cmd "fps on" --log-fps 5)
[ "${OCW_FPS:-1}" = 0 ] && FPS_ARGS=()

# The picture size: --window in the args, else $OCW_SIZE (default 1440p).
# Sets $width, $height and SIZE_ARGS (--window, unless the args have one).
pick_size() {
  local size=${OCW_SIZE:-2560x1440} prev=""
  SIZE_ARGS=()
  for a in "$@"; do
    [ "$prev" = "--window" ] && size=$a
    prev=$a
  done
  case " $* " in *" --window "*) ;; *) SIZE_ARGS=(--window "$size") ;; esac
  width=${size%x*}; height=${size#*x}
}

# Parses OUT [DELAY] [-- args...] into $out, $delay, $log and APP_ARGS.
parse_shot_args() {
  out=${1:?usage: drive.sh shot|shot-wayland OUT.jpg [DELAY_S] [-- args...]}; shift
  delay=8
  if [ $# -gt 0 ] && [ "$1" != "--" ]; then delay=$1; shift; fi
  [ "${1:-}" = "--" ] && shift
  pick_size "$@"
  HDR_ARGS=()
  if [ "${OCW_HDR:-0}" = 1 ]; then
    [[ $out == *.png ]] || { echo "OCW_HDR=1 needs a lossless OUT.png" >&2; exit 2; }
    hdr=${out%.png}.ocwhdr
    rm -f "$hdr"
    HDR_ARGS=(--screenshot-hdr --cmd "hud off"); FPS_ARGS=()
  fi
  APP_ARGS=(--screenshot "$out" --screenshot-delay "$delay" "${HDR_ARGS[@]}" "${FPS_ARGS[@]}" "${SIZE_ARGS[@]}" "$@")
  ARCHIVE_APP_ARGS=("$@")
  log="${out%.*}.log"
  rm -f "$out"
}

# Fails the run when a capture before the tonemapper (`shot.hdr`) has pixels
# that are not a number or infinite (spec 11.4 *HDR capture*): the app logs
# how many and where. The files stay, to look at.
hdr_check() {
  if sed 's/\x1b\[[0-9;]*m//g' "$log" | grep -E 'HDR capture .*pixels are not finite' >&2; then
    echo "a material draws pixels that are no light, see $log" >&2
    exit 1
  fi
}

# Fails a run whose map (`--world https://…`) was not loaded: the app then
# rides its built-in test route, and the pictures show the wrong place
# (spec 11.4 *Places on the earth*). With a server the server says the map.
world_check() {
  local prev="" spec="" a
  for a in "${APP_ARGS[@]}"; do
    case $a in --server|--join|--server=*|--join=*) return 0 ;; --world=*) spec=${a#--world=} ;; esac
    [ "$prev" = "--world" ] && spec=$a
    prev=$a
  done
  case $spec in *://*) ;; *) return 0 ;; esac
  # Read the log to the end. With pipefail, grep -q closing the pipe
  # after an early match can make sed fail with SIGPIPE on a long ride.
  sed 's/\x1b\[[0-9;]*m//g' "$log" | grep -E 'world package |world: a lean ride|world streaming: started with' >/dev/null || {
    echo "the map $spec was not loaded (the pictures show the built-in route), see $log" >&2
    sed 's/\x1b\[[0-9;]*m//g' "$log" | grep -E '^--world: |no longer available' >&2 || true
    exit 1
  }
}

# Says when the pictures show the light from before the light grid was there
# (spec 11.4 *Pictures wait for their light*): the app waits for it, but not
# for ever.
light_check() {
  sed 's/\x1b\[[0-9;]*m//g' "$log" | grep -E 'picture without the light grid' >&2 || true
}

# Checks the result and that the app ran on the expected window system.
report() {
  local expected=$1 status=$2
  [ "$status" -eq 0 ] || { echo "app failed, see $log" >&2; tail -20 "$log" >&2; exit 1; }
  [ -s "$out" ] || { echo "no screenshot written, see $log" >&2; exit 1; }
  world_check
  local actual
  actual=$(sed 's/\x1b\[[0-9;]*m//g' "$log" | grep -oE 'window_system="?[a-z0-9]+' | head -1 | cut -d= -f2 | tr -d '"' || true)
  [ "$actual" = "$expected" ] || {
    echo "expected window system '$expected', app reported '${actual:-nothing}'" >&2; exit 1; }
  echo "screenshot:    $out"
  if [ -n "${hdr:-}" ]; then
    [ -s "$hdr" ] || { echo "no HDR capture written, see $log" >&2; exit 1; }
    echo "HDR capture:   $hdr"
  fi
  echo "log:           $log"
  echo "window system: $actual"
  archive "$MODE" "$actual" "$out" "$log"
  sed 's/\x1b\[[0-9;]*m//g' "$log" | grep -E "console|joined session|rejected|ERROR|panicked" || true
  light_check
  hdr_check
}

# Parses OUT.mp4 [SECONDS] [-- args...] into $out, $seconds, $log, $shot,
# $frames and VIDEO_APP_ARGS.
parse_video_args() {
  out=${1:?usage: drive.sh video|video-wayland OUT.mp4 [SECONDS] [-- args...]}; shift
  seconds=6
  if [ $# -gt 0 ] && [ "$1" != "--" ]; then seconds=$1; shift; fi
  [ "${1:-}" = "--" ] && shift
  log="${out%.*}.log"; shot="${out%.*}.jpg"
  mkscratch frames; frames=$scratch
  pick_size "$@"
  VIDEO_APP_ARGS=(--capture "$frames" --capture-fps "${OCW_CAPTURE_FPS:-25}" --capture-seconds "$seconds" "${FPS_ARGS[@]}" "${SIZE_ARGS[@]}" "$@")
  ARCHIVE_APP_ARGS=(--capture-seconds "$seconds" "$@")
  rm -f "$out" "$shot"
  command -v ffmpeg >/dev/null || { echo "ffmpeg not installed (apt-get install ffmpeg)" >&2; exit 1; }
}

# H.264 settings of the encoded videos ("90 %": CRF 18; spec §11.4).
X264=(-c:v libx264 -preset "${OCW_X264_PRESET:-slow}" -crf 18 -pix_fmt yuv420p)
AAC=(-c:a aac -b:a 192k -ar 48000 -ac 2)

# Encodes the PNG frames of $1 (a --capture directory) into $2 at 25 fps,
# with the app's game sound (audio.wav) and metadata (metadata.txt) when
# there; else stamps the encoding time and $3 (software) as metadata.
encode_frames() {
  local dir=$1 dst=$2 software=$3 inputs=() maps=(-map 0:v:0) n=1 meta=()
  if [ -s "$dir/audio.wav" ]; then
    inputs+=(-i "$dir/audio.wav"); maps+=(-map 1:a:0 "${AAC[@]}"); n=2
  fi
  if [ -s "$dir/metadata.txt" ]; then
    inputs+=(-f ffmetadata -i "$dir/metadata.txt"); meta=(-map_metadata "$n")
  else
    meta=(-metadata "creation_time=$(date -u +%Y-%m-%dT%H:%M:%SZ)" -metadata "comment=$software")
  fi
  ffmpeg -loglevel error -y -framerate "${OCW_CAPTURE_FPS:-25}" -i "$dir/frame_%05d.png" "${inputs[@]}" "${maps[@]}" \
    "${X264[@]}" "${meta[@]}" -movflags +faststart "$dst"
}

# Looks for flashes in a video (spec 11.4 *Flash check*): warns, or fails
# with OCW_FLASH_CHECK=fail; OCW_FLASH_CHECK=off skips it.
flash_check() {
  local video=$1 mode=${OCW_FLASH_CHECK:-warn} rc=0
  [ "$mode" = off ] && return 0
  command -v python3 >/dev/null && command -v ffmpeg >/dev/null || return 0
  python3 "$(dirname "$0")/../../../scripts/flash_detect.py" "$video" --json "${video%.*}.flashes.json" \
    $([ "$mode" = fail ] && echo --fail) || rc=$?
  if [ "$rc" -eq 1 ]; then
    echo "flashes in $video (see ${video%.*}.flashes.json)" >&2
    exit 1
  fi
  [ "$rc" -eq 0 ] || echo "flash check did not run (exit $rc)" >&2
  return 0
}

# Encodes the captured frames and reports. $1: expected window system, $2: app exit status.
encode_video() {
  local expected=$1 status=$2 actual last t0
  [ "$status" -eq 0 ] || { echo "app failed, see $log" >&2; tail -20 "$log" >&2; exit 1; }
  last=$(find "$frames" -name 'frame_*.png' | sort | tail -1)
  [ -n "$last" ] || { echo "no frames captured, see $log" >&2; exit 1; }
  world_check
  if [ -s "$frames/still.jpg" ]; then cp "$frames/still.jpg" "$shot"; else shot="${out%.*}.png"; cp "$last" "$shot"; fi
  # OCW_CAPTURE_PNG=1: the last frame also as a lossless OUT.png (the look
  # suite's stills, spec 11.4 *Look suite*).
  [ "${OCW_CAPTURE_PNG:-0}" = 1 ] && cp "$last" "${out%.*}.png"
  t0=$(date +%s)
  encode_frames "$frames" "$out" "Open Cycling World"
  echo "encoded in:    $(( $(date +%s) - t0 )) s"
  rm -rf "$frames"
  actual=$(sed 's/\x1b\[[0-9;]*m//g' "$log" | grep -oE 'window_system="?[a-z0-9]+' | head -1 | cut -d= -f2 | tr -d '"' || true)
  [ "$actual" = "$expected" ] || {
    echo "expected window system '$expected', app reported '${actual:-nothing}'" >&2; exit 1; }
  echo "video:         $out ($(du -h "$out" | cut -f1))"
  echo "last frame:    $shot"
  echo "log:           $log"
  flash_check "$out"
  echo "window system: $actual"
  archive "$MODE" "$actual" "$out" "$shot" "$log"
  sed 's/\x1b\[[0-9;]*m//g' "$log" | grep -E "console|joined session|capture finished|rejected|ERROR|panicked" || true
  light_check
  hdr_check
}

# Starts a headless weston; sets $runtime and $socket. Stopped on exit.
start_weston() {
  # GPU renderer when the machine has a GPU render node: a Vulkan app on a
  # real GPU cannot present to a software-only (pixman) weston.
  local default=pixman
  [ -r /dev/dri/renderD128 ] && default=gl
  local logfile=$1 renderer=${2:-${WESTON_RENDERER:-$default}}
  command -v weston >/dev/null || { echo "weston not installed (apt-get install weston)" >&2; exit 1; }
  runtime=${XDG_RUNTIME_DIR:-}
  if [ -z "$runtime" ] || [ ! -w "$runtime" ]; then
    mkscratch runtime; runtime=$scratch; chmod 700 "$runtime"
  fi
  socket="ocw-wayland-$$"
  XDG_RUNTIME_DIR=$runtime weston --backend=headless --renderer="$renderer" \
    --socket="$socket" --width="${WESTON_WIDTH:-${width:-1280}}" --height="${WESTON_HEIGHT:-${height:-720}}" \
    --idle-time=0 >"$logfile" 2>&1 &
  weston_pid=$!
  for _ in $(seq 50); do [ -S "$runtime/$socket" ] && break; sleep 0.1; done
  [ -S "$runtime/$socket" ] || { echo "weston did not start, see $logfile" >&2; exit 1; }
}

# Copies the result (and its log) into the archive and adds an index row.
# $1: mode (shot, shot-wayland, video, video-wayland), $2: window system,
# remaining: files to archive.
archive() {
  local mode=$1 ws=$2; shift 2
  local root=${OCW_TEST_OUTPUT:-$PWD/test-output}
  [ "$root" = "off" ] && return 0
  local day sha dir stem f name saved=()
  day=$(date +%Y-%m-%d)
  if [ -n "${OCW_BUILD_ID:-}" ]; then
    # A copy made by scripts/remote.sh passes the commit it was copied from
    # (a stale .git there would name the wrong one).
    sha=${OCW_BUILD_ID// /-}
  elif sha=$(git rev-parse --short HEAD 2>/dev/null); then
    if [ -n "$(git status --porcelain --untracked-files=no 2>/dev/null)" ]; then sha="$sha-dirty"; fi
  else
    sha=nogit
  fi
  dir="$root/$day"
  mkdir -p "$dir"
  stem="$(date +%H%M%S)-$sha-$mode"
  for f in "$@"; do
    [ -f "$f" ] || continue
    name="$stem-$(basename "$f")"
    cp "$f" "$dir/$name"
    saved+=("$day/$name")
  done
  if [ ! -f "$root/index.md" ]; then
    printf '# OCW test output\n\n| Date | Time | Commit | Mode | Window system | App arguments | Files |\n|---|---|---|---|---|---|---|\n' >"$root/index.md"
  fi
  local links="" args
  for f in "${saved[@]}"; do links+="[$(basename "$f" | sed "s/^$stem-//")]($f) "; done
  args=$(printf '%s ' "${ARCHIVE_APP_ARGS[@]}" | sed 's/|/\\|/g; s/ *$//')
  printf '| %s | %s | %s | %s | %s | `%s` | %s|\n' "$day" "$(date +%H:%M:%S)" "$sha" "$mode" "$ws" \
    "${args:--}" "$links" >>"$root/index.md"
  echo "archived:      $dir/$stem-*"
}

cmd=${1:-}; shift || true
MODE=$cmd
ARCHIVE_APP_ARGS=()
case "$cmd" in
  shot)
    parse_shot_args "$@"
    run_folders
    cargo build -q "${BUILD_FLAGS[@]}" -p "$PKG" ${OCW_FEATURES:+--features "$OCW_FEATURES"}
    status=0
    timeout "${OCW_SHOT_TIMEOUT:-300}" xvfb-run -a -s "-screen 0 ${width}x${height}x24" \
      env -u WAYLAND_DISPLAY "${APP_ENV[@]}" "${X11_ENV[@]}" "$APP" "${APP_ARGS[@]}" \
      >"$log" 2>&1 || status=$?
    report x11 "$status"
    ;;
  shot-wayland)
    parse_shot_args "$@"
    run_folders
    cargo build -q "${BUILD_FLAGS[@]}" -p "$PKG" ${OCW_FEATURES:+--features "$OCW_FEATURES"}
    start_weston "${out%.*}.weston.log"
    status=0
    timeout "${OCW_SHOT_TIMEOUT:-300}" env -u DISPLAY XDG_RUNTIME_DIR="$runtime" WAYLAND_DISPLAY="$socket" \
      "${APP_ENV[@]}" "$APP" "${APP_ARGS[@]}" >"$log" 2>&1 || status=$?
    report wayland "$status"
    ;;
  video)
    parse_video_args "$@"
    run_folders
    cargo build -q "${BUILD_FLAGS[@]}" -p "$PKG" ${OCW_FEATURES:+--features "$OCW_FEATURES"}
    status=0
    timeout "${OCW_VIDEO_TIMEOUT:-1500}" xvfb-run -a -s "-screen 0 ${width}x${height}x24" \
      env -u WAYLAND_DISPLAY "${APP_ENV[@]}" "${X11_ENV[@]}" "$APP" "${VIDEO_APP_ARGS[@]}" \
      >"$log" 2>&1 || status=$?
    encode_video x11 "$status"
    ;;
  video-wayland)
    parse_video_args "$@"
    run_folders
    cargo build -q "${BUILD_FLAGS[@]}" -p "$PKG" ${OCW_FEATURES:+--features "$OCW_FEATURES"}
    start_weston "${out%.*}.weston.log"
    status=0
    timeout "${OCW_VIDEO_TIMEOUT:-1500}" env -u DISPLAY XDG_RUNTIME_DIR="$runtime" WAYLAND_DISPLAY="$socket" \
      "${APP_ENV[@]}" "$APP" "${VIDEO_APP_ARGS[@]}" >"$log" 2>&1 || status=$?
    encode_video wayland "$status"
    ;;
  spike)
    out=${1:?usage: drive.sh spike REPORT.json [-- args...]}; shift
    [ "${1:-}" = "--" ] && shift
    log="${out%.*}.log"; shot="${out%.*}.png"
    rm -f "$out" "$shot"
    ARCHIVE_APP_ARGS=("$@")
    cargo build -q --release -p ocw-spike
    WESTON_WIDTH=1920 WESTON_HEIGHT=1080 start_weston "${out%.*}.weston.log" gl
    status=0
    timeout 1800 env -u DISPLAY XDG_RUNTIME_DIR="$runtime" WAYLAND_DISPLAY="$socket" \
      WGPU_BACKEND=vulkan "RUST_LOG=${RUST_LOG:-info,wgpu=warn,naga=warn}" \
      ./target/release/ocw-spike --report "$out" --screenshot "$shot" "$@" >"$log" 2>&1 || status=$?
    [ "$status" -eq 0 ] || { echo "spike failed, see $log" >&2; tail -20 "$log" >&2; exit 1; }
    [ -s "$out" ] || { echo "no report written, see $log" >&2; exit 1; }
    sed 's/\x1b\[[0-9;]*m//g' "$log" | grep -E "AdapterInfo|window_system|initial tiles|report written|panicked|ERROR" | cut -c1-220 || true
    echo "report:        $out"
    archive spike wayland "$out" "$shot" "$log"
    ;;
  spike-video)
    out=${1:?usage: drive.sh spike-video OUT.mp4 [SECONDS] [-- args...]}; shift
    seconds=8
    if [ $# -gt 0 ] && [ "$1" != "--" ]; then seconds=$1; shift; fi
    [ "${1:-}" = "--" ] && shift
    log="${out%.*}.log"; shot="${out%.*}.png"
    mkscratch frames; frames=$scratch
    rm -f "$out" "$shot"
    ARCHIVE_APP_ARGS=(--capture-seconds "$seconds" "$@")
    cargo build -q --release -p ocw-spike
    WESTON_WIDTH=1920 WESTON_HEIGHT=1080 start_weston "${out%.*}.weston.log" gl
    status=0
    timeout 1800 env -u DISPLAY XDG_RUNTIME_DIR="$runtime" WAYLAND_DISPLAY="$socket" \
      WGPU_BACKEND=vulkan "RUST_LOG=${RUST_LOG:-info,wgpu=warn,naga=warn}" \
      ./target/release/ocw-spike --capture "$frames" --capture-seconds "$seconds" \
      --report "${out%.*}.json" "$@" >"$log" 2>&1 || status=$?
    [ "$status" -eq 0 ] || { echo "spike failed, see $log" >&2; tail -20 "$log" >&2; exit 1; }
    last=$(find "$frames" -name 'frame_*.png' | sort | tail -1)
    [ -n "$last" ] || { echo "no frames captured, see $log" >&2; exit 1; }
    cp "$last" "$shot"
    # The spike has no sound and writes no metadata: the encoding time.
    encode_frames "$frames" "$out" "Open Cycling World spike"
    rm -rf "$frames"
    echo "video:         $out ($(du -h "$out" | cut -f1))"
    archive spike-video wayland "$out" "$shot" "$log"
    ;;
  server)
    cargo run -q -p ocw-server -- "$@"
    ;;
  *)
    sed -n '2,30p' "$0"
    exit 2
    ;;
esac
