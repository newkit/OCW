# OCW: handover of the open work

**Update, 2 January 2027: these notes are history.** The jobs below stopped on 30 December. Another agent took the open work over and landed it on main through pull request 41 (31 December); 0.2.18 is released. For the present state see main, the open pull requests and the branch `codex/218-handover`. Do not continue from the `wip/` branches.

**Since then, 2 January 2027, 15:50 (CET):** pull request 53 is merged (main `0e8370ce`, spec 13.59). It holds pull requests 42, 43, 47, 48, 49, 51 and 52, and the first state of 50. GitHub's checks of it passed on Linux, Windows, WebAssembly and web; the two Mac checks got no machine there and are being run by hand. Pull request 50 (`codex/rider-anatomy`) is open again with later commits (eyebrows, beard edges, eyelids); its merge is not approved yet. Each merge now needs the maintainer's explicit approval, see `AGENTS.md`.

Old state: 30 December 2026, 15:00 (CET). Main is `0f688830` (spec 13.23, version 0.2.18, not released); GitHub's checks of it passed.
This branch (`wip/handover`) holds only these notes on top of main. Never merge it.

## How to take over

1. Read `CLAUDE.md` first: machines, checks, merge queue, privacy.
2. **The jobs below are still being worked on by the current session.** Agree with the user which one you take, and have that job stopped first. Otherwise two agents write the same code.
3. Start from the newest branch in the table. `wip/NAME` is an automatic snapshot of uncommitted work, replaced every 20 minutes: unreviewed, may not compile, never for main. Copy it to a branch of your own; do not push to `wip/`.
4. A finished branch goes: independent review, `scripts/merge-check.sh`, push, `scripts/merge-queue.sh add BRANCH`.
5. The user writes German and English. Use plain words, and send test pictures.

## Open jobs

| Job | Branch to start from | State | Next |
|---|---|---|---|
| **Location button** in the browser app | `wip/web-my-location` | Written. Last seen: 1 of 5 `ocw-web` tests and 4 of 41 WebKit checks failed; Chromium not seen | [details](location-and-look-around.md) |
| **AR mode**: the view turns with the phone | `wip/web-location-ar`; trial merge with the button: `wip/local-look-trial` | Written, browser part never seen running | [details](location-and-look-around.md) |
| **Enter VR hidden at junctions** | `vr-enter-at-junction` (`c88a5e45`) | Built, full check passed, review running | Take up the review, queue – [details](jobs/vr-enter-at-junction.md) |
| **Rider vanishes in the dressing room in Safari's engine** | `webkit-dressing-room` (`fdeddb0e`) | Cause proven: a fault in WebKit's optimising compiler (WebKit bug 316918). Work-around built, review passed | Rest of the full check, queue. Then watch the rebuilt ride page in WebKit for a minute – [details](jobs/webkit-dressing-room.md) |
| **Browser frame rate**: Vaduz about 41 to 30 fps since the realistic look (13.13) | no code yet | Cause: work per pixel in the main pass. Without `discard` in the shader that pass takes 8.7 instead of 31.5 ms on the M1, but the picture changes too | Find which materials need `discard`, keep it only there, compare pictures, measure again – [details](jobs/browser-frame-rate.md) |
| **No double payment after a lost answer** | `wip/purchase-key-per-intent` | Being changed to use `crates/ocw-account-api/src/once.rs` from `workshop-simple` | Tests, `make test-workshop-web`, full check, queue – [details](jobs/purchase-key-per-intent.md) |
| **Bridge parapets** | `bridge-side-parapet` (`0c98b0e3`), newer: `wip/bridge-side-parapet-final` | Review said: not yet. New short walls between lanes (Andorra 42.51402 N 1.55280 E), and double barriers where the footway lies more than 0.6 m higher or lower. Worked in, the last full check is waiting | Full check, queue – [details](jobs/bridge-side-parapet.md) |
| **Detailed water for the map builds** | `water-detail-builds` (`3e1542e2`) | Option `WATER_DETAIL=1`, off by default. Safe to merge that way. Short plain gaps in streams and raised edges on slopes are being fixed | Full check, queue. Turn it on only when both are fixed – [details](jobs/water-detail-builds.md) |
| **Tunnel roofs across a road (Tenerife), squares under a hill (Black Forest)** | `wip/tunnel-squares` | In work | Tests, test builds, review, queue – [details](jobs/tunnel-squares.md) |
| **Steep start of Puerto – Teide** | `wip/tenerife-steep-start` | In work, looking for the cause | Same – [details](jobs/tenerife-steep-start.md) |
| **Simpler workshop**, stages 1 to 4 done | `workshop-simple` (`8b2451c8`); stage 5 (small pictures): `wip/ws5` | Stage 5 in work, stage 6 is VR. Spec 4T, questions Q1 to Q11 open | **Push only. Not into main until the user says so** – [details](jobs/workshop-simple.md) |

`wip/wf_01eca3ac-12a-3` and `wip/wf_356fafe6-30b-2` hold reviewers' measuring tools, not features.

## What the user is waiting for, in this order

1. **Location button and AR mode on ocw-test**, then the link to try them. Approved for ocw-test.
2. **Release 0.2.18.** The files were built from `56a68c06`, but not tagged or published: the three browser faults above come first. Then rebuild every file from the new main, test, and **ask the user before publishing**. The Windows installer stays out until somebody has really installed it on a Windows PC. [Details](jobs/release-0.2.18.md)
3. **Rebuild the maps**, approved by the user: Liechtenstein and Andorra after the bridge and water branches; Tenerife and Black Forest north after the tunnel and steep-start branches (`scripts/two-pass-build.sh`). **Publishing is not approved: ask per region, with pictures.** [Details](jobs/map-rebuild.md)
4. **The Malbun stream** that ends with a hard cut: show the same view after the fix and name the cause.

Small and later tasks nobody works on: [list](jobs/later-and-small.md)

## Regular duties

- After each landing and about once an hour: `scripts/ci-status.sh`. Fix a new failure at once.
- `scripts/windows-catchup.sh run` for the merges since 13.20.
- After midnight: the day video in the art project, by its own rules.

## Limits set by the user

- Production, releases, map publishing and kiosks need an explicit yes each time. ocw-test may get the latest checked main.
- Do not use leela for anything.
- An interrupted job is usually an accident: resume it, then ask.
- Topics marked "planning" stay in the chat, not in the spec.
- This repository is public. No secrets, addresses, host names, home paths, the user's logs or photos.

## Questions waiting for the user

- Publish 0.2.18 on GitHub without the Windows installer once the three faults are fixed and the new files pass?
- May `workshop-simple` go into main?
- Add the phone's camera picture to the AR mode later?
- A text field for the rider's own name in the workshop?
- The spec's open questions are listed in its Appendix C.

## Not in this repository

The full task list with older leftovers, planning notes, test pictures, built release files and test worlds are on the coordinator and the build machines only. Ask the user for access.
