# Testing and the build diary

Use the [shared rules](../../AGENTS.md), spec 11.4 and the phase tests in
spec 14. See [build machines](builds.md) for running checks remotely.
Pick the smallest test that demonstrates the change, then cover the
affected platforms and run the [branch checks](workflow.md#prepare-a-pr).

## Choose the layer

Write unit tests for new logic. For a bug, reproduce the failure on the old
code where the rider saw it, then show that the same test passes with the
fix. Examples include a real menu gesture, the other rider's view or
prediction over the network. A pure helper test alone can miss broken
wiring. Keep unit tests runnable without external hardware, network or GPU
using a virtual trainer, mock `DeviceBackend`, in-process channels and
headless logic. Identify synthetic inputs and untested hardware in reports.

| Change | Useful checks on a suitable builder |
| --- | --- |
| A Rust component | `cargo test -p ocw-sim prediction` as a filter example, then the affected crate suites |
| Workspace | `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `make check` |
| Shared client or UI | `make test-wasm test-web-build`, `make test-web`, WebGPU and WebGL 2 plus relevant WebKit tests |
| Workshop or headset | `make test-workshop-web`, [WebKit](../../scripts/test-workshop-webkit.py), simulated WebXR, then the actual device when available |
| Desktop | `make test-smoke` for X11, Wayland and relaunch. `make test-video` and `make test-video-wayland` for motion. `make test-kiosk` uses a fake app. |
| Server or network | `cargo run -p ocw-server -- --bots 3 --seconds 10 --fast`, `make test-multiplayer`, `make test-net-profiles` |
| Device or voice | `make test-bridge`, `make test-web-livekit` on a host with the required services. See [Safari Bluetooth](../testing/safari-bluetooth.md). |

[ocw-bot](../../apps/bot/) runs headless clients on routes or streamed
networks. Use `--join-info` to resolve room data and `--follow` for pacing.
Check `verdict` and `net-verdict` for ride and relay results. Keep network
tests on the authorized test setup. Record the world version with the
build, and confirm the requested world actually loaded.

### Performance

Use `make test-perf`, `make test-web-perf` or `make test-soak`. Follow
[frame pacing](../testing/frame-pacing.md) and [streamed flight](../testing/streamed-flight.md).
Compare the same route, camera, rider, weather, settings and hardware in
motion. Check [fixed scenes](../../scripts/perf-scenes.toml), frame times
(`perf.json`, `frames.json`, `window.ocw.frames()`) and images together.
Report contention, warm-up and dropped samples. The dashboard's Smoothness
warnings warrant investigation. Update [baselines](../../tests/perf-baselines/)
only on request with `make perf-baseline REASON=…`. Leave timers unchanged.

## Capture safely

- Use fictional identities for accounts, riders, bots and fixtures. Use
  `OCW_AUDIO=off` or `--no-audio`, Chromium's `--mute-audio` and fake media
  devices, or Playwright's `mute_browser`. Real speakers or microphones
  require an explicit hardware test. See [the audio guard](../../apps/desktop/tests/no_sound_in_test_runs.rs).
- For automated runs showing the app, capture screenshots and a short clip
  when motion matters. Use [drive.sh](../../.claude/skills/run-ocw/drive.sh)
  with `shot`, `shot-wayland` or `video`, or the app's `--capture`.
  Select Studio with `OCW_PACKAGE=ocw-studio`. In VR record the mirror
  window and take left-eye shots with `vr.shot` throughout the run.
  Never record a whole desktop. Keep questionable material outside the
  collected folders.
- Vary the rider, clothing and bike across scenes, including bots. Keep
  them identical within each comparison. Frame the unicorn and a second
  subject on separate lines of sight, even when tracking a moving target.

## Evidence and the build diary

1. Return safe captures to a dated folder in the checkout's ignored
   `test-output/`. Index them in `test-output/index.md` with run, builder
   and subject. Preserve logs, recordings and originals. Keep private
   hosting results entirely outside OCW and its media archive.
2. Give the user each reviewed picture and short video with a one-line
   caption. Send single images. For comparisons also include the joined
   pair. Supply a compressed copy for videos over 30 MB. Report paths to
   the user-facing session if another agent made the captures.
3. The separate [OCW-ART](https://github.com/newkit/OCW-ART) checkout collects
   the evidence. Before removing a worktree with new media, run
   `(cd ../OCW-ART && ./diary.py collect)` from the OCW checkout in the
   configured environment. Verify the archive in `build-history/DAY/`.
   If collection cannot be verified, keep the worktree and report the gap.
   Never delete build-history material.
4. Record measured usage through the diary's supported inputs. Keep fresh
   input, cache reads, cache writes and output distinguishable. Avoid
   double-counting cached input. Mark missing counters as unknown. Token
   counts alone cannot determine a share of the user's subscription budget.
   Never copy raw session transcripts into a public report.

For the daily diary, the coordinator reviews the previous day at the first
activity after midnight. Follow the art project's own guide and approvals.
Check privacy before sharing. Withhold real identities, addresses, local
paths, private screens and any uncertain captures. Prepare the journal
even on days without media. For a day film, select chapters, vary the
musical style, render on a builder and prepare the small viewing copy.
Keep the growing full diary paused until explicitly resumed. Track the day
script, masked journal, manifest and README in OCW-ART. Keep media out of
OCW Git. An archive job grants no permission to publish or spawn an agent.
