# Checking banks and shallow water

The [Earth pilot](water-detail.md) supplies a bed and a water surface.
The renderer uses their shared edge to draw a damp margin and place
sparse ground detail. This is a local visual test. No world uploads,
signing keys or public room are needed.

## Automated checks

Run from the checkout. The last test needs an adapter. On Linux a
software Vulkan driver works.

```sh
cargo test --locked --lib -p ocw-render -- banks_ gravel_favours water a_stream_ a_wide_river no_ground_is_blue
OCW_WATER_BANKS=off cargo test --locked --lib -p ocw-render -- banks_ water a_stream_ a_wide_river no_ground_is_blue
OCW_WATER_FLOW=off cargo test --locked --lib -p ocw-render -- water a_stream_
WGPU_BACKEND=vulkan cargo test --locked -p ocw-render --test water_current_gpu -- --ignored
```

The tests compare placing a whole bank against placing its chunks in
reverse order, including a shore close to a chunk boundary. They check
dry support under rocks, building and road exclusions, snow, masks,
lower densities and a missing fallback dependency. They check that
the shared rows agree at both banks and the centre, with and without
current animation. Draw each shared span once, even when a diagonal
passes through a third tile at a corner or the ground arrives late.
Ride away until only one tile remains in the view, then come back.
The shared span must still cover the ground on the loaded side of
the border in both directions. Check both banks, including a bend whose first
sample is just across the border. If the preceding tile is late
and the stream ends on visible ground, its temporary tip should
fade inside the final known half span. Check that the fade goes
away when the missing channel arrives. Watch for water hanging over
the background when the neighbouring tile has arrived in memory but
its ground is still being built. Check again with the same data in
memory and the near ground going out of range. Keep the stream on
the visible side right up to the edge of the ground, including when
the source lies just beyond that edge.

The near ground textures and distant colour map must lose the coarse
stripe under a stream while retaining real water areas. Check two
equally narrow lines on one tile. One runs through a wider mapped
riverbed and one crosses a meadow. The meadow should show through up
to the stream bank. The river should keep its full bed, even where
its line follows a diagonal or runs close to one bank. Look for a
stripe of meadow in the middle or along one side of the water.
The pond on the same tile should keep its water level. The
[GPU test](water-current.md) also checks the rendered join.

## Local desktop ride

First build the control and enhanced grids in [the pilot](water-detail.md).
From their parent directory, use absolute paths for the client and
builder. A fresh directory for each Earth keeps the version histories
independent. Replace the source dates and attribution if using different
inputs.

```sh
set -eu
for variant in control enhanced
do
    root="$PWD/$variant/worlds/earth"
    world-builder grid-root "$variant/grid"
    world-builder earth merge --anywhere --earth "$root" \
      --region "$PWD/$variant/grid" --name rennbach \
      --osm 2026-12-27 --dem 'LGL DGM1 and SRTM'
    world-builder earth verify "$root" --allow-unsigned --objects
done
```

Use the local Earth root and an isolated rider with a fixed bicycle and
weight. Keep the same display, video driver, material library, weather
and camera for every run. Set `ORIGINAL` and `CLIENT` to the absolute
paths of the release builds. The example saves frame data and exits
after 88 seconds.

```sh
run_water_trial() {
    client=$1
    variant=$2
    output=$3
    mkdir "$output" "$output/config"
    cat > "$output/config/riders.toml" <<'TOML'
active = "OCW Water Test"
[[rider]]
name = "OCW Water Test"
weight_kg = 68.0
height_cm = 175.0
bike = "road-aero"
TOML
    OCW_CONFIG_DIR="$PWD/$output/config" OCW_DATA_DIR="$PWD/$output/data" \
    OCW_WEATHER_OFFLINE=1 \
    "$client" --no-args-file --no-audio --virtual --no-ant \
      --world "$PWD/$variant/worlds/earth/root.json#48.7941133,8.4145829" \
      --world-cache "$PWD/$variant/cache" --free-ride --power 350 \
      --random-start false --real-weather false --account-server off \
      --name 'OCW Water Test' --bots 0 --record false --fullscreen --no-vsync \
      --cmd 'quality high' --cmd 'fps on' --cmd 'perf graph on' \
      --cmd 'view auto off' --cmd 'camera.mode chase' \
      --cmd 'time 2026-06-20 11:00' --cmd 'time pause' \
      --cmd 'weather clear wind=2 gust=2 dir=247.5 temp=16' \
      --cmd 'traffic road off' --cmd 'traffic air off' --at '12=world.stream' \
      --frame-profile on --perf-log "$PWD/$output/perf" \
      --screenshot "$PWD/$output/end.jpg" --screenshot-delay 88 \
      >"$output/ride.log" 2>&1
}

run_water_trial "$ORIGINAL" control old
run_water_trial "$CLIENT" enhanced new
OCW_WATER_BANKS=off run_water_trial "$CLIENT" enhanced no-banks
```

