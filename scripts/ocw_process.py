"""Limited Linux sampling for an existing, uninstrumented OCW process."""

import json
import os
from pathlib import Path
import re
import stat
import sys
import time

DESKTOP_LOG = re.compile(r"ocw-desktop-[0-9]{8}-[0-9]{6}(?:_[0-9]{4})?\.log")


def clock_us():
    return time.time_ns() // 1000


def desktop_log(fds):
    """Only OCW's dated log open for writing, including a same-second rollover."""
    for fd in fds:
        try:
            path = fd.readlink()
            if not path.is_absolute() or not DESKTOP_LOG.fullmatch(path.name):
                continue
            info = path.lstat()
            # Linux /proc/PID/fd links reflect the descriptor's access mode.
            if (stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()
                    and fd.lstat().st_mode & stat.S_IWUSR and os.path.samestat(info, fd.stat())):
                return path
        except OSError:
            continue
    return None


class Process:
    """Observe only a same-user OCW binary. Verify the PID's birth on every read."""

    def __init__(self, role, pid):
        if not sys.platform.startswith("linux"):
            raise ValueError(f"{role} {pid} is not armed. Start with --diagnostics DIR")
        self.role = role
        self.pid = pid
        self.proc = Path(f"/proc/{pid}")
        self.birth = None
        self.previous = None
        self.done = False
        self.last = 0
        self.events = None
        self.counters()

    def counters(self):
        if (self.proc.stat().st_uid != os.getuid()
                or (self.proc / "exe").readlink().name.removesuffix(" (deleted)") != "ocw-" + self.role):
            raise ValueError(f"PID {self.pid} is not your ocw-{self.role}")
        # Fields after comm (which can contain spaces) start at field 3.
        fields = (self.proc / "stat").read_text().rsplit(")", 1)[1].split()
        if self.birth is not None and self.birth != fields[19]:
            raise ProcessLookupError("PID reused")
        self.birth = fields[19]
        return (int(fields[11]) + int(fields[12]), int(fields[21]) * os.sysconf("SC_PAGE_SIZE"),
                int(fields[20]), int(fields[17]))

    def native_log(self):
        if self.role == "desktop" and not self.done:
            try:
                self.counters()  # recheck the PID and birth before following a rotation
                return desktop_log((self.proc / "fd").iterdir())
            except (OSError, ValueError):
                pass
        return None

    def stdout_logs(self):
        """Only redirected ordinary files, never terminals, pipes or sockets."""
        files = set()
        for fd in ("1", "2"):
            try:
                path = (self.proc / "fd" / fd).readlink()
                if path.is_absolute() and path.is_file() and path.stat().st_uid == os.getuid():
                    files.add(path)
            except OSError:
                continue
        return sorted(files)

    def start(self, folder, limit_mib):
        folder.mkdir(mode=0o700)
        self.limit = limit_mib << 20
        self.events = (folder / "events.jsonl").open("x", encoding="utf-8")
        self.emit("start", {"schema": 1, "role": self.role, "pid": self.pid,
                            "os": "linux", "process_only": True})

    def emit(self, kind, data):
        print(json.dumps({"at_us": clock_us(), "kind": kind, "data": data}),
              file=self.events, flush=True)

    def sample(self):
        now = time.monotonic()
        if self.done or now - self.last < 1:
            return
        try:
            ticks, rss, virtual, threads = self.counters()
        except (OSError, ValueError):
            self.close("exit")
            return
        cpu = None
        if self.previous is not None:
            cpu = (ticks - self.previous) * 100 / os.sysconf("SC_CLK_TCK") / (now - self.last)
        self.last, self.previous = now, ticks
        data = {"cpu_pct": cpu, "rss_bytes": rss, "virtual_bytes": virtual, "threads": threads}
        try:
            for line in (self.proc / "io").read_text().splitlines():
                key, value = line.split(": ")
                if key in ("read_bytes", "write_bytes"):
                    data[key.replace("write_", "written_")] = int(value)
        except OSError:
            pass
        self.emit("process", data)
        if self.events.tell() >= self.limit:
            self.close("limit")

    def close(self, reason="detached"):
        if self.events and not self.done:
            self.emit("end", {"reason": reason})
            self.events.close()
            self.done = True


class LogTail:
    """Tail a local log with receipt timestamps and a bounded prelude."""

    def __init__(self, path, output, budget, *, next_log=None):
        if not stat.S_ISREG(path.lstat().st_mode):
            raise ValueError(f"Expected a regular log file at {path}")
        self.path = path
        self.next_log = next_log
        self.check_at = time.monotonic() + 1
        self.output = output
        self.budget = budget
        self.skipping = False
        self.file = path.open("rb")
        size = os.fstat(self.file.fileno()).st_size
        if size > 1 << 20:
            self.file.seek(size - (1 << 20))
            self.skipping = True

    def poll(self, final=False):
        if self.budget <= 0:
            return
        try:
            info = self.path.lstat()
            if stat.S_ISREG(info.st_mode):
                if not os.path.samestat(info, os.fstat(self.file.fileno())):
                    self.file.close()
                    self.file = self.path.open("rb")
                    self.skipping = False
                elif info.st_size < self.file.tell():
                    self.file.seek(0)
                    self.skipping = False
        except FileNotFoundError:
            pass
        with self.output.open("ab") as out:
            # Give lease renewal priority over high-volume text.
            for _ in range(512):
                position = self.file.tell()
                raw = self.file.readline(65536)
                if not raw:
                    # The desktop creates a dated file on rollover. Read the
                    # last lines of the old one before following the new name.
                    if self.next_log is not None and (final or time.monotonic() >= self.check_at):
                        self.check_at = time.monotonic() + 1
                        path = self.next_log()
                        if path and path != self.path:
                            new = path.open("rb")
                            self.file.close()
                            self.path, self.file = path, new
                            self.skipping = False
                            continue
                    break
                if self.skipping:
                    self.skipping = not raw.endswith(b"\n")
                    continue
                if not raw.endswith(b"\n"):
                    if len(raw) == 65536:
                        self.skipping = True
                        raw = b"[oversized log line omitted]"
                    elif not final:
                        # The writer might split one message across writes.
                        self.file.seek(position)
                        break
                text = raw.decode("utf-8", "replace")
                if any(word in text.lower() for word in (
                        "token", "bearer ", "password", "authorization", "cookie", "secret",
                        "private key", "code=", "ocw://", "https://", "http://")):
                    text = "[sensitive log line omitted]"
                text = "".join(c if c.isprintable() else " " for c in text[:2048]).strip()
                line = f"{clock_us()} {text}\n".encode()
                self.budget -= len(line)
                if self.budget < 0:
                    out.write(f"{clock_us()} [log import limit reached]\n".encode())
                    break
                out.write(line)

    def close(self):
        self.file.close()
