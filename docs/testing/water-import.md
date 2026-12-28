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

Map data © [OpenStreetMap contributors](https://www.openstreetmap.org/copyright)
via [Geofabrik](https://download.geofabrik.de/europe/germany/baden-wuerttemberg/karlsruhe-regbez.html).
