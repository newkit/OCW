# "Enter VR" hidden at junctions

**Branch:** `vr-enter-at-junction` (`c88a5e45`, on top of 0.2.18). **State:** built, own full check passed; the independent review is running; not queued.

**Fault:** on the browser's VR page the button stood where the junction arrows come up, so the rule "nothing covers the choice at a junction" (spec 2.2.1) hid it. On a ride from Vaduz it was missing in 92 of 168 looks.

**Done:** the page puts the button into the first free place from the top and keeps the arrows' area free at all times, so it no longer moves or vanishes. The trainer box is closed behind a small "Pair trainer" button. The rule itself and `ocw-junction.js` are unchanged.

**Tests:** `test-web-xr.py` 17 of 17 at the junction and 81 of 81 in full; `test_web_junction.py` 387 checks on the page alone and 187 with the real app; merge check passed.

**Next:** take up the review's findings, merge main in, check, queue.

**Not tested:** a real headset; the menu or console open; the box closing by itself after a real trainer connects; WebKit with the real app.

## Rules for every job

`CLAUDE.md` holds them all. The ones that bite most often: `git lfs pull` in a new checkout; build and test only through `scripts/remote.sh` on the build machines, never on the coordinator, never on leela; sound off, made-up rider names; a regression test that fails without the fix; a spec row `| next |`, never a number; before/after pictures from the same camera into `test-output/`; no host names or home paths in files. The way to main: independent review, `scripts/merge-check.sh`, push, `scripts/merge-queue.sh add BRANCH`.
