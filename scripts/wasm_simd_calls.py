#!/usr/bin/env python3
"""Keeps Safari from drawing half a rider: no small SIMD function in a
browser module (spec 14 Phase 10, 10G *Safari and small SIMD functions*).

    python3 scripts/wasm_simd_calls.py MODULE.wasm            pad them, in place
    python3 scripts/wasm_simd_calls.py MODULE.wasm --check    only look, exit 1 if there is one

**The fault it works around.** WebKit's optimising wasm compiler (OMG)
copies small functions into the functions that call them. When the copied
function uses SIMD and the caller does not, the caller is still compiled as
one without SIMD, and values of 128 bits are then not kept whole across its
calls (WebKit bug 316918, "Procedure::usesSIMD() not set when OMG inlines a
SIMD callee into a non-SIMD root"; in WebKit's main since 2026-08-26). The
code is right for the first thousand calls or so and wrong for good once
it is optimised: in the workshop's dressing room `update_frusta` (Bevy: what
a camera sees) lost half of a vector across a call of `cosf`, and the
rider's head, arms and legs and the floor counted as out of the picture.

**What it does.** WebKit copies only functions of at most 500 bytes (200 in
Safari 26.3 and older). Every small SIMD function that one without SIMD
calls, or that can be called through a table, gets a tail that is never
run – `return` and `nop`s before its last `end` – and is then too big.
Nothing else of the module changes, and the tail costs next to nothing
compressed. Run it after wasm-opt, which
would remove the tail.
"""

import argparse
import os
import sys

# WebKit's `wasmInliningMaximumWasmCalleeSize` (its OptionsList.h).
INLINE_MAX = 500
# What a padded function's body measures (a margin for how it is counted).
PADDED = 504

CUSTOM, IMPORT, FUNCTION, ELEMENT, CODE = 0, 2, 3, 9, 10
END, RETURN, NOP, SIMD = 0x0B, 0x0F, 0x01, 0xFD


class Unknown(ValueError):
    """An instruction this decoder does not know."""


def leb(b, i):
    """A varuint32 (indices, counts, section lengths and subopcodes)."""
    r = s = 0
    while True:
        x = b[i]
        i += 1
        if s == 28 and x > 15:
            raise ValueError("number too large for a WebAssembly index")
        r |= (x & 0x7F) << s
        s += 7
        if x < 0x80:
            return r, i


def to_leb(n):
    out = bytearray()
    while True:
        x = n & 0x7F
        n >>= 7
        out.append(x | (0x80 if n else 0))
        if not n:
            return bytes(out)


def _skip(b, i, n=1):
    """Past `n` LEB128 numbers."""
    for _ in range(n):
        while b[i] & 0x80:
            i += 1
        i += 1
    return i


def _memarg(b, i):
    align, i = leb(b, i)
    # Bit 6: a memory index follows (multi-memory).
    return _skip(b, i, 2 if align & 0x40 else 1)


def _valtype(b, i):
    """The one-byte value types our builds emit. Typed references have
    another immediate, so blindly skipping a byte can hide a call."""
    if b[i] not in (0x7F, 0x7E, 0x7D, 0x7C, 0x7B, 0x70, 0x6F):
        raise Unknown(f"value type {b[i]:#x}")
    return i + 1


def _type_or_index(b, i):
    # A non-negative signed LEB128 index, an empty block (0x40) or a type.
    return _valtype(b, i) if 0x40 < b[i] < 0x80 else _skip(b, i)


# Instructions followed by this many LEB128 numbers (0x00 – 0xD2).
_NUMBERS = {op: 0 for op in (0x00, 0x01, 0x05, 0x0B, 0x0F, 0x1A, 0x1B, 0xD1)}
_NUMBERS |= {op: 1 for op in (0x02, 0x03, 0x04, 0x0C, 0x0D, 0x10, 0x12, 0x3F, 0x40, 0x41, 0x42, 0xD0, 0xD2)}
_NUMBERS |= {op: 1 for op in range(0x20, 0x27)}
_NUMBERS |= {op: 2 for op in (0x11, 0x13)}
_NUMBERS |= {op: 0 for op in range(0x45, 0xC5)}
# The same after the prefix 0xFC (saturating conversions, bulk memory).
_BULK = {op: 0 for op in range(0, 8)} | {8: 2, 9: 1, 10: 2, 11: 1, 12: 2, 13: 1, 14: 2, 15: 1, 16: 1, 17: 1}
# SIMD and Relaxed SIMD. A new opcode can have immediates that resemble a
# call or another instruction. As with 0xFC, stop until we know its layout.
_SIMD = set(range(0x114)) - {
    0x9A, 0xA2, 0xA5, 0xA6, 0xAF, 0xB0, 0xB2, 0xB3, 0xB4, 0xBB,
    0xC2, 0xC5, 0xC6, 0xCF, 0xD0, 0xD2, 0xD3, 0xD4, 0xE2, 0xEE,
}


