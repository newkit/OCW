#!/usr/bin/env python3
"""How long a rider waits from the press on *Ride* in the start room until
the ride is on the screen (spec 3.2.8 stage 10), on a Linux build machine
with a graphics card.

  start-room-times.py run EARTH_SITE OUT [--app PATH] [--runs 3] [--cases a,b]
                      [--mbit N --rtt-ms N]
      each case on new folders (no map files, no compiled shaders), a second
      ride of the same app start, and a new start of the app with the files
      kept; writes OUT/CASE-N-{new,kept}.log and OUT/times.json
  start-room-times.py unasked EARTH_SITE OUT [--app PATH] [--cases a,b]
      what the map server sends while a card is open and nobody presses
      *Ride*, on new folders, with worlds.prepare = on and off; over the
      16 MB of the setting: exit 1
  start-room-times.py report OUT [BEFORE_OUT] [--check]
      the medians as a table; with --check they are held against
      tests/start-room-times.json (over the limit: exit 1)

EARTH_SITE is made by scripts/start-room-site.sh. `--mbit` puts a slow line
between the app and the map files. The app rides with the test rider, no
sound, made-up names, and never asks the public server.
"""
import argparse
import asyncio
import datetime
import json
import os
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PORT, SLOW_PORT, GAME_PORT = 47941, 47942, 47943
# (name, the card's place, its route): the rider opens the card, looks at it
# for LOOK_S and presses Ride.
CASES = {
    "vaduz-free": ("Vaduz", 47.141, 9.5209, None),
    "vaduz-malbun": ("Vaduz", 47.141, 9.5209, "Vaduz - Malbun"),
    "puerto-free": ("Puerto de la Cruz", 28.41494, -16.54869, None),
    "puerto-teide": ("Puerto de la Cruz", 28.41494, -16.54869, "Puerto de la Cruz - Teide"),
    "room": None,
}
# The room's start.
ROOM_AT = "28.41494,-16.54869"
CARD_S, LOOK_S, RIDE_S = 9.0, 6.0, 30.0
MOST_MB = 16.0  # ocw-desktop's ride::ahead::MOST_MB
ANSI = re.compile("\x1b\\[[0-9;]*m")


def log_lines(path):
    for line in open(path, errors="replace"):
        line = ANSI.sub("", line)
        m = re.match(r"\s*(\d{4}-\d\d-\d\dT[\d:.]+)Z\s+(.*)", line)
        if m:
            yield datetime.datetime.fromisoformat(m[1][:26]), m[2]


def rides(path):
    """Each ride of a log: seconds from the press to what the log says."""
    out, now = [], None
    for t, text in log_lines(path):
        if "console" in text and re.search(r"> (place\.ride|room\.join)", text):
            now = {"press": t}
            out.append(now)
        elif now is None:
            continue
        else:
            since = (t - now["press"]).total_seconds()
            for key, mark in (
                ("loading", "ride switch: loading"),
                ("loaded", "ride switch: riding"),
                ("joined", "joined session"),
                ("seen", "start cover off"),
            ):
                if mark in text and key not in now:
                    now[key] = since
            m = re.search(r"map blocks (\d+) of \1, [\d.]+ of ([\d.]+) MB", text)
            if m and "seen" not in now:
                now["roads_mb"] = float(m[2])
    for r in out:
        r.pop("press")
    return out


class SlowLine(threading.Thread):
    """A TCP line of `mbit` and `rtt_ms` to the map server."""

    def __init__(self, mbit, rtt_ms):
        super().__init__(daemon=True)
        self.rate, self.delay = mbit * 1e6 / 8, rtt_ms / 1000
        self.free_at = 0.0
        self.bytes = 0

    def run(self):
        asyncio.run(self.serve())

    async def serve(self):
        async def pipe(src, dst, paced):
            try:
                while data := await src.read(16384):
                    now = time.monotonic()
                    if paced:
                        self.bytes += len(data)
                        self.free_at = max(now, self.free_at) + len(data) / self.rate
                        await asyncio.sleep(max(0.0, self.free_at - now))
                    else:
                        await asyncio.sleep(self.delay)
                    dst.write(data)
                    await dst.drain()
            except OSError:
                pass
            finally:
                dst.close()

        async def client(r, w):
            try:
                ur, uw = await asyncio.open_connection("127.0.0.1", PORT)
            except OSError:
                w.close()
                return
            await asyncio.gather(pipe(r, uw, False), pipe(ur, w, True))

        server = await asyncio.start_server(client, "127.0.0.1", SLOW_PORT)
        async with server:
            await server.serve_forever()


