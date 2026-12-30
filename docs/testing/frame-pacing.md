# Measuring streamed rides

Use the same signed Earth version, start, weather, camera, fixed simulation
input, cached content and graphics settings for both builds. Use a test
join endpoint for each build. The server and desktop should agree on the
world root. Record the version and build IDs with the result. Keep
certificates, account data, raw logs and captured images private.

For a moving camera that quickly crosses several tile boundaries,
see the [Alb valley streaming test](streamed-flight.md).

## Repeating the test

The reference ride uses the northern Black Forest start near Bad Herrenalb,
Earth 2026.12.22.2 and a local game server reading the signed Earth. The
desktop obtains the pinned version and hash from the server's join
response. Its tile source is the testing file server. Use distinct config
and data directories for each run and the same warmed world cache.

Build both binaries at each revision with the same compiler. Keep a
copy of each build for later analysis.

```bash
CARGO_PROFILE_RELEASE_DEBUG=line-tables-only cargo build --locked --release \
  -p ocw-desktop -p ocw-server
```

With a local copy of the signed test Earth in `EARTH`, start the server
in a separate terminal. Use a fresh private directory for `OUT`. The
local server needs the regional data for the ride under that root.

```bash
mkdir -p "$OUT"
target/release/ocw-server --listen 127.0.0.1:18722 \
  --webtransport 127.0.0.1:18723 --join-http 127.0.0.1:18724 \
  --join-upstream none --voice off --voice-public-host 127.0.0.1 \
  --tls-dir "$OUT/tls" --bots 0 --weather clear --seed 14 \
  --world "$EARTH/latest#48.798510,8.435950" \
  --earth-root-url https://ocw-test.newk.it/worlds/earth/root.json
```

Check that `http://127.0.0.1:18724/join.json` returns the expected
`earth_version` and `earth_root_sha256`. In the graphical session choose
the same `OUT` and a shared test cache in `OCW_WORLD_CACHE`.

```bash
export OCW_CONFIG_DIR="$OUT/config" OCW_DATA_DIR="$OUT/data" OCW_AUDIO=off
export OCW_WEATHER_OFFLINE=1 OCW_ACCOUNT_SERVER=off RUST_LOG=info,wgpu=warn,naga=warn
mkdir -p "$OCW_CONFIG_DIR" "$OCW_DATA_DIR"
cat > "$OCW_CONFIG_DIR/devices.toml" <<'TOML'
heart_rate = "sim/dev_00_00_00_00_01_01"

[[device]]
id = "sim/dev_00_00_00_00_01_01"
name = "Simulated strap"
kind = "hr"
TOML
cat > "$OCW_CONFIG_DIR/ocw.toml" <<'TOML'
[settings.net]
server = "testing"
public_server = "http://127.0.0.1:18724/join.json"

[settings.worlds]
streaming = "on"
TOML
target/release/ocw-desktop --no-args-file --join public --bots 0 \
  --account-server off --record false --real-weather false --random-start false \
  --no-audio --no-ant --ble-sim 'Simulated strap:-58:77' --power 350 \
  --world-cache "$OCW_WORLD_CACHE" --window 960x540 --fullscreen --no-vsync \
  --cmd 'quality high' --cmd 'camera.mode chase' --cmd 'fps on' --cmd 'perf graph on' \
  --cmd 'time 2026-06-20 11:00' --at '8=time 2026-06-20 11:00' --at '9=time pause' \
  --at '11=camera.mode chase' --at '18=light.grid' --at '47=light.grid' \
  --at '79=light.grid' --at '3=world.stream' --at '15=world.stream' \
  --at '45=world.stream' --at '90=world.stream' \
  --perf-log "$OUT/perf" --frame-profile on \
  --log-fps 10 --screenshot "$OUT/end.jpg" --screenshot-delay 94
```

For the original shadow filter, add `--at '12=shadow.filter gaussian'`
to this build. Leave the other inputs alone. Alternate build order and
exclude the initial load and final screenshot. For each run, inspect
`perf/perf.json` for the whole-run budget checks as well as the selected
window in `frames.json`.

