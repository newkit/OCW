#!/usr/bin/env python3
"""The browser of the browser tests (spec §11.4, §14 Phase 10): a pinned
Chromium build, downloaded once and checked against its SHA-256.

    python3 scripts/web_browser.py fetch      download + unpack the pinned build (`make deps-browser`)
    python3 scripts/web_browser.py path       the browser the tests use
    python3 scripts/web_browser.py version    its path and `--version`

The pin is scripts/browsers.json: open-source Chromium (BSD-3-Clause, with
the licences of its third-party parts in the build's about:credits) from
Chromium's own snapshot builds (the `chromium-browser-snapshots` bucket),
one revision per platform with the SHA-256 of its zip. It is unpacked into
~/.cache/ocw/browsers/<name>-<version>/ (OCW_BROWSER_CACHE overrides
~/.cache/ocw/browsers).

The tests (scripts/test-web*.py) take the browser from `find()`:
  1. OCW_BROWSER (a path or a command name),
  2. the pinned build, when `make deps-browser` has unpacked it,
  3. the system's chromium / chromium-browser / google-chrome (a warning
     says the pinned one is missing).
"""

import hashlib
import inspect
import json
import os
import platform
import shutil
import stat
import subprocess
import sys
import tempfile
import time
import urllib.request
import zipfile

HERE = os.path.dirname(os.path.abspath(__file__))
# What Playwright says of a browser this machine does not have or cannot
# start for want of system libraries. Any other error is a failure.
NOT_HERE = ("host system is missing dependencies", "error while loading shared libraries", "executable doesn't exist")
PINS = os.path.join(HERE, "browsers.json")
SYSTEM = ("chromium", "chromium-browser", "google-chrome", "google-chrome-stable")
MARKER = "ocw-browser.json"


def pins(path=PINS):
    with open(path) as f:
        return json.load(f)


def platform_key(system=None, machine=None):
    """`linux-x64`, `mac-arm64`, `win-x64` (None elsewhere)."""
    system = (system or platform.system()).lower()
    machine = (machine or platform.machine()).lower()
    arch = {"x86_64": "x64", "amd64": "x64", "arm64": "arm64", "aarch64": "arm64"}.get(machine)
    osname = {"linux": "linux", "darwin": "mac", "windows": "win"}.get(system)
    return f"{osname}-{arch}" if osname and arch else None


def not_here(error):
    """Why the browser is not available on this machine, from the error of
    its launch; None: the launch failed for another reason."""
    text = str(error)
    low = text.lower()
    if NOT_HERE[2] in low:
        return "it is not installed"
    if any(w in low for w in NOT_HERE):
        return "the system lacks its libraries"
    return None


def skipped(test, why):
    """The end of a test whose browser is not available here: says so and
    returns the exit code – 0, OCW_SKIP_EXIT (merge_check.py: the step runs
    again on a machine that can), or 1 with OCW_NEED_PLAYWRIGHT=1."""
    print(f"{test}: {why}: SKIPPED, the page was not tested")
    if os.environ.get("OCW_NEED_PLAYWRIGHT") == "1":
        return 1
    return int(os.environ.get("OCW_SKIP_EXIT") or 0)


def cache_root():
    return os.environ.get("OCW_BROWSER_CACHE") or os.path.join(
        os.path.expanduser("~"), ".cache", "ocw", "browsers")


def pin_for(p, key):
    """The pin of platform `key`, with the common fields merged in."""
    plat = p["platforms"].get(key)
    if plat is None:
        return None
    return {"name": p["name"], "version": p["version"], **plat, "platform": key}


def install_dir(pin, root=None):
    return os.path.join(root or cache_root(), f"{pin['name']}-{pin['version']}")


def installed(pin, root=None):
    """The executable of the pinned build if it is unpacked and its marker
    names the pinned checksum, else None."""
    d = install_dir(pin, root)
    exe = os.path.join(d, pin["exe"])
    try:
        with open(os.path.join(d, MARKER)) as f:
            mark = json.load(f)
    except (OSError, ValueError):
        return None
    if mark.get("sha256") != pin["sha256"] or not os.path.isfile(exe):
        return None
    return exe