def wait_http(url, needle=b"", seconds=150):
    for _ in range(seconds * 5):
        try:
            if needle in urllib.request.urlopen(url, timeout=2).read():
                return
        except OSError:
            pass
        time.sleep(0.2)
    raise SystemExit(f"{url} does not answer")


APP_SH = """#!/usr/bin/env bash
HOME=$APP_HOME "$REAL_APP" "$@" & p=$!
trap 'kill $p 2>/dev/null' TERM INT
t0=$(date +%s.%N); echo "s,rss_mb" >"$MEM_CSV"
while kill -0 $p 2>/dev/null; do
  r=$(awk '/^VmRSS/{print $2/1024}' /proc/$p/status 2>/dev/null) || break
  [ -n "$r" ] && echo "$(date +%s.%N | awk -v a="$t0" '{printf "%.2f",$1-a}'),$r" >>"$MEM_CSV"
  sleep 0.25
done
wait $p
"""


def unasked(a):
    a.mbit, a.rtt_ms, a.runs, a.first = 1e5, 0, 1, 1
    a.cases = a.cases or "vaduz-free,puerto-free,puerto-teide"
    a.unasked = {}
    run(a)
    bad = False
    for case, mb in a.unasked.items():
        more = mb["on"] - mb["off"]
        bad |= more > MOST_MB
        print(f"{case}: {mb['on']:.1f} MB, without preparing {mb['off']:.1f} MB: {more:.1f} MB more")
    if bad:
        sys.exit(f"more than {MOST_MB} MB unasked")


def run(a):
    out = os.path.abspath(a.out)
    os.makedirs(out, exist_ok=True)
    bins = os.path.join(HERE, "target", "release")
    app = os.path.abspath(a.app or os.path.join(bins, "ocw-desktop"))
    site = os.path.abspath(a.site)
    os.makedirs(os.path.expanduser("~/.cache"), exist_ok=True)
    work = tempfile.mkdtemp(prefix="ocw-room-times.", dir=os.path.expanduser("~/.cache"))
    procs = []
    env = dict(
        os.environ, OCW_AUDIO="off", OCW_PROFILE="release", OCW_FPS="0", OCW_TEST_OUTPUT="off",
        OCW_SIZE="1920x1080", LC_ALL="C", OCW_APP=os.path.join(work, "app.sh"), REAL_APP=app,
    )
    with open(env["OCW_APP"], "w") as f:
        f.write(APP_SH)
    os.chmod(env["OCW_APP"], 0o755)
    try:
        serve = open(os.path.join(out, "serve.log"), "w")
        procs.append(subprocess.Popen(
            [os.path.join(bins, "world-builder"), "serve", site, "--bind", f"127.0.0.1:{PORT}"],
            stdout=serve, stderr=serve))
        wait_http(f"http://127.0.0.1:{PORT}/worlds/earth/root.json")
        port = PORT
        if a.mbit:
            line = SlowLine(a.mbit, a.rtt_ms)
            line.start()
            port = SLOW_PORT
            time.sleep(0.5)
        env["OCW_WORLD_CATALOGUE"] = f"http://127.0.0.1:{port}/worlds/catalogue.json"
        cases = a.cases.split(",") if a.cases else list(CASES)
        listed = "http://127.0.0.1:9/join.json"
        if "room" in cases:
            listed = room_server(site, port, work, out, bins, procs)
        for n in range(a.first, a.first + a.runs):
            for case in cases:
                if hasattr(a, "unasked"):
                    for prepare in ("on", "off"):
                        folders(work, port, listed, prepare)
                        before = line.bytes
                        look = ride_lines(case, CARD_S)[:-1]
                        start(env, work, out, f"{case}-{prepare}", CARD_S + 20, look, site)
                        a.unasked.setdefault(case, {})[prepare] = (line.bytes - before) / 1e6
                    continue
                folders(work, port, listed)
                again = ride_lines(case, CARD_S) + [f"{CARD_S + LOOK_S + RIDE_S:.1f}=ride.end"]
                second = CARD_S + LOOK_S + RIDE_S + 9
                # (Test sites built before the blocks' third format hold roads
                # a rider's lean copy cannot match with the server's.)
                env["OCW_DESKTOP_LEAN"] = "0" if case == "room" else "1"
                start(env, work, out, f"{case}-{n}-new", second + LOOK_S + RIDE_S,
                      again + ride_lines(case, second), site)
                start(env, work, out, f"{case}-{n}-kept", CARD_S + LOOK_S + RIDE_S,
                      ride_lines(case, CARD_S), site)
    finally:
        for p in procs:
            p.terminate()
        shutil.rmtree(work, ignore_errors=True)
    collect(out)


