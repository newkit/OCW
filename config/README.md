# Machine configuration

Describes the remote machines used to build, test and benchmark OCW on real
hardware (Windows and macOS ports, spec §11.1; graphics spike on a real GPU,
spec §3.1.1).

| File | In git | Contents |
|---|---|---|
| `machines.example.toml` | yes | Documented template with placeholder values |
| `machines.toml` | **no** | Your machines (copy of the template, filled in) |
| `ssh/` | **no** | Private keys and `known_hosts` for these machines |

**Voice build (LiveKit, clang >= 21; `scripts/find-clang.sh` finds it, `make deps` installs it):** Debian: apt.llvm.org clang (`make deps-llvm-debian`); Fedora: `clang clang-devel lld`; macOS: working Command Line Tools (`make deps-macos` tests `#include <algorithm>`; if broken: `sudo rm -rf /Library/Developer/CommandLineTools` then `xcode-select --install`); Windows: LLVM (`winget install --id LLVM.LLVM -e`, `LIBCLANG_PATH` = its `bin`).

Everything in `config/` except this README and `*.example.*` files is ignored by
git (see `.gitignore`), so the real configuration and keys cannot be committed by
accident. Check with:

```bash
git check-ignore -v config/machines.toml config/ssh/ocw_linux_ed25519
```

## Setup

1. Copy the template and fill in your machines:

   ```bash
   cp config/machines.example.toml config/machines.toml
   ```

2. Create one key pair per machine (no passphrase, so automated runs work; the
   key only grants access to the dedicated `ocw` account):

   ```bash
   mkdir -p config/ssh && chmod 700 config/ssh
   ssh-keygen -t ed25519 -N "" -C "ocw-linux-gpu" -f config/ssh/ocw_linux_ed25519
   ```

3. Install the public key (`*.pub`) on the machine, in
   `~/.ssh/authorized_keys` of the `ocw` user (Windows:
   `C:\Users\ocw\.ssh\authorized_keys`, or `administrators_authorized_keys`
   for admin accounts).

4. Record the host key once, so later connections are verified:

   ```bash
   ssh-keyscan -p 22 linux-gpu.example.lan >> config/ssh/known_hosts
   ```

5. Test the login:

   ```bash
   ssh -i config/ssh/ocw_linux_ed25519 -o UserKnownHostsFile=config/ssh/known_hosts \
       -o IdentitiesOnly=yes ocw@linux-gpu.example.lan 'uname -a'
   ```

## Building and testing remotely

```bash
scripts/remote.sh marge run 'cargo test --workspace'   # copy working tree, run there
scripts/remote.sh marge ssh 'vulkaninfo --summary'      # plain ssh, no copy
scripts/remote.sh marge fetch test-output ./from-marge  # copy results back
```

`python3 tools/build-dashboard/dashboard.py` shows the load of these
machines and the tasks running or waiting on them (read-only, see
`tools/build-dashboard/README.md`).

A machine with a slow link to deb (`slow_link = true`) or the big builder for
heavy work (`heavy = true`) says so in `machines.toml`; `scripts/pick-machine.sh
--no-slow-link` / `--heavy` read it (see `machines.example.toml`).

`run` copies tracked and untracked files (never `config/` or git-ignored
files such as `target/`) to `repo_path` and runs the command with
`~/.cargo/env` loaded.

## Deploy servers (role `deploy`)

A machine with `roles = ["deploy"]` is a deploy server (spec 11.6): it hosts
the public game server, the art site and the downloads and **never builds or
tests** (`remote.sh run` / `sync` exit 3 there; the dashboard shows only its
health; the janitor and `remote-gc.sh` leave it out). Its fields (SSH `port`,
`bootstrap_user` / `bootstrap_port`, `data_root`, the domains, …) are
documented in the last entry of `machines.example.toml`; keep `enabled =
false` until host, user and key are real. Set it up and use it with
`../ocw-server/scripts/deploy-server.sh` – `ocw-server's deploy/server/README.md` says what the user
provides and what each command does:

```bash
../ocw-server/scripts/deploy-server.sh pubkey deploy        # the public key to authorize on the server
../ocw-server/scripts/deploy-server.sh check deploy         # the entry's fields (names only, never values)
../ocw-server/scripts/deploy-server.sh trust-host deploy    # record its host key in ssh/known_hosts
../ocw-server/scripts/deploy-server.sh bootstrap deploy     # plan, ask, apply with sudo
```

