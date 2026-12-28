# Checking an imported waterway

Use the local OpenStreetMap extract used to build the world. The following
example looks at the Rennbach in the northern Black Forest.

```sh
cargo run --locked --release -p world-builder -- areas \
  --pbf data/blackforest/karlsruhe-regbez.osm.pbf \
  --at 48.79370,8.41801 --radius 180
cargo test --locked -p ocw-worldgen --lib water::network
```

The diagnostic prints the OSM way ID, width in metres and whether that
width was mapped or estimated. A covered way still connects its neighbours
in the graph. The existing surface builder omits its ribbon. For each
anchor in the search radius the diagnostic lists the node ID, incoming
and outgoing ways, and any control such as a weir or a culvert portal.
Directions follow OSM node order. Multiple outgoing ways or several
incoming ways with no outlet need inspection. A mapped split can be real.

Only shared node IDs join waterways. A channel can enter another in the
middle of a way. A bridge crossing at a different level stays separate.
Water areas retain their outer rings and islands, with connections on the
outer banks. Check the original tags before treating a basin as a permanent
pond. Near 48.79341° N, 8.42156° E the December 2026 extract marks an
intermittent retention basin. Near 48.79229° N, 8.42141° E it marks a pond.

The importer reads control tags during the existing node pass. The
diagnostic does not write tiles or change which widths are drawn.

## Fitting narrow channels

The profile diagnostic takes a small OSM extract, a complete local Earth
tile for the coordinate frame and optional GeoTIFFs covering the full
length of the waterways in that extract. Without grids it uses only the
terrain in that tile. Missing coverage is reported explicitly.

```sh
cargo test --locked -p ocw-worldgen --lib water::channel
cargo run --locked -p ocw-worldgen --example water-profile -- \
  extract.osm.pbf tile.ocwtile dtm/*.tif
```

Look for matching endpoint levels at confluences. The fit samples the
ground at most 3 m apart. It limits movement at a bend to 50 cm or one
quarter of the width, whichever is smaller. A protected bend keeps its
surveyed position. Both banks meet the water at the same height.
The bed is 18–45 cm deep. The fitted level can move at most 75 cm from
the initial estimate, 10 cm below the ground. The ordinary grade limit
is 30%. A mapped weir or waterfall allows a steeper first span.

The diagnostic checks the longitudinal fit before the builder tests
road and building clearances. Rejected reaches retain the original
geometry. Covered reaches have no exposed surface. Only natural channels
at least 2 m and under 8 m wide are candidates for the new bed.

## Fitting small ponds

The same diagnostic reports a pond's OSM ID, area, water level and
triangle count. It uses the standing water level solver to supply one
elevation for the pond and connected channel ends. Run the synthetic
geometry checks with `cargo test --locked -p ocw-worldgen --lib water::pond`.

The pond mesh keeps every bank segment and island. The bed meets the
level surface at each shoreline vertex and slopes down into the pond
by half the distance from shore, to a maximum depth of 1.5 m. This is
an estimate for drawing the bed. The surface and bed use the same
horizontal triangles, including small ponds between terrain samples.

The pilot accepts outlines up to 256 m across each axis and 2,048 bank
samples. Flowing, seasonal and engineered water, invalid rings, missing
levels and protected banks retain their previous treatment. Inspect
the reported exceptions before testing a tile. The diagnostic itself
does not replace terrain or water in a published world.

Map data © [OpenStreetMap contributors](https://www.openstreetmap.org/copyright)
via [Geofabrik](https://download.geofabrik.de/europe/germany/baden-wuerttemberg/karlsruhe-regbez.html).
