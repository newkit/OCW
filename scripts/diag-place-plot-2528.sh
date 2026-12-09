O=test-output/w2c-places/diag-2528
for t in before after; do
python3 scripts/diag-place-plot.py $O/l2528-$t.json $O/l2528-$t --title "Liechtenstein place 2528 ($t the cliff fix)" \
  --zoom -1023.5,3382.5,5,zoom-mouth --zoom -1036,3378,9,zoom-wedge --zoom -1042.2,3378.0,5,zoom-lamp \
  --section -1043.3,3385.4,-1041.4,3371.5,section-lamp --section -1033.1,3388.4,-1029.0,3369.6,section-wedge \
  --section -1047.2,3383.9,-1044.1,3369.0,section-west
done
