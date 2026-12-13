# The announcer clips of spec 6.2 *Start pen*, made on a build machine in
# ~/ocw-tts (python3 -m venv venv; venv/bin/pip install piper-tts vosk;
# the vosk-model-small-en-us-0.15 model for the check). Voices from
# rhasspy/piper-voices v1.0.0 (MIT), trained on public-domain recordings:
# female en_US-ljspeech-high, male en_US-john-medium (the first male
# voice; since 2026-12-13 the male clips come from candidates.py:
# Kokoro-82M am_fenrir, livelier).
#
# 1. generate.sh (this file): fetches the voices and makes a first set.
# 2. countdown.sh VOICE DIR: the numbers cut from one spoken countdown
#    (trim.py --split; single words make the male voice babble on), each
#    checked by speech recognition (asrcheck.py) and retried, plus the
#    minute calls and "Go!" -> good/DIR/. Used for the male voice.
# 3. words.sh VOICE DIR: the numbers as single words, each checked and
#    retried -> good/DIR/. Used for the female voice ("One" spelled "Won!").
# 4. candidates.py: the same lines with several voices (Kokoro-82M,
#    piper bryce, a livelier john, ...) into cand/, with listening samples;
#    the male voice is cand/kokoro-am_fenrir/.
# Copy good/female and cand/kokoro-am_fenrir to crates/ocw-audio/data/announcer/{female,male}/ and update
# data/manifest.toml (sizes, SHA-256).
set -e
cd ~/ocw-tts && rm -rf out && mkdir -p out/female out/male raw voices
get() { for f in $1.onnx $1.onnx.json; do test -s voices/$f || curl -sSfL -o voices/$f "https://huggingface.co/rhasspy/piper-voices/resolve/v1.0.0/$2/$f"; done; curl -sSfL -o voices/$1.MODEL_CARD "https://huggingface.co/rhasspy/piper-voices/resolve/v1.0.0/$2/MODEL_CARD"; }
get en_US-ljspeech-high en/en_US/ljspeech/high
get en_US-john-medium en/en_US/john/medium
say() { # voice dir name length_scale text
  echo "$5" | venv/bin/piper -m voices/$1.onnx --length-scale "$4" -f raw/$3.wav >/dev/null 2>&1
  ffmpeg -loglevel error -y -i raw/$3.wav -af "silenceremove=start_periods=1:start_threshold=-45dB,areverse,silenceremove=start_periods=1:start_threshold=-45dB,areverse" -ac 1 -ar 16000 -c:a pcm_s16le -map_metadata -1 -fflags +bitexact -flags:a +bitexact out/$2/$3.wav
}
for pair in en_US-ljspeech-high:female en_US-john-medium:male; do
  v=${pair%%:*}; d=${pair##*:}
  say $v $d three-minutes 1.0 "Three minutes to the start."
  say $v $d two-minutes 1.0 "Two minutes to the start."
  say $v $d one-minute 1.0 "One minute. Get ready, everybody!"
  # The numbers as one spoken countdown (single words make the voices
  # babble on), cut apart by trim.py --split.
  printf 'Ten.\nNine.\nEight.\nSeven.\nSix.\nFive.\nFour.\nThree.\nTwo.\nOne.\n' \
    | venv/bin/piper -m voices/$v.onnx --sentence-silence 0.6 -f raw/countdown.wav >/dev/null 2>&1
  ffmpeg -loglevel error -y -i raw/countdown.wav -ac 1 -ar 16000 -c:a pcm_s16le -map_metadata -1 -fflags +bitexact -flags:a +bitexact out/$d/countdown.wav
  say $v $d go 1.8 "Goooh!"
done
for f in out/*/*.wav; do printf "%s %s\n" "$(ffprobe -v error -show_entries format=duration -of csv=p=0 $f)" "$f"; done
cp voices/*.MODEL_CARD out/
venv/bin/pip show piper-tts | grep -iE "^(version|license)"
du -sh out
