"""Optional Linux per-process GPU samples from the desktop's DRM descriptors.

See https://docs.kernel.org/gpu/drm-usage-stats.html. The machine may have
other GPU users. Never attribute whole-device counters to OCW or infer zero
load when a driver doesn't expose this interface.
"""

from collections import Counter
import json
import re
import sys
import time

from ocw_process import Process, clock_us

NAME = re.compile(r"[A-Za-z0-9._-]{1,48}")
NODE = re.compile(r"/dev/dri/(?:card|renderD)[0-9]+")
PART = re.compile(r"drm-(engine-capacity|engine|total-cycles|cycles|memory|resident)-([A-Za-z0-9._-]{1,48})")
UNITS = {"": 1, "KiB": 1024, "MiB": 1 << 20}


def client(info):
    """Return a device and client key for deduplication, and numeric fields only."""
    fields = {}
    for line in info.splitlines():
        key, sep, value = line.partition(":")
        if sep:
            fields[key] = value.strip()
    driver = fields.get("drm-driver", "")
    number = fields.get("drm-client-id", "")
    if not NAME.fullmatch(driver) or not re.fullmatch(r"[0-9]{1,20}", number):
        return None
    data = {}
    for name, value in fields.items():
        part = PART.fullmatch(name)
        if not part:
            continue
        kind, region = part.groups()
        match = re.fullmatch(r"([0-9]{1,20})(?:\s+([A-Za-z]+))?", value)
        if not match:
            continue
        n, unit = int(match[1]), match[2] or ""
        if kind in ("memory", "resident") and unit in UNITS:
            data[kind, region] = n * UNITS[unit]
        elif unit == ("ns" if kind == "engine" else ""):
            data[kind, region] = n
    return (driver, fields.get("drm-pdev", ""), number), data


class Counters:
    def __init__(self):
        self.devices = {}
        self.previous = {}

    def sample(self, infos, now_ns):
        engines, memory = Counter(), Counter()
        current = {}
        # A duplicated descriptor belongs to the same DRM client.
        clients = dict(c for info in infos if (c := client(info)) is not None)
        for key, fields in clients.items():
            device = key[:2]
            label = self.devices.setdefault(device, f"{key[0]} {len(self.devices) + 1}")
            for (kind, name), value in fields.items():
                metric = f"{label} {name}"
                if kind == "resident" or (kind == "memory" and ("resident", name) not in fields):
                    memory[metric] += value
                if kind == "engine":
                    total = now_ns
                elif kind == "cycles" and ("engine", name) not in fields:
                    total = fields.get(("total-cycles", name))
                else:
                    continue
                capacity = fields.get(("engine-capacity", name), 1)
                if total is None or capacity == 0:
                    continue
                index = key, kind, name, capacity
                prior = self.previous.get(index)
                current[index] = value, total
                if prior is None:
                    continue
                busy, past = prior
                if value < busy or total <= past:
                    # Drivers may report a temporary backwards jump.
                    current[index] = prior
                    continue
                engines[metric] += (value - busy) * 100 / ((total - past) * capacity)
        self.previous = current
        return {"busy_pct": {k: round(v, 3) for k, v in engines.items()},
                "resident_bytes": dict(memory)}


def descriptors(proc):
    for fd in (proc / "fd").iterdir():
        try:
            if NODE.fullmatch(str(fd.readlink())):
                with (proc / "fdinfo" / fd.name).open("rb") as f:
                    yield f.read(65536).decode("ascii", "replace")
        except OSError:
            continue  # Closed during sampling, or the driver denied access.


class GpuSamples:
    """One optional stream alongside the game worker's events."""

    def __init__(self, pid, folder, limit_mib):
        if not sys.platform.startswith("linux"):
            raise ValueError("--gpu-counters requires Linux")
        self.desktop = Process("desktop", pid)
        self.counters = Counters()
        self.output = (folder / "desktop-gpu.jsonl").open("x", encoding="ascii")
        self.limit = min(16, limit_mib) << 20
        self.last = None

    def sample(self):
        now = time.monotonic_ns()
        if self.output.closed or (self.last is not None and now - self.last < 1_000_000_000):
            return
        self.last = now
        try:
            self.desktop.counters()  # Same owner, binary name and process birth.
            data = self.counters.sample(descriptors(self.desktop.proc), now)
        except (OSError, ValueError):
            self.close()
            return
        if data["busy_pct"] or data["resident_bytes"]:
            row = {"at_us": clock_us(), "kind": "gpu_process", "data": data}
            print(json.dumps(row), file=self.output, flush=True)
            if self.output.tell() >= self.limit:
                print("Reached the GPU counter recording limit.", file=sys.stderr)
                self.close()

    def close(self):
        self.output.close()
