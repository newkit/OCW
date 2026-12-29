# Flying over the Alb valley

This [camera path](alb-ridge.campath) crosses 7.73 km of streamed terrain
in 89 seconds. It starts above the Alb, climbs through a side valley and
turns west over the ridge. The camera moves independently of the rider.
The HUD speed belongs to the rider.

The [shorter path](alb-crest.campath) follows the crest at 49.2 km/h.
It samples the same spline between seconds 54 and 68, then flies those
1,216 metres in 89 seconds. This checks how a slower approach affects
the time available to prepare the next stand of trees.

## Comparison with main

A is main at `91f4385ee`. B adds the performance changes in this branch.
Both builds include the HUD and graph changes in 13.19.
In 14 minutes of flight per build, the number of frames over 1/30 s
fell from 53 to six. The largest gain was in the long frames. On High
at 8 km, the median frame took 0.43 ms longer.

I used a Radeon RX 7700S with RADV (Mesa 26.3.2, Vulkan) in fullscreen
on 29 December 2026. The display ran at 2560 × 1600 physical pixels
and 165 Hz. `perf.json` reports 1920 × 1200 logical pixels.

Each pass contributes 70 seconds of continuous flight. The table gives
averages of per-pass rates and frame statistics. Times are milliseconds.
The two rightmost columns count all frames over 1/60 s and 1/30 s.
The game recorded GPU timestamps for all 204,852 frames.

| Route and preset | Build | Passes | FPS | p50 | p95 | p99 | Over 16.67 | Over 33.33 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Valley, High, 8 km | A | 4 | 104.59 | 10.75 | 14.93 | 21.76 | 835 | 26 |
| Valley, High, 8 km | B | 4 | 106.84 | 11.18 | 14.39 | 15.28 | 100 | 3 |
| Valley, Low, 8 km | A | 2 | 207.62 | 4.66 | 5.90 | 7.54 | 13 | 0 |
| Valley, Low, 8 km | B | 2 | 210.26 | 4.64 | 5.64 | 6.83 | 0 | 0 |
| Valley, High, 120 km | A | 2 | 88.60 | 11.81 | 16.27 | 23.38 | 579 | 12 |
| Valley, High, 120 km | B | 2 | 90.17 | 11.86 | 14.00 | 18.41 | 194 | 3 |
| Crest, High, 8 km | A | 2 | 122.44 | 5.88 | 14.52 | 17.84 | 214 | 5 |
| Crest, High, 8 km | B | 2 | 124.51 | 5.90 | 14.42 | 15.04 | 17 | 0 |
| Valley, High, 8 km, VSync | A | 2 | 96.97 | 11.97 | 15.25 | 22.80 | 465 | 10 |
| Valley, High, 8 km, VSync | B | 2 | 99.81 | 12.02 | 14.15 | 15.15 | 49 | 0 |

The first High block ran A, B, B, A and the second B, A, A, B.
The Low and VSync blocks used B, A, A, B. The crest and 120 km blocks
used A, B, B, A. I left VSync off except in the last block.

Across the eight High passes at 8 km, the p99 values were 21.54–21.98 ms
on A and 15.23–15.36 ms on B. Each build flew for 280 measured seconds.
Of those intervals, 107 on A and 206 on B had no frame longer than
1/60 s. Adding up only the time beyond that limit gives 4.09 seconds
on A and 0.29 seconds on B. The main thread handled 32 tile jobs per
pass. Their mean total time went from 125.00 to 50.24 ms and their
mean longest job from 8.71 to 2.24 ms.

The individual frame median got worse in all four High pairs. Short
and long frames alternate frequently. The fraction in the 6–10 ms
range fell from 9.84% to 7.22% and the fraction between 10 ms and
1/60 s rose from 48.90% to 52.56%. As a check on that pattern, the
median of rolling two-frame averages moved from 9.24 to 9.20 ms.
The table uses the individual frames and includes every stall.

At 8 km on High, three frames on B still exceeded 1/30 s, all in one
pass at 29.415, 29.575 and 49.650 seconds. The longest took 41.97 ms,
with 4.67 ms in the main schedules and 11.52 ms in the matching GPU
sample. Those counters leave part of the interval unexplained.
Both builds compiled a prepass pipeline at about 28.3 seconds on
each pass. None of the frames longer than 1/60 s fell within one
frame of that event.

