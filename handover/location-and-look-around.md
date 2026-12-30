# Handover: "Where I am" and "Look around with the phone" (AR mode) in the OCW browser app

State: 30 December 2026, 13:40 (CET). Repository: `github.com/newkit/OCW`.

## 1. What the user asked for (30 December 2026, in German)

1. "Baue in die Browser-Version folgende Funktionalität ein, und zwar ein Icon bei den anderen Icons oben in der Leiste, mit dem der aktuelle Standort meines Mobilgeräts mit im Spiel dann angezeigt und gerendert wird."
2. "Füge zu diesem Location Mode auch einen AR-Modus hinzu, dass wenn man sein Handy in die bestimmte Richtung hält, dass dann auch das Bild entsprechend der Blickrichtung angepasst wird."
3. "Wenn du fertig bist, dann roll das Ganze auf OCW-Test aus."
4. "Wenn du den AR-Modus fertig hast, gib mir einen Link, dass ich es mir anschauen kann."

The user has not been asked about, and has not approved, a release to production. The user writes German; answer in German, in plain words.

## 2. Where the work is

| Branch on GitHub | Commit | What it is |
|---|---|---|
| `web-my-location-wip` | `1879dab5` | Snapshot of the location button (39 files, about 3,700 lines) |
| `web-location-ar-wip` | `875e61f6` | Snapshot of the AR mode (22 files, about 3,000 lines) |

- **Newer automatic snapshots** (every 20 minutes): `wip/web-my-location` and `wip/web-location-ar`; `wip/local-look-trial` is a trial that joins both. Prefer those.
- Both are **unreviewed snapshots, not finished work**, taken at 13:36 from the two running jobs. Both start from `56a68c06` (spec 13.22 plus the version bump to 0.2.18). Main is at `0f688830` (13.23).
- A trial merge of the two with each other, and of the location branch with main, showed no text conflict. The merged result has not been compiled.
- The finished work is meant to go to `web-my-location` and `web-location-ar`. Neither exists on GitHub yet.
- **The original jobs are still running** and keep changing their own copies. Have them stopped before somebody else continues, or the work is done twice.

## 3. State of the location button (AR needs it)

**Written:** the button with its states (off, searching, on, refused), the way to the nearest road in the same page, the question before a ride in progress or a shared ride is left, the pin with its accuracy circle in 3D and on the navi map, all notes, the privacy rules, spec section 3.2.9 with question Q1, the browser test.

**Last results seen**

| Check | Result |
|---|---|
| Unit tests of the shared rules (`here`) | 34 passed |
| `ocw-web` tests filtered to `here` | 4 passed, **1 failed**: `a_place_in_another_region_is_ridden_in_the_same_page` ("The list of maps did not load"). Extra error output was then added to the test; the new run has no result yet |
| Browser test in WebKit (Mac) | 37 of 41 checks passed. **Failed:** `ride` and `poor` (each 300 s without the expected state), `outside` (2 checks: no offer of the nearest region) |
| Browser test in Chromium (marge) | no result yet |
| Clippy | the last run seen had faults in `ocw-web` (complex type, `Some(x).filter`) and earlier one in `ocw-render` (constant assertion); not seen clean since |

