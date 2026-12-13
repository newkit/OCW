#!/usr/bin/env python3
"""Announcer voice candidates for spec 6.2 *Start pen* (run in ~/ocw-tts
on a build machine, see generate.sh; Kokoro needs `venv/bin/pip install
kokoro-onnx soundfile` and kokoro/kokoro-v1.0.onnx + voices-v1.0.bin from
github.com/thewh1teagle/kokoro-onnx releases "model-files-v1.0", a
conversion of hexgrad/Kokoro-82M, Apache-2.0).

Renders the same lines with every candidate into cand/NAME/ (the clip
names of crates/ocw-audio/data/announcer: three-minutes, two-minutes,
one-minute, count-1 ... count-10, go; 16 kHz mono), checks each by speech
recognition ("go" against a small grammar, the small model cannot hear a
lone "go" otherwise) and writes cand/NAME-sample.wav: the lines one after
the other, the numbers one second apart as in the pen, for listening.

Usage: candidates.py [NAME ...] (default: all)."""
import json
import os
import subprocess
import sys
import wave

from vosk import KaldiRecognizer, Model, SetLogLevel

LINES = {
    "three-minutes": "Three minutes to the start!",
    "two-minutes": "Two minutes to the start!",
    "one-minute": "One minute! Get ready, everybody!",
}
NUMBERS = "One Two Three Four Five Six Seven Eight Nine Ten".split()
# "Go" variants, tried in order; the first one the recogniser hears as
# "go" wins (a drawn-out "Gooo!" first).
GO = [("Gooooo!", 1.0), ("Go!", 0.6), ("Go!", 0.8), ("Go!", 1.0)]

# name: (engine, voice, options)
CANDIDATES = {
    "kokoro-am_puck": ("kokoro", "am_puck", {"speed": 1.05, "word": 0.9, "lang": "en-us"}),
    "kokoro-am_fenrir": ("kokoro", "am_fenrir", {"speed": 1.05, "word": 0.9, "lang": "en-us"}),
    "kokoro-am_michael": ("kokoro", "am_michael", {"speed": 1.05, "word": 0.9, "lang": "en-us"}),
    "kokoro-bm_george": ("kokoro", "bm_george", {"speed": 1.1, "word": 0.95, "lang": "en-gb"}),
    "piper-bryce-lively": ("piper", "en_US-bryce-medium", {"length": 0.85, "noise": 0.8, "noise_w": 0.9}),
    # Female, for comparison (the default stays en_US-ljspeech-high).
    "kokoro-af_heart": ("kokoro", "af_heart", {"speed": 1.05, "word": 0.9, "lang": "en-us"}),
    "piper-ljspeech-lively": ("piper", "en_US-ljspeech-high", {"length": 0.9, "noise": 0.75, "noise_w": 0.9}),
    "piper-john-lively": ("piper", "en_US-john-medium", {"length": 0.85, "noise": 0.8, "noise_w": 0.9}),
}
RATE = 16000
SILENCE = ("silenceremove=start_periods=1:start_threshold=-45dB,areverse,"
           "silenceremove=start_periods=1:start_threshold=-45dB,areverse")

_kokoro = None
SetLogLevel(-1)
# The larger model hears lone words far better than the small one
# (alphacephei.com/vosk/models: vosk-model-en-us-0.22-lgraph).
ASR = Model("vosk-model-en-us-0.22-lgraph" if os.path.isdir("vosk-model-en-us-0.22-lgraph")
            else "vosk-model-small-en-us-0.15")
NUMBER_GRAMMAR = [w.lower() for w in "One Two Three Four Five Six Seven Eight Nine Ten".split()] + [
    "then", "it", "though", "why", "live", "won", "to", "for", "[unk]"]


def to16k(src, dst):
    subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-i", src, "-af", SILENCE,
                    "-ac", "1", "-ar", str(RATE), "-c:a", "pcm_s16le", "-map_metadata", "-1",
                    "-fflags", "+bitexact", "-flags:a", "+bitexact", dst], check=True)


