#!/usr/bin/env python3
"""Cuts a generated announcer clip after its first long pause (spec 6.2
*Start pen*): the TTS voices now and then babble on after a short word;
whatever follows a pause of 0.25 s or more is dropped, with a 20 ms fade.

Usage: trim.py CLIP.wav ... (16-bit mono WAV, rewritten in place);
trim.py --split DIR/countdown.wav ...: cuts the spoken countdown "Ten. Nine.
... One." at its pauses into DIR/count-10.wav ... DIR/count-1.wav (and
removes countdown.wav)."""
import struct
import sys
import wave

THRESHOLD = 1500
GAP_S = 0.25
WIN_S = 0.02
# Splitting the countdown: quieter onsets count, and each word keeps a
# margin so no consonant is cut.
SPLIT_THRESHOLD = 500
PAD_S = 0.08


def trim(path):
    with wave.open(path) as w:
        rate, n = w.getframerate(), w.getnframes()
        assert w.getnchannels() == 1 and w.getsampwidth() == 2, path
        d = list(struct.unpack("<%dh" % n, w.readframes(n)))
    win = int(rate * WIN_S)
    loud = [max(abs(x) for x in d[i:i + win]) >= THRESHOLD for i in range(0, n, win)]
    need = int(GAP_S / WIN_S)
    end, quiet, voiced = len(loud), 0, False
    for i, l in enumerate(loud):
        if l:
            voiced, quiet = True, 0
        elif voiced:
            quiet += 1
            if quiet >= need:
                end = i - quiet + 1
                break
    cut = min(n, end * win + win)
    d = d[:cut]
    fade = min(win, len(d))
    for k in range(fade):
        d[len(d) - fade + k] = int(d[len(d) - fade + k] * (1 - (k + 1) / fade))
    with wave.open(path, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(struct.pack("<%dh" % len(d), *d))
    return n / rate, len(d) / rate


def read(path):
    with wave.open(path) as w:
        rate, n = w.getframerate(), w.getnframes()
        assert w.getnchannels() == 1 and w.getsampwidth() == 2, path
        return rate, list(struct.unpack("<%dh" % n, w.readframes(n)))


def write(path, rate, d):
    with wave.open(path, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(struct.pack("<%dh" % len(d), *d))


def split(path):
    import os
    rate, d = read(path)
    win = int(rate * WIN_S)
    loud = [max(abs(x) for x in d[i:i + win]) >= SPLIT_THRESHOLD for i in range(0, len(d), win)]
    need = int(GAP_S / WIN_S)
    segs, start, quiet = [], None, 0
    for i, l in enumerate(loud + [False] * need):
        if l:
            if start is None:
                start = i
            quiet = 0
        elif start is not None:
            quiet += 1
            if quiet >= need:
                segs.append((start, i - quiet + 1))
                start, quiet = None, 0
    # A last word after "One." (said so that "One." is not the end of the
    # utterance, where the voices fade) is dropped.
    assert len(segs) in (10, 11), f"{path}: {len(segs)} words, not 10 or 11"
    segs = segs[:10]
    folder = os.path.dirname(path)
    for k, (a, b) in enumerate(segs):
        pad = int(PAD_S / WIN_S)
        part = d[max(0, a - pad) * win:(b + pad) * win]
        out = os.path.join(folder, f"count-{10 - k}.wav")
        write(out, rate, part)
        print(f"{out}: {len(part) / rate:.2f} s")
    os.remove(path)


if sys.argv[1:2] == ["--split"]:
    for p in sys.argv[2:]:
        split(p)
    sys.exit(0)

for p in sys.argv[1:]:
    a, b = trim(p)
    print(f"{p}: {a:.2f} s -> {b:.2f} s")
