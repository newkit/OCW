# World building

Read the relevant part of [spec 4](../../SPECIFICATION.md) and the
[shared rules](../../AGENTS.md). Use one build driver for every region.
Keep the checks below effective on every world, including small test builds.

## Build and inspect

1. On the coordinator select an enabled Linux builder with capacity for the
   piece. See [build machines](builds.md). Use
   `scripts/two-pass-build.sh scripts/two-pass/REGION.conf [STAGE]`.
   [bf-proof](../../scripts/two-pass/bf-proof.conf) is the small trial.
   Add a configuration under [two-pass](../../scripts/two-pass/) for a new
   region. Keep the driver shared.
2. Keep the data and renderer versions identifiable. Streaming clients
   verify signed roots and prefetch tiles around the rider. Compare on the
   same pinned root before changing the data. Test cached offline regions
   as well. A client release alone cannot add absent tile data.
3. For detailed streams and small ponds, check the region's `WATER_DETAIL`
   setting and the `OCW_TP_WATER_DETAIL` override in
   [step.sh](../../scripts/two-pass/step.sh). The default is off. Test old
   and rebuilt tiles, including moving cameras across tile edges. See
   [water detail](../testing/water-detail.md), [banks](../testing/water-banks.md)
   and [performance](../testing/water-perf.toml).
4. Inspect the checks for each stage, including the cut grid. A successful
   wrapper exit alone cannot establish that the world passed. Capture the
   affected places with [grid-world-shots.sh](../../scripts/grid-world-shots.sh)
   and the lists under [shots](../../scripts/two-pass/shots/).
   [world-profile.sh](../../scripts/world-profile.sh) compares a build with
   a reference. Keep [publication](releases.md) separate from building.

## Clear the full road

Every rideable road, track and path keeps its entire width for drawing and
collision. Required headroom is 4.5 m on roads, 3 m on tracks and 2.5 m on
paths. New objects must participate in the clearance checks. See
[road_rules](../../crates/ocw-render/src/road_rules.rs) and the
[findings registry](../../crates/ocw-worldgen/src/findings.rs).
`world-builder walls-check` sweeps the profile (`clear.*`, I25). Never
extend `CLEAR_OPEN` or relax a check to get a passing build.

| Case | Rule and check |
| --- | --- |
| Plants, spec 4.6.1 | Use [road_clear](../../crates/ocw-world/src/road_clear.rs) for generated plants, including crowns. Place stored trees after junctions and run `plants-check`. Mapped OSM trees are the exception. Keep them at their exact locations in `VEGE`, with collision, and report them. |
| Bridge structure, spec 4.8.6 | [bridge_clip](../../crates/ocw-world/src/bridge_clip.rs) trims or omits railings, walls, pillars, arches and towers. Check road lips, skirts and retaining walls against other carriageways, junctions and places. Old data missing `BRRL` needs a rebuild for this clipping. |
| Underpasses | Keep the lower route open under the upper deck. Abutments, terrain and banks stay outside its width and headroom. See [passages](../../crates/ocw-world/src/passages.rs) and `passage.closed` (I25). Inspect forks, twin tunnels and ways less than 2.2 m apart under spec 4.8.6 Q2. |
| Adjacent roads at different heights | Use `JunctionSet::edge_span` for road strips, vehicles, riders and lane markings. Leave at least the lower road's lanes and take the rest from the upper one. Place the wall beside the lower road. Check `walls.on_road.beside` (I25) and review listed exceptions. |
| Fences and gates | Resolve `OBST` once through [obstacles](../../crates/ocw-world/src/obstacles.rs), `resolved_tile`. A gate cuts one opening along the fence, hedge or wall. Deduplicate lines and point/way gates. Keep road openings clear in rendering and collision. Run `fences-check` (`occupancy.barrier_in_barrier`, I23). |
| Sloping buildings, spec 4.8.11 | Use [plan_wall](../../crates/ocw-world/src/looks/house_site.rs) for meshes and validation. Keep one set of floors and step windows down to each side's own ground. A plain base may reach one storey plus the plinth. Check `building.base_over_storey`, `building.window_buried` and `building.door_buried` with `buildings-check` (I15). |

## Draw one surface

Where ways overlap within 0.3 m of height, rank them by road class, width
and then the older OSM way. End the smaller surface at the bigger one's
edge. Never use a local edge index to decide precedence. The client and
server can number edges differently.

Route all surfaces, including open tunnel stretches, bands and verges,
through [junction_mesh](../../crates/ocw-render/src/junction_mesh.rs),
`drawn_tile`. Keep [one_surface](../../crates/ocw-render/src/one_surface.rs)
consistent with `ocw_world::network::over` for the server, bots and prediction.
Check `road.overlap` (I18, spec 4.8.10 R3) and look for missing surface
where a way was shortened. Crossings at different heights are distinct.
Inspect `road.overlap.apart` for separations under 2.2 m.

```sh
world-builder road-rules --world PATH/grid.json#ZONE --gate road.overlap
world-builder holes --world PATH/grid.json#ZONE --opened
```
