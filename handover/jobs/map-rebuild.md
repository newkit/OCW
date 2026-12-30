# Rebuilding the maps

**The user approved building**, not publishing. **State:** not started, waits for the branches below. Riders still get map version 2026.12.22.2.

| Region | Waits for | Time |
|---|---|---|
| Liechtenstein | `bridge-side-parapet`, `water-detail-builds` | about 28 min |
| Andorra | the same | about 33 min |
| Tenerife | also `tunnel-squares`, `tenerife-steep-start` | about 5 h |
| Black Forest north | also `tunnel-squares`; first piece r1c1 alone | not measured with this version |

**How:** `scripts/two-pass-build.sh scripts/two-pass/REGION.conf`, pictures with `scripts/grid-world-shots.sh` and `scripts/two-pass/shots/`. The big pieces need ct5000. Every gate must pass; never loosen one.

**Detailed water** only if its gaps and raised edges are repaired, else without.

**After each build:** look at pictures of the known trouble spots, compare with the old map, send them, and **ask the user for that region** before anything goes online. Publish the app first or together with the maps.

**Never delete** the grid copies `blackforest-north-cb-20261220` and `earth-regions-20261221` on marge: they are the only ones.

**Afterwards:** the next stages of the rule "nothing obstructs the road" (spec 4.8.6), 4 and 5.

## Rules for every job

`CLAUDE.md` holds them all. The ones that bite most often: `git lfs pull` in a new checkout; build and test only through `scripts/remote.sh` on the build machines, never on the coordinator, never on leela; sound off, made-up rider names; a regression test that fails without the fix; a spec row `| next |`, never a number; before/after pictures from the same camera into `test-output/`; no host names or home paths in files. The way to main: independent review, `scripts/merge-check.sh`, push, `scripts/merge-queue.sh add BRANCH`.
