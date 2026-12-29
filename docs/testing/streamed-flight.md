# Flying over the Alb valley

This [camera path](alb-ridge.campath) crosses 7.73 km of streamed terrain
in 89 seconds. It starts above the Alb, climbs through a side valley and
turns west over the ridge. The camera moves independently of the rider.
The HUD speed belongs to the rider.

The [shorter path](alb-crest.campath) follows the crest at 49.2 km/h.
It samples the same spline between seconds 54 and 68, then flies those
1,216 metres in 89 seconds. This checks how a slower approach affects
the time available to prepare the next stand of trees.

## Repeating a pass

Build each revision with `cargo build --locked --release -p ocw-desktop`.
Keep the executables and their checksums. Serve a local mirror of signed
Earth 2026.12.22.2 with byte ranges, including the referenced manifests
and objects. The path uses the 32N ride frame of this world. The game
server runs locally.

With `SITE` pointing to the fixture directory containing `worlds/earth/`,
start the file server in a separate terminal.

```sh
python3 scripts/web-serve.py --dir "${SITE:?Set SITE to the fixture directory}" --bind 127.0.0.1 --port 38365
```

Run this example in Bash at the repository root on an idle desktop.
Use a fresh output directory for each pass and the same warmed world
cache. Keep the display resolution, graphics device, weather, camera,
traffic and frame counters fixed. Alternate builds in A, B, B, A order.
Run the two presets as separate experiments.

```bash
flight_pass() {
  local exe=$1 preset=$2 out root gps
  local route first
  case "${3:-valley}" in
    valley) route=alb-ridge; first='5450 485 7850 230 -8' ;;
    crest) route=alb-crest; first='2505.521 726.38 8253.129 -9.052 6.821' ;;
    *) return 2 ;;
  esac
  root=http://127.0.0.1:38365/worlds/earth/versions/2026.12.22.2.json
  gps=48.7941133,8.4145829
  out=$(mktemp -d) || return
  printf 'Output in %s\n' "$out"
  mkdir "$out/config" || return
  printf '[settings.net]\nserver = "testing"\npublic_server = "off"\n' >"$out/config/ocw.toml"
  curl -fsS "$root" -o "$out/root.json" || return
  echo "17ebb89e326bf4b9631a66fd8ac19706834c558ac977a4b69d23579d86ab6d48  $out/root.json" |
    sha256sum -c - || return
  local -a entry checks
  local view materials t
  case "$preset" in
    low)
      entry=(--start-room --at "0.5=world.open $root#$gps --at $gps")
      view=preset
      materials=off
      ;;
    high)
      entry=(--world "$root#$gps" --start-at "$gps" --free-ride)
      view=8
      materials=${OCW_MATERIALS:?Set OCW_MATERIALS to the material library}
      ;;
    *) return 2 ;;
  esac
  for t in {26..106..10}; do checks+=(--at "$t.25=camera.path add"); done
  for t in {32..102..10}; do checks+=(--at "$t.5=world.stream" --at "$t.6=far.view"); done
  OCW_CONFIG_DIR="$out/config" OCW_AUDIO=off OCW_MATERIALS="$materials" \
  OCW_WEATHER_OFFLINE=1 OCW_ROUTE_LIBRARY=off OCW_TEST_OUTPUT=off \
  OCW_WORLD_CATALOGUE=http://127.0.0.1:9/worlds/catalogue.json \
  "$exe" --fullscreen --no-vsync --no-args-file --virtual --no-audio --no-ant \
    --account-server off --real-weather false --record false --name "OCW Valley Test" \
    --power 0 --bots 0 --random-start false --log-fps 10 "${entry[@]}" \
    --gpu-times on --perf-log "$out/gpu" --cmd "quality $preset" \
    --cmd 'fps on' --cmd 'perf graph on' --cmd 'traffic ufo off' \
    --cmd 'traffic road off' --cmd 'traffic air off' --cmd "view $view auto off" \
    --cmd 'camera.fov 58' --at "10.5=camera.path key $first" \
    --at "10.6=camera.path key $first" \
    --at '10.75=camera.path play --seconds 14 --ease linear' \
    --at '14.5=time 2026-06-20 11:00' --at '14.6=time pause' \
    --at '14.7=weather clear wind=2 gust=2 dir=247.5 temp=17' \
    --at '15=fps on' --at '15.1=perf graph on' \
    --at "17=camera.path load $PWD/docs/testing/$route.campath" \
    --at '21=world.stream' --at '21.1=far.view' --at '21.2=view' \
    --at '23=perf counters on' --at '24=perf counters kinds' \
    --at '24.5=camera.path play --seconds 89 --ease linear' \
    --at '27.5=perf start' "${checks[@]}" --at '108.5=perf stop' \
    --at "110=perf save $out/perf" --at "110.3=camera.path save $out/check.campath" \
    --at '111=far.view' --at '111.1=world.stream' --at "112=screenshot $out/ride.png" \
    --at '118=quit' >"$out/app.log" 2>&1 || return
  python3 scripts/ocw_profile.py pacing "$out/perf/frames.json" --start 10 --end 80 || return
  python3 - "$out/perf/frames.json" <<'PY'
import json, sys
with open(sys.argv[1]) as source:
    data = json.load(source)
frames = (dict(zip(data["frame_columns"], row)) for row in data["frames"])
times = {f["index"]: f["dt_ms"] for f in frames if 10 <= f["t_s"] < 80}
tiles = [ms for i, kind, ms, *_ in data["markers"] if i in times and kind == "tile"]
print("Frames over 16.67 ms", sum(dt > 1000 / 60 for dt in times.values()))
print("Tile count, total and longest in ms", len(tiles), round(sum(tiles), 2), max(tiles, default=0))
PY
}
flight_pass target/release/ocw-desktop low
```

