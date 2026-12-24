#!/usr/bin/env python3
"""The multiplayer ride over a UDP relay with every network profile (spec
6.2.1 N12, 11.4.2 S8).

    scripts/test-net-profiles.py [--out test-output/web] [--seconds 60]
        [--profiles reference,home-wifi,...] [--riders 3] [--video-profile bad]

For each profile one run of `scripts/test-web-multiplayer.py --net-profile
NAME --desktop`: `ocw-server` with `ocw-bot` riders (native QUIC and one
over WebTransport), headless Chromium over WebTransport and the desktop
app (`--virtual`, headless X11), every client through `ocw-bot relay`
with the profile. The browser's and the desktop's network numbers are
checked by `ocw-bot net-verdict` with the profile's thresholds (spec 6.2.1
*Pass / fail*); both apps' frame-time records (`window.ocw.frames()`,
`--perf-log`; 11.4.2 S8) go into a second table – a warning only (11.4.2
Q3). The network overlay is on in both apps (`net.overlay on`);
the run of `--video-profile` also records a short video of the browser.

Writes OUT/net-profiles-<time>.md (the measured table, as written into
the spec) and .json (every run's summary); the runs' pictures, logs and
numbers are the usual OUT/web-mp-<time>-<profile>.* files. Exits 0 when
every profile passed. Needs `make web` and the release builds of
ocw-server, ocw-bot and ocw-desktop.
"""

import argparse
import datetime
import glob
import json
import os
import signal
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
DEFAULT = "reference,home-wifi,mobile-4g,transatlantic,bad,reordering"
# Mobile 4G's first 1 s outage is at 120 s of the relay's clock: moved to
# ~60 s into the run (the browser rides from ~25 s on), the 5 s drop too.
CLOCK_OFFSET = {"mobile-4g": 60.0, "drop-5s": 60.0}


def fmt(v, digits=2):
    if v is None:
        return "–"
    if isinstance(v, float):
        return f"{v:.{digits}f}"
    return str(v)


def row(profile, who, net, verdict):
    fails = [c["name"].split(": ", 1)[1] for c in (verdict or {}).get("checks", [])
             if not c["pass"] and c["name"].startswith(who + ":")]
    return "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |".format(
        profile, who,
        fmt(net.get("rtt_ms"), 0), fmt(net.get("loss", 0) * 100, 1), fmt(net.get("jitter_ms"), 0),
        fmt(net.get("delay_max_ms"), 0), fmt(net.get("max_jump_m"), 3), fmt(net.get("p99_jump_m"), 2),
        net.get("stop_frames"), net.get("large_corrections"), fmt(net.get("max_correction_m"), 3),
        f"{net.get('own_snapped')} / {net.get('others_snapped')}", fmt(net.get("p99_speed_dev_pct"), 1),
        f"{net.get('inputs_missed')} ({net.get('repeated_inputs')})",
        "PASS" if not fails else "FAIL: " + "; ".join(fails))


def run_to_end(cmd):
    """Runs CMD; when this script is ended meanwhile, CMD gets a TERM and the
    time to stop its own children (subprocess.run would KILL it, and its
    relays would stay)."""
    p = subprocess.Popen(cmd)
    try:
        return p.wait()
    finally:
        if p.poll() is None:
            p.terminate()
            try:
                p.wait(timeout=30)
            except subprocess.TimeoutExpired:
                p.kill()


def main():
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--out", default="test-output/web")
    p.add_argument("--seconds", type=float, default=60.0)
    p.add_argument("--riders", type=int, default=3)
    p.add_argument("--profiles", default=DEFAULT)
    p.add_argument("--video-profile", default="bad")
    p.add_argument("--video", type=float, default=12.0)
    a = p.parse_args()
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    runs = {}
    for i, profile in enumerate(a.profiles.split(",")):
        cmd = [sys.executable, os.path.join(HERE, "test-web-multiplayer.py"), "--out", a.out,
               "--seconds", str(a.seconds), "--riders", str(a.riders), "--net-profile", profile,
               "--relay-seed", str(11 + i), "--clock-offset", str(CLOCK_OFFSET.get(profile, 0.0)),
               "--desktop", "--desktop-mode", "shot-wayland", "--desktop-name", "Lina Sprint", "--name", "Ada", "--overlay",
               # The browser's ride photographer (a 2560 x 1440 second
               # camera) hitches the page by itself: off, so the numbers
               # are the network's.
               "--browser-cmd", "set photographer.enabled off",
               "--tag", profile]
        if profile == a.video_profile and a.video:
            cmd += ["--video", str(a.video)]
        print(f"== {profile}: {' '.join(cmd[2:])}", flush=True)
        before = set(glob.glob(os.path.join(a.out, f"web-mp-*-{profile}.json")))
        rc = run_to_end(cmd)
        after = sorted(set(glob.glob(os.path.join(a.out, f"web-mp-*-{profile}.json"))) - before)
        summary = json.load(open(after[-1])) if after else {"ok": False, "error": "no summary"}
        summary["exit"] = rc
        summary["file"] = after[-1] if after else None
        runs[profile] = summary
        print(f"== {profile}: {'PASS' if summary.get('ok') else 'FAIL'}", flush=True)
    head = ("| Profile | Client | RTT ms | Loss % | Jitter ms | Delay max ms | Jump max m | Jump p99 m "
            "| Stop frames | Own corr. > 0.25 m | Own corr. max m | Snaps own / others "
            "| Speed p99 % | Inputs missed (repeated) | Verdict |")
    lines = [head, "|" + "---|" * 15]
    for profile, s in runs.items():
        v = s.get("net_verdict")
        b = (s.get("browser") or {}).get("net")
        if b:
            lines.append(row(profile, "browser", b, v))
        d = s.get("desktop_net")
        if d:
            lines.append(row(profile, "desktop", d, v))
        if not b and not d:
            lines.append(f"| {profile} | – | " + " | ".join(["–"] * 12) + f" | FAIL: {s.get('error', 'no numbers')} |")
    # The camera clients' frame-time records (spec 11.4.2 S8; warn only,
    # 11.4.2 Q3).
    lines += ["", "| Profile | Client | GPU | Frame p50 ms | p99 ms | 1 % low fps | Hitches / min | Causes | Frame-rate rules |",
              "|" + "---|" * 9]
    for profile, s in runs.items():
        for who in ("browser", "desktop"):
            fr = s.get(f"{who}_frames")
            if not fr:
                continue
            causes = ", ".join(f"{k} {v}" for k, v in (fr.get("causes") or {}).items()) or "–"
            failed = " (" + "; ".join(fr["failed"]) + ")" if fr.get("failed") else ""
            lines.append(f"| {profile} | {who} | {fr.get('gpu')} | {fmt(fr.get('p50_ms'), 1)} | {fmt(fr.get('p99_ms'), 1)} | "
                         f"{fmt(fr.get('low1_fps'), 0)} | {fmt(fr.get('hitches_per_min'), 1)} | {causes} | "
                         f"{fr.get('verdict')}{failed} |")
    ok = all(s.get("ok") for s in runs.values())
    base = os.path.join(a.out, f"net-profiles-{stamp}")
    with open(base + ".md", "w") as f:
        f.write("\n".join(lines) + "\n")
    with open(base + ".json", "w") as f:
        json.dump(runs, f, indent=2)
    print("\n".join(lines))
    for profile, s in runs.items():
        failed = [k for k, v in (s.get("checks") or {}).items() if not v]
        print(f"{profile}: {'PASS' if s.get('ok') else 'FAIL'} {failed if failed else ''}")
    print(f"table: {base}.md")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
