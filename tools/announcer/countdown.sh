cd ~/ocw-tts
V=$1; D=$2
ff() { ffmpeg -loglevel error -y -i $1 "${@:3}" -ac 1 -ar 16000 -c:a pcm_s16le -map_metadata -1 -fflags +bitexact -flags:a +bitexact $2; }
trimf="silenceremove=start_periods=1:start_threshold=-45dB,areverse,silenceremove=start_periods=1:start_threshold=-45dB,areverse"
for n in 1 2 3 4 5 6 7 8 9 10; do
  rm -rf check; mkdir -p check/$D
  printf 'Ten.\nNine.\nEight.\nSeven.\nSix.\nFive.\nFour.\nThree.\nTwo.\nOne.\nGo.\n' | venv/bin/piper -m voices/$V.onnx --sentence-silence 0.6 -f raw/cd.wav >/dev/null 2>&1
  ff raw/cd.wav check/$D/countdown.wav
  python3 -I trim.py --split check/$D/countdown.wav >/dev/null 2>&1 || { echo "$D try $n: split failed"; continue; }
  res=$(venv/bin/python asrcheck.py check/$D)
  echo "$D try $n: $res"
  if [ "$res" = ok ]; then rm -rf good/$D; mkdir -p good/$D; cp check/$D/count-*.wav good/$D/; break; fi
done
mkdir -p good/$D
say() { echo "$3" | venv/bin/piper -m voices/$V.onnx --length-scale "$2" -f raw/s.wav >/dev/null 2>&1; ff raw/s.wav good/$D/$1.wav -af "$trimf"; }
say three-minutes 1.0 "Three minutes to the start."
say two-minutes 1.0 "Two minutes to the start."
say one-minute 1.0 "One minute. Get ready, everybody!"
say go 2.0 "Go!"
ls good/$D | wc -l