def scan(body):
    """What a function's body (its locals and code) does: whether it has a
    SIMD instruction, the functions it calls and those it takes a
    reference of (`ref.func`)."""
    simd, calls, refs = False, set(), set()
    groups, i = leb(body, 0)
    for _ in range(groups):
        i = _valtype(body, _skip(body, i))
    end = len(body)
    op = None
    numbers = _NUMBERS
    while i < end:
        op = body[i]
        i += 1
        n = numbers.get(op)
        if n is not None:
            if op == 0x10 or op == 0x12:
                f, i = leb(body, i)
                calls.add(f)
            elif op == 0xD2:
                f, i = leb(body, i)
                refs.add(f)
            elif op in (0x02, 0x03, 0x04, 0xD0):
                i = _type_or_index(body, i)
            else:
                while n:
                    while body[i] & 0x80:
                        i += 1
                    i += 1
                    n -= 1
        elif 0x28 <= op <= 0x3E:
            i = _memarg(body, i)
        elif op == SIMD:
            simd = True
            sub, i = leb(body, i)
            if sub not in _SIMD:
                raise Unknown(f"instruction 0xfd {sub}")
            if sub <= 11 or 92 <= sub <= 93:  # loads and stores
                i = _memarg(body, i)
            elif sub in (12, 13):  # v128.const, i8x16.shuffle
                i += 16
            elif 21 <= sub <= 34:  # a lane
                i += 1
            elif 84 <= sub <= 91:  # loads and stores of a lane
                i = _memarg(body, i) + 1
        elif op == 0x43:
            i += 4
        elif op == 0x44:
            i += 8
        elif op == 0x0E:
            n, i = leb(body, i)
            i = _skip(body, i, n + 1)
        elif op == 0x1C:
            n, i = leb(body, i)
            for _ in range(n):
                i = _valtype(body, i)
        elif op == 0xFC:
            sub, i = leb(body, i)
            if sub not in _BULK:
                raise Unknown(f"instruction 0xfc {sub}")
            i = _skip(body, i, _BULK[sub])
        else:
            raise Unknown(f"instruction {op:#x}")
    if i != end:
        raise ValueError("a function's code ends in the middle of an instruction")
    if op != END:
        raise ValueError("a function without an end")
    return simd, calls, refs


def _expr(b, i):
    """Past a constant expression; the functions it names."""
    refs = set()
    while b[i] != END:
        op = b[i]
        i += 1
        if op == 0xD2:
            f, i = leb(b, i)
            refs.add(f)
        elif op == 0xD0:
            i = _type_or_index(b, i)
        elif op in (0x23, 0x41, 0x42):
            i = _skip(b, i)
        elif op == 0x43:
            i += 4
        elif op == 0x44:
            i += 8
        elif op == SIMD:
            sub, i = leb(b, i)
            if sub != 12:  # v128.const
                raise Unknown(f"instruction 0xfd {sub} in a constant expression")
            i += 16
        elif op not in (0x6A, 0x6B, 0x6C, 0x7C, 0x7D, 0x7E):
            raise Unknown(f"instruction {op:#x} in a constant expression")
    return i + 1, refs


def table_functions(b):
    """The functions an element section (from its contents) puts into
    tables: anything may call them through one."""
    out = set()
    count, i = leb(b, 0)
    for _ in range(count):
        kind, i = leb(b, i)
        if kind > 7:
            raise Unknown(f"element segment {kind}")
        if not kind & 1:  # active: a table (kind & 2) and an offset
            if kind & 2:
                i = _skip(b, i)
            i, _ = _expr(b, i)
        if kind & 3:  # an element kind or a reference type
            i = _valtype(b, i) if kind & 4 else i + 1
        n, i = leb(b, i)
        for _ in range(n):
            if kind & 4:
                i, refs = _expr(b, i)
                out |= refs
            else:
                f, i = leb(b, i)
                out.add(f)
    if i != len(b):
        raise ValueError("unexpected element section length")
    return out