To isolate the shadow pass, take a fresh High ride with just one of these
options. Each command replaces any previous caps for this session. Run
`shadow.limit` without arguments to restore the preset. The caps cannot
raise any setting above the preset and do not apply in VR or the browser.

| Option | What to inspect |
|---|---|
| `--at '12=shadow.limit --cascades 3'` | Splits and transitions between cascades |
| `--at '12=shadow.limit --distance 180'` | Where distant shadows disappear |
| `--at '12=shadow.limit --size 2048'` | Detail on nearby foliage, fences and spokes |

The Lighting plots show the configured shadow map size, distance and
cascade count. Device limits or disabled shadows can reduce what is drawn.

Run the analyzer from the updated checkout for **both** builds. For
one pair of rides, point it at each run's frame log.

```bash
python3 scripts/ocw_profile.py pacing --start 20 --end 80 \
  before/perf/frames.json after/perf/frames.json
```

For three runs per build, put each run in a separate directory under
`before/` or `after/`. This reproduces the summary below. Sum the
counts across runs and take the median of the per-run p99 values so
that a faster run with more frames gets the same weight as the others.

```bash
python3 scripts/ocw_profile.py pacing --start 20 --end 80 \
  before/*/perf/frames.json after/*/perf/frames.json > comparison.json
python3 - <<'PY'
import json
from pathlib import Path
from statistics import median

records = json.loads(Path("comparison.json").read_text())
for build in ("before", "after"):
    runs = [r for r in records if Path(r["source"]).parents[2].name == build]
    assert len(runs) == 3 and all(r["dropped_in_recording"] == 0 for r in runs)
    print(build, sum(r["over_25_ms"] for r in runs), "over 25 ms out of",
          sum(r["frames"] for r in runs), "frames, median p99",
          median(r["metrics"]["dt_ms"]["p99"] for r in runs), "ms, median FPS",
          median(r["mean_fps"] for r in runs))
PY
```

## Attributing slow frames

For separate instrumented rides start both apps with `--diagnostics DIR`
and use `python3 scripts/ocw_profile.py record DIR --gpu-counters`.
Pass the resulting session directories to `pacing`. Use the same recording
mode in both runs. Video readback, encoding and disk writes can affect
timings. Keep video off for the frame-time comparison.

- Use the frame number on `world_update` to find the matching `frame` event.
  The desktop copies the selected tiles on a worker. On the publication
  frame it picks up that view, updates ground, obstacles and leaves, then
  hands the data to the ride and renderer. These four main-thread times
  are in microseconds under `publication`. The worker time (`worker_us`)
  and the wait for a free worker before it (`queue_us`; no tiles are taken
  in or asked for until the view is there) are reported separately and
  excluded from `publish_us`. An idle poll
  has no phase data.
- `light_show_ms` is part of `light_step_ms`. On desktop both are worker
  times. Each of the `light_blended` probes has six directions. Compare
  `light_directions` evaluated and `light_changed` texels with this total.
  The counters cover blending. `light_bytes` counts queued patch data
  before extraction, including border copies and initialization. Texture
  upload counters cover all images and can arrive one render frame later.
- The GPU span in the performance log runs from the first to the last GPU
  pass. Check `gpu_shadow_ms` for drawing the maps and `gpu_opaque_ms`
  for shading opaque objects, including the cost of sampling those maps.
  The diagnostic recorder sums the passes it receives. Neither is
  the CPU time spent preparing commands or waiting for presentation.
- In the performance log, `map route` covers the whole route redraw.
  `map route lines` measures the preview inside it. Work below 4 ms
  has no marker. `wait for near tiles` measures the time the first
  frame or a teleport waits for the required tiles to finish.
- The window uses each recording's own clock. A later attachment changes
  its origin. Check event drops, the timing of the first frame and the
  length of the window before comparing results.

## Measurements on the Black Forest ride

