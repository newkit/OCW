# The simpler workshop

**Branches:** `workshop-simple` (`8b2451c8`, stages 1 to 4 done and checked); stage 5 in work: `wip/ws5`. **Push only. Never merge or queue it until the user says so.**

**Stages:** 1 new order, 2 new pages, 3 tabs and list, 4 "My bikes" (all done); **5 better small pictures (running)**; 6 VR. Spec 4T; its questions Q1 to Q11 are open and built on proposal (a).

**Stage 5**
1. Small pictures that show what differs between wheels, gear sets, bars, saddles, glasses, hair and jerseys, readable at about 90 px. Today wheels and gears are cut off, dark on dark.
2. No black or empty square while loading; at most 48 pictures on phones.
3. Leftovers of stage 4: the rider stands small above an empty floor on "Name, height, weight" on phones; signs lie on the bike in Room; "Back" and the hearts lie on the wall sign; the "No answer" text is too long; Go Ride! hangs over the first bike on wide windows.

**Then:** independent review (tell neighbouring choices apart at phone size, page quickly in WebGPU, WebGL 2 and WebKit), finish, push. **Stage 6:** the workshop in the headset with the pointer; from the code it is probably not visible there today.

**Checks:** `make test-workshop-web` (150 checks passed for stage 4), the workshop tests, `scripts/merge-check.sh` without `--merge`.

**Not tested so far:** a real phone, Windows, the real accounts service.

## Rules for every job

`CLAUDE.md` holds them all. The ones that bite most often: `git lfs pull` in a new checkout; build and test only through `scripts/remote.sh` on the build machines, never on the coordinator, never on leela; sound off, made-up rider names; a regression test that fails without the fix; a spec row `| next |`, never a number; before/after pictures from the same camera into `test-output/`; no host names or home paths in files. The way to main: independent review, `scripts/merge-check.sh`, push, `scripts/merge-queue.sh add BRANCH`.
