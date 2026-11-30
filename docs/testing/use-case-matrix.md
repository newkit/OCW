# Use-case test matrix (2026-11-30)

What riders, hosts and admins actually do in OCW, and which automated tests check it. Made for spec 11.4.3 (*Test gaps and the plan to close them*); the plan, the ranking and the steps T1 – T14 are there. Measured on main `9bb1a8af` (v7.67): 4,490 Rust test functions (`#[test]`, `#[tokio::test]`, `#[wasm_bindgen_test]`) and 60 script tests (`scripts/test-*`, `deploy/server/test*`), mapped by name, file and a read of the code paths; line coverage from `cargo llvm-cov` on leela (spec 11.4.3 *Coverage*, files in `test-output/coverage-2026-11-30/`).

## How far a test reaches (the layers)

| Layer | What it runs | Runs |
|---|---|---|
| **L1** | a pure function or module (`ocw-sim`, `ocw-world`, `ocw-protocol`, parsers, menu model) | `cargo test`, every merge |
| **L2** | one `ClientCore` against the in-memory `GameServer` (the `Harness` in `ocw-client/src/client.rs`) – the message path without Bevy | `cargo test`, every merge |
| **L2m** | two or more `ClientCore`s on one in-memory server: what one rider does, the other sees in its `RideView` | `cargo test`, every merge (a dozen tests) |
| **L3** | Bevy with `MinimalPlugins`: `ocw-ui` / `ocw-render` systems and the apps' glue (`apps/desktop/src/connection.rs`, `apps/web/src/plugin.rs`) | `cargo test`, every merge (92 files use it) |
| **L4** | the real desktop app headless (`drive.sh`, scenes, `scripts/test-*.sh`) | on demand, by hand |
| **L5** | over a real network: `make test-multiplayer` (on demand), `test-multiplayer-local` (CI: server + bots only, no GUI client) | on demand / CI |
| **L6** | the browser app in pinned Chromium (`scripts/test-web*.py`) | on demand, marge |
| **M** | by hand or with hardware (KICKR, ANT+ stick, Quest) | before releases |

A use case is **covered** when its whole chain is checked at a layer that runs on every merge (L1 – L3) – input to effect, and for a per-rider attribute the remote view too; **partly** when only pieces are (often L2 but not the glue, or own rider but not the others), or the chain is only checked on demand (L4 – L6); **not covered** when no automated test checks the user-visible effect.

## Riding