For High, export `OCW_MATERIALS` with the path to the same material
library for both builds and call `flight_pass target/release/ocw-desktop high`.
For the slower flight call `flight_pass target/release/ocw-desktop high crest`.

Check the GPU name, quality, selected distance and stream counts in
`app.log`. Reject a run with failed fetches, a camera tile missing in
flight or competing work. Compare the last nine keys of `check.campath`
across passes. Allow for the distance the camera travels between frames
at each checkpoint. Keep the screenshot outside the timing window.

## Reading the result

Compare frames at `10 <= t_s < 80`. Verify that the ring still contains
that interval and match the GPU frame numbers to the recorded
indices. Report frame rate, percentiles and counts over both the 60 and
30 fps budgets. Check the memory and pipeline limits in `perf.json`
separately. The app evaluates those over its own reporting interval.

The `tile` markers time work on the main thread. The renderer copies the
buffers later and reports its last completed frame, so check the adjacent
frames too. In particular inspect the large uploads near 25.25, 37.35 and
75.66 seconds. The wall-clock frame times include stalls even when a
short-lived renderer counter was missed between samples. Compare the
whole interval as well as those three locations.

## Isolating main-thread costs

On 29 December 2026, four Low passes compared `334b1669c` with just the
new leaf sampling and worker changes. Both used the original vertex
writer. The desktop ran in fullscreen on a Radeon RX 7700S with RADV
(Mesa 26.3.2, Vulkan). The renderer reported 2560 × 1600 physical pixels.
`perf.json` reports the logical window size, 1920 × 1200.

All four passes loaded 169 tiles and dropped 92. The camera positions
differed by at most 0.58 m across the nine checkpoints. The 70-second
windows contained 58,094 frames with matching GPU samples. Each had
32 main-thread `tile` markers.