def imported_functions(b):
    """How many functions an import section (from its contents) brings."""
    count, i = leb(b, 0)
    n = 0
    for _ in range(count):
        for _ in range(2):
            size, i = leb(b, i)
            i += size
        kind = b[i]
        i += 1
        if kind == 0:
            n += 1
            i = _skip(b, i)
        elif kind == 3:
            i = _valtype(b, i) + 1
        elif kind == 4:
            i = _skip(b, i + 1)
        elif kind in (1, 2):  # a table (its type first) or a memory
            if kind == 1:
                i = _valtype(b, i)
            i = _skip(b, i + 1, 2 if b[i] & 1 else 1)
        else:
            raise Unknown(f"import {kind}")
    if i != len(b):
        raise ValueError("unexpected import section length")
    return n


def pad(body):
    """`body` with a tail that is never run, `PADDED` bytes long."""
    return bytes(body[:-1]) + bytes([RETURN]) + bytes([NOP]) * (PADDED - len(body) - 1) + bytes([END])


def sections(data):
    """(id, start of the section, start of its contents, its end)."""
    if data[:8] != b"\0asm\x01\0\0\0":
        raise ValueError("not a WebAssembly module")
    i = 8
    seen = set()
    while i < len(data):
        size, j = leb(data, i + 1)
        if j + size > len(data):
            raise ValueError("incomplete WebAssembly section")
        if data[i] != CUSTOM and data[i] in seen:
            raise ValueError(f"duplicate WebAssembly section {data[i]}")
        seen.add(data[i])
        yield data[i], i, j, j + size
        i = j + size


def exposed(bodies, first, table):
    """The small SIMD functions WebKit may copy into a function without
    SIMD: called by one, or called through a table (then the caller can be
    any function). `first`: the index of the first body. A SIMD function
    that only SIMD functions call stays as it is: its callers are compiled
    as such, and none of them is copied on into a function without."""
    simd, open_to = [], set(table)
    for body in bodies:
        has, calls, refs = scan(body)
        simd.append(has)
        open_to |= refs
        if not has:
            open_to |= calls
    return [k for k, body in enumerate(bodies) if simd[k] and len(body) <= INLINE_MAX and k + first in open_to]


def padding_targets(data):
    """Views into the original bodies and which ones need a tail. This
    lets the preview check a large module without also rebuilding it."""
    first, declared, table, bodies = 0, 0, set(), []
    view = memoryview(data)
    for sid, _, i, end in sections(data):
        if sid == CUSTOM:
            n, j = leb(data, i)
            if j + n > end:
                raise ValueError("incomplete WebAssembly custom section")
            name = data[j:j + n].decode("utf-8", "replace")
            if name.startswith((".debug_", "metadata.code.")):
                raise ValueError(f"the section {name} names places in the code, which would move")
        elif sid == IMPORT:
            first = imported_functions(view[i:end])
        elif sid == FUNCTION:
            declared, i = leb(data, i)
            if _skip(data, i, declared) != end:
                raise ValueError("incomplete function section")
        elif sid == ELEMENT:
            table = table_functions(view[i:end])
        elif sid == CODE:
            count, i = leb(data, i)
            for _ in range(count):
                size, i = leb(data, i)
                bodies.append(view[i:i + size])
                i += size
            if i != end:
                raise ValueError("the code section does not end with its last function")
    if declared != len(bodies):
        raise ValueError(f"{declared} functions declared, {len(bodies)} bodies found")
    return bodies, exposed(bodies, first, table)


def padded(data):
    """The padded module, the number of changed functions and the total."""
    bodies, small = padding_targets(data)
    if not small:
        return data, 0, len(bodies)
    for k in small:
        bodies[k] = pad(bodies[k])
    out = [data[:8]]
    for sid, start, _, end in sections(data):
        if sid != CODE:
            out.append(data[start:end])
            continue
        code = [to_leb(len(bodies))]
        for body in bodies:
            code += [to_leb(len(body)), body]
        code = b"".join(code)
        out += [bytes([CODE]), to_leb(len(code)), code]
    return b"".join(out), len(small), len(bodies)


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("module")
    p.add_argument("--check", action="store_true", help="change nothing; exit 1 if a small SIMD function is left")
    a = p.parse_args()
    with open(a.module, "rb") as f:
        data = f.read()
    if a.check:
        bodies, small = padding_targets(data)
        print(f"{len(small)} of {len(bodies)} functions use SIMD and are small enough for WebKit to copy")
        sys.exit(1 if small else 0)
    new, small, count = padded(data)
    if small:
        part = a.module + ".part"
        with open(part, "wb") as f:
            f.write(new)
        os.replace(part, a.module)
    print(f"{small} of {count} functions padded (SIMD, at most {INLINE_MAX} bytes), {len(new) - len(data)} bytes more")


if __name__ == "__main__":
    try:
        main()
    except IndexError:
        sys.exit("incomplete WebAssembly module")
    except (ValueError, OSError) as e:
        sys.exit(str(e))
