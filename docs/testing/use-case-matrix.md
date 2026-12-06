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
| Ride a route to the end | `a_route_ridden_to_its_finish_ends_with_its_fit_file_and_history_entry`, `a_route_file_ridden_to_its_end_stops_there_and_the_fit_file_ends_there` (T7, v7.83), `ocw-sim` session, `route_rides_name_the_route_and_accept_rejoins` | L1, L2 | covered | – (the end in the HUD is the `RideView`'s route status; the drawn HUD is L3 territory) |
| Free ride: choose a junction exit (keys, pad, touch, console) | `junction_choice_changes_the_path_local` / `_network` (ocw-client: the apps' per-frame message loop, 0–200 ms each way), `junction_choice_changes_the_path_desktop_keys` (the desktop's `steer` and `send_steer` systems, stepped server), `junction_keys_and_d_pad_choose_the_exit_the_rider_takes`, `a_tap_on_the_fan_chooses_the_exit_the_rider_takes` (ocw-ui), `junction_choices_for_the_next_junction_keep_the_current_one`, `pending_choices_are_kept_per_junction` (ocw-sim), `free_ride_through_junctions_with_a_chosen_and_a_default_exit`, `exit_selection_steps_through_the_exits`, `a_tap_on_a_fan_arrow_chooses_that_exit`; T3 (v7.83, `freeride_scenarios.rs`): ten junctions on real roads with autodrive and by hand, beside the riding line, defaults only, a choice the server never got, junctions from 0 / +6 / −8 % on the pilot package – its chosen-exit rows reproduced the bug and pass since the fix | L1, L2, L3 | **yes** (v7.77) | the 2026-11-30 bug – the client's "no choice" for the next junction wiped the server's single pending choice before its lock point (spec 2.2.1 *Fixed (v7.77)*) – fixed and covered through the desktop glue, the shared ocw-ui glue and lopsided network delays; the browser glue by T2's input → effect table; a real QUIC network server not yet (T3's rows through the simulated network, 11.4.2 S2) |
| U-turn | `path.rs` U-turn loop, two `client.rs` tests | L1, L2 | partly | key → U-turn through the glue; others seeing the loop (T2, T1) |
| Rejoin a route after leaving it | `route_rides_name_the_route_and_accept_rejoins`, `Rejoin` binding | L1, L2 | partly | key → rejoin through the glue (T2) |
| Autodrive on / off, line steering | `a_tap_and_a_hold_steer_the_line_in_autodrive`, `menu_holds_autodrive_and_restores_manual_steering`, `junctions_beside_the_riding_line` and `autodrive_rides_through_a_closure_gap_on_real_roads` (T3, v7.83) | L2, L3 | covered | – |
| Free ride over a network (loss, delay, reordering) | – | – | **TODO** | T3's rows through 11.4.2 S2's simulated network (*home Wi-Fi*) wait for that harness – not on main on 2026-11-30 |
| Wild mode (leave the road) | `wild_mode_switches_autodrive_off_and_leaves_the_road`, `off_road_tests.rs`, 7.18 regression, `wild_mode_leaves_the_road_on_every_grade` (T3, v7.83: flat, +6 %, −8 % on the pilot package) | L2 | partly | the others' view of an off-road rider (`OffRoadPose`) (T1) |
| Lean steering | `lean_steering_rides_a_curve_until_straightened`, `lean_steering_turns_and_tilts_the_avatar` | L2, L3 | covered | – |
| Collisions, crash, bumps | `session/collisions.rs` (13), `collide.rs`, `bumps_reconcile_smoothly_and_crashes_come_only_from_the_server` | L1, L2 | partly | the crashed / down state drawn on the others' screens (T1) |
| Damage and repair | `ocw-sim` damage, `road_damage_is_ridden_alike_by_server_and_prediction`, workshop wallet | L1, L2 | partly | damage seen on another rider's bike and in their HUD (T1) |
| Drafting and groups | `ocw-sim` session drafting | L1 | covered | – |
| Events / races (start, standings, finish) | `a_race_of_two_clients_from_the_countdown_to_the_same_results` (T7, v7.83), `services/server` events (9), `client/event.rs` | L1, L2, L2m | covered | – |
| Unicorn (god mode) flight | `god_mode_flies_others_see_the_unicorn_and_it_lands_on_the_nearest_road`, `god_state.rs`, `ocw-ui/god` | L2m, L3 | covered | – |
| Photos (P key, photographer, drone) | `the_photo_key_takes_a_screenshot_in_the_ride_only`, `another_rider_sees_the_photographer_at_the_same_place_and_time`, `test-photographer*.sh` | L2m, L3, L4 | covered | – |
| Video capture | `desktop/src/video.rs`, `automation.rs` | L1, L4 | partly | the browser's recording download (L6 only) |
| Workouts / ERG | `ocw-sim/trainer.rs`, `ocw-client/trainer.rs`, `desktop/src/workout.rs` | L1, L2 | covered | – |
| Map, Navi, HUD | `ocw-map`, `ocw-render/hud.rs` | L1, L3 | covered | – |
| Traffic, aircraft, UFOs | `traffic_tests.rs`, `ocw-sim` air / ufo | L1, L2 | covered | – |
| Day / night, time machine | `world_clock_reaches_the_client_and_the_time_machine_changes_it`, `only_the_host_may_change_the_time` | L2, L2m | covered | – |
| Weather | `the_weather_travels_in_snapshots_and_only_the_host_changes_it`, `the_servers_weather_reaches_the_client_and_requests_change_it` | L1, L2 | covered | – |

