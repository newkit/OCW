cd ~/ocw-tts
V=$1; D=$2
trimf="silenceremove=start_periods=1:start_threshold=-45dB,areverse,silenceremove=start_periods=1:start_threshold=-45dB,areverse"
i=10; for w in Ten Nine Eight Seven Six Five Four Three Two One; do
  for n in 1 2 3 4 5 6 7 8 9 10 11 12; do
    rm -rf check; mkdir -p check/w
    for t in "$w!" "$w." "$w"; do :; done
    case $((n % 3)) in 0) t="$w!";; 1) t="$w.";; 2) t="$w,";; esac
    echo "$t" | venv/bin/piper -m voices/$V.onnx --length-scale 0.95 -f raw/w.wav >/dev/null 2>&1
    ffmpeg -loglevel error -y -i raw/w.wav -af "$trimf" -ac 1 -ar 16000 -c:a pcm_s16le -map_metadata -1 -fflags +bitexact -flags:a +bitexact check/w/count-$i.wav
    res=$(venv/bin/python asrcheck.py check/w)
    if [ "$res" = ok ]; then cp check/w/count-$i.wav good/$D/; echo "$w: try $n ok"; break; fi
    [ $n = 12 ] && echo "$w: FAILED ($res)"
  done
  i=$((i-1))
done
ls good/$D | wc -l
