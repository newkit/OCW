"""Attribute Linux gperftools CPU samples offline using an explicit OCW binary.

Only the binary supplied at the command line goes to binutils. The memory
map at the end of a capture describes addresses, never files to open.
"""

from bisect import bisect_right
from collections import Counter
from functools import lru_cache
import os
from pathlib import Path
import struct
import subprocess


def symbols(binary):
    """Match file offsets to the unstripped executable's demangled functions."""
    def run(*cmd):
        return subprocess.check_output(
            [*cmd, str(binary.absolute())], text=True, errors="replace",
            env={**os.environ, "LC_ALL": "C"})

    # A PIE's executable segment need not have p_vaddr == p_offset.
    loads = []
    try:
        for line in run("readelf", "-Wl").splitlines():
            fields = line.split()
            if fields[:1] == ["LOAD"] and "E" in "".join(fields[6:-1]):
                off, addr, size = (int(fields[i], 16) for i in (1, 2, 4))
                loads.append((addr, addr + size, off - addr))
        functions = []
        for line in run("nm", "-nS", "--defined-only", "--demangle=rust").splitlines():
            fields = line.split(maxsplit=3)
            if len(fields) != 4 or fields[2] not in ("t", "T", "W", "w"):
                continue
            start, size = int(fields[0], 16), int(fields[1], 16)
            for low, high, delta in loads:
                if low <= start < high and size:
                    functions.append((start + delta, size, fields[3]))
                    break
    except subprocess.CalledProcessError as e:
        raise ValueError(f"{e.cmd[0]} could not read {binary.name}") from e
    if not functions:
        raise ValueError("Use the original unstripped Linux executable with GNU binutils")
    functions.sort()

    def lookup(offset):
        i = bisect_right(functions, (offset + 1,)) - 1
        if i >= 0:
            start, size, name = functions[i]
            if offset < start + size:
                return name
        return None

    return lookup


def read_profile(data):
    """Linux little-endian 64-bit legacy CPU profile with its own address map."""
    if len(data) < 40 or struct.unpack_from("<3Q", data) != (0, 3, 0):
        raise ValueError("Expected a 64-bit little-endian gperftools CPU profile")
    pos = 40
    stacks = []
    while True:
        if pos + 16 > len(data):
            raise ValueError("Missing CPU profile trailer")
        count, depth = struct.unpack_from("<QQ", data, pos)
        pos += 16
        if not 1 <= depth <= 1024 or pos + depth * 8 > len(data):
            raise ValueError("Invalid or truncated CPU stack")
        stack = struct.unpack_from(f"<{depth}Q", data, pos)
        pos += depth * 8
        if not count:
            if stack != (0,):
                raise ValueError("Invalid CPU profile trailer")
            break
        stacks.append((count, stack))
    if not stacks:
        raise ValueError("CPU profile has no samples")
    maps = []
    for line in data[pos:].decode(errors="replace").splitlines():
        bits = line.split(maxsplit=5)
        if len(bits) >= 5 and "x" in bits[1]:
            low, high = (int(x, 16) for x in bits[0].split("-"))
            name = Path(bits[5].removesuffix(" (deleted)")).name if len(bits) > 5 else "anonymous"
            maps.append((low, high, int(bits[2], 16), name))
    return stacks, sorted(maps)


def summarize(data, binary_name, lookup, patterns, limit):
    stacks, maps = read_profile(data)
    if not any(row[3] == binary_name for row in maps):
        raise ValueError(f"No executable mapping for {binary_name} in CPU profile")

    @lru_cache(maxsize=65536)
    def frame(pc):
        i = bisect_right(maps, (pc + 1,)) - 1
        if i >= 0:
            low, high, offset, name = maps[i]
            if pc < high:
                if name == binary_name:
                    return lookup(pc - low + offset) or "[unresolved]"
                return f"[{name}]"
        return "[unmapped]"

    total = 0
    leaf, inclusive, matches = Counter(), Counter(), Counter()
    for count, stack in stacks:
        total += count
        leaf[frame(stack[0])] += count
        names = {frame(pc) for pc in stack}
        for name in names:
            inclusive[name] += count
        for pattern in patterns:
            if any(pattern in name for name in names):
                matches[pattern] += count

    def rows(counts):
        return [{"name": name, "samples": n, "percent": round(n * 100 / total, 2)}
                for name, n in sorted(counts.items(), key=lambda p: (-p[1], p[0]))[:limit]]

    return {"samples": total, "leaf": rows(leaf), "inclusive": rows(inclusive),
            "matches": {s: {"samples": matches[s], "percent": round(matches[s] * 100 / total, 2)}
                        for s in patterns}}


def reports(binary, paths, patterns, limit):
    if not 1 <= limit <= 500:
        raise ValueError("Choose a top count between 1 and 500")
    lookup = symbols(binary)
    unique = tuple(dict.fromkeys(patterns))
    return [{"source": path.name, **summarize(path.read_bytes(), binary.name, lookup,
                                              unique, limit)} for path in paths]
