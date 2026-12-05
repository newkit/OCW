#!/usr/bin/env python3
"""The desktop app stays in the foreground across its restarts (spec 3.2
*Launch and restart*; user, 2026-11-29: "when launching the app, stay open
in foreground, do not fork in background").

    scripts/test-relaunch.py APP OUT_DIR [-- extra app args...]

Run by scripts/test-relaunch.sh (`make test-relaunch`, part of `make
test-smoke`) on a display (Xvfb). Each scenario starts APP on its own
pseudo terminal, as a shell would start it in the foreground, and drives it
with the hidden `--relaunch-test STEPS` (start N does step N: `adapter` =
the graphics adapter check's restart, `reset` = the R key's restart,
`exit:CODE`). While it runs the test checks, every 0.2 s:

- the process it started is still alive and still the terminal's
  foreground process group (no fork into the background, no early exit),
- no other process of this run exists (no detached child),

and at the end:

- every start logged "ocw-desktop: process PID, start N" with the original
  PID and N = 0, 1, … (the log reaches the terminal after each restart),
- the exit code is the app's (7 after `exit:7`, 0 after the screenshot run,
  130 after Ctrl+C),
- nothing of the run is left over.

Logs go to OUT_DIR (one per scenario); the screenshot run's picture too.
"""

import os
import pty
import re
import select
import signal
import sys
import time
import uuid

TAG_ENV = "OCW_RELAUNCH_TEST_TAG"

# A test run: no sound on a real speaker, no real microphone (spec 11.4).
if os.environ.get("OCW_AUDIO") != "on":
    os.environ["OCW_AUDIO"] = "off"


def run_processes(tag):
    """Pids of the processes whose environment carries this run's tag."""
    pids = []
    for d in os.listdir("/proc"):
        if not d.isdigit():
            continue
        try:
            with open(f"/proc/{d}/environ", "rb") as f:
                env = f.read()
        except OSError:
            continue
        if f"{TAG_ENV}={tag}".encode() in env.split(b"\0"):
            pids.append(int(d))
    return pids


def is_zombie(pid):
    try:
        with open(f"/proc/{pid}/stat") as f:
            return f.read().rsplit(")", 1)[1].split()[0] == "Z"
    except OSError:
        return True