| Use case | Tests (examples) | Layer | Status | Gap |
|---|---|---|---|---|
| Start a ride (solo, local server) | `ocw-sim` session/start_tests, `client.rs` harness, smoke runs | L1, L2, L4 | covered | – |
| Restart a ride | `a_restart_over_the_wire_puts_the_rider_back_at_the_start`, `a_restart_on_a_server_goes_to_the_start_and_the_others_see_a_teleport`, `desktop/src/restart.rs` | L2, L2m | covered | the key / menu row → restart chain in the Bevy glue (T2) |
| Ride a route to the end | `a_route_ridden_to_its_finish_ends_with_its_fit_file_and_history_entry`, `a_route_file_ridden_to_its_end_stops_there_and_the_fit_file_ends_there` (T7, v7.73), `ocw-sim` session, `route_rides_name_the_route_and_accept_rejoins` | L1, L2 | covered | – (the end in the HUD is the `RideView`'s route status; the drawn HUD is L3 territory) |
| Free ride: choose a junction exit (keys, pad, touch, console) | `free_ride_through_junctions_with_a_chosen_and_a_default_exit`, `exit_selection_steps_through_the_exits`, `freeride.rs` lock-point tests, `a_tap_on_a_fan_arrow_chooses_that_exit`; T3 (v7.73, `freeride_scenarios.rs`): ten junctions on real roads with autodrive and by hand, beside the riding line, defaults only, a choice the server never got, junctions from 0 / +6 / −8 % on the pilot package – the chosen-exit rows ignored until the day's fix is merged (they reproduce it, and pass with it) | L1, L2, L3 (touch only) | **partly** | the 2026-11-30 bug: the choice had no effect in the real app. `ClientCore` and the server are tested; the key → `turn()` → `turn_message()` → server chain in the apps' glue, on a network server and with the riding line / autodrive on, is not (T2, T3) |
| U-turn | `path.rs` U-turn loop, two `client.rs` tests | L1, L2 | partly | key → U-turn through the glue; others seeing the loop (T2, T1) |
| Rejoin a route after leaving it | `route_rides_name_the_route_and_accept_rejoins`, `Rejoin` binding | L1, L2 | partly | key → rejoin through the glue (T2) |
| Autodrive on / off, line steering | `a_tap_and_a_hold_steer_the_line_in_autodrive`, `menu_holds_autodrive_and_restores_manual_steering`, `junctions_beside_the_riding_line` and `autodrive_rides_through_a_closure_gap_on_real_roads` (T3, v7.73) | L2, L3 | covered | – |
| Free ride over a network (loss, delay, reordering) | – | – | **TODO** | T3's rows through 11.4.2 S2's simulated network (*home Wi-Fi*) wait for that harness – not on main on 2026-11-30 |
| Wild mode (leave the road) | `wild_mode_switches_autodrive_off_and_leaves_the_road`, `off_road_tests.rs`, 7.18 regression, `wild_mode_leaves_the_road_on_every_grade` (T3, v7.73: flat, +6 %, −8 % on the pilot package) | L2 | partly | the others' view of an off-road rider (`OffRoadPose`) (T1) |
| Lean steering | `lean_steering_rides_a_curve_until_straightened`, `lean_steering_turns_and_tilts_the_avatar` | L2, L3 | covered | – |
| Collisions, crash, bumps | `session/collisions.rs` (13), `collide.rs`, `bumps_reconcile_smoothly_and_crashes_come_only_from_the_server` | L1, L2 | partly | the crashed / down state drawn on the others' screens (T1) |
| Damage and repair | `ocw-sim` damage, `road_damage_is_ridden_alike_by_server_and_prediction`, workshop wallet | L1, L2 | partly | damage seen on another rider's bike and in their HUD (T1) |
| Drafting and groups | `ocw-sim` session drafting | L1 | covered | – |
| Events / races (start, standings, finish) | `a_race_of_two_clients_from_the_countdown_to_the_same_results` (T7, v7.73), `services/server` events (9), `client/event.rs` | L1, L2, L2m | covered | – |
| Unicorn (god mode) flight | `god_mode_flies_others_see_the_unicorn_and_it_lands_on_the_nearest_road`, `god_state.rs`, `ocw-ui/god` | L2m, L3 | covered | – |
| Photos (P key, photographer, drone) | `the_photo_key_takes_a_screenshot_in_the_ride_only`, `another_rider_sees_the_photographer_at_the_same_place_and_time`, `test-photographer*.sh` | L2m, L3, L4 | covered | – |
| Video capture | `desktop/src/video.rs`, `automation.rs` | L1, L4 | partly | the browser's recording download (L6 only) |
| Workouts / ERG | `ocw-sim/trainer.rs`, `ocw-client/trainer.rs`, `desktop/src/workout.rs` | L1, L2 | covered | – |
| Map, Navi, HUD | `ocw-map`, `ocw-render/hud.rs` | L1, L3 | covered | – |
| Traffic, aircraft, UFOs | `traffic_tests.rs`, `ocw-sim` air / ufo | L1, L2 | covered | – |
| Day / night, time machine | `world_clock_reaches_the_client_and_the_time_machine_changes_it`, `only_the_host_may_change_the_time` | L2, L2m | covered | – |
| Weather | `the_weather_travels_in_snapshots_and_only_the_host_changes_it`, `the_servers_weather_reaches_the_client_and_requests_change_it` | L1, L2 | covered | – |

## Multiplayer visibility parity (own view vs. another rider's view of me)

| Per-rider attribute (wire field) | Own rider | Seen by others | Status | Gap |
|---|---|---|---|---|
| Position, speed, heading (`RiderUpdate` 2 – 10) | L2 | L2m (`stamped_snapshots_make_the_others_smoother`), L5 | covered | smoothness under loss: 11.4.2 S2/S3 |
| Bike model and parts (`RiderBuild.parts`) | L2 | L2m `other_riders_parts_reach_the_view` | covered at L2m | not at L3: the avatar built from it |
| Character, kit, kit design (`RiderBuild.look`) | L2 | L2m `other_riders_character_and_kit_reach_the_view`, `…_kit_design_reaches_the_view` | covered at L2m | each look field has its own round-trip test – no test that **every** field of `ocw_core::RiderLook` survives the wire (T5) |
| Hairline, eye colour, face shape | L1 | L1 round trips only | partly | as above (T5) |
| **Bike lights** (computed per avatar from parts and the sky) | L3 `the_light_set_is_an_upgrade_of_the_default_lamps` | **none** | **not covered** | the 2026-11-30 bug: the others' lamps were never shown. Every check ran on the own rider only (T1) |
| Crash / down state (`CrashState`) | L2 | L2m server side only | partly | the remote avatar's pose (T1) |
| Damage (`DamageState`) | L2 | none in the view | partly | (T1) |
| Off-road pose (`OffRoadPose`) | L2 | none | not covered | (T1) |
| Restarts count (`restarts`) | L2 | L2m `a_restart_on_a_server_goes_to_the_start_and_the_others_see_a_teleport` | covered | – |
| Unicorn (`GodPose`) | L2 | L2m | covered | – |
| Photographer / drone | L2 | L2m | covered | – |
| Status signs: menu, VR, voice, muted (`RiderStatus`) | L2 | L2m `status_signs_reach_the_others_per_viewer` | covered | the sign drawn (L3) |
| Voice speaking indicator (lips, HUD) | L3 `the_lips_move_while_heard_speaking` | L3 (same test) | partly | from LiveKit's speaking event to the other's avatar: on demand only (`test-web-voice-hud.py`) |
| Echo rider (only its owner sees it) | L2 `echo_rider_appears_beside_on_request` | server `the_echo_rider_follows_a_restart_…` | partly | a second client that must **not** see it (7.49 was this bug) (T1) |
| Hearts | L2 `hearts_come_from_the_server_and_not_from_virtual_power` | none | partly | (T1) |
| Display name | L2 | L5 bot names | partly | (T1) |

## Input → effect (keys, gamepad, touch, console)

The 21 bindable actions of `ocw_client::bindings::Action` (Faster, Stop, SteerLeft, SteerRight, Autodrive, Wild, UTurn, Rejoin, ExitLeft, ExitRight, Camera, Photo, Video, Fullscreen, Restart, GodMode, Strava, MuteMic, MuteVoices, Map, MapZoom) and 300+ console commands.

| Chain | Tests | Status | Gap |
|---|---|---|---|
| Key / button → action (mapping, rebinding, conflicts) | `ocw-ui/bindings.rs` (8), `ocw-client/bindings.rs` (8), `every_key_and_button_choice_has_a_bevy_input` | covered | – |
| Action → `ClientCore` call | per action, scattered (`the_photo_key_…`, touch tests) | partly | no table over **all** 21 actions; ExitLeft / ExitRight, UTurn, Rejoin, Restart, Wild through the glue untested (T2) |
| `ClientCore` → server message → server state → snapshot → view | L2 per feature | partly | in the apps' glue the exit choice is asked for every frame but never sent in any test (coverage: `connection.rs` line 644 and `plugin.rs` line 399 have 0 hits, the lines before them 12,697 and 2,645; the `ride.turn` command, lines 915 – 929, 0) (T2) |
| Same chain in desktop and browser | `…_in_both_apps` tests for menus | partly | the ride keys: the browser's glue is a separate pump (T2 runs both) |
| Gamepad | `the_ride_pads_read_throttle_and_stick`, `the_gamepad_reaches_every_screen` (workshop) | partly | pad → exit / U-turn / restart (T2) |
| Touch | 30 tests in `ocw-client/input/touch.rs`, `ocw-ui/touch.rs` | covered | – |
| Console commands | per command, many | partly | no test that every registered command parses its `--help` and runs without a panic in a headless app (T6) |

## Menus and settings

| Use case | Tests | Status | Gap |
|---|---|---|---|
| Every page reachable, ten-foot rule | `every_page_fits_the_ten_foot_limits`, `damage_is_reachable_from_settings_in_both_apps`, `the_menu_reaches_every_page_of_the_weather_machine` | partly | no walk over the whole menu tree from the root (by keys only, by pad only, by touch only) that every page is reachable and every row does something (T6) |
| Settings persist across a restart | `every_setting_survives_a_restart_and_reaches_its_consumer` (desktop, `ocw.toml`), `every_setting_survives_a_reload_of_the_page` (browser, `localStorage`) – all 137 registry settings (T8, v7.73); `saved_text_round_trips_and_applies_at_the_start`, `toml_round_trip_keeps_unknown_keys` | covered | the effect is checked as the consumer's command accepting the value (every live setting) and, for the HUD switches, units, camera and autodrive, as the resource it changes; the other systems' effects are their own tests' |
| World switch (host) | `a_world_switch_restarts_the_session_and_everyone_joins_again`, `only_the_host_may_switch_the_world`, `a_world_switch_drops_the_results_still_in_flight` | covered | the second client's view after the switch (T1) |
| Character editor, workshop, garage | `ocw-ui/workshop`, `the_character_pages_are_the_same_in_both_apps`, `the_gamepad_reaches_every_screen` | covered | changes seen by others: L2m (above) |

## Network sessions

| Use case | Tests | Status | Gap |
|---|---|---|---|
| Join a server (QUIC, WebTransport, the public server) | `quic_loopback.rs`, `webtransport_loopback.rs`, `accept_loopback.rs`, `test-multiplayer-local` (CI) | covered | – |
| Join with the GUI client over the network | `test-multiplayer.sh`, `test-remote-server.sh` | partly | on demand only; CI's local multiplayer test has no GUI client (T9) |
| Leave, drop, rejoin | `rejoin_loopback.rs`, `a_rejoin_takes_over_the_lost_connections_rider`, `test-web-rejoin.py` | covered | – |
| Wrong world package / version | `clients_with_another_world_package_are_rejected`, `a_server_on_another_course_is_refused` | covered | – |
| Host permissions (time, weather, world, collisions) | `only_the_host_may_…` (5) | covered | – |
| Network loss, latency | none | not covered | 11.4.2 S2 / S3 / S8 |

## Devices

| Use case | Tests | Status | Gap |
|---|---|---|---|
| Virtual trainer | `virtual_power.rs`, `client.rs`, `FrameVirtualTrainer` | covered | – |
| BLE trainer (FTMS, Wahoo), power, cadence | `ble/protocol.rs` (one write in flight …), `gatt/*` | covered (L1 with a mock link) | the KICKR run is manual (M) |
| ANT+ HR / power / FE-C | 75 tests in `ocw-devices/src/ant`, simulated stick, `scripts/test-ant-*.sh` | covered (L1) | real stick: M |
| Heart-rate sensor page | `ocw-client/menu/heart_rate.rs`, `desktop/devices.rs`, `test-hr-sensor.sh` | covered | – |
| Device lost mid-ride, reconnect | `runner::supervise` tests | partly | the rider's view of it (HUD message, power falls to 0, no crash of the ride) at L2 (T10) |
| Phone as sensor bridge | `ocw-bridge` (19), `test-bridge.py` | partly | the browser side on demand only |

## Recording and sharing

| Use case | Tests | Status | Gap |
|---|---|---|---|
| FIT recording | `ocw-fit` (16), `recording.rs` (5 + 3), T7's whole rides (v7.73: decoded back, records, distance and time within 1 %, total ascent) | covered (L1, L2) | – |
| History, bests, photos list | `ocw-client/menu/history.rs` | covered | – |
| Strava export, pending uploads | 62 tests (`desktop/strava/*`), `test-strava-*.sh` | covered | – |
| Browser FIT store / downloads | `web/fitstore.rs` (2) | partly | L6 only |

## Voice

| Use case | Tests | Status | Gap |
|---|---|---|---|
| Join voice, groups, mute, block, hearing | `ocw-voice/controller.rs`, `ocw-client/voice.rs`, server voice tokens | covered (L1, L2) | – |
| Echo test (only its owner sees / hears it) | `echo_loopback.rs`, `echo_rider_appears_beside_on_request` | partly | the second client that must not see it (T1) |
| Real audio through LiveKit | `test-voice-live.sh`, `test-host-voice.sh`, `make test-web-livekit` | partly | on demand only |

## Apps, platforms, accounts, operations

| Use case | Tests | Status | Gap |
|---|---|---|---|
| Kiosk show mode | `the_kiosk_show_arguments_decide`, `test-kiosk.sh` (CI, fake app) | partly | the real app in show mode for a minute: rides, no menu, restarts on deploy (T9) |
| Browser app: load, ride, menus | `test-web.py` and 30 siblings | partly | on demand on marge only (T11) |
| Browser offline / cached worlds | `ocw-worldstore/stream/cache.rs` (2), `web/world.rs` | partly | a second visit without network rides the cached world (T11) |
| iOS / Safari limits | `test-web-ios.py`, `test-web-safari.py`, `test-web-webkit.py` | partly | on demand; the 6.83 / 6.89 crashes were found by the user (T11) |
| Accounts: sign-in (Google, e-mail), session, credit | `services/accounts/tests/flows.rs`, `ocw-auth`, `ocw-account-api`, `test-accounts.sh` | partly | the desktop and browser flows end to end against a local accounts service (T12) |
| Deploy kit | `deploy/server/test_deploy_server.py`, `test-container*.sh` | partly | not in the merge checks (T13) |
| VR | `ocw-xr` (62), `test-vr-monado.sh`, Weela runs | partly | headset: M |
| Studio | `apps/studio` (124), `ocw-edit` (62) | covered | – |

## What the spec names as tests but the code does not have (2026-11-30)

`the_chin_strap_lies_on_the_jaw_line`, `the_stubble_leaves_the_lips_free` (spec v-row of the beards), `the_chin_is_no_bubble`, `the_beards_cover_the_jaw` (the goatee row), `shipped_assets_match_the_generator` (Phase 4), `the_lips_normals_lie_on_their_triangles_fronts` (Phase 15): no function of that name in the code (renamed, or never written). The seven WebXR names of 14F are checks inside `scripts/test-web-xr.py`, not Rust tests. T14 makes this a lint.