def find(warn=True, p=None, key=None, root=None, which=shutil.which):
    """The browser the tests start (see the module's doc)."""
    env = os.environ.get("OCW_BROWSER")
    if env:
        return which(env) or env
    try:
        p = p or pins()
    except OSError:
        p = None
    pin = pin_for(p, key or platform_key()) if p else None
    exe = installed(pin, root) if pin else None
    if exe:
        return exe
    for name in SYSTEM:
        path = which(name)
        if path:
            if warn and pin:
                print(f"web_browser: the pinned {pin['name']} {pin['version']} is not installed "
                      f"(make deps-browser); using {path}", file=sys.stderr)
            return path
    return "chromium"


def version(exe):
    """`exe --version` (e.g. "Chromium 157.0.8103.0"), or None."""
    try:
        out = subprocess.run([exe, "--version"], capture_output=True, text=True, timeout=30)
    except (OSError, subprocess.TimeoutExpired):
        return None
    return out.stdout.strip() or None


def describe(exe):
    """For the tests' summaries: the path, `--version` and whether it is the pin."""
    pinned = False
    try:
        pin = pin_for(pins(), platform_key())
        pinned = bool(pin) and installed(pin) == exe
    except OSError:
        pass
    return {"path": exe, "version": version(exe), "pinned": pinned}


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def download(url, dest, progress=True):
    """`url` to the file `dest`; returns the SHA-256 of what arrived."""
    h = hashlib.sha256()
    with urllib.request.urlopen(url, timeout=60) as r, open(dest, "wb") as f:
        total = int(r.headers.get("Content-Length") or 0)
        got, shown = 0, -1
        while True:
            chunk = r.read(1 << 20)
            if not chunk:
                break
            f.write(chunk)
            h.update(chunk)
            got += len(chunk)
            pct = got * 100 // total if total else -1
            if progress and total and pct // 10 != shown:
                shown = pct // 10
                print(f"  {got / 1048576:.0f} of {total / 1048576:.0f} MiB", file=sys.stderr)
    return h.hexdigest()


def safe_name(name):
    """A member name that stays inside the target directory."""
    norm = os.path.normpath(name)
    return not (os.path.isabs(name) or norm.startswith("..") or name.startswith(("/", "\\"))
                or ":" in name.split("/")[0])


def unzip(archive, dest):
    """Unpacks with the members' Unix modes and symlinks (macOS app bundles
    have both; zipfile alone keeps neither)."""
    with zipfile.ZipFile(archive) as z:
        for info in z.infolist():
            if not safe_name(info.filename):
                raise ValueError(f"unsafe path in the archive: {info.filename}")
            target = os.path.join(dest, info.filename)
            mode = info.external_attr >> 16
            if info.is_dir():
                os.makedirs(target, exist_ok=True)
                continue
            os.makedirs(os.path.dirname(target), exist_ok=True)
            if stat.S_ISLNK(mode):
                link = z.read(info).decode()
                resolved = os.path.normpath(os.path.join(os.path.dirname(info.filename), link))
                if os.path.isabs(link) or resolved == ".." or resolved.startswith(".." + os.sep):
                    raise ValueError(f"unsafe symlink in the archive: {info.filename} -> {link}")
                if os.path.lexists(target):
                    os.remove(target)
                os.symlink(link, target)
                continue
            with z.open(info) as src, open(target, "wb") as out:
                shutil.copyfileobj(src, out, 1 << 20)
            if mode & 0o777:
                os.chmod(target, mode & 0o777)


