# Browser frame rate dropped with the realistic look

**Branch:** none yet, this job only measures. **State:** cause narrowed down, last series of measurements running.

**Task:** 0.2.18 rides slower in the browser than 0.2.17. Find out why, then repair it without losing the look.

**Measured** (M1 Mac, WebGPU, quality High, one clean run per value):

| | before the realism merge | since then (13.13) |
|---|---|---|
| Vaduz | about 41 fps | about 30 fps |
| Forest | about 42 fps | about 29 fps |
| Main drawing pass on the GPU | 14 to 19 ms | 30 to 31 ms |

- Start takes 8 to 9 s longer in Vaduz, 5 to 7 s in the forest. The app uses far less memory (437 / 568 instead of 778 / 984 MB).
- Pull requests 15 and 16 are not the cause.
- Switching off single effects gains about 1 ms each; without the texture set about 3.5 ms. Quality Low takes 17 ms.
- **Strongest lead:** without `discard` in the fragment shader the pass takes 8.7 instead of 31.5 ms. That also changes what is drawn, so not all of it is a real gain.

**Next**
1. List which materials use `discard`, which of those are new since 13.13, and what each costs.
2. Keep `discard` only for materials with holes (leaves, fences); opaque ones get a pipeline without it. This is a proposal, not yet tried.
3. Compare pictures, then repeat the runs: WebGPU, WebGL 2, day and night, at least four interleaved runs per build.

**Tools:** `window.ocw.frames()` gives frame times and hitch causes. Use the published map from the test site's static files, never a game room.

## Rules for every job

`CLAUDE.md` holds them all. The ones that bite most often: `git lfs pull` in a new checkout; build and test only through `scripts/remote.sh` on the build machines, never on the coordinator, never on leela; sound off, made-up rider names; a regression test that fails without the fix; a spec row `| next |`, never a number; before/after pictures from the same camera into `test-output/`; no host names or home paths in files. The way to main: independent review, `scripts/merge-check.sh`, push, `scripts/merge-queue.sh add BRANCH`.
