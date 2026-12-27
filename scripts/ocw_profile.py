#!/usr/bin/env python3
"""Attach local OCW apps to a shared diagnostic timeline (spec 11.4)."""

import argparse
from contextlib import ExitStack
import json
import math
import os
from pathlib import Path
import secrets
import signal
import sys
import time

from ocw_process import LogTail, Process, clock_us
from ocw_report import Report, atomic, combine

ROLES = ("desktop", "server")
LEASE_SECONDS = 5


def private(root):
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    info = root.lstat()
    if root.is_symlink() or (os.name == "posix" and
                            (info.st_uid != os.getuid() or info.st_mode & 0o077)):
        raise ValueError(f"Choose your own private directory (mode 0700) for {root}")


def fresh(path):
    try:
        return abs(time.time() - path.stat().st_mtime) < LEASE_SECONDS
    except FileNotFoundError:
        return False


def discover(root):
    for role in ROLES:
        for path in sorted(root.glob(f"{role}-*-*.json")):
            try:
                if (not fresh(path) or path.is_symlink() or not path.is_file()
                        or path.stat().st_size > 1024):
                    continue
                info = json.loads(path.read_bytes())
                pid, started = int(info["pid"]), int(info["started_us"])
                if (info["schema"] == 1 and info["role"] == role
                        and path.name == f"{role}-{pid}-{started}.json"):
                    yield role, pid, started, path
            except (OSError, ValueError, KeyError, TypeError):
                continue


class Lease:
    def __init__(self, path, session, started, args):
        self.endpoint = path
        self.path = path.with_suffix(".attach")
        self.request = dict(session=session, started_us=started, frame_ms=args.frame_ms,
                            logs=args.logs, limit_mib=args.limit_mib)
        if self.path.exists() and not fresh(self.path):
            self.path.unlink()
        try:
            with self.path.open("x", encoding="ascii") as f:
                json.dump(self.request, f)
        except FileExistsError as e:
            raise ValueError(f"{path.stem} already has a recorder") from e

    def owns(self):
        try:
            return (self.path.is_file() and not self.path.is_symlink()
                    and self.path.stat().st_size <= 1024
                    and json.loads(self.path.read_bytes()) == self.request)
        except (OSError, ValueError):
            return False

    def renew(self):
        if not self.owns() or not fresh(self.endpoint):
            return False
        os.utime(self.path, None)
        return True

    def close(self):
        if self.owns():
            self.path.unlink(missing_ok=True)


def select(args):
    targets = {}
    endpoints = list(discover(args.root))
    explicit = any(getattr(args, role) is not None for role in ROLES)
    for role in ROLES:
        pid = getattr(args, role)
        if pid is None and explicit:
            continue
        options = [e for e in endpoints if e[0] == role and (pid is None or pid == e[1])]
        if len(options) > 1:
            raise ValueError(f"Multiple {role} processes. Specify --{role} PID")
        if options:
            targets[role] = options[0]
        elif pid is not None:
            targets[role] = Process(role, pid)
    if not targets:
        raise ValueError("No armed apps found. Start with --diagnostics DIR or specify a Linux PID")
    if args.frame_ms and not isinstance(targets.get("desktop"), tuple):
        raise ValueError("Frames require an ocw-desktop started with --diagnostics DIR")
    for role in ROLES:
        if getattr(args, f"{role}_log") and (role not in targets or not args.logs):
            raise ValueError(f"--{role}-log requires --logs and the {role} process")
    return targets


def attach(args, folder, targets, stack):
    leases, processes, logs = [], [], []
    for role, target in targets.items():
        paths = getattr(args, f"{role}_log")
        next_log = None
        if isinstance(target, Process):
            print(f"{role} {target.pid} was started without diagnostics. Sampling process only.",
                  file=sys.stderr)
            target.start(folder / role, args.limit_mib)
            stack.callback(target.close)
            processes.append(target)
            if args.logs and not paths:
                if path := target.native_log():
                    paths = [path]
                    next_log = target.native_log
                else:
                    paths = target.stdout_logs()
                if not paths:
                    print(f"No {role} log found. Use --{role}-log FILE.", file=sys.stderr)
        else:
            _, _, started, path = target
            lease = Lease(path, folder.name, started, args)
            stack.callback(lease.close)
            leases.append(lease)
        for i, path in enumerate(paths):
            tail = LogTail(path, folder / f"{role}-{i}.log", (args.limit_mib << 20) // len(paths),
                           next_log=next_log)
            stack.callback(tail.close)
            logs.append(tail)
    return leases, processes, logs