def fetch(pin, root=None, progress=True):
    """Downloads, checks and unpacks `pin`; returns the executable."""
    exe = installed(pin, root)
    if exe:
        print(f"{pin['name']} {pin['version']} already installed: {exe}", file=sys.stderr)
        return exe
    root = root or cache_root()
    os.makedirs(root, exist_ok=True)
    final = install_dir(pin, root)
    work = tempfile.mkdtemp(prefix=".fetch-", dir=root)
    try:
        archive = os.path.join(work, "browser.zip")
        print(f"downloading {pin['name']} {pin['version']} ({pin['platform']}): {pin['url']}",
              file=sys.stderr)
        got = download(pin["url"], archive, progress)
        if got != pin["sha256"]:
            raise ValueError(f"{pin['url']}: SHA-256 {got}, expected {pin['sha256']}")
        unpacked = os.path.join(work, "unpacked")
        os.makedirs(unpacked)
        unzip(archive, unpacked)
        os.remove(archive)
        if not os.path.isfile(os.path.join(unpacked, pin["exe"])):
            raise ValueError(f"the archive has no {pin['exe']}")
        with open(os.path.join(unpacked, MARKER), "w") as f:
            json.dump({k: pin[k] for k in ("name", "version", "platform", "url", "sha256")}, f, indent=2)
        if os.path.isdir(final):
            shutil.rmtree(final)
        os.rename(unpacked, final)
    finally:
        shutil.rmtree(work, ignore_errors=True)
    exe = os.path.join(final, pin["exe"])
    print(f"installed {exe}", file=sys.stderr)
    return exe


# ------------------------------------------------------------------ no sound
# Test runs never play on a real speaker or open a real microphone (spec
# 11.4 *Tests are local and self-contained*; user, 2026-12-05). Chromium
# takes MUTE_FLAGS (--mute-audio); voice tests add FAKE_MEDIA_FLAGS. WebKit
# (Playwright) has no such switch: mute_browser() puts MUTE_JS into every
# page, which sends each AudioContext's output through a gain of 0 (the
# graph still runs: levels, taps and recordings keep working) and mutes
# every media element.
MUTE_FLAGS = ["--mute-audio"]
FAKE_MEDIA_FLAGS = ["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream"]
MUTE_JS = r"""
(() => {
  const C = window.AudioContext || window.webkitAudioContext;
  if (C && !C.prototype.__ocwMuted) {
    let p = C.prototype, desc;
    while (p && !(desc = Object.getOwnPropertyDescriptor(p, "destination"))) p = Object.getPrototypeOf(p);
    if (desc && desc.get) {
      const real = desc.get, mutes = new WeakMap();
      Object.defineProperty(C.prototype, "destination", { configurable: true, get() {
        let g = mutes.get(this);
        if (!g) { g = this.createGain(); g.gain.value = 0; g.connect(real.call(this)); mutes.set(this, g); }
        return g;
      } });
    }
    C.prototype.__ocwMuted = true;
  }
  if (window.HTMLMediaElement) {
    const play = HTMLMediaElement.prototype.play;
    HTMLMediaElement.prototype.play = function () { this.muted = true; return play.apply(this, arguments); };
  }
  window.__ocwMuted = true;
})();
"""


# (While the page still loads, `window.ocw` has its functions but no wasm behind
# them: the call throws, and a picture of the loading page has no light to wait for.)
PICTURE_LIGHT_JS = ("(() => { try { return window.ocw && window.ocw.pictureLight ? window.ocw.pictureLight() : ''; }"
                    " catch (e) { return ''; } })()")
# A picture waits at most this long for its light (s, OCW_LIGHT_WAIT).
LIGHT_WAIT_S = 30.0


def wait_light(evaluate, limit_s=None, sleep=time.sleep, clock=time.monotonic):
    """Before a picture of the browser app (spec 11.4 *Pictures wait for their
    light*): waits until its indirect light is there (the light grid is
    measured in the first seconds of a ride). `evaluate(js)` asks the page.
    Pages without it (the workshop, the loading page, WebGL 2) do not wait.
    False, and a line on stderr, when it is not there after `limit_s`."""
    if limit_s is None:
        limit_s = float(os.environ.get("OCW_LIGHT_WAIT", LIGHT_WAIT_S))
    end = clock() + limit_s
    while True:
        try:
            state = json.loads(evaluate(PICTURE_LIGHT_JS) or "{}")
        except (ValueError, TypeError):
            state = {}
        if state.get("ready", True):
            return True
        if clock() >= end:
            print(f"picture without the light grid: not there after {limit_s:.0f} s ({state.get('line', '')})",
                  file=sys.stderr)
            return False
        sleep(0.25)


