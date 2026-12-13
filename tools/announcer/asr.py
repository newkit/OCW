import json, sys, wave, glob
from vosk import Model, KaldiRecognizer, SetLogLevel
SetLogLevel(-1)
m = Model("vosk-model-small-en-us-0.15")
for f in sorted(glob.glob("check/*/*.wav")):
    w = wave.open(f); r = KaldiRecognizer(m, w.getframerate())
    while True:
        b = w.readframes(4000)
        if not b: break
        r.AcceptWaveform(b)
    print(f, "->", json.loads(r.FinalResult())["text"])
