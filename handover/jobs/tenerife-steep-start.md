# The steep start of the route Puerto de la Cruz – Teide

**Branch:** `wip/tenerife-steep-start` (from main 13.23). **State:** looking for the cause. A command `steep-roads` that lists steep roads is written; its run waits for a machine.

**Fault:** the route begins on Calle Valois with a slope of 40 to 53 % in the built world. A rider notices it in the first minute.

**Task**
1. Find the cause: elevation model under buildings, heights in OSM, a bridge or steps, or smoothing between fixed points.
2. Measure what slope the street really has from the data we have.
3. Repair it at the cause, for every world. **Do not flatten streets that really are steep.**
4. List the other rideable roads above 30 % in the four regions and say which are real.
5. Add a finding to the world check that lists such slopes with their reason.

A box build of the town is enough as proof; no full Tenerife build.

**Code:** `crates/ocw-worldgen/src/steep_roads.rs`, `apps/world-builder/src/steep_cmd.rs`, examples `ride-grades.rs` and `surface_at.rs` in `crates/ocw-world`.

**Needed for:** rebuilding Tenerife.

## Rules for every job

`CLAUDE.md` holds them all. The ones that bite most often: `git lfs pull` in a new checkout; build and test only through `scripts/remote.sh` on the build machines, never on the coordinator, never on leela; sound off, made-up rider names; a regression test that fails without the fix; a spec row `| next |`, never a number; before/after pictures from the same camera into `test-output/`; no host names or home paths in files. The way to main: independent review, `scripts/merge-check.sh`, push, `scripts/merge-queue.sh add BRANCH`.
