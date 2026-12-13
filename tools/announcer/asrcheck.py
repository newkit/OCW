import json, wave, glob, sys
from vosk import Model, KaldiRecognizer, SetLogLevel
SetLogLevel(-1)
m = Model("vosk-model-small-en-us-0.15")
N = "one two three four five six seven eight nine ten".split()
OK = {"four": {"four", "for"}, "two": {"two", "to"}}
bad = []
for f in sorted(glob.glob(sys.argv[1] + "/count-*.wav")):
    w = wave.open(f); r = KaldiRecognizer(m, w.getframerate())
    while True:
        b = w.readframes(4000)
        if not b: break
        r.AcceptWaveform(b)
    t = json.loads(r.FinalResult())["text"]
    exp = N[int(f.rsplit("count-", 1)[1][:-4]) - 1]
    if t not in OK.get(exp, {exp}):
        bad.append(f"{exp}:'{t}'")
print(" ".join(bad) or "ok")
