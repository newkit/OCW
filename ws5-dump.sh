cargo build --release -p ocw-desktop 2>&1 | grep -E "^error|Finished" -A8
export OCW_AUDIO=off
D=$PWD/test-output/ws5-dump2; mkdir -p $D
C=$(mktemp -d $HOME/.cache/ws5.XXXX)
OCW_APP=$PWD/target/release/ocw-desktop OCW_CONFIG_DIR=$C OCW_DATA_DIR=$C .claude/skills/run-ocw/drive.sh shot-wayland $D/page.jpg ${1:-60} -- --window 1280x720 --virtual --workshop-as wallet --cmd "workshop.page wheels" --cmd "thumbs.dump $D --profile road" --cmd "thumbs.dump $D --profile gravel" --cmd "thumbs.dump $D --profile tt" --cmd "thumbs.dump $D --profile mtb" --cmd "thumbs.dump $D --profile folding" 2>&1 | tail -3
grep -h "error" $D/page.log | head; ls $D | wc -l