def room_server(site, port, work, out, bins, procs):
    http = GAME_PORT + 1
    log = open(os.path.join(out, "room-server.log"), "w")
    procs.append(subprocess.Popen(
        [os.path.join(bins, "ocw-server"), "--listen", f"127.0.0.1:{GAME_PORT}",
         "--webtransport", f"127.0.0.1:{GAME_PORT + 2}", "--join-http", f"127.0.0.1:{http}",
         "--join-upstream", "none", "--voice-public-host", "127.0.0.1",
         "--tls-dir", os.path.join(work, "tls"), "--bots", "3",
         "--trust-root", os.path.join(site, "root.pub.json"),
         "--world", f"{site}/worlds/earth/root.json#{ROOM_AT}",
         "--earth-root-url", f"http://127.0.0.1:{port}/worlds/earth/root.json"],
        stdout=log, stderr=log))
    wait_http(f"http://127.0.0.1:{http}/join.json", b'"webtransport"')
    return f"http://127.0.0.1:{http}/join.json"


def folders(work, port, listed, prepare="on"):
    shutil.rmtree(os.path.join(work, "run"), ignore_errors=True)
    os.makedirs(os.path.join(work, "run", "config"))
    with open(os.path.join(work, "run", "config", "ocw.toml"), "w") as f:
        f.write(f'[settings.net]\npublic_server = "{listed}"\n'
                f'[settings.worlds]\nextra_hosts = "127.0.0.1:{port}"\nprepare = "{prepare}"\n')
    with open(os.path.join(work, "run", "config", "riders.toml"), "w") as f:
        f.write('active = "Bea Climber"\n\n[[rider]]\nname = "Bea Climber"\nweight_kg = 61.0\n'
                'height_cm = 171.0\nbike = "road-aero"\nframe_color = "#1565C0"\n'
                'jersey_color = "#43A047"\nkit = "band"\nskin = 7\nhair = 1\n')


def ride_lines(case, at):
    place = CASES[case]
    if place is None:
        return [f"{at:.1f}=menu rooms", f"{at + LOOK_S:.1f}=room.join main"]
    name, lat, lon, route = place
    # A place's card opened in the list, with this place on it.
    lines = [f"{at - 3:.1f}=menu worlds"]
    lines += [f"{at - 2 + 0.4 * i:.1f}=menu down" for i in range(3)]
    lines += [f"{at - 0.5:.1f}=menu select", f'{at:.1f}=place.card "{name}" {lat} {lon}']
    if route:
        lines.append(f'{at + 1:.1f}=place.route "{route}"')
    return lines + [f"{at + LOOK_S:.1f}=place.ride"]