| Pass | FPS | p95 (ms) | p99 (ms) | Frames over 16.67 ms | Tile work (ms) | Longest tile (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Main | 209.09 | 5.61 | 7.61 | 7 | 87.54 | 7.55 |
| Workers | 207.06 | 5.86 | 7.31 | 5 | 9.05 | 0.54 |
| Workers | 207.45 | 5.79 | 7.25 | 5 | 8.71 | 0.42 |
| Main | 206.34 | 5.94 | 7.59 | 7 | 82.25 | 7.08 |

The workers do the conversion while building the meshes. Main-thread
tile work fell 89.5% and average FPS changed by −0.2%. The worst
frame around the climb at 37.35 seconds still took 24–28 ms.

In separate diagnostic runs, applying world details across ten updates
took 16.52 ms on the baseline and 6.01 ms with the new sampler. On
206 streamed tiles, all 515,000 leaf cells matched the prior algorithm.
The mean of the per-tile median times over eight interleaved rounds
on the same machine fell from 314 to 78 microseconds.

## Flight with the one-pass vertex writer

The next four Low passes added the vertex writer and compared with the
same upstream build. Both executables kept the 8 km view, original
vegetation, materials and lighting of that preset. No screenshots
or CPU stack samples were taken during the timed interval.

| Pass | FPS | p95 (ms) | p99 (ms) | Frames over 16.67 ms | Tile work (ms) | Longest tile (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Patched | 207.75 | 5.79 | 6.95 | 2 | 8.85 | 0.41 |
| Main | 207.49 | 5.80 | 7.58 | 7 | 81.96 | 6.96 |
| Main | 207.59 | 5.78 | 7.50 | 8 | 85.51 | 7.67 |
| Patched | 208.73 | 5.60 | 6.72 | 1 | 9.14 | 0.51 |

The 58,209 measured frames all had GPU samples. The nine camera
checkpoints agreed within 0.44 m. All four runs loaded 169 tiles,
dropped 92 and passed the built-in checks. Each build contributed
140 seconds. Frames over the 60 FPS budget fell from 15 to 3, with
no frames over the 30 FPS budget. Mean FPS was 207.5 and 208.2.

For each of three upload locations selected before the comparison,
take the longest wall-clock frame from 0.26 seconds before to 0.31
seconds after it. Averaging the two passes per build gives the
following times.

| Time in recording | Main (ms) | Patched (ms) |
| --- | ---: | ---: |
| 25.25 s | 22.83 | 7.42 |
| 37.35 s | 23.60 | 14.90 |
| 75.66 s | 23.14 | 17.17 |

The largest remaining pause occurred near 27 seconds in both patched
runs. These measurements cover one fast traversal of a warmed local
mirror on one GPU. They do not predict download time or other hardware.

## What changed on High

The first High comparison kept the same three changes as the second
Low test. The route and speed mattered. Across the fast valley flights
the worst frame **grew in every pair**, even while the 99th percentile
improved. The slower flight had no such regression in either pair.

| Route and build | Passes | Mean FPS | p50 (ms) | p99 (ms) | Mean of worst frames (ms) | Over 16.67 ms | Over 33.33 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Valley, main | 4 | 104.89 | 10.52 | 21.88 | 45.10 | 830 | 34 |
| Valley, workers and vertex writer | 4 | 107.00 | 11.05 | 15.29 | 58.12 | 117 | 15 |
| Crest, main | 2 | 123.83 | 5.87 | 18.11 | 35.90 | 216 | 3 |
| Crest, workers and vertex writer | 2 | 125.09 | 5.88 | 15.03 | 24.09 | 21 | 0 |

These are averages of per-pass rates and frame statistics. Counts in
the last two columns are totals. The valley ran A, B, B, A then B, A,
A, B. The crest ran A, B, B, A. A was upstream. Each crest pass loaded
121 tiles and dropped 37. The same nine checkpoints agreed within
0.51 m on the crest and within 3.05 m in each valley series.

### Looking inside a slow frame

Two separate CPU sampling runs covered the same 13 seconds over the
ridge. The mesh allocator appeared in 496 of 14,258 samples on main
and 140 of 14,630 with the changes. Reallocations appeared in 188 of
434 and 208 of 448 samples inside `draw_close`, respectively. These
are inclusive samples across threads. They overlap and cannot be
added to estimate a frame time.

On the fast route the longest frames of the four trial runs landed
near 58 seconds. The game loop took 55–62 ms there. With additional
timers the slow frames moved. Three frames over 33 ms included
27–33 ms inside `close_plants`. When the camera catches a background
build, a missing tree inside the visible radius forces a synchronous
build of the entire group to prevent a gap.