## Test app on a machine's screen (kiosk)

A test machine can show the current build permanently on one of its
screens, restarting it whenever a new build is deployed:

```bash
scripts/deploy-test.sh marge        # build there, install to /var/tmp/ocw (atomic)
make deploy-test MACHINE=marge      # the same
```

Once, as the user of the machine's desktop session (in a terminal on that
desktop, not over SSH):

```bash
/var/tmp/ocw/ocw-kiosk.sh install --monitor 2560x1600   # or an index (0, 1) or a name (HDMI)
/var/tmp/ocw/ocw-kiosk.sh status                        # build, autostart, recent log
/var/tmp/ocw/ocw-kiosk.sh uninstall
```

`install` adds an XDG autostart entry and starts the kiosk now. The kiosk
restarts the app on every deployment and after crashes; logs are in
`~/.local/state/ocw/` (`kiosk.log`, `app.log`). The detected monitors are
listed as `monitor` lines in `app.log`. `scripts/test-kiosk.sh` tests the
kiosk logic with a fake app.

The kiosk's arguments are fixed in the autostart entry. To change what the
deployed app does without the desktop user, `deploy-test.sh` writes
`/var/tmp/ocw/ocw-desktop.args`: default arguments that `ocw-desktop` reads
from beside its executable (or from `$OCW_ARGS_FILE`; `--no-args-file`
ignores it) and puts **before** its command line, so the command line wins
for single-value options while repeatable ones (`--cmd`, `--at`, `--exec`)
accumulate, the file's first. Format: words as in a shell (whitespace or
newlines, `'…'` / `"…"` quotes, `#` comments); the file used is logged in
`app.log`. `deploy-test.sh` also installs the world packages built on the
machine, side by side with their manifests and route files in the install
directory (the app joins neighbouring packages of one folder, the world menu
lists them): `data/pilot/liechtenstein.ocwpkg` (built with
`scripts/build-liechtenstein.sh` if missing) and the Black Forest packages
`data/blackforest/blackforest*.ocwpkg` (`scripts/build-blackforest.sh`, not
run by a deploy). The file gets the kiosk's world: by default
`scripts/kiosk.args` (`--world /var/tmp/ocw/liechtenstein.ocwpkg`, so the
kiosk's `--route-file` ride shows the package's terrain, land use, forests
and buildings); `OCW_KIOSK_WORLD=blackforest` rides the Black Forest
(`blackforest-north.ocwpkg` with `--route "Baden-Baden - Mummelsee"`, or the
south with `"Freiburg - Schauinsland"` if the north is not built),
`OCW_KIOSK_ROUTE` picks another package route. Overrides:
`OCW_KIOSK_ARGS='…'` (the file's content), `OCW_DEPLOY_WORLD=0` (no
packages) or `rebuild` (build the Liechtenstein package again),
`OCW_WORLD_DATA` (another `data/` folder on the machine), `OCW_DEPLOY_DIR`
(install directory, for testing the script).