def record(args):
    private(args.root)
    targets = select(args)
    folder = args.root / secrets.token_hex(12)
    folder.mkdir(mode=0o700)
    manifest = {
        "schema": 1, "start_us": clock_us(), "roles": list(targets),
        "logs": args.logs, "frame_ms": args.frame_ms, "limit_mib": args.limit_mib,
    }
    atomic(folder / "manifest.json", json.dumps(manifest))
    report = Report(folder)
    print(f"Recording in {folder.resolve()}", flush=True)
    stop = False

    def interrupt(*_):
        nonlocal stop
        stop = True

    reason = "interrupted"
    failed = False
    try:
        with ExitStack() as stack:
            for sig in (signal.SIGINT, signal.SIGTERM):
                stack.callback(signal.signal, sig, signal.signal(sig, interrupt))
            leases, processes, logs = attach(args, folder, targets, stack)
            waiting = time.monotonic()
            next_refresh = waiting
            start = None
            while not stop:
                now = time.monotonic()
                for proc in processes:
                    proc.sample()
                for tail in logs:
                    tail.poll()
                report.poll(live=True)
                if report.ends:
                    reason = "application stopped"
                    break
                if any(not lease.renew() for lease in leases):
                    report.poll()
                    if report.ends:
                        reason = "application stopped"
                        break
                    raise ValueError("Lost an app or its lease. Keeping the partial recording")
                if start is None:
                    if report.started == set(targets):
                        start = now
                        print("Attached to " + " and ".join(targets) + ". Ctrl-C to finish.", flush=True)
                    elif now - waiting > LEASE_SECONDS:
                        missing = ", ".join(sorted(set(targets) - report.started))
                        raise ValueError(f"No response from {missing}. Check the app log")
                elif args.duration and now - start >= args.duration:
                    reason = "duration"
                    break
                if start is not None and now >= next_refresh:
                    report.save(live=True)
                    print(report.status(), flush=True)
                    next_refresh = now + 1
                time.sleep(0.2)
            for tail in logs:
                tail.poll(final=True)
    except (OSError, ValueError, KeyboardInterrupt):
        reason = "partial"
        failed = True
        raise
    finally:
        # The worker flushes its bounded queue after lease removal.
        deadline = time.monotonic() + 3
        while True:
            report.poll()
            if report.started == set(report.ends) or time.monotonic() >= deadline:
                break
            time.sleep(0.1)
        if set(report.ends) != set(targets) or {"expired", "error"}.intersection(report.ends.values()):
            failed = True
        manifest.update(end_us=clock_us(), reason=reason, incomplete=failed)
        atomic(folder / "manifest.json", json.dumps(manifest))
        report.manifest = manifest
        report.save()
        print(report.status())
        print(f"Open {(folder / 'report.html').resolve().as_uri()}")
    if failed:
        raise ValueError("Incomplete recording. Inspect the remaining data with the report command")
    if "limit" in report.ends.values():
        print("Reached a recording size limit.", file=sys.stderr)
    if args.frame_ms and not report.images:
        print("No images arrived. Check the desktop window and allow time for GPU readback.",
              file=sys.stderr)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    listing = commands.add_parser("list", help="list armed apps in the diagnostics directory")
    listing.add_argument("root", type=Path)
    capture = commands.add_parser("record", help="attach to all armed apps or just the named PIDs")
    capture.add_argument("root", type=Path, help="private directory passed to --diagnostics")
    for role in ROLES:
        capture.add_argument("--" + role, type=int, metavar="PID", help=f"attach this ocw-{role}")
        capture.add_argument("--" + role + "-log", type=Path, action="append", default=[],
                             metavar="FILE", help="also tail this local log (requires --logs)")
    capture.add_argument("--duration", type=float, default=0, metavar="SECONDS",
                         help="default runs until an app exits or Ctrl-C")
    capture.add_argument("--logs", action="store_true", help="include sensitive application log text")
    capture.add_argument("--frame-ms", type=int, default=0, help="capture OCW every 250–60000 ms (off)")
    capture.add_argument("--limit-mib", type=int, default=256, help="per app, default 256 MiB")
    view = commands.add_parser("report", help="summarize or rebuild the offline report")
    view.add_argument("session", type=Path)
    view.add_argument("--json", action="store_true", help="print the summary as JSON")
    inspect = commands.add_parser("inspect", help="print metrics and the latest image path as JSON")
    inspect.add_argument("session", type=Path)
    inspect.add_argument("--at", type=float, metavar="SECONDS", help="time in recording (default latest)")
    inspect.add_argument("--log-lines", type=int, default=0, metavar="N",
                         help="include the previous N log and control lines (0–4000)")
    merge = commands.add_parser("combine", help="align copies of two machines' recordings offline")
    for name in (*ROLES, "output"):
        merge.add_argument(name, type=Path)
    merge.add_argument("--server-offset-ms", type=int, default=0,
                       help="milliseconds to add to server timestamps")
    args = parser.parse_args()
    if args.command == "list":
        private(args.root)
        for role, pid, _, path in discover(args.root):
            print(role, pid, "attached" if fresh(path.with_suffix(".attach")) else "ready")
    elif args.command == "record":
        if not (0 <= args.duration and math.isfinite(args.duration)):
            parser.error("--duration must be finite and nonnegative")
        if args.frame_ms and not 250 <= args.frame_ms <= 60000:
            parser.error("--frame-ms must be 0 (off) or 250–60000")
        if not 1 <= args.limit_mib <= 16384:
            parser.error("--limit-mib must be 1–16384")
        record(args)
    elif args.command == "inspect":
        if args.at is not None and (args.at < 0 or not math.isfinite(args.at * 1000)):
            parser.error("--at must be finite and nonnegative")
        if not 0 <= args.log_lines <= 4000:
            parser.error("--log-lines must be 0–4000")
        at = math.inf if args.at is None else round(args.at * 1000)
        report = Report(args.session, inspect_at_ms=at)
        report.poll()
        print(json.dumps(report.inspect(args.log_lines), indent=2))
    elif args.command == "report":
        report = Report(args.session)
        report.poll()
        report.save()
        if args.json:
            print(json.dumps(report.summary(), indent=2))
        else:
            print(report.status())
            print((args.session / "report.html").resolve().as_uri())
    elif args.command == "combine":
        combine(args.desktop, args.server, args.output, args.server_offset_ms)
        print((args.output / "report.html").resolve().as_uri())


if __name__ == "__main__":
    os.umask(0o077)
    try:
        main()
    except (OSError, ValueError) as e:
        sys.exit(f"ocw-profile: {e}")