def lit_pictures(target):
    """The screenshots of a Playwright page (sync), or of every page a context
    opens, wait for the ride's light (wait_light). Returns it."""
    if hasattr(target, "screenshot"):
        take, waits = target.screenshot, [True]

        def shot(*args, **kw):
            if waits[0]:
                waits[0] = wait_light(target.evaluate, sleep=lambda s: target.wait_for_timeout(s * 1000))
            return take(*args, **kw)
        target.screenshot = shot
    elif hasattr(target, "new_page"):
        open_page = target.new_page
        target.new_page = lambda *args, **kw: lit_pictures(open_page(*args, **kw))
    return target


def mute_browser(browser):
    """Mutes every page of a Playwright browser (WebKit or Chromium; the
    sync or the async API): its new_context / new_page add MUTE_JS.
    The pages' pictures wait for the ride's light (lit_pictures). Returns
    the browser."""
    for name in ("new_context", "new_page"):
        orig = getattr(browser, name)

        def made(*args, _orig=orig, **kw):
            target = _orig(*args, **kw)
            if inspect.isawaitable(target):
                # Playwright's async API: the context / page once awaited.
                async def muted(made_target=target):
                    t = await made_target
                    await t.add_init_script(MUTE_JS)
                    return t
                return muted()
            target.add_init_script(MUTE_JS)
            return lit_pictures(target)
        setattr(browser, name, made)
    return browser


# One Vulkan GPU for the whole browser (spec 11.4.4 *Garbled screenshots*):
# on a machine with two GPUs (leela: Radeon 780M + RX 7700S) Dawn took the
# fast GPU for WebGPU (the app asks for high performance) while Chromium's
# compositor (ANGLE on Vulkan) runs on the default one; the canvas crossed
# between them as a dma-buf whose AMD tiling neither GPU shares, and every
# reader outside Dawn – the screenshots, the canvas video – got a mosaic.
# Mesa's device-select layer then shows only the default GPU to every
# Vulkan user of the browser. No effect with one GPU or without Mesa.
ONE_GPU_ENV = {"MESA_VK_DEVICE_SELECT_FORCE_DEFAULT_DEVICE": "1"}


def browser_env(base=None, system=None):
    """The environment the tests start the browser with: `base` (default
    os.environ) plus ONE_GPU_ENV on Linux, unless OCW_BROWSER_ALL_GPUS=1
    or the caller chose a device itself (MESA_VK_DEVICE_SELECT,
    DRI_PRIME)."""
    env = dict(os.environ if base is None else base)
    system = (system or platform.system()).lower()
    if system != "linux" or env.get("OCW_BROWSER_ALL_GPUS") == "1":
        return env
    if any(k in env for k in ("MESA_VK_DEVICE_SELECT", "DRI_PRIME")):
        return env
    for k, v in ONE_GPU_ENV.items():
        env.setdefault(k, v)
    return env


def gpu_env_note(env=None):
    """The GPU selection variables of browser_env(), for a test's summary."""
    env = browser_env() if env is None else env
    return {k: env[k] for k in ("MESA_VK_DEVICE_SELECT_FORCE_DEFAULT_DEVICE", "MESA_VK_DEVICE_SELECT",
                                "DRI_PRIME", "OCW_BROWSER_ALL_GPUS") if k in env}


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    cmd = argv[0] if argv else "path"
    if cmd == "fetch":
        key = platform_key()
        pin = pin_for(pins(), key) if key else None
        if pin is None:
            sys.exit(f"web_browser: no pinned browser for {platform.system()} {platform.machine()} "
                     "(scripts/browsers.json); the tests use the system's chromium")
        exe = fetch(pin)
        print(exe)
        v = version(exe)
        if v:
            print(v)
    elif cmd == "path":
        print(find())
    elif cmd == "version":
        exe = find()
        print(exe)
        print(version(exe) or "(no --version)")
    else:
        sys.exit(f"usage: {sys.argv[0]} fetch|path|version")


if __name__ == "__main__":
    main()