The deployed kiosk joins the public server (`OCW_KIOSK_SERVER=remote` in
`/var/tmp/ocw/kiosk.env`, from `scripts/kiosk.env`). A streamed world
(`grid/…`) needs no package on the machine: the app streams it.
`OCW_KIOSK_ROOM` names the room to join, an id of the `rooms` in the server's
`join.json` (default `main`, the server's main world). Put it into
`/var/tmp/ocw/kiosk-local.env`, which deploys keep:

```bash
OCW_KIOSK_ROOM=andorra
```

`/var/tmp/ocw/ocw-kiosk.sh dry-run` shows the room, the world's address and the
app's command, or why it cannot join. With a room the server does not have
the kiosk logs the rooms there are and rides its local mode until the room
exists. A room of the test server (`OCW_KIOSK_REMOTE=https://ocw-test.newk.it/join.json`)
also needs that server's site trusted by the app: `server = "testing"` under
`[settings.net]` in the kiosk user's `~/.config/ocw/ocw.toml`. The world
packages above are for the local mode.

### Windows VR kiosk (Weela)

`scripts/deploy-test.sh Weela` (any machine with `os = "windows"`) installs a
`--features vr` build with `openxr_loader.dll`, the material library and the
kiosk's world (copied from marge's kiosk, SHA-256 checked) into
`%LOCALAPPDATA%\OCW\kiosk` (`builds\<time>\`, `worlds\`, `current.txt`).
Once, as the build user: `& "$env:LOCALAPPDATA\OCW\kiosk\ocw-kiosk.ps1"
install` (after `Set-ExecutionPolicy -Scope Process Bypass -Force`) – a
per-user scheduled task "OCW Kiosk" (logon trigger, no time limit; the
Startup folder starts it where the logon trigger is refused) runs the
supervisor in the desktop session. `status`, `start`, `stop`, `restart`,
`uninstall`, `screenshot -Out FILE`; logs in `%LOCALAPPDATA%\OCW\kiosk-state`.
The user must stay logged in on the desktop (the screen may be locked) with
Meta Quest Link running; the VR session shows once the headset is awake. More:
README, *Kiosks and deploys*.

### macOS kiosk (the Mac)

`scripts/deploy-test.sh macos` (any machine with `os = "macos"`;
`scripts/deploy-test-macos.sh`) builds `Open Cycling World.app` there with
`scripts/build-macos-app.sh` (with voice when `scripts/find-clang.sh` finds a
working C++ compiler, else without it – the output says which) and installs
it into the build account's `~/ocw-kiosk` (`builds/<id>/`, the links
`current` and `previous`: a new build is switched to only after its
`--version` run and signature check pass; `ocw-kiosk-macos.sh rollback`
goes back). The kiosk runs in the build account (user, 2026-12-19): over
SSH in that account, `~/ocw-kiosk/ocw-kiosk-macos.sh install` writes the
LaunchAgent `~/Library/LaunchAgents/it.newk.ocw.kiosk.plist` (KeepAlive, the
Aqua session) and loads it; `stop` (stays stopped across logins), `start`,
`status`, `uninstall`, `dry-run`. It runs only while that account has a
desktop session on the Mac (log it in once – fast user switching, or
automatic login for that account). The app starts fullscreen in show mode,
joins the public server (`--join public`, `OCW_KIOSK_JOIN`), is muted
(`OCW_KIOSK_AUDIO=on` turns the sound on), keeps the Mac awake while it
runs (`caffeinate -di`; `OCW_KIOSK_AWAKE=0` not; a locked screen still holds
the app's frames back – unlock that session at the Mac) and keeps its own OCW folder
(`~/ocw-kiosk/home`); settings in `~/ocw-kiosk/kiosk.env` (from
`scripts/kiosk-macos.env`) and `kiosk-local.env` (kept, wins); logs in
`~/ocw-kiosk/logs`. `make test-kiosk-macos` tests the plist, the swap and the
command line.

## Per-OS prerequisites on the machines

- **Linux:** run `make deps-linux` in a checkout (detects Debian/Ubuntu, Fedora or Arch; packages via
  sudo, incl. FUSE 2 for AppImages, then rustup with the pinned toolchain and
  appimagetool in `~/.local/bin` for `scripts/build-appimage.sh`; that part
  alone, without sudo: `make deps-appimage`). An admin can install only the
  packages for another user with `sudo make -C <checkout> deps-linux-packages`. A user without a desktop
  session needs `sudo usermod -aG render,video <user>` for GPU access.
  `vulkaninfo --summary` must show the real GPU, not llvmpipe. Benchmarks run
  on a headless weston, so no desktop session is needed.
- **Windows:** OpenSSH Server and a local build user (not an administrator):
  `scripts/setup-windows-buildserver.ps1 -PublicKeyFile <key>.pub` in PowerShell
  as Administrator (after `Set-ExecutionPolicy -Scope Process -ExecutionPolicy Bypass`
  to allow scripts in that window) sets both up (any Windows language; user `claude` by
  default), and installs the build tools (winget: Git with Git LFS, Visual Studio Build Tools with the C++ workload; rustup as the build user; `-SkipTools` leaves them out, `-VR` also checks the OpenXR runtime) – the same as `make deps-windows` (winget: Git, Visual
  Studio Build Tools with the C++ workload, rustup; needs GNU make, e.g. from
  MSYS2 or `winget install ezwinports.make`). GUI runs need a logged-in user;
  they are started as a scheduled task in that session (programs started over
  SSH cannot open windows).
- **macOS:** Remote Login (System Settings → General → Sharing), then
  `make deps-macos` (Xcode Command Line Tools, rustup, ffmpeg via Homebrew). GUI runs need a logged-in user. Bluetooth access asks for
  permission once on screen.
