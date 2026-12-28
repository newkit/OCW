"""Loopback smoke test. Run in a window or under Xvfb / headless Weston."""

import argparse
from contextlib import ExitStack
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time

from ocw_profile import discover
from shot_check import decode_gray, image_size


def until(read, processes, timeout=30):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if result := read():
            return result
        for proc in processes:
            if proc.poll() is not None:
                raise RuntimeError(f"{proc.args[0]} exited early ({proc.returncode})")
        time.sleep(.2)
    raise RuntimeError(f"Timed out after {timeout} seconds")


def stop(proc):
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


def video_check(out, processes):
    match = until(lambda: re.search(r"Monitor at http://127\.0\.0\.1:(\d+)/",
                                    (out / "recorder.log").read_text()), processes)
    http = HTTPConnection("127.0.0.1", int(match[1]), timeout=180)
    try:
        http.request("GET", "/video.mjpg")
        with http.getresponse() as stream:
            assert stream.status == 200 and stream.getheader("Content-Type").startswith("multipart/")
            numbers = []
            for _ in range(2):
                assert stream.readline().startswith(b"--ocw-video-frame")
                headers = {}
                while (line := stream.readline().strip()):
                    key, value = line.split(b": ", 1)
                    headers[key] = value
                numbers.append(int(headers[b"X-OCW-Frame"]))
                jpg = stream.read(int(headers[b"Content-Length"]))
                assert max(image_size(jpg)) == 320 and stream.readline() == b"\r\n"
            assert numbers[0] < numbers[1]
    finally:
        http.close()
    return int(match[1])


def keep(out, video):
    """The pictures (never the logs) to test-output/, as drive.sh archives them."""
    if os.environ.get("OCW_TEST_OUTPUT") == "off":
        return
    top = Path(__file__).resolve().parent.parent
    root = Path(os.environ.get("OCW_TEST_OUTPUT") or top / "test-output")
    day, clock = time.strftime("%Y-%m-%d"), time.strftime("%H:%M:%S")
    sha = subprocess.run(["git", "rev-parse", "--short=8", "HEAD"], cwd=top, capture_output=True,
                         text=True).stdout.strip() or "nogit"
    mode = "monitor-live" if video else "profile-live"
    stem = f"{clock.replace(':', '')}-{sha}-{mode}"
    (root / day).mkdir(parents=True, exist_ok=True)
    saved = []
    frames = sorted(out.glob("diagnostics/*/desktop/frames/*.jpg"), key=lambda p: int(p.name.split("-")[0]))
    # Four spread over the recording, the last one among them.
    some = [frames[(i + 1) * len(frames) // 4 - 1] for i in range(4)] if len(frames) >= 4 else frames
    for i, path in enumerate([*some, *out.glob("end.jpg")]):
        name = f"{stem}-{path.name if path.name == 'end.jpg' else f'frame{i + 1}.jpg'}"
        shutil.copyfile(path, root / day / name)
        saved.append(name)
    if video and shutil.which("ffmpeg"):
        name = stem + ".mp4"
        made = subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-f", "image2pipe", "-framerate", "12",
                               "-c:v", "mjpeg", "-i", "-", "-pix_fmt", "yuv420p", "-movflags", "+faststart",
                               root / day / name], input=b"".join(p.read_bytes() for p in frames))
        if made.returncode == 0:
            saved.append(name)
    index = root / "index.md"
    if not index.exists():
        index.write_text("# OCW test output\n\n| Date | Time | Commit | Mode | Window system | App arguments | Files |\n"
                         "|---|---|---|---|---|---|---|\n")
    with index.open("a") as f:
        links = " ".join(f"[{n[len(stem) + 1:]}]({day}/{n})" for n in saved)
        f.write(f"| {day} | {clock} | {sha} | {mode} | x11 | the app as the diagnostics recorder saw it | {links} |\n")
    print(f"Pictures in {root / day}/{stem}*", flush=True)


