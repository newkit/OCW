# No double payment after a lost answer

**Branch:** `wip/purchase-key-per-intent`. **State:** a first version passed its tests (64 of 64 browser checks). It is now being changed to use the solution of `workshop-simple`; that version's tests are running.

**Fault:** with an account, every press sends a purchase under a new key. If the answer is lost although the purchase was booked, pressing again pays twice.

**Rule to build:** the key belongs to the intended act. While the outcome is unknown, a repeat uses the same key and the same body. A definite answer (done or refused) ends it, so a deliberate second purchase gets a new key. Sale and repair work the same way. The accounts service answers a known key with the first answer and refuses the same key with another body (422).

**Take from `workshop-simple`:** `crates/ocw-account-api/src/once.rs` (repeats after 1 s and 4 s, then "No answer"; 20 s limit in the browser). Bring nothing else of the new workshop into main.

**Also found and repaired here:** signing in while the workshop is open made the chosen part jump back to the first one on every frame.

**A trap:** one desktop workshop test hung for hours at full load, because leaving the workshop opens the menu, which then took the test's keys. Put a time limit on the test runs.

**Next:** tests through the apps' input, `make test-workshop-web`, full check, queue.

## Rules for every job

`CLAUDE.md` holds them all. The ones that bite most often: `git lfs pull` in a new checkout; build and test only through `scripts/remote.sh` on the build machines, never on the coordinator, never on leela; sound off, made-up rider names; a regression test that fails without the fix; a spec row `| next |`, never a number; before/after pictures from the same camera into `test-output/`; no host names or home paths in files. The way to main: independent review, `scripts/merge-check.sh`, push, `scripts/merge-queue.sh add BRANCH`.