Testing used an AMD Radeon RX 7700S with RADV under GNOME Wayland at
2560 × 1600 fullscreen. The High preset used 4× MSAA. The performance
graph and frame counter were visible, with no frame cap. Release builds
used Rust 1.99.1 and `CARGO_PROFILE_RELEASE_DEBUG=line-tables-only`.
The server and desktop ran on the same machine. Each ride used one
simulated 350 W rider, no bots, clear weather, a fixed clock and the
same 231 MiB warm cache. Video and CPU stack sampling were off for the
frame-time comparison. The upstream build is an unmodified `c151b01e`.
The optimized build is `02d2e00a` with default shadow settings.

### Frame times

Each row covers the same 60-second window, `20 ≤ t < 80`, in a 94-second
session. The table follows run order. Both builds used `--perf-log`
with in-app diagnostics off. An external sampler collected process
statistics. Neither build dropped frames from the log. The desktop
reports the interval between consecutive frames.
Main measures the main world's schedules from `First` to `Last`.
The counts use strict thresholds. Lower times and counts are better.

| Build | FPS | p50 ms | p95 ms | p99 ms | Worst ms | Over 25 ms | Main over 15 ms |
|---|---:|---:|---:|---:|---:|---:|---:|
| Optimized | 109.57 | 8.55 | 14.24 | 15.58 | 23.54 | 0 | 3 |
| Upstream | 107.66 | 8.94 | 14.26 | 19.59 | 38.12 | 44 | 61 |
| Upstream | 119.71 | 6.41 | 14.33 | 17.76 | 32.40 | 28 | 59 |
| Optimized | 107.58 | 9.43 | 14.30 | 15.87 | 22.97 | 0 | 2 |
| Optimized | 108.85 | 8.93 | 14.29 | 15.77 | 23.45 | 0 | 1 |
| Upstream | 107.76 | 8.85 | 14.30 | 19.48 | 40.76 | 52 | 61 |

Over three minutes per build, 124 of 20,109 upstream frames took over
25 ms. Four exceeded 33⅓ ms. None of the 19,561 optimized frames took
over 25 ms. The median p99 fell from **19.48 to 15.77 ms** (19%).
Median FPS was 107.76 upstream and 108.85 after the changes. The fastest
individual run was upstream. The evidence for improved frame pacing is
stronger than for an increase in average FPS.

The 181 long main-thread updates upstream had 170 successive gaps close
to one second. The optimized build had six long updates with one such
gap. The number of `map tiles` markers fell from 39 to three. Median
image uploads across runs fell from 43.83 to 15.10 MiB/s. The median
of the mean GPU spans stayed close to 8.81 ms. Across all six runs,
the main pass drew 3.18 million triangles per frame on average and
shadows drew 1.20 million.

The slowest startup frame still exceeded a second. The median of those
peaks fell from 1.82 to 1.57 seconds. During the ride, the two marked
junction previews still took 4.67–7.98 ms to compute the route lines.
The `map route` total includes both the preview and tile drawing.

The idle road check used to request mutable access even when the worker
had no changes. That invalidated the displayed world and also made the
map rebuild tiles. The new code checks the worker's reply first. A real
change still produces a fresh view. This avoids both the copy and the map
redraw on idle polls.

To count long main-thread updates and gaps near one second, run this
once per file. The 15 ms threshold is for this comparison. The app
applies its own hitch and memory budgets to the whole run.

```bash
python3 - "$OUT/perf/frames.json" <<'PY'
import json, sys

with open(sys.argv[1]) as file:
    log = json.load(file)
cols = log["frame_columns"]
t, main = cols.index("t_s"), cols.index("main_ms")
times = [f[t] for f in log["frames"] if 20 <= f[t] < 80 and f[main] > 15]
print(len(times), "long main-thread updates")
print(sum(0.95 < b - a < 1.05 for a, b in zip(times, times[1:])),
      "successive gaps near one second")
PY
```

### Desktop and server on the same timeline

For an independent check, we recorded the desktop and server together
with `--diagnostics` and no video or `--perf-log`. The control used
`c151b01e` with the earlier recorder added. The other run used `02d2e00a`.
Each reported zero dropped events, no missed rider tiles and no failed
tile downloads in the measured minute.