For the original bank trial use the realism-test build at `32203dac`.
For stream joins use `87e6ebd3` as the original client and run both
clients on the same enhanced tiles. The last run keeps the detailed
bed and its [current](water-current.md). It disables the new margins
and the current estimate for water on the original ground.
`OCW_WATER_FLOW=off` independently stops the current. Both switches
are native and read once per process.

* Check for 30 resident tiles, a consistent starting edge and no gaps
  under the rider. Save the first entry separately. Warm up each build,
  then alternate the order over three pairs, with fresh output paths.
* Inspect `perf.json` and `frames.json`. Compare the 20–80 second
  window, median and p99 frame times, hitches, GPU pass times, mesh
  uploads and peak video memory. Investigate p99 growing by more than
  5% in two pairs. Compare the same enhanced client with banks switched
  off to isolate the change. Keep screenshots and video captures
  outside the measurement window.
* Check the frame indices of the `save` markers. The recorder prepares
  the entire history every ten seconds. Repeat each ride with
  `--at "85=perf save $PWD/$output/perf"` in place of
  `--perf-log "$PWD/$output/perf"` to save it once after the measured
  window. This also removes the per-pass GPU timestamps. Compare
  frame times in this repeat and keep the original GPU measurements.
* To isolate GPU timing overhead, keep `--perf-log` and add
  `--gpu-times off` on both builds. A screenshot at exit can compile
  its own pipeline and stall the last frames. For a separate run
  without that capture, replace both screenshot options with
  `--at '88=quit'`. Check the full-run verdict again. The pilot still
  compiled pipelines after warm-up without the screenshot, including
  on low quality. A smooth 20–80 second window alone cannot rule out
  these stalls.
* Inspect the Rennbach at 48.793538, 8.417463 and pond 912451858 at
  48.792294, 8.421385. Check for blue ground outside the mapped water,
  visible cuts at the shore, vegetation on roads, suspended stones and
  motion on a sheltered pond with the wind turned off. Verify the same
  positions after a tile reload, including a lower detail setting.

## Repeatable scenes

From the checkout, set `DATA` to the directory containing `control`
and `enhanced`. Use the same input extent and projection as the pilot.
The cameras use local coordinates. Name the Earth root
explicitly, because these shots use the scene runner's Black Forest
north slot.

```sh
for variant in control enhanced
do
    OCW_APP="$CLIENT" OCW_WEATHER_OFFLINE=1 scripts/render-scenes.sh \
      --scenes docs/testing/water-scenes.toml \
      --world "blackforest-north=$DATA/$variant/worlds/earth/root.json" \
      --out "$DATA/$variant/bank-shots"
done
```

These settings target a release build on a GPU. On a slow software
driver increase the shot delays in a local copy. Verify that all
captures show the scene after loading. The frame-time harness also
accepts the same trial. The following command runs its usual three
passes on the enhanced data. Run again with `control` for comparison.

```sh
OCW_WEATHER_OFFLINE=1 python3 scripts/test-perf.py \
  --app "$CLIENT" --scenes docs/testing/water-perf.toml \
  --data "$DATA/enhanced" --out "$DATA/enhanced/perf" \
  --seconds 88 --uncapped --size 2560x1600
```

The harness seeds its own rider, runs headless and reports the full
ride against its own rules. Keep these results separate from the
visible paired comparison above. Use new output paths for repeats.

## Malbun meadow and path crossing

The reported cut is close to 47.0700° N, 9.6010° E in Liechtenstein.
On the local test build the join is at 47.069684° N, 9.600365° E,
about 1,852 m up in tile `32N/545/5213`. Rebuild a small area locally.
These views need a tile with both kinds of water. A public room may
contain only the stream line.

Use the Liechtenstein inputs from `scripts/fetch-pilot.sh`. The test
used the 2026-12-28 Geofabrik extract (© OpenStreetMap contributors,
ODbL), swissALTI3D at 2 m (© swisstopo) and NASA SRTM. Run from the
checkout with `PILOT` pointing to those inputs and `DATA` to an empty
output directory. Use absolute paths and set `CLIENT` to the desktop
executable. Adjust the attribution and source date to match your data.

```sh
set -eu
build_malbun() {
    out="$DATA/$1"
    shift
    mkdir -p "$out"
    world-builder package --pbf "$PILOT/liechtenstein.osm.pbf" \
      --poly "$PILOT/liechtenstein.poly" --hgt "$PILOT/N47E009.hgt" \
      --dem "$PILOT/swissalti3d" --dem-attribution swissalti3d --dem-attribution srtm \
      --bbox 47.0600,9.5900,47.0740,9.6102 --projection utm \
      --name 'Malbun water test' --id water/malbun --out "$out/build.ocwpkg" "$@"
    world-builder grid --world "$out/build.ocwpkg" --out "$out/grid"
    if [ "${FAR:-no}" = yes ]; then
        world-builder lod --world "$out/grid" --dem "$PILOT" \
          --around 47.0700,9.6010 --l1-km 8 --l2-km 18 --l3-km 32 \
          --out "$out/grid"
    fi
    world-builder grid-root "$out/grid"
    root="$out/worlds/earth"
    world-builder earth merge --anywhere --earth "$root" --region "$out/grid" \
      --name malbun --osm 2026-12-28 --dem 'swissALTI3D (swisstopo) and SRTM'
    world-builder earth verify "$root" --allow-unsigned --objects
    find "$out/grid/tiles" -name '*.ocwtile' | sort > "$out/tiles.list"
    cargo run --locked --release -p ocw-render --example water-tiles < "$out/tiles.list"
    OCW_APP="$CLIENT" OCW_WEATHER_OFFLINE=1 scripts/render-scenes.sh \
      --scenes docs/testing/water-malbun.toml --world "$root/root.json" \
      --out "$out/shots"
}

build_malbun original
build_malbun detail --water-detail
```

