# Code map and architecture

Use the [specification](../../SPECIFICATION.md) for current requirements,
phase status and open questions. Appendix A maps early proposals to sections.
Follow the [shared rules](../../AGENTS.md) when changing a contract.

## Trace a ride

1. **Sensors and input** reach the client. [ocw-devices](../../crates/ocw-devices/)
   contains GATT profiles and the pure trainer protocol. The BLE runner uses
   a native, browser or mock link, serializes control writes and supervises
   reconnection. Keep hardware behind `DeviceBackend`. Test ANT+ with the
   simulated stick. The native USB feature is `ant-usb`. Keep the user's
   network key in private settings.
2. **Client logic** lives in [ocw-client](../../crates/ocw-client/).
   `ClientCore` sends timestamped sensor samples and steering intents.
   [Desktop glue](../../apps/desktop/src/connection.rs) and the
   [web session](../../apps/web/src/session.rs) feed the same client.
3. **Physics** belongs to [GameServer](../../services/server/) and
   [ocw-sim](../../crates/ocw-sim/). Both local and network rides use the
   authoritative simulation. The desktop can run a `LocalServer` thread.
   The browser steps a `FrameServer` from frame times. Use 50 Hz physics
   and 10 Hz state broadcasts. Riders have distance along a route or
   free-ride path and a lateral offset. Derive 3D positions for rendering.
   Parts affect curated physics profiles only within the spec 2.5 caps.
   Appearance is cosmetic, as are parts in Profile and Equal race modes.
4. **Synchronization** uses encoded messages and the QUIC transport's
   latest snapshot. Keep [the protocol](../../proto/ocw/v1/messages.proto)
   additive. Never reuse field numbers. The protocol crate uses protox.
   Preserve full snapshots for older clients and the compact handshake,
   redundant inputs and acknowledgements. In [client sync](../../crates/ocw-client/src/client/sync.rs),
   predict and reconcile the local rider, buffer others and keep both apps'
   per-frame heartbeat and catch-up behavior aligned.
5. **Rendering** consumes `RideView` from the client. The app writes it in
   `RideViewSet` before shared extras. [ocw-render](../../crates/ocw-render/)
   registers console commands through `ConsoleAppExt`. Preserve command
   permissions, including the local-server requirement for dev commands.
   Use `ConsoleCorePlugin` for headless tests.

## Shared clients

- Put shared UI in [ocw-ui](../../crates/ocw-ui/) and menu data in
  [ocw-client](../../crates/ocw-client/). Use `RideAccess`, platform filters,
  `MenuHooks` and the file or browser `TextStore` adapters. Keep desktop
  and browser controls, recording, rider profiles and settings aligned.
- Keep the entire junction choice visible and tappable on every device.
  [junction_clear](../../crates/ocw-render/src/junction_clear.rs) and
  [ocw-junction.js](../../apps/web/web/ocw-junction.js) handle overlap.
  Move controls using `JunctionBox` or `--junction-bottom`. Only UI the
  rider deliberately opens may cover the choice (`OpenedOverRide`).
  Check [the renderer tests](../../crates/ocw-render/src/junction_clear_tests.rs)
  and [the page test](../../scripts/test_web_junction.py).
- [The workshop](../../apps/workshop/) shares the UI, rider, wallet and
  account adapters with [the web app](../../apps/web/). Test local signed-out
  storage and a signed-in workshop. Keep it independent of the ride world.
- [Studio](../../apps/studio/) uses [ocw-edit](../../crates/ocw-edit/) for
  documents, validation, selection, autosave and invertible operations.
  Keep undo/redo, merged drags and dirty history consistent. The app owns
  the map, flight view, egui panels and console commands.
- [ocw-bridge](../../crates/ocw-bridge/) relays desktop sensors to one
  browser over WebTransport. Keep pairing, the one-browser gate, message
  ordering, control and backoff compatible across the two apps.
- [ocw-audio](../../crates/ocw-audio/) mixes game sounds for native cpal
  and Web Audio. Respect the browser unlock gesture. Voice uses
  [ocw-voice](../../crates/ocw-voice/) and LiveKit/WebRTC separately from
  game state. Test browser voice with the pinned client.

## Terrain and atmosphere

[ocw-world](../../crates/ocw-world/) supplies routes, road networks,
junction exits and rounded paths. The server validates shared world changes.
Use the [world checks](worlds.md) for geometry and placement. Roads set the
elevation reference. Place objects using `Terrain::height` on conformed
terrain. Preserve kilometre tiles, tile-local `f32` coordinates and the
floating origin. Keep the builder and renderer consistent for `FRST`
forests, `BPRT` building parts, roof skeletons and seasonal vegetation.

The server owns the clock and weather. [ocw-sky](../../crates/ocw-sky/)
computes the sun, time zones, seasonal conditions and lighting.
[ocw-weather](../../crates/ocw-weather/) provides seeded state, transitions
and wetness. Check client followers, cloud light, visibility, surfaces,
particles, audio and presets together. Exercise automatic quality on both
WebGPU and WebGL 2. Keep adapter workarounds scoped to the affected path.

## Compatibility and repository checks

- Keep simulation and data independent of Bevy. Keep pure crates, the
  client and server library Wasm-compatible (`make test-wasm`). Isolate
  native BLE, USB, threads, files and sockets behind backends. On Wasm
  use `web-time` or `bevy::platform::time` for clock reads. Develop on Linux
  and keep Windows, macOS and browser builds green.
- For every new setting or secret add a commented example with its purpose,
  default, units or allowed values. Check the registry and
  [desktop examples](../../apps/desktop/src/config/examples.rs), plus the
  applicable service's example TOML. Use invented placeholders for secrets.
  Run `every_setting_and_secret_has_an_example` and
  `every_config_key_is_in_the_example` where applicable.
- Every [dashboard](../../tools/build-dashboard/README.md) change, including
  a service unit change, bumps `VERSION` in `dashboard.py` and records a
  matching Versions row. Increment minor for features or patch for fixes.
  Note unit changes. The operator handles restart or unit installation
  after review and authorization.
- Code is dual MIT/Apache-2.0. Preserve ODbL distribution of the derived
  OSM road graph and “© OpenStreetMap contributors” attribution on renders
  and meshes. Never use public OSM tile servers at runtime. Use openly
  licensed imagery only. Exclude Google, Bing, Esri and Mapbox imagery.
  Record each third-party asset's licence in its manifest (spec 4.6).
