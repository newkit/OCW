# Junctions under a hill, and tunnel roofs across a road

**Branch:** `wip/tunnel-squares` (from main 13.23). **State:** code and tests being written in 24 files; no result yet, not reviewed.

**Task 1, Black Forest north, piece r1c1** still fails its gates: 18 places (121.5 m²) with ground on 12 junction squares inside the hill, one tree trunk on such a square, four gaps at portals (way 384526594, three on way 199800843). A junction under a hill needs a room of its own: walls and roof joined to the tubes, ground and plants kept out, every way through it open.

**Task 2, Tenerife:** near a roundabout above a motorway tunnel the tunnel's roof sticks out of the ground and lies across the road above. The upper road must be whole and free; where the cover is thin the roof becomes lower or flat; no hanging pieces of portal arches. Say whether the check saw this place, and make it see it if not.

**Proof wanted:** r1c1 with all gates at 0; Tenerife's test build, Andorra and Liechtenstein no worse. Never loosen a gate or add to `CLEAR_OPEN` to get through.

**Code:** `crates/ocw-world/src/tunnels/` (new: `crossed.rs`), `crates/ocw-render/src/{tunnel,tunnel_mesh,tunnel_clear}.rs`, `road_rules/clear.rs`, `crates/ocw-worldgen/src/{tunnels,plants,findings}.rs`.

**Needed for:** rebuilding Tenerife and Black Forest north.

## Rules for every job

`CLAUDE.md` holds them all. The ones that bite most often: `git lfs pull` in a new checkout; build and test only through `scripts/remote.sh` on the build machines, never on the coordinator, never on leela; sound off, made-up rider names; a regression test that fails without the fix; a spec row `| next |`, never a number; before/after pictures from the same camera into `test-output/`; no host names or home paths in files. The way to main: independent review, `scripts/merge-check.sh`, push, `scripts/merge-queue.sh add BRANCH`.
