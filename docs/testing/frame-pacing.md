# Measuring streamed rides

Use the same signed Earth version, start, weather, camera, fixed simulation
input, cached content and graphics settings for both builds. Use a test
join endpoint for each build. The server and desktop should agree on the
world root. Record the version and build IDs with the result. Keep
certificates, account data, raw logs and captured images private.

## Repeating the test

The reference ride uses the northern Black Forest start near Bad Herrenalb,
Earth 2026.12.22.2 and a local game server reading the signed Earth. The
desktop obtains the pinned version and hash from the server's join
response. Its tile source is the testing file server. Use distinct config
and data directories for each run and the same warmed world cache.

With the test server running and the desktop's `settings.net.public_server`
pointing to its join endpoint, set `settings.net.server` to `"testing"` and
`settings.worlds.streaming` to `"on"`. Run the following in a graphical
session with `OUT` set to a fresh directory.

```bash
mkdir -p "$OUT"
target/release/ocw-desktop --no-args-file --join public --bots 0 \
  --account-server off --record false --real-weather false --random-start false \
  --no-audio --no-ant --power 350 --fullscreen --no-vsync \
  --cmd 'quality high' --cmd 'camera.mode chase' --cmd 'fps on' --cmd 'perf graph on' \
  --cmd 'time 2026-06-20 11:00' --at '8=time 2026-06-20 11:00' --at '9=time pause' \
  --at '11=camera.mode chase' --perf-log "$OUT/perf" --frame-profile on \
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

```bash
python3 scripts/ocw_profile.py pacing --start 20 --end 80 \
  before/perf/frames.json after/perf/frames.json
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
  is reported separately and excluded from `publish_us`. An idle poll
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
- The window uses each recording's own clock. A later attachment changes
  its origin. Check event drops, the timing of the first frame and the
  length of the window before comparing results.