The failing unit test and the failing browser cases have one thing in common: all need the list of maps or map blocks to arrive. A shared cause is likely but **not proven**. Start there: `crates/ocw-worldstore/src/globe_blocks.rs` (`BlockSource::lines`, changed on this branch because the earth's address names no zone), `crates/ocw-ui/src/here.rs`, `apps/web/src/here_tests.rs`.

**Not done:** independent review, pictures and video, `scripts/merge-check.sh`, merge.

## 4. State of the AR mode

**Written**

| File | Content |
|---|---|
| `crates/ocw-client/src/look_around/mod.rs` | Sensor values to camera direction, as quaternions; smoothing; correction by hand |
| `…/look_around/declination.rs`, `assets/geomag/` | Magnetic to true north with the World Magnetic Model 2025 (public domain, licence entry in the manifest) |
| `…/look_around/view.rs` | When the control shows, all its texts |
| `…/look_around/tests.rs` | Simulated iPhone and Android phones in all four screen rotations |
| `crates/ocw-render/src/look_around.rs`, change in `camera.rs` | Camera at the real place, eye height 1.6 m, 65° on the long side of the picture; the old camera comes back afterwards |
| `crates/ocw-ui/src/look_around.rs`, change in `touch.rs` | Glue, finger drag, `LookAroundPlugin` |
| `apps/web/src/look_around.rs`, `apps/web/web/ocw-look.js` | Browser sensors, iPhone permission inside the tap |
| `scripts/test-web-look.py` | Browser test with made-up sensor events; uses the sun as the landmark |

Numbers chosen: trembling below about 0.4° is averaged over 0.25 s, turns are followed with 0.025 s, the compass over 4 s, and a compass worse than 25° shows a warning.

**Last results seen**

- Pure maths: 13 passed, 5 failed. The job found the cause in the tests' own angle helper (undefined at exactly 90° tilt) and changed it. **No passing run after that change has been seen.**
- `ocw-render` did not compile in the last run seen (an `Arc` closure at `look_around.rs:169`). It was changed afterwards; the next run is still waiting for a build machine.
- **The browser part has never been compiled or run**, because it uses code of the location branch.

**Still to connect** (nothing on the AR branch refers to these yet)

1. Merge the location branch in.
2. `crates/ocw-ui/src/lib.rs`: `pub mod look_around;`
3. `apps/web/src/lib.rs`: the module, and a `lookEvent(kind, values)` export beside `hereEvent`.
4. `apps/web/src/plugin.rs`: add `WebLookAroundPlugin` beside the location's plugin.
5. `apps/web/web/index.html`: load `ocw-look.js`; add its elements to the page's list of own controls, as the location button did.
6. `scripts/build-web.sh`: copy `ocw-look.js`. `Makefile`: a target `test-web-look`.
7. `crate::here` must offer what the AR code uses: `HereIcon`, `HereSet`, `page_call`, `device`.
8. Spec 3.2.9: the part *Look around with the phone*, a `| next |` row, and an open question on mixing in the phone's camera picture, with a proposal; then regenerate Appendix C.

## 5. Remaining steps, in order

1. Fix the failing map-list cases of the location button; get unit tests, clippy, Chromium and WebKit green.
2. Independent review, then `scripts/merge-check.sh`, push `web-my-location`, `scripts/merge-queue.sh add web-my-location`.
3. Connect the AR mode (section 4), get its tests green, review, check, push `web-location-ar`, queue it after the location button.
4. Pictures at phone size (north, east, south, west, up, down) and a short video of a turn into `test-output/`; look at them and send them to the user.
5. When both are on main and GitHub's checks are green: check the privacy rules below once more, have that commit deployed to **ocw-test**, and take a solo ride there as a check.
6. Send the user the link `https://ocw-test.newk.it/ride/` with short steps for the phone.
7. A test on a real iPhone and a real Android phone. No simulated test proves that the compass direction is right.

## 6. What the feature must do

- Sensors and location are asked for **only inside the rider's tap**, never at page start. The AR control appears only while the location is on, and only on touch devices with these sensors.
- The camera looks where the back of the phone points, with a level horizon, upright and sideways, without flips when looking straight up or down.
- True north. An iPhone gives a magnetic heading (`webkitCompassHeading`), Android `deviceorientationabsolute`.
- No permission, no sensor or no compass: one short plain sentence, and the finger turns the picture. Dragging also corrects a wrong compass; a button takes that back.
- One safety sentence at first use. No extra cost when off. Nothing reloads while turning.
- Only the game world is drawn. The phone's camera is **not** used.

**Privacy, fixed:** exact position and viewing direction stay on the device. They must not appear in any request, address, log, console line, stored value, share link, server message or FIT file. Known and told to the user: the names of the map files read reveal the rough area. Tests use public squares only, never a guess at where the user is.

## 7. House rules that matter here

- Read `CLAUDE.md` and spec 2.2.1 and 3.2.9 first. Nothing may cover the choice at a junction.
- Run `git lfs pull` in a new checkout. Build and test only on the build machines through `scripts/remote.sh`, never on the coordinator. **Do not use leela.** Chromium and pictures on marge, WebKit on the Mac. Sound off, made-up names, no public game rooms.
- Never commit `config/machines.toml`, `config/ssh/` or secrets. No host names or home paths in files.
- Checked branches reach main through the merge queue. Deploys go only through the private deploy kit, by the session that owns it. **Production and publishing a release need the user's explicit yes.**

## 8. Open questions for the user

- Should a later stage mix in the phone's camera picture ("real" AR)?
- Spec 3.2.9 Q1: a recorded ride from one's own place starts near the front door. Proposal: ask when saving or uploading whether the start shall be left out.