Time on the GPU changed little. The mean of the per-pass GPU medians
went from 9.12 to 9.08 ms. Opaque drawing accounted for 5.75 and
5.71 ms respectively. The average peak VRAM reading was 2,161 MiB on
A and 2,121 MiB on B, both above the 1,536 MiB target. The two Low
passes per build met every built-in target, though their average
peak VRAM rose from 1,434 to 1,501 MiB.

Across all five scenarios there were 49 stretches of at least two
consecutive frames over 1/60 s on A and none on B. In the 120 km test,
B still had a p99 above 1/60 s and used another 37 MiB of peak VRAM
on average. Both builds had the same requested distance. The test
does not measure the cost of increasing that distance.

I sampled the hardware once per second from 43 to 111 seconds after
launch. On High at 8 km, the application averaged 2.52 CPU cores on
both builds. The GPU was busy 98.49% and 99.96% of the time on average,
at 70.7 and 71.8 W of board power. The GPU readings include desktop
activity. The results describe one machine and a warm world cache.

## Where the CPU spent time at the crest

Four extra High flights at 8 km ran in A, B, B, A order with
gperftools at 379 Hz per thread. Sampling ran for 13.09 seconds,
starting 84.55–84.56 seconds after launch. I excluded these flights
from the frame comparison. The table gives the fraction of CPU samples
whose stack included each function, over 28,458 samples on A and
29,266 on B. Nested calls overlap. Optimisation can also inline a
function into its caller.

| CPU work | A | B |
| --- | ---: | ---: |
| `close_plants::close_plants` in the game update | 5.08% | 0.25% |
| `close_plants::build_close` on all threads | 3.14% | 2.04% |
| Bevy `allocate_and_free_meshes` | 3.55% | 0.92% |
| `light_grid` | 12.92% | 12.96% |
| `package::build_tile` | 10.42% | 10.70% |
| ↳ `package::tile_road_meshes_as` | 7.29% | 7.54% |
| ↳ `junction_mesh::drawn` | 3.68% | 3.79% |
| Bevy `ui_layout_system` | 3.64% | 3.95% |

On B, 3.37% of samples included the worker closure in `build_ahead`.
Moving work off the game thread helps when the foreground can use the
result before its deadline. Total CPU samples did not fall.

The light grid deliberately spends a fraction of a thread updating
probes. Faster probes can improve coverage within that budget without
improving frame rate. A useful next test would compare time waiting
for a road tile with the cost of constructing its junctions. For
steady frame rate, the GPU’s opaque pass warrants a separate test.

## Checking the mesh upload counter

The game samples the last completed render in `frame_load::read_load`.
The two loops run concurrently. Reading once per game update can skip
a slow render and repeat another one. Summing `mesh_mb` across frames
therefore gave a misleading result.

I checked this with four additional High flights at 8 km in A, B, B, A
order. I excluded them from the release timings. In both builds I
logged `bevy::render::mesh::upload_count::last()` next to
`gpu_frames::set_app_frame` in `ocw_ui::perf::GpuTimesPlugin`. At
extraction of frame N + 1 the previous render has finished. I assigned
that observation to N and verified one observation for each of the
29,628 measured frames. I ignored the startup and recorder reset
outside the interval, which can reuse an index.

| Mean per 70 s at 8 km | A | B |
| --- | ---: | ---: |
| Sum of ordinary `mesh_mb` samples, MiB | 1,563 | 3,056 |
| Vertex and index bytes at handoff, MiB | 3,834 | 3,860 |
| Meshes handled by the allocator | 2,266 | 2,270 |
| Total time in the mesh allocator, ms | 3,173 | 782 |
| p99 allocator time per frame, ms | 11.02 | 3.27 |
| Bytes copied when growing slabs, MiB | 372 | 425 |

The handoff shows 0.7% more mesh data and 75% less time inside the
allocator. Slab copies increased by 14%. These are Bevy’s counts.
They do not measure physical bus traffic. The allocator runs on the
render thread, so its saving can overlap other work.

