#!/usr/bin/env bash
set -uo pipefail
P=$HOME/ocw-two-pass; S=$P/li-wdrev-20261230
PKG=${PKG:-$P/li-wd2-20261229/pieces/r0c0.ocwpkg}; PLACES=${PLACES:-scripts/two-pass/shots/rev-places.txt}
OUTN=${OUTN:-rev}; mkdir -p test-output/$OUTN
cargo run --release -q -p ocw-render --example wdet-view -- "$PKG" < "$PLACES" > test-output/$OUTN/views.tsv
cat test-output/$OUTN/views.tsv
python3 - test-output/$OUTN <<'P'
import sys
o=sys.argv[1]; riders='ada bea cy dee eli fay gus'.split(); out=[]
base="--power+0"
for i,l in enumerate(open(o+'/views.tsv')):
    w=l.rstrip('\n').split('\t')
    if w[1]=='NO ROAD': print('no road',w[0]); continue
    start=w[3]
    import math
    # a rider-height close view: 9 m from the target, 2.2 m above it
    t=[float(x) for x in w[6].replace('target ','').split(',')]; p=[float(x) for x in w[1].split()]
    d=math.hypot(t[0]-p[0],t[2]-p[2]) or 1; u=((t[0]-p[0])/d,(t[2]-p[2])/d)
    k=min(d,14)
    # height between the target's and the road's, by the way along
    y=max(t[1],t[1]+(p[1]-2-t[1])*k/d)+2.6
    close=f"{t[0]-u[0]*k:.1f} {y:.1f} {t[2]-u[1]*k:.1f} {p[3]:.0f} {math.degrees(math.atan2(t[1]-y,k)):.0f}"
    for name,cam in (('rider',w[1]),('close',close),('above',w[2])):
        if name=='rider' and d<16: continue
        c='+'.join(cam.split())
        a=[f"shot:{w[0]}-{name}:20:{riders[i%7]}:--free-ride","--start="+start,"--power 0 --real-weather false"]
        for s,x in ((.5,'time+pause'),(.5,'time+2026-06-21+12:30'),(.5,'weather+clear'),(.5,'hud+off'),(.5,'hud.profile+off'),(.5,'fps+off'),(.6,'traffic+road+off'),(.6,'traffic+air+off'),(.6,'traffic+ufo+off'),(2,'camera.path+key+'+c),(2,'camera.path+key+'+c),(2.5,'camera.path+play+--seconds+600')): a.append(f"--at {s}={x}")
        out.append(' '.join(a))
open(o+'/list.txt','w').write('\n'.join(out)+'\n'); print(len(out),'shots')
P
export OCW_MATERIALS=$PWD/assets/materials OCW_FPS=0 OCW_WEATHER_OFFLINE=1 OCW_APP=${OCW_APP:-$S/app/ocw-desktop}
port=47971
if [ -n "${PIECE:-}" ]; then
  OCW_SHOTS_OUT=$PWD/test-output/$OUTN/piece scripts/grid-world-shots.sh "$PIECE" $port --list test-output/$OUTN/list.txt
else for v in ${VARIANTS:-after}; do port=$((port+1))
  L=test-output/$OUTN/list.txt; [ -n "${ONLY:-}" ] && [ $v != after ] && { grep -E "$ONLY" $L > $L.$v; L=$L.$v; }
  OCW_SHOTS_WORLD="$v/root.json#32N" OCW_SHOTS_OUT=$PWD/test-output/$OUTN/$v scripts/grid-world-shots.sh ocw-two-pass/li-wdrev-20261230/site $port --list $L
done; fi 2>&1 | grep -E "== shot|FAILED|error|serving" | cut -c1-200
ls test-output/$OUTN/*