* The old desktop published the nearby world **60 times in 60 seconds**
  at a median 10.33 ms on the main thread. The median gap was 1,006 ms.
  The new one published **four times**. The worker spent 11.49–24.37 ms
  copying tiles. The main thread spent 1.92–4.56 ms applying them.
  All four updates matched frame IDs. No frame exceeded 25 ms in that
  minute. The control had 43 such frames but lacks publication frame
  IDs, so it cannot identify each stall's cause.
* The desktop averaged 249% and 267% CPU respectively, where 100%
  is one logical core. Peak sampled RSS was 960 and 993 MiB. The
  optimized run drew more frames (7,066 versus 6,310). Both servers
  averaged 1.3% CPU. Each recorded 3,000 ticks with p99 work of 0.208
  and 0.213 ms against a 20 ms budget. This test had one rider and
  loopback networking.

### Lighting work

Comparing the earlier `b0766c24` build and `9757868f` in the same moving
minute, mean blend and patch assembly time per completed worker step
fell from 2.87 to 1.09 ms. The grid measured 39 and 52 probes per step
respectively. The extra measurements increased queued grid traffic from
14.86 to 17.10 MiB/s. The renderer's image counter covers a different
set of uploads.

At zero power with a fixed sky, seconds 80–90 averaged 92,133 directions
evaluated per step before the dark fade fix and zero afterward. The new
grid sent no patches in those ten seconds. The worker averaged 0.062 ms
per step, down from 7.104 ms. The time to settle depends on how much
scene work is queued.

### CPU samples

A separate run per build used gperftools per-thread CPU timers at a
requested 379 Hz. The test harness called `ProfilerRegisterThread` on
each new worker and toggled collection with `CPUPROFILESIGNAL` at
1, 7, 26, 52, 66 and 76 seconds after desktop launch. The desktop
itself does not register workers with gperftools. Each cell shows
`c151b01e` followed by the intermediate build
`9757868f`. Each percentage counts stacks containing the function or
module, including worker threads. A single stack can match several rows.

| Sample window | 1–7 s | 26–52 s | 66–76 s |
|---|---:|---:|---:|
| Total samples | 9,330 → 9,429 | 23,446 → 22,785 | 9,636 → 9,477 |
| Terrain build | 40.86% → 36.78% | 0% → 0% | 0% → 0% |
| Light grid | 9.61% → 9.71% | 16.11% → 16.06% | 14.71% → 14.73% |
| `LightGrid::show` | 0.18% → 0.16% | 7.25% → 1.78% | 6.26% → 1.32% |
| `March::square` | 2.94% → 3.05% | 4.30% → 7.91% | 3.89% → 6.85% |
| Navigation map | 0.71% → 0.25% | 1.48% → 0.22% | 1.62% → 0.60% |
| Visibility | 4.48% → 5.29% | 9.55% → 9.17% | 9.97% → 9.53% |

The grid uses a time budget. Less blending left room to trace more rays
while moving. Its total CPU share stayed similar. Visibility and ray
tracing remain good candidates for investigation.

For each build, use the matching unstripped executable with the three
profiles. Timings and CPU stacks come from different runs. GNU binutils
can choose a different name from LLVM when functions share an address.

```bash
python3 scripts/ocw_profile.py stacks --binary "$BUILD/ocw-desktop" \
  --match 'ocw_render::package::build_tile' --match 'ocw_render::light_grid::' \
  --match 'LightGrid>::show' --match 'March>::square' \
  --match 'ocw_render::navi_map::update_map' --match 'bevy_camera::visibility::' \
  "$OUT"/desktop.prof.{0,1,2}
```

For a quick end-to-end check on 64-bit Linux with gperftools installed,
sample a separate server simulation. Set `OUT` to a new private directory
and `BUILD` to the directory containing the executable. This uses the
library's normal process timer for one run. The desktop measurements
above used per-thread timers and separate sampling windows.