## Multiplayer visibility parity (own view vs. another rider's view of me)

Since v7.81 (spec 11.4.3 T1) every row is checked by the parity table in `crates/ocw-client/src/client/tests/parity_tests.rs` – one test per attribute, and `every_per_rider_wire_field_has_a_parity_row` fails when `RiderUpdate`, `RiderBuild` or `RiderLook` gets a field without a row – and the avatars by `crates/ocw-render/tests/remote_parity.rs` (T1 b). Power (`parity_power`) is a row too.

| Per-rider attribute (wire field) | Own rider | Seen by others | Status | Gap |
|---|---|---|---|---|
| Position, speed, heading (`RiderUpdate` 2 – 10) | L2 | L2m `parity_position_speed_heading` (T1), `stamped_snapshots_make_the_others_smoother`, L5 | covered | smoothness under loss: 11.4.2 S2/S3 |
| Bike model and parts (`RiderBuild.parts`, the build effect) | L2 | L2m `parity_bike_and_parts` (T1), `other_riders_parts_reach_the_view`; L3 `a_remote_avatar_gets_the_same_lamps_and_parts_as_the_own_one` (T1 b) | covered | – |
| Character, kit, kit design (`RiderBuild.look`) | L2 | L2m `parity_look_character_kit` (T1: 40 random looks, a late joiner), `other_riders_character_and_kit_reach_the_view`, `…_kit_design_reaches_the_view` | covered | – (every field: T5) |
| Hairline, eye colour, face shape (every `RiderLook` field) | L1 | L1 `every_look_survives_the_wire` (T5: 1,000 random looks, exhaustive destructuring), L2m `parity_look_character_kit` | covered | – |
| **Bike lights** (computed per avatar from parts and the sky) | L3 `the_light_set_is_an_upgrade_of_the_default_lamps` | L2m `parity_lights` (T1); L3 `a_remote_avatar_gets_the_same_lamps_and_parts_as_the_own_one`, `the_own_avatar_rebuilt_keeps_its_lamps` (T1 b) | covered | the 2026-11-30 bug's cause (lamps built once per avatar; changed anchors keep the old ones): `lamps_follow_late_or_changed_anchors_on_the_same_avatar` (T1 b) failed before the bike-light fix (v7.79) and passes since |
| Crash / down state (`CrashState`) | L2 | L2m `parity_crash_and_down` (T1) | covered at L2m | the ragdoll drawn on the other screen (L3) |
| Damage (`DamageState`) | L2 | L2m `parity_damage` (T1: the same marks) | covered at L2m | the marks drawn (`damage_look.rs`, L3) |
| Off-road pose (`OffRoadPose`) | L2 | L2m `parity_off_road_pose` (T1), `others_see_the_rider_on_the_terrain` | covered | – |
| Restarts count (`restarts`) | L2 | L2m `parity_restart` (T1), `a_restart_on_a_server_goes_to_the_start_and_the_others_see_a_teleport` | covered | – |
| Unicorn (`GodPose`) | L2 | L2m `parity_unicorn` (T1), `god_mode_flies_others_see_the_unicorn_…` | covered | – |
| Photographer / drone | L2 | L2m | covered | – |
| Status signs: menu, VR, voice, muted (`RiderStatus`) | L2 | L2m `parity_status_signs` (T1), `status_signs_reach_the_others_per_viewer` | covered | the sign drawn (L3) |
| Voice speaking indicator (lips, HUD) | L3 `the_lips_move_while_heard_speaking` | L3 (same test) | partly | from LiveKit's speaking event to the other's avatar: on demand only (`test-web-voice-hud.py`) |
| Echo rider (only its owner sees it) | L2 `echo_rider_appears_beside_on_request` | L2m `parity_echo_only_for_its_owner` (T1: B sees none, not even on its wire), server `the_echo_rider_follows_a_restart_…` | covered | – |
| Hearts | L2 `hearts_come_from_the_server_and_not_from_virtual_power` | L2m `parity_hearts` (T1: the same number on B's wire; no view draws another rider's hearts) | covered | – |
| Display name | L2 | L2m `parity_name` (T1), L5 bot names | covered | – |

