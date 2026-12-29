# Checking banks and shallow water

The [Earth pilot](water-detail.md) supplies a bed and a water surface.
The renderer uses their shared edge to draw a damp margin and place
sparse ground detail. This is a local visual test. No world uploads,
signing keys or public room are needed.

## Automated checks

Run from the checkout. The last test needs an adapter. On Linux a
software Vulkan driver works.

```sh
cargo test --locked --lib -p ocw-render -- banks_ gravel_favours detailed_water
OCW_WATER_BANKS=off cargo test --locked --lib -p ocw-render -- banks_ detailed_water
WGPU_BACKEND=vulkan cargo test --locked -p ocw-render --test water_current_gpu -- --ignored
```

The tests compare placing a whole bank against placing its chunks in
reverse order, including a shore close to a chunk boundary. They check
dry support under rocks, building and road exclusions, snow, masks,
lower densities and a missing fallback dependency. A coarse water tint
must only change over fitted cells. The GPU test tracks both directions
of flow, a windless shallow pond and an older stream.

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

For the original client use the realism-test build at `32203dac`.
The last run keeps the detailed bed, surface and [currents](water-current.md).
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
The two still cameras use local coordinates. Name the Earth root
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
driver increase the two shot delays in a local copy. Verify that both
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

## Scope

Placement follows the draw distance, density and snow rules for ground
detail. The damp margin uses the second ground UV and fades between
35 and 110 metres. Fine gravel fades with pixel size. A detailed pond
reuses the existing ambient light sample to reduce the sky reflection
in shade on renderers with the light grid. There is no reflected camera
or new texture pass. This does not model discharge, erode the banks or
place rocks in the flowing channel.

An original tile, a rejected detail patch and the outer ring of a pilot
tile retain their original land use. Old spans at difficult junctions
can still show that coarser tint. Verify changes in a browser and on a
headset separately from desktop timings.
