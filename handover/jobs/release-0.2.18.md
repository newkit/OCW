# Release 0.2.18

**State:** version 0.2.18 is on main; **no tag, nothing published**. Files were built from `56a68c06` and tested; they are outdated, because three browser faults come first.

**Waits for:** `vr-enter-at-junction`, `webkit-dressing-room`, and a repair of the browser frame rate.

**Then**
1. Build every file again from the new main (`release-prepare`, `release-check` in the Makefile). File names carry the commit, so names and notes change.
2. Correct the notes: which faults are repaired, download size, mirror link only once the files are there.
3. Test: Linux AppImage, Windows zip, macOS app, ride page and workshop page in Chromium and WebKit, VR page.
4. **Ask the user before publishing.** `make release-publish` takes everything in its folder, so keep the Windows installer out of it.
5. After publishing: move `latest`, README link, mirror. Production is a separate yes and covers server, maps, home page, ride page and workshop app together, installed from the release's files.

**Still open from the first test:** a person has to start the Windows zip on a real desktop, the game on an unlocked Mac, and really install the MSI once. No release gets the MSI before that.

## Rules for every job

`CLAUDE.md` holds them all. The ones that bite most often: `git lfs pull` in a new checkout; build and test only through `scripts/remote.sh` on the build machines, never on the coordinator, never on leela; sound off, made-up rider names; a regression test that fails without the fix; a spec row `| next |`, never a number; before/after pictures from the same camera into `test-output/`; no host names or home paths in files. The way to main: independent review, `scripts/merge-check.sh`, push, `scripts/merge-queue.sh add BRANCH`.