## Input → effect (keys, gamepad, touch, console)

The 21 bindable actions of `ocw_client::bindings::Action` (Faster, Stop, SteerLeft, SteerRight, Autodrive, Wild, UTurn, Rejoin, ExitLeft, ExitRight, Camera, Photo, Video, Fullscreen, Restart, GodMode, Strava, MuteMic, MuteVoices, Map, MapZoom) and 300+ console commands.

| Chain | Tests | Status | Gap |
|---|---|---|---|
| Key / button → action (mapping, rebinding, conflicts) | `ocw-ui/bindings.rs` (8), `ocw-client/bindings.rs` (8), `every_key_and_button_choice_has_a_bevy_input` | covered | – |
| Action → `ClientCore` call | **the input → effect table** (T2, built v7.82): `apps/desktop/src/input_effect.rs` (48 rows), `apps/web/src/input_effect.rs` (42 rows), cells from `ocw_ui::input_effect` | covered | rows ignored with a reason: pad bindings of Camera and Unicorn mode (both apps), Video, Fullscreen, Restart (desktop) do nothing – new bugs |
| `ClientCore` → server message → server state → snapshot → view | T2's rows check the effect on the in-memory server (power, lateral offset, the path through a crossroads, the U-turn, back on the route, the unicorn) and the client's view against it | covered | the browser's six exit rows and its two Rejoin rows failed before the junction fix (the 2026-11-30 bug, v7.77) and pass since; the desktop's pass on its stepped server, the threaded / remote server is T3 |
| Same chain in desktop and browser | T2 runs every row in both glues; `…_in_both_apps` tests for menus | covered | – |
| Gamepad | T2's pad rows (default button, else a bound free one; stick, trigger), `the_ride_pads_read_throttle_and_stick`, `the_gamepad_reaches_every_screen` | partly | the five key-only actions above (new bugs) |
| Touch | T2's touch rows (faster / slower zones, steering halves, the fan's arrows), 30 tests in `ocw-client/input/touch.rs`, `ocw-ui/touch.rs` | covered | – |
| Console commands | `console_walk_desktop` (214 commands, 10 only `--help`), `console_walk_browser` (181) – T6, v7.82 | covered | – |

## Menus and settings

| Use case | Tests | Status | Gap |
|---|---|---|---|
| Every page reachable, ten-foot rule | `menu_walk_{desktop,browser}_by_{keys,pad,touch}` (T6, v7.82: desktop 97 / 79 pages, browser 82 / 62), `every_page_fits_the_ten_foot_limits` | covered | the browser's Riders and Strava rows run commands it lacks (new bug, listed in the walk); touch reaches Workshop, Riders, Character only through the workshop scene |
| Settings persist across a restart | `every_setting_survives_a_restart_and_reaches_its_consumer` (desktop, `ocw.toml`), `every_setting_survives_a_reload_of_the_page` (browser, `localStorage`) – all 137 registry settings (T8, v7.83); `saved_text_round_trips_and_applies_at_the_start`, `toml_round_trip_keeps_unknown_keys` | covered | the effect is checked as the consumer's command accepting the value (every live setting) and, for the HUD switches, units, camera and autodrive, as the resource it changes; the other systems' effects are their own tests' |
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
| FIT recording | `ocw-fit` (16), `recording.rs` (5 + 3), T7's whole rides (v7.83: decoded back, records, distance and time within 1 %, total ascent) | covered (L1, L2) | – |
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
| Accounts: sign-in (Google, e-mail), session, credit | `ocw-auth`, `ocw-account-api`, the apps against `ocw-test-issuer` (the service's own tests: private repository, spec 10) | partly | the desktop and browser flows end to end against a local accounts service (T12) |
| Deploy kit | in the private hosting repository (spec 10); here `test_deploy_servers.py` (the role) | partly | not in the merge checks (T13) |
| VR | `ocw-xr` (62), `test-vr-monado.sh`, Weela runs | partly | headset: M |
| Studio | `apps/studio` (124), `ocw-edit` (62) | covered | – |

## What the spec names as tests but the code does not have (2026-11-30)

`the_chin_strap_lies_on_the_jaw_line`, `the_stubble_leaves_the_lips_free` (spec v-row of the beards), `the_chin_is_no_bubble`, `the_beards_cover_the_jaw` (the goatee row), `shipped_assets_match_the_generator` (Phase 4), `the_lips_normals_lie_on_their_triangles_fronts` (Phase 15): no function of that name in the code (renamed, or never written). The seven WebXR names of 14F are checks inside `scripts/test-web-xr.py`, not Rust tests. T14 makes this a lint.
