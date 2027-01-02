# <img src="artwork/logos/ocw.svg" alt="OCW logo" height="40" align="top"> Open Cycling World

**Try it in your browser: <https://ocw.newk.it/ride/>** (mirror:
<https://newkit.github.io/OCW/>) – ride solo on the
test routes or in the worlds, or **ride together with everyone on the public
server** (Tenerife, Puerto de la Cruz – Teide, with voice chat; who is riding:
<https://ocw.newk.it/status>), with virtual power or a smart
trainer over Bluetooth in Chrome or Edge. It is a development build (spec 14
Phase 10 B8a, 11.5 *Join info*); sign-in comes with the hosted version. The
public server runs on the project's own deploy server (spec 11.6), which also serves
the project's home page: <https://ocw.newk.it/>.

A cross-platform indoor cycling simulation in Rust: real bicycle hardware, real
routes from OpenStreetMap, rendered locally with Bevy, with server-authoritative
multiplayer.

**📽 How it is built: the [OCW Build Diary](https://ocw-art.newk.it/)** – OCW is
built by a human and a crowd of AI agents, and its art project keeps every screenshot,
video, log and commit of the way. Each build day becomes a short video:
[the diary's site](https://ocw-art.newk.it/) ·
[▶ watch the whole diary](https://ocw-files.newk.it/art/videos/ocw-build-diary.mp4) ·
[all files](https://ocw-files.newk.it/art/) ·
[repository](https://github.com/newkit/OCW-ART).

<p align="center">
  <img src="https://github.com/newkit/OCW/releases/download/build-history/readme-2026-11-17-hero.jpg" alt="In-game view with the HUD: a group of riders on the TF-21 through Las Cañadas on Tenerife, the Teide ahead; power, speed and gradient at the top, the elevation profile bottom left" width="49%">
  <img src="https://github.com/newkit/OCW/releases/download/build-history/readme-2026-11-17-rider-close.jpg" alt="A rider close up on the road: face, hair under the helmet, gloved hands on the hoods, pink jersey and black shorts" width="49%">
</p>
<p align="center"><sub>Screenshots of the desktop app (main, 17 November 2026): riders on Tenerife with the HUD, and a rider made in the character editor (scenes <code>readme-hero</code> / <code>readme-rider-close</code> in <code>scripts/scenes.toml</code>). Map data © OpenStreetMap contributors (ODbL), elevation MDT05 © Instituto Geográfico Nacional (CC BY 4.0).</sub></p>

**Status:** worlds, multiplayer, voice, the sky, the time machine, the weather and the
weather machine work; textures, real weather and the browser / VR versions are in progress. Phases and decisions are
in [SPECIFICATION.md](SPECIFICATION.md).


## Contents

- [Worlds](#worlds)
  - [In the game](#in-the-game)
- [Build and run (Linux)](#build-and-run-linux)
  - [macOS app](#macos-app)
  - [Browser app (preview)](#browser-app-preview)
- [Controls](#controls)
  - [The workshop: bikes, parts and hearts](#the-workshop-bikes-parts-and-hearts)
  - [The World menu: changing the world without restarting](#the-world-menu-changing-the-world-without-restarting)
- [Connecting a gamepad](#connecting-a-gamepad)
- [Riding in VR (preview)](#riding-in-vr-preview)
  - [PC VR in the desktop app](#pc-vr-in-the-desktop-app)
- [Riding modes](#riding-modes)
- [Command-line options (ocw-desktop)](#command-line-options-ocw-desktop)
- [Where OCW keeps its files](#where-ocw-keeps-its-files)
- [Settings and rider profiles](#settings-and-rider-profiles)
  - [World time and the time machine](#world-time-and-the-time-machine)
  - [Weather](#weather)
- [Console commands](#console-commands)
- [Workouts](#workouts)
- [Accounts and sign-in](#accounts-and-sign-in)
  - [Running the accounts server](#running-the-accounts-server)
  - [Accounts with PostgreSQL: workshop and hearts](#accounts-with-postgresql-workshop-and-hearts)
- [Running the server](#running-the-server)
  - [Hosting a ride over the network](#hosting-a-ride-over-the-network)
  - [The public server: the default](#the-public-server-the-default)
  - [Join links: Ride → Join](#join-links-ride--join)
  - [Hosting from the menu: Ride → Host a ride](#hosting-from-the-menu-ride--host-a-ride)
  - [Riding on a server on the internet](#riding-on-a-server-on-the-internet)
  - [Browser riders (WebTransport)](#browser-riders-webtransport)
  - [Voice chat](#voice-chat)
  - [Headless runs](#headless-runs)
  - [Recording desktop and server diagnostics](#recording-desktop-and-server-diagnostics)
  - [Bot clients (ocw-bot)](#bot-clients-ocw-bot)
  - [Multiplayer test across machines](#multiplayer-test-across-machines)
  - [Hosting your own world server](#hosting-your-own-world-server)
- [Build infrastructure](#build-infrastructure)
  - [Build servers](#build-servers)
  - [Remote builds](#remote-builds)
  - [Build dashboard](#build-dashboard)
  - [Disk cleanup](#disk-cleanup)
  - [Kiosks and deploys](#kiosks-and-deploys)
  - [Profiling and measuring](#profiling-and-measuring)
  - [Test and media harness](#test-and-media-harness)
  - [Scene harness](#scene-harness)
  - [Colour reference test](#colour-reference-test)
  - [Planner tests with our own BRouter](#planner-tests-with-our-own-brouter)
  - [Releases](#releases)
  - [World builds](#world-builds)
- [Tools and scripts](#tools-and-scripts)
- [Repository layout](#repository-layout)
- [License](#license)

## Worlds

Five regions, built from OpenStreetMap and official open elevation models, ridden
with real gradients, with the trees, crops and plantations of each landscape:
spruce, fir and beech forests, vineyards and orchards around Vaduz and in the
Black Forest's foothills, Canary pines, laurel forest, palms, banana
plantations and the Teide's broom on Tenerife, and in Andorra mountain and
Scots pine below bare high pastures, villages of stone and slate and the high
passes of the Pyrenees. Download the app from the
[latest release (0.2.18)](https://github.com/newkit/OCW/releases/tag/v0.2.18) (Linux, Windows,
macOS, the browser app; also mirrored on https://ocw-files.newk.it/releases/) –
no package bundles a world: the worlds stream from the public server
(https://ocw.newk.it) when you join it, and **World → Change world** picks a
place on the globe or downloads a region for offline rides. Apps of 0.2.14 and
older can no longer sign in on the public server; please update. To serve worlds to other riders, see
[Hosting your own world server](#hosting-your-own-world-server).

| | |
|---|---|
| **Liechtenstein** – Vaduz to Malbun (13.3 km, 1,148 m up), the Rhine valley, the Stegertunnel | |
| <img src="https://github.com/newkit/OCW/releases/download/build-history/readme-2026-11-17-malbun.jpg" alt="A group of riders coming up the Malbun road at km 11 between spruce trees, seen from the front" width="100%"> | <img src="https://github.com/newkit/OCW/releases/download/build-history/readme-2026-11-17-vaduz-junction.jpg" alt="Free ride through Vaduz with the HUD: riders on the Äulestrasse, the junction arrow with the next street bottom centre, the elevation profile bottom left" width="100%"> |
| **Black Forest** – three connected packages: Freiburg – Schauinsland, Titisee – Feldberg, Triberg, Baden-Baden – Mummelsee over the Schwarzwaldhochstraße | |
| <img src="https://github.com/newkit/OCW/releases/download/build-history/readme-2026-11-17-schauinsland.jpg" alt="A group climbing the Schauinsland road through spruce and beech forest, with the HUD and the junction arrow" width="100%"> | <img src="https://github.com/newkit/OCW/releases/download/build-history/readme-2026-11-17-rain.jpg" alt="Light rain on the Schauinsland climb: grey sky, wet road, riders and a Black Forest farmhouse" width="100%"> |
| **Tenerife** – the whole island: the Teide from the coast (42 km, 2,350 m up), the Masca hairpins, Anaga, the sea | |
| <img src="https://github.com/newkit/OCW/releases/download/build-history/readme-2026-11-17-teide.jpg" alt="Two riders on the TF-21 through Las Cañadas, the cone of the Teide beside the road" width="100%"> | <img src="https://github.com/newkit/OCW/releases/download/build-history/readme-2026-11-17-sunset.jpg" alt="Sunset over Las Cañadas on Tenerife: red light on the lava slopes and on a group of riders" width="100%"> |
| **Andorra** – the whole country: Andorra la Vella to the Port d'Envalira (27.9 km, 1,390 m up to 2,408 m, the highest paved pass of the Pyrenees), Arcalís, the Coll d'Ordino, the Coll de la Gallina | |
| <img src="https://github.com/newkit/OCW/releases/download/build-history/readme-2026-11-26-andorra-envalira-winter.jpg" alt="Riders on the Port d'Envalira road below Grau Roig in January, snow on the slopes and the peaks, the road cleared" width="100%"> | <img src="https://github.com/newkit/OCW/releases/download/build-history/readme-2026-11-26-andorra-vella.jpg" alt="Riders on the CG-2 through Andorra la Vella between stone-clad houses, autumn trees and pine slopes above the town" width="100%"> |

### In the game

| | | |
|---|---|---|
| <img src="https://github.com/newkit/OCW/releases/download/build-history/readme-2026-11-19-mirror.jpg" alt="The workshop mirror with the character editor: the body shapes as picture tiles of the whole rider, the rider in front of the mirror" width="100%"> | <img src="https://github.com/newkit/OCW/releases/download/build-history/readme-2026-11-17-bike-stand.jpg" alt="The bike stand in the workshop: the paint as picture tiles of the whole bike, the chosen colour on the frame" width="100%"> | <img src="https://github.com/newkit/OCW/releases/download/build-history/readme-2026-11-17-browser.jpg" alt="The browser app riding the Vaduz–Malbun route in Triesenberg, with the HUD, the junction arrow and the devices panel" width="100%"> |
| The workshop mirror: the character editor (body, face, hair, kit) | The bike stand: frames, wheels, parts and paint as tiles | The browser app (WebGPU) on the Malbun road |

<sub>Rendered by the app (scene harness, `scripts/scenes.toml`, scenes `readme-*`; the browser picture by
`scripts/test-web.py`), with the ISO
timestamp every capture carries. Map data © OpenStreetMap contributors (ODbL).
Elevation: swissALTI3D © swisstopo; DGM1 © LGL, www.lgl-bw.de (dl-de/by-2.0);
MDT05 © Instituto Geográfico Nacional (CC BY 4.0); SRTM (NASA / USGS).
Land colours: contains modified Copernicus Sentinel data (Sentinel-2); forest
type and density © European Union, Copernicus Land Monitoring Service 2018, EEA.</sub>

## Build and run (Linux)

```bash
make deps     # this platform: deps-linux (detects Debian/Ubuntu, Fedora, Arch) | deps-windows | deps-macos
make deps-vr  # only for VR work (Phase 11): the OpenXR loader + Monado on Linux (deps-vr-linux), hints on Windows
make deps-vr-wivrn  # Linux to a Meta Quest (Wi-Fi / USB): the WiVRn server, a Flatpak for your user, no root (see Riding in VR)
make check    # fmt, clippy, tests, wasm build – what CI runs
make run      # desktop client with a virtual trainer and 4 test riders
make help     # all targets (build, release, server, deploy, the test-* targets, ...)
```

In this project's own setup all building and testing runs on dedicated build
machines through `scripts/remote.sh`, watched in the build dashboard: see
[Build infrastructure](#build-infrastructure).

Tests are the `test-*` targets: `make test` (= `test-unit`, all unit and
integration tests), `test-wasm`, `test-kiosk`, `test-screenshot` /
`test-screenshot-wayland` / `test-smoke` (both) and `test-video` /
`test-video-wayland` (headless desktop runs), `test-multiplayer` (server
and kiosk on one build machine, bot riders on the others; see
[Multiplayer test](#multiplayer-test-across-machines)) and
`test-multiplayer-local` (server and three bot riders on this machine over
loopback, as in CI); `test-smoke` also runs `test-relaunch` (the app stays
in the foreground across its restarts). The old names `smoke`,
`screenshot`, `screenshot-wayland`, `video`, `video-wayland` and `wasm` still
work for now but are deprecated.

**Started from a terminal, the app stays in the foreground** (spec 3.2
*Launch and restart*): the shell gets its prompt back when the app quits,
Ctrl+C stops it, the exit code and the log are the app's – also after R
(restart) and after the graphics adapter retry. On Linux and macOS a restart
replaces the process (`exec`, same process id); on Windows the first process
waits for the restarted one and exits with its code (the restarted app ends
with it). On Windows a start from Explorer shows no console window; its log
is in `%LOCALAPPDATA%\OCW\Logs\ocw-desktop.log`.

**Ground, road, house and gear textures** (spec §4.6): `make materials`
(`scripts/fetch-materials.sh`) downloads the material library once – 38 CC0
materials from ambientCG and Poly Haven (with the jersey knit, the carbon
twill and the saddle leather for riders and bikes) and the photographs the
trees' bark, leaves and needles are made from, pinned by URL and SHA-256 in
`assets/materials.toml` and `assets/plants.toml` – checks every hash, converts
it to KTX2 (BC7 / BC5, mipmapped) and writes the git-ignored
`assets/materials/` (about 130 MB, with `CREDITS.md`). **Run `make materials`
again after pulling a change of those two files** (only what changed is made
again): with an older library houses and trees stay plain, and the app's log
says so. The browser app has a set of its own: `make materials-web` writes
`assets/materials-web/` (about 138 MB), `make web` puts it into the page;
without it the page draws flat surfaces. The world packages are then drawn with meadow, forest
floor, rock, gravel, asphalt, paving … instead of flat colours; without the
library (or with `OCW_MATERIALS=off`) the app draws the flat land-use colours.
The packaging scripts and `deploy-test.sh` fetch and ship it beside the
binary; the console command `materials` shows which library is used and its
credits. On Windows without bash: `cargo run --release -p ocw-assets --
materials fetch`, then copy `assets\materials` beside `ocw-desktop.exe` as
`materials`.

The Rust version is pinned in `rust-toolchain.toml`; Debian's system Rust is too
old for Bevy. `make` finds the rustup toolchain in `~/.cargo/bin` by itself; for
plain `cargo`, add `. "$HOME/.cargo/env"` to your shell profile.

### macOS app

On a Mac, `make macos-app` (`scripts/build-macos-app.sh`) builds
`target/macos/Open Cycling World.app` and packs it as a DMG and a zip
(`OpenCyclingWorld-<version>-<commit>-macos-arm64.dmg`; CI builds them on every
push to `main`, workflow artifact `macos-app`). Open the DMG and drag the app to
Applications; it starts the Hills test route with the virtual trainer, or
your remembered Bluetooth devices (macOS asks for Bluetooth access on first
use). The log is in `~/Library/Logs/OCW/ocw-desktop.log` (Console.app → Log
Reports); `autoexec.cfg` is not read when started from Finder (the working
directory is `/`). The app is only ad-hoc signed, not notarised, so Gatekeeper
blocks the first start: right-click the app → Open, or System Settings →
Privacy & Security → Open Anyway, or remove the quarantine flag with
`xattr -dr com.apple.quarantine "/Applications/Open Cycling World.app"`.
Video recording (key V) needs ffmpeg: install Homebrew, then `brew install
ffmpeg` (`make deps-macos` prints both commands); the app also finds it in
`/opt/homebrew/bin`, `/usr/local/bin` and `~/.local/bin` when started from Finder.

### Browser app (preview)

`apps/web` (`ocw-web`) is the same client in a web browser (spec §14 Phase
10): Bevy compiled to WebAssembly, the shared renderer (`ocw-render`),
client loop (`ocw-client`), menus (`ocw-ui`) and game server. Solo, the
game server runs inside the page's frame loop (wasm has no threads), with
bots and the virtual trainer as on the desktop. The page can stream a
**world package over HTTP** (B2), join an `ocw-server` session over
**WebTransport** together with desktop and bot riders (B3), connect
trainers and sensors over **Web Bluetooth** (B4), play the game sound and
join voice calls (B5), has the desktop's menus, settings, captures and
gamepad support (B6), and flies in **Unicorn mode** like the desktop
(Phase 13 G5). It draws with **WebGPU**, or with **WebGL 2** where
WebGPU is missing (B7). The **public browser app** runs on the deploy
server (<https://ocw.newk.it/ride/>, B8, spec 11.6 *Browser app*;
since 2026-12-06 the default) with a mirror on GitHub Pages
(<https://newkit.github.io/OCW/>, B8a): the test routes and the worlds
solo, and riding together on the public server; see [The public preview](#the-public-preview-github-pages)
for how it is built and updated. To try your own changes you build the
app and serve it yourself, as below.

#### 1. What you need

- **Rust from rustup** with the pinned toolchain and the wasm target.
  `rust-toolchain.toml` names both (Rust 1.99.1, `wasm32-unknown-unknown`),
  so rustup installs them at the first `cargo` call in the checkout. By
  hand: `rustup target add wasm32-unknown-unknown`.
- **`wasm-bindgen-cli` at exactly the `wasm-bindgen` version in
  `Cargo.lock`** (0.2.130 now): `make deps-web` runs `cargo install
  wasm-bindgen-cli --version <that version> --locked` if it is missing (no
  sudo; into `~/.cargo/bin`). `make web` stops with the command to run if
  the version does not match.
- **`curl`, `tar`, `gzip`, `python3`** (`make deps` installs `curl`; the
  others come with every Linux). The build fetches LiveKit's JS SDK for voice
  (`scripts/fetch-livekit-client.sh`: `livekit-client` 2.23.0 from the npm
  registry, checked against its SHA-256, kept in `target/web-vendor/`).
  Without network the build still succeeds, with a warning, and the page
  rides without voice. `python3` also runs the dev server and the browser
  tests.
- **wasm-opt** (binaryen) shrinks the modules of `make web` and
  `make web-preview`; when none is installed the build fetches the pinned
  release itself (`scripts/fetch-binaryen.sh`; Debian's
  `apt install binaryen` is too old for today's modules) – `make web` goes
  on unoptimised with a warning when it cannot. Optional: Python's
  `brotli` module (or the `brotli` tool) adds the brotli size to
  `sizes.txt`.
- **A browser.** Chrome or Edge 113+ draw with WebGPU and support
  **Web Bluetooth**. On Debian: `sudo apt install chromium`. Firefox should run the
  page with WebGPU or WebGL 2 and virtual power, but nobody has tried it yet.
  **Safari** (macOS, and every browser on iPhone and iPad) gets the WebGL 2
  build: Safari 26 has WebGPU on by default, but the WebGPU build gave an
  iPhone 15 on iOS 26 sound and no image, so the page does not use Safari's
  WebGPU yet (`?gpu=webgpu` tries it). On iPhone and iPad, see
  [Bluetooth in Safari](#bluetooth-in-safari) for the experimental extension
  option. Phones can ride with virtual power and steer by touch (see
  [touch steering](#touch-steering-in-the-browser)). On Linux, WebGPU and Web Bluetooth are still behind flags
  in Chromium. Start it like this (the browser tests use the same flags):
  ```bash
  chromium --enable-unsafe-webgpu --enable-features=Vulkan --enable-experimental-web-platform-features
  ```
  Without the WebGPU flags the page falls back to the WebGL 2 build. Without
  `--enable-experimental-web-platform-features` there is no Web Bluetooth,
  and you ride with virtual power. Windows, macOS, ChromeOS and Android have
  both without flags. The browser tests use a pinned Chromium of their own
  (`make deps-browser`, see [Testing the browser app](#testing-the-browser-app)).

#### 2. Build

```bash
make deps-web    # once: wasm-bindgen-cli matching Cargo.lock
make web         # both builds into target/web/ (scripts/build-web.sh)
```

**Building on a build machine.** In this project builds run on the build
machines (`config/machines.toml`, see [Build servers](#build-servers)),
not on the machine you sit at. There, instead of the two lines above:

```bash
make web-remote MACHINE=marge            # make deps-web + make web there, the page fetched into target/web/ here
make web-remote MACHINE=marge WORLDS=1   # also make web-worlds there (step 5), with the worlds and target/web-keys/root.hex
```

`make web-remote` (`scripts/web-remote.sh`) runs the build with
`scripts/remote.sh MACHINE run`, then fetches only what the page loads: the
files in the table below and, when the machine has published worlds,
`target/web/worlds/` and the dev root's public key (the private keys stay
there). Then `make web-serve` (step 3) serves it here. Without a build,
`make web-serve` stops and says to run `make web` or `make web-remote`.

`make web` builds the `web-release` profile (release, size-optimised, thin
LTO) twice, because Bevy picks WebGPU or WebGL 2 when it is compiled:

| File in `target/web/` | What it is |
|---|---|
| `index.html` | The page. It picks the build, then loads it |
| `ocw-gpu.js` | The page's GPU choice and the WebGPU watchdog (the fallback to WebGL 2) |
| `ocw_web.js`, `ocw_web_bg.wasm` | The WebGPU build (feature `webgpu`) |
| `ocw_web_webgl2.js`, `ocw_web_webgl2_bg.wasm` | The WebGL 2 build (feature `webgl2`) |
| `ocw-xr.js` | WebXR (spec §14 Phase 14, 14I): the immersive VR session, *Enter VR*, the app stepped from the session's frames, the copy into the headset's framebuffer |
| `ocw_web_webxr.js`, `ocw_web_webxr_bg.wasm` | The WebXR build (features `webgl2,webxr`; only from `make web-xr`, loaded with `?xr=1`) |
| `ocw-voice.js`, `livekit-client.umd.js`, `livekit-client.LICENSE.txt` | Voice: the page's shim and LiveKit's SDK (Apache-2.0) |
| `sizes.txt` | The modules' sizes (raw, gzip, brotli) and the build time |

The page asks the browser for a WebGPU adapter. If it gets one, it loads the
WebGPU build. With no `navigator.gpu`, no adapter or an error, it loads the
WebGL 2 build. A browser with neither gets a message saying what it needs.
Safari (WebKit, also every browser on iOS and iPadOS) always gets the WebGL 2
build. If WebGPU fails while the page runs (the device is lost, a validation
error, no frame drawn after 20 s, or a canvas of one colour once the ride
shows), the page remembers that in this browser (`localStorage`, until the
browser is updated) and reloads the ride on WebGL 2 with low graphics and a
note, instead of leaving a black screen. `?gpu=webgl2` or `?gpu=webgpu`
forces one build (a forced WebGPU shows its error instead of falling back,
and forgets an old failure once it draws). The HUD's build id ends in
`web WebGPU` or `web WebGL2`, and the console's `gpu` prints the API, the
adapter and the quality preset. Each module is about 76 MiB raw, 16.9 MiB
gzip and 10.7 MiB brotli. A browser downloads only one of them. On a
12-core build machine `make web` in a fresh checkout took 12.5 minutes
(WebGPU 8, WebGL 2 4.5). A rebuild after a change takes about 6 + 5
minutes. `WEB_GPU=webgpu make web` builds only one module, and
`WEB_PROFILE=dev make web` makes a quicker debug build with function names
for stack traces. A new build keeps the published worlds in
`target/web/worlds/`.

#### 3. Serve it and open it

```bash
make web-serve                 # http://127.0.0.1:8080/ (WEB_PORT=8090 for another port)
```

`make web-serve` needs a build in `target/web/` (step 2). Without one it
stops with the commands to run, instead of answering every page with
"404 File not found".

Open <http://127.0.0.1:8080/> (or `http://localhost:8080/`), then click into
the page or press a key to start the sound. `make web-serve` runs
`scripts/web-serve.py`. It serves `target/web/` with what the app needs:
`application/wasm` for the modules (streaming compilation), HTTP range
requests for the world packages, `Cache-Control: no-store` (always the fresh
build), and the COOP/COEP headers (`Cross-Origin-Opener-Policy:
same-origin`, `Cross-Origin-Embedder-Policy: require-corp`), which the
hosting will send too. The app does not need COOP/COEP yet: it uses no
wasm threads. Any static server works for a solo ride on the test routes,
but streaming worlds needs range requests.

- **Why not `file://`:** the page loads its module as an ES module and
  fetches the `.wasm`, which browsers refuse from `file://` URLs.
- **Why localhost:** WebGPU, Web Bluetooth, WebTransport, the microphone
  and the Origin Private File System (the world cache) work only in a
  *secure context*: an `https://` page, or `http://localhost` /
  `http://127.0.0.1`. A plain `http://` page from another machine's address
  gets none of them: no WebGPU (so the WebGL 2 build loads), no trainer,
  no multiplayer, no world cache. Only pages on localhost also accept the
  dev server's trust options for world packages (`trust-root`,
  `trust=dev`, `allow-unsigned`).
- **From another machine on the LAN:** forward the port with SSH, so the
  page is on localhost again:
  ```bash
  ssh -N -L 8080:127.0.0.1:8080 USER@BUILD-MACHINE     # then open http://localhost:8080/ here
  ```
  `make web-serve WEB_BIND=0.0.0.0` (`scripts/web-serve.py --bind
  0.0.0.0`) serves the LAN directly. It prints a warning and this
  machine's LAN URLs (`http://ADDRESS:8080/?route=hills`). A page opened by
  a LAN address is not a secure context: it loads the WebGL 2 build and
  rides solo with virtual power, without trainers (Web Bluetooth),
  multiplayer (WebTransport) or the world cache. The world trust options
  work only on localhost pages, so streamed worlds do not load there
  either: use the SSH tunnel above for them. Chromium's
  `--unsafely-treat-insecure-origin-as-secure=http://ADDRESS:8080` (also
  under `chrome://flags`) is meant to lift that, but it has not been tried
  with OCW yet, and the world trust options still work only on localhost.
  A real https host comes with B8.

#### 4. Ride solo

Without options the page rides the built-in **Hills** test route on the
in-page local server, with 5 bots and the virtual trainer at 200 W, as
*Rider*. The keys are the desktop's:

- ↑ ramps the power up on top of the virtual trainer, ↓ stops (brake).
- Free ride: Delete / Q choose the junction's exit one step to the left,
  Page Down / E one step to the right (D-pad left / right); U turns round,
  J rides back to the route.
- A switches autodrive, W wild mode, ← / → move the line (autodrive) or
  lean (manual).
- The camera: mouse drag / wheel, Shift + arrows / + and −, the gamepad's
  right stick (LB + stick: zoom); C, the middle click or R3 reset it. It
  springs back behind you 1.5 s after you let go (*Settings → Display →
  Camera*: *Return* `stay` keeps it where you left it).
- M / Shift+M mute the microphone / the voices.
- Esc (gamepad Start) opens the menu. `` ` `` or F12 opens the console
  (`help` lists the commands, e.g. `sim.power 250`, `teleport 2.5`,
  `net.stats`, `hud off`, `camera …`, `time sunset`, `weather rain`).

*Dev* commands (`teleport`, `sim.power`, `dev.*`) work only with the in-page
server, as on the desktop.

Page options go in the query string. Full examples for the built-in test
routes (no world package needed):

```text
http://127.0.0.1:8080/?route=hills
http://127.0.0.1:8080/?route=hills&bots=5&power=200&start=0&name=Ada&ftp=250&quality=auto
http://127.0.0.1:8080/?route=loop&bots=3&power=250&start=1.5&name=Ada&ftp=250
http://127.0.0.1:8080/?route=hills&gpu=webgl2&quality=low
```

The first rides the **Hills** test route with the defaults; the second
spells every common option out; the third rides the flat **Loop**; the last
forces the WebGL 2 build with the Low preset.
Unknown keys and bad values are ignored, with a line in the browser
console:

| Option | Meaning |
|---|---|
| `route=hills\|loop` | The test route (default `hills`). With `world=`: a route of the package |
| `bots=N` | Bots on the local server, 0–50 (default 5, or your saved `ride.bots`) |
| `power=W` | The virtual trainer's power, 0–1500 W (default 200, or your saved `trainer.virtual_power`) |
| `start=KM` | Start this far along the route |
| `name=NAME` | Your rider's name (up to 32 characters) |
| `ftp=W` | FTP for workouts' % FTP targets, 50–600 W |
| `quality=auto\|low\|medium\|high` | The graphics preset for this visit (not saved) |
| `gpu=webgpu\|webgl2` | Force the WebGPU or the WebGL 2 build (`webgpu-failed=1` marks the page's own fallback reload) |
| `origin=LAT,LON` | Give the test route a place on the globe (the GPS line in the HUD, the sun, the FIT track), e.g. `origin=47.13996,9.52151` |
| `world=ID\|ID@VERSION\|URL` | Stream a world package (below) |
| `free=1` | With `world=`: a free ride on its road network instead of a route; not needed when the link names a place and no route (`world=…/earth/root.json#LAT,LON`, `at=LAT,LON`): that is a free ride there, in any region of the earth (`at=` wins over the address's `#LAT,LON`), while a map alone rides its first route (Delete / Q and Page Down / E, the D-pad or a tap on the fan choose the exit; otherwise the junctions take their default exit) |
| `tiles=1–8`, `keep=2–12` | With `world=`: fetch radius and keep radius in tiles around the rider |
| `memory-mb=N`, `cache-mb=N`, `cache=0` | With `world=`: memory for loaded tiles, the browser cache's budget, no cache |
| `reports=1` | The page log gets the app's reports (streaming, meshes, draws, entities) every 2 s, for measuring; without it one when something changed, at most every 10 s. In a ride: `reports on` in the console |
| `guard-mb=N` | The memory guard's budget in MB instead of the memory mode's (for tests) |
| `trust-root=HEX`, `trust=dev`, `allow-unsigned=1` | With `world=`, on localhost pages only: trust a development root key, the dev keys, or unsigned packages (chunks are still checked) |
| `server=https://HOST:PORT`, `cert-hash=HEX[,HEX]` | Join a game server over WebTransport (below) |

#### 5. Worlds over HTTP

The browser does not read files from your disk. It streams a world package
from the web server. First the manifest and the signature chain, then the
road graph and sections, then the tiles around the rider, fetched with range
requests. Every chunk is checked against its SHA-256 and kept in the
browser's **Origin Private File System**, so a second visit loads from
there. Only the tiles around the rider stay in memory.

```bash
make web-worlds    # publish data/pilot/liechtenstein.ocwpkg into target/web/worlds/
make web-serve     # prints a link per world, with the dev root's key
```

The package comes from the world build (*Routes and worlds* under [Riding
modes](#riding-modes): `scripts/fetch-pilot.sh` and
`scripts/build-liechtenstein.sh`, on a build machine). It is not in git
(`data/` is git-ignored). A git worktree finds it in the main checkout's
`data/pilot/`. On a machine without a local build, `make web-remote
MACHINE=marge WORLDS=1` publishes the build machine's package there and
fetches the worlds and the key.

`make web-worlds` (`scripts/publish-web-worlds.sh PKG...`;
`WEB_WORLD_PKGS="a.ocwpkg b.ocwpkg"` for others) builds `world-builder`,
creates a **development signing root** in `target/web-keys/` on its first
run (git-ignored, never for production), signs a copy of each package with
it, and publishes it in the `world-builder publish` layout
(`worlds/<id>/<version>/manifest.json`, the package, `worlds/<id>/latest`).
The root's public key goes to `target/web-keys/root.hex`. Open the link
`make web-serve` printed and add a route:

```text
http://127.0.0.1:8080/?world=liechtenstein&route=vaduz-malbun&trust-root=<the key of target/web-keys/root.hex>
```

The key is the 64 hex digits (32 bytes) in `target/web-keys/root.hex`; it is
created on the first `make web-worlds` and differs on every machine. A full
URL looks like this (**example key – yours differs**, so copy your own):

```text
http://127.0.0.1:8080/?world=liechtenstein&route=vaduz-malbun&trust-root=3f9a6c0e1b7d42a8c5e0f19b6d3a7c2e8f4b0d61a9c3e5f7082b4d6e8a1c3f5e
```

Print the exact URLs for your machine (the same links `make web-serve` shows):

```bash
KEY=$(cat target/web-keys/root.hex)
echo "http://127.0.0.1:8080/?world=liechtenstein&route=vaduz-malbun&trust-root=$KEY"
echo "http://127.0.0.1:8080/?world=liechtenstein&route=vaduz-malbun&bots=5&power=250&name=Ada&quality=auto&trust-root=$KEY"
echo "http://127.0.0.1:8080/?world=liechtenstein&free=1&trust-root=$KEY"   # free ride on the road network
```

Other worlds: publish them first, e.g.
`make web-worlds WEB_WORLD_PKGS="data/pilot/liechtenstein.ocwpkg data/tenerife/tenerife.ocwpkg"`,
then use `world=tenerife`. Without `route=` the package's first route is ridden;
`route=` takes a route's name or its slug (`Vaduz - Malbun` → `vaduz-malbun`), and an
unknown name makes the loading screen list the routes the package has.

The loading screen shows the manifest, the base, the first tiles, the bytes
from the cache and from the network, and the storage. The console's
`world.info` shows the streaming while you ride. Another world or route is
another page: the browser's World page shows the world but does not switch
it.

#### 6. Ride with others (multiplayer)

A browser rider joins an `ocw-server` session over **WebTransport** (HTTP/3
over QUIC), together with desktop and bot riders:

```bash
cargo run --release -p ocw-server -- --listen --webtransport --test-route hills --tls-dir ~/.local/share/ocw-server
```

The server prints the page options with the certificate's hash, e.g.
`?server=https%3A%2F%2FHOST%3A47801&cert-hash=5c1e…`. Replace `HOST` with
the server's address as seen from the browser, and add `route` to match the
server's `--test-route`:

```text
http://127.0.0.1:8080/?server=https://127.0.0.1:47801&cert-hash=5c1e…&name=Ada&route=hills
```

Desktop riders join the same server with `ocw-desktop --server HOST
--server-cert FINGERPRINT --route hills` (UDP 47800), and bots with
`ocw-bot`. WebTransport uses **UDP 47801**: open it in the firewall for
riders on other machines (an SSH tunnel does not carry UDP; the page can
still be on localhost through the tunnel). The certificate is self-signed
and valid for 13 days. Browsers take it by hash, so a new hash means a new
link: keep `--tls-dir` to keep the hash across restarts. See [Browser
riders](#browser-riders-webtransport) for the details. With `world=` the
page rides a world package. The server must ride the same one
(`ocw-server --world …`), and the browser streams it from the web server as
above.

**When the connection drops** (a few seconds without network, the server
restarting), the ride goes on: a drop of a few seconds is ridden out without
any notice (QUIC waits 30 s), a longer one shows **Game server: reconnecting …** under the
bike computer while you ride on alone offline, and the app (desktop and
browser) tries again after 1, 2, 4, 8, 16, then every 30 s. It fetches the
public server's join info again each time (a restarted server may have a new
certificate) and rejoins as the same rider: where you were if the server
still had you, else at its start (the HUD says which). The ride time and the
FIT file go on (one file, with a marker where the connection was lost and
where it came back). If the server now rides another world, the app says so
and you ride on alone. **Ride → Stop reconnecting** (console `net.reconnect
stop`) rides on alone instead; `net.reconnect` shows where it is.

#### Can't join a server?

Check it without joining: in the console `net check` (the public server, or
the server you ride on), `net check HOST` (its `https://HOST/join.json`) or
`net check 'ocw://…'`, or from a terminal
`ocw-desktop --check-server [HOST]` (exit code 0 when everything answered).
It prints one line per check with the time it took – the join info, a real
**UDP/QUIC handshake on port 47800** with the server's certificate, the
**WebTransport handshake** (UDP 47801) and the voice server – and closes
again without joining (the server makes no rider for it). The browser's
console has the same `net check` for the join info, WebTransport and voice.
In about 10 s you know where it fails, e.g.:

```text
17:41:02Z net check: join info (https://ocw.newk.it/join.json): ok: liechtenstein@14 [180 ms]
17:41:07Z net check: game server (UDP/QUIC 203.0.113.7:47800, IPv4): no answer in 5 s – UDP 47800 seems blocked on your network (firewall / VPN?), or the server is down [5003 ms]
17:41:02Z net check: game server (UDP/WebTransport https://203.0.113.7:47801): ok: the handshake was answered (closed again without joining) [61 ms]
17:41:02Z net check: voice signalling (wss://ocw.newk.it, LiveKit): ok: the voice server answers (HTTP 401; a call needs a token from the game server) [95 ms]
```

The log says which connection a line is about: `game server: …` for the
game (joining, the handshake, a lost connection, the rejoin) and `voice: …`
for the voice call (LiveKit; its own lines only from warnings on). A join
that gets no answer says where it went and whether anything came back:
`game server: no answer from HOST within 20 s: no packet came back … (resolved
to 203.0.113.7:47800, IPv4, UDP/QUIC)`.

#### Devices in the browser

The **Devices** panel (bottom right, above the navigation map) has **+ Trainer**,
**+ Power meter** and **+ Heart rate**. Each one opens the browser's Bluetooth
chooser (Web Bluetooth needs the click). It is a transparent overlay (the
ride shows through it), collapses to a small **Devices** button naming the
device two seconds after one connects (click it to open the panel again; ×
collapses it by hand) and steps aside while the menu is open. The
device runs the same protocol code as on the desktop (`ocw-devices`: FTMS,
Cycling Power, CSC, Heart Rate, Wahoo KICKRs). Power, cadence and heart rate
go to the server. The trainer gets **SIM** (the road's gradient with the
rider's build: rolling and wind resistance, mass, the weather's wind) or
**ERG** (`erg.target 200`). Workouts: `workout start --example sweet-spot`,
`workout list|stop|skip|status`. Trainer modes: `trainer.mode sim|erg|off`,
`trainer.difficulty 50`.

Once a trainer or power meter is connected, the virtual power stops. A
dropped device reconnects by itself (the HUD and the panel say
"reconnecting"). Chromium sends the last SIM or ERG target again.
WebKit starts each connection with readings only. The site remembers its
devices (`localStorage`). Where the browser lists permitted devices
(`navigator.bluetooth.getDevices()`), they reconnect after a reload without
the chooser. Console: `devices.list`, `devices.connect trainer|power|hr`,
`devices.forget <name|all>`.

**A heart-rate sensor in the browser** (Settings → *Devices* →
**Heart rate**, spec 3.4.2): *Discover sensors* → **Choose a Bluetooth strap** opens the
browser's Bluetooth list (the key press or tap is the gesture Web Bluetooth
needs); the strap you pick is paired, its heart rate shows on the page and
the site keeps it (`localStorage` `ocw.hr`). With an ANT+ stick added
(below), the same page runs the **ANT+ search** next to it and lists the
ANT+ straps with their device number and heart rate; *Pair this sensor*
pairs one. If the browser lacks a Bluetooth chooser or WebUSB, the
corresponding row explains why it is unavailable.
Console: `hr.pair bluetooth|ID`, `hr.scan`, `hr.forget`, `hr.reconnect
on|off`, `hr.status`.

**ANT+ sensors in the browser (WebUSB, spec 14 Phase 17 A5):** in Chrome,
Edge and the other Chromium browsers on the desktop and on Android, an
**ANT USB stick** (ANT USB-m `0fcf:1009`, ANT USB2 `0fcf:1008`, and the
clones with these ids) works in the browser too. Settings → Devices →
Search for devices → **Add an ANT+ stick** (or the panel's **+ ANT+ stick**) opens the
browser's list of USB devices; pick the stick. Then *ANT+ (USB stick)* →
*Enter the network key* (as on the desktop: the field shows `*` only, Enter
keeps it), and **Find ANT+ sensors** (10 s) lists the heart-rate straps and
power meters around ("ANT+ heart rate 12345"); choose one and *Connect*. The
browser runs the same ANT code as the desktop app (`ocw-devices::ant`: the
stick core over WebUSB, `ant::web`); the heart rate and an ANT+ power
meter's power drive the ride like a Bluetooth device's. **The network key
stays in this browser's own storage** (`localStorage`, key `ocw.ant.key`):
never in the settings, never sent to a server, never in the console or the
page log; *Remove the key* deletes it. A stick pulled out and plugged in
again is found again by itself (the page hears `disconnect` / `connect`),
and after a reload the stick, the key and the remembered sensors come back
without the chooser (Chromium keeps the permission; if it does not list the
stick again, *Add an ANT+ stick* once more). Only one program can use the
stick at a time (close Zwift, Garmin Express, the desktop app).
- **Windows:** WebUSB can open the stick only with the **WinUSB** driver –
  bind it with **Zadig** (spec 14 Phase 17 Q7). Garmin's own ANT driver,
  which Zwift and the desktop app use, is not one WebUSB can open, and after
  Zadig Zwift and Garmin Express no longer see the stick until the driver is
  rolled back in the Device Manager. Without changing drivers, ride with the
  desktop app, or use its trainer and strap through the sensor bridge
  (below).
- **Linux:** the browser needs the same udev rule as the desktop app
  (`ocw-desktop --install-udev-rule`, see *ANT+* under the desktop's
  devices); without it the page says *cannot open the stick (permission)*.
  Whether Chromium can take the stick from the kernel's serial driver
  (`usb_serial_simple`) is still to be tried with a real stick; if it
  cannot, the page says *busy with another app*.
- **No WebUSB** (Firefox, Safari, every browser on iOS): the row says *no
  WebUSB here* and its page says why; the panel has no ANT+ button.
- Console: `ant.stick.add`, `ant.key.edit|save|cancel|clear`, `ant.scan
  [--stop]`, `devices.connect ant:120:12345:1`. Test without hardware:
  `make test-web-ant` (a fake `navigator.usb` that speaks the simulated
  stick's bytes; then WebKit without WebUSB).

**Browsers without Web Bluetooth** include Firefox and Safari without an
extension. The panel says so and the ride
uses **virtual power** (↑ / ↓, `sim.power`) – or the trainer of the
desktop app through the sensor bridge (below).

#### Bluetooth in Safari

This is experimental. The browser test uses simulated devices in WebKit.
Physical iPhones, iPads and the extension still need a ride test.

1. Open the ride over HTTPS in a regular Safari tab on an iPhone or iPad.
   Keep the default WebGL 2 build. Open **Devices** on the ride.
2. The optional [beacio extension](https://beacio.com/setup) supplies
   Web Bluetooth. Review its permissions, enable it in Safari and allow it
   on the ride site. Return to the ride and tap **Check again** if needed.
   OCW loads no beacio scripts. You can also keep virtual power or use the
   desktop sensor bridge.
3. Tap **+ Heart rate** and choose the strap. Check for changing readings.
   Tap **+ Trainer** and check power and cadence. If the browser does
   not list previously authorized devices after a reload, choose them
   again. OCW never opens the chooser at startup.
4. To let OCW change resistance, wait for a fresh power reading and check
   the current trainer mode. If several trainers are listed, match the
   number beside your live watts to the number on **Allow trainer control**
   before tapping it. The numbers can change after a reload.
   **Stop trainer control** stops new commands. The trainer may keep
   its last setting. Selecting the trainer as a power meter, switching
   trainers, disconnecting, suspending the tab or losing power data for
   five seconds clears permission. If the trainer refuses or withdraws
   control, OCW keeps showing readings and waits for you to opt in again.
   This also applies when another app takes control during a ride.

See [Safari Bluetooth checks](docs/testing/safari-bluetooth.md) for
the test procedure and outstanding hardware checks.

#### The trainer of the desktop app in the browser (sensor bridge)

The desktop app can lend its trainer (and heart-rate strap) to **one
browser on the same network** – the Quest browser in VR, an iPad or iPhone
(iOS 26.4 or later), Firefox, any browser with WebTransport (spec 14
Phase 10, 10D.2). No account, no server:

1. **Desktop:** Settings → Devices → Trainer → **Share with a browser** →
   *on*. The page shows an 11-character **pairing code** (e.g.
   `7K2M-Q9XP-4DA`), the address and a **QR code** of the preview link with
   the code (`bridge.share on|off|new-code`, `bridge.status`,
   `--share-bridge`).
2. **Browser** (<https://ocw.newk.it/ride/>): Settings → Devices →
   Trainer → **Use a trainer from another device** → *Enter the pairing
   code* (the system keyboard opens), or scan the QR code with the tablet's
   camera (`?bridge=CODE`; console `bridge.pair CODE`, `bridge.stop`,
   `bridge.status`). On the Quest, pair on the flat page, then *Enter VR*.

The desktop's power, cadence and heart rate then drive the browser's ride
(the device *Desktop trainer (bridge)*), and the browser's ride sets the
trainer's load (SIM gradient, ERG target) – the desktop's own ride stops
setting it while a browser is paired. The code stays the same until *New
code* (the browser reconnects by itself after a reload or a drop); it
changes when the computer's address changes. Chrome 147 and later asks
once to allow access to the local network. The connection is WebTransport
on UDP ports 47810–47813, only from the local network; allow them in the
computer's firewall. `make test-bridge BRIDGE_DEVICES=…` runs it end to
end (desktop + headless Chromium).

#### VR in the headset's browser (WebXR): the first headset run

The WebXR build (spec 14 Phase 14, 14I) is published next to the preview
at **https://ocw.newk.it/ride/xr/** (mirror:
`https://newkit.github.io/OCW/xr/`; `make web-preview-xr`; locally
`make web-xr` and `?xr=1`). It is a test build for the Meta Quest
browser. The normal ride page opens it too: tick **VR** under *Open
console* on its start page and pick a ride. The box is greyed out, with
the reason, where the site has no VR version or the browser finds no
headset. For the first run (14I W4, about 10 minutes):

1. **The desktop app** on a computer on the same network as the headset,
   with the trainer connected (the Wahoo KICKR): Settings → Devices →
   Trainer → *Share with a browser* shows a pairing code like
   `7K2M-Q9XP-4DA` (allow UDP 47810–47813 in its firewall).
2. **In the headset**, open the Quest browser at
   `ocw.newk.it/ride/xr/` and pick *Liechtenstein* on the start
   page (the world streams while you ride; the first visit downloads the
   app, later visits use the cache).
3. **Pair before entering VR.** Press *Pair trainer* beside *Enter VR*,
   type the code under *Trainer from the desktop app* and press *Pair*.
   After pairing, the panel closes and the button shows your power.
   Press it again to see the connection. The browser remembers the code.
   If the panel says *no WebTransport*, ride with virtual power instead.
4. **Sit on the bike**, then press *Enter VR*. The floor of the game is
   your real floor (`local-floor`): your eyes are where your head is, and
   the bike's saddle stands at the height your rider profile gives
   (Settings → Riders: body height). The view looks along the bike from
   where your head was when you pressed *Enter VR*; squeeze a controller's
   grip (or recentre with the headset's button) to set it again.
5. **Ride 5 minutes** (autodrive steers), then *Exit VR* with the
   headset's button.

What is measured and sent back: every 10 seconds and when the session
ends, the page sends a report to the desktop app over the bridge – fps,
the frame gap and the page's work per frame (median and 95th
percentile), the longest gap and the late frames, the headset's
framebuffer size and scale factor, its frame rates and WebGL multiview
extensions, the browser's user agent, the floor mode with your real eye
height and the profile's saddle and eye heights, and the bridge's round
trip and readings. No pictures, no account, nothing else. The desktop
keeps them as JSON lines in `~/.local/share/ocw/reports/xr.jsonl`
(Linux; the data folder on Windows and macOS, see *Where OCW keeps its
files*) and prints a line per report in its console
(`bridge: xr report – … fps …`). Without a bridge nothing is sent.

**If the headset stays black** (or VR stops by itself): the page checks
the picture it hands to the headset, and when none gets there it ends
the session after a few seconds and says why on the page ("VR stopped:
…"), with a *Show log* button. That page log has every line of the
session – *Copy*, *Share* or *Download* it and send it to us. You can
also open the page with the log panel from the start:
`ocw.newk.it/ride/xr/?log=1` (the panel stays open in that tab until you hide it) (or tap the version stamp in
the bottom right corner five times). With the desktop paired, the
reason also arrives in its `xr.jsonl`.

#### Sound and voice in the browser

Browsers start sound only after a click or key press (the autoplay rule).
Until then a hint at the top says "click or press a key", and the
game sound (the desktop's synthesised bike, wind, tyres, weather, cues)
starts with your first gesture. *Settings → Audio* has the volumes (with a
test sound), Mute and the output device (Chromium). *Settings → Audio, voice →
Voice* has the voice switches, the participants, the microphone and
speaker, spatial voice, the voice volume and the echo test (*… → Devices and
options → Echo test*, Shift+E or `menu echo-test`: the microphone's level and
waveform, record and play back, the server's Echo bot – the browser asks for
the microphone only when this page opens; `menu voice` opens the Voice page
at once). These are the desktop's pages and settings.

Voice needs a shared ride on a server that knows a LiveKit server. Solo rides
in the page never connect. Start [LiveKit](#voice-chat) and the game server
with its keys:

```bash
livekit-server --dev       # ws://127.0.0.1:7880, key "devkey", secret "secret"
export OCW_LIVEKIT_URL=ws://127.0.0.1:7880 OCW_LIVEKIT_API_KEY=devkey OCW_LIVEKIT_API_SECRET=secret
cargo run --release -p ocw-server -- --listen --webtransport --test-route hills
```

The browser gets its token over the game connection and joins the room with
the page's LiveKit SDK. The browser asks for the microphone at the first
call. A `ws://` LiveKit URL works only for pages on localhost (an `https://`
page needs `wss://`, i.e. LiveKit behind TLS). For browsers on other
machines, give the server a LiveKit URL they can reach (`--bind 0.0.0.0`,
TCP 7880 and 7881 open plus its UDP media port: 7882 with `rtc.udp_port`
set, as the bundled voice server does, else LiveKit's range 50000–60000).
Every ride starts with *My voice* off (muted): M / Shift+M (gamepad Select
/ Select held for 1 s) switch your voice / the voices; *Settings → Audio, voice → Voice* has *My voice*
(who hears you) and *I hear* (whom you hear) as two rows, as on the
desktop.

#### Menus, settings and captures

Esc (or the gamepad's Start) opens the desktop's in-game menu: *Resume, Ride,
World, Workshop, Navi, Settings, Captures*. The browser leaves out what it
cannot do: Quit and Restart (close or reload the tab), routes, rides, GPX
import, Strava and rider profiles. *Navi → Training history* and the key
rebinding work as on the desktop (the history in `localStorage`,
`ocw-history`). Every setting the browser has works as
on the desktop (`set KEY VALUE`, `get`). They are kept in the site's
`localStorage` (`ocw-settings`, the same TOML as `settings.toml`), so they
survive reloads. Clearing the site's data resets them.

*Captures* (or the console) download files named with the time:
- *Screenshot* (`screenshot`, or the photo key P / RB while riding): a JPEG
  with the time in its EXIF, like the desktop's.
- *Video start / stop* (`video start|stop`): a WebM of the canvas with the
  game sound, REC in the HUD.
- *Download this ride (FIT)* (`ride.save`): the ride's FIT file. Browsers
  allow no download when a tab closes, so save it before you leave.

**Gamepads** work through the browser's Gamepad API. Press a button once,
with the page focused, so the browser shows the pad. The mapping is the
desktop's (see [Connecting a gamepad](#connecting-a-gamepad)).

#### Unicorn mode in the browser

The desktop's god mode is the same code in the page (`ocw_ui::god`): **G**
(or *World → Unicorn mode*) turns the rider into the unicorn, **G** again
lands on the road below, **Shift + G** flies back to the take-off spot. The
keys are the desktop's (see [Controls](#controls)): ↑ / ↓ faster / slower,
← / → bank, **+ / −** climb and descend – matched by the character the key
types (the browser's `KeyboardEvent.key`), so they work on a German or any
other layout – Shift boost, Ctrl precise, the wheel the speed, **C** first
person, **I** the inspection panel, **B** a pin
(`god.pins` lists them), **L** looks ahead again. Gamepads fly as on the
desktop (Select + North toggles), and on a touch screen a finger on the left
half steers, one on the right half looks, the **+ / −** buttons climb.

During a flight, distant forest stays visible while individual trees,
buildings and roads come into view. The transition follows the pieces
that have actually loaded. Leave `far.blend` on for the smooth view.
In first person the horn sits low so you can see the terrain ahead.

The mouse looks around while its pointer is over the page, without a button;
the pointer stays free and visible (the page asks for no Pointer Lock) and
**Esc** opens the menu at once. Resting the pointer at the very edge of the
page turns the view on gently, holding the left button and dragging works
too, and so do two fingers on a touchpad and the keys A / D and F / X. A
pinch on a touchpad changes the speed like the wheel (Safari sends no pinch:
Ctrl + two fingers there). While flying,
the trainer rides a flat road, and in a shared ride (WebTransport) the
server's rules apply as on the desktop: by default only the host flies.
The settings (*Settings → Controls → Touch and unicorn*: invert Y, plane or hover, the touchpad's look; *Display*:
the rainbow trail) and the `god …` console commands are the desktop's.

#### Touch steering in the browser

On a phone, a tablet or any touch screen the ride steers by touch (spec
§3.2.3): **tap or hold the left or right side of the screen**, as if you
pressed or held ← / →.

- **Hold** a side: it steers at once, like the held arrow key – in
  autodrive the line moves 2 m per second, with manual steering the rider
  leans into the curve.
- **Tap** a side (lifted within 250 ms): one step – the line moves 0.5 m,
  the lean changes by 0.1 rad (about 6°). With manual steering the lean
  stays after the finger lifts; a tap on the other side straightens up
  (stopping at upright first), as with the keys.
- A touch never switches autodrive off; only the autodrive key or button
  does. Both sides at once steer nothing (as ← and → together).
- **Junctions** (free ride): the halves keep steering; tap an arrow of the
  junction fan at the bottom centre to choose that exit.
- **Two fingers move the camera**: drag to orbit, pinch to come closer or
  go further back, tap twice with two fingers to reset it (it also springs
  back behind you by itself 1.5 s after you let go). One finger only
  steers.
- Not steering: the band in the middle (12 % of the width), the band at the
  top (15 % of the height), 16 px at every edge, the junction fan, the
  menu and hide buttons – and, without a trainer, the top and bottom
  quarter of the screen (they are *faster* and *slower*, below).

**The on-screen controls** (spec 3.2.3 *The on-screen controls*):

- **☰ – the menu button**, top left under the bike computer, always there
  on a touch device: a tap opens the menu (what Esc and the gamepad's
  Start do), a tap on it over the open menu closes it. In the menu every
  row is a tap, *Back* goes one page up, the **‹ ›** arrows of a row
  change its value, and a text field
  (the link of *Ride → Join a ride*, the ANT+ key) shows a text bar at the
  top of the page: tap into it and the phone's keyboard comes up.
- **The eye – hide / show the controls**, beside ☰: hides the chevrons,
  the faster / slower marks, the tips and the page's Devices button.
  **Hidden controls are only not drawn – every touch area still works**
  (the first time a note says so: "Controls hidden – they still work").
  The two buttons stay; the choice is remembered (*Settings → Controls →
  Touch and unicorn → Touch controls* `shown` / `hidden`).
- **Faster / slower: the top and the bottom of the screen** (without a
  trainer; they replaced the + / − / stop buttons). **Touch the top
  quarter of the screen for faster, the bottom quarter for slower**; the
  half between steers, as above.
  - A **tap at the top** adds 25 W, a **tap at the bottom** takes 10 W
    away (what + and − did). **Hold** the top and the power keeps rising
    (250 W a second, as the held ↑ key); hold the bottom and it falls the
    same way, down to no extra power.
  - **Stopping:** with no extra power left, one more *tap* at the bottom
    stops – the brake, no power, as the ↓ key (a hold never brakes). A tap
    at the top rides on.
  - Each step shows for a moment at the edge you touched – "▲ 220 W",
    "▼ 180 W", "▼ stop" – with a glow along that edge, and the bike
    computer's power follows. Two short marks at each side with "▲ faster"
    and "▼ slower" show where the zones end (hidden with the eye).
  - No step by accident: only one finger alone counts – a second finger
    (the two-finger camera, a pinch) or a drag of 10 px cancels it –, the
    notch, the home indicator and 16 px at every edge are left out, and
    the zones are off while the menu, the console, the page log or a text
    field is open.
  - With a trainer or power meter connected the zones are off (as the
    buttons were hidden) and the left / right halves take the whole
    height again. Keyboard, gamepad and trainers work as before.

**Hints:** faint chevrons ‹ › at the lower left and right show where to
touch, a glow along the edge of the side you hold, and once per device a
tip. They show from the start on phones and tablets (also an iPad that
reports a Mac) and on any other device after the first touch, and hide
again when you use a key, the mouse or a gamepad. *Settings → Controls →
Touch and unicorn*: *Touch steering* `auto` (the default) / `on` (always
the hints) / `off` (no steering by touch), *Touch zones* `full` (the whole
height below the top band) / `lower` (only the lower half, so the upper
half is free for the camera), *Touch controls* `shown` / `hidden` (the eye
button). Console: `set controls.touch_steer on`; page
option `?touch=on|off` for one visit.

The desktop app steers the same way on Windows and Linux touch screens
(touch laptops, tablets, touch monitors); macOS has no touch screens.

**On a phone** (spec 3.2.3 TS4) the page fills the whole screen, also
behind the notch, while the HUD, the steering zones and the page's panels
keep clear of the notch and the home bar (the browser's safe areas). While
you ride the page does not scroll, zoom or open a long-press menu, and the
screen stays on (Screen Wake Lock: Chrome, Safari 16.4+; elsewhere it may
dim as usual). **Full screen:** *Menu → Captures → Full screen*, or the
button beside the first-ride tip, where the browser has it (Android's
Chrome, the iPad's Safari); the phone then also tries to stay in
landscape. **iPhone:** Safari has no full screen for pages – use *Share →
Add to Home Screen* and start OCW from its icon: it opens without the
browser's bars. Landscape gives the wider view; in portrait a tip says so
once, and the ride works either way.

The HUD fits the phone (spec 3.2 *Phone layout*): it is drawn smaller on
a phone-sized screen – the bike computer shows power, speed, cadence and
gradient in two lines at the top, with the weather,
wind, clock, place and time in a few short lines below; the key help is
left out while you steer by touch, and the Devices panel starts as a
small button, on a phone the icon with the radio waves (iOS has no Web
Bluetooth, nothing can connect there). In Android's Chrome a few words at
the icon say so in the first seconds: *Connect a trainer*.
Without a trainer, **touch the top of the screen for faster and the bottom
for slower** (*The on-screen controls* above: a tap at the top adds 25 W,
hold it to keep adding, as ↑ does; a tap at the bottom takes 10 W away and
stops once none is left, as ↓ does; the top rides on again). The menu is
the **☰** button at the top left. A
larger HUD: *Settings → Display → Accessibility → HUD size*.

#### The light version on phones and tablets

Phones and tablets ride a light version by themselves, whatever link
opened the ride: WebGL 2, Low graphics and less of the map in memory
(spec 14 Phase 10, 10G *The light version*). The loading screen says so.
More detail: *Settings → Display → Graphics* in the ride, or the box *Full
version* on the start page. If the browser closes the page in a ride, the
next ride starts with less detail until the app is updated; *Try more
detail again* on the start page forgets that. In the address, on any
device: `light=off` (the full version), `light=on`, or a level:
`light=phone`, `light=saver`, `light=minimal`.

#### A slow or broken download on the phone

The app itself is one large file (the WebGL 2 build about 47 MB, 15 MB as
the server sends it compressed). While it downloads, the loading screen
counts it: **"Downloading the app: 6.2 / 14.8 MB …"**. If the connection
drops in the middle (Safari's "Load failed", "NetworkError", "Failed to
fetch"), the page says **"The download broke off – trying again (2/3)"**
and downloads it again by itself, twice (after 1 and 4 seconds, fresh from
the server, never a half copy from the browser's cache); only then does it
show **Start failed** with **Try again** (a new load of the page) and
*Rides*. Every try is in the page log (below). On a weak mobile
connection, Wi-Fi or waiting for a better signal helps.

#### Something doesn't work on my phone – the log

A phone has no developer console without a computer (an iPhone's Safari
needs a Mac and a cable, Android's Chrome `chrome://inspect` on a PC), so
the page keeps its own log and shows it on the screen. To send it:

1. **Open the log.** Either add **`?log=1`** to the address (or `&log=1`
   when the address already has a `?`, e.g.
   `…/OCW/?route=hills&log=1`) and load it, or **tap the small version
   stamp in the bottom right corner five times quickly** (on the start
   page: the *Build …* line at the bottom). When the page fails – "this
   browser is too old", no WebGPU / WebGL 2, the app did not load, the
   ride stopped after crashes, or the loading screen stays for 45 s – it
   offers a **Show log** button by itself.
2. **Press Copy** (then paste into a message or an e-mail) or **Share**
   (the phone's share sheet: Mail, Messages, … – the log goes as a `.txt`
   file). If Copy cannot reach the clipboard, the text appears selected in
   a box: press and hold it, then *Copy*. **Download** saves it as a
   `.txt` file.
3. **Send the text** to whoever helps you (an issue on GitHub, a message).

The log starts with the facts that usually explain a failure – the
browser and system (user agent), the screen and pixel ratio, WebGPU (and
its adapter) and WebGL 2, WebAssembly SIMD and threads, the memory hints,
the page's build and the app's build, the graphics the page chose, the
address – then every line since the page started, with the seconds since
then: the page's messages, the app's own lines (`rs …`), errors with their
file and line, failed loads, the page being hidden or shown, and the
memory every 15 s. It never contains a password or token: secret-looking
values, the sensor bridge's pairing code and the rider's name (in the
address and in the app's lines) are replaced by `(hidden)`.

**After a crash:** the page keeps the log in the tab (sessionStorage), so
when the browser closes and reloads the page (iPhones do this when a page
uses too much memory), the log of **the page load before** is shown too,
with whether it ended normally or was killed. So: when the ride crashes,
open the log on the reloaded page and send it – the crash is in the part
*the page load before*. *Clear* empties both, *Hide* closes the panel (it
stays open over reloads until then), *↕* makes it taller.

**When the page is closed within seconds – finding the cause.** For the
first 15 s the log writes every line to the tab at once and notes the
render pipelines the app compiles (name and milliseconds), the first
frames' times and the memory every 100 ms, so the page load before shows
its **last sign of life** (time, memory, frames). Switches in the address
each turn off one suspect; tap these links one by one on the phone (each
in a new tab is best), ride each for a minute or until the page reloads:

1. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&ios=safe> – everything below off at once
2. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1> – nothing off (the fixed defaults)
3. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&frames=0> – the app starts but draws nothing
4. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&frames=30> – it stops drawing after 30 frames
5. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&pipelines=serial> – one shader program compiled per frame
6. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&nosee=1> – trees without their see-through shader
7. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&noarrays=1> – road, ground and riders without their texture-array shaders
8. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&plain=1> – no shader of ours at all
9. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&noshadow=1> – no shadows
10. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&nomsaa=1> – no multisampling
11. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&nosky=1> – the simplest sky (no clouds, no night sky)
12. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&noegui=1> – no console overlay (egui)
13. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&novoice=1> – no voice
14. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&noaudio=1> – no game sound

Send back, for each number: **"rides"** or **"closed"** (the page reloaded,
or "This ride stopped … times"), and for the first one that closed the log
of the reloaded page (it opens by itself): *Copy* or *Share* – the part
*the page load before* with its title line (*last sign of life at …*) is
what helps. `=0` turns a single switch on again, e.g.
`…&ios=safe&nosee=0` is everything off but the trees' shader; `pipelines=N`
compiles N per frame, `pipelines=all` all at once.

**What the iPhone found (iOS 18.7, Firefox for iOS, 2026-11-27): the
shadows.** With everything on, the page was closed right after the first
full frame (all 24 shader programs compiled by 3.5 s, wasm 143 MB);
`ios=safe` rode, and **`noshadow=1` alone rode** (300 frames, the memory
flat at 143 MB) – `noarrays=1`, `plain=1` and everything else on still
closed it, `nosky=1` rode only on the automatic retry with `memory=saver`.
So the sun's shadow map (on that phone 1024² in one cascade over 70 m) is
what tips it over – most likely the page's total memory on the GPU, not a
wrong shader. **Now, on iPhones and iPads (every browser there is Safari's
WebKit) with WebGL 2, the shadows are off by default**, and the world
starts in the phone's **saver** memory mode (fewer tiles kept); the log
says "shadows off on iOS WebKit with WebGL 2 …", the quality line "shadows
off (…)", and *Settings → Display → Graphics* shows *Shadows: off on iOS
(WebGL 2)*. Links without `gpu=webgl2` do the same: iPhones always take the
WebGL 2 build (Safari's WebGPU is only used with `gpu=webgpu`, and then the
shadows stay on). The log also shows the GPU memory the renderer allocated
("gpu allocated … MB", and "gpu ~… MB" in the memory lines, with the
canvas), so a phone's log says how much it held before it was closed.

To find out whether shadows survive in a smaller form, tap these and send
"rides" or "closed" (and the log of the first that closed):

15. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1> – the new default: no shadows (should ride)
16. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&shadowmap=512> – shadows with a 512² map
17. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&shadowmap=256> – shadows with a 256² map
18. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&shadowmap=1024> – shadows with the 1024² map of before (expected to close)
19. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&noshadow=0&shadowfix=hw2x2> – shadows (1024²) with the simplest filter (one sample per pixel instead of nine)
20. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&noshadow=0&shadowfix=near> – shadows (1024²) only 30 m around the rider (fewer things drawn into the map)
21. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&shadowmap=512&shadowfix=hw2x2,near> – all three together

`noshadow=0` turns the shadows on again at the size of before (1024² on a
phone), `shadowmap=N` (256, 512, 1024, 2048, 4096) turns them on with a
map of at most N² (one cascade on WebGL 2), `shadowfix=` takes `hw2x2`,
`near` or both (`hw2x2,near`); `memory=phone` starts with the phone's
normal memory mode instead of the saver.

**The iPhone's second crash (2026-11-27): the first ride photo.** Without
shadows the Hills rode steadily (wasm 147 MB, GPU ~51 MB, ~60 fps) until
the ride photographer took its first photo, about 11 s in: the log's last
lines were "ride photo n = 1 …" and the compile of one more shader program
(the copy into the photo), then the page was gone. The photo is drawn by a
second camera into a picture of its own (1280 × 720 on a phone), read back
from the GPU, turned into a JPEG and downloaded. **Now, on iPhones and
iPads with WebGL 2, the ride photographer takes no photos by default**:
the log says "ride photos off on iOS WebKit with WebGL 2: taking the first
photo closed the page on an iPhone", and *Settings → Display → Graphics →
Ride photographer* shows *off on iOS (WebGL 2)* (the other riders'
photographers are still drawn). `photos=1` turns them on again for a test,
`photos=0` turns them off anywhere. Every step of a photo is now in the
log ("ride photo 1: 1280 × 720 …", "reading back", "captured", "saving"),
so the last line says which step closed the page. On WebGL 2 the photo is
now drawn in the canvas's own colour format (no extra shader program to
compile) and the second camera stops after the frame it captured (before,
it drew 30 frames).

To find out what in a photo closes the page, tap these and send "rides" or
"closed" (a photo comes about 10 – 15 s into the ride: ride at least 30 s)
and the log of the first that closed:

22. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1> – the new default: no ride photos (should ride)
23. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&photos=1> – photos on, with the WebGL 2 changes above
24. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&photos=1&photofix=small> – the photo at 640 × 360 (a quarter of the memory)
25. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&photos=1&photofix=screen> – no second camera: the photo is the screen as you see it (with the HUD)
26. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&photos=1&photofix=once> – the second camera draws two frames instead of five
27. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&photos=1&photofix=nosave> – the photo is taken but not turned into a JPEG or downloaded
28. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&photos=1&photofix=all> – small, two frames and not saved together
29. <https://newkit.github.io/OCW/?route=hills&gpu=webgl2&quality=low&log=1&photos=1&photofix=bgra> – the colour format of before (expected to close if 23 rides)

`photofix=` takes `small`, `once`, `screen`, `nosave`, `bgra` or several
(`small,nosave`); `all` is `small,once,nosave`. None of them becomes the
iPhone's default before the phone says it rides.

**The iPhone's third crash (2026-11-27): loading a world.** The Hills ride,
but loading Andorra or Tenerife from the live page closed it – the
loading screen still showed "road graph, routes, land use, buildings: 15.9
MB of 15.9 MB / first tiles: 0 of 0". Measured in WebKit at that phone's
size, **Tenerife's load took the wasm memory to 481 MB** (all 167 MB of its
base held at once, then the road graph decoded and a whole road network
built just to choose the tiles along the route), Andorra's to 167 MB –
and then the ride's first 3 × 3 tiles add 120 – 134 MB of meshes on the
GPU and take the wasm memory to about 250 MB. **Now** the base is fetched
and decoded a few MB at a time, each part dropped as soon as it is read,
a big part is no longer copied, the road traffic's data (`TRFC`: the
browser shows no road traffic) is neither downloaded nor decoded, and the
tiles along the route are chosen from the road graph alone (and the road
network no longer indexes every road of the world for a moment): Tenerife's
load peaks at 247 MB, Andorra's at 152 MB, Liechtenstein's at 156 MB
(desktops and Android stream the same way and gain the same). **Every step
of a world's load is a line in the log** – "world load: base: section LUSE
(3.21 MB) decoded – wasm 152 MB, heap 104 MB (peak 129 MB)", "ride
prepared: …", "first tiles here", "scene rebuilt: riding", then "riding
2.1 s – …" whenever the memory grew – and each such line is kept in the tab
at once, so after a closed page the log's *page load before* says **"last
world load stage: …"**. The note after a closed page now says what really
changes on the phone: on an iPhone the shadows are off already, so it no
longer promises "the smallest shadows".

Tap these and send "rides" or "closed" and, for the first one that
closed, the log of the reloaded page (*Copy* or *Share*; the title line of
*the page load before* with its *last world load stage* is what helps):

30. <https://newkit.github.io/OCW/?world=europe/andorra&gpu=webgl2&quality=low&log=1> – Andorra (a small world)
31. <https://newkit.github.io/OCW/?world=europe/andorra&gpu=webgl2&quality=low&log=1&memory=minimal> – Andorra with the least memory (one ring of tiles, every third tree)
32. <https://newkit.github.io/OCW/?world=europe/spain/tenerife&gpu=webgl2&quality=low&log=1> – Tenerife (a big world)
33. <https://newkit.github.io/OCW/?world=europe/andorra&gpu=webgl2&quality=low&log=1&base=all> – Andorra with the road traffic's data loaded as before (bisecting only)

If it still closes, the last stage tells where: a "base: …" line means
while the world's data was loaded, "scene rebuilt" or "riding …" means
while the first tiles were drawn (the next thing to make smaller on
iPhones).

**The first tiles on the GPU (2026-11-28).** What was left after the
base was the ride's start: the first 3 × 3 world tiles' meshes took 132
MB of GPU buffers on Andorra (wasm + WebGL about 420 MB 20 s into the
ride). The page log now says which meshes they are ("gpu meshes by kind:
roads 50.7 MB …, plants far …, houses near …"): **roads** were the
biggest part (51 MB on Andorra, 77 MB on Tenerife), then the trees' far
models and the houses. **Now** on iPhones and iPads (and in the `saver`
and `minimal` memory modes anywhere) the app meshes only the neighbour
tiles within 300 m of the rider and those the road enters within 600 m
ahead (200 / 400 m in `minimal`) – usually 1 to 4 of the nine – and the
far terrain shows the rest; and every browser and the desktop upload the
world's meshes in smaller vertex formats with the same picture (normals
and colours in 16 bits, no colour on a terrain coloured by its map: a
terrain vertex 28 bytes instead of 48, a road vertex 44 instead of 56).
Andorra 20 s into the ride: 32 MB of meshes instead of 132, wasm + WebGL
275 MB instead of 421; Tenerife 57 MB instead of 128 (387 MB instead of
484 – its base keeps the wasm memory at 287 MB). The log says "world
tiles: the neighbour tiles meshed within 300 m of the rider and on the
road 600 m ahead …"; `reach=off` meshes all nine again, `reach=N` sets
the distance (m).

Tenerife's base itself was the other half: its land use is one 75 MB
piece, and the phone held it whole while it picked out the tiles along the
route (the wasm memory from 172 to 244 MB). **Now** a phone fetches the
land use, the seasonal colours (23 MB) and the water lines (17 MB) in 4 MB
pieces, checks them as they come and keeps only the tiles along the route
(the log: "section LUSE (74.8 MB) fetched in slices of 4.2 MB, verified
and decoded as it came"): Tenerife's base ends at 222 MB instead of 247.
These pieces are not kept in the browser's world cache, so Tenerife
downloads them again on the next visit.

Tap these and send "rides" or "closed" (ride at least a minute; for the
first that closed, the log of the reloaded page):

34. <https://newkit.github.io/OCW/?world=europe/andorra&gpu=webgl2&quality=low&log=1> – Andorra with the new default (the near tiles only)
35. <https://newkit.github.io/OCW/?world=europe/spain/tenerife&gpu=webgl2&quality=low&log=1> – Tenerife with the new default
36. <https://newkit.github.io/OCW/?world=europe/andorra&gpu=webgl2&quality=low&log=1&reach=off> – Andorra with all nine tiles meshed (as before, but in the smaller formats)
37. <https://newkit.github.io/OCW/?world=europe/spain/tenerife&gpu=webgl2&quality=low&log=1&memory=minimal> – Tenerife with the least memory (200 m around, 400 m ahead)

#### Graphics: WebGPU, WebGL 2 and the quality presets

The WebGL 2 build draws the same world with what WebGL 2 lacks degraded:
- a simpler sky (a dome from a small table) instead of the atmosphere;
- levels of detail that switch instead of fading;
- one shadow cascade.

The **quality presets** Low, Medium and High trade looks for speed: shadows,
MSAA, view distance, tree draw distance, house detail, weather particles,
and in the browser the canvas' pixel ratio (High is the full look).
**Auto** (the default) picks High on the desktop and on WebGPU, Medium on a
small device (4 cores or 4 GB or less), and Low on WebGL 2 and on phones and
tablets. Choose one in *Settings → Display → Graphics* (with *Sky* and
*Fullscreen*). From the console: `set display.quality low` (saved), or
`quality low` (this session). `quality` alone says what runs and why.
`?quality=` holds for one visit. The same setting and commands work in the
desktop app (see [Settings](#settings-and-rider-profiles)).

#### Testing the browser app

The browser tests start headless Chromium, serve `target/web/` on a free
local port, and drive the page over the DevTools protocol. They need no
extra Python packages. The browser is a **pinned Chromium build**:
`make deps-browser` (`scripts/web_browser.py fetch`) downloads open-source
Chromium 157.0.8103.0 (BSD-3-Clause; Chromium's snapshot builds, revision
1717344) for Linux x64, macOS arm64 or Windows x64, checks it against the
SHA-256 in `scripts/browsers.json` and unpacks it into
`~/.cache/ocw/browsers/chromium-157.0.8103.0/` (no sudo). The tests take
`OCW_BROWSER` (a path) first, then the pinned build, then the system's
`chromium` (with a warning); `--chromium PATH` overrides all of them.
`python3 scripts/web_browser.py version` says which one they get. On the
build machines it draws with WebGPU on Vulkan, or with WebGL 2 through
ANGLE on Vulkan. Each
target but `test-web-build` runs `make web` first (and `make web-worlds`,
or the server and bot builds, where it needs them). Screenshots, logs and JSON summaries go to
`test-output/web/` (`web-<time>.jpg`, `.log`, `.json`, and per part
`-menu.jpg`, `-hud.jpg` …, the downloads in `web-<time>-downloads/`).

| Target | What it checks |
|---|---|
| `make deps-browser` | Not a test: downloads the tests' pinned Chromium (above) |
| `make test-web-build` | Both builds compile for wasm32 (part of `make check`) |
| `make test-web` | WebGPU: load, ride, the menus by keyboard and a fake gamepad, settings over a reload, the screenshot / video / FIT downloads, Unicorn mode (G, + climbs, the inspection, a pin, the menu row, landing), fps |
| `make test-web-xr` | The WebXR build (`make web-xr`) in an emulated Quest 1 (the Immersive Web Emulation Runtime, iwer, injected: `scripts/fetch-iwer.sh`): the sensor bridge's pairing panel, *Enter VR*, `local-floor` with the eye height of the real head (seated and standing) at the rider's eye point, the beacon's report queued, both eyes from the session's frames, head tracking, the copy into a framebuffer, visible-blurred, exit to the flat view, the note without a headset; pictures, a sweep video and the emulator's frame times into `test-output/web-xr/` |
| `make test-web-webgl2` | Chromium without WebGPU: the page falls back to the WebGL 2 build and rides. Then WebGPU High against WebGL 2 Low in the same view, and the Graphics page. Then `test-web-gpu` |
| `make test-web-gpu` | The page's GPU choice (`ocw-gpu.js`'s rules, pure), then WebGPU failures injected into the real app (a validation error, a refused device, no frame): each ride comes back on WebGL 2 with the note and draws; the remembered failure; `?gpu=webgpu`; a healthy WebGPU ride raises no alarm; Safari on an iPhone 15 takes WebGL 2 |
| `make test-web-webkit` | WebKit, Safari's engine (Playwright's build, `make deps-webkit`: a venv in `~/.cache/ocw/playwright-venv`, no sudo): an iPhone 15 (portrait and landscape) and Safari on macOS, with Safari 26's `navigator.gpu` faked in – the start page's plain ride link, the ride on WebGL 2 rides and draws; on the iPhone the manifest and its icons, the safe-area insets passed in (`?safe-insets=`), taps on each half steer and taps behind the notch or on the home bar do not, a held side, no full screen (the Add to Home Screen tip), the wake lock missing (tolerated) and present (asked again), no page errors |
| `make test-workshop-webkit` | On an Apple silicon Mac, run after `make deps-webkit` before a web release. WebKit watches six riders for one minute each in the dressing room, then repeats with earlier optimisation at phone and desktop sizes. Check the mirror, body thumbnails and draw counts in `test-output/workshop-webkit/`. Linux WebKit can exercise the test but the original rendering fault only reproduced on Apple silicon. |
| `make test-web-light` | The light version of phones and tablets (Playwright, WebKit and Chromium): iPhone, iPad, Android phone and tablet, Quest, touch laptops and desktop browsers by every way into a ride; a page the browser closed rides on one level lighter and remembers it until an update; the last card; then real rides of an iPhone and an Android phone with pictures, load time and memory. Into `test-output/web-light/` |
| `make test-web-vr-box` | The start page's *VR* box (Playwright, 1280 × 800 and 390 × 844): under *Open console*, its ride links, remembered, greyed out with its reason (no VR version, no WebXR, no headset); a ride opened through it loads the WebXR build and enters VR in an emulated Quest 3; pictures in `test-output/web-vr-box/` |
| `make test-web-log` | The page log on phones (Playwright, `make deps-webkit`): WebKit as an iPhone 15 and Chromium as an Android phone – `?log=1` shows the panel before the wasm with the environment header and the page's, the app's (Rust) and the uncaught lines; Copy (the clipboard read back in Chromium), Download, the 2,000-line ring buffer, the load before after a reload and after a load killed without pagehide, five taps on the version stamp, and *Show log* on the too-old, blocked-wasm and no-GPU screens; into `test-output/web-log/` |
| `make test-web-touch` | The on-screen touch controls (spec 3.2.3; Playwright, `make deps-webkit`): WebKit as an iPhone / iPad and Chromium as an Android phone / tablet (430 × 932, 932 × 430, 820 × 1180, 1180 × 820, touch emulation) on the virtual trainer – the menu and hide buttons, no stop / − / + buttons, the top of the screen is faster and the bottom slower (tap, hold, no step for drags, pinches or the notch), hidden controls are not drawn and still work (remembered over a reload), the menu by touch (Settings and back, the ‹ › arrows, a text field through the page's text bar), the page log switches the zones off; screenshots and a screen video of the phone's touch session into `test-output/web-touch/` |
| `make test-web-ios` | WebKit with the iPhone 15 profile, a long ride (`IOS_MINUTES`, 5) with the page hidden and shown every minute and the memory every 5 s; then the WebGL context lost while hidden (the app stops, the ride loads again once) and again (a message, no second reload) – the iPhone's restarts of 2026-11-22; `scripts/test-web-ios.py --world ID --route NAME --deaths` rides a world and emulates two kills of the tab (less memory, then a message instead of a restart loop) |
| `scripts/test-web-safari.py` | The real Safari on a Mac over `safaridriver` (`--gpu webgpu` tries Safari's WebGPU): the GPU the page chose, the watchdog's state, a screenshot. It needs the Mac's desktop logged in and `sudo safaridriver --enable` once |
| `make test-web-world` | Liechtenstein streamed from the dev server, a teleport, then a reload from the browser cache |
| `make test-web-unicorn` | Unicorn mode over Vaduz (Liechtenstein streamed): fly up, the inspection, a pin, the menu row, landing (`--god`) |
| `make test-web-multiplayer` | `ocw-server` and `ocw-bot` riders, the browser over WebTransport, 30 s |
| `make test-web-rejoin` | The browser (desktop and phone size) through a server restart: "Reconnecting …" while riding on offline, then it rejoins by itself |
| `make test-web-ble` | A fake Web Bluetooth trainer and strap: connect, power, SIM / ERG writes, a drop, a reload, no Bluetooth |
| `make test-web-ant` | ANT+ over WebUSB without hardware: a fake `navigator.usb` speaking the simulated stick's bytes – *Add an ANT+ stick*, the key typed and kept in the page's storage only (no request carries it), a strap and a power meter found and riding, unplug / replug, reload; no WebUSB (`#nousb`, then WebKit): the row says why |
| `make test-web-ble-emulation` / `test-web-ble-real` | Chromium's own Web Bluetooth with a simulated KICKR / the real trainer in range (`BLE_DEVICE=KICKR`) |
| `make test-web-audio` | The sound locked until a click, then the mixer's chunks through Web Audio, a volume over a reload |
| `make test-web-voice` | `ocw-server` with voice tokens and the Echo rider, a fake LiveKit in the page: call, mute, drop, rejoin, echo test |
| `make test-web-livekit` | Two browser riders in a real `livekit-server --dev` room: they see and hear each other, mute. It needs `livekit-server` (v1.13.10) on the PATH or in `~/.local/bin` (`LIVEKIT_SERVER=PATH`). Without it the part is skipped |

| `make test-web-readme` | This section as a new user follows it: in a fresh copy of the current commit, `make web-serve` without a build must fail with the message, then `make deps-web`, `make web`, `make web-worlds`, `make web-serve` and every URL of steps 3 – 5 (the real key for the placeholder and the example key, the one-liner's URLs, the links `make web-serve` prints) in the pinned browser: HTTP 200, the app starts, the ride moves, the expected GPU build, no HTTP errors. Then `WEB_BIND=0.0.0.0`: the warning, the LAN URLs, the WebGL 2 build by LAN address. One screenshot per URL and `verdict.json` in `test-output/web/readme-<time>/`. The world package is linked from the build machine's `data/pilot/` instead of being built. Takes about 20 minutes (a full build) |

`scripts/test-web.py --help` lists the options (`--query`, `--world`,
`--gpu`, `--software` for SwiftShader without a GPU, `--no-ui`, `--god`).

**Checking a debug workshop in WebKit.** The `web-release` and
`web-preview-release` builds already pad small SIMD functions for Safari.
If a `WEB_PROFILE=dev` workshop loses the rider or fails when you open
a category on an Apple silicon Mac, try the same change on a copy.
With a WebGL 2 build in `target/web-workshop/` and `make deps-webkit`
installed, run this from the project root.

```sh
(
  set -eu
  copy=$(mktemp -d target/workshop-webkit.XXXXXXXX)
  printf 'Private build in %s\n' "$copy"
  cp -R target/web-workshop/. "$copy/"
  wasm="$copy/ocw_workshop_webgl2_bg.wasm"
  python3 -I scripts/wasm_simd_calls.py "$wasm"
  python3 -I scripts/wasm_simd_calls.py "$wasm" --check
  python3 scripts/test-workshop-webkit.py --dir "$copy"
)
```

The script refuses debug sections that store code offsets. The original
build stays intact. The watch checks the dressing room. To compare other
categories, serve the printed directory with
`python3 scripts/web-serve.py --dir DIRECTORY` and open
`/?gpu=webgl2&auth=off` on that local server.

#### The public preview (GitHub Pages)

<https://ocw.newk.it/ride/> is the public browser app (spec 11.6
*Browser app*, 14 Phase 10 B8: served by the deploy server since
2026-12-06, deployed with the private deploy kit), and
<https://newkit.github.io/OCW/> its mirror on GitHub Pages (B8a) – the
same site, built from the same commit: its start page offers the Hills and Loop test routes and
Liechtenstein (Vaduz – Malbun and a free ride), with virtual power or a
trainer over Web Bluetooth in Chromium. Sign-in is off there ("coming in
the hosted version"). `credits.html` has the attribution, the licences and
the privacy note.

**Riding together on the public server** (spec 11.5 *Join info*): the start
page's first ride, *Ride together: Tenerife (public server)*, joins the
public game server – the deploy server (spec 11.6) –
with everyone who is on it, with voice chat. The page opens `?together=1`
and, before the app starts, fetches `https://ocw.newk.it/join.json`
(named by `config.json`'s `server`): the server's WebTransport address, its
current certificate hash (and the next one a day before a renewal) and its
world. The app then rides as from a join link (`server=`, `cert-hash=`,
`world=` in the address; a reload fetches them again). Voice goes over
`wss://ocw.newk.it` (`config.json`'s `voice`); every ride starts with
your voice off, M turns it on. Without sign-in every rider has the default
look; others see the name of the Riders page. The ride is offered only when
the server's world is among the preview's worlds (the same package file).

**What is different from `make web`:**

| | `make web` (dev) | `make web-preview` (the preview) |
|---|---|---|
| Output | `target/web/` | `target/web-preview/` |
| Profile | `web-release`: `opt-level = "s"`, thin LTO | `web-preview-release`: the same with fat LTO and one codegen unit |
| `wasm-opt` | `-Os` (`WEB_WASM_OPT=off`: none) | `-Oz`, always: `scripts/fetch-binaryen.sh` fetches the pinned binaryen (version_133, SHA-256-checked) into `~/.cache/ocw/tools/` when none is installed |
| Trusted worlds | the production roots (none yet); on localhost also `trust-root`, `trust=dev`, `allow-unsigned` | only the **web preview's root** (`crates/ocw-worldstore/keys/preview-roots.json`, feature `preview` of `ocw-web`); the localhost-only options stay localhost-only |
| `config.json` | `channel: dev`: changes nothing | `channel: preview`, `worlds/`, `server`: the public server's join info, `voice`: its `wss://` URL, empty `signin`, the start page's rides (`web-preview-site.py --no-server`: empty `server` and `voice`, no riding together) |
| Voice | LiveKit's SDK fetched | LiveKit's SDK fetched (required: voice on the public server) |

Sizes of one module (the WebGPU build; the WebGL 2 build is 1.6 – 1.9 MiB
bigger; a browser downloads only one; measured 2026-11-24, spec 10G
*The module's size*; `scripts/wasm-size.sh` shows what a module is made of):

| Build | raw | gzip |
|---|---|---|
| `make web` before `wasm-opt` | 71.5 MiB | 16.2 MiB |
| `make web` (after `wasm-opt -Os`) | 61.8 MiB | 16.7 MiB |
| `make web-preview` before `wasm-opt` | 49.7 MiB | 12.3 MiB |
| `make web-preview` (after `wasm-opt -Oz`) | 41.8 MiB | 12.8 MiB |

`wasm-opt` makes the module much smaller but the compressed download a
little larger; the preview keeps it for the smaller module the browser
compiles (spec §14 Phase 10, 10G *B8a* has all the variants measured).

GitHub Pages cannot serve precompressed files, but it gzips the modules on
the fly: the live site serves the WebGPU module with `content-encoding: gzip`
(14.1 MB instead of 42 MB; measured 2026-11-15 with `make test-web-preview
PREVIEW_URL=https://newkit.github.io/OCW/`).

**Build and try it locally:**

```bash
make web-preview          # both modules into target/web-preview/ (about 14 minutes on marge, 12 cores)
make web-preview-site     # the site into target/web-preview-site/ (with the worlds of target/web-preview-worlds/release/)
make test-web-preview     # headless Chromium on that site, served as a public page (ocw-preview.test)
make test-web-preview PREVIEW_URL=https://newkit.github.io/OCW/   # the same checks on the live site
```

`make web-preview-site` (`scripts/web-preview-site.py`) takes the build and
the signed worlds and writes `config.json` (the page configuration: the
worlds' base, no server / voice / sign-in, the start page's rides),
`credits.html` (from the world manifests' attribution, the material and
model manifests and, with `--crates`, the Rust crates in the module),
`worlds/` in the `world-builder publish` layout, `.nojekyll` and
`site.txt` (every file and the total; it fails over 1 GB, the Pages
limit). `make test-web-preview` checks the start page, the Hills route,
Liechtenstein from the preview root, that the dev trust options are
ignored, the WebGL 2 fallback, the credits page and that nothing answers
4xx/5xx; screenshots go to `test-output/web-preview/`.

**On the deploy server** the same site goes to `/ride/` (spec 11.6
*Browser app*): build and assemble it on a build machine (`make web-preview
web-preview-xr web-preview-site`, with `--build-id "COMMIT (DATE)"` as the
workflow does); the private deploy kit sends it (checked file by file,
switched in one step, with a rollback). Caddy sends the headers of
`make web-serve` (COOP / COEP: cross-origin isolated) and range requests
for the worlds.

**The workflow** `.github/workflows/web-preview.yml` builds the preview
on GitHub's runner (`make deps-web`, `scripts/fetch-binaryen.sh`, `make
web-preview`), downloads the signed worlds from the pre-release
`web-preview-worlds` (`gh release download`, no secret needed), assembles
the site and deploys it with `actions/upload-pages-artifact` and
`actions/deploy-pages` (Pages source: GitHub Actions). Building Bevy twice
with fat LTO is slow, so it runs by hand (`gh workflow run web-preview.yml`
or Actions → Web preview → Run workflow) and every Monday, both for
`main` (the `github-pages` environment deploys only from `main`).

**Updating the preview's worlds.** The preview trusts only packages signed
by its own root. The root and the signing key live on marge in
`~/.config/ocw/preview-keys/` (outside every checkout, mode 700): never
copy, print or commit them, and they never go to CI. After a world
rebuild, on marge:

```bash
make web-preview-worlds   # scripts/publish-preview-worlds.sh --upload [PKG...]
gh workflow run web-preview.yml
```

The script signs a staged copy of each package (default
`data/pilot/liechtenstein.ocwpkg`) with the preview's signing key, publishes
it (`worlds/<id>/<version>/`, `<id>/latest`), verifies it against the
preview root, writes the release assets (`liechtenstein-3.ocwpkg`,
`liechtenstein-3.manifest.json`, `liechtenstein.latest`,
`preview-worlds.json` with the layout, routes and hashes, `SHA256SUMS`)
and uploads them to the pre-release `web-preview-worlds`, replacing the
old ones. The signing key `web-preview-2026` is valid for two years;
the script's header shows how to make the next one with `world-builder
keys new-signing`.

#### Limitations today

- Chromium browsers support Bluetooth trainers and sensors (on Linux
  enable the flag above). [Bluetooth in Safari](#bluetooth-in-safari)
  through an extension is experimental. Virtual power and the desktop
  sensor bridge remain available.
- Safari and Firefox are untested, and so are real phones and tablets
  (the browser matrix comes with hosting, B8): touch steering, the safe
  areas, the wake lock and Add to Home Screen are tested in WebKit's
  iPhone 15 emulation only.
- No hosting or domain yet (B8): the public preview on GitHub Pages is
  solo only; for anything else you serve the page yourself. Multiplayer
  takes the server's self-signed certificate by hash, renewed every 11
  days.
- Unicorn mode's touch controls are untried on real phones and tablets.
- The workshop and the character editor are locked: browser riders are
  anonymous ("log in to customize") and ride the plain grey bike and kit
  until accounts come (Phase 5). Their damage is not kept.
- No route or world switch inside a ride: another world or route is
  another page (`?world=…&route=…`).
- Real weather only on a remote server (`ocw-server --weather real`): the
  in-page server cannot fetch the providers yet.
- After a dropped connection to a server, reload the page.

## Controls

| Action | Keyboard | Gamepad |
|---|---|---|
| Menu (Resume, Ride, World, Workshop, Navi, Settings, Quit) | Esc | Start / Menu (☰, Options) |
| Faster: +25 W per press, more while held, up to 1000 W; with a trainer these watts are added to your own | ↑ | D-pad up, left stick up or right trigger (RT / R2) |
| Slower: takes those watts off again, down to 0 W (with a trainer: your own power); pressed again it brakes, pressed again at a standstill it reverses | ↓ | left stick down or left trigger (LT / L2) |
| Steer (autodrive: move the line; manual: lean into a curve) | ← / → | left stick (left/right) |
| Autodrive on/off (on at the start) | A | South button (A / ✕) |
| Wild mode on/off (leave the road; on also switches autodrive off) | W | West button (X / □) |
| Free ride: the next junction's exit one step to the left / right | Delete or Q / Page Down or E | D-pad left / right |
| Free ride: U-turn | U | East button (B / ○) |
| Route ride: back to the route after leaving it | J | North button (Y / △) |
| Camera: orbit around the rider (180°/s, up / down 90°/s at *Stick speed* 100 %; springs back behind you 1.5 s after the last camera input unless *Return* is `stay`) | mouse drag, Shift + arrows | right stick |
| Camera: zoom (2.5 – 80 m) | mouse wheel, + / − | hold LB and push the right stick up (closer) / down |
| Touch screen: steer (hold a side), one step (tap a side), camera (two fingers: drag, pinch, double tap: reset), junction exit (tap its fan arrow); see [touch steering](#touch-steering-in-the-browser) | left / right side of the screen | |
| Camera reset (eased back behind the rider in 0.4 s) | C, middle mouse button | right-stick click (R3) |
| Restart everything (as at program start; the ride is saved first); on a shared ride: back to the server's start (the ride so far is saved, a new recording starts) | R | |
| Take a photo: as the console's `screenshot` – a JPEG with its time in EXIF into `media/` of the ride's folder (OCW/Activities/YYYY-MM-DD_HH-MM_<route>/media) with a 3 s preview in the HUD; in the browser into the chosen activities folder or a download, as Captures → Screenshot. Also in unicorn flight, not while the menu or the console is open | P | right bumper (RB / R1) |
| Record a video (start / stop) | V | |
| Strava recording (start / stop): the part between two presses is its own Strava activity | S | left-stick click (L3) |
| Voice: mute / unmute your microphone | M | Select (Back / View / Share) |
| Voice: mute / unmute the speaker (all voices; game sounds stay) | Shift+M | hold Select for 1 s (a short press is the microphone) |
| Voice: the echo test page (microphone level, waveform, record and play back) | Shift+E | – |
| Navigation map (bottom right) on / off | N | |
| Navigation map zoom: auto (by speed, closer at junctions), then 1 (closest) … 7, then auto | Z | D-pad down |
| Next screen | F11 | |
| Console (`help` lists the commands) | `` ` `` or F12 | |
| Unicorn mode: fly as a unicorn / land on the road below | G | Select + North (Y / △) |
| Unicorn mode: fly back to where you took off | Shift+G | Select + West (X / □) |
| Unicorn mode: the rider's extra watts up / down (there ↑ / ↓ are the unicorn's speed) | O / K | – |

← / → only steer; Page Up and Page Down no longer change the power (spec
3.2.5): the keyboard's power is ↑ / ↓.

**The keys add to a trainer's power** (spec 3.2 *Power source and the power
keys*): 100 W pedalled and +100 W of keys ride at 200 W, shown as "200 W
+100 keys" beside the speed; they also move a rider who does not pedal.
↓ takes them off again and stops at your own power (*release and press
again to brake*). Without a trainer (the virtual trainer, or no power
device) ↑ / ↓ set the whole power. The navi's Status screen says which
source rides: *power: trainer*, *power: virtual + keys* or *power: keys*.
On a very steep slope a few watts only crawl (24 % on a meadow takes over
200 W for walking pace); the screen says so. Every press of a power key
leaves a line "power keys: …" in the app's log with the trainer's part, the
keys' part and, if nothing changed, the reason. The log is a file: on Linux
`~/.local/share/ocw/logs/ocw-desktop-DATE-TIME.log` (UTC, one per start, the
newest 8 are kept; on a kiosk in `/var/tmp/ocw/logs/`), on Windows and macOS
as said under their installation above, in the browser the page log.

**Input mapping** (spec 3.2.5): every key and gamepad button of the table
above except the menu (Esc, Enter, the arrows in the menu; Start, A / B in
the menu), the console (`` ` `` / F12), the sticks and the triggers can be
changed in *Settings → Controls, input mapping → Input mapping*. Each row
shows an action with its key(s) and its gamepad button ("Delete / Q |
D-pad left"). Choose a group, then an action: Enter (A) waits for the new key
or pad button ("Press a key or gamepad button … Esc / Start cancels"); it
becomes the action's only key (or button). A key another action has
**moves**: that action keeps its second key if it has one, or gets the old
key of the row you changed (a swap; unbound if there was none) – the status
line says what moved. ← / → step the key through the list; a double binding
made that way is marked with "(!)" and a warning dot, and the page lists it.
*Reset to defaults* puts everything back. Only the bindings that differ from
the defaults are saved (`[settings.keys]` and `[settings.pad]` of `ocw.toml`;
the browser keeps them with its other settings), and every change applies at
once. The menu reads its own keys, so no mapping can lock you out of it.
Unicorn mode's flight keys (cursor keys, + / −, L) stay fixed – W A S D
never fly; A / D and F / X look around there, unless you bind one to an
action that also works in flight. *Pad Confirm button* swaps the menu's Confirm and Back on a pad
(east: the Nintendo layout). From the console:

```text
bind                      # all bindings and conflicts
bind autodrive Z          # the key of an action (ids: bind lists them)
bind u_turn LB --pad      # its gamepad button
bind --capture camera     # the next key or button pressed
bind --reset              # all defaults
set keys.mute_voices Shift+N   # the same as settings ([settings.keys], [settings.pad] in ocw.toml)
set keys.exit_left Delete,Q    # two keys
```

**Accessibility** (*Settings → Display → Accessibility*): *HUD size* (100 –
200 %, the menu is sized by the window already), *Status colours*
(colour-safe: blue, yellow, orange and purple instead of green to red, for
red-green colour blindness; icons and words stay), *High-contrast HUD*
(opaque panels, white text), *Reduced motion* (no camera shake, no
flashing warnings) and *Camera shake*.

**Camera** (*Settings → Display → Camera*, spec 3.2.6): *Perspective*
(`display.camera`: chase, side, top), *Right stick* (`controls.camera_stick`:
`orbit`, or `off` for a pad whose stick drifts; the mouse, keys and touch
still orbit), *Reset camera view after* (`controls.camera_reset_after`:
`2s`, `10s`, `20s`, `30s` or `never`, the default – that long after the
last camera input of any device, the mouse, touch, the stick or the keys,
the view eases back behind you, the direction and the zoom, over
0.6 – 1.0 s; `never` – where you left it until a reset with C, R3 or the
middle click), *Stick speed* (`controls.camera_sensitivity`, 50 –
200 %, also the workshop's and the unicorn's stick) and *Invert Y*
(`controls.invert_y`, the same for the unicorn's look). The right stick
does nothing in the side and top views, in tunnels and in VR (there R3
recentres the view); *Reduced motion* halves the automatic reset's speed.

**Unicorn mode** (spec §14 Phase 13; *World → Unicorn mode*, console `god`): the rider
turns into a unicorn and flies freely over the world – like a plane: it always
flies forward along its heading. While flying:

| Action | Keyboard / mouse | Gamepad |
|---|---|---|
| Faster / slower (the throttle; it holds when let go, ↓ slows to a slow glide, never to a stop) | ↑ / ↓ | left stick up / down |
| Bank and turn left / right (the unicorn and the view roll into the turn; let go to level out) | ← / → | left stick left / right |
| Climb / descend (the nose pitches up / down; let go to level off) | + / − (the keys that type `+` and `-` on your layout, e.g. `+` and `-` on a German keyboard, `=` and `-` on a US one; or the keypad) | right / left trigger |
| Look around without changing the course (eases back to straight ahead after 1.5 s; the pointer stays free, at the screen's edge push on) | mouse, no button needed; two fingers on a touchpad; A / D left / right, F / X up / down | right stick |
| Look straight ahead again | L or the middle mouse button | |
| The rider's extra watts (he stands below and rides on with them after the landing; shown as "rider 220 W (+100 keys)") | O up, K down (*Input mapping*) | |
| Boost ×4 / precise ×0.25 | Shift / Ctrl | South (A / ✕): boost |
| Base speed ×0.25 … ×8 (in the HUD) | mouse wheel; pinch on a touchpad (macOS, browsers) or Ctrl + two fingers | |
| First-person view from the unicorn's head | C | |
| Inspection panel on / off | I | |
| Put a pin where the middle of the view points (kept for the ride; `god.pins` lists them) | B | |
| Navi: next screen (hidden after the last); the map's zoom | N; Z | LB tapped; D-pad down |

**With a touchpad:** two fingers turn the view the way the mouse does (right
turns right, up looks up, *Invert Y* counts). Most systems switch the
touchpad off while a key is held, so look with A / D and F / X under the left
hand while the right one flies with the arrows. *Settings → Controls → Touch
and unicorn → Unicorn mode*: *Touchpad look* `auto` tells a touchpad from a
mouse wheel by its small steps; set it `on` if your touchpad changes the
speed instead of looking, `off` if a mouse wheel turns the view (some mice
in a browser on a Mac, high-resolution wheels on Linux, on Windows and in
browsers); *Touchpad:
reverse* if the view turns the wrong way (a system with natural scrolling
off).

The **navigation map** stays on in flight: north-up, centred on the unicorn
(its arrow points where it flies), zoomed out by the flight's speed and its
height above the ground; the banner shows the height and the speed.

Touch (spec §3.2.2): a finger dragged on the left half of the view is the
stick (push it up to fly faster, down to fly slower, sideways to bank and
turn), on the right half it looks around; two fingers on one half steer too
and spreading / pinching them changes the speed scale; the **+** / **−**
buttons at the right edge (shown for 8 s after a touch) climb and descend.

**Inspection** (I, on by default): a panel top right with the altitude,
speed, speed factor, heading, the position in package metres, latitude /
longitude, the tile and the local time of the place, and what the middle of
the view points at (nothing is drawn there) – the road (name, OSM way, class, surface,
width, bridge / tunnel, gradient in the looking direction), a building (its
use, levels, roof shape and height), water, the land-use area and the
elevation. B puts a magenta pin there; `god.pins` lists the pins with their
coordinates and a `--start X,Z` to copy for a free ride from that spot.

The speed grows with the height above the ground (20 m/s close to it, 400 m/s
from 760 m up; at most 1,600 m/s with the boost); the throttle is a share of
it (15 … 100 %, 50 % at take-off). The turn is a coordinated one: tight when
slow, wide when fast (slow down first for a tight turn). The first model –
moving with the arrows relative to the view and hovering when no key is
held, the mouse turning the flight – is still there: Settings → Controls →
*Unicorn mode: flight* = hover (`controls.god_flight`, console `god.flight
hover`). The unicorn keeps 2 m
above terrain, water, buildings and tree crowns and stays below 8,000 m; it is stopped
softly 200 m outside the world. A glowing ring marks where G will land: the
nearest road (free ride) or the nearest point of the route. The riding keys
(A, W, U, J, the exit keys) do nothing while flying; the trainer simulates a flat
road in SIM mode (ERG keeps its target), and no distance is counted.
On a shared server only the host may fly (`ocw-server --god-control
anyone|host|nobody`), never during a running event. The HUD's rider count
says how many fly ("riders: 4 (1 flying)"), `ride.riders` lists who. The
tiles stream ahead of the flight and wider with the height; above 1,500 m
over the ground only the terrain is drawn (no trees and houses). The FIT
file gets a marker at both ends of a flight.

**Menu** (spec §3.2.1): ↑ / ↓ (or Tab / Shift+Tab, the D-pad, the left
stick; held: repeats) move the focus, Enter / Space / South (A / ✕) or a click
selects, Esc / Backspace / East (B / ○) or a right click goes back and closes
the menu at the top page; Start closes it from any page. Esc closes the
console first if it is open and never quits the app: only *Quit* in the menu
(with a confirmation), the window's close button and the console's `quit` do.
The ride does not pause under the menu: the trainer keeps its mode, the ride
time, the recording and a video go on, and the ride keys (↑ ↓ ← →, A, W, U,
R, V, …, the mouse camera) are ignored while it is open. The menu holds the current line and
clears any pending turn. Wild mode stays active. Closing the menu brings
manual steering back upright. *Workshop*
opens the workshop scene (see [The workshop](#the-workshop-bikes-parts-and-hearts)), *Settings* has Riders, Controls, Trainer, Audio, Display
and Strava: ← / → (D-pad left / right) change the focused value, Q / E,
PgUp / PgDn or LB / RB switch between these pages (see
[Settings](#settings-and-rider-profiles)); *Ride* starts local events (race,
group ride, time trial; see *Events* below), workouts and *Restart*; *World*
changes the world and shows its data and conditions (see
[The World menu](#the-world-menu-changing-the-world-without-restarting)),
*Navi* lists the routes, saved rides and GPX files to import, and the
riders in this ride. Long lists are
paged (*Previous* / *Next*, or ← / → on a list row).

### The workshop: bikes, parts and hearts

*Workshop* in the menu (or `workshop open`) opens a 3D bicycle workshop over
the running ride (spec §14 Phase 4, W1 – W4): the ride goes on in autodrive
underneath and shows in a small live ride window (top right; `workshop.ride_window off`
hides it). It opens at your bike with the panel beside it; *Room* shows the
whole workshop: your bike on the repair stand, your other bikes on the wall – every new rider starts with seven starter bikes, one per
physics profile, on the **folding bike** (on the stand), and **1,000 ♥**. Hearts are earned only by riding: **1 ♥ per 10 kJ** of
work and **1 ♥ per 20 m** climbed, credited by the local server from the power
it accepted – never for virtual power (the virtual trainer, keyboard power,
`sim.power`), in god mode, while down after a crash, for bots, in captures or
with `--no-hearts` (the kiosk's show mode). One heart is one euro of a part's
real list price (generic parts, no brands: `assets/parts.toml`).

| | Keyboard | Mouse | Gamepad | Touch |
|---|---|---|---|---|
| Tabs *Bike*, *Clothes*, *Rider* | Q / E, Tab | click | LB / RB | tap |
| List and page: move / press | arrows / Enter | hover / click | D-pad or left stick / A | drag scrolls, tap |
| A part directly | | click it on the bike or rider | | tap it |
| The page's button (buy, move) | X | click | X | tap |
| Turn / zoom the bike or rider | W A S D, + / − | drag, wheel | right stick, LT / RT | drag, pinch |
| *Room*: the whole workshop | ↑ to the tabs, → *Room*, Enter | click | the same, A | tap |
| In the room: a bike onto the stand | arrows, Enter | click | D-pad, A | tap |
| Back (leaves from the list) | Esc | right click, ‹ Back | B | two-finger tap, ‹ Back |

The **panel** (spec §14 Phase 4, 4T) has three tabs – *Bike*, *Clothes*,
*Rider* –, each with a short list, *Go Ride!* at its end, and one page per
thing with small pictures, colour squares and values (`workshop.page wheels`,
`workshop.page jersey --choose jersey.aero.upper`). A **gold tick** marks what you
have on. Pause the pointer over a choice or use the arrow keys to preview
it. The label by the model says what the next press will do. You can also
click or tap directly. A press fits a free item or one you own. A turquoise
card marks a part you are **trying on**. The box below compares it with
the one you have fitted ("400 g lighter · 0.4 %
faster uphill") with one button: "Buy and fit · 600 ♥", "415 ♥ short", or
"Move it here" for a part of another bike. **Undo** after a purchase gives
the hearts and the replaced parts back (`workshop.undo`); with an account a
purchase asks *Buy?* first instead. Buying fits the part – a
groupset also fits its crankset, cassette and chain (in its price and
weight; the parts they replace go to your spare parts, and they go along
with the groupset to another bike, back to the spares and when it is sold);
selling refunds the full price until the part has been ridden 1 km, half
after. Paint is free. **Leaving the workshop applies the bike** at once in
free ride and outside events (in an event: when it is over, from the next
start); the server answers with the effect it applied.

**My bikes (spec §14 Phase 4, 4D, 4T).** The first row of the *Bike* list
(in the room also the workbench and the **"+"** hook at the end of the wall)
is the one place for everything around your garage: your bikes – a press puts
one on the stand –, the bike on the stand in numbers (weight, CdA, Crr), whose
hearts are counted, and
- **Parts that are spare or on another bike**: *Fit it* or *Move it here*;
  one that does not fit this bike can still be sold.
- **Repairs**: *Repair all*, or one broken part alone.
- **New bikes** by type and tier, cheapest first, with the base parts (entry
  tier) or as a complete build (mid-tier gear set and wheels, or the nearest
  tier the shop has) at the sum of the prices, on a new hook. The wall takes
  up to 24 bikes.
- **Spare framesets** can hang on a new hook as a bike.
- **Selling** a part or a whole bike asks first and says what goes with it,
  what is on the bike afterwards and how many hearts you lose (full price back
  before the first kilometre, half after). Starter bikes and your last bike
  cannot be sold.

If an account reply is lost during a purchase, sale or repair, the app
retries the same request. Retry in this session to keep its original key.
After signing out or reopening the app, check your garage before trying again.

From the console: `bikes.buy FRAME` (e.g. `bikes.buy frame.road.upper`;
`--with PART`, repeatable, for a complete build), `bikes.sell ID`,
`bikes.hang ITEM` (a spare frameset). Scripts open the page with
`workshop bench` or `workshop plus`. New bikes get the ids `<profile>-2`, ….

**Lights** (slot *lights*) are what the bike lights of the ride draw (spec
§14 Phase 9 Q3). The fitted set's lamps glow on the bike model while the
lights are on, and their beam and far glow take the brightness and colour
of the part: the standard set has a 300 lm neutral white front and a 15 lm
red rear lamp. A bike without a set has no lights. When they are on:
`display.bike_lights` (auto: from dusk to dawn and in tunnels).

**Parts and physics (W3, spec §14 Phase 4, 4G).** The frameset decides the
physics profile; the other parts change the bike only a little: real weights
(the bike's mass = the profile's + the parts' differences to the stock parts,
at least 6.8 kg, 9 kg for a mountain bike) and a few curated class steps –
tyres ±4 % rolling resistance per step, aero wheels / cockpits / frames
∓0.004 m² CdA, top groupsets +0.3 % drivetrain efficiency. The server takes
the values from its own copy of the catalogue (the client sends part ids
only) and **caps the whole build**: at 250 W and 75 kg the best build of a
profile is at most **+1.5 %** faster on the flat and **+2.5 %** on a 6 %
climb than the stock bike, at 150, 250 and 400 W alike. Races and group rides use the ***Profile*** mode
by default – only the frame's profile counts, parts are cosmetic; the
organiser can choose *Open* (parts count, within the caps) or *Equal* (one
bike for everyone): `event race --physics open|profile|equal`. Free ride,
single player and time trials count the parts. The other riders see the
parts on your bike (sent once per change, not in every snapshot). The wallet
is local until the backend (`<data dir>/ocw/workshop.toml` and
`hearts-ledger.jsonl`). The rider list: `menu workshop-page`.

**Clothes and rider (W4, spec §14 Phase 4, 4C, 4T).** The tabs *Clothes*
(helmet and cap, glasses, jersey, gloves, shorts, socks, shoes) and *Rider*
(body and skin, face, eyes and lips, hair, beard; the first row is the name,
height and weight) show your rider beside the list, facing you; hair and
socks turn them round, and while a race number is typed you see their back.
`workshop mirror` opens the clothes. In the room the rider stands before the
mirror (`workshop.mirror off` for slow graphics). **Body, skin,
face, hair and the first three glasses are free** (`character --build
slim|medium|strong --skin 1…12 --face 1…4 --hair 1…6 --hair-colour #RRGGBB
--glasses 1…3`; the height comes from the rider profile, `riders.edit NAME
--height CM`, and the saddle follows it); **the kit costs hearts** like parts,
priced from real list prices (`assets/parts-sources.toml`): long-sleeve thermal
jersey 130 ♥, aero jersey 210 ♥, skinsuit 430 ♥, winter tights 180 ♥, aero bib
shorts 250 ♥, tall socks 20 ♥, aero socks 34 ♥, carbon race shoes 400 ♥, aero
overshoes 70 ♥, gel mitts 30 ♥, full-finger gloves 60 ♥, winter gloves 108 ♥,
light helmet 320 ♥, aero road helmet 268 ♥, time-trial helmet 500 ♥, cotton cap
30 ♥, seven pairs of cycling sunglasses 40 – 196 ♥ (looks only; lens and frame
colour are free, `character --glasses-frame #RRGGBB`) – and everyone starts
with a free base kit. Kit gives a **slight** benefit (spec 4C): aero items (TT
and aero helmets, skinsuit, aero jersey and bibs, overshoes, aero socks) a
little less drag, light helmets and race shoes their weight (race shoes also a
tiny efficiency step); comfort items nothing. A TT helmet and a skinsuit are
about +0.5 % on the flat; bike and kit share the same caps and count only in
*Open*. Buying, wearing, taking off and selling work as for parts
(`workshop.buy helmet.tt.top`, `workshop.unequip helmet`, `workshop.sell
ITEM`). *On the bike*, below the list of the clothes, puts the rider on the bike on the stand, pedalling
slowly; Back stands them up again. Others see your look: the character and the
kit go to the server when the workshop closes and to everyone once per change.

**The kit's design (Phase 8 T6)** is on the pages *Jersey*, *Shorts*,
*Gloves*, *Socks*, *Shoes* and *Helmet & cap* – **all free**. A colour or
design shows under the pointer or marker and is put on by a press; a value is
stepped with − / + or ← / → and kept once it rests. The race number is typed
(digits, Backspace, Delete for none), pressed on the keys that a click or tap
on it opens, or run through with ← / → held. The jersey: the pattern (our
own: plain, chest band, sash, stripes, chevrons, gradient), the first, second
(*auto*: white on dark jerseys, black on light ones) and an optional third
colour, a
race number 1–999 (a paper bib on the back, paper plates on both hips that
stay readable while pedalling)
and the pattern on the helmet (the shell in the jersey colours with a centre
stripe); the shorts get side panels in the jersey colours. The kit: the
colours of shorts, socks, shoes and gloves (*standard*: the kit's own), the
helmet colour, gloss or matte helmet and shoes. The same from the console:
`kit.design --pattern stripes --jersey #E53935 --second #F2F2EE --third
#1E1E22 --number 42 --helmet-pattern on --shorts #1E1E22 --helmet-finish
matte` (no options: the current design). Saved in the rider profile
(`riders.toml`), sent to the others like the character, once per change.
The
kit's colours are kept with the garage in `workshop.toml`, also for the
default rider without a rider profile. They are looks only and never
change the physics.
Anonymous riders of the browser app keep the plain default kit.

**Materials on riders and bikes (Phase 8 T6).** The near models are drawn
with real materials (`ocw-render::gear`, `gear.wesl`): painted frames and
bare carbon under a clear coat (`workshop.paint carbon`: near-black, the
twill weave in the highlights), carbon rims, cockpits and cranks, spun
cassettes, chainrings, hubs and rotors with anisotropic highlights, brushed
fork stanchions, posts, rails and spokes (along the tube), rubber tyres with a file tread, bar tape, the saddle
leather, jersey knit with mesh side panels, lycra shorts and skinsuits,
padded gloves, gloss or matte plastics. Knit, carbon and leather use the
library's CC0 textures (triplanar), everything else is procedural (own
work); without the library all of it is procedural. The detail fades with
the pixel size, and beyond 40 m the far model keeps plain colours (the
jersey in its pattern's dominant colour). `OCW_GEAR=off` draws the old plain
materials (for comparisons); 30 riders near cost about 0.1–0.4 ms per frame
more on marge's GPU.

### The World menu: changing the world without restarting

*World* (spec §3.2.1, *World menu*) has *Change world*, *Routes*, *Time* (the
time machine), *Weather* and *Traffic* (spec 3.4.2 Q1); *About this world* is
the first row of *Change world*.

*Change world* lists the world packages found – the cache, the package given
with `--world` and the packages next to it (the kiosk installs several in
`/var/tmp/ocw/`), the `.ocwpkg` files next to the app, in `data/` and
`data/pilot/` – with their size and, when not verified, "unsigned" or
"untrusted"; neighbouring packages show as one world with parts, broken files
are listed with the reason (`world list` shows it). Then the test routes
(Hills, Loop). A world's page rides its default (its first route, else a free
ride – as `--world` alone), a free ride (random, or *from here*), one of its
routes or a free ride in one of its parts. The switch runs while the app keeps
running: the ride so far is saved (FIT, Strava sync), the new one is loaded in
the background (the HUD shows "Loading …"), then a new session starts.
Bluetooth trainers, sensors and gamepads stay connected, the trainer mode
stays, a video recording goes on; a running event ends. Every switch asks
first (*Change the ride?*). After a switch, R restarts the current ride in the
app.

*Change world → About this world* shows the package (id, version, build date, signature),
the area and the elevation range, the time zone with today's sunrise, sunset
and twilight times at your position, the data sources with their full credit
notices, and the routes with their length and climbing. *Weather* is the
weather machine (see [Weather](#weather) below).

In a shared ride (`--server`) only the host changes the world: the menu asks
the server, which checks it, loads the package from its own installed
packages (`ocw-server --world-control host|anyone|nobody`) and moves everyone
to it; every client loads the same package (it must be installed there too)
and joins again. The same from the console:

```text
world list                                        # numbered
world info
world switch 2                                    # or an id, name or path
world switch europe/blackforest
ride.switch --route loop
ride.switch --world europe/example@3              # free ride, random start
ride.switch --world /var/tmp/ocw/example.ocwpkg --free-ride --start 1200,-300
ride.switch --world example.ocwpkg --route "Valley loop"
ride.switch --world example.ocwpkg --route-gpx tour.gpx
ride.import-gpx ~/Downloads/tour.gpx --ride       # needs a loaded package
```

`ride.import-gpx` matches the GPX file onto the loaded package's roads (the
same matcher as `--route-gpx`), prints the report and saves the route in
`~/OCW/Routes/`, where *Navi → Routes* lists it for that
package. *Navi → GPX import* offers the `.gpx` files from
`~/OCW/Routes/` and the downloads folder. Not with `--server`
(the server chooses the course; its host can switch the world).

**Which routes the game lists** (spec 16H Q19): *Navi → Routes* – and
*Routes* on the page of the world you ride – lists the package's own routes
first, then your own, marked **yours** (e.g. "Ada's loop: 12.4 km, yours"),
sorted by name. Yours are the route files in two folders:

- `routes/` **next to the package file** (`<package folder>/routes/*.ocwroute`,
  e.g. `data/pilot/routes/` for `data/pilot/liechtenstein.ocwpkg`): where OCW
  Studio's *Save route* writes (see *Routes in OCW Studio* below);
- **`~/OCW/Routes/`** (see
  [Where OCW keeps its files](#where-ocw-keeps-its-files)): your GPX imports
  (`*.ocw-graph-route`) and the studio's routes when the package folder is
  not writable (`*.ocwroute`).

A route file names the package it was made for, so a route of another world
– e.g. of a sibling package in the same folder – is not listed with this
one (a file without a package name fits any). A file that cannot be read, is
not a route, or no longer fits the package's roads (after a rebuild) is not
offered: it shows as a note at the end of the list ("torn.ocwroute: skipped:
not a route") and in the log. The list is read again each time the menu
opens, so a route just saved in the studio is there at the next Esc. The
**browser app** lists only the package's own routes: it streams the package
from a server and reads no folders on your computer.

In manual steering, the keys ramp the lean and it stays when released (press
the other way to straighten up); the stick sets the lean directly, centred is
upright. The road's bends have to be steered, see spec §5.2.1.

#### Sharing a world you edited (your own key)

A world you built or edited yourself is signed with **your own key** and can
be shared (spec §4.7 *User keys*). Others see it as *unofficial* with your
name – the name is only what your key claims; the **fingerprint** is what
identifies it.

```bash
world-builder keys init-user --name "Ada Rider"     # once: prints your fingerprint
world-builder sign my-alps.ocwpkg --key ~/.config/ocw/keys/user.key
world-builder keys fingerprint my-alps.ocwpkg        # the fingerprint it carries
```

**OCW Studio does this for you:** the first *Build package* asks "Your name
for signing worlds", makes the key in the same folder (`~/.config/ocw/keys`,
`$OCW_KEY_DIR`; the secret files readable only by you), adds it to this
computer's trusted keys and signs `patched/<name>.ocwpkg` with it – its patch
and build recipe recorded in the signed manifest. Later builds reuse the key
(`studio sign` shows it); an existing key is never replaced – a key file that
cannot be read stops the build with a message instead of making a new one.

Send `my-alps.ocwpkg` and `my-alps.ocwpkg.manifest.json`. When someone opens
it (World → Change world, `--world`, a link in the browser), a dialog shows
the world, "signed by 'Ada Rider' (unverified name)" and the full fingerprint
(16 groups of four hex digits). **Compare it with the owner digit by digit,
in person or over a channel you trust** (a call, a message you know is
theirs), then choose *Trust this key* (remembered), *Load once* (until the app
quits) or *Cancel* (focused). Packages whose signature or files do not match
are refused outright – no dialog.

Trusted keys are listed in *Settings → Account → Trusted world keys* (remove
one there) and in the console: `world trust list`, `world trust add
KEY|FILE` (a `.pub.json`, a package or 64 hex digits), `world trust remove
FINGERPRINT`. The desktop keeps them in `~/OCW/config/trusted-keys.json`
(`$OCW_TRUSTED_KEYS`), the browser in its `localStorage`. In a shared ride the
server needs the key too (`ocw-server --trust-key FILE`); a rider who does not
trust it leaves the ride when the host switches to that world.

#### Editing a world: world patches

World edits are **patches on the sources**, not edits of the built package
(spec §14 Phase 16 16C): a TOML file `<package>.ocwpatch` that `world-builder`
applies after reading OSM and before meshing, so the edit survives a rebuild
from a newer extract. Operations so far: road attributes (`surface`,
`width_m`, `class`, `oneway`, `bike = "closed"`, `name`), `remove_road`, and
road height control points (`height_point`, `move_height_point`,
`remove_height_point`), keyed to OSM ways / nodes, stable edge ids or
`at = [lat, lon]`; the format and an example are in the spec. Real map errors
belong in OpenStreetMap itself.

```bash
world-builder graph --probe X,Z                # roads near a point: way and edge ids
world-builder package --id europe/liechtenstein --patch my.ocwpatch --out my.ocwpkg
world-builder patch check --world my.ocwpkg my.ocwpatch [--pbf extract.osm.pbf]
```

Both list every operation as `ok`, `MISSING` (its target is gone – reported,
never silently dropped; `patch check` exits 1) or unchecked. **Our official
builds** (`scripts/build-{liechtenstein,blackforest,tenerife}.sh`) add
`--strict-patch`: a `MISSING` operation fails the build before the package is
written, with the list of lost targets, so the patch gets fixed (spec 16H Q7);
your own builds (without it, as OCW Studio runs them) only warn.

**A road closed for bikes** (`bike = "closed"`, spec 16H Q6) stays drawn and
rideable – a warning: the package gets a round "no bicycles" sign at each end
of it, beside the carriageway and facing the rider who comes onto the road.
Patches made before (when it took the road out of the network) keep working;
their roads come back on the next build, with the signs.

**Saved camera views** travel in the patch file (an optional `[[view]]`
section with `name`, `pos`, `yaw`, `pitch`; spec 16H Q13); builds and older
readers ignore it. Sign the result
with your own key as above.

**Place names on the studio's 2D map:** packages with the section `PLCE`
(`world-builder places` adds it to an older package) show their cities,
towns, villages and smaller places, larger and bolder by rank; when the map
gets crowded the smaller places are hidden first and come back as you zoom
in (`studio map X Z M_PER_PX` sets the map's centre and zoom).
Packages with the section `LMRK` (also added by `world-builder places`)
name the peaks and mountain passes too, on the studio's map and on the
game's navigation map ("▲ Teide 3715 m", ")( Col del Teide 2294 m"), and
the ride photographer prefers views with a peak or from a viewpoint.

**In OCW Studio** (`ocw-studio --world my.ocwpkg`, World workspace) the patch
is the document you edit, with undo / redo (Ctrl + Z / Ctrl + Shift + Z) and
autosave:

1. **Click a road** in the 3D view or on the 2D map: the *Road* panel shows
   the package's surface, width, class, one-way, bike access and name next to
   the patch's changes. Each change is one command (a combo box, the width,
   *closed for bikes (warning signs)*, the name; `x` takes a change out again); *Remove
   road* / *Restore road*. **Edits act on the whole OSM way by default**
   (spec 16H Q18): the clicked road's whole way – often several stretches
   between junctions – is highlighted on the map and in 3D, and the edit
   changes the way's OSM tags, so rideability and the road's look follow
   and the edit still finds its road after a rebuild from newer OSM data.
   *This edge only* (or `studio road scope edge`) is the switch for the one
   stretch between two junctions; `studio road scope way` switches back.
   Patches with edge edits keep working: selecting such an operation edits
   its edge, and an edge's own edit applies over its way's (the panel says
   so).
2. **Height points:** *Place height point*, then click the road where it
   goes (it snaps to the selected road and starts at the road's height); in
   its panel set the *Height* or *Raise* and the radius along the road,
   *Move* (then click the new spot) or *Remove*. A click on a point selects it.
3. **The patch's operations** are listed under *World patch*, each with what
   the preview found (`ok`, `MISSING` when its target is not in the package,
   `?`); a click selects its road or point, `x` deletes it. Changed roads are
   tinted orange (also those closed for bikes), removed ones red and struck through, height
   points drawn with their radius, and the road profile they make in yellow
   (the package's tiles are not re-meshed in the studio yet).
4. **File → Save patch** (Ctrl + S) writes `my.ocwpatch` next to the package
   (*Save patch as…* elsewhere). *Open patch…* loads another one – a patch
   made for another package is refused. **The saved camera views are saved in
   the patch file** (spec 16H Q13): views kept only in the autosave move into
   the file on its next save, and a patch opened with views the studio does
   not have offers them in the *Views* panel (*Add the patch's views* / *No
   thanks*; `studio view take | skip`).
   **When you open a package with a patch next to it** (`<name>.ocwpatch`,
   or a stack `<name>.020-bridge.ocwpatch`, `<name>.2.ocwpatch`, …), the
   studio **asks first** (spec 16H Q16), in the same dialog style as the
   trust dialog and after it when the package's key is unknown: "This
   world has a patch: N changes (by …, date)", the files, whether the
   package was built with it (its manifest records it). **Load it** is
   focused (Enter: your earlier work as the document's start); **Open
   without it** (or Esc / B) shows the package as built – a later *Save
   patch* to the default file then keeps the patch that was there as
   `<name>.ocwpatch.bak`. The answer is not remembered: every open asks.
   A stack is loaded as one patch in order and saved with *Save patch as*.
   Console: `studio patch load | skip`; scripts: `ocw-studio --patch
   load|skip|ask` (default `ask`).
5. **File → Build package…** writes the result to `patched/<name>.ocwpkg`
   (the original package is not touched) on your computer (`world-builder`
   next to `ocw-studio`, on the `PATH` or in `OCW_WORLD_BUILDER`) and shows
   its output and the per-operation report. **Official packages ship a
   build recipe** `<name>.recipe.toml` (spec 16H Q17; its SHA-256 is in the
   manifest): the steps of the official build – package, routes,
   calibration, forest and vegetation – with their arguments and the
   sources each needs (OSM extract, polygon, SRTM tiles, DTM folder,
   imagery, forest and crop maps, by name, files with size and SHA-256,
   each with the script that downloads it). When the studio finds all of
   them – next to the package, in the dialog's *Source folder*, or in
   `data/<region>/` – it runs the **whole chain** with your patch (a
   source file that differs from the official one is a warning: a newer
   download). Otherwise it runs the **basic step** (`world-builder package
   … --patch`: the recipe's package step, or the sources next to the
   package / typed in the dialog) and says which sources are missing and
   which steps are left out. Packages without a recipe (older ones) get the
   basic step, as before; a recipe edited after the build is not used.
   `world-builder recipe show --world PKG` prints a package's recipe.
   **The result is signed with your own key** (see *Sharing a world you
   edited* above): the first build asks for your name in a small dialog and
   makes the key; the game then lists the world as *unofficial, 'your
   name'*, and another computer asks with the trust dialog. **A change whose
   road is gone** in the OSM data used (`MISSING`) is a red warning in the
   dialog; the package is still built without it (spec 16H Q7).

The same from the console: `studio select X Z | latlon LAT LON`, `studio road
surface gravel | width 4 | name Alter Weg | remove | focus`, `studio point add
| raise 3 | radius 60 | move X Z | remove`, `studio patch list | save [PATH] |
open PATH | load | skip | build [OUT]`, `studio road scope way|edge`, `studio
sign | sign name NAME | sign cancel`, `studio view take | skip`. **N** over
the 3D view shows or hides the 2D map (Z, the game's map zoom, does nothing
in the studio).

**Routes in OCW Studio** (`ocw-studio --world my.ocwpkg --workspace routes`):
click the map to add via-points, drag the route onto other roads, or
*Import* a GPX, TCX, GeoJSON or FIT file (matched onto the package's roads).
A file with several track segments lists them first – number and colour on
the map, length, start and end with the nearest place – and you import one
of them or *All joined*. The built-in planner uses the package's measured
road surfaces, so the road bike profile rides round a gravel or dirt
stretch where there is another way. Under the figures, *Expected time at
200 W* gives the riding time at the power you set, with the game's physics
for your active rider (weight and bike from the game's `ocw.toml`). The same
from the console: `studio route import PATH`, `studio route import part
N|all|cancel`, `studio route power W`, `studio route info`.

*Save route* writes the route as a graph route next to the package:
`<package folder>/routes/<name>.ocwroute` (the name in lower case, `-`
between the words: "Ada's loop" → `routes/ada-s-loop.ocwroute`). When that
folder is not writable (an installed package, a read-only disk), it saves to
`~/OCW/Routes/` instead, and the status line says where and
why ("route saved as ~/OCW/Routes/ada-s-loop.ocwroute (the
package folder is not writable: …)"); a route of another package with the
same name there is kept, the new one gets the package's name in front. Saving
again writes to the same file. *Test ride* saves and starts the game on the
route; the game also lists it under *Navi → Routes*, marked *yours* (see
[Which routes the game lists](#the-world-menu-changing-the-world-without-restarting)).
*Export* writes any other path and format (GPX, TCX, FIT, GeoJSON or
`.ocwroute`); the game lists only what is in the two folders. The same from
the console: `studio route save [PATH]`.

#### Route planning with BRouter

The built-in planner plans on the package's own roads, offline. Under
*Planner* you can pick **BRouter** instead, a route-planning server
(open source, MIT): enter its address under *Server* (there is none by
default – your own, a friend's, or a public one within its terms;
`ocw-studio --brouter-url URL` sets it too) and its profile (trekking,
fastbike, …). BRouter's answer is matched onto the package's roads; parts
that do not fit are marked as problem sections.

**Your via-points leave this computer.** Planning with BRouter sends the
route's via-points – the places you want to pass – to that server. So the
first *Plan with BRouter* for a server asks first: tick *Send the
via-points to SERVER to plan (they leave this computer)* and press *Plan
with BRouter*, or press *Don't send*. The answer is **remembered per
server** (its scheme, host and port: `http://localhost:17777` and
`http://localhost:17777/brouter` are the same server,
`https://localhost:17777` is another) in OCW Studio's planner settings,
`~/OCW/Studio/planner.json` (`route.planner.brouter_consent`;
Windows `%APPDATA%\ocw\studio\`, macOS `~/Library/Application
Support/ocw/studio/`; `OCW_CONFIG_DIR` moves it), so you are asked once per
server. A changed server is asked about again. A *Don't send* is remembered
only if you also tick *Remember "don't send" for SERVER*; otherwise it
holds until you close the studio and the next session asks again. The tick
box stays in the Routes panel: untick it to stop sending.

**To forget an answer:** press *Forget* next to the server field (the
current server), or open *Remembered answers* in the panel and press
*Forget* next to any server; or use the console:

```text
studio planner forget            # the current server's answer
studio planner forget http://localhost:17777
studio planner forget all        # every server's
studio planner info              # the planner, the server and the remembered answers
```

The same from the console: `studio route planner brouter`, `studio route
brouter url URL`, `studio route brouter profile P`, `studio route brouter
ok` (send, remembered), `studio route brouter no [remember]`, `studio route
brouter ask` (the question), `studio route brouter plan`.

## Connecting a gamepad

Any controller that the operating system sees as a gamepad works (Xbox,
PlayStation, Switch Pro, 8BitDo, generic USB pads); the app reads it through
Bevy's gamepad support (gilrs) and picks it up while running, no restart needed.
More than one pad: the stick with the largest deflection steers, any pad's
buttons count.

**Linux**

1. Connect it:
   - USB: plug it in.
   - Bluetooth: put the pad in pairing mode, then
     ```bash
     bluetoothctl
     scan on            # wait for the pad's address (XX:XX:…)
     pair XX:XX:XX:XX:XX:XX
     trust XX:XX:XX:XX:XX:XX
     connect XX:XX:XX:XX:XX:XX
     scan off
     ```
     (or use the desktop's Bluetooth settings). PlayStation pads work with the
     kernel's `hid-playstation` driver; Xbox pads over Bluetooth may need the
     `xpadneo` driver.
2. Check that Linux sees it: `ls /dev/input/by-id/ | grep -i joystick`, or
   `evtest` (pick the pad, move the stick).
3. Permissions: the app reads `/dev/input/event*`. On a normal desktop login
   this is allowed for the logged-in user (systemd-logind `uaccess`). For other
   sessions (SSH, kiosk users, some window managers) add the user to the
   `input` group and log in again: `sudo usermod -aG input $USER`. The log line
   `gilrs … Failed to open "/dev/input/eventN"` means this permission is missing
   (harmless when no pad is used).
4. Unusual pads with wrong buttons: give an SDL mapping (generate one with
   SDL's `controllermap` tool or [SDL_GameControllerDB](https://github.com/mdqinc/SDL_GameControllerDB))
   in the environment: `SDL_GAMECONTROLLERCONFIG="<mapping line>" ocw-desktop`.
5. Steam: with Steam running and "Steam Input" enabled for the pad, Steam may
   take it over; turn Steam Input off for that controller, or close Steam.

**Windows:** connect it (USB, Bluetooth in *Settings → Bluetooth & devices*, or
the Xbox wireless adapter); it appears in *Game controllers* (`joy.cpl`).

**macOS:** pair it in *System Settings → Bluetooth* (or plug it in); it appears
under *Game Controllers* in System Settings.

Then start the app: the left stick steers, the triggers ride and stop (see
[Controls](#controls)).

## Riding in VR (preview)

**Try it in the headset: <https://ocw.newk.it/ride/xr/>** (mirror: <https://newkit.github.io/OCW/xr/>) – open it in the Meta Quest browser and press *Enter VR* (the WebXR test build; details below).

OCW rides in a VR headset two ways – **PC VR** in the desktop app (OpenXR,
spec 14 Phase 11) and **WebXR** in the headset's own browser (spec 14
Phase 14, 14I; see [VR in the headset's browser](#vr-in-the-headsets-browser-webxr-the-first-headset-run)).
Both draw the same bike computer on the bar and read the Touch controllers
through the same mapping (`ocw_xr`, `ocw_render::vr`):

| | **PC VR** (desktop app) | **WebXR** (browser app) |
|---|---|---|
| Headset | any OpenXR headset on the PC: the Quest over Meta Quest Link (Windows), SteamVR / ALVR or Monado (Linux) | the Meta Quest browser (Quest 1 first) |
| Who renders | the PC's GPU, both eyes at the headset's rate (72 Hz on the Quest 1) | the headset itself (WebGL 2) |
| Start | `ocw-desktop --vr` (a `--features vr` build) or *Settings → Display → HUD → VR headset* | *Enter VR* on `ocw.newk.it/ride/xr/` |
| Without a headset | `ocw-desktop --vr-sim` (both eyes on the monitor) | `make test-web-xr` (an emulated Quest 1) |
| Ride information | the bike computer on the out-front mount (no flat HUD in the eyes), size and tilt: `vr computer size 275`, `vr computer tilt -10` – the same in both | the same |
| Right stick | rides: forward faster, back stop, left / right steer and pick the junction exit | the same |
| Left stick | moves through the menu while it is open | sideways = the junction exits, its press = the menu (the Quest's left menu button belongs to the system) |
| Left grip, a short press | the bike computer's next screen (as **N** does for the navi) | the same |
| Recentre | both grips held, `C`, `vr recentre` | both grips held, the headset's own recentre |
| Quality `auto` | `vr` (shadows, view and trees for two eyes at 72 Hz) | `quest1` on a Quest 1 |
| The monitor | a mirror: one eye, both, or the chase camera (`vr mirror`) | – (the page shows *Exit VR*) |
| The trainer | the PC's own (Bluetooth) | the desktop's, over the sensor bridge |

### PC VR in the desktop app

The first VR step (spec 14 Phase 11, X1): the headset is a **viewing device
of the desktop app** – you see the ride in stereo from the saddle, with head
tracking; you still ride with the trainer, the keyboard and the gamepad – the
Touch controllers work as one more gamepad (no VR menus yet). All ride
information is on a bike computer on the handlebar. The monitor keeps a mirror. VR needs the app
**built with VR** (`--features vr`) and an **OpenXR runtime** with a headset;
without them the app runs as always and says why at the top of the screen.

**Windows with an Oculus / Meta Quest over Oculus Link** (the development
headset is a Quest 1):

1. Install the **Meta Quest Link** app (the former "Oculus" PC app – the same
   software as for the Rift) and sign in; connect the Quest with a USB 3 cable
   (or Air Link) and allow Link in the headset.
2. In the Link app: *Settings → General → OpenXR Runtime → Set Meta Quest Link
   as active*. (If SteamVR was the active OpenXR runtime, this switches it.)
3. Build OCW with VR (on the Windows machine, from the repository):
   ```powershell
   cargo build --release -p ocw-desktop --features vr
   ```
4. Put `openxr_loader.dll` (the official Khronos OpenXR loader 1.1.65,
   Apache-2.0) next to `ocw-desktop.exe` – the Link app has the runtime, apps
   bring the loader. The Windows release zip carries it (with
   `openxr_loader.LICENSE.txt`); for your own build,
   `scripts/fetch-openxr-loader.sh target/release` fetches it from the
   [OpenXR-SDK-Source release](https://github.com/KhronosGroup/OpenXR-SDK-Source/releases/tag/release-1.1.65)
   and checks its SHA-256.
5. Start the ride with the headset:
   ```powershell
   target\release\ocw-desktop.exe --vr
   ```
   or turn on *Settings → Display → HUD → VR headset → VR headset (next start)*
   (`vr.enabled`). The app runs at the headset's rate (72 Hz on the Quest 1).

**Linux** (second runtime, Q2): install the OpenXR loader (`libopenxr-loader1`)
and a runtime – SteamVR with ALVR for a Quest, or Monado – and set it active
(`~/.config/openxr/1/active_runtime.json`, or `XR_RUNTIME_JSON=…`), then
`ocw-desktop --vr` from a `--features vr` build.

**Which runtime: `vr.runtime`** (*Settings → Display → HUD → VR headset → VR
runtime (next start)*, or `--vr-runtime` for one run): `system` (the
default: the runtime set active on the computer), `wivrn` (WiVRn: its
Flatpak for your user, the system's Flatpak, or a distro install in
`/usr/share/openxr/1/`), `monado` (Monado's `openxr_monado.json` in
`/usr/share`, `/usr/local/share` or `~/.local/share`) – both Linux only –
or the path of a runtime manifest (`openxr_*.json`, any system). The app
sets it for its own process only (`XR_RUNTIME_JSON`), never as the
system's active runtime; an `XR_RUNTIME_JSON` in the environment wins. If
the runtime is not installed, the app says where it looked and how to
install it (`make deps-vr-wivrn`) and runs without VR.

**Linux to a Meta Quest: WiVRn** (Meta Quest Link is Windows-only). WiVRn
is an open-source OpenXR runtime that encodes the frames on the PC's GPU
(Vulkan Video or VAAPI on AMD) and streams them to the WiVRn app on the
headset, over Wi-Fi or a USB cable. Once:

1. **On the Quest:** install **WiVRn** from the Meta Horizon store (free) –
   the store's app and the PC's server must be the same release (both 26.11
   in December 2026); for USB also turn on developer mode and USB debugging.
2. **On the PC:** `make deps-vr-wivrn` (the server as the Flatpak
   `io.github.wivrn.wivrn` for your user – no root – plus `make deps-vr-linux`
   for the OpenXR loader if it is missing). The PC needs `avahi-daemon`
   running and, behind a firewall, 5353/udp and 9757/tcp+udp open.

To ride, in the PC's desktop session (or over ssh: the monitor's mirror
then goes to Xvfb, the headset still gets every frame):

```bash
scripts/vr-wivrn.sh run            # extra arguments go to ocw-desktop, e.g. run --world data/pilot/...
```

or, with the WiVRn server already running (`scripts/vr-wivrn.sh start`),
start the app yourself: `ocw-desktop --vr --vr-runtime wivrn` – or set
`vr.runtime = wivrn` once and turn on *VR headset (next start)*: a plain
`ocw-desktop --vr` then finds WiVRn without the script.

It starts the WiVRn server (never as the system's active OpenXR runtime –
the app gets it by `XR_RUNTIME_JSON`, so Monado and SteamVR stay as they
are), links a Quest on USB (`adb reverse tcp:9757`, starts the headset app),
waits for the headset, then starts `ocw-desktop --vr` from a
`--features vr` release build, and stops the server when the ride ends.
**Wi-Fi:** put on the Quest, open WiVRn, pick this PC in its list (same
network). **The first time** the headset asks for the PIN the command
prints. `scripts/vr-wivrn.sh status` shows the server, the headset, mDNS and
USB; `start` / `stop` run the server alone; `make test-vr-wivrn` checks the
install without a headset. `OCW_VR_FRESH=DIR scripts/vr-wivrn.sh run` gives the
app fresh config and data dirs under DIR (WiVRn keeps the account's own).

**In VR:** `C` – or both grips of the Touch controllers held for a moment –
recentres (look straight ahead: that is now the rider's eye on the bike; it
also recentres by itself after the head stayed half a metre away for 5 s).
Look down at the **bike computer** on the out-front mount ahead of the bar:
it has the **navi's screens** – Map, Ride, Climb, Totals, Status and your own
ones, with the fields, the order and the automatic switching of *Settings →
Display → HUD → Navi screens* – with the clock, the next turn, speed and power
always there and the messages over the bottom. It is the same device as the
navi on the screen, which has the clock and the gradient's lights at its top
too. **A short press of the left
grip shows the next screen**, after the last one only speed, power and the
elevation profile, then the first again. *Settings → Display → HUD → VR
headset → Bike computer size / tilt* (`vr computer size 275`, `vr computer
tilt -10`; `vr computer` also says how often the screen was drawn: only when
something on it changes). The **Touch controllers**:
the **right stick rides** – forward faster, back stop, left / right steer and
choose the exit at junctions; the **left stick moves through the menu** (☰
opens it; the stick's click or A confirms, B goes back); A autodrive, B U-turn,
X wild mode, Y back to the route; the triggers are still faster / stop; both
grips held recentre. The bike computer shows this for 5 s when the headset
starts showing the ride. The view keeps the horizon
level in corners and on climbs. The console's `vr status` shows the session,
the headset, the IPD and the frame times (time per frame against the
headset's 13.9 ms at 72 Hz, the latency, missed frames); `vr mirror eye|both|chase`
sets what the monitor shows (one eye, both eyes, or the chase camera for
spectators – it costs a third view); `vr reconnect` after the runtime went
away. The quality preset `vr` (`quality vr`, picked by `auto` in VR) trims
shadows, view distance and trees for the headset's frame rate.

**The log in the headset:** **hold the right stick's click** for half a
second to open the app's log on a panel ahead of you, and again to close it
(also *Settings → Display → HUD → VR headset → VR log*, or `vr.log`). The
**left stick** up and down scrolls; errors are red, warnings amber, and the
frame profile's `prof` lines are there too (`--frame-profile`). The same
panel as in the browser's VR.

**Frame rate and stability:** the eyes are drawn at 90 % of the headset
panel's size by default (`--vr-render-scale 1` for the full panel on a
faster GPU), without MSAA; a large or full-screen mirror window costs the
headset frames on a laptop whose monitor hangs on the other GPU (the VR
kiosk uses a 960 × 540 window);
in the headset the render distance holds still. *Quit* in the headset's
menu quits the app. `scripts/vr-soak.ps1 -Minutes 30` (on the Windows VR
machine, through `scripts/remote.sh … run`) rides in the headset for that
long, logs `vr status` every 30 s (frame times, missed frames, frames shown /
empty / failed), takes left-eye screenshots and checks a clean exit.

**Without a headset:** `ocw-desktop --vr-sim` renders both eyes from a
simulated head that looks around, side by side on the monitor, with the bike
computer – every build, no OpenXR needed (screenshots, tests). A screenshot in
a headset session (`--screenshot`) is the left eye; `--vr-look-down 45` (or
`vr look-down 45`) turns the view down to the bike computer for it.

## Riding modes

**At the start: the room** (spec 3.2.8). The desktop app opens in the
workshop, not in a ride: no world, no server, no recording. The camera flies
past the bikes and stops at the wall opposite them, with the list on the left
(any key, button, click or tap skips the flight). An option that names a ride
(`--server`, `--join`, `--world`, `--route`, `--workout`, the kiosk, …) or a
scripted run (`--screenshot`, `--cmd`, …) rides at once, as before.

- **Ride again** repeats the last ride: place or route, workout, alone or in
  that room of the public server (kept in `ocw.toml [start]`; on the console
  `ride.again [--alone]`). Before the first ride it is *First ride*, the
  built-in test route.
- **Where to ride**: the globe with the places, *Search places*, the worlds.
- **Open rooms**: *Ride on the public server* (the default server of every
  app, spec 11.5, 11.6 Q1; see
  [The public server](#the-public-server-the-default)), *Join with a link*
  (type or paste `ocw://HOST:PORT?cert=…`, or `HOST` on this machine, or pick
  one of the recent servers, kept in `ocw.toml [servers]`), *Host a ride*.
- **Planned rides**: not in the app yet.
- **Workshop**: the camera turns to your bike, the workshop's panel beside
  it; Back leads to the list.
- **Trainer & sensors**: while no trainer is chosen *Connect your trainer* is
  the first row instead. A ride without a trainer asks once: *Connect
  trainer* or *Ride with the test rider*. A ride waits for a trainer that is
  still connecting, or *Ride without it*.
- **More** (also Esc, B, right click): my rides, settings, account, quit.

A ride alone is with your local rider (Settings → Riders; name, weight,
height, FTP in `ocw.toml [riders]`) in **Training mode**: every bike and all
gear in the Workshop are free to ride, no hearts are earned or spent (Training
mode keeps its own garage). A **Campaign mode** – one old rusty city bike at
the start, the rest earned – is planned for later. *End ride* in the ride's
menu leads back to the room. The browser app has its own start page instead.

**Steering** (spec §5.2.1; HUD shows the mode and the surface)

- **Autodrive** (default, key A): the rider keeps to the riding line by itself
  and leans through the bends; ← / → (or the stick) move its line, as an
  offset from the riding line. **The riding line** (spec 5.2.1, as the user
  decided on 2026-11-28) is on the driving side: on a two-lane road the
  middle of the right lane (7 m road: 1.75 m right of the centre; on wide
  roads the kerb lane, never the overtaking lane), on smaller roads a bit
  right of the centre (4 m lane: 0.6 m), on one-way streets the right lane
  or right of the centre, on two-way cycle paths the right half, on
  one-way ones the middle. It eases over ~30 m where the road changes, and
  bots, the start formation and group rides use it too; overtaking goes on
  the left and back. In a left-hand traffic world (UK, Japan; from the
  world's time zone) everything mirrors; all current worlds drive on the
  right.
- **Manual** (autodrive off): ← / → lean the rider into a curve; the lean stays
  until you straighten up with the other key. Nobody steers the road's bends
  for you: miss one and the rider drifts to the edge, where it scrapes along
  and slows down.
- **Wild** (W or the pad's West button) gives you manual steering and
  suspends the route. The navi keeps the map and your position. The pink
  route, turn arrows, elevation profile, distance to go, laps and off-route
  messages disappear. Your course stays available when you leave Wild.
  Other riders keep their own guidance.
  - Steer with ← / →. You can turn around on a road network, ride across a
    descent or leave the road on worlds with terrain. Riding back onto a
    road keeps Wild active.
  - Press W on a road to resume guidance with manual steering. A brings
    you back to the road with autodrive. On terrain, J puts you on the
    nearest road and leaves Wild. Once guidance resumes, J can guide you
    back to the course.
  - Races, time trials and group rides start with Wild off. To allow it,
    the host must enable *Allow wild mode* under *Organiser rules* when
    creating the event, or pass `--allow-wild on`. This also covers the
    start pen and countdown.

**Traffic** (spec 14 Phase 18; *World → Traffic*, console `traffic`): the
switches are built, the vehicles come in the next steps. *Traffic* turns
everything off; *Road traffic* (off, light, normal, busy, lunatic – drivers
who speed and overtake in stupid places) and *Driver manners* (polite, mostly
polite, some realism) are the ride's: solo yours, in a shared ride the
host's (`ocw-server --traffic-control host|anyone|nobody`), in an event the
organiser's (none unless the organiser asks, races included); a guest sees
them dimmed with who decides. Road traffic is in the desktop app only;
*Aircraft* (off, simulated, live) and *UFOs* (off, rare, often) are yours, in
both apps; *Sound and live data* has the sounds, *Aircraft: live* and
*Live traffic data*. **Live traffic data** (spec 14 Phase 18, 18K; desktop
only) lays the live road events of the world's source over the simulated
traffic: on Tenerife the closures, roadworks and reported jams of the
Spanish traffic authority's DATEX II feed (DGT, CC BY, "Fuente: DGT" in the
HUD while they apply) – the game server fetches it every two minutes while
you ride with it on (the host decides in a shared ride), closed roads get no
cars (you may still ride them; "Road closed ahead: TF-82 in 400 m"),
roadworks and jams slow the cars down to their queue. Worlds without a
source show the row dimmed ("no live data for this world yet"); when the feed
does not answer the traffic follows the statistics again and the row says so.
`OCW_LIVE_ROAD_OFFLINE=1` turns fetching off, `OCW_LIVE_ROAD_FILE=FEED.xml`
uses a recorded feed. **Aircraft: live** (spec 14 Phase 18, 18J)
shows the real aircraft around you: the game server (the desktop's own one in
single player, the host's or the public server in a shared ride) asks
[adsb.lol](https://adsb.lol) for the aircraft within 65 km about once a
minute (after 100 minutes of riding about every 5 minutes – adsb.lol allows
500 requests a day per address), and the app draws them with the same models
and sounds, extrapolated between fetches; only their kind and position are
used, never a callsign or registration. "Aircraft data: adsb.lol (ODbL)"
stands in the lower left corner, above the elevation profile, while they are drawn. When the feed does not
answer – or in the browser on its own (adsb.lol cannot be fetched from a web
page) – the simulated sky is drawn and Settings says why. With the live
aircraft fly the simulated ones that ADS-B rarely shows: gliders, balloons
and small planes in circuits always, other small planes and helicopters
while the feed shows none of their kind within 30 km; the simulated
airliners stay out (`air` lists what is live and what is simulated).
`OCW_ADSB_LOL_KEY` gives the server an adsb.lol key,
`OCW_LIVE_AIR_OFFLINE=1` turns fetching off, `OCW_LIVE_AIR_FILE=ANSWER.json`
reads a recorded answer instead (the sky of the world clock; tests and
pictures). First start: aircraft on, road traffic and
UFOs off. `traffic` shows what the ride has; `traffic road busy`,
`traffic manners mostly_polite`, `traffic ufo rare` change it for this
session (`set traffic.road busy` saves it).

**Collisions** (spec §14 Phase 12, K1 / K2; `ride.collisions`, on by
default): riders are solid. Touching another rider from the side or the
back is a **soft bump** – both are pushed apart, the faster one slows, the
bikes wobble (a thud and a tyre squeak; in SIM mode a short resistance
pulse). A hard hit is a **crash**: 2.5 m/s closing speed rider against
rider, 3.5 m/s into a fallen bike, a front wheel touching the rear wheel
ahead (1 m/s, or leaning into it), head-on above 1.5 m/s, a rear-end at
speed. The rider falls as a **ragdoll** (the Avian physics engine), lies
2–8 s by the impact, then picks the bike up and rides on from standstill;
the HUD shows "Crash!" with the time left, other riders' crashes get a red
marker and a feed line. While down the trainer in SIM mode rides a flat road,
ERG keeps the workout's step running. A fallen bike is an obstacle for the
riders behind (chain crashes). **Autodrive and every bot avoid collisions**:
they pass slower riders on the left (on the right in left-hand traffic
regions; on narrow roads either side) and hold back at a 0.5 m wheel gap when
both sides are blocked; two autodrive riders never bring each other down.
**Manual steering gets no help** (optional: `ride.proximity_cue`). Group
rides are soft bumps only; races use the full model. Exempt: the time
trial's ghost, the countdown formation, unicorns, the Echo rider and a
client's first 2 s after joining. `ride.chaotic_bots on` lets bots make
mistakes. `dev.bump` / `dev.crash` stage one on the local server.

**Riding aids and the camera** (spec §14 Phase 12C / 12D; *Settings →
Controls → Bots and riding aids*). None of these aids ever steers for you:
- **The "last moment" warning** (`ride.hit_warning`, on): a flashing amber
  triangle with an arrow towards the hit, about a second before a
  predicted collision, and when the tyres start to slide on a wet road.
  It also works in free ride.
- **The proximity arrow** (`ride.proximity_cue`, off): a pale arrow on a
  ring around your rider points at anyone within 1 m beside you or 2 m in
  front or behind, with a soft bell.
- **Camera shake** (`display.camera_shake`, console `camera.shake on|off`;
  on, off in the kiosk's show mode): after a crash or a hard bump the
  chase camera shakes briefly. While you are down it orbits wider, turned
  to the side of the fall.

On a wet road, leaning harder than the grip allows makes the bike slide
out (see [Weather physics](#weather)).

**Who rides with you:** *Navi → Riders in this ride* lists the riders with
their gap or distance. A unicorn marks riders flying in unicorn mode, a
dot (▲ / ■) hurt riders or damaged bikes, and the status line has the
count. `ride.riders` prints the same in the console.

**World objects** (spec §14 Phase 12 K3): in **wild mode** trees,
buildings, walls, fences, hedges, guard rails, posts, pylons and barriers
off the road are solid – a hit at 3.5 m/s or more into one is a crash
("Crash! (tree)"), slower you stop or slide along it; kerbs are ridden
over. Bridge railings and tunnel walls bound wild riders on their road
(not riders on a road below a bridge). On the road nothing of the world is
solid: gates, bollards and barriers on a road never block it (Q7) and are
hidden unless `display.road_barriers on` (console `road_barriers on`);
steering into the road edge at more than 30° (wild mode switched off at an
angle) is a hit on a wall, below that it is the scrape. The objects come
from the package: the section `OBST` (OSM barriers and posts, the tree
cells), `BLDG`, `BRDG` and the graph's tunnels; `world-builder obstacles
--world PKG --pbf PBF... [--out NEW]` adds `OBST` to a built package
(`package` writes it too). Fences, walls, hedges, guard rails, posts and
pylons are drawn up to 350 m from the camera. `dev.tree` (wild mode on,
local server) puts you 8 m before the nearest tree off the road ahead.

**Damage** (spec §14 Phase 12 K4 / K5; `ride.damage`, **off** by default,
only with collisions on; the host or the organiser decides in shared rides
and events): every hit takes off the **rider's condition** (injury) and the
**bike's condition** – a soft bump 0–2 % (a shoulder rub nothing), a crash
5–25 % rider and 5–30 % bike by its energy and type (head-on and the world
hardest), a fallen bike or the road edge the bike only. The bike's damage
lands on its parts by the side of the impact: a **buckled wheel** (more
rolling resistance, it wobbles), a **puncture** (ride on slowly – ×4 rolling
resistance, at most 15 km/h – or stop, ↓, or `ride.repair`, for a 30 s
repair), the **drivetrain** (2–10 % efficiency; a broken chain stops you for
45 s), a bent **handlebar** (manual lean −20 %), the **frame** (below 10 %
bike condition the bike is broken: a spare bike after 60 s, in an event
without neutral service a DNF). Injury levels: *bruised* (no effect), *hurt*
(3–8 % less virtual power, longer down), *injured* (10–20 %), *badly
injured* (a 60 s medical stop, then at most 50 % power; DNF with the
organiser's rule). Only the **virtual** rider is affected – the trainer and
the hearts see your real power. Easy riding (below half of 2.5 W/kg) heals
1 % a minute. While damage is on, the HUD's **damage widget** (under the
bike computer) is **always shown** – also at 100 % before any hit; it hides
only with damage off (*Settings → Controls → Damage*) or the whole HUD off.
It shows a small rider and a side-view bicycle (wheels, tyres, frame, chain,
bar, saddle) with bars, the level words with an icon (● ▲ ◆ ■, never colour
alone), the damaged parts lit on the bike, labels ("rear wheel buckled",
"puncture: stop to repair") and after a hit the loss for 2 s ("−12 %
bike"); the results show a damage dot and the crashes per rider. The
avatars show it too: scuffs on the frame, a wobbling bent wheel, the chain
hanging off, dust and a torn kit. A FIT marker is written per crash.
**Damage carries over** (Q6): the bike's parts and your injury are kept in
the garage (`workshop.toml`) between rides; the injury heals over real time
(10 % an hour), the bike is repaired in the **workshop** for hearts:
`ceil(price × (1 − condition) × 0.3)` ♥ (the price paid for the part; a base
part is priced like the slot's cheapest paid part; a frame or wheel below
10 % is replaced at the full price) – on the part's page (a red mark in the
list shows the damage; *My bikes* has *Repair all*) or
`workshop.repair PART|all`; the *Rider* tab shows the injury and the time
to heal. Anonymous browser riders never keep damage. `dev.damage TARGET [PCT]`
stages damage on the local server, `workshop.damage PART PCT` in the garage.

**Free ride** (spec §2.2.1, §2.2.2): ride anywhere on the world package's road
network instead of a fixed route:

```bash
ocw-desktop --world data/pilot/liechtenstein.ocwpkg --free-ride [--start X,Z]
```

The package must contain the road graph (format 2, from `world-builder
package`). Before each junction an overlay shows the exits (arrows at their
real angles, street name, distance; dead end / unpaved / steep markers). Pick
one with Delete / Q (one exit to the left) or Page Down / E (one to the
right) – ← / → only steer –; the choice
turns green when it locks (20 m before the junction, earlier at speed).
Without a choice the rider takes the default exit (straightest, same road,
bigger road). At dead ends and the region border the rider turns round; U
turns round any time (in a loop as wide as the road, steered to the middle
first). Sharp turns slow the rider down automatically.

**Neighbouring packages** (spec §2.2.2): if a package for the region next
door is installed, the ride continues across the border instead of turning
round. Neighbours are found by their region box (in the manifest): the newest
version of every other package in the cache, and the packages in the same
directory as a `--world` path. Each is verified like the main package and
joined when at least one road crosses the border; the start-up log and
`worlds.info` list them (`--no-neighbours` rides the package alone). The road
graphs are joined at the start; a neighbour's terrain, buildings and trees are
loaded when you come within 3 km of it and dropped beyond 5 km (at most two
neighbours at a time). Packages built before the region section (`REGN`)
have no neighbours. To cut a region into neighbouring packages, build each
part with the same `--poly`, its own `--bbox` and one common `--origin` (a
`--bbox` part takes its road profiles and terrain from the roads up to about
1 km around it, so neighbouring parts meet without a step):

```bash
world-builder package --bbox 47.04,9.46,47.15,9.64 --origin 47.1595,9.5536 \
    --name "Liechtenstein Süd" --id test/li-south --out data/split/li-south.ocwpkg
world-builder package --bbox 47.15,9.46,47.28,9.64 --origin 47.1595,9.5536 \
    --name "Liechtenstein Nord" --id test/li-north --out data/split/li-north.ocwpkg
ocw-desktop --world data/split/li-south.ocwpkg --free-ride
```

**Route rides on the road graph** (spec §2.7, §2.2.1): ride a route of the
package, or import a GPX file and ride it:

```bash
# Import a GPX track into the package (matched onto its roads; problems are reported)
world-builder gpx --world data/pilot/liechtenstein.ocwpkg --gpx ride.gpx --name "Rheintal"
ocw-desktop --world data/pilot/liechtenstein.ocwpkg --route Rheintal
# Or match a GPX file at the start, without storing it
ocw-desktop --world data/pilot/liechtenstein.ocwpkg --route-gpx ride.gpx
```

The junction overlay shows the route's exit in blue (it is the default).
Choosing another exit (Delete / Q, Page Down / E) shows "[leaves the route]"; once it locks
you are off the route and ride free. J (or `ride.rejoin`) adds the shortest
way back to the route; riding onto a later part of the route in its direction
rejoins it too. Bots stay on the route. The HUD shows the route's progress
(and lap, for loops); after the finish of an open route you ride on freely.

**Surfaces:** asphalt, gravel (tracks and paths; the Hills loop has a gravel
climb at 1.5–2.1 km) and grass beside the road roll increasingly harder
(rolling resistance ×1, ×2.5, ×6); a smart trainer in SIM mode feels it too.

**Routes and worlds**

- Built-in test routes: `--route hills` (default; steep, changing gradients) or
  `--route loop` (gentle).
- Real roads: `--route-file data/pilot/vaduz-malbun.route` (from `world-builder
  route`), optionally with `--world data/pilot/liechtenstein.ocwpkg` (terrain,
  all roads of the region, streamed in 1 km tiles; after a teleport the 3 × 3
  tiles around the rider are there in the next frame). At the end of a route
  that is not a loop the rider stops (speed 0, the full length in the HUD).
  `--world` without a route option rides the package's first route, else a
  free ride. The data comes
  from `scripts/fetch-pilot.sh` and `world-builder` (© OpenStreetMap
  contributors, ODbL).
- **Worlds** (spec §4.7), each built from the best open data of its region
  (spec §4.3: official 1–2 m terrain models, SRTM only as the fallback):

  | World | Package | Data | Routes |
  |---|---|---|---|
  | Liechtenstein (pilot) | `data/pilot/liechtenstein.ocwpkg` | OSM, swissALTI3D 2 m, SRTM (Austria) | Vaduz - Malbun |
  | Black Forest south: Freiburg, Schauinsland, Feldberg, Titisee, Belchen, Schluchsee | `data/blackforest/blackforest.ocwpkg` | OSM, LGL DGM1 (2 m), SRTM | Freiburg - Schauinsland, Titisee - Feldberg |
  | Black Forest middle: Elzach, Triberg, Hornberg, Wolfach | `data/blackforest/blackforest-middle.ocwpkg` | same | Hornberg - Triberg |
  | Black Forest north: Baden-Baden, Schwarzwaldhochstraße, Mummelsee, Hornisgrinde, Sasbachwalden, Allerheiligen, Ruhestein, Bühlerhöhe, Kniebis | `data/blackforest/blackforest-north.ocwpkg` | same | Baden-Baden - Mummelsee, Sasbachwalden - Mummelsee, Bühl - Bühlerhöhe |
  | Tenerife (Canary Islands, Spain): the whole island – Teide and Las Cañadas, La Orotava, Puerto de la Cruz, Santa Cruz, La Laguna, Anaga, Masca, Los Gigantes, Los Cristianos, Vilaflor; the sea around it (time zone Atlantic/Canary) | `data/tenerife/tenerife.ocwpkg` | OSM (Geofabrik Canary Islands), IGN MDT05 (5 m LiDAR), SRTM | Puerto de la Cruz - Teide, Los Cristianos - Teide, Masca - Santiago del Teide, Buenavista - Masca - Santiago del Teide, La Laguna - Anaga |
  | Andorra (the Pyrenees): the whole country, 840 – 2,943 m – Andorra la Vella, Escaldes, Sant Julià de Lòria, La Massana, Ordino, Canillo, Encamp, Soldeu, Pas de la Casa; the Port d'Envalira, Arcalís, the Coll d'Ordino, the Coll de la Gallina (time zone Europe/Andorra) | `data/andorra/andorra.ocwpkg` | OSM (Geofabrik Andorra), IGN MDT05 (5 m), SRTM (France) | Andorra la Vella - Port d'Envalira, Ordino - Arcalís, Ordino - Coll d'Ordino, Sant Julià de Lòria - Coll de la Gallina |

  Fetch and build on a build machine (the data lands in the git-ignored
  `data/`; the Black Forest DGM1 download is about 1,800 zips of 15 MB,
  imported to 2 m GeoTIFFs):

  ```bash
  scripts/fetch-pilot.sh                  # Liechtenstein: OSM, swissALTI3D, SRTM
  scripts/build-liechtenstein.sh
  scripts/fetch-pilot.sh blackforest      # both Regierungsbezirke, DGM1, SRTM (OCW_FETCH_FRESH=1: newest OSM)
  scripts/build-blackforest.sh            # south middle north (or a part)
  scripts/prepare-world-release.sh OUT data/blackforest/*.ocwpkg   # release zips, no upload
  scripts/fetch-pilot.sh tenerife         # Canary Islands extract, IGN MDT05 (2 km COGs, OGC API), SRTM
  scripts/build-tenerife.sh               # the island and its routes
  scripts/fetch-pilot.sh andorra          # Andorra extract, IGN MDT05 of the peninsula (UTM 30N), SRTM
  scripts/build-andorra.sh                # the country, its four climbs and the J9 steps
  scripts/fetch-imagery.sh liechtenstein  # orthophoto + Sentinel-2 seasons for the built package
  scripts/build-liechtenstein.sh          # again: now calibrated (palette, roofs, seasonal tints)
  ```

  **Region calibration (spec §14 Phase 8 T3):** `scripts/fetch-imagery.sh
  REGION [PACKAGE...]` downloads only the 1 km cells a built package covers:
  the official orthophoto over its WMS (Orthophoto Liechtenstein 2025 and
  swisstopo SWISSIMAGE at 0.5 m, LGL DOP20 at 1 m, IGN PNOA at 1 m) and our
  own Sentinel-2 L2A seasonal median composites (spring, summer, autumn,
  winter at 20 m, `scripts/imagery.py`, needs GDAL's Python bindings) into
  `data/<region>/imagery/`, with the licence rows appended to `SOURCES.md`.
  The build scripts then run `world-builder calibrate --world PKG --imagery
  DIR --pbf OSM`: the median colour of every land class and road surface
  (section `PALT`, with the sources and their notices, which also go into
  the manifest's credits), one roof colour per building (`ROOF`: the
  orthophoto inside the footprint eroded by 1 m, OSM `roof:colour` wins) and
  per tile a colour map per season (`SEAS`). The client tints its ground
  materials with them and blends the seasonal maps by the world date (try
  `time 2026-01-20 12:00` in the console). `world-builder imagery-cells
  --world PKG --crs lv95` lists the cells of a package.

  **Forest type and density (spec §14 Phase 8 T3):** `scripts/fetch-forest.sh
  REGION [PACKAGE...]` downloads the Copernicus High Resolution Layers
  *Dominant Leaf Type* and *Tree Cover Density* (2018, 10 m; no account; "©
  European Union, Copernicus Land Monitoring Service 2018, European
  Environment Agency (EEA)") over the package's cells into
  `data/<region>/forest/`. The build scripts then add them as the section
  `FRST` (`world-builder calibrate --forest DIR`, or `world-builder forest`;
  `OCW_NO_FOREST=1` leaves them out). Each forest then gets its measured mix
  of broadleaf and conifer trees and its measured density, near and in the
  far canopy. Packages without `FRST` guess the leaf type from land use and
  altitude.

  **Plants, crops and plantations (spec §4.6.1, §14 Phase 8 T8):** the
  build scripts end with `world-builder vegetation --world PKG --pbf ...`
  (`OCW_NO_VEGETATION=1` leaves it out): the section `VEGE` with each
  field's crop (OSM `crop` / `produce` / `trees`, else the region's crop
  mix per parcel), the rows of vineyards, orchards, banana plantations and
  avocado groves, and OSM's single trees and tree rows with their species;
  the trees of `OBST` are renewed. It prints `spot` lines – free-ride
  `--start X,Z` points beside a road for vineyards, bananas, palms, the
  forest types, the tree line – for scenes. The client draws about thirty
  species with their own models (spruce tiers, flat-topped firs, Scots and
  Canary pines, beeches, maples, larches, fruit trees in blossom, laurel
  forest, date palms, dragon trees, Teide broom, tabaibas and cardones,
  agaves, banana plants), vine rows and stands of maize and cereals, all
  following the seasons, near models up to about 300 m and simple ones
  beyond.

  **Orthophoto corridor (spec §14 Phase 8 T7):** `calibrate` also cuts the
  orthophoto along the package's roads, ±50 m beside the road edges at
  0.5 m per pixel (the source's own size if coarser: 1 m in the Black
  Forest and on Tenerife), shadows and cars toned down, as JPEG chunks of
  125 m into the optional section `ORTC` (`--corridor 0` leaves it out,
  `--corridor-pixel`, `--corridor-quality`; `world-builder check` reports
  it). The client blends it into the ground near the road (the photo's colour
  with the materials' detail: blurred up close, sharp from about 15–120 m,
  gone by 950 m); `display.orthophoto off` (console `ortho off`) switches it off.

  The sea comes from the OSM coastline: its closed rings (islands) are cut
  out of the package area, which leaves the sea as water at 0 m (`world-builder
  package` reports `sea: …`). Islands are built with `--land-tiles`
  (tiles within 2 km of a road plus every tile with land, so the Teide's
  summit is in; no open sea far from the coast; spec §4.7 "Tile cover").
  `world-builder check --peak LAT,LON,M` checks that a summit is there.

  The three Black Forest packages share their border lines (48.12 N,
  48.45 N), the OSM snapshot and the projection origin, so a package started
  from rides on into the others (free ride from Freiburg to Baden-Baden):
  `--world` loads the packages in the same folder as neighbours, without
  their tiles until the rider comes near; `--no-neighbours` rides one alone.

  ```bash
  ocw-desktop --world data/blackforest/blackforest.ocwpkg                       # Freiburg - Schauinsland
  ocw-desktop --world data/blackforest/blackforest.ocwpkg --route "Titisee - Feldberg"
  ocw-desktop --world data/blackforest/blackforest.ocwpkg --free-ride --start -8018,-8406   # Freiburg
  ocw-desktop --world data/blackforest/blackforest-north.ocwpkg --route "Baden-Baden - Mummelsee"
  ocw-desktop --world data/blackforest/blackforest-north.ocwpkg --free-ride --start 18019,-75446  # Mummelsee
  ocw-desktop --world data/tenerife/tenerife.ocwpkg                             # Puerto de la Cruz - Teide
  ocw-desktop --world data/tenerife/tenerife.ocwpkg --route "Masca - Santiago del Teide"
  ocw-desktop --world data/tenerife/tenerife.ocwpkg --free-ride --start -7500,5260   # Las Cañadas
  ocw-desktop --world data/andorra/andorra.ocwpkg                               # Andorra la Vella - Port d'Envalira
  ocw-desktop --world data/andorra/andorra.ocwpkg --route "Ordino - Arcalís"
  ```

  `world-builder dem-import --crs utm32 --cell 2 --out DIR FILES` turns DTM
  tiles (XYZ text, GeoTIFF) into 2 m GeoTIFFs, `--dem DIR` (repeatable, best
  first) uses them in `package` / `route` / `graph`, `dem-tiles` lists the
  tiles of a box for downloads and `dem-diff` compares a DTM with SRTM.
  CRSs: `utm32` (any `utmNN`), `lv95`, `regcan95` (= UTM 28N, EPSG:4083, the
  Canary Islands); grids whose cell centres lie on the lattice (the IGN's
  MDT05) are moved onto it by half a cell.

  `world-builder route --bbox S,W,N,E --origin LAT,LON` cuts a route file from
  the same part of an extract as `package --bbox`, in its metres;
  `world-builder areas --pbf FILE --at LAT,LON` lists the OSM areas and
  waterways at a point (land-use diagnostics).
  `world-builder areas-index --world PKG… --osm FILE… --out DIR` writes the
  region picker's area index (spec 4.7.4 R-1: countries, states and
  districts from OSM's administrative boundaries with outlines, tiles,
  built shares and sizes, the ready-made regions; `assets/area-levels.toml`
  says which levels per country); `scripts/build-area-index.sh` runs it on
  today's worlds on marge.
- Packages from `world-builder package` also carry the OSM land use and the
  buildings: the ground is coloured by land use (forest floor, meadows,
  fields, settlements, rock, scree, glaciers), lakes and rivers are flat water
  surfaces, trees stand in the forests (a few on meadows, in gardens and
  parks, never on roads, water or in buildings) and every building is
  extruded from its OSM footprint with its height (`height`,
  `building:levels`, or a default by type). Houses (spec §14 Phase 8 T4) get
  their roof shape from OSM (`roof:shape`: gabled, hipped, half-hipped,
  pyramidal, skillion, mansard, gambrel; `roof:height` / `roof:angle` /
  `roof:levels`, `roof:direction` / `roof:orientation`), walls and roof in
  the library's materials by `building:material`, `building:colour`,
  `roof:material` and the measured roof colour, procedural windows and a
  door per storey and bay, eaves, parapets and chimneys close up; what OSM
  does not say comes from the regional style presets in
  `assets/building-styles.toml` (Rhine valley and towns, Alpine villages
  above 750 m, Black Forest farms with their huge roofs, Canarian flat roofs
  with parapets). Pitched roofs fit **any footprint**: L-, T- and U-shaped
  houses, odd outlines and courtyards get a hipped or gabled roof over the
  whole polygon (a straight skeleton; flat where none fits). **Dormers and
  roof windows** come from `roof:levels` and the style (Alpine, Black
  Forest, some in the towns). **Balconies** sit on the upper floors of
  Alpine and Black Forest houses, on the gable end or the south side.
  **`building:part`** (with `min_height`) is drawn instead of the outline it
  covers, in its building's style (spec §14 Phase 8 T4). Package sections
  `BTAG` and `BPRT` (optional; older apps draw flat or gable roofs).
  Roads (spec §14 Phase 8 T5) wear their markings, kerbs and sidewalks:
  centre, lane and edge lines from the road class and OSM `lanes`,
  `lanes:forward` / `backward`, `overtaking`, `lane_markings`; cycle lanes
  (`cycleway*=lane`); zebra crossings, signalled crossings, stop and
  give-way lines at the way nodes (`highway=crossing` with `crossing=*`,
  `highway=stop`, `highway=give_way`); raised kerbs and paved sidewalks
  from `sidewalk*`, `kerb` and from sidewalks mapped as separate ways
  (`footway=sidewalk`) beside a road, their corners rounded where two meet
  at a junction (riders beside the road in wild mode roll up the kerb onto
  the sidewalk); no paint on gravel, dirt or cobbles.
  The line widths, dashes and colours are regional
  (`assets/road-styles.toml`: German, Swiss / Liechtenstein with yellow
  zebras and cycle lanes, Spanish), drawn in the road shader (crisp near,
  no shimmer far away), with tyre tracks, repaired patches and cracks on the
  asphalt and grass between the ruts of gravel and dirt tracks. The road
  edge slopes into the terrain as a gravel verge (no slab edge on flat
  ground), with a wall where the ground falls away. Package section `RDRS`
  (optional; older apps skip it, older packages get the markings of their
  road class).
  `world-builder check` lists what a package contains; older packages
  without land use still load (plain grass and placeholder tree patches).
- Default arguments: `ocw-desktop.args` beside the executable (or
  `$OCW_ARGS_FILE`) is read before the command line, which wins
  (`--no-args-file` ignores it; see config/README.md, kiosk).

**World packages: signatures and cache** (spec §4.7, §12)

Every package has a manifest next to it (`liechtenstein.ocwpkg.manifest.json`:
id, version, attributions, SHA-256 of the file and of each tile) and is
verified on every load. Damaged or tampered packages are always refused.
Packages not signed by a trusted key load from a **path** with a warning
(local builds), but from the **cache** only with `--allow-unsigned`;
`--require-signed` refuses them everywhere. Debug builds trust the development
root keys (`crates/ocw-worldstore/keys/dev-roots.json`), release builds only
with `--trust-dev-root`; more roots with `--trust-root FILE` or as
`~/OCW/config/trusted-roots/*.pub.json`.

```bash
ocw-desktop --fetch-world https://HOST/worlds/europe/liechtenstein/3/manifest.json
ocw-desktop --fetch-world /media/usb/worlds/europe/liechtenstein/3/manifest.json
ocw-desktop --list-worlds
ocw-desktop --world europe/liechtenstein --free-ride     # newest version; or ID@VERSION
```

Downloads go to the cache (`~/.local/share/ocw/worlds/<id>/<version>/`,
`$OCW_WORLD_CACHE` or `--world-cache DIR`); the signature is checked before the
large download, interrupted downloads resume (HTTP range requests), and a
package is installed only when all its files match the manifest.
- Everyone (bots too) starts at a random point of the route
  (`--random-start false` starts at 0), in rows of up to three behind you
  (you start in the front row's centre). Ten bots by default (`--bots N`),
  at twelve different strengths (85–280 W) so the field spreads out; they
  push harder uphill.

**Trainer and sensors**

- Without a remembered device the app rides with a **virtual trainer**
  (`--power`, ↑ / ↓, `sim.power`). Bluetooth trainers and sensors (FTMS,
  Cycling Power, Cadence, Heart Rate, Wahoo trainers) are paired in the menu
  (below) or with `devices.scan`, `devices.connect N`; connected devices are
  remembered (`~/.config/ocw/devices.toml`) and reconnected at the next start
  (`--virtual` ignores them).
- **Pairing a trainer from the menu:** Esc → *Settings* → *Trainer* →
  *Devices* → *Scan for devices*. The trainers and sensors in range show up
  while the scan runs (10 s; *Stop the scan* ends it early), with their role
  and signal. Choose one, then *Connect*: the device page says *connecting*,
  *connected* or why it failed (not found: wake the trainer up by pedalling,
  and close other apps that hold it – a trainer takes one connection). Once
  it is connected it replaces the virtual trainer and is written to
  `devices.toml` (or the file `--devices-file` names), so the next start
  connects it by itself. *Disconnect and forget* on the device page removes
  it. In the browser the page has *Add a trainer* etc. instead of the scan:
  the browser's own list, remembered in the page's `localStorage`.
  `scripts/test-devices-menu.sh [shot|shot-wayland] DIR` walks this page
  headless with the real Bluetooth stack (own config dir; screenshots in DIR).
- **Pairing a heart-rate sensor (ANT+ or Bluetooth)** – Esc → *Settings* →
  *Devices* → **Heart rate** (spec 3.4.2; console `menu hr`):
  1. **Discover sensors** searches **ANT+ and Bluetooth at the same time**
     for 10 s (`hr.scan`). Wear the strap and wet its electrodes so it
     wakes up. Each strap appears as it is found, with its transport: an
     ANT+ strap with its **device number** and already its heart rate
     ("ANT+ 23456, 72 bpm" – ANT+ has no signal strength to show), a
     Bluetooth strap with its signal ("Bluetooth -58 dBm"; its heart rate
     shows once paired). *Stop the scan* ends it early, *Scan again* runs it
     once more. If ANT+ cannot search, the list says why: *network key
     needed* (opens *Devices → ANT+*; see **The ANT+ network key – how to
     add it** below), *no USB stick*; the *Bluetooth* row says when there is
     no adapter.
  2. Choose a strap → **Pair this sensor** (`hr.pair ID`): it connects, the
     page shows its state (*connected*, *searching ...*, *lost*; *no signal:
     wear it, wet the strap* after 15 s without a heart rate), battery and
     live heart rate ("142 bpm, 1 s ago") so you can check it is yours, and
     it is kept in `ocw.toml [devices] heart_rate` – the next start
     reconnects it by itself.
  3. **Reconnect at start** (`hr.reconnect on|off`, `[devices]
     hr_reconnect`) turns that off; **Forget sensor** (`hr.forget`)
     disconnects and forgets it; **Pair a different sensor** scans again.
  One heart-rate sensor at a time: pairing another forgets the first.
  **The paired sensor's heart rate wins** over a trainer's or a watch's –
  also while it is lost (the HUD then shows no heart rate rather than the
  trainer's). With no sensor paired, the first device that sends a heart
  rate is used. `hr.status` prints the paired sensor and where the heart
  rate comes from. The Settings page's Display item reads *Display,
  traffic* now: Traffic is a row of the Display page (`menu traffic`), and
  Night brightness is under *Display → Graphics → World detail*.
- **ANT+ heart-rate straps, power meters and speed / cadence sensors**
  (desktop; spec 3.4.1, 14 Phase 17) through an **ANT USB stick** (ANT USB-m `0fcf:1009`, ANT USB2
  `0fcf:1008`, and the clones with these ids). The same *Scan for devices*
  finds them next to the Bluetooth devices ("ANT+ heart rate 12345",
  "heart rate, ANT+, …"); *Connect* pairs that strap by its device number
  (a neighbour's strap is never taken), and it is remembered in
  `devices.toml` with `transport = "ant"` and reconnected at the next
  start. The heart rate goes the same way as a Bluetooth strap's: HUD,
  FIT recording, workouts, multiplayer; an ANT+ power meter replaces the
  virtual trainer like a Bluetooth one – also a meter that sends only
  torque pages (crank or wheel torque, no power-only page).
- **ANT+ speed / cadence sensors** (combined, cadence-only, speed-only):
  a cadence sensor gives the ride's cadence; the speed is shown on the
  sensor's page (information only – the ride's speed is the physics'),
  measured with the wheel of `trainer.wheel_mm` (Settings → Devices → Trainer →
  *Wheel circumference*: `bike` = the bike's tyre, road 2105 mm, gravel
  2200 mm, MTB 2288 mm, or a tyre size). With a cadence sensor next to a
  trainer or power meter only one cadence is used, the first that sends;
  **Use for cadence** on the other's page (`devices.cadence ID`,
  `devices.cadence auto`) picks it, and the choice is remembered. When the
  chosen sensor goes, the ride has no cadence until it is back.
- **Calibrating an ANT+ power meter:** its page has **Calibrate** (the
  manual zero offset: unclip, cranks still, one pedal down;
  `devices.calibrate ID`) and shows the meter's answer – *done, offset
  512* or *failed* – and, if the meter has it, **Auto zero** on / off
  (`devices.autozero ID on|off`).
- **The FIT file names the sensors:** each ANT+ sensor used in the ride is
  a `device_info` entry (source ANT+, device type and number,
  manufacturer, product, serial, software version, battery voltage and
  status, as far as the sensor tells them).
- **ANT+ FE-C smart trainers** (spec 14 Phase 17, 17E): a trainer that
  speaks ANT+ FE-C ("ANT+ trainer 5005", "trainer, ANT+, …") is a
  *trainer* like a Bluetooth FTMS one: it replaces the virtual trainer,
  sends power, cadence and speed (pages 16 and 25), and takes **SIM** (the
  road's gradient and rolling resistance as page 51, the wind and air drag
  as page 50, your weight, the bike's and the wheel as page 55) and
  **ERG** (`erg.target 200`, page 49). OCW sends these pages one at a time
  as acknowledged ANT messages, retries a failed one and drops a target
  that a newer one replaced, so a trainer never gets a stale gradient.
- **The ANT+ network key:** ANT+ sensors are heard only with the ANT+
  network key (16 hex digits), which Garmin publishes for ANT+ developers
  and which OCW does not ship (spec 14 Phase 17 Q1). Enter it once:
  *Devices* → *ANT+ (USB stick)* → *Enter the network key*; it is kept in
  `secrets.toml [ant]` next to `ocw.toml` (readable only by you, never in
  `ocw.toml` or a log). Every platform, by hand and in the browser: see
  **The ANT+ network key – how to add it** below.
- The *ANT+ (USB stick)* row says what is missing: *network key needed*,
  *no stick*, *cannot open the stick (permission)*, *the stick is busy with
  another app* (Garmin Express, Zwift, …; only one program can use the
  stick at a time), *the stick needs a driver* (Windows).
- **Windows driver** (spec 14 Phase 17 Q7 (d)): OCW uses **Garmin's own
  ANT driver** – the one Zwift, Garmin Express and TrainerRoad use – so
  usually there is nothing to install. If Windows has not installed it yet,
  let **Windows Update** do it: on Windows 11 under *Settings → Windows
  Update → Advanced options → Optional updates* ("Dynastream Innovations –
  ANT USB-m" or "ANT USB Stick 2"), then plug the stick in again. OCW loads
  the system's `libusb0.dll` that this driver installs (it ships no copy);
  if it is missing, the Devices page says the stick needs a driver and
  *Driver for the ANT stick* explains the two routes. The fallback is
  **Zadig** (bind *WinUSB* to the stick); OCW tries WinUSB first and
  Garmin's driver second, but after Zadig Garmin Express and Zwift no longer
  see the stick until the driver is rolled back in the Device Manager.
- **Linux access** (Q8 (b)): an ordinary user may open the stick only when a
  udev rule allows it. When the stick cannot be opened for permission, the
  ANT+ page offers **Install access for the ANT stick** (console
  `ant.access.install`); in a terminal `ocw-desktop --install-udev-rule`
  does the same (from the AppImage: `./OCW-*.AppImage
  --install-udev-rule`; from the tar.xz: `./ocw-desktop
  --install-udev-rule`). It asks for your password with `pkexec`, writes
  `/etc/udev/rules.d/60-ocw-ant.rules` – the USB device and its
  `/dev/ttyUSBn`, `SUBSYSTEM=="usb"` / `SUBSYSTEM=="tty"`,
  `ATTRS{idVendor}=="0fcf"`, `ATTRS{idProduct}=="1004|1008|1009"`,
  `MODE="0660"`, `TAG+="uaccess"` (no `dialout` group needed) – and runs
  `udevadm control --reload-rules && udevadm trigger`; then plug the stick
  in again. It does nothing when the rule is there already, never replaces
  a different rule in that file without asking (`--replace-udev-rule`), and
  without `pkexec` / polkit it changes nothing and prints the rule and the
  command to run as root instead.
- **Two heart-rate straps** (a Bluetooth and an ANT+ one, or the same strap
  on both): only one heart rate is used, the first that sends – never a
  mix. The other strap's page has **Use for heart rate** (`devices.hr ID`,
  `devices.hr auto` undoes it); the choice is remembered. There is no
  automatic switching: when the chosen strap goes, the ride has no heart
  rate until it is back or another one is chosen.
- **Two trainers** (a Bluetooth one and an ANT+ FE-C one, or one trainer
  on both): the same rule – only one trainer's power is used and only it
  gets SIM / ERG, the first that sends power. The other trainer's page has
  **Use as trainer** (`devices.trainer ID`, `devices.trainer auto` undoes
  it); it takes the current target at once, and the choice is remembered.
- Without a stick: `--ant-sim hr:12345:142,hr:23456:128,power:4004:230,fec:5005:200`
  rides with a **simulated ANT stick** and these sensors (any key works;
  `fec:N:W[:RPM]` is a simulated FE-C trainer whose rider rides W watts on
  the flat: its power follows the gradient in SIM and the target in ERG);
  more kinds: `torque:N:W[:RPM]` (a crank torque meter without the
  power-only page), `wheeltorque:N:W[:KMH]` (a power hub),
  `spdcad:N:RPM:KMH`, `cadence:N:RPM`, `speed:N:KMH`; `--no-ant` turns
  ANT+ off. `scripts/test-ant-devices.sh [shot|shot-wayland] DIR` and
  `scripts/test-ant-power.sh [shot|shot-wayland] DIR` walk the pages
  headless with it (screenshots in DIR).
- Trainer control: **SIM** (default; the trainer simulates the road's
  gradient, scaled by `trainer.difficulty`, default 50 %), **ERG** (holds a
  power: `erg.target 200`), or `trainer.mode off`.
- ↑ adds power on top of the virtual trainer (25 W per press), ↓ stops
  (power 0 and brake). With a trainer or power meter its power counts
  alone: ↓ brakes, pedalling (> 20 W for 1 s) or ↑ rides on (see
  [Controls](#controls)).

**The ANT+ network key – how to add it** (desktop app on Windows, Linux and
macOS, and the browser app)

1. **Where to get it.** ANT+ sensors talk on a network that needs the
   **ANT+ network key**: 8 bytes, written as **16 hex digits**. Garmin
   publishes it for ANT+ developers on its ANT+ developer site
   (thisisant.com, the *ANT+ network keys* page), after you sign up and
   accept the ANT+ adopter terms. **OCW never ships it** (spec 14 Phase 17 Q1): you
   copy it from there yourself. Spaces, commas, colons and `0x` before each
   byte, as Garmin's page shows them, are fine.
2. **In the desktop app (Windows, Linux, macOS) – the easy way:** plug in
   the ANT USB stick, then **Menu → Settings → Devices → ANT+ (USB
   stick) → Enter the network key**. The field shows `*` only; type the key
   or paste it with **Ctrl+V** (**Cmd+V** on a Mac) or *Paste the key*;
   **Enter** (or *Save the key*) saves it, Esc / *Cancel* drops it. The page
   then says *set*, and *Kept in* names the file. *Change the network key*
   replaces it, **Remove the key** deletes it (ANT+ stops).
3. **In the desktop app – by hand:** the key is kept in **`secrets.toml`**
   next to `ocw.toml`, section `[ant]`, key `network_key`:

   | System | File |
   |---|---|
   | Windows | **`%USERPROFILE%\OCW\config\secrets.toml`** = `C:\Users\<you>\OCW\config\secrets.toml` – type `%USERPROFILE%\OCW\config` into the Explorer's address bar (or Win + R) and open `secrets.toml` with Notepad |
   | Linux | `~/OCW/config/secrets.toml`; mode 0600, readable only by you – keep it so |
   | macOS | `~/OCW/config/secrets.toml` (in the Finder: Go → Go to Folder…, `~/OCW/config`) |

   (In the OCW folder you chose, if not `~/OCW`; before the move from an
   older version still `~/.config/ocw/`, `%APPDATA%\ocw\` or
   `~/Library/Application Support/ocw/`.)

   With `OCW_CONFIG_DIR=DIR` it is `DIR/secrets.toml`; with
   `--settings-file FILE` it is the `secrets.toml` in FILE's folder. The app
   makes the file at its first start, with every key as a commented-out
   example; the ANT+ one looks like this:

   ```toml
   # [ant]
   # network_key = "0A1B2C3D4E5F6071"   # The ANT+ network key: 16 hex digits from Garmin's ANT+ developer page (…); this value is a made-up placeholder; default none: ANT+ off; or enter it in Devices -> ANT+ (USB stick)
   ```

   **`0A1B2C3D4E5F6071` is a made-up placeholder, not the key** – with it
   the stick hears nothing. Remove the `# ` before both lines and put the
   real key between the quotes:

   ```toml
   [ant]
   network_key = "…the 16 hex digits from Garmin's page…"
   ```

   Edit the file while OCW is closed, or **restart the app** afterwards: the
   desktop app reads the key at its start (a key saved on the Devices page
   counts at once). Never share the file or put it into a repository;
   `ocw.toml` and the logs never hold the key.
4. **In the browser app** (Chrome, Edge and the other Chromium browsers on
   the desktop and on Android – they have WebUSB): **Settings → Devices →
   Search for devices → Add an ANT+ stick** (or the Devices panel's **+ ANT+ stick**),
   pick the stick in the browser's list, then **ANT+ (USB stick) → Enter the
   network key** as above (masked field, Ctrl+V / Cmd+V pastes, Enter
   saves). The key is kept **only in this browser's storage for the page**
   (`localStorage`, key `ocw.ant.key`) – per browser and per browser
   profile, never sent to a server, never in the settings or the log; enter
   it once in each browser you ride in. *Remove the key* deletes it, and so
   does clearing the site's data. **Firefox, Safari and every browser on iOS
   have no WebUSB**: there the Devices page says so – use the desktop app,
   or let the desktop app relay its sensors to the browser (*Share with a
   browser*, the [sensor bridge](#the-sensor-bridge-a-trainer-from-another-device)).
5. **Console** (both apps, ` or F12): `ant.key.edit` (open the masked
   field), `ant.key.paste` (the clipboard into it), `ant.key.save`,
   `ant.key.cancel`, `ant.key.clear` (remove the key). The key is never
   printed.
6. **OCW Studio and the server** do not need the key: only the app the stick
   is plugged into does.
7. **Troubleshooting:**
   - The *ANT+ (USB stick)* row says **network key needed**: no key yet (or
     the one in `secrets.toml` does not read: the log names the file and
     says why, e.g. *the key has 16 hex digits (8 bytes); this has 12*).
   - **A wrong key finds nothing**: the stick opens and the scan (*Scan
     for devices*; in the browser *Find ANT+ sensors*) runs, but no strap
     or power meter ever shows up. Check the 16 digits
     against Garmin's page (the placeholder `0A1B2C3D4E5F6071` is such a
     wrong key).
   - **Windows driver:** the desktop app uses Garmin's own ANT driver (the
     one Zwift and Garmin Express use; Windows Update installs it); the
     browser needs the **WinUSB** driver instead (Zadig) – see *Windows
     driver* above and *ANT+ sensors in the browser*.
   - **Linux:** the stick needs the udev rule (*Install access for the ANT
     stick*, or `ocw-desktop --install-udev-rule`; see *Linux access* above).
   - Only one program can use the stick at a time (close Zwift, Garmin
     Express, the other OCW app).

**Gradient:** the HUD shows the gradient at the rider and, in brackets, the
average over the next 100 m (`+9.4 % (100 m +7.8 %)`). Bottom left, a mini
elevation profile shows the road from 150 m behind to 1.5 km ahead (white
line = you; climbing / descending ahead above it), coloured by gradient:
blue below -2 %, green to 3 %, yellow to 6 %, orange to 9 %, red to 12 %,
wine red above; flat roads stay flat (at least 40 m of height range). In
free ride it looks ahead along the exit currently selected at the next
junction and the default exits after it. The chase camera tilts gently with
the road (uphill it drops behind you and looks up the climb), smoothed and
capped at 8 degrees (`camera.tilt`). In a tunnel (the road under the
terrain, e.g. the Steg tunnel on the Vaduz–Malbun route at km 8.8) a simple
tube is drawn (cut into the hillside at the portals) and the camera follows
close behind you inside it.

**Workouts** (spec §2.8): the menu (*Ride → Workouts*), `--workout FILE` or
`workout start FILE` ride a structured workout in ERG mode; targets in % FTP
use the rider profile's FTP (`--ftp` overrides it, default 200 W). See
[Workouts](#workouts).

**Videos:** V starts recording the window as an MP4 (H.264 CRF 18, 25 fps,
with the game sound as AAC) into
`media/` of the ride's folder in `~/OCW/Activities/`, V again stops it (ignored
while the console is open; console: `video start|stop`). While recording,
the HUD shows a small red "REC m:ss" at the top right; after stopping,
"Video saved: <file>" for a few seconds. The sound is what the output device
plays (without a device, e.g. `--no-audio`, the mixer is rendered in step
with game time); it is muxed in when the recording stops. Windows wider than
2560 px are scaled down; ticks without a new image repeat the last one so the video
keeps real time (on the kiosk test machine all 25 images per second are
new; a slow screenshot readback can lower that elsewhere – `make test-video`
records with a fixed time step instead). Needs `ffmpeg` (`make deps` installs it).

**The top right corner of the HUD**, from the top: the timestamp, `REC`
while a video records, app messages, the Strava badge and its notice, the
FPS counter – then, in a voice call, the **voice status panel** (see *Voice
chat*) and, for 3 seconds, a photo just saved.

**Timestamp:** the top right corner always shows the local date and time
with its UTC offset, e.g. `2026-11-12T22:14:05+01:00`, also with `hud off`:
every screenshot and video frame shows when it was taken (during
`--capture` the capture start plus the game time, so it runs smoothly in the
video). The files carry it too: screenshots are JPEG (quality 90) with EXIF
`DateTimeOriginal` / `CreateDate` / `OffsetTimeOriginal` and `Software` =
`Open Cycling World <build>` (a path ending in `.png` gives a PNG with the
`tEXt` chunks `Creation Time` and `Software`); videos have `creation_time`
(UTC) and the build in `comment` (`ffprobe -show_format`, `exiftool`).

**FPS counter:** `fps on` (console), *Settings → Display → Graphics* or `set display.fps
on` shows a small green badge at the top right, e.g. `58 fps  max 21 ms`: the
frames the app really drew in the last second (wall clock) and the longest of
them. It is off for riders by default and on in every test picture and video
(`drive.sh`, the scene harness, `make test-multiplayer`; `OCW_FPS=0` hides it
there). During frame capture (`--capture`) it still shows the real render
rate, not the 25 frames per second of the video; `--log-fps S` writes the same
rate to the log every S seconds.

**Events** (spec §2.3): a race, a group ride or a time trial against your
own ghost, started on demand on the current route (single player with bots
on the in-process server; the same server logic will run networked
events). Start them from the menu (*Ride*; it asks first, with Cancel
focused) or the console:

```bash
event race [--laps N | --km X] [--bots N]   # default: 1 lap of a loop, 5 km of a route that ends
event group [--watts W] [--bots N]          # bots hold W (default 150) and regroup; no ranking
event tt [--laps N | --km X]                # alone, no drafting, against your best effort
event race --physics open                   # race mode: open | profile (default) | equal
event race --weather thunderstorm           # the organiser's weather, fixed for the event
event race --allow-wild on                  # let riders switch to Wild during the race
event race --aids on --chaotic-bots on      # the organiser's rules (below)
event group --traffic light                 # road traffic in the event (default: none, races too)
event status | event cancel | event dismiss
```

- **The organiser's rules** (spec §14 Phase 12 K6): you start the event, so
  you set its rules; nobody can change them until it is over. All of them
  work for `race`, `group` and `tt`:

  | Option | Rule (default) |
  |---|---|
  | `--collisions off\|soft\|full` | collisions (group rides soft bumps only, races the full model) |
  | `--damage on\|off` | damage (your `ride.damage`) |
  | `--aids on\|off` | the riding aids – the last-moment warning, the proximity arrow and bell – allowed (not in races, else yes) |
  | `--allow-wild on\|off` | permit Wild from the start pen through the event (default `event.allow_wild` is off) |
  | `--chaotic-bots on\|off` | bots that make mistakes (your `ride.chaotic_bots`) |
  | `--neutral-service [--service-s S]` | a spare bike for a broken one (else DNF), a 30 s stop restores the bike; S: the wait for a spare wheel or bike (a puncture 30 s, a spare bike 60 s) |
  | `--dnf-injured` | a badly injured rider is DNF |
  | `--time-limit MIN` | time limit after the winner, 0.5–120 min (2 min or a quarter of the winner's time) |

  The menu's *Ride* items use the page **"Start the event?" → Organiser
  rules** for collisions, damage, riding aids, Wild and chaotic bots. Open
  *Service and injuries* for neutral service and DNF when badly injured.
  Choose `auto` for the default. The console options win
  over it. The rules show on the start line and under the results
  ("Rules: collisions on, damage off, riding aids not allowed"), and a DNF
  row says why (badly injured, bike broken, over the time limit, left).
- **Animations** (spec §2.6): riders put a foot down when they stop (the
  start formation shows it) and clip back in when they ride off, corner
  with the head and the inside knee, look over the shoulder before a free
  ride U-turn and hold the inside foot out in the loop, throw the bike at
  the line, sit up after the finish – and the winner raises both arms.

- Everyone (you and the bots) lines up in the start formation behind the
  start line - at the start / finish arch on a loop, at the beginning of a
  route that ends - and waits there through the countdown ("Get ready",
  3-2-1, GO!); pedalling does not move you before GO. `--bots N` replaces
  the field with N bots (twelve strengths, bikes and kits, as at the start); without it the
  current bots ride. A time trial removes them: you ride alone.
- The server decides the start, who finished when (to the hundredth of a
  second within the 50 Hz tick) and the ranking; after the first finisher
  the others have 2 minutes (or a quarter of the winner's time) before they
  are DNF. You ride on after the finish.
- The HUD (right) shows the event, your position and the gap to the rider
  ahead ("P3/11  +4.2 s to Bot 4"), the time and the distance to go (with
  the lap), in a time trial the gap to the ghost ("Ghost -1.8 s (ahead)"),
  in a group ride where you are relative to the group. At your finish the
  results panel shows positions, times and gaps to the winner (provisional
  while others ride); Esc, Enter or A (gamepad A / B) closes it, or it
  closes after 30 s.
- **Ghost:** a time trial records your distance over time (2 Hz); your best
  effort per route and length is kept in `~/OCW/Profiles/ghosts/`
  (`$OCW_DATA_DIR/ghosts`) and rides with you the next time as a
  translucent rider beside you (casting no shadow). It exists only on your
  client - nobody drafts it. A time trial ridden in Wild after the start
  still has a result, but it cannot replace your course best.
- Events need a route (test routes, route files, package routes); free ride
  has no fixed course.

**Rides and Strava** (spec §2.8)

- Every ride is recorded and saved as a FIT file when the app closes (rides of
  at least a minute) or with `ride.save`: `~/OCW/Profiles/rides/`
  (`--record false` turns it off).
- **Training history** (spec §14 Phase 7; *Navi → Training history*): every
  saved ride also goes into the riding rider's history,
  `~/.local/share/ocw/history/<rider>.json`: date, world and route, distance,
  time, climbing, average and normalized power, heart rate, kJ, hearts,
  crashes and damage, the workout, the power curve (5 s – 60 min) and the
  climbs. The pages show the rides (newest first; a ride's page has its
  power curve as a chart against your bests, a small map of its track
  (north up, start and finish, a scale bar), its laps and climbs and
  *Export or delete*: *Export the FIT file*, to the downloads folder, and
  *Delete this ride*, which asks first and deletes the ride's entry and its FIT file – its Strava
  recordings and photos stay in your activities folder, a recording
  waiting for Strava is still uploaded), the weekly and monthly totals and
  your personal bests. *Import saved rides* (`history.import`) adds older
  FIT files of the rides folder. Console: `history`, `history.show N`,
  `history.bests`, `history.export N [--to DIR]`, `history.delete N`. The
  browser keeps its history in `localStorage` (`ocw-history`) and each
  ride's FIT file in its private file storage (OPFS, folder `ocw-rides`),
  so the export works after a reload too; a browser without it (an older
  one, some private windows) keeps them only while the page is open and
  the history's page says so. The FIT file has a lap at each workout
  step (start, step change, end, stop) and at an event's start, each event
  lap and your finish, so Strava and analysis tools show them as laps.
- **Only your Strava recordings go to Strava, never whole rides** (spec
  2.8.1 Q6): press S while riding to start and stop one; a ride without
  one says *no Strava recording – press S while riding* on its page.
- **Strava, the simple way** (spec 2.8.1 *Simple upload*; every Strava
  account, no API app): *Navi → Training history →* a ride → *Upload to
  Strava (in your browser)* (`strava.upload-manual N`). The desktop opens
  the recording's folder in `~/Activities/OCW` (older recordings are
  copied to `~/.local/share/ocw/rides/strava-upload/`) and
  <https://www.strava.com/upload/select>; choose the file there (or drag it
  onto the page) and press Upload. The browser app downloads the
  recording and opens the page in a new tab. Then set *Marked as uploaded*
  (`strava.mark-uploaded N on`) to keep track; the API upload skips marked
  rides.
- Strava, the advanced way (optional; interim direct upload until the
  backend exists): create a Strava API app at
  <https://www.strava.com/settings/api> with the callback domain
  `localhost`, set `OCW_STRAVA_CLIENT_ID` / `OCW_STRAVA_CLIENT_SECRET` (or
  `client_id` / `client_secret` in `~/.config/ocw/strava.toml`), then
  `strava.connect` once. Your Strava recordings upload in the background
  while *Navi → Strava → Automatic upload* is on (setting
  `strava.auto_upload`, default on; `set strava.auto_upload off` or
  `strava.auto_upload off`; kept as `[strava] auto_upload` in `ocw.toml`);
  off, a ride's page has *Upload now*. Failed uploads are retried.
- **Strava recording with S** (spec §2.8.1): S (pad L3, *Ride → Strava
  recording*, `strava.record`) starts and stops it; the HUD shows
  "● Strava m:ss". The part between S and S is saved as its own activity in
  `~/.local/share/ocw/rides/strava/` and uploaded (automatically or by hand, above); leaving or
  saving the ride or quitting stops it. Without `strava.toml` it is
  uploaded the simple way (its stop says where). The browser app shows the
  entry but needs the desktop app for the recording.
- **The ride photographer** (spec §2.11; setting `photographer.enabled`,
  Settings → Display → Graphics, console `photographer on|off|status`):
  up to 5 photos per ride, at least 20 minutes apart, of the nicest views
  (open views, mountains, water, low sun; nothing in tunnels, forests or
  fog). A photographer appears beside the road ahead and takes the photo with
  a flash as you pass; where nobody can stand (water, rock, in the air) the
  photographer flies a drone that follows you for half a minute to two
  minutes before the shot. Photos: `~/.local/share/ocw/rides/<ride>/photos/
  photo-N.jpg` (2560 × 1440, time and GPS in EXIF, no stamp) with a
  `photo-N.toml` sidecar; *Navi → Training history → a ride → Photos* opens
  the folder, to add them to the Strava activity by hand (Strava's API takes
  no photos).

## Command-line options (`ocw-desktop`)

| Option | Meaning |
|---|---|
| `--name NAME` | Display name of your rider for this session (default: the rider profile's name) |
| `--rider NAME` | Ride as this rider profile for this session (default: the one chosen under *Settings > Account > Rider profiles*) |
| `--settings-file PATH` | The local config file (default `ocw.toml` in the config folder, e.g. `~/.config/ocw/ocw.toml`; `secrets.toml` next to it; an old `settings.toml` given here is converted in place, kept as `.bak`) |
| `--start-choice ask\|local\|server\|public` | Where the app starts (spec 3.2.8): `ask` in the room, `local` in a ride on the built-in route at once, `server` in the room with *Join with a link* open, `public` in the room, joining the public server (spec 11.5). Default: the room, unless an option decides (`--server`, `--join`, `--world`, `--route*`, `--free-ride`, `--workout`, `--vr`, `--portrait`, `--screenshot`, `--capture`, `--cmd`, `--exec`, `--at`, the kiosk's `--no-hearts`) |
| `--power W` | Initial power of the virtual trainer (default 200) |
| `--no-hearts` | Earn no hearts in this session (the kiosk's show mode) |
| `--bots N` | Number of test riders (default 10; they start in rows of up to three behind you) |
| `--server HOST[:PORT]` | Ride on a remote `ocw-server --listen` over QUIC (default port 47800) instead of the local server; see [Running the server](#running-the-server) |
| `--server-cert SHA256` / `--insecure-dev` | Trust the server's certificate by its fingerprint / accept any (only for a server on 127.0.0.1 or ::1) |
| `--route hills\|loop` | Built-in test route (default `hills`; with `--world`, a test route only when given) |
| `--route NAME\|FILE` (with `--world`) | Ride a route of the package by name, or an `ocw-graph-route` file, on the road graph |
| `--route-gpx PATH` | Ride a GPX track or route, matched onto the `--world` package's roads at the start |
| `--route-file PATH` | Ride a route file from `world-builder route` (interim format) |
| `--world PATH\|ID` | World package: a file from `world-builder package`, or a cache id (`europe/liechtenstein`, `ID@VERSION`); with `--route-file`, `--route`, `--route-gpx` or `--free-ride`. Alone it rides the package's first route (section `ROUT`), or a free ride if it has none; with a place alone (`--start`, `--start-at`, an earth's `#LAT,LON`) it is a free ride there (the log says which; with `--server` a free ride, as the server's `--world` alone) |
| `--fetch-world URL` | Download (or install from a directory) a world package into the cache: URL or path of its `manifest.json`; exits unless `--world` is given |
| `--list-worlds` | List the world packages in the cache and exit |
| `--world-cache DIR` | World package cache (default `~/.local/share/ocw/worlds`, or `$OCW_WORLD_CACHE`) |
| `--allow-unsigned` / `--require-signed` | Accept untrusted packages from the cache too / refuse them also from paths |
| `--trust-root FILE`, `--trust-dev-root` | Also trust this root public key / the development roots (debug builds always do) |
| `--free-ride` | Free ride on the package's road graph (needs `--world`) |
| `--no-neighbours` | Do not join the installed neighbouring packages (the ride turns at the region border) |
| `--start X,Z` | Free ride start: the road nearest local X,Z metres (default: random) |
| `--random-start BOOL` | Start at a random point (default on, off for screenshot/capture runs) |
| `--workout FILE` | Load and start a structured workout (`.toml`, `.erg`, `.mrc`; see [Workouts](#workouts)) |
| `--ftp W` | Your FTP in watts for % FTP workout targets (default: the rider profile's FTP, else 200) |
| `--virtual` | Use the virtual trainer even if Bluetooth devices are remembered |
| `--devices-file PATH` | Remembered devices in a file of their own (default: the `[devices]` section of `ocw.toml`) |
| `--record BOOL` | Record the ride as a FIT file (default on, off for screenshot/capture runs) |
| `--window WxH` | Window size (default 1280x720) |
| `--fullscreen` | Borderless fullscreen on the current monitor |
| `--monitor SPEC` | Fullscreen on a monitor: index, resolution (`2560x1600`) or name part (`HDMI`) |
| `--cmd COMMAND` | Run a console command at startup (repeatable) |
| `--exec FILE` | Run the console commands in a file at startup (also `autoexec.cfg` if present) |
| `--at SECONDS=COMMAND` | Run a console command when the app has run SECONDS (game time; a ride switch does not reset it; scripted rides) |
| `--screenshot PATH`, `--screenshot-delay S` | Save a screenshot after S seconds (default 5), then exit (JPEG with EXIF time; `.png`: PNG) |
| `--capture DIR`, `--capture-fps N`, `--capture-seconds S`, `--capture-warmup S` | Save every frame with a fixed game-time step (smooth videos) as `frame_NNNNN.png`, plus `audio.wav` (game sound in step with the frames), `metadata.txt` (ffmpeg metadata) and `still.jpg` (last frame), then exit |
| `--no-audio` | No sound: open no audio output (frame capture opens none anyway; videos still get the mixer's sound) |
| `--echo-bot` | The voice echo test for this run: your own Echo rider rides beside you and plays your microphone back after 2 s (`voice.echo`, see *Voice chat*) |
| `--vr` | Ride in a VR headset over OpenXR (the `vr` build; see *Riding in VR*); without a runtime or headset the app runs as before and says why (`vr.enabled`) |
| `--vr-sim` | VR without a headset: both eye views from a simulated head side by side, with the bike computer (any build) |
| `--vr-sim-eye WxH` | with `--vr-sim`: each simulated eye's size in pixels; the head keeps still and a screenshot is the left eye (pictures of the bike computer) |
| `--vr-look-down DEG` | VR: turn the view down (the bike computer in a screenshot; in a worn headset it tilts the world) |
| `--no-vsync` | Draw as fast as possible instead of waiting for the display's refresh (benchmarks) |
| `--max-fps N` | Draw at most N frames per second (with `--no-vsync`: a steady rate even where the display gives no refresh, e.g. on a locked screen) |
| `--log-fps S` | Log the real render rate every S seconds (`render rate fps=… worst_ms=…`; wall clock, also during `--capture`) |
| `--video-dir DIR` | Where videos (key V, console `video`) are saved (default: `media/` of the ride's folder in `~/OCW/Activities/`) |
| `--version` | Print the build id, e.g. `0.1.0-7d538c0-dirty (debug)`: version, commit, `-dirty` for uncommitted changes, `(debug)` for debug builds. It is also shown small in the HUD's lower right corner and logged at startup |

## Where OCW keeps its files

**Everything OCW saves for you is in one folder, `~/OCW`** (spec 3.2.4a;
Windows `C:\Users\<you>\OCW`, the same names on every system):

```
~/OCW/
  Activities/   one folder per ride: 2026-12-09_10-05_San-Andres-Chamorga/
                  2026-12-09_10-05_San-Andres-Chamorga.fit and media/ (photos,
                  screenshots, videos); free ride: …_freeride
  Routes/       imported GPX, your own routes
  Workouts/
  Profiles/     ride records (rides/), ghosts, camera paths, the workshop's wallet
  Studio/       OCW Studio's settings and autosaves
  config/       ocw.toml, secrets.toml, trusted-keys.json, trusted-roots/, fonts/
```

- **Another place:** *Settings → Account → Folders → OCW folder: change*
  (or `files.home PATH`) asks *"Move your existing data (config, activities,
  routes, …) to the new folder?"* – *Move* copies every file, checks each
  copy and only then deletes the old ones; a move that fails part way keeps
  both and says what is where. The app finds the folder through a one-line
  file `location` in the system's config folder (`~/.config/ocw/location`,
  `%APPDATA%\ocw\location`, `~/Library/Application Support/ocw/location`),
  written only when it is not `~/OCW`; `OCW_HOME=DIR` overrides it (tests,
  kiosks), `OCW_CONFIG_DIR` / `--settings-file` the config alone.
- **From an older version:** at the first start with data in the old places
  (`~/.config/ocw/`, `~/.local/share/ocw/`, `~/Activities/OCW/`) the app asks
  once to move it into `~/OCW` (*Move* / *Not now* / *Never*; `files.migrate
  yes|no|never|ask`); the old recording folders `2026-11-18 Puerto de la
  Cruz` become `2026-11-18_10-05_Puerto-de-la-Cruz` with the photos in
  `media/`. Until then the old places stay in use.
- **Not in `~/OCW`** (the system's folders): the world cache
  (`~/.local/share/ocw/worlds/`), logs, the hosted ride's certificate,
  diagnostic reports, performance logs and the world signing keys
  (`~/.config/ocw/keys/`).

- **In `config/`** (spec 3.2.4): **`ocw.toml`**, one file with every
  local setting of this computer in sections – `[settings]` (all settings,
  below, as `[settings.audio]`, `[settings.display]`, …), `[riders]` (the local
  riders: name, weight, height, FTP; you ride as the chosen one),
  `[devices]` (remembered trainers and sensors), `[servers]` (the recent
  servers of *Join with a link*), `[start]` (the last ride, for *Ride again*) and
  `[strava]` (`auto_upload`). Edit it by hand while the app is closed; the app
  changes only the section it saves, your comments elsewhere stay.
  **`secrets.toml`** next to it (Windows: `%USERPROFILE%\OCW\config\secrets.toml`),
  readable only by you (mode 0600 on Linux and macOS; on Windows your profile
  folder is private): `[strava]` (the `client_id` / `client_secret` of your
  own Strava API app, §2.8.1; an example is in
  `packaging/secrets.example.toml`; `OCW_STRAVA_CLIENT_ID` /
  `OCW_STRAVA_CLIENT_SECRET` win over it), `[strava_token]` (its tokens),
  `[account]` (the sign-in session when the system keyring is not available)
  and `[ant]` (the ANT+ network key).
  `ocw.toml` never holds a secret, so you can share it. Also there:
  `trusted-keys.json` and `trusted-roots/` (world package trust).
- **Both files carry commented-out examples** (spec 3.2.4): the app makes
  them at its first start with a header (what the file is, where it lives,
  that the app edits it and keeps your comments) and, at the end, **every
  section and key it knows commented out**, one line each with what it is,
  its default and its values or units – e.g. in `secrets.toml`:

  ```toml
  # [ant]
  # network_key = "0A1B2C3D4E5F6071"   # The ANT+ network key: 16 hex digits from Garmin's ANT+ developer page (…); this value is a made-up placeholder; default none: ANT+ off; or enter it in Devices -> ANT+ (USB stick)
  ```

  and in `ocw.toml`, e.g. `# [settings.audio]` / `# master = 80   # …`.
  To use one, remove the `# ` before its section line and its key line (a
  section only once per file). Values in `secrets.toml`'s examples are
  **made-up placeholders**, never real keys. Files of older versions get the
  missing examples appended once at the next start (your values and comments
  stay byte for byte); a newer version adds the examples of its new keys
  the same way. A line `# ocw: no examples` in a file stops that.
- **Moving from older versions:** at the first start of a version with
  `ocw.toml`, the old files of the config folder – `settings.toml`,
  `riders.toml`, `devices.toml`, `joins.txt`, `strava.toml`,
  `strava-token.toml`, `account.json` – are read into their sections once and
  **kept as `*.bak`** (`settings.toml.bak`, …; nothing is deleted); the log
  says once what moved (`config: moved …`). An old file that appears again
  later (written by hand or an older script) replaces its section, the
  `ocw.toml` before that kept as `ocw.toml.bak`. A `--settings-file` in the old
  format is converted in place the same way.
- **In the data folder:** `rides/` (every ride and its FIT file, the training
  history), `ghosts/`, `videos/`, `routes/` (your routes: GPX imports, and
  OCW Studio's saved routes when the package folder is not writable),
  `gpx/` (GPX files offered for import), `workouts/`, `camera-paths/`,
  `host-tls/` (the certificate when you host a ride), and the studio's
  `studio/autosave/`.
- **Next to a world package:** `routes/*.ocwroute` (the routes OCW Studio's
  *Save route* writes there) and `<package>.ocwpatch` (its world patch). The
  game lists the routes of both `routes/` folders with the package's own
  (see [Which routes the game lists](#the-world-menu-changing-the-world-without-restarting)).
- **In the activities folder** (setting `activities.folder`, Menu → Settings →
  Account → Folders): each Strava (S … S) recording in its own subfolder
  `YYYY-MM-DD <place>` with its FIT file and photos, and screenshots and other
  photos in a folder per day `YYYY-MM-DD`.
- **Other places:** `OCW_CONFIG_DIR`, `OCW_DATA_DIR` and `OCW_ACTIVITIES_DIR`
  move the three folders (e.g. for tests or a portable setup);
  `--settings-file FILE` uses another config file (`secrets.toml` next to it).
  The workshop's garage and hearts (`workshop.toml`, `hearts-ledger.jsonl`;
  Training mode's own garage in `training/`) are game data in the data
  folder. The **browser app** keeps
  its settings in the browser's storage for the page (`localStorage` /
  IndexedDB), and saves recordings and photos into a folder you choose
  (Chrome, Edge) or as downloads.

## Settings and rider profiles

Settings live in the `[settings]` section of `ocw.toml` in the config folder
(see *Where OCW keeps its files* above: `~/.config/ocw/` on Linux,
`%APPDATA%\ocw\` on Windows, `~/Library/Application Support/ocw/` on macOS;
`OCW_CONFIG_DIR` or `--settings-file` choose another place). Change them with `set KEY VALUE` in the
console (saved at once), or by editing the file; `get` lists them all:

| Key | Values (default) | Applies |
|---|---|---|
| `controls.autodrive` | on / off (on): autodrive at the start of a ride | next start |
| `controls.invert_y` | on / off (off): god mode – moving the mouse up looks down | at once |
| `controls.god_flight` | plane / hover (plane): god mode flies like a plane (always forward; ↑ ↓ throttle, ← → bank) or hovers (arrows move relative to the view, the mouse turns) | at once |
| `controls.touchpad_look` | auto / on / off (auto): unicorn mode – two fingers on a touchpad turn the view and a wheel changes the speed; on: every scrolling turns the view; off: every scrolling changes the speed | at once |
| `controls.touchpad_reverse` | on / off (off): unicorn mode – the touchpad's look the other way round (natural scrolling off) | at once |
| `trainer.difficulty` | 0 to 100 (50): % of the road gradient in SIM mode | at once |
| `trainer.virtual_power` | 0 to 2000 W (200): the virtual trainer at the start (`--power`) | next start |
| `display.hud` | on / off (on) | at once |
| `display.units` | metric / imperial (metric) | at once |
| `display.fps` | on / off (off): FPS counter (top right: the real render rate over the last second and its longest frame, e.g. `58 fps  max 21 ms`) | at once |
| `display.voice_hud` | off / compact / full (compact): the voice status panel (top right, under the printed lines: the call, my microphone, I hear, who speaks; compact folds to icons when nothing changes) – see *Voice chat* | at once |
| `display.camera` | chase / side / top (chase) | at once |
| `display.night_brightness` | 0 to 50 (10): least light at night in % of daylight (0 = realistic darkness); Settings → Display | at once |
| `display.sky` | atmosphere / simple (atmosphere): Bevy's physically based haze over the land and sunlight, or none for weak GPUs; the sky itself is the same | at once |
| `display.quality` | auto / low / medium / high (auto): the graphics preset – shadows, MSAA, view distance, tree draw distance, house detail, weather particles (and the browser's pixel ratio); auto = High on the desktop and WebGPU, Medium on small devices, Low on WebGL 2 and phones; Settings → Display → Graphics (console `quality`) | at once |
| `display.bike_lights` | auto / on / off (auto): the front and rear lights of bikes with lights fitted (Workshop, slot lights) from dusk to dawn and in tunnels | at once |
| `display.orthophoto` | on / off (on): the real place's orthophoto on the ground near the roads, where the package has it (spec §14 Phase 8 T7) | at once |
| `display.ground_detail` | auto / off / low / full (auto): stones, dirt, tufts, leaves and plant bits beside the roads (to 14 m from the edge) and a very few on them; auto follows the quality preset (High all to 80 m, Medium 60 % to 55 m, Low 25 % to 35 m), low = 25 % to 35 m, full = all to 80 m (spec 4.6.2); Settings → Display → Graphics → World detail (console `ground_detail`) | at once |
| `display.road_barriers` | on / off (off): gates, bollards and barriers on the roads (section `OBST`; never solid on the road, spec §14 Phase 12 Q7) | at once |
| `display.unicorn_trail` | on / off (on): the rainbow trail behind the unicorns of god mode (console `god.trail`; not on the full Display page) | at once |
| `display.fullscreen` | on / off (off): borderless fullscreen (`--fullscreen`) | next start |
| `photographer.enabled` | on / off (on): the ride photographer (spec §2.11) – up to 5 photos of nice views per ride by a person or a drone, with a flash; Settings → Display → Graphics (console `photographer`) | at once |
| `ride.bots` | 0 to 50 (10): test riders (`--bots`) | next start |
| `ride.random_start` | on / off (on): random start point (`--random-start`) | next start |
| `activities.min_duration` | 0 to 120 (5): minutes; a ride shorter than this and than `activities.min_distance` is not saved – its FIT file, written to disk from the start, is deleted at the end ("Short ride – not saved (under 5 min and 1 km)."); 0 keeps every ride (spec 3.2.4a; every ride records, the old `ride.record` is gone) | at once |
| `activities.min_distance` | 0 to 100000 (1000): metres; see `activities.min_duration` – a ride under both limits is not saved; 0 keeps every ride | at once |
| `ride.roundabout_exit` | straight / main_road / first / random (straight): the exit of a roundabout you take in a free ride when you press nothing – straight on, the biggest road up to 45° beside straight on (your own road too if it turns off further), the first exit, or another one each time; an exit you choose and a route come first; Settings → Controls → Bots and riding aids | at once, from the next roundabout |
| `ride.collisions` | on / off (on): rider collisions – soft bumps and crashes (group rides soft bumps only; in a shared ride the host decides, `ocw-server --collisions`); Settings → Controls | at once |
| `ride.chaotic_bots` | on / off (off): bots that sometimes make mistakes (late reactions, wheel touches) that can cause crashes; Settings → Controls → Bots and riding aids | at once |
| `ride.proximity_cue` | on / off (off): a soft bell and a HUD arrow pointing at someone within 1 m beside or 2 m in front or behind (an aid; it never steers); Settings → Controls → Bots and riding aids | at once |
| `ride.hit_warning` | on / off (on): the "last moment" warning – an amber triangle about a second before a predicted hit and when the tyres slide on a wet road (it never steers); Settings → Controls → Bots and riding aids | at once |
| `display.camera_shake` | on / off (on): the chase camera shakes briefly after a crash or a hard bump (off for motion comfort; console `camera.shake`) | at once |
| `display.ui_scale` | 100 to 200 (100): the HUD's size in % (console `ui.scale`); Settings → Display → Accessibility | at once |
| `display.palette` | standard / colour-safe (standard): status colours for red-green colour blindness (console `ui.palette`) | at once |
| `display.high_contrast` | on / off (off): opaque HUD panels with white text (console `ui.contrast`) | at once |
| `display.reduced_motion` | on / off (off): no camera shake, no flashing warnings (console `ui.motion`) | at once |
| `controls.pad_confirm` | south / east (south): the gamepad's Confirm button in the menu; Back is the other | at once |
| `keys.<action>`, `pad.<action>` | a key name or two with a comma (`A`, `Up`, `PageUp`, `F5`, `Num+`, `Shift+M`, `Delete,Q`, `none`) / a pad button (`South`, `East`, `North`, `West`, `LB`, `RB`, `Select`, `L3`, `R3`, `DPadUp` …, `none`): the input mapping (`bind` lists the actions; only the changed ones are saved, in `[settings.keys]` / `[settings.pad]` of `ocw.toml`) | at once |
| `ride.damage` | on / off (off): damage – hits hurt the rider and damage the bike (only with collisions on; carried over to the next ride, repairs in the workshop; in a shared ride the host decides, `ocw-server --damage`); while on, the HUD always shows the rider's health and the bike's condition; Settings → Controls → Damage (the old `display.damage` switch is gone: a value left in `settings.toml` is reported as unknown and ignored) | at once |
| `display.gps` | on / off (on): the GPS line in the HUD, bottom left under the elevation profile (console `hud.gps`; rides on real maps and route files only; a phone's small HUD leaves it out) | at once |
| `display.navi_auto` | off / crashes / climbs / both (both): the navi switches by itself – Status for 5 s after a crash or a hit (damage on), Climb from a climb's start (≥ 500 m, ≥ 3 %) to its top; N ends it (console `hud.navi.auto`) | at once |
| `display.navi_screens` | The navi's screens in the order N goes through them (`map,ride,climb,totals,status`): each once with commas, `NAME:off` leaves one out, `own1` – `own8` are your own; at least one stays on (console `hud.navi.screens`; Settings → Display → HUD → Navi screens) | at once |
| `display.navi_ride`, `display.navi_totals`, `display.navi_own1` – `display.navi_own8` | What the screen shows: 1, 2, 4, 6 or 8 values with commas (`power_3s,heart_rate,cadence,time`; the commented examples in `ocw.toml` name all 34; console `hud.navi.fields SCREEN LIST`) | at once |
| `display.navi_max_heart_rate` | 120 – 220 bpm (190): your maximum heart rate, for the navi's heart rate zone (console `hud.navi.max_hr`) | at once |
| `display.hud_details` | on / off (off): debug – a grid ride's road blocks under the status line, the timestamp at the top right and, on a phone, the GPS line (console `hud.details`) | at once |
| `traffic.enabled` | on / off (on): traffic – the master switch; off = empty roads and sky (a shared ride's road traffic stays: the host decides it); World → Traffic | at once |
| `traffic.road` | off / light / normal / busy / lunatic (off): road traffic of the rides you decide – solo rides and the rides you host (in a shared ride the host decides, in events the organiser, races have none; `ocw-server --traffic`); desktop app only; nothing drives yet (spec 14 Phase 18, T1) | at once |
| `traffic.manners` | polite / mostly_polite / some_realism (polite): how drivers behave around riders – legal distance and no horns, an occasional honk, now and then a close pass that never touches (`ocw-server --driver-manners`); desktop app only | at once |
| `traffic.air` | off / simulated / live (simulated): aircraft in your sky, for you only (the same flights for every rider of a ride, from the server's air seed); live: the real aircraft from adsb.lol through the game server, the simulated sky while they cannot be had | at once |
| `traffic.ufo` | off / rare / often (off): UFOs, for you only; never in events | at once |
| `traffic.sound` | on / off (on): the sounds of vehicles and aircraft | at once |
| `traffic.live_road` | on / off (off): live traffic data where a world has a source – Tenerife: the DGT's closures, roadworks and reported jams in the road traffic ("Fuente: DGT"); greyed elsewhere; desktop app only | at once |
| `weather.physics` | on / off (on): the weather changes the physics – wind, air density, wet and icy roads; the trainer gets the wind (in shared rides the host decides, in events the organiser); World → Weather → Custom | at once |
| `audio.master` | 0 to 100 (80): master volume in %, scales every bus | at once |
| `audio.effects` | 0 to 100 (80): game sounds (bike, wind, tyres, menu, event and workout cues) | at once |
| `audio.others` | 0 to 100 (80): the other riders' bikes (bots, remote riders), a part of the effects (master × effects × others) | at once |
| `audio.music` | 0 to 100 (60): music (none yet; not on the Audio page until there is) | at once |
| `audio.voice` | 0 to 100 (100): voice chat (Phase 6) | at once |
| `audio.mute` | on / off (off): mute all sound | at once |
| `audio.output` | a device name from `audio.devices`, or `default` (default) | at once |

```toml
[display]
units = "imperial"
camera = "side"

[ride]
bots = 2

[audio]
master = 70
output = "USB Audio Device, USB Audio"
```

**Audio** (spec §3.3): every sound is synthesised by OCW itself – wind rising
with the speed, the tyres on asphalt, gravel and grass, the freewheel ticking
while you coast, the chain at your cadence (estimated from the power without a
cadence sensor), menu clicks, the event countdown beeps and finish chime, the
workout step cue. A bus's loudness is master × bus, both on a squared curve
(50 % ≈ -12 dB). The output device is saved by name; when it is missing (USB
headset unplugged) the default device plays and the saved one is taken again
as soon as it is back (the device list is re-read every 3 s). Without any
output device (headless runs, CI) the app runs silently and logs
`audio: no audio output: …`; `--no-audio` (and frame capture with `--capture`)
opens none. Videos still get the sound: frame capture renders it exactly in
step with the frames into `DIR/audio.wav`. The other riders' bikes are heard
around the own rider's head (stereo by direction, fading with distance, gone
beyond about 70 m; the nearest 8 each with their own sound, the rest as one
group layer). *Settings → Audio* has the volumes (master, effects, other riders,
voice; Enter plays a test sound on that bus), Mute and the Output (← / → step through `default` and the
devices).

Precedence: defaults < `settings.toml` < `autoexec.cfg` < command-line options.
Command-line options and `set --temp` hold only for the session and are never
saved. Unknown keys are kept in the file (and reported at the start); an
invalid value (wrong type, out of range) is reported and the default used. A
file that is not valid TOML is left alone: the app then uses the defaults and
saves nothing.

**Rider profiles** are in `riders.toml` next to `settings.toml`: name, weight
(30–200 kg; values outside are clamped), optional height and FTP, and which
rider is chosen, and each rider's bike and look. The chosen rider's weight is
the rider mass of the physics: it goes to the server when joining (the server
clamps it again) and, plus the bike's mass, to the trainer as SIM mass (Wahoo
trainers; FTMS has no field for it). Without profiles you ride as `Rider` with
75 kg on the standard road bike. Changes apply from the next start (R
restarts).

```toml
active = "Alex"

[[rider]]
name = "Alex"
weight_kg = 78.0
height_cm = 182.0
ftp_w = 250
bike = "road-aero"        # optional, see below
frame_color = "#1E88E5"   # optional colours, #RRGGBB
jersey_color = "#FF1472"
helmet_color = "#F2F2EE"
kit = "band"              # plain, band or sash
```

**Bikes** (spec §2.5): the bike names one of a small set of curated physics
profiles; the client sends only its id, the server takes drag, rolling
resistance, bike mass and drivetrain efficiency from its own table (an
unknown id rides the standard road bike). At 250 W on flat asphalt they are
within ±3 % of the road bike's speed (±5 % on a 6 % climb); off the asphalt
wider tyres feel less of the gravel's and grass's rolling resistance, which
also goes to the trainer in SIM mode.

| `bike` | Model | Bike mass | CdA | Crr | Off-road |
|---|---|---|---|---|---|
| `road` (default) | Road – standard: drop bars | 8.0 kg | 0.320 m² | 0.0040 | full |
| `road-aero` | Road – aero: deep rims | 8.6 kg | 0.305 m² | 0.0040 | full |
| `road-climbing` | Road – climbing: light frame | 6.8 kg | 0.330 m² | 0.0040 | full |
| `tt` | Time trial: aero bars, disc wheel, aero helmet | 9.2 kg | 0.295 m² | 0.0039 | 130 % |
| `gravel` | Gravel: drop bars, 40 mm tyres | 9.0 kg | 0.325 m² | 0.0045 | 50 % |
| `mtb` | Mountain bike: flat bar, 60 mm tyres, suspension fork | 11.0 kg | 0.330 m² | 0.0048 | 30 % |

*Off-road* is the share of a rough surface's extra rolling resistance the bike
feels (gravel is 2.5 ×, grass 6 × the road bike's asphalt value). Colours and
kit are cosmetic only: the other riders see them (bots ride varied bikes and
colours), the physics never does.

Each bike is a 3D model (`artwork/3dmodels/bikes/bike-<bike>.glb`) with the rider on
it (`riders/rider-body.glb`), in the frame, jersey and helmet colours (your own rider wears
a cotton cap). The wheels turn with the speed and the legs with your cadence
(others at a typical cadence); riders sit up on the tops on climbs from 4 %,
stand on the pedals from about 8.5 % and in sprints (650 W and more) with the
bike rocking under them, and stop pedalling with the cranks level when they
freewheel. Riders more than 40 m from the camera are drawn with a simpler
model.

Manage them in the in-game menu (Esc / Start): *Settings → Account → Rider
profiles* (or `menu workshop-page`) lists them, chooses who rides (*Ride as
this rider*) and edits them (weight, height, FTP with ← / →; add, delete); the
bike, its numbers, the colours and the kit are in the workshop (*My bikes*,
*Frame & paint* with *Your colour* under *More*, *Jersey*, *Helmet & cap*);
and the other *Settings* pages (Controls, Trainer, Audio, Display, Voice; the
Strava account page is under *Navi → Strava*, also reachable as a tab) change the
settings above with ← / → (D-pad) and Enter (A); Q / E (LB / RB) switch between
these pages. In the console: `riders.add` / `riders.edit` (also `--rename`,
`--bike`, `--frame-color` …) / `riders.select`, e.g.
`riders.edit Alex --bike gravel --frame-color #43A047 --kit sash`.

### World time and the time machine

The world shows the local time of the rider's place **in the virtual world**
(its time zone and daylight saving time, spec §14 Phase 9), with the sun where
it is there: a rider in Tokyo riding Liechtenstein at 14:00 sees 06:00 in Vaduz
in winter. The HUD's main line ends with the world clock (`☼ 18:42`, `◐` in the
twilight, `●` at night; `x600`, `paused`, `fixed` or `+2 h` when the time
machine runs). The time zone comes from the world package (section `TZID`,
set by `world-builder package`, `--time-zone` overrides); older packages and
route files use the zone of their origin (`Europe/Vaduz` for Liechtenstein,
`Europe/Berlin` for the Black Forest, `Atlantic/Canary` for Tenerife, else the longitude's zone), the test
routes are in Vaduz. The sun lights the scene from its real position, warm at
sunrise and sunset; the night is dark but never black (`display.night_brightness`,
Settings → Display, default 10 % of daylight).

The night sky has no stars (a star catalogue with a fitting licence is still
open, spec §14 Phase 9 Q7), but everything else of it: the **moon** in its real
place and phase (the moon's series of Meeus, within a few minutes of the
published full and new moons), its bright limb towards the sun, earthshine on
the dark part, rising and setting; at night it is the scene's light – bluish,
weak at a crescent, with soft shadows around full moon. **Planets** (Mercury,
Venus, Mars, Jupiter, Saturn, within arc minutes) appear as points of light as
the twilight deepens, Venus first. The **Milky Way** is a procedural band along
the galactic plane (own work, no photo), visible only in a dark, moonless sky
away from towns. **Street lamps** stand along lit roads (OSM `lit`, section
`LITR` of the world package; roads without the tag are lit in towns by land
use), their heads glow at night and the nearest light the road in warm pools;
some windows light up (warm, each room its own light, some houses dark), towns spill an orange **sky glow** above the horizon.
**Bike lights** are a part (*Workshop*, slot *lights*): riders with lights
fitted switch them on from dusk to dawn and in tunnels (`display.bike_lights`).

*World → Time* (the time machine; and the console command `time`) sets the date and time
(1900–2100), the time speed (paused, x1, x10, x60, x600) and presets (sunrise,
golden hour, noon, sunset, blue hour, midnight, the solstices, the nights of
the next full and new moon). The game server
owns the clock: solo you set it, in a shared ride only the host (the rider
connected longest; `ocw-server --time-control host|anyone|nobody`). Each ride
starts at the real time.

**Seasons** follow the world date and the altitude (spec §14 Phase 9 S8): a
degree-day model of the place's climate (regions: the Alpine Rhine valley, the
Black Forest, the Canary Islands, else a climate by latitude) lets deciduous
trees leaf out, colour and go bare (bare trees show their branches; larches
turn golden), conifers stay green; meadows turn from winter straw to green
(and dry out in hot dry summers), fields go through their crop calendar
(cereals green, golden, stubble, ploughed and sown again; maize sown in May,
harvested in October); and the climatological snow line by date and altitude
whitens meadows, trees and roofs (the roads stay cleared) – snow the weather
lets fall adds to it. Spring comes about four days later per 100 m: on 1 May
Vaduz is in fresh green while Malbun (1600 m) is still bare and white in
patches. Console: `season` (the season at the rider), `season.fx off` (summer
without snow, for comparisons).

### Weather

The session has **one weather, owned by the game server** like the world clock
(spec §14 Phase 9 S4): clouds (cumulus heaps, a grey stratus deck, cirrus,
thunder clouds), rain, drizzle, snow, sleet and hail with their intensity, fog,
wind with gusts, temperature, humidity, pressure and lightning – extremes
included (gales, cloudbursts, hail, heavy snow, dense fog). It is clear until
someone changes it (real weather comes later). What you see and hear:

- **Light:** overcast is flat light without hard shadows and a grey sky; storms
  are dark; under broken clouds the sun comes and goes as the heaps drift by.
- **Clouds** drawn per type in the sky, drifting with the wind; on high
  mountains you look down on them; riding into a low cloud is fog.
- **Fog** with its real visibility (fog plus rain or snow): dense fog swallows
  the road after a few dozen metres.
- **Rain, snow and hail** around you, slanted by the wind and your speed;
  **wet roads** darker and glossy, **puddles** in the hollows in heavy rain,
  **spray** behind the wheels; **snow** on the meadows, roofs and trees when it
  is cold (the roads stay cleared).
- **Trees** lean and sway in the wind and its gusts.
- **Lightning** lights the clouds and the land, near strikes show their channel,
  the **thunder** follows three seconds per kilometre later.
- **Sound:** rain (louder the harder it falls), drops on the helmet, hail
  knocking, gusts, tyres hissing on a wet road, thunder cracking and rumbling.

Solo you set the weather, in a shared ride only the host (`ocw-server
--weather-control host|anyone|nobody`), in an event its organiser.

**Weather physics** (spec §14 Phase 9 S6; on by default) makes the weather
change the ride, not only its look. The game server computes it, and your
app's prediction uses the same inputs:
- **Wind:** the 10 m wind is brought down to rider height, with its gusts. A
  headwind along your direction of travel slows you and a tailwind pushes;
  a pure crosswind changes nothing along the road. Tunnels shelter you, and
  the draft behind a rider moves to the lee side.
- **Air density** comes from the temperature, pressure and humidity, and
  thins with the altitude.
- **The road:** a wet, flooded, slushy or icy road rolls heavier and grips
  less. The grip caps your lean and your corner speed. Lean beyond it and
  the bike skids: you slow and wobble, and at full slip the rider slides
  out and falls ("slid out"). Crashes come at lower speeds on a slippery
  road. Autodrive never skids and brakes earlier there.
- **HUD:** a wind arrow and label, e.g. "↓ headwind 18 km/h" (↑ tailwind, ←
  / → wind from the side), in the desktop and the browser app.
- **Trainer:** in SIM mode it gets the wind. FTMS trainers with simulation
  parameters and Wahoo trainers get the headwind and the wind coefficient.
  Trainers with only an incline target get a gradient with the wind folded
  in. The virtual trainer takes the wind like a real one.

Switch it with `weather.physics on|off` (this ride and the next ones:
saved as the setting `weather.physics`), `weather physics on|off` (this
ride only) or the *Weather physics* row on *World → Weather → Custom* (the
wind and temperature page). In a shared ride the
host decides (`ocw-server --weather-physics on|off`, default on). In an
event the organiser decides, and it is off unless they turn it on:
`event race --weather-physics on`.

**The weather machine** (menu *World → Weather*, spec §14 Phase 9 S5; with
keyboard, mouse, gamepad or touch – the value rows' ‹ › arrows can be clicked
or tapped):

- *Mode*: fixed, simulated (fronts and showers from the seed) or real.
- *Real weather* (S7): today's weather at your place in the world, fetched by
  the game server (never by your app: your position stays private; the
  server asks for a 0.1° grid cell and a 200 m height band) from open data –
  **MeteoSwiss** (stations in Switzerland and Liechtenstein), **DWD**
  (stations in Germany), **MET Norway** (forecast, worldwide) and
  **Open-Meteo** (forecast worldwide; history since 1940 from ERA5). The page
  has *Real weather* on / off, the *Data source* (Automatic – the regional
  network, then MET Norway, then Open-Meteo – or one provider; one that
  does not cover the place falls back to Automatic with a note) and *Ride a
  day*: famous days (Storm Lothar 1999, Kyrill 2007, Vivian 1990, the 2003
  heatwave, the January 2019 snow) – Enter sends the time machine to that
  day and the weather is that day's at the place (ERA5). The credit
  (*Weather: MeteoSwiss, MET Norway, CC BY 4.0*) is shown under the title
  and in the HUD. Answers are cached on the server (stations 10 min,
  forecasts 30 min, history a week), a failing provider is replaced by the
  next one, and without network the last weather stays – or, with none yet,
  the simulation runs with a note. Real weather follows the world clock: set
  the time machine to a past date and the weather is history. Local rides
  start in real weather (setting `weather.real`, on; `--real-weather
  false` or the page turns it off; screenshot and capture runs start
  without it); `weather.provider` keeps the data source.
- *Presets*: the 17 presets as a grid with icons (the arrows move in two
  directions, the weather now is framed); Enter applies one.
- *Custom*: cloud cover and type, precipitation and its intensity, fog, and
  on a second page wind, gusts, direction and temperature. Every step stays
  within the editor's ranges (and the server clamps again).
- *Transition*: instant, 1, 5 or 15 minutes – presets, custom changes and the
  random weather take that long to arrive.
- *Random weather*: a weather from the seed (← / → change it; the same seed,
  the same weather).

What you may not change (a guest in a shared ride, an event's weather) is
shown dimmed, with who sets it under the title. Organisers give an event its
weather: `event race --weather thunderstorm`, `--weather rain temp=5`,
`--weather custom snow=2 temp=-3`, `--weather random 7` or `--weather auto 3`
(the simulation); it is shown in the event's info and nobody can change it
until the event is over.

From the console:

```text
weather                       the weather now, the road, who sets it
weather.status                everything: where it is going, mode and seed, ground
weather.list                  the presets, the custom fields, the transitions
weather thunderstorm          a preset at once
weather heavy-rain in 2m      a transition over two minutes
weather rain temp=5 in 5m     a preset with some fields changed
weather rain=6 wind=12 dir=SW clouds=90%   change fields
weather random 42 in 1m       a random weather from a seed
weather wet=1 snowcover=0.5   the road's wetness, the snow on the ground
weather auto 7                the weather simulation: fronts and showers
weather fixed                 stop the simulation, keep the weather it heads to
weather strike 1500           a lightning strike 1.5 km away (test)
weather.transition 5m         the weather machine's transition (instant, 1m, 5m, 15m)
weather.seed 42               the seed of its random weather and simulation
weather real                  real weather at your place (the data source of weather.provider)
weather real metno            ... from MET Norway (automatic, meteoswiss, dwd, metno, open-meteo)
weather.real off              real weather off, also for the next rides (saved)
weather.provider dwd          the data source of real weather (saved)
weather day lothar            ride a day: the time machine to Storm Lothar, ERA5's weather
weather day 2003-08-08 15:00  any day 1940-2100 (history from ERA5; future: the forecast's end)
weather.days                  the days of "Ride a day"
weather.fx particles 10000    fewer particles (weak GPUs; 0 = none)
weather physics off           the weather no longer changes the physics in this ride
weather.physics off           ... and in the next rides (saved)
weather.physics               on or off, and what it does at the rider now (wind, air, grip, rolling)
```

Historic weather could also come straight from the Copernicus Climate Data
Store (ERA5 and ERA5-Land, CC BY 4.0 – "Contains modified Copernicus Climate
Change Service information"): a free CDS account, the `cdsapi` client on our
build infrastructure downloading GRIB/NetCDF per region and day into the
server's cache. OCW uses Open-Meteo's historical API (ERA5-based, CC BY 4.0,
free for non-commercial use) instead, which needs no account.

## Console commands

Open the console with `` ` `` or F12; `help` lists the commands, `help NAME`
shows one. *Dev* commands need the in-process local server (always the case
for now). ↑ / ↓ go through the history, Esc closes the console.

**Tab completes** the word before the cursor, in the desktop and the browser
app (spec §2.9): command names, subcommands, `--flags` and the values a command
knows – setting keys and values (`set display.u` Tab → `set display.units `,
Tab again → `imperial` / `metric`), world ids (`world switch`), weather presets,
fields and data sources, time presets, `camera.path` actions and saved paths,
quality levels, `help COMMAND`. One candidate is inserted with a space after
it. Several: their common beginning is inserted and they are listed under the
input line; each further Tab inserts the next one (Shift+Tab the previous),
typing anything ends the list. Names with spaces go in quotes. Only commands
you can run are offered (no *Dev* commands on a remote server).

| Command | What it does |
|---|---|
| **General** | |
| `help [COMMAND]` | List commands, or show help for one |
| `console [open\|close\|toggle]` | Open, close or toggle the console |
| `console input TEXT`, `console tab` | Type TEXT into the console's input line; press Tab (completion from scripts and tests) |
| `clear` | Clear the console output |
| `echo TEXT` | Print text |
| `exec FILE` | Run the commands in a file, one per line |
| `fps [on\|off]` | Show or hide the FPS counter (this session; `set display.fps on` keeps it) |
| `hud [on\|off]` | Show or hide the HUD |
| `hud.units metric\|imperial` | Speed and distance in km/h and km, or mph and miles |
| `set [--temp] KEY VALUE` | Change a setting and save it in `settings.toml` (`--temp`: this session only); see [Settings](#settings-and-rider-profiles) |
| `get [KEY]` | Show all settings with where their value comes from, or one with its range and description |
| `hud.profile [on\|off]` | Show or hide the elevation profile of the road ahead (bottom left; on by default) |
| `hud.gps [on\|off]` | Show or hide the GPS line (bottom left, under the profile; on by default; not on a phone's small HUD; setting `display.gps`) |
| `hud.navi [next\|map\|ride\|climb\|totals\|status\|own1-own8\|NUMBER]` | The navi's screens that are on; `next` as N: after the last the navi hides |
| `hud.navi.screens [LIST]`, `hud.navi.fields SCREEN [LIST]`, `hud.navi.max_hr [BPM]` | The navi's screens and their order, a screen's values, the maximum heart rate for the zone (settings `display.navi_…`; `set` saves them) |
| `hud.navi.reset` | The navi's screens and fields back to the defaults, saved |
| `hud.navi.auto [off\|crashes\|climbs\|both]` | When the navi switches by itself (setting `display.navi_auto`) |
| `hud.details [on\|off]` | Show or hide the HUD details: a grid ride's road blocks, the timestamp, on a phone the GPS line (debug; off by default; setting `display.hud_details`) |
| `screenshot [PATH]` | Save a screenshot of the window (default `screenshot.jpg`: JPEG quality 90 with its time in EXIF; a `.png` path gives PNG) |
| `reset` | Start everything again as at program start (key R); the ride is saved first |
| `video [start\|stop\|toggle]` | Record the window as an MP4 (key V; needs `ffmpeg`) |
| `menu [open\|close\|toggle\|up\|down\|left\|right\|select\|back\|tab-next\|tab-prev]` | Open, close or drive the in-game menu (Esc / Start); `menu navi` opens Settings → Display → HUD → Navi screens |
| `quit` | Exit the app |
| **Time and sky** (spec §14 Phase 9) | |
| `time` | The world time at your place in the world (its zone and DST), the clock's mode and speed, the sun and the moon, and who sets the time |
| `time HH:MM` \| `time YYYY-MM-DD [HH:MM]` | Time machine: this local time today, or that date (keeping the time of day), years 1900–2100 |
| `time +2h` \| `time -30m` \| `time +1d` | Move the world time (keeps the mode; real time becomes an offset) |
| `time offset +3h` \| `time real` | Real time plus an offset, or back to real time |
| `time speed 1\|10\|60\|600` \| `time pause` \| `time play` | Time speed (x600: a day in 2.4 minutes) |
| `time sunrise\|golden-hour\|noon\|sunset\|blue-hour\|midnight\|summer-solstice\|winter-solstice\|full-moon\|new-moon` | Presets at your place on the current world date (solstices keep the time of day; `full-moon` / `new-moon`: the local midnight nearest to the next full / new moon) |
| `sky` | Sun azimuth / elevation, the light, the moon (phase, place), the planets above the horizon and the light pollution at the rider |
| `camera.look AZ [EL]` \| `camera.look off` | Look at the sky from just behind the rider: azimuth (0 = north, 90 = east) and elevation in degrees (the moon, a planet, the Milky Way); `off` returns to the chase camera |
| `camera.fov DEG` \| `camera.fov default` | The ride camera's vertical field of view (10–120°; default 45°), e.g. a phone photo's to repeat it in a scene |
| `camera.aim YAW [PITCH]` | Turn the chase camera's view off the rider by YAW (right +) and PITCH (up +) degrees (±60°), so the rider stands where a photo has them; `camera.aim 0 0` looks at the rider again |
| `sky.night PERCENT` \| `sky.mode atmosphere\|simple` \| `sky.dome on\|off` \| `sky.backing on\|off` \| `sky.lights auto\|on\|off` | This session's night brightness, sky and bike lights (the `display.*` settings keep them); for comparisons `sky.dome off` draws the atmosphere's own sky, or the simple sky as one flat colour, and `sky.backing on` puts the old flat colour behind the atmosphere's |
| `weather` \| `weather list` | The weather now (condition, intensity, visibility, temperature, wind, the road's wetness, puddles, snow cover, the mode, who sets it), or the presets |
| `weather PRESET [in T]` | A preset (`clear`, `fair`, `cloudy`, `overcast`, `fog`, `mist`, `drizzle`, `light-rain`, `rain`, `heavy-rain`, `thunderstorm`, `hail`, `snow`, `heavy-snow`, `sleet`, `windy`, `storm`) at once, or as a transition over T (`90`, `30s`, `5m`) |
| `weather FIELD=VALUE... [in T]` | Change fields: `clouds=0-1`, `type=cumulus\|stratus\|cirrus\|cb`, `base=M`, `rain\|drizzle\|snow\|sleet\|hail=MM_H`, `precip=none`, `fog=M`, `wind=M_S`, `gust=M_S`, `dir=DEG\|SW`, `temp=C`, `humidity=0-1`, `pressure=HPA`, `lightning=PER_MIN`; the ground: `wet=0-1`, `puddles=0-1`, `snowcover=0-1` |
| `weather PRESET FIELD=VALUE... [in T]` \| `weather random [SEED] [in T]` | A preset with fields changed; a random weather from a seed (spec §14 Phase 9 S5) |
| `weather auto [SEED]` \| `weather fixed` \| `weather strike [DIST [BEARING]]` | The weather simulation (fronts, showers) from now; stop it (the weather it heads to stays); a test lightning strike |
| `weather.status` \| `weather.list` | Everything about the weather (where it is going, mode and seed, visibility, lightning, ground, who sets it, an event's lock); the presets, custom fields and transitions |
| `weather.transition [T]` \| `weather.seed [N]` | The weather machine's transition (instant, 1m, 5m, 15m, any time) and the seed of its random weather / simulation |
| `weather real [SOURCE] [in T]` | Real weather from the providers at your place and the world clock's moment, fetched by the game server (spec §14 Phase 9 S7); SOURCE: `automatic` (MeteoSwiss / DWD stations, MET Norway, Open-Meteo), `meteoswiss`, `dwd`, `metno`, `open-meteo` |
| `weather.real [on\|off]` \| `weather.provider [SOURCE\|next\|prev]` | Real weather in this ride and the next ones, and its data source (both saved: settings `weather.real`, `weather.provider`) |
| `weather day NAME\|DATE [TIME]` \| `weather.days` \| `weather.day [N]` | Ride a day: the time machine to that day (`lothar`, `kyrill`, `vivian`, `heat-2003`, `snow-2019`, `today`, or `YYYY-MM-DD HH:MM`) and real weather (history from ERA5); the list; the day of the menu's row |
| `weather.fx clouds\|particles\|spray\|bolts on\|off\|N` | What of the weather is drawn (particles: the budget, default 40000) |
| `weather physics [on\|off]` \| `weather.physics [on\|off]` | Whether the weather changes the physics (wind, air density, the road's grip; spec §14 Phase 9 S6): this ride / also the next ones (saved); without an argument: what it does at the rider now |
| `season` \| `season.fx on\|off` | The season at the rider (spec §14 Phase 9 S8): deciduous leaves, grass, cereal and maize stage, the climatological snow cover and snow line, the degree days; seasons drawn or not (off: summer without climatological snow) |
| **Audio** (spec §3.3) | |
| `audio.volume master\|effects\|others\|music\|voice PERCENT` | Set a volume for this session (`set audio.effects 60` also saves it) |
| `audio.mute [on\|off\|toggle]` | Mute or unmute all sound (`set audio.mute on` saves it) |
| `audio.output NAME\|default` | Play on this output device (`set audio.output "NAME"` saves it); a missing device falls back to the default until it appears |
| `audio.devices` | List the output devices (`*` = playing now) and read the list again |
| `audio.status` | The output playing now and the mix |
| `audio.play SOUND` | Play a sound: `move`, `value`, `confirm`, `back`, `beep`, `go`, `finish`, `step`, `shift`, `bump`, `crash`, `remount`, `proximity`, `test`, `test-music`, `test-effects`, `test-voice`, `test-others` |
| **Rider** | |
| `rider.autodrive on\|off` | Autodrive (key A) |
| `rider.wild on\|off` | Wild mode (W) suspends guidance and turns off autodrive. Events require host permission. |
| `ground_detail [auto\|off\|low\|full]` | The ground detail beside and on the roads (`display.ground_detail`; `on` = auto); without an argument: share, distance, chunks and bits drawn |
| `road_barriers on\|off` | Draw the gates, bollards and barriers on the roads (`display.road_barriers`; they are never solid there) |
| `rider.lean DEGREES` | Lean into a curve (positive = right, 0 = upright; manual steering) |
| `rider.steer METRES` | Autodrive line: lateral position on the road (positive = right) |
| `rider.state` | Print your rider's state |
| `riders.list` | Rider profiles (`*` = chosen for the next start) and who rides now |
| `riders.add NAME [--weight KG] [--height CM] [--ftp W] [BIKE OPTIONS]` | Add a rider profile (weight default 75 kg) |
| `riders.edit NAME [--weight KG] [--height CM] [--ftp W] [--rename NEW] [--no-height] [--no-ftp] [BIKE OPTIONS]` | Change a rider profile; bike options: `--bike road\|road-aero\|road-climbing\|tt\|gravel\|mtb`, `--frame-color`, `--jersey-color`, `--helmet-color` `#RRGGBB`, `--kit plain\|band\|sash` |
| `riders.remove NAME` | Delete a rider profile |
| `riders.select NAME` | Choose who rides (Workshop); applies from the next start |
| `workshop [open\|close\|left\|right\|up\|down\|select\|back\|slot-next\|slot-prev\|compare\|action\|reset\|orbit DEG\|zoom STEPS\|mirror\|bench\|plus]` | Open, close or drive the workshop scene (menu: Workshop; `bench` / `plus`: *My bikes*) |
| `workshop.ride_window on\|off` | The live ride window in the workshop |
| `workshop.mirror on\|off` | The mirror's reflection in the changing corner (off: a direct front view) |
| `character [--build B] [--skin N] [--face N] [--hair N] [--hair-colour #RRGGBB] [--glasses N] [--lens L] [--glasses-frame #RRGGBB\|standard]` | Your rider's character: free choices, never physics (no options: show it) |
| `kit.design [--pattern P] [--jersey #] [--second #\|auto] [--third #\|none] [--number N\|none] [--helmet-pattern on\|off] [--shorts\|--socks\|--shoes\|--gloves #\|standard] [--helmet #] [--helmet-finish gloss\|matte] [--shoe-finish gloss\|matte]` | The jersey designer (Phase 8 T6, free): pattern (plain, band, sash, stripes, chevrons, gradient), colours, race number, kit colours, finishes (no options: show it) |
| `hearts` | Your hearts and the last ledger lines |
| `hearts.grant N` | *Dev:* grant hearts (tests, screenshots; local server only) |
| `workshop.parts [SLOT] [--bike ID]` | The parts that fit a bike, with prices |
| `workshop.buy PART [--bike ID]` | Buy a catalogue part with hearts and fit it (kit: wear it) |
| `workshop.equip ITEM [--bike ID]` / `workshop.unequip SLOT [--bike ID]` | Fit an owned part / back to the base part |
| `workshop.sell ITEM` | Sell a part (full price before its first ride, half after) |
| `workshop.repair PART\|all [--bike ID]` | Repair a damaged part (`front_wheel`, `rear_wheel`, `front_tyre`, `rear_tyre`, `drivetrain`, `cockpit`, `frame`) or all of them for hearts: `ceil(price × (1 − condition) × 0.3)` |
| `workshop.damage PART\|rider PCT [--bike ID]` | *Dev:* set a part's condition (or the injury) in the garage (tests, screenshots) |
| `workshop.paint #RRGGBB\|carbon\|default [--bike ID\|--own]` | Paint a frame (free; `carbon`: bare carbon under a clear coat); `--own`: your own colour, on every bike without a paint |
| `bikes.list` / `bikes.select ID [--now]` | Your garage / the bike on the stand (applies when the workshop closes) |
| `bikes.buy FRAME [--with PART]...` | Buy a frameset as a new bike on a new hook (base parts); `--with`: a complete build at the sum of the prices |
| `bikes.sell ID` | Sell a bike bought at the bench (the frameset's and its parts' refunds; not a starter bike, not the last one) |
| `bikes.hang ITEM` | Hang a spare frameset from the shelf on a new hook, as a bike with the base parts |
| `rider.gps` | Your rider's GPS position (also bottom-left in the HUD; route files and world packages only; also in the browser), with a copyable `lat, lon` line |
| `teleport KM` | *Dev:* move your rider to a distance on the route (free ride: along the path, taking default exits). On a route that ends, a distance past the end moves you to the end, where riders stop, and the reply says so; a loop takes any distance (laps on) |
| `teleport.xz X Z` | *Dev:* free ride: move to the road nearest local x / z metres |
| `ride.turn left\|right\|straight\|default\|+\|-\|N` | Free ride: choose the exit at the next junction |
| `ride.uturn` | Free ride: turn round (key U) |
| `ride.junction` | Free ride: show the next junction's exits (and the route's) |
| `ride.rejoin` | Route ride: back to the route after leaving it (key J) |
| `ride.route` | Route ride: name, progress and whether you are on the route |
| `ride.roundabout_exit straight\|main_road\|first\|random` | The exit of a roundabout when you press nothing (free ride; `set ride.roundabout_exit first` keeps it) |
| `ride.collisions on\|off` | Collisions (spec §14 Phase 12; `set ride.collisions off` keeps it); the server answers, in shared rides only the host may |
| `ride.chaotic_bots on\|off` | Bots that sometimes make mistakes |
| `ride.proximity_cue on\|off` | The proximity cue (bell and HUD arrow) |
| `ride.hit_warning on\|off` | The "last moment" warning (an amber flash before a hit or a slide) |
| `ride.crashes` | The collision rules in force, your crash state and the last crashes |
| `ride.damage [on\|off]` | Damage on or off (spec §14 Phase 12E; the host decides in shared rides); without an argument: your rider's and bike's condition, the damaged parts |
| `ride.repair` | Stop and mend a puncture now (30 s) instead of riding on slowly |
| `dev.damage rider\|PART PCT \| puncture_front \| puncture_rear \| chain \| reset` | *Dev:* stage damage for your rider (local server, `ride.damage on`) |
| `dev.bump` | *Dev:* the nearest other rider bumps into you from the side (a soft bump) |
| `dev.crash` | *Dev:* the nearest other rider cuts in front of you: a wheel touch, you fall (ragdoll, remount) |
| `dev.bot_bike BOT [--bike P] [--parts ID… \| --best] [--power W] [--lane M] [--name N]` | *Dev:* a bot's bike and parts (`--best`: the capped best build), steady power, fixed lane and name – compare a stock and an upgraded bike side by side |
| `net.stats` | Connection statistics |
| `worlds.info` | The loaded world package: id, version, content hash, trust, credits |
| `worlds.list` | World packages in the local cache, with their trust state |
| `worlds.verify [PATH\|ID]` | Verify a world package's hashes and signature (default: the loaded one) |
| `world list` | The worlds you can ride (cache, `--world` and the packages next to it, data folders), numbered, with id, version, size, signature state, routes, parts; broken ones with the reason |
| `world info` | The world ridden now: package, area, elevation, data sources with their notices, routes, time zone, sun and twilight times |
| `world switch N\|ID\|NAME\|PATH` | Ride another world without restarting (its first route, else a free ride; a test route: `hills`, `loop`); in a shared ride the host asks the server |
| **Events** (spec §2.3) | |
| `event race [--laps N\|--km X] [--bots N] [--physics MODE] [--weather W...] [--weather-physics on\|off] [--damage on\|off] [--dnf-injured] [--neutral-service] [--service-s S] [--collisions off\|soft\|full] [--aids on\|off] [--chaotic-bots on\|off] [--time-limit MIN]` | Race from the start formation to the finish (default 1 lap / 5 km; the organiser's rules (spec §14 Phase 12 K6, see *Events*): collisions, riding aids, chaotic bots, the time limit, the neutral service's wait S; the organiser's damage rules – damage on or off, DNF when badly injured, neutral service: a spare bike and a 30 s service stop (spec §14 Phase 12E), also for `group` and `tt`; MODE: `profile` – the default, only the frame's profile counts –, `open` – parts count, capped –, `equal`; W: the organiser's weather – `PRESET [FIELD=VALUE...]`, `custom FIELD=VALUE...`, `random SEED`, `auto SEED` –, fixed for the event; also for `group` and `tt`) |
| `event group [--watts W] [--bots N] [--physics MODE]` | Group ride: bots hold the pace and regroup (default mode `profile`) |
| `event tt [--laps N\|--km X] [--physics MODE]` | Time trial alone against your ghost (default mode `open`) |
| `event status` | The event, your HUD lines and the standings |
| `event cancel` | End the event (everyone rides on) |
| `event dismiss` | Close the results panel (Esc / A) |
| **God mode** (spec §14 Phase 13) | |
| `god [on\|off\|toggle\|back\|status]` | Fly as a unicorn (G), land on the road below (G again), fly back (`back`, Shift+G), or show the flight |
| `god.view flight\|first` | The flight camera behind the unicorn, or first-person from its head (C) |
| `god.pose X Z HEIGHT [YAW] [PITCH]` | Dev: move the unicorn to local X,Z metres, HEIGHT above the ground, heading YAW degrees (0 = north, 90 = east), PITCH up |
| `god.cruise FORWARD [CLIMB] [TURN]` | Dev: fly by itself (−1 … 1, turn in deg/s, positive = left; `god.cruise 0` stops) – scenes and videos |
| `god.inspect [on\|off]` | The inspection panel (I); without an argument: what the middle of the view points at |
| `god.pin`, `god.pins [list\|clear]` | Put a pin where the middle of the view points (B); list the pins with coordinates and `--start X,Z`, or remove them |
| `ride.riders` | The riders of the ride and who of them flies in god mode |
| `god.trail on\|off`, `god.invert on\|off` | The rainbow trail; invert the mouse's Y (settings `display.unicorn_trail`, `controls.invert_y`) |
| `god.touchpad [auto\|on\|off]`, `god.touchpad_reverse on\|off` | Two fingers on a touchpad turn the unicorn's view (settings `controls.touchpad_look`, `controls.touchpad_reverse`) |
| `god.scroll X Y [SECONDS]` | Dev: scroll with two fingers as a touchpad does (pixels per second) – scenes and videos |
| `god.pointer X Y [SECONDS]` | Dev: move the mouse pointer over the window (pixels per second) – scenes and videos |
| **Camera** | |
| `quality [auto\|low\|medium\|high\|quest1\|vr]` | The graphics preset for this session (`set display.quality` saves it); without an argument: what runs and why (spec §14 Phase 10 B7); `vr` is the PC headset preset (`auto` picks it with `--vr`), `quest1` the Quest 1's in WebXR |
| `vr [status\|recentre\|mirror [eye\|both\|chase]\|reconnect\|computer size PERCENT\|computer tilt DEG\|look-down DEG [NEARER]]` | VR (spec §14 Phase 11): the session, headset, IPD and frame times; recentre (key `C`); what the monitor shows; reconnect after the runtime went away; the bike computer's size and tilt (also in the browser for WebXR); the view turned down for a screenshot, `NEARER` metres closer |
| `gpu` | The GPU API (the desktop's, WebGPU or WebGL 2), the adapter and the quality preset that runs |
| `camera.mode chase\|side\|top` | Camera perspective |
| `camera.orbit YAW PITCH [DISTANCE]` | Orbit the chase camera (degrees; 0 = behind, 180 = in front; metres) |
| `camera.tilt [on\|off\|FRACTION]` | Tilt the chase camera with the road (default on, 0.7 of the slope angle, at most 8 degrees) |
| `camera.shake [on\|off]` | The chase camera's shake after a crash or a hard bump (spec §14 Phase 12C) |
| `camera.path add\|key X Y Z HEADING PITCH\|list\|remove N\|clear\|save FILE\|load FILE\|play [--seconds S] [--ease linear\|smooth\|in-out]\|stop` | Guided camera paths for flyover videos (spec §14 Phase 13 G5): keyframes of the camera's pose on a smooth spline; works with `--capture` |
| **Trainer and devices** | |
| `trainer.mode sim\|erg\|off` | Trainer control |
| `trainer.difficulty PERCENT` | Scale the road gradient in SIM mode |
| `erg.target WATTS` | ERG mode with this target power |
| `sim.power WATTS` | *Dev:* the virtual trainer's power |
| `workout load FILE` | Load a workout (`.toml`, `.erg`, `.mrc`) |
| `workout start [FILE \| --example NAME]` | Start the loaded workout (again from the beginning), or load a file / bundled example and start it |
| `workout stop` | Stop the workout; the trainer returns to its previous mode |
| `workout list` | The workouts of the workouts folder and the bundled examples |
| `workout skip` | Skip to the next step |
| `workout pause\|resume` | Pause / resume the workout clock by hand |
| `workout status` | Step, target, time left, next step |
| `devices.scan [SECONDS] [--stop]` | Scan for Bluetooth and ANT+ trainers and sensors (in the background, 10 s; each is listed as it appears; `--stop` ends it) |
| `devices.connect N\|ID` | Connect a device from the last scan; remembered once it connected |
| `devices.list` | Running, remembered and found devices |
| `devices.forget ID\|NAME\|all` | Disconnect and forget a device |
| `devices.hr ID\|NAME\|auto` | *Use for heart rate*: with two straps, use this one's heart rate (`auto`: the first that sends) |
| `devices.cadence ID\|NAME\|auto` | *Use for cadence*: with a cadence sensor and a trainer or power meter, use this one's cadence (`auto`: the first that sends) |
| `devices.calibrate ID\|NAME` | Calibrate an ANT+ power meter (manual zero offset; the answer shows on its page) |
| `devices.autozero ID\|NAME on\|off` | An ANT+ power meter's auto zero |
| `devices.trainer ID\|NAME\|auto` | *Use as trainer*: with two trainers (Bluetooth and ANT+ FE-C), use this one's power and send it SIM / ERG (`auto`: the first that sends) |
| `ant.key.edit` / `ant.key.paste` / `ant.key.save` / `ant.key.cancel` / `ant.key.clear` | The ANT+ network key (Devices → ANT+): type it (masked), paste, save it in `secrets.toml`, cancel, remove |
| `ant.access.install` | Linux: install the ANT stick's udev rule through `pkexec` (Devices → ANT+ → *Install access for the ANT stick*; the same as `ocw-desktop --install-udev-rule`) |
| `devices.virtual` | Start an additional virtual trainer |
| **Rides and Strava** | |
| `ride.status` | The current recording |
| `history` | The training history: this week, this month, the rides (numbered, newest first) |
| `history.show N` | A ride in full (power curve, climbs) |
| `history.bests` | Personal bests: the power curve 5 s – 60 min, the climbs |
| `history.export N [--to DIR]` | Copy a ride's FIT file to the downloads folder (browser: download it again, from its file storage) |
| `history.delete N` | Delete a ride and its FIT file from the training history (its Strava recordings and photos stay; the menu asks first) |
| `history.import` | Add the saved FIT files that are in no history yet to the riding rider's |
| `bind [ACTION [KEY \| BUTTON --pad]] [--capture] [--reset]` | Show or change the key and button bindings |
| `key.tap KEY` (Dev) | Press and release a key for one frame, as the keyboard would – for scripted runs and scenes (`--at "5=key.tap P"` takes a photo with the photo key) |
| `ui.scale P`, `ui.palette standard\|colour-safe`, `ui.contrast on\|off`, `ui.motion on\|off` | The accessibility options (the settings `display.*` run them) |
| `ride.save` | End the ride, save it as FIT for the training history (a running Strava recording stops and is saved; whole rides never go to Strava); a new recording starts |
| `ride.switch --route NAME \| --route-file FILE \| --world PKG [--free-ride] [--start X,Z] [--route NAME\|FILE] [--route-gpx FILE]` | Ride something else without restarting (the ride so far is saved, devices stay connected) |
| `ride.restart` | Start the current ride again in the app (R after a switch) |
| `ride.current` | What is ridden now, as a `ride.switch` line |
| `ride.import-gpx FILE [--ride]` | Match a GPX file onto the loaded package and save it as your route (Navi → Routes); `--ride` rides it |
| `strava.connect` | Link your Strava account (opens the browser) |
| `strava.status` | Strava link and upload state |
| `strava.sync [--retry] [--waiting] [--ride N]` | Upload every Strava recording not on Strava yet (`--retry`: also failed ones; `--waiting`: the ones made before Strava was set up; `--ride N`: only ride N's – its page's *Upload now*) |
| `strava.auto_upload [on\|off]` | Upload the Strava recordings automatically (on, the default) or wait for you (off); the setting `strava.auto_upload` |
| `strava.disconnect` | Unlink Strava (deletes the stored tokens) |
| `strava.record [start\|stop\|toggle\|status]` | The Strava recording (key S): the part between start and stop is its own Strava activity |
| `strava.upload-manual [N]` | Upload ride N's Strava recordings (1 = the newest) in your browser, no API app: the files at hand, Strava's upload page open (whole rides never go to Strava) |
| `strava.mark-uploaded N [on\|off\|toggle]` | Mark ride N as uploaded to Strava by hand (the API sync skips it) |
| `photographer [on\|off\|status\|now\|drone]` | The ride photographer (spec §2.11); `now` plans the next photo at once, `drone` the next by the drone (tests) |
| `history.photos N` | Open the folder with ride N's photos (1 = the newest) |

## Workouts

A structured workout (spec §2.8) sets the trainer's target power step by
step (ERG mode). Start one from the menu: *Ride → Workouts* lists your
workout files in `~/.local/share/ocw/workouts/` (`$OCW_DATA_DIR/workouts`;
`.toml`, `.erg`, `.mrc`), then the bundled examples; choosing one starts it
and closes the menu. While one runs, the page shows its step, *Skip step*
and *Stop workout*. Or use `--workout FILE`, or the console: `workout start
FILE`, `workout start --example short-demo` (examples: `short-demo`,
`sweet-spot`, `two-by-five`, `over-unders`), `workout load FILE` then
`workout start`, `workout list`. The HUD shows a panel on the left, under
the bike computer's panel (the lower right corner is the navigation map's):
the current target, the step and time left, the next step, text cues, and
the whole workout's profile (coloured by training zone) with your progress.
Where a small window with a large HUD leaves too little room it is shown
compact (the target and the lines, without the title and the profile), and
if even that does not fit, the elevation profile makes room for it while the
workout runs.

- **Clock:** the workout time is your pedalling time. It starts when you
  first pedal, keeps running through up to 3 s without power (shifting, a
  short coast), then pauses until you pedal again. `workout pause` /
  `workout resume` stop it by hand. The ride itself never pauses.
- **Trainer:** while a workout runs it owns the trainer mode: ERG with the
  step's target (ramps follow continuously; the ERG controller smooths steps
  and eases off when your cadence drops), the previous mode (normally SIM,
  the road's gradient) during `free` steps, and the previous mode again when
  the workout ends or is stopped. With a power meter or a trainer without
  control the targets are guidance only. The virtual trainer holds the ERG
  target while its power is above 0.
- **FTP:** targets in % FTP use the riding profile's FTP (Settings → Account → Rider profiles,
  `riders.edit NAME --ftp W`); `--ftp W` on the command line overrides it;
  without either, 200 W.

**Format** (`.toml`; examples in `crates/ocw-sim/test-data/workouts/`):

```toml
name = "Sweet spot 3 × 10"
description = "Three 10-minute blocks at 90 % FTP"
units = "ftp"              # bare numbers in power fields: % FTP (default) or "watts"

[[steps]]
type = "ramp"              # steady | ramp | intervals | free
duration = "10:00"         # seconds, "M:SS", "H:MM:SS", "90s", "5min"
from = 50                  # ramp: from / to; steady: power
to = 75
text = "Easy spin"         # optional, shown during the step

[[steps]]
type = "intervals"         # repeat × (on, off); off is optional
repeat = 3
on = { duration = "10:00", power = 90, cadence = 90 }   # cadence: optional hint (rpm)
off = { duration = "5:00", power = "150W" }            # "…W" / "…%" override `units`

[[steps]]
type = "free"              # no target: SIM mode for this step
duration = "5:00"

[[cues]]                   # optional timed texts
at = "12:00"               # workout time
text = "Halfway through the first block"
duration = 10              # seconds shown (default 10)
```

Unknown keys are errors (typos are reported with the line), as are
durations ≤ 0 and targets above 1000 % FTP or 3000 W.

**Import:** `.erg` (minutes + watts) and `.mrc` (minutes + % FTP) files, the
plain-text format with `[COURSE HEADER]` / `[COURSE DATA]` (and optional
`[COURSE TEXT]` cues: seconds, text, seconds shown), load the same way. Each
pair of data points is a ramp (or a steady stretch); a minute that appears
twice is a step. The `MINUTES WATTS` / `MINUTES PERCENT` header line decides
the unit (without it: the file extension). Comments (`;`, `#`), blank lines,
CRLF and extra columns are accepted; distance-based (slope) courses are not
workouts and are refused. FIT workout files are not imported yet.

## Accounts and sign-in

Riding needs no account: without one you ride anonymously (in the browser
with the plain bike and character). Signing in keeps an **Open Cycling World
account** across devices (spec §9.1). You sign in on OCW's own accounts
server's page, which offers **Google** or an **e-mail address with a
password** (Strava later); it keeps only your name, how you sign in and the
game's data. One account can have several ways linked.

**Settings → Account** (console: `account …`):

- *Sign in*: the desktop app opens the accounts server's sign-in page in
  your browser, where you choose Google or your e-mail address (or create an
  account); after the sign-in the browser tab says you can close it and the
  page shows *Signed in as …*. In the browser app the page goes to the
  sign-in and comes back. (`account signin google` goes straight to Google.)
- *Sign in with a code*: on your account page (signed in), *Sign in a kiosk
  or another device* shows a one-time code like `BCDF-GHJK-LMNP` (and a QR
  code); type it here (console: `account code BCDF-GHJK-LMNP`). It works
  once, for 2 minutes.
- *Sign in on a phone (kiosk)* (desktop): for a kiosk, a trainer PC without
  a keyboard or a headset. The page shows a URL and a code like
  `BCDF-GHJK`; open the URL on your phone, check that the code matches,
  sign in there.

**From the account page:** *Ride in the browser*, *Workshop & dressing
room* and *Open in the desktop app* sign that app in as the account on the
page with a one-time code (in the link's `#…` for the browser app; an
`ocw://signin?code=…` link or `ocw-desktop --signin-code CODE` for the
desktop app). An account the app kept before is signed out there.
- Signed in: *Manage account* opens the server's account page (in a new tab
  in the browser app), *Sign out* ends the sign-in on the server too. The
  console's `account link google|strava` adds another provider to the same
  account, `account unlink …` removes one (never the last).
- `account status`, `account export ocw-account.json` (your data as JSON),
  `account delete --yes` (deletes the account; needs a sign-in in the last
  15 minutes), `account cancel`.

The desktop keeps the sign-in in the system keyring (Secret Service on
Linux, the Keychain on macOS, the Credential Manager on Windows), or in a
private file `~/.config/ocw/account.json` (mode 0600) when no keyring answers,
and renews it in the background. On a shared ride (`--server`) the server
gets your account's name.

**Both apps sign in at OCW's public accounts server by default**,
`https://ocw.newk.it/id` (spec 9.2 H3; Google for now – Strava is
postponed, e-mail sign-up comes later; the Account page offers what the
server's discovery names). The public game server on the same host checks
the token: signed in, you ride under your account's name; anonymous riders
stay welcome. Another accounts server: `ocw-desktop --account-server
https://accounts.example.org` (or `OCW_ACCOUNT_SERVER`, or the setting
`account.server` in `ocw.toml [settings.account]`: `default`, `off` or a
URL); `--account-server off` / `account.server = "off"` turns sign-in off.
The browser app takes the page option `auth=https://accounts.example.org`
(`auth=off`: none); the live page names the public server in its
`config.json` (`"signin"`).
`OCW_OPEN_URL="firefox --new-window"` chooses the browser the desktop opens.

### The accounts server

The accounts service the apps sign in with (`https://ocw.newk.it/id`,
spec 9.1.1 and 9.2) is developed in a separate private repository, like the
hosted server's extras and the deploy kit (spec 10 *The hosting is
private*). It speaks OpenID Connect towards the apps
(`/.well-known/openid-configuration`, `/authorize`, `/token`, `/jwks`,
`/device_authorization`, `/revoke`, `/userinfo`, `/account/…`; the shared
types are in `ocw-auth` and `ocw-account-api`), so any issuer of that shape
works: `--account-server URL` / `account.server` point the apps at it.
OCW's own tests sign in against `crates/ocw-test-issuer`, a fake issuer on
the loopback interface.

## Running the server

By default every ride runs on the *local server*: the same game-server logic
(physics for all riders, bots, junction decisions) runs inside the desktop app
on its own thread and talks to the client over in-process channels (spec
§6.1). The **headless server** `ocw-server` is the same logic as a standalone
program; with `--listen` desktop clients ride on it over the network (QUIC,
the first step of Phase 5 multiplayer; accounts, sessions and the HTTPS API
follow).

Collisions on a server: `--collisions on|off` (on), `--chaotic-bots`,
`--damage on|off` (off), and who may change them from a client
(`ride.collisions`, `ride.damage`): `--collision-control host|anyone|nobody`
(host). The rules travel in the welcome, every snapshot and the event state;
each rider's damage in the snapshots at 2 Hz and on every change.
The weather: `--weather PRESET|real` (the start), `--weather-control
host|anyone|nobody` (host) and `--weather-physics on|off` (on; see
[Weather](#weather)).

### Hosting a ride over the network

```bash
cargo run --release -p ocw-server -- --listen --bots 3     # UDP 0.0.0.0:47800
```

**Port: UDP 47800** (QUIC; `--listen ADDR` for another address or port, e.g.
`--listen 127.0.0.1:47801`). Open it for UDP in the firewall to accept clients
from other machines; there is no TCP port. At start the server prints the
SHA-256 fingerprint of its TLS certificate and the client command:

```bash
ocw-desktop --server HOST --server-cert 3f9a…c2   # HOST[:PORT]; the fingerprint the server printed
ocw-desktop --server 127.0.0.1 --insecure-dev     # server on the same machine only
```

- **Same course on both sides.** The client rides what it would ride locally
  and the server checks it: the server's test route is `--test-route loop`
  (default) or `hills`, so start the desktop with `--route loop` (its own
  default is `hills`); for a world package give both the same `--world`
  (and `--route NAME`). A mismatch is refused with a message.
- **Security (development mode).** The connection is always encrypted (TLS
  1.3). The certificate is self-signed: a new one at every start, or kept in
  `--tls-dir DIR` so the fingerprint stays the same. The client accepts only
  the pinned certificate (`--server-cert`); `--insecure-dev` skips the check
  and is refused for anything but 127.0.0.1 / ::1. There are no accounts yet:
  anyone who can reach the port and knows the fingerprint can join. Real
  certificates and sign-in (OIDC) come with the Phase 5 backend.
- With `--server` the console has user permission only (no `teleport`,
  `sim.power`); `--bots` is the server's option. If the connection drops,
  the HUD says so ("Disconnected: …"); restart the app to reconnect.
- The server runs until Ctrl+C (or SIGTERM), then closes all connections
  ("server shutting down"); `--seconds S` stops it earlier.

### The public server: the default

Every app offers the public server first (spec 11.5 *The public server as the
default*). Since 2026-11-29 it is the project's own deploy server (spec 11.6
Q1 (b)), riding Tenerife (Puerto de la Cruz – Teide). Its address is one constant, `ocw_client::public::PUBLIC_JOIN_INFO` =
`https://ocw.newk.it/join.json` (voice: `PUBLIC_VOICE` =
`wss://ocw.newk.it`; HTTPS and voice share the standard port 443, the
game is on UDP 47800 – QUIC – and 47801 – WebTransport); it changes when the
server moves or a list of public servers comes.

| App | Where the public server is the default |
|---|---|
| Desktop | Ride → Join's first row **Public server (ocw.newk.it)**, the start room's *Open rooms*, `ocw-desktop --join public`, `join public` / `join.public` in the console. The app itself opens in the start room, on no server. |
| Browser | `?together=1` (the preview's *Ride together*) fetches `config.json`'s `server`; a page whose `config.json` names no `server` (or has none) takes the public server. `"server": ""` turns it off. |
| Kiosks | `OCW_KIOSK_REMOTE` (Linux and Windows) defaults to it. |
| `ocw-bot` | No default: `--server` is required. Bots are test riders for your own servers, and the public server rides a world's road graph, which bots cannot ride. |

**Joining from the desktop.** *Public server* fetches the join info (10 s),
looks for the server's world among your installed packages (by its SHA-256,
else its id and version, like the kiosk), and then joins its link. If the world
is missing, the page says which one (e.g. `europe/spain/tenerife@18`) and how to
install it: from the release zips or the browser preview's worlds, World →
Change world, or `--fetch-world MANIFEST-URL`. If the join info names a
download (`world_manifest`), the page offers *Download the world and join*.

**Changing or clearing it** without a rebuild, with the setting
`net.public_server` (desktop, `ocw.toml [settings.net]`):

```bash
set net.public_server off                                   # no public server rows, no `join public`
set net.public_server https://ride.example.org/join.json   # another server's join info
set net.public_server https://other.example.org/join.json # any other server's join info
set net.public_server default                               # back to the deploy server (ocw.newk.it)
```

### Join links: Ride → Join

A **join link** names a server in one line to share (spec §6.2 *Join links*):

```text
ocw://HOST[:PORT]?cert=SHA256HEX[&world=ID[@VERSION]][&route=NAME][&name=TEXT]
```

- `ocw-server --listen` prints it at start (one per address of the machine, with its world and route), above the `Clients connect with` line; the kiosk writes it to `~/.local/state/ocw/server-connect.txt` (`ocw-kiosk.sh status` shows it).
- **In the app:** menu → **Ride → Join a ride**: paste the link (Ctrl+V / ⌘V, or the *Paste link* row) or type it (Enter on *Link* starts typing, Enter or Esc ends; on a gamepad ↑ / ↓ turn the character at the cursor, ← / → move, B deletes, A ends), then *Join*. The last five servers are listed below; Enter joins one again.
- **On the command line:** `ocw-desktop --join 'ocw://ride.example.org?cert=3f9a…c2'`; in the console `join LINK`, `join` (the recent servers), `join 2` (the second of them), `leave`. `--join public` / `join public` join [the public server](#the-public-server-the-default-for-now).
- Also accepted: the WebTransport form `https://HOST:PORT?cert-hash=HEX` (the desktop joins it too), a bare `HOST[:PORT]` with the fingerprint in its own field, and a pasted `ocw-desktop --server HOST:PORT --server-cert HEX` line.
- **What happens:** the app connects in the background (your ride goes on), learns the server's world and route, loads them from the installed worlds and then switches to the shared ride. If the world is not installed, it says so (with `world=MANIFEST-URL` in the link: `--fetch-world URL`). A timeout (10 s), a certificate that is not the link's, a refusal (sign in first: Settings → Account) or another version of the world keep your ride and show the reason on the Join page.
- **Security:** a link without `cert=` works only for this machine (`localhost`, `127.0.0.1`, `::1`); for anything else the fingerprint is required, so nobody in between can pretend to be the server.
- **Leave shared ride** (Ride page, while joined) rides on alone on the same world and route.
- **In the browser** the same page joins WebTransport servers (`https://…?cert-hash=…` links; the page starts again on the shared ride). An `ocw://` link says it needs the desktop app; the page option `?join=LINK` joins at the start.

### Hosting from the menu: Ride → Host a ride

The desktop app can host a shared ride itself – no separate server binary:

1. menu → **Ride → Host a ride**: the **world** (the installed worlds and the test routes), the **route** (or free ride), **date and time** (real time, or a time machine preset and a few days on), the **weather** (simulated, real, or a preset; whether everyone may change time and weather), the **options** (bots 0–20, default 5; **Voice** on / off; the UDP port, default 47800; opening the router's ports) and a **summary** with *Start hosting*;
2. the app opens UDP `0.0.0.0:47800` (QUIC) with a certificate kept in `<data dir>/ocw/host-tls` (the fingerprint and link stay the same across restarts), loads the course and rides on its own server as the host;
3. the Ride page shows **Hosting – N riders**, **Show join link** (the links with the machine's addresses, *Copy link*) and **Stop hosting**.

**Voice comes with it** (spec §7.1.6 V2) unless you turn it off: **Voice** on the Options page (setting `host.voice`, **on** by default; `host start --voice off` for one start) – off, no voice server starts, no voice port is opened and the riders' apps say "no voice on this server" (spec 7.1.7 Q15). With it on, *Start hosting* also starts the bundled voice server (`livekit-server`, next to the app or on `PATH`; see [Voice chat](#voice-chat)) with fresh keys, so everybody on the hosted ride can talk; it stops with *Stop hosting* and when the app quits (also if the app crashes: Linux kills it through the parent-death signal, Windows through a job object). Without the binary, or when it does not start, the ride is hosted without voice and the join link page says why.

**Ports.** The summary and the join link page list what others must reach: **UDP 47800** (the game; the port you chose), **TCP 7880** (voice signalling), **TCP 7881** (voice over TCP) and **UDP 7882** (voice), with the firewall / port-forwarding hint. **Open the router's ports automatically** (Options page, setting `host.upnp`, **on** by default): while you host, the app asks the router over **UPnP** to forward these ports to this computer and removes the forwardings again when you stop (they are leased for an hour and renewed, so a crash leaves nothing open for long). The join link page shows the result – *opened (UPnP)*, *no UPnP router* (UPnP off on the router, or none answered within 3 s) or *failed* with the router's reason – and hosting never fails because of it. When the router names a public address, the first join link uses it and the voice server announces it to riders from the internet; behind double NAT or carrier-grade NAT the page says that the router's address is not public. NAT-PMP / PCP routers (some Apple and OpenWrt routers without UPnP) are not supported yet. `host start --upnp off` hosts once without it.

Others join with the link (Ride → Join). On the LAN that is all; from the internet the router needs a forwarding of these ports to this computer (UPnP does that when the router allows it), and the firewall must let them in (see the next section). A port in use – usually another server on this machine, such as the kiosk's – is reported with the offer to join it instead (`join ocw://localhost:47800`). *Stop hosting* closes the server (the others see "server shutting down") and you ride on alone on the same world, route, time and weather. Console: `host start [--world ID] [--route NAME] [--time real|PRESET] [--weather PRESET] [--bots N] [--port P] [--upnp on|off]`, `host status` (links, ports, the voice server and the router's result), `host copy`, `host stop`, and `host.plan …` for the wizard's steps. Browsers cannot open a server port: there the entry is dimmed.

### Riding on a server on the internet

The desktop app connects to any `ocw-server` it can reach over UDP, whether on your LAN, a rented server or a home machine behind a router. Below, *server* means the machine running `ocw-server`, and *rider* means everyone running `ocw-desktop`.

**On the server:**

```bash
# A fixed certificate (the same fingerprint after restarts) and the port open for UDP.
cargo run --release -p ocw-server -- --listen 0.0.0.0:47800 --tls-dir ~/.local/share/ocw-server \
    --world /srv/ocw/tenerife.ocwpkg --route puerto-de-la-cruz-teide --bots 5
sudo ufw allow 47800/udp          # or your firewall's equivalent
```

- **The fingerprint.** At start the server prints its TLS certificate's SHA-256 fingerprint, its **join link** (`ocw://HOST?cert=…&world=…&route=…`, see [Join links](#join-links-ride--join)) and the exact client command (`Clients connect with: ocw-desktop --server HOST:47800 --server-cert …`). Give the riders the link (or that line), with the host replaced by the server's public name or address. With `--tls-dir` the fingerprint stays the same across restarts.
- **Behind a home router:** forward **UDP 47800** to the server machine (port forwarding / "virtual server" in the router), and use the router's public address or a dynamic-DNS name as `HOST`. It is UDP only (QUIC); no TCP port is needed.
  - Some internet lines (CGNAT, many mobile and some fibre lines) cannot accept incoming connections at all. Use IPv6 if both sides have it (`--listen [::]:47800`, `HOST` = the server's IPv6 address in brackets), or a small rented server or VPS.
- **The course:** the server rides one world and route (`--world`, `--route`) or a test route (`--test-route loop|hills`). Riders must give the same; the server refuses a mismatch with a message saying what it rides.
- **One start place:** in a free ride every rider starts at the server's start, in the start formation (riders who join later take the first free place there, never on someone standing there). By default the server picks a proper road from `--seed` (never a service road or track; the log says `everyone starts here: …`); `--start X,Z` puts it on the road nearest that point of the package (local metres east and south of its origin, as `ocw-desktop --start` and the x=, z= of the server log). A route ride starts at its route's start.
- **Restart:** R (or Ride → Restart) on a shared ride asks the server to put you back at its start: the ride so far is saved and a new recording starts; the others see you jump there. A server older than spec v7.45 cannot: the app says so (leave the shared ride and join again instead).
- **Sign-in:** the plain `ocw-server` lets everyone ride under the name they chose; checking riders' sign-in (and refusing anonymous riders) is a hosted extra built on the server library's hooks (`ocw_server::cli::Extras`; see [The accounts server](#the-accounts-server)).

**On each rider's computer:**

```bash
ocw-desktop --server ride.example.org:47800 --server-cert 3f9a6c0e…c2 \
    --world tenerife.ocwpkg --route puerto-de-la-cruz-teide
```

- **`--server HOST[:PORT]`:** a DNS name, an IPv4 address or `[IPv6]:PORT`; the port defaults to 47800.
- **`--server-cert`:** the fingerprint the server printed. The app accepts only that certificate, so nobody in between can pretend to be the server. `--insecure-dev` (no check) works only for `127.0.0.1` / `::1`.
- **The world:** each rider needs the same world package on their own disk. Fetch it from a world server with `--fetch-world https://…/manifest.json` (see [Hosting your own world server](#hosting-your-own-world-server)), or copy the `.ocwpkg` and its manifest. Packages signed by an unknown key open the trust dialog first.
- **Sign-in:** when the server asks for it, sign in under **Settings → Account** first. The app's accounts server is set with `--account-server https://accounts.example.org`.
- **To always join the same server,** put the options into `ocw-desktop.args` next to the executable (separated by spaces or newlines, `#` comments; see the default arguments above). The kiosk does it this way.
- **If it doesn't connect:**
  - `connection timed out` means no UDP reached the server: check the firewall, the router's port forwarding and the address;
  - **use the server's real address** from other machines: its LAN IP, or a name that resolves to it there. `localhost` and `127.0.0.1` only work on the server itself. On Debian, `/etc/hosts` maps a machine's own host name to `127.0.1.1`, so check what a name resolves to (`getent hosts NAME`);
  - a certificate error means the server's certificate is not the pinned one, because it changed: get the new fingerprint, or use `--tls-dir` on the server;
  - `world package mismatch: the server rides …` means your package or route differs from the server's.

  Voice chat is separate (LiveKit, see [Voice chat](#voice-chat)): the server starts its own voice server, which needs TCP 7880–7881 and UDP 7882 open and forwarded too, and `--voice-public-host HOST` (the join link's host) for riders from the internet.

### Browser riders (WebTransport)

```bash
cargo run --release -p ocw-server -- --listen --webtransport --test-route hills
```

`--webtransport [ADDR]` adds a **WebTransport** endpoint (HTTP/3 over QUIC,
**UDP 47801** by default) next to the native one: browser riders
(`apps/web`) join the same session as desktop and bot riders, with the same
messages (one stream for the reliable ones, datagrams for snapshots and
samples). The server prints the page options:

```text
Browsers join with the page options:
  ?server=https%3A%2F%2FHOST%3A47801&cert-hash=5c1e…
```

Open the web app with them (`make web-serve`, then
`http://127.0.0.1:8080/?server=https://127.0.0.1:47801&cert-hash=5c1e…&name=Ada&route=hills`;
the page's `route` must match the server's `--test-route`). `cert-hash` is
the SHA-256 of the endpoint's self-signed certificate, which browsers
accept without a CA (`serverCertificateHashes`) only if it is an ECDSA
certificate valid for at most 14 days: the server makes one valid for 13
days, keeps it in `--tls-dir` (`web-cert.der`, `web-key.der`,
`web-cert.validity`) and renews it two days before it ends – then pages
need the new hash (`--web-info-file F` writes URL and hash as JSON for
scripts; `cert-hash=A,B` takes two). Certificates from a CA come with
hosting (B8). Browser riders are anonymous for now: a name, the plain grey
bike and kit, no workshop – the mirror is locked ("log in to customize";
`character` and `workshop` say so; spec §14 Phase 10 Q5; accounts come with
Phase 5). `ocw-bot --server https://HOST:47801 --server-cert HASH` rides over
WebTransport too; the console's `net.stats` shows the link, the round trip
and the snapshot timing.
Building, serving and opening the page step by step: [Browser
app](#browser-app-preview).

### Voice chat

Voice is **always on, like a call** (spec §2.4, §7): on a shared ride – a
server with other riders, or a voice group – the app joins the voice room by
itself, **with *My voice* off** (your microphone muted, every ride; spec
§7.1.7 Q7); solo rides (the local server, bots only) never connect.
Riders are at full volume up to 5 m and fade to silence at 10 m; the game
server sends a rider's voice only to riders who can hear it (spec §7.1.7
Q6, Q10, Q20). *Settings → Audio, voice → Voice* has two separate rows (spec §7.1.7 Q16):

- **My voice** – who hears you: *off* (the microphone muted; others see an
  X over your mouth) or *on* for *Everybody* (everybody within 10 m) or
  *Selected* (the riders of *Choose riders*). Confirm / **M** / gamepad
  **Select** turns it on or off for this ride (every ride starts off),
  ← / → choose Everybody or Selected (remembered).
- **I hear** – whom you hear: *everybody* (within 10 m), *selected* (the
  riders of *Choose riders*, at any distance) or *nobody* (you hear no one
  while others may still hear you; every rider in the call sees
  headphones on you).

*Choose riders* is one list for both (Q19); a block always wins. The old
voice off is both rows off (`voice.off`); you stay in the call. The page
also has the speaker (**Shift+M** / **R3** mutes all voices, remembered in
`settings.toml`), the participants with the call's state (mute one rider
for yourself, a volume, Block) and the devices, the voice volume and
spatial voice (at most 24 voices at once, those talking first).

**The voice status panel** (spec 7.1.13) sits at the **top right of the
HUD, directly under the printed lines** there (the time stamp, REC, app
messages, the Strava badge, the FPS counter) – right-aligned with them,
moving down when they grow, inside the safe area on phones, scaled with
the HUD size:

| Row | Shows |
|---|---|
| the call | `voice: not in a call` (alone; one dim line) · `connecting` · `connected (3)` · `reconnecting` · `failed: server unreachable, retrying` |
| my microphone | the microphone, `on - everybody` / `on - selected 2`, and three small moving bars while you are heard · the **X mouth**, `off (M) - everybody` |
| I hear | `everybody` / `selected 2 (1 here)` / `group NAME` · the **headphones** with `nobody` or `muted (Shift+M)` |
| who speaks | up to three names with the bars (selected riders first, then the nearest), `+2` for more; headphones behind a rider who cannot hear you |

Without voice (a solo ride, a server without voice) there is no panel.
With `compact` (the default) it folds to three icons – microphone, hearing,
riders in the call – a few seconds after the last change or word and opens
again when something changes or somebody speaks; `full` keeps the rows,
`off` hides it: `hud.voice off|compact|full`, setting `display.voice_hud`,
*Settings → Accessibility → Voice status*. In the browser the page's
Devices panel collapses to its button when the voice panel reaches it
(opened again, it stands left of it). It only shows: **M** / gamepad
**Select** switch the microphone (a tap on the panel does nothing). The box
at the lower left keeps the notices (the first call's, "nobody hears you")
and the echo test. In VR the bike computer's status row says the call in
one line (`MIC off (3)`).
Console: `voice.status`, `voice.mute-mic [on|off|toggle]` (My voice off /
on), `voice.mute-speaker [on|off|toggle]`, `voice.off`, `voice.mute
RIDER`, `voice.volume RIDER PERCENT`, `voice.block RIDER`, `voice.select
RIDER [on|off|toggle]`, `voice.group NAME` (a private room; `--leave` goes
back), `voice.devices`, `voice.echo` (the echo test, below); settings
`voice.my_voice` (`everybody`, `selected`), `voice.i_hear` (`everybody`,
`selected`, `nobody`), `voice.volume`, `voice.spatial`,
`voice.max_voices`, `voice.input`, `voice.output`, `voice.gate_db` (the echo test page's threshold), `audio.echo_bot`,
`audio.echo_delay_ms`. Settings from before (`voice.heard_by`,
`voice.room`, `voice.enabled`) are read once and saved as the new ones:
*No one* / *All nearby* → My voice Everybody (off at the start anyway),
*Selected riders* → Selected; the room → I hear; voice off → I hear
nobody.

Voice needs two things:

1. **A desktop build with voice.** It is a cargo feature, off by default
   (the app builds and runs without it and says "not built in"):
   ```bash
   CC=clang-21 CXX=clang++-21 cargo build --release -p ocw-desktop --features voice   # Linux
   cargo build --release -p ocw-desktop --features voice                              # macOS
   ```
   `make build` / `make release` and `scripts/deploy-test.sh` turn the
   feature on by themselves when `clang++-21` is installed (`VOICE=0` /
   `VOICE=1` to force it off / on).
   The LiveKit Rust SDK downloads LiveKit's prebuilt libwebrtc when it is
   built. On Linux its C++ bindings need **clang 21 or newer** (the prebuilt
   libwebrtc uses Chromium's own libc++); Debian: `make deps-llvm-debian`
   installs clang-21 from apt.llvm.org (`make deps-linux-debian` includes it
   and `libglib2.0-dev`). On
   macOS the Command Line Tools must have working C++ headers (`echo
   '#include <algorithm>' | clang++ -x c++ -fsyntax-only -` must pass).
2. **A game server that hosts voice.** Every `ocw-server --listen …` (and
   the kiosk's game server) **starts its own voice server** – LiveKit's
   `livekit-server` (Apache-2.0; voice never goes over the game connection
   and is never recorded) – before it opens its port, and stops it with
   itself (spec §7.1.1). Nothing to configure: it makes a fresh API key pair
   at every start (kept in memory, given to the voice server only in its
   environment), and riders get their voice tokens from the game server as
   before (10 minutes, one room, microphone only). Only the
   `livekit-server` binary must be there – next to `ocw-server`, on `PATH`,
   or named with `--voice-server PATH` (`scripts/deploy-test.sh` installs it
   next to the kiosk's `ocw-server` in `/var/tmp/ocw`, so riders who join a
   kiosk talk to each other; `ocw-kiosk.sh status` shows the voice line):
   ```bash
   scripts/fetch-livekit-server.sh              # LiveKit 1.13.10 for this machine, SHA-256 checked → target/voice-server/PLATFORM/
   cargo run --release -p ocw-server -- --listen --bots 3 \
       --voice-server target/voice-server/linux-amd64/livekit-server
   ```
   The log says `voice chat on (bundled LiveKit 1.13.10 …)`, or `voice chat
   off: …` with the reason (no binary, a port in use, not ready within 10 s);
   the ride then goes on without voice. `ocw-server` without `--listen` (a
   simulation nobody joins) starts none.
   - **Ports** of a host that others join over the network: **TCP 7880**
     (voice signalling), **TCP 7881** (voice over TCP, for networks that
     block UDP) and **UDP 7882** (all voice media), besides UDP 47800 for
     the game – open them in the firewall and forward them in the router
     like 47800 (`--voice-ports SIGNAL,TCP,UDP` changes them).
   - **The address riders reach:** each rider's token names the address
     they reached the game server on (riders on the LAN get the LAN
     address). For riders from the internet give the join link's host –
     your public name or address – with `--voice-public-host
     ride.example.org`; without it the voice server asks a STUN server for
     the public address at start (a few seconds).
   - A crashed voice server is started again (after 2, 4 … 60 s); clients
     reconnect by themselves. If `ocw-server` itself is killed, the voice
     server goes too (Linux: `setpriv --pdeathsig` from util-linux; Windows:
     a job object; macOS: ended at the next start through its pid file in
     `~/Library/Application Support/ocw/voice/`, on Linux
     `~/.local/share/ocw/voice/`, where its log `livekit-7880.log` is too).
   - **Your own LiveKit** (a hosted deployment, several game servers on one
     voice server) still works and then no voice server is started: the URL
     and key pair come from the environment (never from the repository):
     ```bash
     livekit-server --dev       # for development: ws://127.0.0.1:7880, API key "devkey", secret "secret"
     export OCW_LIVEKIT_URL=ws://127.0.0.1:7880 OCW_LIVEKIT_API_KEY=devkey OCW_LIVEKIT_API_SECRET=secret
     cargo run --release -p ocw-server -- --listen --bots 3
     ```
     (`--livekit-url`, `--livekit-api-key` override the first two; the
     secret is only read from the environment.)
   - `--voice off`: no voice chat at all; the clients show "no voice on this
     server".
   - `--upnp`: open the game's and the voice server's ports on the router
     by UPnP while the server runs (off by default for the headless server;
     on by default in *Ride → Host a ride*); the router's public address
     then names the first join link and, without `--voice-public-host`,
     the voice server's media address.

   *Ride → Host a ride* in the app hosts voice the same way (the same
   code), see [Hosting from the menu](#hosting-from-the-menu-ride--host-a-ride);
   `make test-host-voice` checks it on marge with the real `livekit-server`.

There are no accounts yet (Phase 5): a token is bound to the rider of the
connection (`rider-<id>`), and a voice group is open to everyone on the
server who knows its name.

**Browser riders** join the same rooms with LiveKit's JS SDK, which `make
web` fetches. They need no voice build, only a server with the three
variables or its own voice server (see [Sound and voice in the
browser](#sound-and-voice-in-the-browser)). A `ws://` LiveKit URL works only
for pages on localhost. Pages served over https need `wss://`.

**Integration test.** With a LiveKit server running and the three variables
set, `cargo test -p ocw-voice --features livekit --test
livekit_two_participants -- --nocapture` connects two simulated
participants (no sound card needed): one speaks a tone, the other must hear
it and see the mute. Without the variables the test passes without doing
anything, so `cargo test --workspace` stays offline. `make
test-voice-bundled` (marge, with `livekit-server` in `~/.local/bin`) checks
the bundled voice server end to end: `ocw-server --listen` starts it, the
secret is in its environment and not on its command line, two headless
riders get grants from the game server and LiveKit lists both in the room,
and a `kill -9` of `ocw-server` ends the voice server too. `make
test-voice-live` puts the real desktop app (voice build, headless) in such a
session as a rider: with a bot as the second human rider its voice joins by
itself, LiveKit lists it with its microphone on, and the echo participant
(joined as the Echo rider) hears it. Results in `test-output/voice-live/`.

**The echo test page** (spec 7.1.14). **Shift+E** (or Settings → Audio,
voice → Voice → Devices and options → *Echo test*, `menu echo-test`) opens
the microphone and shows it live: the level in dBFS as a bar (speech belongs
in the **green range, −30 to −6 dBFS** – "Speak - the bar should move into
the green range"), a peak-hold marker, a clip lamp, the voice threshold
(row *Voice threshold*, setting `voice.gate_db`, default −45 dBFS) with the
*speaking* lamp, a scrolling waveform of the last 4 s, the device and its
rate. It warns when the microphone sends nothing ("No input"), clips or is
too quiet. *Record and play back* records 5 s and plays them back here (no
network), with the playback's level and waveform; *Test via server* talks
to the server's Echo bot (your own Echo rider, below, with the echo
participant joining the voice room as it) and shows the echo's level, waveform and the **round
trip** in ms – without a voice server or Echo bot the page says so and the
local test still works. The microphone is open only while the page is
(the browser asks for it then). Console: `voice.echo-test
[open|record|server|stop|state]`; `voice.echo-test-fake tone|speech|loud|quiet|silence|off
[--echo MS]` feeds a made-up microphone and a simulated Echo bot for
tests. `make test-web-echo` (part of `make test-web`) checks it in Chromium
with a fake microphone.

**Echo test** (spec 7 *Echo bot*). To check your microphone and voice
alone: `voice.echo on` (or the echo test page → *Echo rider on the road* → Echo test, or start
with `--echo-bot`) gives you **your own Echo rider**: it rides **beside
you** – 1.5 m to the overtaking side (towards the road's centre), 1 m back,
3 m behind on a path too narrow to ride beside – at your speed, follows you
through junctions, restarts and teleports and stops when you stop. Only you
see and hear it: other riders have no Echo rider unless they turn the echo
test on themselves, and never see yours (not on the road, the map, the
rider list or the status page). It is unmistakable: an electric-cyan kit
with black chevrons (sound waves) on the jersey and helmet, a signal-yellow
frame, dark glasses, a floating label with a speaker and its name **"Echo
(voice test)"**, a speaker before its name in Navi → Riders ("voice test,
1 m behind") and a cyan dot on the map. The HUD shows "ECHO TEST - speak
now" with a microphone and an echo level meter, and everything you say
comes back **2 seconds later** (the default) from beside you, panned like
a rider's voice, at the voice volume. Only your own voice is echoed. Muting
your microphone (M) means nothing is echoed, muting the speaker (Shift+M)
silences the echo. Console: `voice.echo [on|off|delay MS|status]` (`here`
is still accepted and does nothing more than `on`), `delay` sets 20 ms to
3 s (setting `audio.echo_delay_ms`, default 2000, Echo delay on the same
page, 100 ms steps; on / off is `audio.echo_bot`); `voice.echo` alone
shows its state and levels. The Echo rider is in no event or standings and
earns nothing. Turning the echo test off, or leaving, takes it away.

On a solo ride the app echoes by itself (the microphone through the voice
processing – with the `voice` feature: WebRTC's noise suppression, gain
control and echo cancellation – into a delay line and the voice mix; no
voice server, no Opus). A shared server allows echo bots unless it is
started with `ocw-server --echo-bot false` (`--echo-bot` alone or nothing:
allowed); without them, and on servers older than this (whose one Echo rider
stood still at the start for everyone; the app no longer draws it), the
setting says "this server has no echo test". With a LiveKit server the echo
can also go over the real voice path (Opus and the SFU): run the echo
participant as your Echo rider (the server logs "echo rider placed beside
its owner" with its voice identity and your rider id, and the room); with
`OWNER_ID` it echoes only you:

```bash
OCW_LIVEKIT_URL=… OCW_LIVEKIT_API_KEY=… OCW_LIVEKIT_API_SECRET=… \
  CC=clang-21 CXX=clang++-21 cargo run -p ocw-voice --features livekit --example echo_participant -- ROOM ECHO_RIDER_ID [DELAY_MS [OWNER_ID]]
```

The clients then hear it like any rider and switch their own loopback off.
`OCW_ECHO_DEMO=echo.wav cargo test -p ocw-voice --test echo_loopback`
writes a demo of a synthetic voice riding past the Echo rider.

### Headless runs

Without `--listen` it simulates without network, for tests and simulations:

```bash
cargo run --release -p ocw-server -- --bots 5 --seconds 60          # test loop, real time
cargo run --release -p ocw-server -- --bots 20 --seconds 600 --fast # as fast as possible
cargo run --release -p ocw-server -- --world data/pilot/liechtenstein.ocwpkg \
    --bots 3 --seconds 300 --fast [--seed N]                       # free ride on a package
```

It prints the riders' positions and speeds while it runs. Options:
`--bots N` (test riders, default 10), `--seconds S` (0 = until stopped with
Ctrl+C), `--fast` (no real-time pacing), `--time-control host|anyone|nobody`
(who may change the world clock with the time machine, default the host),
`--weather-control host|anyone|nobody` (who may change the weather, default
the host), `--weather PRESET|real` (the weather the session starts with;
`real`: from the providers for the session's place and clock, spec §14 Phase
9 S7), `--weather-provider automatic|meteoswiss|dwd|metno|open-meteo` (its
data source; `OCW_WEATHER_USER_AGENT` sets the requests' User-Agent – the
default names only the product –, `OCW_WEATHER_OFFLINE=1` makes none),
`--world PKG|ID` and `--seed N` (free
ride on a world package's road graph, start point seed; verified like in the
desktop app, `--allow-unsigned` and `--trust-root FILE` as there), `--route NAME`
(with `--world`: ride one of the package's routes), `--no-neighbours` (ride
the package without its installed neighbours; by default their road graphs
are joined as in the desktop app), `--test-route loop|hills`,
`--route-file F.route` (ride a route file from `world-builder route`, like
`ocw-desktop --route-file`), `--stats-file PATH` (write the session's
statistics as JSON at the end: tick timing, ticks over budget or late, peak
riders, who joined and left, route id and SHA-256 of the route file),
`--listen [ADDR]` and `--tls-dir DIR` (see above).

Clients and the server must use the same build of a world package (junctions
are identified by vertex index): the Hello and Welcome carry the package name
and a fingerprint of its road graph, and a mismatch is refused.

### Recording desktop and server diagnostics

Use the native apps from this checkout and Python 3.10 or later. No account,
agent service or network listener is needed for the recorder. Arming an app
with `--diagnostics DIR` allows processes with access to that private folder
to request telemetry, logs and images until the app exits. Choose a **new,
local, private directory** outside source control and shared storage. On Unix
the app creates it with mode 0700 and refuses a shared folder.

For a local test, build once and run each app in its own terminal. The
development certificate option below only works on loopback.

```bash
cargo build --locked -p ocw-desktop -p ocw-server

target/debug/ocw-server --diagnostics "$HOME/ocw-traces" \
  --listen 127.0.0.1:47800 --test-route loop --voice off --bots 2

target/debug/ocw-desktop --diagnostics "$HOME/ocw-traces" \
  --server 127.0.0.1:47800 --insecure-dev --route loop --virtual \
  --account-server off --real-weather false --no-audio
```

Attach after startup. With no PIDs the recorder selects one armed process of
each available kind. To choose the processes, add `--desktop PID` and/or
`--server PID`. Stop with Ctrl-C, a time limit or by closing an app. Both apps
can keep running between recordings.

To follow a ride from the start room, launch the desktop with just
`--diagnostics "$HOME/ocw-traces"`. Attach in the room and leave the
recorder running as you start and end a ride. A local ride also records
the simulation ticks inside the desktop process.

```bash
python3 scripts/ocw_profile.py list "$HOME/ocw-traces"
python3 scripts/ocw_profile.py record "$HOME/ocw-traces" --duration 60 --logs --frame-ms 1000
```

**Privacy.** By default only structured performance data is recorded.
`--logs` adds each app's filtered tracing output and its most recent 200
lines from before attachment. `--desktop-log FILE` and `--server-log FILE`
also follow ordinary local files with `--logs`. The importer starts at the
last MiB and timestamps lines on receipt. Filtering common secret patterns
is best effort. Log text and images can show names, addresses, device
details, trainer power, control bindings, sign-in or chat content.
Keep recordings private and review them before sharing. The recorder
does not upload files.

**Windowed or headless.** `--frame-ms` requests one JPEG every 250–60000 ms
using the same source as OCW's screenshot command. This is the game's own
window including the HUD and menus, or the left eye in headset mode and
with `--vr-sim-eye`. Other desktop windows are excluded. The same option
works under Xvfb or headless Weston. OCW must be rendering frames.
A server has no rendered output. For a reproducible Linux test with
a virtual trainer, simulated Bluetooth sensor and a software GPU, run
`make test-profile-live` (Xvfb, Vulkan with llvmpipe and either ffmpeg or
Pillow for the image check). For an interactive run without a monitor, prefix
the desktop command above with `xvfb-run -a -s '-screen 0 1280x720x24'`
and add `--window 1280x720`.

**Live video and telemetry.** With the same apps running, use `monitor` in
place of `record`. Open the printed address in a browser. The default is
local to this machine.

```bash
python3 scripts/ocw_profile.py monitor "$HOME/ocw-traces" \
  --video-fps 12 --video-size 960 --limit-mib 512 --duration 120
```

The browser shows a continuous Motion JPEG stream of the game and updates
the charts once a second. Choose **Pause live** or scrub the timeline to
inspect an image, then **Go live** to catch up. Pausing a browser leaves the
recording and other viewers running. Use **Log scale** to see small changes
alongside large stalls. After the duration, size limit or app exit, the
same URL switches to the complete replay. Use **Download replay** to take
the shared timeline and images offline. Extract the ZIP and open
`report.html` in a browser. Ctrl-C stops the service and finishes an active
recording. The local report stays available.

Use `--video-fps` with `record` to save video without a listener. Choose
1–30 fps or use `--frame-ms` for occasional full-size stills. The video
encoder caps the long edge at `--video-size` pixels (256–1920, default
1280) and keeps the aspect ratio. It never upscales. The requested rate is
a ceiling. A busy renderer, readback or encoder can skip frames. Check
**Rendering** for frame counts, JPEG size per second and encode time. For
example, 50 KiB per frame at 10 fps consumes about 29 MiB per minute plus
telemetry. Run `make test-monitor-live` for a loopback video test. With
Playwright and Chromium installed, `python3 scripts/test_ocw_monitor.py`
also exercises live viewing and offline playback in a mobile viewport.

**Linux GPU counters.** Pass `--gpu-counters` to `record` or `monitor`
for the desktop's per-engine activity and resident graphics buffers in
**Rendering**. Check the adapter, backend and window size above the chart.
For example, Mesa llvmpipe is software rendering. A hardware test should
name the intended GPU. Use the same quality and resolution across runs.
For a comparison, keep telemetry on in both runs and enable video in one
to measure the cost of capture.

The recorder samples the desktop's
[DRM client statistics](https://docs.kernel.org/gpu/drm-usage-stats.html)
once a second. Drivers expose different counters. Gaps mean no measurement.
Busy percentages use an engine's capacity and time or cycle deltas. They
describe work on behalf of this application. Buffers shared by different
clients may be counted more than once. Keep `desktop-gpu.jsonl` with the
recording. Its separate size limit is the smaller of 16 MiB and
`--limit-mib`. GPU timestamp queries and the renderer's allocation estimates
remain available independently of these counters.

**Watching from another machine.** Use `serve` to share just one running or
saved recording independently of its recorder. Supply the numeric address
of an interface, your TLS certificate and key, and a private file containing
a random password (one line, 16–1024 printable ASCII characters without
spaces, mode 0600 on Unix). Use the same options on `monitor` to attach and
serve in one step.

```bash
python3 scripts/ocw_profile.py serve SESSION_DIR --bind 192.168.1.20 --port 8080 \
  --cert /path/to/cert.pem --key /path/to/key.pem --token-file /path/to/password
```

Use an HTTPS address covered by the certificate and sign in as `ocw` with
the file's contents. Keep credentials outside the session. For a synthetic
demo on a trusted private network only, `--bind 192.168.1.20 --open-lan`
allows anyone who can reach that address to see the session without signing
in. With no certificate, the traffic is clear text. Use the exact IP for an
unauthenticated connection. No firewall rules are changed.

With SSH access, leave the monitor on its default loopback address.
On the viewing machine run `ssh -N -L 127.0.0.1:8080:127.0.0.1:8080 GPU_HOST`
and browse to `http://127.0.0.1:8080/`. The tunnel carries the dashboard
and video together. The game window stays on the GPU machine.

The read-only service shares charts, device events and every indexed image.
Log text is excluded unless `--logs` is passed to the service. On `monitor`,
`--logs` both records and shares logs. To keep saved log text local, use
`record --logs` and a separate `serve` without `--logs`. Only use recordings
you trust. For a custom viewer use `/events` (server-sent JSON snapshots),
`/snapshot.json` or `/video.mjpg` (live or timed replay for video sessions).
Once finished, `/replay.zip` contains the same view as `report.html` and
`timeline.json` with the indexed images. Keep the original recording for
raw events, logs and later analysis with the command-line tools.
Append `#t=90.5` to a report or monitor URL to inspect a point 90.5 seconds
into the recording. The live timeline covers the last two minutes.

**Profiling streamed Earth.** To exercise the test environment, check its
[join information](https://ocw-test.newk.it/join.json) for `earth_version`
and `earth_root_sha256`. Use a separate config directory with this
`ocw.toml`, for example in `$HOME/ocw-earth-test/config`.

```toml
[settings.net]
server = "testing"
public_server = "https://ocw-test.newk.it/join.json"

[settings.worlds]
streaming = "on"
```

Start the desktop and use the monitor command above in another terminal.

```bash
OCW_CONFIG_DIR="$HOME/ocw-earth-test/config" OCW_WORLD_CACHE="$HOME/ocw-earth-test/worlds" \
  target/debug/ocw-desktop --diagnostics "$HOME/ocw-traces" --join public \
  --account-server off --real-weather false --virtual
```

The desktop discovers the current root and verifies the signed Earth as
usual. For a cold run choose an empty `OCW_WORLD_CACHE`. Reuse it for a
warm run. Start recording early to include world requests. **Streaming**
separates HTTP response headers and body reads from cache hits, resident
tiles, road blocks and jobs on the main thread. The world update timings
show time receiving and applying tiles, planning and publishing changes.
The raw `world_http` events contain a resource class, status, timings and
size. They omit URLs and payloads. Concurrent request times overlap.
**Frame stages** shows the current main thread time and the preceding
schedule marks. With pipelined rendering, extraction includes the wait for
the renderer. Preparation, passes and upload counters describe the last
completed render frame. These times can overlap with main thread and GPU
work. **Lighting** shows the grid's worker time, its time blending and
assembling patches, the probes measured and the bytes queued for upload.
Each completed step appears once even when several frames use its result.

During flight or a guided camera path, tiles follow the camera. **Missing
rider tile (total)** can rise while the parked rider is far behind.
**Streaming** counts the frames checked at the stream focus and those
missing its tile in each second. Only tiles listed in the home world
index are checked. A tile in the drawn world can still be waiting for
its meshes or hidden behind another object. Older recordings lack these
focus counters.

Joining a remote game measures the desktop and its link. To see the game
server's own tick times, record its process too. **Server** breaks out the
time spent updating nearby tiles and advancing the main room's simulation.
When the active tiles change, inspect the `tile_change` event for file
reads, decoding and the cost of rebuilding the terrain, obstacles, lamps
and woods used by the simulation. The event also counts tiles read on
demand, loaded, dropped and failed. These costs are part of the tile update.
For separate machines, combine the recordings using the clock offset as
described below.

**Older or unarmed Linux builds.** Give an explicit PID of your own
`ocw-desktop` or `ocw-server` for process CPU, memory, threads and disk I/O.
With `--logs` the recorder follows the desktop's open, dated Linux log,
including file rotation. If there is no such log, it looks for stdout
and stderr redirected to ordinary files. An explicit `--desktop-log FILE`
or `--server-log FILE` overrides that discovery. Text already printed only
to a terminal is unavailable. In-app events and pictures require the
launch flag.

**Inspect the result.** Open the printed `report.html` in a browser. During
recording it follows the last two minutes. Select a metric, click a spike or
scrub the timeline to see the last image at that instant and matching logs.
Reload to resume following. After stopping, open the same file for the full
run, offline. Keep the whole recording directory together. It contains
`manifest.json`, `summary.json`, per-app `events.jsonl`, optional `app.log`,
imported logs and `desktop/frames/`. Inspect the raw streams for subsecond
events. Use `--limit-mib` to change the default 256 MiB budget per app.

```bash
python3 scripts/ocw_profile.py inspect SESSION_DIR --at 15.5 --log-lines 20
python3 scripts/ocw_profile.py report SESSION_DIR --json
python3 scripts/ocw_profile.py pacing --start 20 --end 80 BEFORE_SESSION AFTER_SESSION
python3 scripts/ocw_profile.py pacing --start 20 --end 80 before/frames.json after/frames.json
python3 scripts/ocw_profile.py combine DESKTOP_SESSION SERVER_SESSION NEW_DIR --server-offset-ms 0
```

`pacing` reads completed desktop recordings or `--perf-log` files. It
reports the mean frame rate, frame-time percentiles, frames over 25 ms
and over 1/30 s, and available publication and lighting measurements.
The times are seconds since each recording began. The end is exclusive.
Use the same recording mode, route, camera, time of day and quality for
both runs. Check dropped events and the frame counts before comparing.
A missing measurement is unknown. A publication is attributed to a slow
frame only when their frame numbers match.

For a separate CPU sampling run, `stacks` reads completed 64-bit
little-endian Linux gperftools CPU profiles. Pass the original unstripped
executable for those runs. Use a separate command for each build.
This optional analysis needs GNU `nm` and `readelf`. It never opens paths
from the profile. Keep the profile private since it includes a memory map.

```bash
python3 scripts/ocw_profile.py stacks --binary target/release/ocw-desktop \
  --match 'LightGrid>::show' --match 'March>::square' --top 10 desktop.prof
```

`leaf` counts where the CPU was sampled. `inclusive` counts a function
anywhere in the stack once per sample. Each `--match` counts samples with
that substring in any frame. Shared libraries appear by file name. Caller
percentages can overlap. The recorder itself does no CPU stack sampling.

For a desktop comparison, use `shadow.filter gaussian` to restore the
original sun filter, `shadow.filter balanced` to keep that filter near
the rider and use a four-sample tent farther away, or
`shadow.filter hardware` to measure a single hardware-filtered sample throughout.
`shadow.filter auto` selects balanced on High and Medium. Other quality
levels, the browser, VR and non-ride views keep their usual defaults.
On desktop, `shadow.limit --cascades 3`, `shadow.limit --distance 180`
or `shadow.limit --size 2048` tests one cap at a time. Combine options
for multiple caps. Each invocation replaces the last. Run `shadow.limit`
without options to reset. Neither command changes saved settings.
See the [frame pacing tests](docs/testing/frame-pacing.md) for the ride
setup, results and limits.

`inspect` prints the one-second summary, the latest samples from both apps,
their ages and the most recent image path at the requested time. Omit
`--at` for the latest position. Add `--log-lines N` to see the last N
log and control lines through that instant. This works during recording
and for earlier events outside the viewer's 4000-line preview.
`report` rebuilds the summary and viewer from an interrupted
recording. To profile apps on different machines, record locally on each,
copy both folders to one machine and use `combine`. Synchronize clocks first.
The offset is added to server timestamps in the combined report. For
example use `-150` if the server clock is 150 ms ahead. The original files
stay unchanged.

CPU is per logical core. GPU timings are delayed per-pass measurements where
the driver supports them. GPU allocations are the game's estimate. Missing
data appears as a dash. Arming the desktop enables GPU queries, and reading
images back adds work. Compare a run without images before attributing a
slow frame to the app.

To investigate a freeze, click a peak in **Desktop frame** and check
**Since frame or tick** just before it. If the server keeps ticking, compare
the GPU passes and pipeline compilation with the desktop's CPU and disk
activity. If the server falls behind too, select **Server** and compare
simulation and broadcast work with the time spent after broadcast. Use
**Controls** to compare a steering change, a Bluetooth interruption or a
missed input with what was visible then.
See [spec 11.4.6](SPECIFICATION.md#1146-joint-native-diagnostics)
for timing, counters and limits.

### Bot clients (`ocw-bot`)

`ocw-bot` (crate `apps/bot`, no Bevy) is a headless client: remote riders
that join an `ocw-server --listen` over QUIC like the desktop app does
(Hello, sensor samples from a virtual rider at 4 Hz, snapshots, prediction of
the own rider) and report what they saw:

```bash
cargo run --release -p ocw-bot -- --server HOST[:PORT] --server-cert 3f9a…c2 \
    --riders 3 --seconds 120 [--route loop|hills | --route-file F.route] [--follow NAME]
```

Options: `--riders N` (one connection each, named `PREFIX-1`, …;
`--name-prefix`, default the `--label`, which defaults to the OS),
`--seconds S` (0 = until the server shuts down), `--power W` (base power,
default 200), `--weight KG`, `--follow NAME` (keep a few metres ahead of that
rider, e.g. a desktop client, instead of riding the own power), `--index K`
(first rider's index across several processes: gaps and looks),
`--insecure-dev` (server on this machine), `--join-timeout S`, `--report
PATH` (JSON). It ends with one `OCW-BOT-REPORT {json}` line; the exit code is
0 if every rider joined and none lost its connection. The course must be the
server's (`--route` = its `--test-route`, or the same `--route-file`); bots do
not ride road graphs (free ride, package routes). `ocw-bot verdict
--server-stats stats.json --processes N --riders-per-process R [--client NAME]...
BOT-OUTPUT...` checks a whole run (used by the multiplayer test; `--client`
names the GUI clients that took part).

### Multiplayer test across machines

```bash
make test-multiplayer        # scripts/test-multiplayer.sh
```

Runs `ocw-server --listen` and the kiosk's desktop client on `marge` (the
kiosk joins as "Kiosk" over 127.0.0.1) and two `ocw-bot` riders on each
reachable build machine (`marge`, `macos`, `Win11Builder`, `leela`;
unreachable ones are skipped), all on the kiosk's course (its route file is
copied to the bot machines), for 180 s. It builds the release binaries
first, pins the server's certificate on every client, switches the kiosk
into the session (through `ocw-desktop.args`) and back afterwards, and ends
with a verdict (`RESULT: PASS` / `FAIL`): all clients joined and stayed,
everyone saw everyone moving, snapshots at 10 Hz without gaps, prediction
error, server tick timing. Logs, `stats.json`, the verdict and the kiosk's
screenshots and short video are in `test-output/multiplayer/<run>/`, the
images also in the `test-output/` build history. While the kiosk's desktop
session is locked (screen off), a window that waits for the display's refresh
draws only once a second, so the test runs the kiosk with `--no-vsync
--max-fps 60` and it takes its pictures anyway. Without a kiosk (or with a
kiosk build older than these options while locked) a headless desktop client
"Camera" (weston on the same machine, release build on the GPU) rides along
and takes the pictures instead (`OCW_MP_CAMERA=auto`, `1` always, `0` never). The videos (15 s, `OCW_MP_VIDEO_S`) are the app's own
real-time 25 fps recordings with the FPS counter on; the summary lists the
camera's measured render rate. On macOS the bots run under `caffeinate -i -s`, so the
Mac does not doze off during the run. Settings: `OCW_MP_BOTS`
(machines), `OCW_MP_RIDERS`, `OCW_MP_SECONDS`, `OCW_MP_VIDEO_S`, `OCW_MP_PORT`, `OCW_MP_KIOSK=0`
(bots only), `OCW_MP_CAMERA`, `OCW_MP_BUILD=0`, `OCW_MP_SERVER`, `OCW_MP_HOST` (see the
script's header and spec §11.4.1). The server's address comes from
`config/machines.toml` and is never printed (logs have it replaced). The
test changes no firewall: if a bot gets no answer, it reports that UDP 47800
on the server machine seems blocked from that machine – open it there for
UDP to fix it.

### Hosting your own world server

A world server is a **static HTTPS file server**: nginx, Caddy, Apache, an S3-style bucket or GitHub Pages (up to 1 GB). OCW needs no program of its own on the server. The desktop app downloads packages from it into its cache. The browser app streams them tile by tile.

The server needs to:

- **Serve HTTPS.** Browsers need it; the desktop also accepts `http://` and plain directories.
- **Answer HTTP range requests** (`Accept-Ranges: bytes`, `206 Partial Content`). The desktop resumes interrupted downloads with them, and the browser fetches single tiles with them.
- **Send CORS headers if browser riders open the app from another site**, for example the public preview at `newkit.github.io`:
  - `Access-Control-Allow-Origin: *` (or the app's origin);
  - `Access-Control-Allow-Headers: Range`;
  - `Access-Control-Expose-Headers: Content-Range, Accept-Ranges, Content-Length`.

  When the app and the worlds come from the same server, no CORS is needed.
- **Not transform the files.** Gzip on the fly breaks byte ranges. The packages are already compressed where it helps, so turn compression off for `.ocwpkg`.

**1. A package.** Build one with `world-builder package …` (see [World builds](#world-builds)) or take one from a [release](https://github.com/newkit/OCW/releases), together with its `*.ocwpkg.manifest.json`.

**2. Your own keys.** A root key certifies a signing key, and the signing key signs the package. Riders trust your root by its public key. Keep `root.key` offline; the secret keys stay in `~/.config/ocw/keys` (`$OCW_KEY_DIR`) and never go on the server.

```bash
world-builder keys init-root --name "Ada's worlds"                   # once: root.key + root.pub.json
world-builder keys new-signing --name "ada 2026" --days 365          # a signing key, certified by the root
world-builder sign --key ~/.config/ocw/keys/ada-2026.key tenerife.ocwpkg
world-builder verify tenerife.ocwpkg --trust-root ~/.config/ocw/keys/root.pub.json
```

**3. Publish into the server's directory.** `world-builder publish` writes the layout the apps expect:
- `worlds/<id>/<version>/manifest.json`;
- `worlds/<id>/<version>/<package>.ocwpkg`;
- `worlds/<id>/latest`, which holds the newest version number.

Run it once per package. A new version goes next to the old one, and `latest` moves.

```bash
world-builder publish tenerife.ocwpkg --out /srv/ocw/worlds
# /srv/ocw/worlds/europe/spain/tenerife/8/manifest.json, …/tenerife.ocwpkg, …/tenerife/latest
```

**4. Serve it.** A minimal Caddy site (`/etc/caddy/Caddyfile`), with HTTPS certificates from Let's Encrypt. Range requests are built in:

```caddyfile
worlds.example.org {
	root * /srv/ocw
	file_server
	header /worlds/* {
		Access-Control-Allow-Origin *
		Access-Control-Allow-Headers Range
		Access-Control-Expose-Headers "Content-Range, Accept-Ranges, Content-Length"
	}
}
```

The same in nginx (inside the `server { … }` with your TLS settings):

```nginx
location /worlds/ {
    root /srv/ocw;
    gzip off;
    add_header Access-Control-Allow-Origin * always;
    add_header Access-Control-Allow-Headers Range always;
    add_header Access-Control-Expose-Headers "Content-Range, Accept-Ranges, Content-Length" always;
    if ($request_method = OPTIONS) { return 204; }
}
```

Check it from a shell. The second line must answer `206` with a `Content-Range`:

```bash
curl -sI https://worlds.example.org/worlds/europe/spain/tenerife/latest
curl -s -o /dev/null -D - -H 'Range: bytes=0-15' https://worlds.example.org/worlds/europe/spain/tenerife/8/tenerife.ocwpkg | grep -iE '^HTTP|content-range'
```

**5. Riders: desktop.** Trust your root once, then fetch and ride:

```bash
mkdir -p ~/.config/ocw/trusted-roots && cp root.pub.json ~/.config/ocw/trusted-roots/ada.pub.json   # or --trust-root root.pub.json
ocw-desktop --fetch-world https://worlds.example.org/worlds/europe/spain/tenerife/8/manifest.json
ocw-desktop --world europe/spain/tenerife --free-ride
```

`root.pub.json` holds only the public key, so you can hand it out freely. Riders should compare its `key_id` with you over a channel they trust.

**6. Riders: browser.** Give the manifest's URL as `world=`, for example `https://YOUR-APP/?world=https://worlds.example.org/worlds/europe/spain/tenerife/8/manifest.json&route=puerto-de-la-cruz-teide`.
- **Trust in the browser:** a world signed with a key the browser doesn't know opens the **trust dialog**. It shows the claimed signer name (unverified), the key's full fingerprint, the world and its data sources. *Trust this key* remembers the key in this browser, *Load once* loads it for this visit, and *Cancel* is the default.
- **Your own key:** sign with a user key (`world-builder keys init-user --name "…"`; the signed manifest carries its root) and tell riders your fingerprint (`world-builder keys fingerprint FILE`) over a channel they trust.
- **On a page served from `localhost`** (`make web-serve`), `trust-root=HEX` still adds a root directly: the `public_key` hex from `root.pub.json`.

**7. Licences.**
- Packages built from OpenStreetMap contain a Derivative Database under the **ODbL**. Offer the OSM extract the package was built from next to it, as our releases do: a link or the file in the same directory is enough.
- Keep the attributions of the manifest. The apps show them in the World menu and on the credits page.
- Elevation and imagery sources have their own notices, listed in each manifest.

**Multiplayer:** a game server that rides a world (`ocw-server --world …`, [Hosting a ride over the network](#hosting-a-ride-over-the-network)) loads the package from its own disk or cache. The world server only delivers packages to the riders.

## Build infrastructure

OCW is built and tested on dedicated **build machines**, never on the machine
you work on (the *coordinator*). The coordinator holds the git checkouts (the
main checkout and the agents' worktrees), the machine configuration and the
build dashboard; `scripts/remote.sh` copies a working tree to a build machine
and runs a command there. Everything is bash, PowerShell and Python 3
(standard library only); on the coordinator nothing needs root but the
optional `loginctl enable-linger` for the dashboard service. Spec §11.2
has the architecture and the decisions behind it.

**Machines and roles** (the names are the `name`s in `config/machines.toml`):

| Machine | System | Used for |
|---|---|---|
| `marge` | Debian, 12 cores, AMD GPU, Bluetooth with the Wahoo KICKR, kiosk screen | The main Linux machine: full checks (fmt, clippy plain and with voice, `cargo test --workspace`, `make test-wasm`), X11 / Wayland screenshots and videos, scene renders, world packages, the kiosk, BLE hardware tests, release AppImages, the multiplayer test's server |
| `leela` | Fedora, 16 cores, AMD GPUs, second kiosk screen | **Excluded from building** (since 2026-11-13, disabled in the dashboard): only its own kiosk (Tenerife); deploys stay allowed |
| `macos` | Mac M1, 8 cores, 16 GB | macOS builds and checks (app bundle, CoreBluetooth / CoreAudio), smaller tasks: a crate's tests, clippy, the wasm check |
| `Win11Builder` | Windows 11, 6 cores, 8 GB | **Windows-related builds only:** Windows checks of merged code, Windows-specific fixes, Windows release zips; one slow build slot |

A merge is checked fully on marge, the touched crates on the Mac, and the
Windows check runs on Win11Builder. Which machines may build, and with how
many slots, is set in the [build dashboard](#build-dashboard).

**The tools at a glance:**

| Task | Tool | Output |
|---|---|---|
| Set up a build machine | [Build servers](#build-servers): `make deps-*`, `scripts/setup-windows-buildserver.ps1`, `make deps-sccache` | – |
| Build and test remotely | [`scripts/remote.sh MACHINE run 'CMD'`](#remote-builds) | the command's output; `test-output/build-log/DAY/` |
| See and steer the machines, answer the spec's questions | [build dashboard](#build-dashboard) (`tools/build-dashboard/`, port 8765) | `config/build-machines.toml`, `test-output/answers/`, `test-output/build-log/DAY/*.jsonl` |
| Free disk on the machines | [`scripts/remote-gc.sh`, the janitor](#disk-cleanup) | `test-output/build-log/DAY/janitor.jsonl` |
| Put the latest build on a screen | [`scripts/deploy-test.sh MACHINE`, `scripts/ocw-kiosk.sh`](#kiosks-and-deploys) | `/var/tmp/ocw` on the machine |
| Measure builds, world builds, frame rates | [`make build-profile`, `scripts/world-profile.sh`, `scripts/measure-fps.sh`](#profiling-and-measuring) | `test-output/build-profile/`, `test-output/world-profile/` |
| Screenshots, videos, scenes, multiplayer and browser tests | [`make test-*`, `drive.sh`, `scripts/render-scenes.sh`](#test-and-media-harness) | `test-output/` with its `index.md` |
| Release builds | [`scripts/build-appimage.sh`, `build-macos-app.sh`, `prepare-world-release.sh`, `make release-*`](#releases) | `target/…`, GitHub Releases |
| World packages | [`scripts/fetch-pilot.sh`, `scripts/build-<region>.sh`](#world-builds) | `data/` on the build machine |
| The art project (OCW Build Diary) | its own repository, [newkit/OCW-ART](https://github.com/newkit/OCW-ART) (a checkout next to this one) | OCW-ART's `build-history/`; published on the deploy server: [the site](https://ocw-art.newk.it/), [the files](https://ocw-files.newk.it/art/) |

**Where the configuration and the results live** (all git-ignored; in a git
worktree the tools read the main checkout's `config/` and write the main
checkout's `test-output/`):

| Path | Contents |
|---|---|
| `config/machines.toml` | The machines, edited by hand: a copy of the documented template `config/machines.example.toml` (`name`, `os`, `host`, `user`, `identity_file`, `shell`, `repo_path`, optional `port`, `slots`, `jobs`, `sccache_size`, …) |
| `config/ssh/` | The private keys and `known_hosts` (connections are verified strictly) |
| `config/build-machines.toml` | The dashboard's machine settings: enabled / disabled, build slots, reason, note – the source of truth for which machines may build |
| `config/dashboard-token` | The dashboard's write token (random, mode 0600, created on its first start) |
| `test-output/build-log/DAY/` | `runs.jsonl` and one `HHMMSS-MACHINE-PID.log` per `remote.sh run`, `servers.jsonl` (the dashboard's status every minute: what changed since the line before; whole again with `tools/build-dashboard/server_log.py cat FILE`), `machines.jsonl`, `janitor.jsonl` |
| `test-output/answers/` | `answers.jsonl` and `inbox.log`: answers given on the dashboard |
| `test-output/YYYY-MM-DD/`, `index.md` | Every screenshot and video of the test runs, the build history (never deleted: the art project uses all of it) |

Never print, copy or commit the contents of `config/machines.toml`,
`config/ssh/` or `config/dashboard-token`; the tools mask host names, users,
addresses and key paths in everything they log or show.

### Build servers

Setting up a build machine for `scripts/remote.sh`. Details and background:
[config/README.md](config/README.md).

#### 1. On this machine: key and entry

```bash
cp config/machines.example.toml config/machines.toml      # once; then add an entry per machine
mkdir -p config/ssh && chmod 700 config/ssh
ssh-keygen -t ed25519 -N "" -C "ocw-build" -f config/ssh/ocw_build_ed25519   # one key per machine is best
```

An entry in `config/machines.toml` needs `name`, `os` (`linux` / `macos` /
`windows`), `host`, `user`, `identity_file`, `shell` and `repo_path`; `slots`
(build slots), `jobs` (cargo jobs) and `sccache_size` are optional (`[defaults]`
or per machine). See the documented template.

#### 2. On the build machine: SSH server, build user, key

**Linux (Debian / Ubuntu):**

```bash
sudo apt install openssh-server && sudo systemctl enable --now ssh
```

**Linux (Fedora):**

```bash
sudo dnf install openssh-server && sudo systemctl enable --now sshd
sudo firewall-cmd --permanent --add-service=ssh && sudo firewall-cmd --reload   # if firewalld is active
```

Then, as the build user (a separate account is best), install the public key:

```bash
mkdir -p ~/.ssh && chmod 700 ~/.ssh
echo '<contents of config/ssh/<key>.pub>' >> ~/.ssh/authorized_keys && chmod 600 ~/.ssh/authorized_keys
```

**macOS:** *System Settings → General → Sharing → Remote Login* on (for the
build user), then add the public key to `~/.ssh/authorized_keys` as above.

**Windows (10 / 11, any language):** copy `scripts/setup-windows-buildserver.ps1`
and the public key (`.pub`, never the private key) to the machine, open
**PowerShell as Administrator** and run:

```powershell
Set-ExecutionPolicy -Scope Process -ExecutionPolicy Bypass   # allow scripts in this window only
.\setup-windows-buildserver.ps1 -PublicKeyFile .\ocw_build_ed25519.pub
```

It installs and starts the OpenSSH server (automatic start, firewall rule,
PowerShell as login shell), creates the local, non-admin build user `claude`
(`-User NAME` to change; asks for its password) with the key, and a writable
repo folder (`-RepoPath`, default `C:\src\OCW`). It is safe to run again. To
allow scripts permanently for your user instead:
`Set-ExecutionPolicy -Scope CurrentUser -ExecutionPolicy RemoteSigned`, and
`Unblock-File .\setup-windows-buildserver.ps1` for a downloaded script.

Then, still **as Administrator**, install the build toolchain. Rust on
Windows links with Microsoft's linker, so the **Visual Studio Build Tools**
with the C++ workload (MSVC compiler and linker, Windows SDK) are required;
they are installed system-wide, which the non-admin build user cannot do
itself, and `winget` is usually not available to that user either:

```powershell
winget install --id Microsoft.VisualStudio.2022.BuildTools -e `
  --override "--quiet --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
```

(Several GB; or use the installer *Build Tools for Visual Studio* from
visualstudio.microsoft.com and select **Desktop development with C++**.)
Git and make are optional: `remote.sh` copies the tree with `tar`, which
Windows has built in.

Rust itself is installed **as the build user** (no admin rights needed), e.g.
over SSH from this machine:

```bash
scripts/remote.sh <name> ssh 'Invoke-WebRequest https://win.rustup.rs/x86_64 -OutFile $env:TEMP\rustup-init.exe; & $env:TEMP\rustup-init.exe -y --default-toolchain none'
scripts/remote.sh <name> run 'rustup show active-toolchain'   # installs the pinned toolchain
```

Check the Windows machine: a *Private* network profile, sleep disabled
(*Settings → System → Power*), and a fixed IP address (e.g. a DHCP
reservation) – otherwise SSH fails with *no route to host*.

#### 3. On this machine: host key and test

```bash
ssh-keyscan -p 22 <host> >> config/ssh/known_hosts                  # once (connections are verified strictly)
scripts/remote.sh <name> ssh 'uname -a'                              # Windows: '$PSVersionTable.PSVersion'
```

#### 4. Build tools on the machine

| OS | Command (in the copied checkout, e.g. `scripts/remote.sh <name> run 'make …'`, or locally on the machine) |
|---|---|
| Linux | `make deps-linux` – detects Debian/Ubuntu (apt), Fedora (dnf) or Arch (pacman), installs the packages (sudo; run it yourself in a terminal there), rustup with the pinned Rust and appimagetool (to `~/.local/bin`, for AppImages); or the parts: `make deps-linux-debian` / `-fedora` / `-arch`, `make deps-rust`, `make deps-appimage` (no sudo). On Debian / Ubuntu `deps-linux-debian` also runs `make deps-llvm-debian`: clang, lld and libclang 21 from the LLVM apt repository (apt.llvm.org; adds its key to `/etc/apt/keyrings/apt.llvm.org.asc` and `/etc/apt/sources.list.d/llvm-21.list`), needed by the voice feature's WebRTC build (`webrtc-sys`) – Debian 13 ships only clang 19 (the build looks for `clang++` unless `CXX` is set, so use `CXX=clang++-21`); the GLib / GIO headers it also needs on Linux are in every distribution's package list (`libglib2.0-dev`, `glib2-devel`, `glib2`); another version with `make deps-llvm-debian LLVM_VERSION=22` |
| macOS | `make deps-macos` – Xcode Command Line Tools, rustup, ffmpeg (if Homebrew is installed; otherwise it prints the commands to install Homebrew and ffmpeg, which needs an admin password) |
| Windows | `make deps-windows` – winget: Git, Visual Studio Build Tools (C++), rustup (needs GNU make, e.g. `winget install ezwinports.make`) |

rustup can also be installed without sudo and without touching shell
profiles: `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --no-modify-path --default-toolchain none`
(`remote.sh` loads `~/.cargo/env` itself).

**Compiler cache:** `make deps-sccache` in a checkout on a Linux x86_64 or
macOS arm64 machine (a pinned, SHA-256-checked release to `~/.local/bin`, no
sudo); for Windows, from the coordinator: `make deps-sccache-windows
MACHINE=Win11Builder` (`scripts/install-sccache.ps1`, the MSVC build to
`%USERPROFILE%\.local\bin`). Installed on marge, the Mac and Win11Builder;
`remote.sh` uses it whenever it is there.

**Test runner:** `make deps-nextest` (part of `make deps` on Linux and macOS)
installs `cargo-nextest` with rustup's cargo (`cargo install cargo-nextest
--locked`); `scripts/merge-check.sh` runs its test halves with it and falls
back to `cargo test` where it is missing. Installed on marge, leela and the
Mac (`scripts/remote.sh MACHINE run 'make deps-nextest'`).

**Windows drives:** `make windows-move-toolchain MACHINE=Win11Builder` shows
what moving `CARGO_HOME`, `RUSTUP_HOME` and the sccache cache from C: to
`B:\toolchain` would do (sizes on C:); `APPLY=1` moves them
(`scripts/windows-move-toolchain.ps1`: copy, user variables, `cargo
--version` check, then the old directories go). On Windows, add the build
user to "Performance Monitor Users" for the dashboard's processor queue
length ([tools/build-dashboard/README.md](tools/build-dashboard/README.md#windows-permissions)).

### Remote builds

`scripts/remote.sh MACHINE ACTION …` is the one way builds and tests reach a
build machine:

| Action | What it does |
|---|---|
| `run 'CMD'` | Snapshot the working tree, wait for a build slot, sync the snapshot into the machine's checkout and run `CMD` there (`~/.cargo/env` loaded; Windows: PowerShell); copies a changed `Cargo.lock` back; exits with `CMD`'s code |
| `sync` | Only the snapshot and the sync |
| `ssh ['CMD']` | Plain ssh (no sync, no slot) |
| `fetch REMOTE_PATH LOCAL_DIR` | Copy files back from the checkout (e.g. `test-output/scenes`) |
| `put LOCAL_FILE… REMOTE_DIR` | Copy files into `REMOTE_DIR` of the checkout, also git-ignored ones (logs, world data); no sync |
| `field KEY` | Print one of the machine's settings (`os`, `slots`, `repo_path`, …) for scripts; never log `host` |
| `enabled` | Exit 0 if the machine is enabled for building, else print why not and exit 3 (no ssh) |
| `slots` | Print the machine's effective build slots (no ssh) |

```bash
scripts/remote.sh marge run 'cargo test --workspace'                  # full tests on marge
scripts/remote.sh macos run 'cargo clippy -p ocw-sim --all-targets -- -D warnings'
scripts/remote.sh Win11Builder run 'cargo test -p ocw-devices'        # Windows: PowerShell syntax
scripts/remote.sh marge run '.claude/skills/run-ocw/drive.sh shot-wayland /tmp/ocw.jpg 6 -- --virtual'
scripts/remote.sh marge fetch test-output ./from-machine               # copy results back
scripts/remote.sh leela enabled; echo $?                              # 3: disabled in the dashboard
```

- **Checkouts:** `main` builds in the machine's `repo_path`; any other branch
  in its own checkout `<repo_path>-<branch>` (`/` becomes `-`, e.g.
  `OCW-worktree-agent-<id>` for an agent worktree), with its own `target/`, so
  parallel work never collides (`OCW_REMOTE_DIR` picks another directory).
  Each is several GB: clean up after merging (see [Disk cleanup](#disk-cleanup)).
- **Snapshot and sync:** the tree (tracked and untracked files, not
  git-ignored ones, never `config/`) is copied into a temporary snapshot the
  moment `remote.sh` is called; a run that waits for a build slot syncs that
  snapshot only once it holds the slot (Linux, macOS: a handshake over ssh;
  Windows syncs at once unless `OCW_WIN_HANDSHAKE=1`). Files are compared by
  content (rsync `--checksum`; Windows: tar with a manifest of what is
  there), and changed ones get the time of the copy – never the source mtime,
  so cargo never keeps a stale build after a revert or a branch switch.
  `data/` and `target/` are git-ignored and never sent: world data is built on
  the machine or copied there with `put`.
- **Build slots and the queue:** only so many runs build at once per machine
  (Linux 2, macOS 1, Windows 1 by default; marge has 3 set in the
  dashboard), because each parallel Bevy build needs 4–5 GB. The slot count
  is `OCW_REMOTE_SLOTS` for one call, else the dashboard's setting
  (`config/build-machines.toml`), else `slots` in `machines.toml`, else the OS
  default; 0 means no limit. A run that finds all slots taken prints
  "remote.sh: waiting for a free build slot", polls every second and takes
  the first free slot in order of arrival (Linux, macOS; Windows takes the
  first free one). A waiting run gives up when its ssh session ends. Slot
  locks: Linux `flock` on `/tmp/ocw-build-slot-N.lock`, macOS a `mkdir` lock
  `/tmp/ocw-build-slot-N.d`, Windows `%TEMP%\ocw-tasks\slot-N.lock`; the OS
  frees them when a run dies.
- **Task markers:** while it runs, every `run` leaves
  `/tmp/ocw-tasks/PID-START.json` on the machine (Windows:
  `%TEMP%\ocw-tasks\`) with the checkout, branch, command (≤ 200 characters),
  start time, PID, its state (`waiting` or `running` in slot N) and the slot
  count – what the dashboard shows as jobs and queue, and what the cleanup
  tools check before they touch a checkout. Stale markers (PID gone) are
  ignored by the dashboard and swept by the next run.
- **Cargo jobs:** branch checkouts build with 4 jobs (`CARGO_BUILD_JOBS`), the
  main checkout with all cores; `jobs = N` in `machines.toml` caps both, and
  `OCW_REMOTE_JOBS=N` overrides it for one call. Win11Builder needs at most 2
  (each MSVC link of a Bevy binary takes ~5 GB, 3 jobs ran out of memory):
  pass `OCW_REMOTE_JOBS=2`, or set `jobs = 2` in its entry.
- **Compiler cache:** with `sccache` installed, `remote.sh` sets
  `RUSTC_WRAPPER` for every run, so all checkouts on a machine share compiled
  dependencies and a new agent checkout does not compile Bevy from scratch
  (cache size `sccache_size`, default 30 GB).
- **Build id:** remote checkouts have no `.git`, so `remote.sh` passes the
  commit (`scripts/build-id.sh`, e.g. `63910f2-dirty`) as `OCW_BUILD_ID`; the
  HUD and `ocw-desktop --version` show it.
- **Dev profile change:** when the `[profile.dev*]` / `[profile.test*]`
  sections of `Cargo.toml` change, `remote.sh` removes the checkout's
  `target/debug` once before the build (`OCW_PROFILE_SWEEP=0` keeps it).
- **Disabled machines:** `run` and `sync` on a machine disabled in the
  dashboard fail at once with the reason and exit code 3; `ssh`, `field`,
  `fetch`, `put` and deploys (`OCW_REMOTE_DEPLOY=1`, set by
  `scripts/deploy-test.sh`) stay allowed.
- **Build log:** every `run` is recorded in the main checkout's
  `test-output/build-log/DAY/`: a line in `runs.jsonl` (machine, OS,
  checkout, branch, command, start, seconds, exit code, the sync time
  `sync_s`, cargo's own build time `cargo_s`, the crates compiled, the
  slot wait `wait_s`) and the run's output in `HHMMSS-MACHINE-PID.log`, with
  host, user and key path replaced by the machine name (`OCW_BUILD_LOG=0`
  turns it off). The OCW Build Diary uses it for compile hours per machine.

Environment variables of `remote.sh` (all for one call):

| Variable | Effect |
|---|---|
| `OCW_REMOTE_SLOTS=N` | Build slots on the machine (0 = no limit) |
| `OCW_REMOTE_JOBS=N` | Cargo jobs (empty = all cores) |
| `OCW_REMOTE_DIR=PATH` | Use another checkout on the machine |
| `OCW_REMOTE_DEPLOY=1` | Allowed on a machine disabled for building (deploys) |
| `OCW_SCCACHE=0` | Build without sccache |
| `OCW_BUILD_LOG=0` | Do not record the run in the build log |
| `OCW_PROFILE_SWEEP=0` | Keep `target/debug` after a dev profile change |
| `OCW_WIN_HANDSHAKE=1` | Windows: sync only once the run has its slot |
| `OCW_SEED=1` | A new checkout starts with a copy-on-write clone of the main checkout's `target/` (APFS, Btrfs, XFS; off: no gain when measured) |
| `OCW_CARGO_SPLIT=1` | Voice builds in their own build directory `target/build-voice` (`scripts/cargo-shim/cargo`; off: no gain when measured) |
| `OCW_REMOTE_CONFIG=DIR` | Another config directory (used by `scripts/test-remote.sh`) |

**Windows** (measured on 6 cores / 8 GB): the first `cargo build
--workspace` takes about 50 min, `cargo clippy --workspace --all-targets` 10
min, `cargo test --workspace` 5 min on top. Commands run in PowerShell 5.1:
chain with `;` (not `&&`), and leave out `2>&1` (it turns cargo's stderr into
error records); filter output locally instead (`remote.sh … run 'cargo test
--workspace' 2>&1 | grep …`). The exit code is that of the last native
program. GUI programs cannot open windows over SSH (session 0); GUI runs
need the scheduled-task approach (`display = "interactive-task"`, not set
up yet). Keep Win11Builder to Windows-related builds: its single slot is
slow and other work queues behind it.

**GPU runs:** screenshots and videos on machines with a real GPU use the
Wayland modes (`shot-wayland`, `video-wayland`; headless weston). Xvfb (X11)
cannot present a real GPU's Vulkan output (no DRI3), so `drive.sh` runs X11
modes on Mesa's lavapipe (`WGPU_ADAPTER_NAME=llvmpipe`; `OCW_X11_ADAPTER=NAME`
picks another, `OCW_X11_ADAPTER=` leaves the choice to wgpu). The build user
on marge is in the `render` group (for weston's GPU renderer). The app itself
restarts once on an adapter that can present to the window when the first
one cannot (`apps/desktop/src/surface.rs`).

**Troubleshooting:** `Connection refused` – no SSH server running (step 2).
`Connection timed out during banner exchange` – the machine is overloaded or
hanging (e.g. out of memory). `Host key verification failed` – step 3 missing
or the machine was reinstalled (remove its old line from
`config/ssh/known_hosts`). Exit code 3 – the machine is disabled in the
dashboard. On Windows, a key in the wrong file for an admin account
(`C:\ProgramData\ssh\administrators_authorized_keys`) or a network set to
*Public* are the usual causes; the server log is in Event Viewer under
*Applications and Services Logs → OpenSSH*.

### Build dashboard

<a id="dashboard"></a>The build dashboard (`tools/build-dashboard/`, full
reference in its [README](tools/build-dashboard/README.md)) is a web page and
JSON API on the coordinator that shows what every build machine is doing and
steers them: machines, load, jobs and queue, disks and the janitor, the
machines' build settings, and the spec's open questions with answer boxes.
Python 3 standard library only.

**Start it as a service** (systemd user service, no root; starts now and at
every login, restarts on failure):

```bash
make dashboard-install                       # installs ~/.config/systemd/user/ocw-build-dashboard.service
systemctl --user status ocw-build-dashboard  # running?
systemctl --user restart ocw-build-dashboard # after updating the dashboard's code
journalctl --user -u ocw-build-dashboard     # its log
sudo loginctl enable-linger $USER            # once: start at boot without a login
make dashboard-uninstall                     # stop and remove it
```

The service runs `tools/build-dashboard/dashboard.py --port 8765` from the
checkout you installed it from (the main checkout); restart it after merging
changes to the dashboard. Keep one serving instance only (it holds the port
and runs the janitor); `--once` and `--janitor-plan` are safe beside it.

**Or run it by hand / once:**

```bash
python3 tools/build-dashboard/dashboard.py                    # serve on port 8765, all addresses
python3 tools/build-dashboard/dashboard.py --host 127.0.0.1   # only this machine
python3 tools/build-dashboard/dashboard.py --once             # poll every machine once, print text, exit
python3 tools/build-dashboard/dashboard.py --once --json      # the same as JSON (= /api/status)
make janitor-plan                                              # what the janitor would delete now (dry run)
curl -s localhost:8765/api/status                              # JSON for scripts
```

Options: `--port N`, `--interval S` (poll interval, 5 s), `--config DIR`,
`--spec FILE`, `--janitor off|dry-run|on` (default on), `--janitor-plan`,
`--no-answers` and `--no-machine-settings` (read-only page), `--no-record` /
`--record DIR` (the build log), `--no-context` (describe jobs from their
commands only), `--show-prompts`, `--no-control-master`.

**Open it** at `http://localhost:8765/` on the coordinator, or at
`http://<coordinator>:8765/` from any device on the LAN – it works at phone
width, with touch, keyboard and mouse, so questions can be answered from a
phone. The page refreshes every 5 s; each machine is polled over one SSH
call with a read-only snippet (shared control socket).

**What the page shows**, top to bottom:

- **Banner:** red, naming every disk above 92 % use.
- **Overview:** machines online, running tasks, runs waiting for a slot,
  build slots used of the total (disabled machines left out), open
  questions.
- **One card per machine:** online / unreachable (with the error kind),
  CPU, load per core (Windows: runnable threads), memory, swap, disks (home
  and the checkouts' volume; Windows: the build drive and C:, amber above
  75 %, red above 85 %), uptime; its **build settings** (below); the slots in
  use and who holds them; the **queue** of runs waiting for a slot, oldest
  first; the **running tasks** – checkout (`main`, `agent <id>`, a branch),
  command, running time, slot, and CPU and memory per process kind (cargo,
  rustc, link, build script, test binary, the app, ffmpeg, weston, Xvfb);
  the **kiosk** where one is installed (app running, deployed build,
  connected Bluetooth devices by name).
- **What each job is for:** every running and queued job gets one sentence
  on what it tries to achieve, built by fixed rules from its command and its
  context (the agent's task, or the latest commit or merge of the main
  checkout), e.g. "Merge wheels on the road – checking clippy and all tests
  on macOS"; the full breakdown is the tooltip.
- **Open questions:** every `- **Q<n> – …**` question of
  `SPECIFICATION.md`, grouped by phase, with its text and proposal; decided
  ones behind "show decided"; milestones blocked by an open question under
  *Blocked work*. The spec stays the only place where questions are written
  and decided; the page re-reads it when it changes.
- **Janitor:** its mode and schedule, the last pass per machine (when,
  routine or full disk, what it deleted – or would delete in dry-run mode –
  how much it freed, and why), the recent log entries, and the size of
  `test-output/` (never deleted).

**Answering a question:** type the answer in the question's box, or press
"Accept proposal" or one of the option buttons (they fill the box), then
"Send answer". The answer is appended to `test-output/answers/answers.jsonl`
(with the exact question text from the spec, the time and the spec version;
a later answer to the same question supersedes the earlier one) and as one
line to `test-output/answers/inbox.log`, which the coordinator watches
(`tail -n 0 -F test-output/answers/inbox.log`, or `GET
/api/answers?since=<unix time>`). The question shows "answered – waiting for
the coordinator" until the decision is recorded in the spec; then it is
listed as decided.

**Enabling and disabling machines, build slots:** each machine card has an
**Enabled / Disabled** toggle (disabling asks for an optional reason), a
**slots stepper** (− N +, 1–8) and a **Note…** button. The settings are
stored in `config/build-machines.toml` and take effect at once:
`scripts/remote.sh` refuses `run` / `sync` on a disabled machine (exit 3;
deploys, `ssh`, `fetch`, `put` stay allowed; the multiplayer test skips it as
a bot machine), and a changed slot count applies to runs started afterwards
(a running run keeps its slot). The dashboard and the janitor still probe a
disabled machine (read-only). From a shell:

```bash
python3 tools/build-dashboard/build_machines.py list
python3 tools/build-dashboard/build_machines.py set leela --disable --reason "kiosk only"
python3 tools/build-dashboard/build_machines.py set marge --slots 3 --note "full checks"
```

Every change (page or CLI) is a JSON line in
`test-output/build-log/DAY/machines.jsonl`.

**The janitor** is a thread of the dashboard that keeps the build machines'
disks from filling up: see [Disk cleanup](#disk-cleanup).

**Token and safety:**

- **Writing needs the token** in `config/dashboard-token` of the main
  checkout (git-ignored, created with a random value and mode 0600 on the
  first start). The page asks for it once – read it on the coordinator,
  never paste it into chats or logs – keeps it in the browser's
  localStorage and sends it as the `X-OCW-Token` header. Answers and machine
  settings without it, or with a wrong one, get 403 and nothing is stored.
  The token is never logged, served or written to the answer files.
- **Reading is open** to anyone on the LAN (the page, `/api/status`,
  `/api/answers`): use `--host 127.0.0.1` to keep it to the coordinator.
- **No secrets on the page:** machines appear by their config `name`; all
  text from the machines and from ssh is masked (addresses, `user@host`,
  home directories, MAC addresses) before it is stored or served; all text
  is HTML-escaped; inputs are validated (machine names only from
  `machines.toml`, slots a JSON integer 1–8, text without control
  characters, at most 200 characters).
- **What it changes:** only the answer files, `config/build-machines.toml`
  and the janitor's deletions of build output. The poll snippets change
  nothing on the machines (POSIX ones run under `/bin/sh`, never the login
  shell).

**Build log:** while it runs, the dashboard writes its masked status once a
minute to `test-output/build-log/DAY/servers.jsonl` for the art project
(`--no-record` turns it off), next to `remote.sh`'s `runs.jsonl` and the
`machines.jsonl` and `janitor.jsonl` logs. The page itself does not show the
build log.

**Tests:** `python3 -m unittest discover -s tools/build-dashboard -p
"test_*.py"` (no network; run them on a build machine via `remote.sh`).

### Disk cleanup

Every branch checkout on a build machine has its own `target/` (several GB to
tens of GB), and checkouts of merged branches, old releases and one-off
names stay behind. **One rule set** (`tools/build-dashboard/cleanup_rules.py`)
says what may go; the dashboard's janitor applies it by itself, and
`scripts/remote-gc.sh` is the same by hand:

```bash
scripts/remote-gc.sh --branch <branch>          # after merging or abandoning a branch: its target/ on every reachable machine, at once
make remote-gc-branch BRANCH=<branch> [DRY=1]   # the same; DRY=1 only lists
make remote-gc                                  # dry run of the rules on every machine: per class what would go and why, what is kept and why
make remote-gc GC=1 [MACHINES="marge macos"]    # delete
scripts/remote-gc.sh -v macos                   # dry run on one machine, also listing every checkout without target/
GC=1 scripts/remote-gc.sh --only NAME leela     # only the items whose path contains NAME
scripts/remote-gc.sh --selftest Win11Builder    # make a scratch checkout with over-long paths there and delete it with the real snippets
scripts/remote-gc.sh --help                     # the rules and the thresholds (OCW_GC_* environment variables)
make janitor-plan                               # the janitor's view: the routine pass and what each disk threshold would add
```

| Class (by the checkout's name) | Its `target/` goes when |
|---|---|
| main checkout, `<repo>-HEAD` (release / deploy builds), a directory with its own `.git` | never |
| any checkout a live task marker names (running or waiting) | never |
| any checkout used or synced within the last hour (`OCW_GC_TARGET_IDLE_H`, default 1; was 24 h) | never – except an agent checkout whose branch is gone |
| agent (`worktree-agent-*`) | branch gone → at once; merged into main and the local worktree removed; merged into main **with commits of its own** and not synced for 2 days (`OCW_GC_AGENT_DAYS`), even while the worktree exists; a branch without commits of its own (a new agent: it also looks merged) only after 14 days without a sync |
| merge (`merge-*`, branch `merge/…`) | branch gone or merged into main; or not synced for 3 days (`OCW_GC_MERGE_DAYS`) |
| release (`release-X.Y.Z`) | older than the newest release (highest version among the tags, Cargo.toml and the checkouts there; 0.2.10 > 0.2.9) and not synced for 7 days (`OCW_GC_RELEASE_DAYS`) |
| other (`fix-*`, `strava-*`, `agent-*`, …) | merged into main with commits of its own; no branch of that name (gone, or a name given by hand) or a branch without commits of its own: not synced for 14 days (`OCW_GC_OTHER_DAYS`); an open branch stays |
| loose: a folder `remote.sh` made next to the main checkout under another name (`swipe-before-HEAD`: a tree given with `OCW_REMOTE_TREE`); proof: its `.ocw-sync/`, no `.git`, no symlink, not `ocw-server*` | idle for 24 h (`OCW_GC_LOOSE_IDLE_H`), no task and no process uses it; on a full disk after 1 h like the others. **Only ever the `target/`**: the folder, its sources, `test-output/` and `data/` stay |

**The whole checkout directory** goes when its `target/` may go for a reason
that cannot end (branch gone or merged, no branch, an older release), it was
not synced for 30 days (`OCW_GC_CHECKOUT_DAYS`), no local worktree uses the
branch and it holds **no file under `test-output/` or `data/`** – output that
may never have been fetched keeps the checkout, and the plan says so. Also
removed: `target.ocw-gc.*` / `target.ocw-janitor.*` and `<checkout>.ocw-gc.*`
left by a failed deletion (older than 1 h, `OCW_GC_STRAY_H`); the browser
profiles our web tests leave in the temp directory (`ocw-chromium-*`, older
than 24 h, `OCW_GC_TEMP_H`, not named by a running process); release output
folders `~/ocw-release-X.Y.Z` older than the newest release and unchanged for
7 days, unless they hold world packages (a `world*` entry). Never: the
sources of a kept checkout, world data, the sccache cache (capped by
`sccache_size`, default 30G), task markers (`remote.sh` sweeps those of dead
processes on every run). "Last synced" is read on the machine: the newest of
the checkout's `.ocw-sync/` (rewritten by every sync), `.ocw-last-run`
(touched by every run) and cargo's directories in `target/`, else the
directory's own time; ages use the machine's clock.

- **Automatic:** the janitor (a thread of the dashboard, on by default) runs
  a **routine pass once a day** (`OCW_JANITOR_ROUTINE_H`, 0 = never) on every
  enabled, reachable machine: everything the rules allow. When a machine's
  checkouts' disk is **above 75 % or has less than 40 GB free**
  (`OCW_JANITOR_FREE_GB`) it runs a pass at once (at most one an hour per
  machine, also on machines disabled for building) that also sweeps the main
  checkout's `target/` (old replaced build units and incremental directories
  unused for 3 days); above **85 %** it also deletes the `target/` of the least
  recently used agent, merge and other checkouts idle for more than 24 h,
  oldest first, until below 85 %; above **92 %** a red banner. One machine per
  pass, at most one pass every 10 minutes; the last pass per machine (when,
  what, how much freed) is on the dashboard and survives its restarts
  (`test-output/build-log/janitor-state.json`).
- **Kill switch and dry run:** `OCW_JANITOR=off` (or `dry-run`) in the
  dashboard's environment, or `--janitor off|dry-run|on`; dry-run logs each
  plan once as `would-delete`.
- `remote-gc.sh` without `GC=1` only lists; `--branch` deletes unless
  `--dry-run` is given (that checkout's `target/` whatever the rules say – the
  coordinator names the branch it merged). A checkout with a running or
  waiting task is never touched: the machine checks the task markers again
  right before each deletion, and a `target/` or checkout is renamed
  (`….ocw-gc.PID`) before it is removed. On Windows what `Remove-Item` leaves
  (paths over 260 characters) is removed with `rd` on the `\\?\` form of the
  path. Unreachable machines are skipped; only machine names are printed.
- Every deletion (by the janitor, `remote-gc.sh` or `remote.sh`'s dev-profile
  cleanup) is a JSON line in `test-output/build-log/DAY/janitor.jsonl`
  (machine, path, bytes, kind, class, reason).
- Snippets these tools send to POSIX machines run under `/bin/sh` and list
  task markers with `find`, never with shell globs: the Mac's login shell is
  zsh, where an unmatched glob aborts the command (spec v3.28).

### Kiosks and deploys

A kiosk is a build machine's screen that always shows the latest deployed
build (marge: the Black Forest north; leela: Tenerife, Puerto de la Cruz –
Teide), in show mode: the virtual trainer at 500 W, no collisions, no hearts,
no camera shake (`scripts/kiosk-show.args`).

```bash
scripts/deploy-test.sh marge                        # release build there, installed to /var/tmp/ocw (atomic)
make deploy-test MACHINE=leela                      # the same (default MACHINE=marge)
OCW_KIOSK_WORLD=tenerife scripts/deploy-test.sh leela   # change the kiosk's world
```

`deploy-test.sh` builds `ocw-desktop` (release; with voice where clang 21 is installed) through
`remote.sh run` with `OCW_REMOTE_DEPLOY=1` (so a machine disabled for
building still gets its kiosk updated), installs it with the material library
and the world packages built on that machine (their manifests and route
files beside them) into `/var/tmp/ocw`, and writes `ocw-desktop.args` (the
kiosk's world and route, `scripts/kiosk.args` plus `scripts/kiosk-show.args`).
Every file is replaced by copy-then-rename, the binary last, so the kiosk
restarts once with everything in place. Each kiosk keeps its world across
deploys. Environment:

| Variable | Effect |
|---|---|
| `OCW_KIOSK_WORLD` | `liechtenstein`, `blackforest` (north if installed, else south) or `tenerife`; default: keep the kiosk's current world |
| `OCW_KIOSK_ROUTE` | Another package route |
| `OCW_KIOSK_ARGS` | The whole content of `ocw-desktop.args` (replaces the two above and the show mode) |
| `OCW_DEPLOY_WORLD` | `0`: no world packages; `rebuild`: build the Liechtenstein package again first |
| `OCW_WORLD_DATA` | Folder with `pilot/`, `blackforest/`, `tenerife/` on the machine (default: `data/` of the deploying checkout) |
| `OCW_DEPLOY_DIR` | Install directory (default `/var/tmp/ocw`; for testing the script) |

**Machine-local kiosk arguments** go into `/var/tmp/ocw/kiosk-local.args` on that machine, one option per line. Every deploy keeps the file and appends it to `ocw-desktop.args`. On marge it holds `--devices-file /tmp/ocw/kickr/devices.toml`, so the kiosk rides the **Wahoo KICKR**: with a devices file there, the deploy leaves out the show mode's virtual trainer (`--virtual`, `--power`).

**The kiosk's game server.** The deploy also installs `ocw-server`. The kiosk then starts it first, with the same world and route as the app (read from `ocw-desktop.args`), 10 bots, UDP **47800** and a certificate kept in `~/.local/state/ocw/server-tls`, so its fingerprint stays the same across deploys. Then it runs the app as the server's first rider (`--server 127.0.0.1:47800 --insecure-dev`). Other riders join the kiosk's ride over the network (see [Riding on a server on the internet](#riding-on-a-server-on-the-internet)) with the line the server printed. `ocw-kiosk.sh status` shows it:

```bash
/var/tmp/ocw/ocw-kiosk.sh status          # … game server: running; riders join with:
                                          #   ocw-desktop --server marge:47800 --server-cert 3f9a…
```

**If a game server already runs on the machine** (one started by hand, for example), the kiosk does not start another: when the UDP port is in use it joins that server (`--server 127.0.0.1:47800`). The server must ride the kiosk's world and route, or the app is refused with a message. A new build, or a crash of the server or the app, restarts both. If the server does not come up within 3 minutes, the app rides alone as before. These go into the kiosk's environment (its autostart entry):

| Variable | Effect |
|---|---|
| `OCW_KIOSK_SERVER=0` | No game server: the app rides alone on its local server |
| `OCW_KIOSK_SERVER=join` | Never start a server: wait for one on the port and join it |
| `OCW_KIOSK_LISTEN` | The server's address and UDP port (default `0.0.0.0:47800`) |
| `OCW_KIOSK_BOTS` | Bots on the server (default 10) |
| `OCW_KIOSK_SERVER_ARGS` | More `ocw-server` options, e.g. `--bots 3` |
| `OCW_KIOSK_SERVER=remote` | Join a remote server instead (below; the deployed `kiosk.env` sets it) |

The server's log is `~/.local/state/ocw/server.log`. Open UDP 47800 in the machine's firewall for riders on other machines.

#### Kiosk: joining a remote server

**The Linux kiosks join the public game server, the deploy server** ([The public server](#the-public-server-the-default), spec 11.2 *Kiosks joining a remote server*, 11.6 Q1): the deploy installs `scripts/kiosk.env` as `/var/tmp/ocw/kiosk.env` with `OCW_KIOSK_SERVER=remote` and `OCW_KIOSK_REMOTE=https://ocw.newk.it/join.json`. It rides the server's main world, or the room `OCW_KIOSK_ROOM` names. The server's streamed worlds (`grid/…`) need no package on the machine. The file only configures the kiosk: it starts nothing, and a stopped kiosk stays stopped until you start it.

At every start of the app the kiosk:

1. fetches the join info (`curl`, 10 s timeout) – no hash is baked in, because the server's certificates change when they are renewed and on a new volume;
2. takes its desktop join link: `join` (`ocw://IPV4?cert=…&world=liechtenstein@10`, native QUIC on UDP 47800, the server's fixed certificate). A server that does not list `join` yet gets the WebTransport link instead (`https://IPV4:47801?cert-hash=CURRENT&world=…`, which the desktop joins too);
3. looks for the server's world among the packages in `/var/tmp/ocw` by its SHA-256 (`world_sha256`). Without a hash it uses the manifest's id and version. A streamed world (`grid/…`) has no package: the link then names the address the app streams it from (`world=https://…/earth/versions/VERSION.json#LAT,LON`, the pinned earth root), and `room=ID` for a room;
4. starts the app with `--join LINK` on that package, with `--bots 0` and no local `ocw-server`. The riders are the ones on the server (the public server runs no bots, only echo bots for riders who turn the voice echo test on: `--bots 0 --echo-bot`). The app gets its other options from `~/.local/state/ocw/remote.args`: `ocw-desktop.args` without the kiosk's own world and route, so leela's Tenerife ride becomes the server's Liechtenstein for as long as it is joined.

Voice comes from the server: its grants name `wss://ocw.newk.it`, and the kiosk app is built with `voice` (where clang 21 is installed).

**When it cannot join**, the kiosk says why in `kiosk.log`:

- If the join info cannot be fetched (or names no link), the kiosk tries again 3 times, after 5, 10 and 20 s.
- If a join fails (`join failed: …` in the app log, e.g. a lost UDP flow), the app is restarted with fresh join info, with the same pauses.
- If the server's world package is not installed here, or differs from the server's, the kiosk does not retry.
- If the server has no room `OCW_KIOSK_ROOM`, the kiosk logs the rooms there are and does not retry either; a room that is still loading or full is tried again like a failed fetch.
- In all these cases it then **falls back to the local mode**: its own `ocw-server` with bots, as before. While in that mode it checks the join info every 60 s and switches back once it can join.
- A dropped connection the app rejoins by itself (`Connection lost: … reconnecting`, then `rejoined …`); only when it gives up (`Disconnected: …`, e.g. the restarted server has a certificate the link cannot know, or rides another world) does the kiosk restart it after 5 s with freshly fetched join info.

I chose to fall back rather than wait without riding: the screen keeps showing a ride, and the switch back happens by itself.

| Variable | Effect |
|---|---|
| `OCW_KIOSK_SERVER` | `remote`: join the remote server; `1`: the local server (default without `kiosk.env`); `0`, `join` as above |
| `OCW_KIOSK_REMOTE` | The join info URL (default `https://ocw.newk.it/join.json`, the deploy server) |
| `OCW_KIOSK_ROOM` | The room to join: an id of the join info's `rooms`, e.g. `tenerife` (default `main`: the server's main world) |
| `OCW_KIOSK_REMOTE_TIMEOUT_S` | Fetch timeout (10) |
| `OCW_KIOSK_REMOTE_TRIES` | Attempts in a row before the fallback (3) |
| `OCW_KIOSK_REMOTE_DELAY_S` | First pause between attempts, doubled each time (5) |
| `OCW_KIOSK_REMOTE_RETRY_S` | How often the fallback checks the join info again (60) |

These come from `/var/tmp/ocw/kiosk.env` (replaced by every deploy) and `/var/tmp/ocw/kiosk-local.env` (machine-local, never written by a deploy, read first). The environment wins over both. To keep one kiosk on its own server, put `OCW_KIOSK_SERVER=1` into its `kiosk-local.env`. A deploy that changes either file restarts a running kiosk on it.

**Checking without starting anything:** `ocw-kiosk.sh dry-run` fetches the join info, checks the world and prints the app's command and arguments file:

```bash
/var/tmp/ocw/ocw-kiosk.sh dry-run
# server mode: remote (settings from kiosk*.env: OCW_KIOSK_SERVER OCW_KIOSK_REMOTE)
# join link: ocw://…?cert=…&world=https%3A%2F%2Focw-files.newk.it%2Fworlds%2Fearth%2Fversions%2F…%2328.304460%2C-16.566470
# room: main
# world: grid/28n/tenerife -> streamed from https://ocw-files.newk.it/worlds/earth/versions/….json#28.304460,-16.566470
# app command:
#   OCW_ARGS_FILE=~/.local/state/ocw/remote.args /var/tmp/ocw/ocw-desktop --join 'ocw://…'
/var/tmp/ocw/ocw-kiosk.sh status                 # server mode: remote, the last join link
```

**Turning a kiosk on** stays your step: in a terminal on the machine's desktop, run `/var/tmp/ocw/ocw-kiosk.sh install` (autostart and start) or `/var/tmp/ocw/ocw-kiosk.sh run` (this session only). It joins the public server (the deploy server) right away.

**The Windows VR kiosk** has the same mode as an option: `OCW_KIOSK_SERVER=remote` in `%LOCALAPPDATA%\OCW\kiosk\kiosk-local.env` (or the task's environment). A package world must be in `worlds\`, a streamed one needs nothing there, `OCW_KIOSK_ROOM` works as above, and `ocw-kiosk.ps1 dry-run` shows the command. Its default stays the app's own local server (Phase 11 Q14 / Q15).

**Setting up a kiosk**, once, as the user of the machine's desktop session (in
a terminal on that desktop, not over SSH), after the first deploy:

```bash
/var/tmp/ocw/ocw-kiosk.sh install --monitor 2560x1600   # XDG autostart + start now (or an index, or a name)
/var/tmp/ocw/ocw-kiosk.sh status                        # deployed build, autostart, recent log
/var/tmp/ocw/ocw-kiosk.sh uninstall
```

The kiosk restarts the app on every deploy and after crashes (a 30 s pause
after three quick crashes); logs in `~/.local/state/ocw/` (`kiosk.log`,
`app.log`). The dashboard's machine card shows whether it runs and which
build it has. More: [config/README.md](config/README.md#test-app-on-a-machines-screen-kiosk).

**The Windows VR kiosk (Weela, spec §14 Phase 11, 11I):** the same show
ride in a VR headset – Weela with a Meta Quest over Meta Quest Link. The
kiosk runs `ocw-desktop.exe --vr --fullscreen` in show mode on its world
(default Tenerife, Puerto de la Cruz – Teide): the headset shows the ride,
the monitor mirrors the left eye.

```bash
scripts/deploy-test.sh Weela                       # VR release build there, installed to %LOCALAPPDATA%\OCW\kiosk
OCW_KIOSK_WORLD=blackforest scripts/deploy-test.sh Weela   # another world (kept across deploys)
```

For a Windows machine `deploy-test.sh` runs `scripts/deploy-test-windows.sh`:
it builds with `--features vr` there, fetches the Material library there,
fetches the pinned Khronos `openxr_loader.dll` (with its licence) here, and
copies the kiosk's world files (package, manifest, route files) from marge's
kiosk (`/var/tmp/ocw`; `OCW_WORLD_SOURCE`, `OCW_WORLD_SOURCE_DIR`), only those
whose SHA-256 differs, checked again on the machine. Each deploy is a new
folder `builds\<time>\` beside the previous one (a running `.exe` cannot be
replaced); `current.txt` switches to it last and the kiosk restarts the app.
`OCW_KIOSK_ROUTE`, `OCW_KIOSK_ARGS` and `kiosk-local.args` (in the kiosk
folder) work as on Linux. Once, as the build user (over SSH is fine – the
task starts the kiosk in the desktop session, where the user must be logged
in):

```powershell
Set-ExecutionPolicy -Scope Process Bypass -Force
& "$env:LOCALAPPDATA\OCW\kiosk\ocw-kiosk.ps1" install     # task "OCW Kiosk", started now; no autostart (-Autostart: at logon)
& "$env:LOCALAPPDATA\OCW\kiosk\ocw-kiosk.ps1" status      # build, task, app, the VR line and session, log
& "$env:LOCALAPPDATA\OCW\kiosk\ocw-kiosk.ps1" restart     # or stop / start; uninstall removes the task
& "$env:LOCALAPPDATA\OCW\kiosk\ocw-kiosk.ps1" screenshot -Out shot.png   # the monitor (the left eye)
```

Logs: `%LOCALAPPDATA%\OCW\kiosk-state\` (`kiosk.log`: starts, the VR line
`VR: <runtime> on <headset>`, the session's changes; `app.log` the app's log).
The session starts showing once the runtime sends it *ready*: the headset
awake (worn – the proximity sensor) and Link on. Without a headset or runtime
the app rides on the monitor ("VR is off: …") and the kiosk restarts it every
5 minutes to try again (`OCW_KIOSK_VR_RETRY_S`, 0 = never). `make
test-kiosk-windows` checks the script (PowerShell parse, its selftest).

**World packages on leela:** they are built on marge (leela does not build)
and copied over unchanged; there is no script for it. From the **main
checkout** (`put` writes into the checkout of the current branch):

```bash
mkdir -p /tmp/w
for f in tenerife.ocwpkg tenerife.ocwpkg.manifest.json; do      # plus the region's *.route files
  scripts/remote.sh marge fetch data/tenerife/$f /tmp/w
done
scripts/remote.sh leela put /tmp/w/* data/tenerife
sha256sum /tmp/w/*                                              # compare with both machines:
scripts/remote.sh marge ssh "cd $(scripts/remote.sh marge field repo_path)/data/tenerife && sha256sum tenerife.ocwpkg*"
scripts/remote.sh leela ssh "cd $(scripts/remote.sh leela field repo_path)/data/tenerife && sha256sum tenerife.ocwpkg*"
scripts/deploy-test.sh leela                                    # installs them for its kiosk
```

The checksums must be identical on both machines before the deploy.

### Profiling and measuring

| Tool | Measures | Output |
|---|---|---|
| `make build-profile MACHINE=marge [BUILD_PROFILE_LABEL=L]` (`scripts/build-profile.sh --label L [--commands build,test,clippy,release,wasm] [--steps clean,noop,touch,edit]`) | Clean, no-op, touched-file and edited-file builds of the main cargo commands, with cargo's `--timings` reports; fetched back | `test-output/build-profile/L/` (`results.jsonl`, `summary.md`, the reports) |
| `scripts/remote.sh Win11Builder run 'powershell -ExecutionPolicy Bypass -File scripts/build-profile.ps1 -Label L'` | The same on Windows (`-Commands build,test,clippy`) | the same, then `remote.sh … fetch test-output/build-profile test-output` |
| `python3 scripts/build_profile.py compare A B` | A before/after table of two profile runs | stdout |
| `scripts/world-profile.sh [--data DIR] [--ref DIR] [WORLD…]` | World package builds (`liechtenstein`, `bf-south`, `bf-middle`, `bf-north`, `tenerife`) with the builder's stage profile; compared byte for byte with reference packages (`--ref`) | `test-output/world-profile/LABEL/` |
| `scripts/world-clean-compare.sh li\|bf` | A package with and without the world cleaning (spec §4.8), both linted | `data/clean/` |
| `scripts/measure-fps.sh [--app BIN] [--seconds N] [--label T] -- ARGS` | The render rate of an `ocw-desktop` binary on a headless weston with the GPU (no vsync); compare builds interleaved (A B A B) | one line on stdout |
| `scripts/measure.py [--label T] [--out F] -- CMD` | Wall time and peak memory of any command | stdout / F |

Run them on a build machine (`scripts/remote.sh marge run '…'`); the build
log also keeps cargo's times and the crates compiled of every run (spec
§11.2).

### Test and media harness

All test runs execute on the build machines (`scripts/remote.sh MACHINE run
'make …'`); their screenshots and videos land in `test-output/` with a row in
`test-output/index.md` (the build history, also for the art project).

| Target | What |
|---|---|
| `make check` | fmt, clippy, unit tests, wasm check, browser build – what CI runs |
| `make test` (= `test-unit`) | `cargo test --workspace` |
| `make test-wasm`, `make test-web-build` | The core crates for wasm32, the browser app (WebGPU and WebGL 2) |
| `make test-smoke` (`test-screenshot`, `test-screenshot-wayland`) | Headless desktop runs on X11 (Xvfb) and Wayland (weston) with a screenshot |
| `make test-video`, `test-video-wayland` | Smooth 6 s recordings (`ocw-desktop --capture`, fixed game-time step per frame) |
| `make test-scenes [ONLY=glob,…] [WORLD=pkg] [REMOTE=machine]`, `test-scenes-list` | The scene harness (below) |
| `make test-multiplayer`, `test-multiplayer-local` | Server + kiosk on marge with `ocw-bot` riders on the other machines over QUIC (see [Multiplayer test](#multiplayer-test-across-machines)); or all on one machine over loopback |
| `make test-web`, `test-web-world`, `test-web-multiplayer`, `test-web-ble*`, `test-web-audio`, `test-web-voice`, `test-web-livekit`, `test-web-webgl2` | Headless Chromium runs of the browser app (`scripts/test-web*.py`; see [Testing the browser app](#testing-the-browser-app)), into `test-output/web/` |
| `make test-studio-planners` | OCW Studio's planners against our own BRouter (see [Planner tests with our own BRouter](#planner-tests-with-our-own-brouter)); on marge |
| `make test-kiosk` | `scripts/test-kiosk.sh`: the kiosk script with a fake app (no display or build) |
| `make test-remote` | `scripts/test-remote.sh`: `remote.sh`'s slot order, snapshot and sync, the Windows manifest, `remote-gc.sh`'s cleanup rules (`test_cleanup_rules.py`), the build-log parser (no machine needed) |
| `make test-release-version` | `scripts/test-release-version.sh`: the version bump on a copy of the manifests |

- **`.claude/skills/run-ocw/drive.sh`** runs the desktop app headlessly:
  `shot OUT.jpg [DELAY] -- ARGS` / `shot-wayland`, `video OUT.mp4 [SECONDS]
  -- ARGS` / `video-wayland`; every successful run is archived in
  `test-output/YYYY-MM-DD/` with the commit and mode in the file name and a
  row in `index.md`.
- **`scripts/collect-test-output.sh [CHECKOUT…]`** merges the screenshots and
  videos of agent worktrees (default: every `.claude/worktrees/*`) into the
  main checkout's `test-output/` and its `index.md`; run it after each agent
  or merge. It never overwrites, so running it again is harmless.
- **The art project**, the OCW Build Diary: a video per build day from all of
  this. It has its own repository, [newkit/OCW-ART](https://github.com/newkit/OCW-ART):
  the day scripts, renders, publishing and the hourly collector live and run
  there, from a checkout next to this one (`../OCW-ART`).

Release builds are published as GitHub Releases (each release's notes are its
build notes); screenshots and videos from development
are not in the repository: the art project publishes them on the deploy
server (spec 11.6) – one zip per day, every picture and video and the day
videos on [ocw-files.newk.it/art/](https://ocw-files.newk.it/art/), its site on
[ocw-art.newk.it](https://ocw-art.newk.it/) (until 2026-11-30 on the release
[`build-history` of OCW-ART](https://github.com/newkit/OCW-ART/releases/tag/build-history),
which keeps its copies; days 1–4 also still on this repository's release
`build-history`, which keeps the images of this README); new test runs land in the git-ignored
`test-output/`. The archive, its hourly collector (a systemd user timer,
`make install-timer` in OCW-ART) and the masking rules are described in
OCW-ART's `ART-PROJECT.md`. The collector still writes its status to
`test-output/build-log/DAY/art.json` here, which the build dashboard shows.

### Scene harness

`scripts/scenes.toml` lists reproducible scenes: name, description,
`ocw-desktop` arguments, console commands at startup (`cmds`) and at given
game times (`at = ["4=teleport 8.8", "6=camera.mode side"]`), and the output:
a screenshot after `shot` seconds and/or a video of `video` seconds (25 fps
frame capture). `scripts/render-scenes.sh` renders them with
`.claude/skills/run-ocw/drive.sh` on a headless weston (`--x11`: Xvfb) into
`test-output/scenes/<date-time>/NAME.jpg|mp4` (2560×1440 by default) (each run is also archived in
`test-output/YYYY-MM-DD/` with an `index.md` row). Every scene starts with
empty config and data folders (`OCW_CONFIG_DIR`, `OCW_DATA_DIR`; a scene can
bring its own `riders.toml`) and the virtual trainer, so the machine's
settings, devices and ghosts never leak in.

```bash
scripts/render-scenes.sh --list                       # scenes, and which world package is used
make test-scenes                                      # all scenes on this machine
make test-scenes ONLY='menu-*,tunnel-*'               # some of them (comma-separated globs)
scripts/render-scenes.sh --remote marge               # on a build machine, then fetched into test-output/scenes/
scripts/render-scenes.sh --pick test-output/scenes/2026-11-12-093000 --only 'menu-*'   # into test-output/build-history/
```

Scenes with `world = true` need the Liechtenstein package (`data/` is not
synced by `scripts/remote.sh`): `--world PKG` or `$OCW_WORLD`, else
`data/pilot/liechtenstein.ocwpkg`, the main checkout's `data/pilot/` (git
worktrees) or the kiosk install `/var/tmp/ocw/liechtenstein.ocwpkg`; the
Vaduz-Malbun route file is taken from beside it (`{world}`, `{world_dir}` in
the arguments). Scenes with `world = "blackforest"` (`bf-*`) need the Black
Forest package the same way: `--world blackforest=PKG`,
`$OCW_WORLD_BLACKFOREST`, else `data/blackforest/blackforest.ocwpkg` (with
its route files beside it); render them with `OCW_PROFILE=release` (260 MB
package); `world = "tenerife"` (`showcase-tf-*`) likewise with
`tenerife=PKG`, `$OCW_WORLD_TENERIFE` or `data/tenerife/tenerife.ocwpkg`.
Without a package these scenes are skipped; the test-route
scenes always run. `--pick` copies the good renders of a folder into
`test-output/build-history/YYYY-MM-DD/HHMMSS-NAME.jpg|mp4` (images over 600 KB
are made smaller – JPEG quality ~80, older PNGs a 256-colour palette – with
their metadata kept; videos over 3 MB are re-encoded with sound and metadata) with one row per
file in its `index.md` (the scene's description), ready for the art
project's day zip (OCW-ART). Look at every image before picking it.


### Colour reference test

The user graded some of our test pictures by hand; those edits
(`tests/colour-reference/`) are how the game should look. `make test-colour`
renders the same shots from this tree on a GPU build machine and measures how
far they are away (spec 11.4.5):

```bash
make test-colour                                                # all shots → test-output/colour/RUN/grade/
make test-colour COLOUR_ARGS="--before test-output/colour/RUN"  # before | after | target
make test-colour COLOUR_ARGS="--only 'snow-*' --machine leela"
scripts/capped.sh -- python3 scripts/colour_grade.py stats FOLDER   # the same statistics without a target
```

A new graded picture: `scripts/capped.sh -- python3 scripts/colour_grade.py
import EDIT NAME --original FRAME` writes `tests/colour-reference/NAME.jpg`
(sRGB, no metadata) and prints the `[scene.reference]` lines for the scene
`NAME` in `scripts/colour-reference-scenes.toml`. numpy and Pillow are needed.

### Planner tests with our own BRouter

OCW Studio's BRouter planner is tested against **our own BRouter server**,
never a public one: `make test-studio-planners` (on marge:
`scripts/remote.sh marge run 'make test-studio-planners'`). It runs
`scripts/brouter-test-server.sh run …`, which

1. downloads BRouter 1.7.10 from its GitHub release (SHA-256 checked) and
   the two map-creation profiles of the same tag (`all.brf`,
   `softaccess.brf`, checked too) into the cache – once;
2. builds BRouter's routing data (`rd5` segment files) with BRouter's own
   map tool from **our** data: the OSM extract `liechtenstein.osm.pbf` and
   our SRTM 1″ tile `N47E009.hgt` (converted to BRouter's elevation tile
   `srtm_38_03.bef` by its `ElevationRasterTileConverter`), never
   brouter.de's ready files. The result is cached (`segments-KEY/` with a
   `build.json`; rebuilt only when BRouter or an input file changes):
   Liechtenstein takes about 2 minutes and gives one 362 KB `E5_N45.rd5`;
3. starts the server on the loopback (`127.0.0.1:17777`), runs the tests
   with `OCW_BROUTER_URL` and `OCW_BROUTER_PACKAGE` set, and **stops the
   server afterwards**, also when a test fails or the run is interrupted.

The test (`brouter_live_vaduz_malbun_follows_the_package`) plans from the
start to the end of the Liechtenstein package's route *Vaduz – Malbun*
through the studio's own path (the question, the request, the answer
matched onto the package's roads) and checks that the planned route stays
on the package's roads and is within 10 % of the package route's length
(today 12.7 km against 13.3 km). Without a server (plain `cargo test`) it
is skipped.

**Settings:** the machine's paths live in a config file, not in the
script – copy `config/brouter-test.example.conf` to
`~/.config/ocw/brouter-test.conf` on the machine (or name one with
`OCW_BROUTER_CONFIG`) and set where the extract, the `.hgt` tiles and the
package are (`BROUTER_DATA`, `BROUTER_PBF`, `BROUTER_DEM`,
`BROUTER_PACKAGE`), the cache (`BROUTER_CACHE`) and the port. By hand:

```bash
scripts/brouter-test-server.sh config   # the settings in use
scripts/brouter-test-server.sh build    # the segments (cached)
scripts/brouter-test-server.sh start    # then: ocw-studio --brouter-url http://127.0.0.1:17777
scripts/brouter-test-server.sh stop
```

`scripts/studio-brouter-shots.sh` takes the screenshots of the question and
of a route planned by this server (into `test-output/studio-brouter/`).

### Releases

Versions and GitHub releases (spec §11.3): every release increments the
patch version and is tagged `vX.Y.Z`.

```bash
make release-check                          # current version, latest release, next version
make release-prepare                        # on a clean, pushed main: bump, commit "Release X.Y.Z", push
# ... build the release binaries from that commit (below) ...
make release-publish DIR=assets NOTES=notes.md   # tag, push the tag, pre-release with SHA256SUMS
make version | version-next | version-bump PART=minor   # by hand
```

| Platform | Where | How | Output |
|---|---|---|---|
| Linux | marge | `CC=clang-21 CXX=clang++-21 cargo build --release -p ocw-desktop -p ocw-server -p world-builder --features ocw-desktop/voice`, then `OCW_FEATURES=ocw-desktop/voice scripts/build-appimage.sh [OUT]` (needs `appimagetool`: `make deps-appimage`) | `target/OpenCyclingWorld-x86_64.AppImage` (or OUT) and a tarball of the stripped binaries |
| macOS | macos | `OCW_SHA=<commit> OCW_FEATURES=ocw-desktop/voice scripts/build-macos-app.sh [OUT_DIR]` (`make macos-app`); ad-hoc signed, `CODESIGN_IDENTITY` signs with a Developer ID | `target/macos/Open Cycling World.app`, `OpenCyclingWorld-<version>-<sha>-macos-<arch>.dmg` and `.zip` |
| Windows | Win11Builder | `scripts/release-windows.ps1` (PowerShell; once before `make deps-windows-installer MACHINE=Win11Builder` for WiX): the same cargo build (static C runtime from `.cargo/config.toml`), one staged folder (`packaging/windows/layout.txt`), zip and MSI from it (spec 11.7) | `target/release-windows/OpenCyclingWorld-<version>-<sha>-windows-x86_64.zip` and `.msi`, `SHA256SUMS` |
| World packages | marge | `scripts/prepare-world-release.sh OUT_DIR PKG…` (no upload) | `ocw-world-<name>-v<N>.zip` (package, manifest, routes, `LICENSE-DATA.md`, `README.md`) and `<region>-osm-source.zip` (the ODbL offer) |

Each GitHub release's notes keep its build notes. Screenshots and
videos from development are not in the repository: the art project publishes
them as one zip per day with an index on the release `build-history` of
[OCW-ART](https://github.com/newkit/OCW-ART).

### World builds

World packages are built on marge, in its **main checkout** (`data/` is
git-ignored and never synced, so a branch checkout has no source data):

```bash
scripts/remote.sh marge run 'scripts/fetch-pilot.sh tenerife'        # liechtenstein (default) | blackforest | tenerife | andorra
scripts/remote.sh marge run 'scripts/build-liechtenstein.sh'         # data/pilot/liechtenstein.ocwpkg + route
scripts/remote.sh marge run 'scripts/build-blackforest.sh north'     # south | middle | north (default: all three)
scripts/remote.sh marge run 'scripts/build-tenerife.sh'              # data/tenerife/tenerife.ocwpkg
scripts/remote.sh leela run 'scripts/build-andorra.sh'               # data/andorra/andorra.ocwpkg (with the J9 steps)
scripts/remote.sh marge run 'scripts/fetch-imagery.sh tenerife'      # after a build: calibration imagery for its cells
scripts/remote.sh marge run 'scripts/fetch-forest.sh tenerife'       # after a build: forest type and density
```

- `fetch-pilot.sh` downloads the OSM extracts and the elevation data
  (swissALTI3D, LGL DGM1, IGN MDT05, SRTM) with a licence table `SOURCES.md`;
  `fetch-imagery.sh` and `fetch-forest.sh` need a built package (they fetch
  only its cells), and the next build calibrates the package with them.
- Build scripts' environment: `OCW_SIGN_KEY` (sign the manifests),
  `OCW_SRTM_ONLY=1` (SRTM terrain, for comparisons), `OCW_NO_CALIBRATE=1`,
  `OCW_NO_FOREST=1`, `OCW_SEASON_CELLS`.
- There are no `make` targets for world builds; the related ones are `make
  materials` (the material library) and `make web-worlds` (packages for the
  browser app's dev server).
- After a rebuild, deploy the kiosks (`scripts/deploy-test.sh marge`) and copy
  the packages to leela ([Kiosks and deploys](#kiosks-and-deploys)).
  `scripts/world-profile.sh --ref DIR` checks that a builder change keeps the
  packages byte for byte.

## Tools and scripts

The build infrastructure's tools (`scripts/remote.sh`, the dashboard,
cleanup, deploys, profiling, the test harness, releases and world builds) are
described in [Build infrastructure](#build-infrastructure). The other tools:

| Tool | Use |
|---|---|
| `make help` | All make targets: deps, build, check, deploy and the tests (`test`, `test-wasm`, `test-kiosk`, `test-smoke`, `test-video`, `test-multiplayer`, …) |
| `cargo run -p ocw-server -- --bots 3 --seconds 10 --fast` | Headless game server (`--world PKG [--seed N]`: free ride on a package; `--route-file F`; `--stats-file PATH`) |
| `cargo run -p ocw-bot -- --server HOST --server-cert FP --riders N` | Headless bot riders on a remote server (`--server https://HOST:47801`: over WebTransport); `ocw-bot verdict` checks a multiplayer test run |
| `world-builder graph` / `route` / `package` / `check` | OSM + elevation import: road graph statistics, route files, world packages (`--bbox S,W,N,E --origin LAT,LON`: one part of a region, for neighbouring packages), package validation (`cargo run --release -p world-builder -- help`) |
| `world-builder gpx --world PKG --gpx FILE [--name N] [--route-file F] [--dry-run]` | Import a GPX track: map-match it onto the package's road graph and store it as a package route (section `ROUT`; optionally also as an `ocw-graph-route` file); off-road stretches and gaps are reported |
| `world-builder route --world PKG --from LAT,LON --to LAT,LON --name N` | Store the shortest main-road route between two points as a package route |
| `world-builder routes --world PKG [--from OLD_PKG] [--remove N] [--export-gpx]` | List and check a package's routes; carry the routes of an older build over (by stable edge ID, re-matching broken ones); export them as GPX |
| `world-builder keys init-root` / `keys new-signing` / `sign` / `verify` / `publish` / `diff` | Package signing and distribution, see below |
| `world-builder package … --profile FILE` | Every package build ends with a stage table (time, CPU, cores in use, peak memory per stage); `--profile` also writes it as JSON |
| `world-builder calibrate` / `imagery-cells` | Measure a package's palette, roof colours and seasonal tint maps in the region's imagery and cut the orthophoto corridor along its roads (sections `PALT`, `ROOF`, `SEAS`, `ORTC`; manifest credits renewed); list the imagery cells a package covers |
| `world-builder obstacles --world PKG --pbf PBF... [--out NEW]` | Static obstacles near the roads into a built package (section `OBST`, spec §14 Phase 12 K3): OSM barriers and posts with the 2 m corridor rule, the tree cells; prints rows of road bollards and the longest bridges; manifest renewed |
| `world-builder places --world PKG --pbf PBF... [--out NEW]` | Place names into a built package (section `PLCE`, spec §4.7): OSM `place=city … isolated_dwelling` nodes and areas on the tiles with rank, population, capital and `name:*`; every other section stays byte for byte; prints the most important places; manifest renewed (`package` writes the section too) |
| `world-builder junctions --world PKG [--out NEW]` | Smooth junctions baked into a built package (spec §4.8.8 J2): through roads without a kink at a junction, the road profiles and strips set to the drawn junction surfaces (a side road starts on the main road and blends into its own grade), the terrain settled under the junction surfaces, sections `JNCT` (the junction rules and outlines) and `RDGE` (the edge of every road strip); every other section as it was; manifest renewed (`package` does the same). `world-builder lint` reports `junction.seam` (a step of the drawn carriageways above 2 cm), `junction.overlap` (z-fighting) and `junction.no_surface.*` |
| `world-builder dem-import` / `dem-tiles` / `dem-diff` | High-resolution DTMs: import XYZ / GeoTIFF tiles as 2 m GeoTIFFs, list the tiles of a box, compare with SRTM |
| `cargo run -p ocw-assets -- model export-all [--check]` | Export the bikes, the rider and the helmets from their generators into `artwork/3dmodels/` (glTF, own work, Git LFS; spec §14 Phase 15) with the manifest; `--check` only compares (`generate` is the old name) |
| `cargo run -p ocw-render --example export-flora [-- --check]` | Export the plants (every species, at least three shape variants, each with `lod1`) into `artwork/3dmodels/flora/` |
| `cargo run -p ocw-assets -- validate [DIR]` | Model validator (default `artwork/3dmodels`): licence entry (`license`, `source`, `author`) in `manifest.toml` for every model, the model contract (names, `extras.ocw`, folders per kind), no physics values, required nodes and paint slots, triangle budgets |
| `make models-diff [BASE=main] [MACHINE=marge]` | The structural diff (`ocw-assets model diff`: nodes, meshes, materials, extras, manifest entry) of every model file changed against `main` – committed, uncommitted or new – plus removed files and the manifest lines changed; `MACHINE`: git here, the diff on the build machine |
| `make deps-blender` / `make test-blender` | Blender (the pinned LTS, SHA-256 checked, into `~/.local/opt/blender-X.Y.Z` with `~/.local/bin/blender`, no sudo; marge) and the Blender round trip of every model file: import and export with the preset of `artwork/3dmodels/README.md`, `model import`, `model diff` must be empty (spec §14 Phase 15, 15F; skipped without Blender; `MODELS="bikes/*"` limits it) |
| `cargo run -p ocw-assets -- info FILE.glb` | A model's nodes, positions, triangles, materials and `extras` (also `.gltf`) |
| `scripts/fetch-materials.sh` (`make materials`) | Material library: download the pinned sources of `assets/materials.toml` (cache `~/.cache/ocw/material-sources`), check their SHA-256, convert to KTX2 into `assets/materials/` |
| `cargo run -p ocw-assets -- materials validate [DIR]` | Material validator: `license`, `source`, `author` and a SHA-256 pin for every material, no share-alike / non-commercial / no-derivatives / unknown licence; with DIR the converted library too |
| `cargo run -p ocw-assets -- materials credits` | The material credits (Markdown, as in `assets/materials/CREDITS.md`) |
| `scripts/install-materials.sh DEST` | Fetch the library and copy it into a package (AppImage, macOS bundle, kiosk install) |

**Signing and publishing world packages** (spec §4.7): an offline root key
certifies signing keys; a signing key signs package manifests. Secret keys
(`*.key`) stay in `~/.config/ocw/keys` (`$OCW_KEY_DIR`), never in the
repository.

```bash
world-builder keys init-root --name "OCW root"                  # once; keep root.key offline
world-builder keys new-signing --name "builds 2026" --days 365  # signing key, certified by the root
world-builder package --id europe/liechtenstein --sign-key ~/.config/ocw/keys/builds-2026.key
world-builder sign --key ~/.config/ocw/keys/builds-2026.key data/pilot/liechtenstein.ocwpkg
world-builder verify data/pilot/liechtenstein.ocwpkg [--trust-root root.pub.json]
world-builder publish data/pilot/liechtenstein.ocwpkg --out /srv/worlds   # <id>/<version>/ layout
world-builder diff old.ocwpkg new.ocwpkg                        # stable edge IDs kept / removed / added
```

`package` always writes the manifest (unsigned without `--sign-key`); the
version counts up when the package content changes (`--pkg-version N` sets
it), `--dem-attribution TEXT` replaces the SRTM notice. Clients trust a root
by its public key file `root.pub.json`.

## Repository layout

| Path | Contents |
|---|---|
| `apps/desktop` | Desktop client: wires devices, local server, prediction and rendering |
| `apps/web` | Browser app (`ocw-web`, wasm32 + WebGPU): the shared client with the local server in the frame loop and the virtual trainer, worlds streamed over HTTP (`world.rs`, `browser.rs`: fetch, OPFS), WebTransport (`webtransport.rs`), Web Bluetooth devices (`devices.rs`, `browser_devices.rs`), ANT+ over WebUSB (`ant.rs`); `web/index.html` |
| `crates/ocw-client` | Client logic shared by the desktop and browser apps: `ClientCore` (prediction, interpolation, view), events, god-mode state, key logic, GPS position, sky, SIM / ERG trainer control (`trainer`), workouts (`workout`) |
| `apps/bot` | `ocw-bot`: headless bot clients for remote servers, multiplayer test verdict |
| `services/server` | Game server logic, in-process local server, headless server binary |
| `crates/ocw-core` | Shared types, units, constants |
| `crates/ocw-sim` | Physics, session logic, client prediction, interpolation, trainer control, workouts (format, `.erg` / `.mrc` import, runner) |
| `crates/ocw-protocol` | Protobuf protocol (`proto/`) and conversions |
| `crates/ocw-devices` | Device backends: virtual trainer, Bluetooth trainers and sensors (FTMS, Cycling Power, CSC, Heart Rate, Wahoo) – one protocol and runner over btleplug (desktop) and Web Bluetooth (`ble::web`, browser); ANT+ sensors through an ANT USB stick – one stick core over `nusb` / libusb-win32 (desktop) and WebUSB (`ant::web`, browser) |
| `crates/ocw-world` | Routes, road graph, terrain, world packages, surfaces |
| `crates/ocw-worldgen`, `apps/world-builder` | OSM + elevation import: road graph, profiles, world packages |
| `crates/ocw-worldstore` | World package files, keys, trusted roots, local cache, download; `stream`: packages streamed by chunk (range planning, verification, the chunk cache behind a trait, tile residency; also wasm) |
| `crates/ocw-fit` | FIT activity file writer (ride export) |
| `crates/ocw-voice` | Voice chat (always-on logic, spatial audio, mixer; LiveKit backend with the `livekit` feature) |
| `crates/ocw-render` | Bevy plugins: world, riders, camera, HUD, console; the bundled UI font (`assets/fonts/`) |
| `crates/ocw-assets` | Bike and rider models: generator, glTF reader, asset validator, rider-on-bike pose, riding animation states; material library: licence rule, pinned manifest, KTX2, conversion and fetch (no Bevy) |
| `artwork/3dmodels/` | The model files (glTF, Git LFS) and their licence manifest, embedded in the app (`ocw_assets::library`; `ocw-desktop --models DIR` reads a folder); the contract in its `README.md` |
| `artwork/` | Logos and other original artwork |

## License

Code is dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.

Third-party assets keep their own licences, listed next to them:

- Ground, road, house and rider / bike textures (`assets/materials.toml`, fetched into
  `assets/materials/`, not in git): CC0 1.0 materials from
  [ambientCG](https://ambientcg.com) (Lennart Demes) and
  [Poly Haven](https://polyhaven.com) (Rob Tuytel, Amal Kumar, Dimitrios
  Savva, Dario Barresi, Charlotte Baglioni); every material with its author and page in the manifest and in
  `CREDITS.md`.
- The Khronos OpenXR loader `openxr_loader.dll` 1.1.65 in the Windows zip
  (beside `ocw-desktop.exe`, for VR): Apache-2.0, © The Khronos Group Inc.;
  its licence is `openxr_loader.LICENSE.txt` next to it
  (`scripts/fetch-openxr-loader.sh`, pinned by version and SHA-256).
- Live aircraft (*Aircraft: live*): data from [adsb.lol](https://adsb.lol)
  under the [Open Database License (ODbL)](https://opendatacommons.org/licenses/odbl/1-0/),
  credited in the app while drawn ("Aircraft data: adsb.lol (ODbL)"); the
  recorded answers the tests use are in
  [`services/server/src/live_air/fixtures/`](services/server/src/live_air/fixtures/manifest.toml)
  (ODbL, identities replaced).
- Live road events (*Live traffic data*, Tenerife): the incidents of the
  Dirección General de Tráfico's National Access Point (DATEX II v3.7,
  [dataset](https://nap.dgt.es/en/dataset/incidencias-dgt-datex2-v3-7)) under
  Creative Commons Attribution, credited in the app while they apply
  ("Fuente: DGT"); the recorded excerpt the tests use is
  [`services/server/src/live_road/fixtures/dgt-2026-11-28.xml`](services/server/src/live_road/fixtures/dgt-2026-11-28.xml)
  (its header names the source, the licence and the changes).
- UI font Fira Mono (© The Mozilla Foundation and Telefonica S.A.) and the
  headings' font Oswald Bold (© The Oswald Project Authors), compiled into
  the apps: SIL Open Font License 1.1, see
  [`crates/ocw-render/assets/fonts/`](crates/ocw-render/assets/fonts/README.md).
  The brand font Gobold Uplow (commercial licence) is not in this repository:
  the apps and pages use it only where it is installed or served (spec 3.2
  *Brand font*), otherwise Oswald.