Of the renders with at least 10 MiB of meshes, 200 of 223 on A and
90 of 226 on B had no matching sample in either of the next two game
updates. I compared mesh count, mesh and image bytes, allocator time
and slab sizes at the recorder’s precision. Use the indexed GPU times
and the wall-clock frame times for the comparison above.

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
    valley|distant) route=alb-ridge; first='5450 485 7850 230 -8' ;;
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
  local -a entry checks present
  present=(--no-vsync)
  if [[ ${4-} == vsync ]]; then present=(); fi
  local view materials t
  case "$preset" in
    low)
      [[ ${3-} != distant ]] || return 2
      entry=(--start-room --at "0.5=world.open $root#$gps --at $gps")
      view=preset
      materials=off
      ;;
    high)
      entry=(--world "$root#$gps" --start-at "$gps" --free-ride)
      view=8
      if [[ ${3-} == distant ]]; then view=120; fi
      materials=${OCW_MATERIALS:?Set OCW_MATERIALS to the material library}
      ;;
    *) return 2 ;;
  esac
  for t in {26..106..10}; do checks+=(--at "$t.25=camera.path add"); done
  for t in {32..102..10}; do checks+=(--at "$t.5=world.stream" --at "$t.6=far.view"); done
  OCW_CONFIG_DIR="$out/config" OCW_AUDIO=off OCW_MATERIALS="$materials" \
  OCW_WEATHER_OFFLINE=1 OCW_ROUTE_LIBRARY=off OCW_TEST_OUTPUT=off \
  OCW_WORLD_CATALOGUE=http://127.0.0.1:9/worlds/catalogue.json \
  "$exe" --fullscreen "${present[@]}" --no-args-file --virtual --no-audio --no-ant \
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
To request 120 km on the same fast route, use
`flight_pass target/release/ocw-desktop high distant`. Repeat the standard
High flight with the desktop’s usual presentation mode by adding
`valley vsync` after `high`.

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

The recorder measures wall time between successive ends of the game
loop (`ocw_ui::perf::record_frame`). A pipelined renderer can alternate
long and short frames. The desktop compositor may present those frames
at different intervals. The main experiment leaves VSync off.
The separate VSync comparison uses the default presentation mode.

## How the pauses were traced

The first trials used upstream `334b1669c`, before the water changes
in #15. The packing and priority trials used `14d6c99cb`. Each trial
had its own control and used the same computer, fixture, camera paths
and scoring window.

### Streaming into the valley

Four Low flights compared main with the leaf sampler and the mesh
workers. Each flight had 32 main-thread `tile` markers. Total marker
time per flight fell from 84.9 to 8.9 ms. Average FPS stayed within
0.3% of main. The climb at 37.35 seconds still took 24–28 ms for its
slowest frame.

On 206 streamed tiles, all 515,000 leaf cells matched the direct lookup.
The mean of the per-tile median times over eight interleaved rounds
on the same machine fell from 314 to 78 microseconds.

The next four Low flights added the one-pass vertex writer. Over
140 seconds per build the number of frames over 16.67 ms dropped from
15 to 3. At three large uploads selected before this comparison,
I took the longest frame within a window starting 0.26 seconds before
the upload and ending 0.31 seconds after it. The table averages the
two passes per build.

| Time in recording | Main (ms) | With workers and vertex writer (ms) |
| --- | ---: | ---: |
| 25.25 s | 22.83 | 7.42 |
| 37.35 s | 23.60 | 14.90 |
| 75.66 s | 23.14 | 17.17 |

### A regression at the crest

With those first three changes on High, the mean p99 on the fast
path fell from 21.88 to 15.29 ms. **The worst frame got longer in
every pair**, from 45.10 to 58.12 ms on average. The longest frames
clustered near 58 seconds. On the slower path the mean worst frame
fell from 35.90 to 24.09 ms. The valley ran A, B, B, A then B, A, A, B.
The crest ran A, B, B, A.

Two separate CPU sampling runs covered the same 13 seconds over the
ridge. The mesh allocator appeared in 496 of 14,258 samples on main
and 140 of 14,630 with those changes. Reallocations appeared in 188 of
434 and 208 of 448 samples inside `draw_close`, respectively. These
are inclusive samples across threads. They overlap.

Timers moved the longest pauses. Three long frames included 27–33 ms
inside `close_plants`. If a tree enters the visible radius before
its mesh is ready, the game builds the group synchronously to avoid
a gap. Moving the trigger forward with instantaneous camera speed
reduced the number of synchronous builds, but long frames remained
and peak graphics memory rose. The trigger stayed at its original
distance.

Reserving space for the whole group cut the median time to build and
pack 144 spruce trees from 37.35 to 24.22 ms in 22 interleaved rounds.
All 108 tested combinations of tree, season and scale gave identical
vertex and index bytes. In two further High pairs, the mean worst
frame went from 41.79 ms on main to 36.07 ms with the reservation
and the earlier changes.