The camera keys assume a UTM origin of E 546000, N 5213000 in zone
32N. Check the first line of the build log if the path is missing.
Use `--x11` on X11. For the six-second flight set `OCW_CAPTURE_FPS=24`
and `OCW_SIZE=960x540`. Compare clients on the **same** tiles before
comparing the two builds of the world.

For a distance test set `FAR=yes` before building. Use the same
inputs and a fresh output directory. In the console set `camera.fov 27`,
clear the path with `camera.path clear` and enter
`camera.path key -432 1856.5 -70.5 52 -12` twice. Start
`camera.path play --seconds 60 --ease linear`. With the camera
stationary, run `view 2 auto off`, then repeat with 10, 80, 1 and 2.
Allow a few seconds between changes. Check `far.status` for changes
in distant terrain and `world.stream` for missing tiles. The view
setting can exceed the coverage of this small test region. Watch the
join beside the pale rocks. Repeat the switches in flight and take
timings in a separate pass without saving screenshots.

* In the flight, watch the near bank in the first second, cross the
  path, then watch the middle of the meadow around three seconds in.
  The water should stay visible without a rectangular end to the gravel.
* The map leaves a gap for the path. Check that the road and shoulders
  stay dry and neither half of the stream vanishes several metres early.
* In the winter view, check the width in the middle of the meadow.
  A pointed patch of white in the channel means snow on the ground
  below the water is showing through. Try `weather snowcover=0.5`
  in the summer meadow view to check melting snow.
* Repeat the flight with `OCW_WATER_FLOW=off`. The current should stop
  without bringing back a colour change. On the original tiles the
  stream should still have a narrow, textured edge.

## Check the transition while moving

At 48.79385° N, 8.41450° E, a two-metre stream crosses from
`32N/456/5404` into `32N/457/5404`. In the enhanced trial, roughly 20 m
between two fitted beds follow the ground. The control tiles
use the original ground along the whole length. Compare clients on
the same tiles first. The moving camera advances in fixed steps, even
on a software renderer. Measure real-time frame rate separately in the ride above.

```sh
OCW_APP="$CLIENT" OCW_CAPTURE_FPS=24 OCW_FPS=0 OCW_SIZE=960x540 \
  OCW_WEATHER_OFFLINE=1 scripts/render-scenes.sh \
  --scenes docs/testing/water-scenes.toml --only 'rennbach-joins-*' \
  --world "blackforest-north=$DATA/enhanced/worlds/earth/root.json" \
  --out "$OUT"
```

The two tiles store the same five-metre segment so each can draw up
to the border. In `rennbach-joins-far`, check the middle of the stream
at 109 m. A dark rectangle here means the transparent surfaces overlap.
At 111 m use the same camera with y = 524.2, z = 299.366 and field of
view 13.36°. The shore should fade continuously as the camera rises.
The two closer views show both ends of the carved beds. Also check
the bend near x = 255, z = 316 on tile 32N/457/5404. The outside
bank should fade over the same reach as the inside of the bend.

Look for a square end to the gravel, a pale stripe wider than the
channel, a transparent gap, or a change that follows the camera. Repeat
with the control tiles and at lower quality. Inspect the neighbouring
pond and road crossings separately.

### Where a tributary meets the stream

On the northern Black Forest tiles, look at 48.7765965° N, 8.4555659° E,
near the boundary of `32N/460/5402` and `32N/459/5402`. Two narrow
streams meet just east of the boundary. Look down at the join and
then upstream. The incoming water should fade into the continuing
stream, without a straight line across the current. The two banks
should remain distinct upstream. Check again with the current off.

This is a different location from the Rennbach test above. The
boundary lies in one of the repeated spans. With both tiles present
only one tile should supply the span, even where the tributary joins it.

## Scope

Placement follows the draw distance, density and snow rules for ground
detail. The damp margin uses the second ground UV and fades between
35 and 110 metres. Fine gravel fades with pixel size. A detailed pond
reuses the existing ambient light sample to reduce the sky reflection
in shade on renderers with the light grid. There is no reflected camera
or new texture pass. This does not model discharge, erode the banks or
place rocks in the flowing channel.

Where a narrow stream has no fitted bed, its existing surface carries
the damp margin. The renderer changes the ground material under the
stream for drawing only. The original land use, water levels, terrain
and road clearance checks still apply. The builder can leave ground
intact next to roads or at a tile boundary. Check browsers and headsets
separately from desktop timings.
