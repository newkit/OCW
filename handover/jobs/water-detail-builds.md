# Detailed water for the map builds

**Branch:** `water-detail-builds` (`3e1542e2`). **State:** the review's findings are worked in; Black Forest test piece built; the full check is running; not queued.

**What it does:** streams and ponds get a bed, banks and stones when a region is built with `WATER_DETAIL=1` (once: `OCW_TP_WATER_DETAIL=1`). **Off by default**, so merging changes no map. Liechtenstein: 34.1 of 255.8 km of stream and 20 ponds have it; ends fade over 10 m; no generated plant stands in such water (gate `plants.in_water`).

**Findings of the review, to be repaired before it is switched on**
- Plain gaps of 5 to 11 m in the middle of clear streams: 29 in Liechtenstein, 92 in Andorra, 55 in the Black Forest piece.
- Water standing above the ground behind a visible wall on slopes (pond 42.45211 N 1.46944 E, up to 2.48 m; streams up to 1.43 m).
- Streams turning plain where they cross the border of a 1 km tile.
- Frame time and memory never measured on phones or the light browser version. The map grows by 11 % in Andorra, 30 % in the Black Forest piece.

The last job has worked on these, with a stream now running over a tile border in one colour. Its final numbers are not reported yet.

**The user is waiting for:** a stream in Malbun ended with a hard cut. Show the same view with the ending repaired and name the actual cause.

**Code:** `crates/ocw-worldgen/src/water/{channel,pond}.rs`, `water/detail/`, `crates/ocw-render/src/water/detail.rs`. **Docs:** `docs/testing/water-detail.md`.

## Rules for every job

`CLAUDE.md` holds them all. The ones that bite most often: `git lfs pull` in a new checkout; build and test only through `scripts/remote.sh` on the build machines, never on the coordinator, never on leela; sound off, made-up rider names; a regression test that fails without the fix; a spec row `| next |`, never a number; before/after pictures from the same camera into `test-output/`; no host names or home paths in files. The way to main: independent review, `scripts/merge-check.sh`, push, `scripts/merge-queue.sh add BRANCH`.