def say(engine, voice, opt, text, dst, speed=1.0):
    raw = dst + ".raw.wav"
    if engine == "kokoro":
        global _kokoro
        import soundfile
        from kokoro_onnx import Kokoro
        if _kokoro is None:
            _kokoro = Kokoro("kokoro/kokoro-v1.0.onnx", "kokoro/voices-v1.0.bin")
        s, sr = _kokoro.create(text, voice=voice, speed=opt["speed"] * speed, lang=opt["lang"])
        soundfile.write(raw, s, sr)
    else:
        subprocess.run(["venv/bin/piper", "-m", f"voices/{voice}.onnx",
                        "--length-scale", str(opt["length"] / speed),
                        "--noise-scale", str(opt["noise"]), "--noise-w", str(opt["noise_w"]),
                        "-f", raw], input=text.encode(), check=True,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    to16k(raw, dst)
    os.remove(raw)


def hear(path, grammar=None):
    w = wave.open(path)
    r = KaldiRecognizer(ASR, w.getframerate(), json.dumps(grammar)) if grammar \
        else KaldiRecognizer(ASR, w.getframerate())
    while True:
        b = w.readframes(4000)
        if not b:
            break
        r.AcceptWaveform(b)
    return json.loads(r.FinalResult())["text"]


def length(path):
    with wave.open(path) as w:
        return w.getnframes() / w.getframerate()


def samples(path):
    with wave.open(path) as w:
        return w.readframes(w.getnframes())


def sample_file(d, out):
    """The lines with pauses, then the numbers one second apart and "go"."""
    gap = b"\0\0" * int(RATE * 0.7)
    pcm = b""
    for n in ["three-minutes", "two-minutes", "one-minute"]:
        pcm += samples(f"{d}/{n}.wav") + gap
    sec = 2 * RATE
    for k in range(10, 0, -1):
        c = samples(f"{d}/count-{k}.wav")[:sec]
        pcm += c + b"\0" * (sec - len(c))
    pcm += samples(f"{d}/go.wav") + gap
    with wave.open(out, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(RATE)
        w.writeframes(pcm)


OK = {"four": {"four", "for"}, "two": {"two", "to"}, "one": {"one", "won"}}


def make(name):
    engine, voice, opt = CANDIDATES[name]
    d = f"cand/{name}"
    os.makedirs(d, exist_ok=True)
    report = []
    for clip, text in LINES.items():
        want = " ".join(w.strip("!,.").lower() for w in text.split())
        for speed in [1.0, 0.95, 1.05, 0.9]:
            say(engine, voice, opt, text, f"{d}/{clip}.wav", speed)
            # "start" often comes back as "star" (the t is soft).
            got = hear(f"{d}/{clip}.wav").split()
            if [w if w != "star" else "start" for w in got] == want.split():
                break
        report.append(f"{clip}='{hear(f'{d}/{clip}.wav')}' {length(f'{d}/{clip}.wav'):.1f}s")
    for i, word in enumerate(NUMBERS, 1):
        exp = word.lower()
        for attempt in range(6):
            # Lone words a little slower: fast, they lose their ends.
            say(engine, voice, opt, word + "!", f"{d}/count-{i}.wav",
                opt.get("word", 1.0) + 0.03 * attempt)
            t = hear(f"{d}/count-{i}.wav")
            g = hear(f"{d}/count-{i}.wav", NUMBER_GRAMMAR)
            # A breath after the word is fine (the grammar's "[unk]").
            g = g.removesuffix(" [unk]")
            if t in OK.get(exp, {exp}) and g in OK.get(exp, {exp}) and length(f"{d}/count-{i}.wav") < 0.95:
                break
        else:
            report.append(f"count-{i} NOT OK '{t}'/'{g}' {length(f'{d}/count-{i}.wav'):.2f}s")
    for text, speed in GO:
        say(engine, voice, opt, text, f"{d}/go.wav", speed)
        if hear(f"{d}/go.wav", ["go", "no", "so", "goal", "good", "[unk]"]) == "go":
            report.append(f"go='{text}' x{speed} {length(f'{d}/go.wav'):.2f}s")
            break
    else:
        report.append("go NOT OK")
    sample_file(d, f"cand/{name}-sample.wav")
    print(name, " ".join(report), flush=True)


if __name__ == "__main__":
    for n in sys.argv[1:] or CANDIDATES:
        make(n)