### Looking past the next junction

Extending the 1,500 m elevation profile could spend 18 ms on the
first visit to a junction. After a worker prepared another 400 m,
the slowest preview update in a Low diagnostic pass took 1.53 ms,
down from 17.84 ms. The foreground code still chooses the path and
renders the current turn. The worker discards its preview once the
shared road network caches are warm.

I repeated the original High comparison with both the tree and HUD
changes. Across four pairs, frames over 16.67 ms fell from 816 to 114
and frames over 33.33 ms fell from 19 to two. The median rose from
10.51 to 11.03 ms. The worst frame improved in two of four pairs.
The patched runs still had pauses of 31.6–42.9 ms near 63 seconds.

### Packing tree geometry on x86-64

The baseline x86-64 build called `roundf` for each normal and colour
component. Keeping the original product in `f32`, adding half a unit
away from zero in `f64` and truncating gives the same integer. The
wider addition matters for values just below a half. A separate local
check compared both expressions for every `f32` bit pattern for normals
and every accepted colour value. The regression test samples either
side of every rounding boundary.

On the Radeon laptop, I measured just this conversion on groups of
1, 32, 144 and 210 trees, with 25 interleaved rounds per group after
two warm-ups. The 16 groups used spruce, beech, winter and mixed
vegetation. The result matched for all 3,238,136 vertices. The median
packing time fell in all 16 cases, by 25–36%. For 144 mixed trees
it fell from 3.75 to 2.40 ms. These are CPU timings for packing,
one part of preparing a tree mesh.

The four High flights that isolated this change from the first five
on `14d6c99cb` ran in B, A, A, B order, with B using the new conversion.
Main-thread tile work per pass fell from 53.58 to 49.80 ms. Median GPU
utilisation stayed at 100%. FPS was 106.99 before and 106.52 after,
p99 was 15.33 and 15.39 ms, and the mean of the longest frames fell
from 37.84 to 34.92 ms. This test showed no gain in average frame rate.

### When the camera catches a queued task

To separate building from waiting, I timed seven extra High flights
on `14d6c99cb` with the five changes above. These diagnostics are
separate from the release timings. In 35 cases a pending group covered
the missing trees. In 34 of them its worker had yet to start. Waiting
for an active worker helped once. The request to wait had no effect
when the job was still queued.

In the two control flights the app reported 3,319 and 3,363 MiB in
upload markers. Asking for close trees five metres earlier raised that
to 4,987 MiB, with six synchronous rebuilds and a worst frame of
40.44 ms. The markers estimate mesh and texture uploads on frames
of at least 256 KiB. The build keeps the 4 m trigger and 14 m build
margin. It never waits on the game thread for a pending close mesh.

### Letting urgent work start sooner

In four release passes at High and 8 km, I changed only which pool
prepares a missing tree group. I used the builds with the new packing
on `14d6c99cb`, in A, B, B, A order. A kept the background queue.
B gave imminent work access to the compute pool. The 4 m and 14 m
margins stayed the same.

Frames over 16.67 ms fell from 54 to 38. The mean worst frame fell
from 34.87 to 28.20 ms. All five frames over 33.33 ms came from one
control pass, and one patched frame took 33.26 ms. FPS was 106.93
and 107.16 respectively. Median GPU time stayed at 9.06 ms. Mean
peak VRAM rose from 2,153 to 2,222 MiB in this comparison.

Four separate diagnostic flights logged when each group was queued,
when work began and when the mesh was ready. The laptop had four
background and eight compute threads. The table counts requests made
during the measured intervals. Queue times only cover completed jobs.
The maximum excludes any job that never logged a finish.

| Urgent tree groups | Background queue | With priority |
| --- | ---: | ---: |
| Requested | 984 | 991 |
| Completed | 975 | 991 |
| Median wait (ms) | 0.068 | 0.061 |
| Longest wait (ms) | 52.027 | 0.172 |
| Longest build (ms) | 33.08 | 33.17 |
| Immediate rebuilds on the game thread | 9 | 0 |
| Game-thread time in those builds (ms) | 76.91 | 0 |

The long builds remain. The change lets them start before the camera
needs their trees. Slower machines or abrupt camera moves can still
require an immediate rebuild. I compared the vertex and index bytes
with those of an immediate build in separate processes restricted to
1, 2, 3, 4, 8 and 14 logical CPUs. Both paths matched in all six tests.
