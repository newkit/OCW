# Checking detailed water in Earth tiles

This is an opt-in builder experiment for the 1 km UTM tiles with 201
samples per side. The default build still writes the original terrain,
area water and stream lines. The experimental build writes those same
surfaces and an optional `WDET` section. There is no new file to fetch,
trust setting or change to the server.

## Local pilot

Start with the inputs in [Checking an imported waterway](water-import.md).
For the Rennbach check use a Karlsruhe extract covering at least
8.4070,48.7825 to 8.4355,48.8018 and keep complete ways. Use a high
resolution DTM. The reference run used a Geofabrik extract dated
2026-12-27 (© OpenStreetMap contributors, ODbL 1.0), DGM1 resampled to
2 m (Datenquelle: LGL, www.lgl-bw.de, dl-de/by-2-0) and
N48E008.hgt from NASA SRTM via AWS Terrain Tiles. Keep source data and
the generated files outside the checkout.

With the builder on the path, run the following from the input directory.
Use a fresh output directory for each run. These are intermediate files
for cutting Earth tiles.

```sh
set -eu
build_water_tiles() {
    output=$1
    shift
    mkdir "$output"
    world-builder package --pbf pilot.osm.pbf --poly karlsruhe-regbez.poly \
      --bbox 48.7920,8.4145,48.7949,8.4235 --projection utm \
      --hgt N48E008.hgt --dem tif --dem-attribution lgl-dgm1 --dem-attribution srtm \
      --name 'Rennbach pilot' --id water/rennbach --out "$output/build.ocwpkg" "$@"
    world-builder grid --world "$output/build.ocwpkg" --out "$output/grid"
}

build_water_tiles control
build_water_tiles enhanced --water-detail
diff -qr control/grid/blocks enhanced/grid/blocks
```

Use the same builder, profile and source data in both runs. The flag
requires area import and the regular cleaning and safety checks. Inspect
the build findings and the reported counts of ponds, runs, spans,
unsolved inputs and rejected candidates. The line `water detail:` gives
the kilometres with a bed and those left plain by reason, and
`build.water-detail.tsv` lists every stretch left plain with its way,
reason, length and place. It also counts the breaks under 25 m inside a
stream by reason, the breaks that keep the stream's colour (up to 40 m,
also over a tile border) and the ponds left plain because they would stand
more than 1 m above the ground. Byte counts in the builder
report are before compression. Compare the sizes of the actual tiles too.

To check the old reader, cut both intermediate results with an unmodified
builder at `32203dac` and compare the two output directories with
`diff -qr`. Every tile, block and the index should match. To inspect the
enhanced render geometry, set `DATA` to the input directory, then run
these from the checkout.

```sh
find "$DATA/enhanced/grid/tiles" -name '*.ocwtile' | sort |
  cargo run --locked --release -p ocw-render --example water-tiles
cargo test --locked --lib -p ocw-world -p ocw-worldgen -p ocw-worldstore \
  -- water_detail water::detail detailed_water
cargo test --locked --lib -p ocw-render water
OCW_WATER_PILOT="$DATA/enhanced/build.ocwpkg" cargo test --locked --lib \
  -p ocw-worldstore a_detailed_water_pilot -- --ignored
```

The example checks the ordinary ribbons and area surfaces as well as the
combined detailed mesh. Inspect failed tiles individually. Its timings
measure the ribbon crossing correction only. The signed Earth test
builds a local fixture, checks the pinned root, rejects a corrupt range
and loads, evicts and reloads the detail with its owning tile. The
optional pilot test repeats this using the small local build, reverses
the arrival order and checks that the second pass uses cached objects.

## What to inspect

* At a border a 40 m gap keeps the colour on both ends. At 45 m the
  colour fades. Count the repeated crossing span once. Exercise both
  cases in `the_repeated_span_counts_once_in_the_forty_metre_break`.
* Compare the waterline to the original ground on the downhill shore,
  including points clipped between rows. The limit is 0.5 m in the
  channel and 0.7 m in its 10 m transitions. Check the dip at 47.082515,
  9.576497 and the pond at 42.45211, 1.46944. The latter must stay plain
  when the detailed shore would rise more than 1 m.

* Inspect tile 32N/457/5404 at the Rennbach and Mittelbach confluence
  and at pond 912451858. Check from above and obliquely. Look for an
  uncovered bed, a triangular gap at a transition, a duplicated surface,
  water on a road and a pond extending beyond the mapped shore.
* Look at the ends of the runs from a rider's height. Over the last 10 m
  the bank, stones, colour and current fade into the plain ribbon. No
  isolated run is shorter than 50 m. `world-builder plants-check` counts
  the plants in detailed water (0, a gate) and on plain streams.
* Check the same views after eviction and after changing which neighbour
  loads first. Compare old and new clients. Test a zone cut, an island,
  a culvert and a steep bank. Keep the existing safety gates enabled.
* Record wire bytes, resident bytes and separate decode and mesh times.
  Include wet tiles and untouched tiles. Compare warm and cold loads.
  Check the lean mesh as well as the regular mesh before any rollout.

The pilot keeps the old water over ambiguous intersections, near roads,
buildings and tile borders and where a downhill fit would exceed the
survey limits. A reach can end earlier to meet an existing draped span.
The terrain cell layer handles a shared strip of at most three cells
outside the mapped pond where the old area surface would otherwise show
through. The outer tile ring stays unchanged, so a neighbour need not
load to close a seam. A zone cut through the detail or a later change
to the height of a joining grid corner retains the original tile.

## WDET version 1

All numbers are little endian. The section begins with a version byte
and a u32 tile count. Every record has an i32 tile x and z, a u32 byte
length and one raw DEFLATE stream. Each record inflates to at most 8 MiB.
A reader can skip the entire section, an unknown version or a record it
does not need. The existing integrity checks still cover the stored
bytes. A malformed record of a recognised version fails decoding.

Each decoded record contains these fields in order.

1. Tile size in metres (f32).
2. A u32 count of vertices. Eight f32 values per vertex store local x,
   bed elevation, local z, surface elevation, downstream velocity x and
   z, distance along the reach and signed distance to the shore. Positive
   shore distance is underwater. Velocity is an estimate for appearance.
3. A u32 cell count. Each cell has its row-major u32 ground cell index,
   a u8 flag to suppress old area water, then a u32 face count. Each
   upward face has a u8 kind (0 bank, 1 pond, 2 stream) and three u32
   vertex indices. The faces cover the whole cell. A wet face uses the
   same horizontal triangle at the bed and at the surface.
4. A u32 count of replaced stream spans. Each pair of u32 values names
   a WATR line and the first point of the span on this tile.

The terrain grid remains the prefix of the drawn vertex array. The near
mesh replaces the cell indices and appends the detailed vertices. The
far view keeps the coarse grid. Lighting and ground queries can sample
the same replacement triangles in tile coordinates.