def scenario(name, app, args, out_dir, expect_code, expect_starts, ctrl_c_after=None,
             timeout=600):
    """Runs one scenario; returns a list of failures (empty: passed)."""
    tag = uuid.uuid4().hex
    env = dict(os.environ)
    env[TAG_ENV] = tag
    env.pop("OCW_LAUNCH", None)
    env.pop("OCW_SURFACE_FALLBACK", None)
    log_path = os.path.join(out_dir, f"{name}.log")
    pid, master = pty.fork()
    if pid == 0:
        # The child: session leader on the new terminal, its own foreground
        # process group – what a shell does for a foreground job.
        try:
            os.execve(app, [app] + args, env)
        finally:
            os._exit(127)
    fails = []
    out = b""
    t0 = time.time()
    status = None
    sent_ctrl_c = False
    last_start_at = None
    last_check = 0.0
    while True:
        r, _, _ = select.select([master], [], [], 0.2)
        if r:
            try:
                chunk = os.read(master, 65536)
            except OSError:
                chunk = b""
            out += chunk
        done, st = os.waitpid(pid, os.WNOHANG)
        if done:
            status = st
            break
        now = time.time()
        if now - last_check >= 0.2:
            last_check = now
            try:
                fg = os.tcgetpgrp(master)
            except OSError:
                fg = None
            if fg == 0:
                # No foreground group: the terminal's session leader (the
                # app) is exiting right now – fine if it is gone soon.
                time.sleep(1.0)
                done, st = os.waitpid(pid, os.WNOHANG)
                if done:
                    status = st
                    break
                fails.append(f"the terminal has no foreground process group while {pid} runs")
            elif fg is not None and fg != pid:
                fails.append(f"foreground process group {fg}, not the app's {pid}")
            others = [p for p in run_processes(tag) if p != pid and not is_zombie(p)]
            # Child processes the app itself starts (ffmpeg, a voice server)
            # have the app as parent; anything else is a detached copy.
            for p in others:
                try:
                    with open(f"/proc/{p}/stat") as f:
                        ppid = int(f.read().rsplit(")", 1)[1].split()[1])
                except OSError:
                    continue
                exe = os.path.realpath(f"/proc/{p}/exe") if os.path.exists(f"/proc/{p}/exe") else ""
                if os.path.basename(exe) == os.path.basename(app):
                    fails.append(f"a second app process {p} (parent {ppid}) runs beside {pid}")
        starts = re.findall(rb"ocw-desktop: process (\d+), start (\d+)", out)
        if ctrl_c_after is not None and not sent_ctrl_c and len(starts) >= ctrl_c_after:
            # Ctrl+C once the last start has run a few seconds.
            if last_start_at is None:
                last_start_at = now
            elif now - last_start_at > 4.0:
                os.write(master, b"\x03")
                sent_ctrl_c = True
        if now - t0 > timeout:
            fails.append(f"timed out after {timeout} s")
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
            status = None
            break
    # The rest of the output.
    while True:
        try:
            r, _, _ = select.select([master], [], [], 0.2)
            if not r:
                break
            chunk = os.read(master, 65536)
            if not chunk:
                break
            out += chunk
        except OSError:
            break
    os.close(master)
    with open(log_path, "wb") as f:
        f.write(out)
    # Dedupe repeated failures.
    fails = list(dict.fromkeys(fails))
    if status is not None:
        code = os.waitstatus_to_exitcode(status)
        if code < 0:
            code = 128 - code
        if code != expect_code:
            fails.append(f"exit code {code}, expected {expect_code}")
    starts = [(int(p), int(n)) for p, n in re.findall(rb"ocw-desktop: process (\d+), start (\d+)", out)]
    if [n for _, n in starts] != list(range(expect_starts)):
        fails.append(f"starts {starts}, expected {expect_starts} starts numbered 0…")
    if any(p != pid for p, _ in starts):
        fails.append(f"a start in another process than {pid}: {starts}")
    time.sleep(0.5)
    left = [p for p in run_processes(tag) if not is_zombie(p)]
    if left:
        fails.append(f"processes left over: {left}")
        for p in left:
            try:
                os.kill(p, signal.SIGKILL)
            except OSError:
                pass
    took = time.time() - t0
    print(f"{'ok  ' if not fails else 'FAIL'} {name}: pid {pid}, starts {[n for _, n in starts]}, "
          f"{took:.0f} s, log {log_path}")
    for f in fails:
        print(f"     {f}")
    return fails


def main():
    argv = sys.argv[1:]
    extra = []
    if "--" in argv:
        i = argv.index("--")
        argv, extra = argv[:i], argv[i + 1:]
    if len(argv) != 2:
        print(__doc__)
        return 2
    app, out_dir = os.path.abspath(argv[0]), argv[1]
    os.makedirs(out_dir, exist_ok=True)
    # The virtual trainer: never the build machine's remembered trainer
    # (marge's kiosk rides on it).
    base = ["--virtual", "--record", "false", "--random-start", "false",
            "--real-weather", "false"] + extra
    shot = os.path.abspath(os.path.join(out_dir, "relaunch-after-adapter-and-reset.jpg"))
    fails = []
    # The adapter retry and R, then a normal smoke run (screenshot, exit 0).
    fails += scenario("adapter-reset-shot", app,
                      base + ["--relaunch-test", "adapter,reset", "--screenshot", shot,
                              "--screenshot-delay", "3"],
                      out_dir, expect_code=0, expect_starts=3)
    if not os.path.exists(shot):
        fails.append("no screenshot after the restarts")
    # The exit code of a restarted app comes through.
    fails += scenario("reset-exit7", app, base + ["--relaunch-test", "reset,exit:7"],
                      out_dir, expect_code=7, expect_starts=2)
    # Ctrl+C on the terminal stops the restarted app (Bevy's 130).
    fails += scenario("reset-ctrl-c", app, base + ["--relaunch-test", "reset"],
                      out_dir, expect_code=130, expect_starts=2, ctrl_c_after=2)
    print("relaunch test:", "passed" if not fails else f"{len(fails)} failure(s)")
    return 1 if fails else 0


if __name__ == "__main__":
    sys.exit(main())
