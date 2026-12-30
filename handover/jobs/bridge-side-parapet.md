# Bridge parapets between a road and a footway

**Branch:** newest `wip/bridge-side-parapet-final` (`cc3102b2`); the pushed `bridge-side-parapet` (`0c98b0e3`) is the version **before** the review. **State:** the review's findings are worked in, pictures made, the full check waits for a machine.

**Rule (spec 4.8.6):** between two ways on a bridge stands one whole barrier, at least 0.15 m off both, or none. The concrete kind needs 0.65 m, a steel railing 0.4 m.

**The review stopped the first version for:**
- short new walls between lanes that part only for a moment, one of them a free-standing block in a trunk road (Andorra 42.51402 N 1.55280 E; 18 of 33 sides there, 3 of 22 in Tenerife);
- two barriers in one strip where the footway lies more than 0.6 m higher or lower (Andorra 42.47464 N 1.49052 E; Tenerife 28.50575 N 16.19090 W);
- pale lines or green wedges at some bridge ends (the same Andorra place; Liechtenstein 47.11147 N 9.53304 E).

Two commits answer these ("no block of parapet between lanes that part for a moment", "no hole in a deck at a kink"). **Check the listed places again** before you queue; their final result has not been reported yet.

**Code:** `crates/ocw-world/src/bridge_clip/strips.rs`, `crates/ocw-render/src/junction_mesh.rs`.

**Good to know:** older apps draw fewer railings on maps built with this, so release the app before or together with the maps.

## Rules for every job

`CLAUDE.md` holds them all. The ones that bite most often: `git lfs pull` in a new checkout; build and test only through `scripts/remote.sh` on the build machines, never on the coordinator, never on leela; sound off, made-up rider names; a regression test that fails without the fix; a spec row `| next |`, never a number; before/after pictures from the same camera into `test-output/`; no host names or home paths in files. The way to main: independent review, `scripts/merge-check.sh`, push, `scripts/merge-queue.sh add BRANCH`.