def start(env, work, out, name, seconds, lines, site):
    r = os.path.join(work, "run")
    env = dict(
        env, OCW_CONFIG_DIR=f"{r}/config", OCW_DATA_DIR=f"{r}/data", OCW_WORLD_CACHE=f"{r}/worlds",
        MESA_SHADER_CACHE_DIR=f"{r}/shaders", OCW_ACTIVITIES_DIR=f"{r}/Activities/OCW",
        APP_HOME=r, MEM_CSV=os.path.join(out, f"{name}.mem.csv"))
    at = [x for line in lines for x in ("--at", line)]
    subprocess.run(
        [".claude/skills/run-ocw/drive.sh", "shot-wayland", os.path.join(out, f"{name}.jpg"),
         f"{seconds:.0f}", "--", "--no-args-file", "--start-room", "--virtual", "--power", "230",
         "--bots", "0", "--record", "true", "--trust-root", os.path.join(site, "root.pub.json"), *at],
        cwd=HERE, env=env, check=True, stdout=subprocess.DEVNULL)
    with open(os.path.join(out, f"{name}.log"), errors="replace") as f:
        if "no material library found" in f.read():
            sys.exit("the app ran without its textures: scripts/fetch-materials.sh first")
    print(name, rides(os.path.join(out, f"{name}.log")), flush=True)


def collect(out):
    """{case: {new|second|kept: [ride, …]}} of a folder's logs."""
    got = {}
    for f in sorted(os.listdir(out)):
        m = re.fullmatch(r"(.+)-(\d+)-(new|kept)\.log", f)
        if not m:
            continue
        for i, r in enumerate(rides(os.path.join(out, f))):
            kind = "second" if i else m[3]
            r["log"] = f
            got.setdefault(m[1], {}).setdefault(kind, []).append(r)
    with open(os.path.join(out, "times.json"), "w") as f:
        json.dump(got, f, indent=1)
    return got


def median(rs, key):
    v = [r[key] for r in rs if key in r]
    return statistics.median(v) if v else None


def report(a):
    sets = [collect(d) for d in ([a.before] if a.before else []) + [a.out]]
    limits = json.load(open(os.path.join(HERE, "tests", "start-room-times.json")))["seen_s"]
    bad = 0
    print("| Ride | Files | Seen after (s) | loaded after (s) | runs |\n|---|---|---|---|---|")
    fmt = lambda x: "–" if x is None else f"{x:.1f}"
    for case in CASES:
        for kind in ("new", "kept", "second"):
            rs = [s.get(case, {}).get(kind, []) for s in sets]
            if not any(rs):
                continue
            seen = [median(r, "seen") for r in rs]
            print(f"| {case} | {kind} | {' -> '.join(map(fmt, seen))} | "
                  f"{' -> '.join(fmt(median(r, 'loaded')) for r in rs)} | {len(rs[-1])} |")
            limit = limits.get(case, {}).get(kind)
            missing = any("seen" not in r for r in rs[-1])
            if a.check and (missing or (limit and (seen[-1] or 1e9) > limit)):
                bad += 1
                print(f"  over the limit of {limit} s" if not missing else "  a ride never showed")
    if bad:
        sys.exit(1)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    s = p.add_subparsers(required=True)
    r = s.add_parser("run")
    r.add_argument("site")
    r.add_argument("out")
    r.add_argument("--app")
    r.add_argument("--runs", type=int, default=3)
    r.add_argument("--first", type=int, default=1, help="the first run's number: another build's runs between")
    r.add_argument("--cases")
    r.add_argument("--mbit", type=float)
    r.add_argument("--rtt-ms", type=float, default=30)
    r.set_defaults(f=run)
    r = s.add_parser("unasked")
    r.add_argument("site")
    r.add_argument("out")
    r.add_argument("--app")
    r.add_argument("--cases")
    r.set_defaults(f=unasked)
    r = s.add_parser("report")
    r.add_argument("out")
    r.add_argument("before", nargs="?")
    r.add_argument("--check", action="store_true")
    r.set_defaults(f=report)
    a = p.parse_args()
    a.f(a)


if __name__ == "__main__":
    main()
