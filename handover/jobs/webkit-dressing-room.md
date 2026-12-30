# Rider vanishes in the dressing room in Safari's engine

**Branch:** `webkit-dressing-room` (`fdeddb0e`, contains newer main). **State:** built and reviewed ("can be queued"); the last full check is running; not queued.

**Fault:** after about 25 s the rider's head, arms and legs and parts of the room disappear and never come back. **Cause, proven:** a fault in WebKit's optimising compiler (WebKit bug 316918, repaired there in August 2026). It copies small SIMD functions into functions without SIMD and loses half of the values.

**Done:** a build step pads the small SIMD functions above WebKit's 500 byte limit, so they are not copied. Before: 0 of 7 runs whole. After: 8 of 8, and 7 of 7 with the branch's own build. No measurable cost per frame; the modules are 7 to 9 MB larger unpacked, under 0.2 MB compressed.

**Next:** finish the full check, queue. After the release rebuild, watch the ride page for a minute in WebKit on the Mac.

**Limits:** not tried on a real iPhone or in Safari with WebGPU; memory on an iPhone not measured. `make test-workshop-webkit` needs an Apple silicon Mac and about 8 minutes, so run it by hand before each web release.

## Rules for every job

`CLAUDE.md` holds them all. The ones that bite most often: `git lfs pull` in a new checkout; build and test only through `scripts/remote.sh` on the build machines, never on the coordinator, never on leela; sound off, made-up rider names; a regression test that fails without the fix; a spec row `| next |`, never a number; before/after pictures from the same camera into `test-output/`; no host names or home paths in files. The way to main: independent review, `scripts/merge-check.sh`, push, `scripts/merge-queue.sh add BRANCH`.
