# Checking water on streamed Earth

## Stream faces and road crossings

Run the unit checks with

```sh
cargo test --locked --lib -p ocw-render -p ocw-world -p ocw-worldgen -- water stream_clears
```

For a larger sample, put the paths of complete, verified local Earth tiles
in a text file, one path per line. The diagnostic reads the tile files
directly. It does not fetch files, resolve manifests or validate signatures.

```sh
cargo run --locked --release -p ocw-render --example water-tiles < tiles.list
```

Both halves of a river or stream must face up. The inside of a short bend
can close to a single corner. A zero-area face there is omitted. The builder
and renderer use the same cross sections. Lake and sea triangles use their
existing grid.

The renderer fits stream triangles to the drawn pavement before packing
the road mesh. The road stays fixed. At each overlap the water must lie at
least 5 cm below the surface, except where the entire overlap passes at
least 4.5 m above it. A stream under a high bridge stays at its own level.
On an older tile without culvert cuts the stream can disappear into the
ground at the road. This check is made once when building the tile mesh.

During generation, the road clearance sweep inspects the stream before
that correction. This keeps the original defect visible to the builder.
Run `cargo test --locked -p world-builder --bin world-builder -- roads_free_tests`
to check that the inspection detects an unbridged crossing and that
settling the road leaves stream sections on both sides.

The diagnostic checks winding and independently probes the nearest
up-facing road at each triangle's corners, edge midpoints and centre:
the lanes with the sidewalks, and separately the shoulders with the
kerbs. It also counts where the ground lies over a stream, with straight
faces between its points and laid on the ground as the apps draw it. It allows 1 mm for rounding. A shared point counts for every
triangle using it. Counts are samples, not distinct crossings. It returns
an error for invalid faces or remaining close samples. It sees only the
road mesh in that tile. Also check tile boundaries in a ride with both
neighbours loaded. Median and p95 measure just the crossing check for
tiles containing streams.

For a visual regression, use Earth `2026.12.22.2`, tile `32N/457/5404`.
Look at the Rennbach near 48.79370° N, 8.41801° E from above and from the
bank. With back-face culling on, the same surface should be visible as
with culling off. Repeat after reloading the tile and with low-memory
packing enabled. Check a road crossing and a clear bridge from the bike.