def run(args, out, stack):
    root = out / "diagnostics"
    root.mkdir(mode=0o700)
    env = dict(os.environ, OCW_HOME=str(out / "home"), OCW_AUDIO="off", OCW_ACCOUNT_SERVER="off",
               OCW_CONFIG_DIR=str(out / "config"), OCW_DATA_DIR=str(out / "data"),
               OCW_STEERING_LOG_DIR=str(out / "data/logs"),
               OCW_ACTIVITIES_DIR=str(out / "activities"), PULSE_SERVER="unix:/nonexistent/ocw-no-audio",
               PIPEWIRE_REMOTE="ocw-no-audio", RUST_LOG="info,wgpu=warn,naga=warn",
               NO_COLOR="1")  # the logs are searched for "addr=…"
    for folder in ("home", "config", "data", "activities"):
        (out / folder).mkdir()
    # The simulated strap and a virtual trainer. No real sensor or sign-in.
    (out / "config/devices.toml").write_text(
        'heart_rate = "sim/dev_00_00_00_00_01_01"\n\n[[device]]\n'
        'id = "sim/dev_00_00_00_00_01_01"\nname = "Simulated strap"\nkind = "hr"\n')
    processes = []

    def start(name, cmd):
        log = stack.enter_context((out / (name + ".log")).open("wb"))
        proc = subprocess.Popen(cmd, stdout=log, stderr=subprocess.STDOUT, env=env)
        processes.append(proc)
        stack.callback(stop, proc)
        return proc

    server = start("server", [args.server, "--diagnostics", root, "--test-route", "loop",
                              "--listen", "127.0.0.1:0", "--bots", "2", "--voice", "off"])
    match = until(lambda: re.search(r"addr=127\.0\.0\.1:(\d+)", (out / "server.log").read_text()),
                  processes)
    vr = ["--vr-sim", "--vr-sim-eye", "384x384"] if args.vr_sim else []
    desktop = start("desktop", [args.desktop, "--diagnostics", root, "--no-args-file", "--no-audio",
                                "--no-ant", "--ble-sim", "Simulated strap:-58:77",
                                "--name", "Ada Rider", "--real-weather", "false", "--route", "loop",
                                "--random-start", "false", "--record", "false", "--account-server", "off",
                                "--server", "127.0.0.1:" + match[1], "--insecure-dev",
                                "--window", "960x540", *vr, "--cmd", "quality low", "--cmd", "time noon",
                                "--screenshot", out / "end.jpg", "--screenshot-delay", str(args.seconds)])
    until(lambda: len(list(discover(root))) == 2, processes, 60)
    # Verify late attach. No recording should be created by merely arming.
    until(lambda: "client connected" in (out / "server.log").read_text(), processes, 180)
    assert not list(root.glob("*/manifest.json"))
    mode = "monitor" if args.video else "record"
    capture = ["--video-fps", "12", "--video-size", "320", "--port", "0"] if args.video else ["--frame-ms", "1000"]
    recorder = start("recorder", [sys.executable, "-u", Path(__file__).with_name("ocw_profile.py"),
                                  mode, root, "--desktop", str(desktop.pid), "--server",
                                  str(server.pid), *capture, "--logs", "--limit-mib", "96"])
    if args.video:
        port = video_check(out, processes)
    assert desktop.wait(timeout=420) == 0
    if args.video:
        until(lambda: "Open file:" in (out / "recorder.log").read_text(), [recorder], 15)

        def replay():
            conn = HTTPConnection("127.0.0.1", port, timeout=5)
            try:
                conn.request("GET", "/snapshot.json")
                return not json.loads(conn.getresponse().read())["live"]
            finally:
                conn.close()
        until(replay, [recorder], 10)
        stop(recorder)
    else:
        assert recorder.wait(timeout=15) == 0
    final = (out / "end.jpg").read_bytes()
    assert final.startswith(b"\xff\xd8")
    assert "Failed to send screenshot" not in (out / "desktop.log").read_text()
    session, = root.glob("*/manifest.json")
    folder = session.parent
    print(folder / "report.html")
    summary = json.loads((folder / "summary.json").read_bytes())
    print(summary["counts"])
    assert not summary["incomplete"]
    assert summary["ends"] == {"desktop": "exit", "server": "detached"}
    for role in ("desktop", "server"):
        counts = summary["counts"][role]
        assert counts["logs"] and counts["process"] >= 2 and counts["network"]
        assert summary["metrics"][role + ".rss_mib"]["max"] > 0
        assert summary["metrics"][role + ".cpu_pct"]["n"]
        assert summary["metrics"][role + ".peers"]["max"] == 1
        assert summary["metrics"][role + ".dropped"]["max"] == 0
    assert summary["counts"]["server"]["tick"] >= 50
    if sys.platform.startswith("linux"):
        # The recorder must not replace the ordinary desktop log layer.
        native, = (out / "data/logs").glob("ocw-desktop-*.log")
        for log in (native, out / "desktop.log", folder / "desktop/app.log"):
            assert log.read_text().count("log file: ") == 1, log
    assert summary["info"]["simulation"]["tick_hz"] > 0
    assert summary["metrics"]["server.total_ms"]["max"] >= summary["metrics"]["server.work_ms"]["max"]
    if args.video:
        for line in (folder / "server/events.jsonl").read_text().splitlines():
            event = json.loads(line)
            if event["kind"] == "tick":
                tick = event["data"]
                assert tick["feed_tiles_us"] + tick["session_step_us"] <= tick["main_sim_us"]
    for kind in ("input", "action", "renderer", "devices", "frame", "image"):
        assert summary["counts"]["desktop"][kind] > 0, kind
    assert summary["metrics"]["desktop.ble_samples"]["max"] > 0
    assert summary["metrics"]["desktop.main_ms"]["max"] > 0
    assert "desktop.light_kib" in summary["metrics"]
    events = (folder / "desktop/events.jsonl").read_text()
    assert "Simulated strap" not in events and "sim/dev_" not in events
    pictures = list((folder / "desktop/frames").glob("*.jpg"))
    assert len(pictures) == summary["counts"]["desktop"]["image"] >= 2
    expected_size = (384, 384) if args.vr_sim else tuple(summary["info"]["renderer"]["size_px"])
    assert expected_size == image_size(final)
    if args.video:
        assert summary["video_fps"] == 12 and summary["video_size"] == 320
        assert summary["video_bytes"] == sum(p.stat().st_size for p in pictures)
        assert summary["metrics"]["desktop.encode_ms"]["n"] == len(pictures)
        assert summary["metrics"]["desktop.stage_update (game systems)_ms"]["max"] > 0
        expected_size = (320, 320) if args.vr_sim else (320, 180)
    for path in pictures:
        jpeg = path.read_bytes()
        assert jpeg.startswith(b"\xff\xd8") and image_size(jpeg) == expected_size
        assert jpeg.endswith(b"\xff\xd9")
    assert not list(root.glob("*.attach"))
    assert server.poll() is None
    tool = [sys.executable, Path(__file__).with_name("ocw_profile.py")]
    subprocess.run([*tool, "report", folder], check=True)
    cursor = json.loads(subprocess.check_output([*tool, "inspect", folder]))
    assert Path(cursor["image"]["path"]) in pictures
    assert cursor["image"]["source"] == ("left_eye" if args.vr_sim else "window")
    assert cursor["samples"]["desktop"]["frame"]["data"]["frame"] >= cursor["image"]["frame"]
    assert cursor["samples"]["server"]["tick"]["data"]["budget_us"] > 0
    assert cursor["at_ms"] == summary["elapsed_ms"]
    # Early frames can legitimately be black while shaders compile. Verify
    # the last recorded scene has content, including for the offscreen eye.
    decoded = decode_gray(Path(cursor["image"]["path"]).read_bytes())
    assert decoded is not None, "Install ffmpeg or Pillow for the image check"
    pixels = decoded[2]
    assert max(pixels) - min(pixels) > 24, "No visible scene in the last recorded image"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    binaries = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "debug"
    parser.add_argument("--out", type=Path)
    parser.add_argument("--desktop", type=Path, default=binaries / "ocw-desktop")
    parser.add_argument("--server", type=Path, default=binaries / "ocw-server")
    parser.add_argument("--seconds", type=int, default=20)
    parser.add_argument("--vr-sim", action="store_true", help="capture the simulated left eye")
    parser.add_argument("--video", action="store_true", help="test the HTTP monitor and continuous video")
    options = parser.parse_args()
    output = Path(tempfile.mkdtemp(prefix="ocw-profile-", dir=options.out)).resolve()
    print(f"Test output in {output}", flush=True)
    with ExitStack() as cleanup:
        run(options, output, cleanup)
    keep(output, options.video)