```bash
CPUPROFILE="$OUT/server.prof" CPUPROFILE_FREQUENCY=379 LD_PRELOAD=libprofiler.so.0 \
  "$BUILD/ocw-server" --test-route loop --voice off --bots 100 --fast --seconds 60
python3 scripts/ocw_profile.py stacks --binary "$BUILD/ocw-server" \
  --match 'ocw_sim::' --top 6 "$OUT/server.prof"
```

### Shadow filters

To separate the GPU cost of drawing the maps from sampling them, three
rides on `e99144cf` switched filters every six seconds starting at second
16 of simulation time. The first ride used `GBHBGHGHBHGB`. G is Gaussian,
B is balanced and H is hardware. Rotate each letter G → B → H → G for
each subsequent ride. Use the accumulated
`game_ms` in the frame log for these `--at` switches. Match GPU queries by
frame index. Discard 0.75 seconds on each side of every interval and
give each of the 12 stretches equal weight. This included 17,989 frames.

| Filter | Shadow map pass (ms) | Opaque pass (ms) | GPU span (ms) |
|---|---:|---:|---:|
| Gaussian | 0.763 | 6.202 | 8.905 |
| Balanced | 0.765 | 6.050 | 8.751 |
| Hardware | 0.764 | 5.639 | 8.331 |

Balanced reduced opaque time in 11 of 12 matched stretches by an average
of 0.152 ms across all 12. Hardware saved 0.562 ms on average, with
lower times on every stretch. It also narrows the filter on the closest
shadows. High and Medium keep Gaussian filtering near the bike in
`auto`. The cost of **drawing** the maps barely changed in this test.

### Changing one High setting

These are exploratory runs of `9757868f`. The control is the mean of
two runs. Each change has one run. The GPU timings measure different
work. The shadow pass draws the maps and opaque surfaces sample them.

| Change to High | Map pass (ms) | Opaque pass (ms) | Shadow triangles/frame |
|---|---:|---:|---:|
| Unchanged, 4 × 4096² over 250 m | 0.773 | 6.181 | 1.20 M |
| 3 cascades | 0.588 | 5.058 | 0.89 M |
| 180 m range | 0.704 | 6.087 | 1.06 M |
| 2048² maps | 0.275 | 6.129 | 1.20 M |

Map size had the strongest effect on drawing the maps. The three-cascade
run had an unusually fast opaque pass. Confirm that result with repeated
runs before attributing the full difference to cascade count. These
controls trade coverage or detail for speed and remain opt-in.

### Visual checks

A separate Medium ride on `5ce4d0a6` alternated Gaussian with Auto and
Balanced while recording video at a requested eight frames per second.
The timeline shows three 2048² cascades over 180 m through all four
changes. All 733 JPEGs decoded at 960 × 600. The first frame during
startup was black. None of the samples in the measured minute were
blank. In spot checks the road, rider, map, performance graph, nearby
shadows and distant scenery remained visible. A sampled JPEG recording
can miss a single bad display frame.

A stationary High run on `02d2e00a` switched filters ten times with
four 4096² cascades over 250 m. Starting at simulation second 34, the
test alternated Gaussian and Balanced every six seconds and returned to
Auto at 88 seconds. It recorded 551 frames at a requested 6 fps.
For adjacent 960 × 600 JPEGs after second 34, we measured the mean
absolute RGB change in the rectangle `[144,816) × [80,520)`, clear of
the HUD. Within 0.4 seconds of a switch the largest change was 0.45
on a scale of 0–255 (50 pairs). Over a second away it was 0.48
(241 pairs). This checks for a large visible flash. It cannot rule out
a brief shimmer or small changes to shadow edges.

### Limits

The app's whole-run verdict was **FAIL** on all six runs. Both builds
recorded two pipeline compilations after warm-up, one for alpha-blended
meshes and one for the end screenshot. The reported peak VRAM exceeded
the 1,536 MiB budget on every run (1,829–1,893 MiB upstream and
1,695–1,764 MiB optimized). Two upstream runs also exceeded the hitch
budgets. The comparison covers one GPU, resolution, scene and lighting
condition. Internet latency, many riders, a cold download, integrated
GPUs and headset frame pacing need separate measurements.
