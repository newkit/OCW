#!/usr/bin/env bash
# The world build driver for every region (spec 4.7 *One build driver*; the
# two passes of spec 4.7.3 Q7 (C)) – runs ON deb (the coordinator), does no
# heavy work there: every build step runs on the build machines through
# scripts/remote.sh, deb only orders the steps, streams files between the
# machines and writes the summary.
#
#   scripts/two-pass-build.sh CONF [STAGE...]
#
#   CONF    a region's config, scripts/two-pass/REGION.conf:
#           blackforest-north.conf (12 pieces), liechtenstein.conf,
#           andorra.conf, tenerife.conf (one piece each), bf-proof.conf (a
#           small Black Forest box in 2 x 2 pieces, the driver's trial run)
#   STAGE   all (default) = plan data roads pieces collect grid seams lod sign summary
#     plan     the pieces and borders (scripts/two-pass/plan.py) -> RUN/pieces.tsv
#              and the piece machines (scripts/two-pass/machines.py)
#     data     copy the sources from DATA_HOST to the other machines
#              (~/ocw-two-pass/data/<folder>), only missing or changed files,
#              checked by SHA-256 on both sides (once per machine: RUN/state/)
#     roads    pass 1 on DATA_HOST: `world-builder roads` for the whole box
#              (memory-capped, measured), then the roads file to the others
#     pieces   pass 2: every piece not done yet, spread over the machines by
#              scripts/pick-machine.sh, at most OCW_TP_PER_MACHINE (2) at once
#              per machine and only when it has NEED_PIECE GB free; each with
#              the region's GPX routes (ROUTES) and the config's
#              routes_hook, then its post steps (calibrate, tunnels,
#              vegetation, the checks);
#              a failed piece is tried once more
#     collect  the pieces built elsewhere to the grid machine (SHA-256 checked)
#     grid     pass 3: `world-builder grid --roads … --piece …` on the grid
#              machine into ~/ocw-two-pass/NAME/site/grid/VERSION (NAME/grid
#              links to it); the largest graph block against MAX_BLOCK_BYTES
#     seams    the seam tool (examples/seam.rs) along every piece border
#              (nothing to do for a region of one piece)
#     lod      the far view (`world-builder lod`, SRTM + ESA WorldCover of
#              FAR_DATA) into the version folder – only when the config sets LOD=1
#     sign     `world-builder grid-root --latest` with SIGN_KEY (the site's
#              grid/latest names the version) and `grid-first-ride` – only
#              when the config sets SIGN_KEY
#     summary  logs back to deb, RUN/pieces.md (per piece: box, tiles, peak
#              RSS, wall time, checks; the roads pass, the grid, the seams)
#
# Publish-each mode (PUBLISH_EACH=1 in the config or OCW_TP_PUBLISH_EACH=1;
# spec 4.7 *One build driver*, decision 2026-12-18): the world is visible
# while it builds. STAGE all becomes
#   plan far data roads pieces collect grid seams lod sign publish summary
#     far      first the far view (SRTM + WorldCover over the whole region,
#              `step.sh far`), signed as version BASE-p00 and published;
#     pieces   after every finished piece, in the background while the
#              other pieces keep building: collect the pieces done so far
#              to the grid machine, the grid of them, the seams of the
#              borders with both sides done, sign (grid-root --latest,
#              grid-first-ride), publish as BASE-pNN (NN = pieces done).
#              One such step at a time: pieces that finish meanwhile go
#              into the next one (a number may be skipped, the newest
#              state wins); the last piece's state is the final version;
#     grid … sign  as without the mode, as version BASE-pNN of all NN
#              pieces (the same content as the full build), then publish.
#   BASE is PUBLISH_BASE-DATE (default NAME-DATE), fixed at the run's
#   first use in RUN/state/version-base; a version name is never reused.
#   Publishing: PUBLISH_CMD (config, or OCW_TP_PUBLISH_CMD) is called on
#   deb as `PUBLISH_CMD DIR VERSION` (DIR: the signed version folder on the
#   grid machine, absolute); without one the driver only "pings": it
#   appends `publish-ready VERSION DIR` to RUN/progress.log and
#   RUN/publish-queue.log (the upload to the test server is done by the
#   private kit, from there). Needs LOD=1 and SIGN_KEY.
#
# Progress: one line per finished step (and every failure) in
# RUN/progress.log as well as driver.log – `tail -F RUN/progress.log`.
#
# The piece machines are the build dashboard's enabled, online Linux build
# machines (scripts/two-pass/machines.py), each also checked with
# `scripts/remote.sh M enabled`; a machine disabled or gone offline during
# the run gets no new piece. OCW_TP_MACHINES names the candidates instead
# (still only the enabled, online ones of them are used).
#
# Resumable: run it again and it skips what is done (pieces with their done
# marker on any machine, the roads file, the grid of the same pieces, the
# seams measured). Everything stays on the build machines in
# ~/ocw-two-pass/NAME; deb gets the logs and pieces.md in
# test-output/bf-two-pass-run/NAME/ (driver.log, progress.log there too).
# Nothing is deployed or installed by this script, and it uploads nothing
# itself: publish-each hands the signed versions to PUBLISH_CMD (or pings);
# the signed site is served for pictures by scripts/grid-world-shots.sh.
#
# Environment: OCW_TP_MACHINES      the candidate piece machines (default:
#                                   the dashboard's enabled Linux machines)
#              OCW_TP_PER_MACHINE   pieces at once per machine (default 2)
#              OCW_TP_GRID_HOST     where pass 3, lod and sign run (default the
#                                   config's GRID_HOST, else DATA_HOST)
#              OCW_TP_TRIES         tries per piece (default 2)
#              OCW_TP_NAME          the run's name instead of the config's NAME
#                                   (a fresh run of the same config)
#              OCW_TP_SAMPLES       terrain samples per tile side (step.sh's
#                                   SAMPLES: 101 = a 10 m comparison build)
#              OCW_TP_WATER_DETAIL  1 or 0 instead of the config's
#                                   WATER_DETAIL (a run with or without
#                                   detailed water, to compare)
#              OCW_ROAD_CLEARANCE_M the terrain's depth under the roads of a
#                                   trial (m; default the builder's 0.3)
#              OCW_TP_VERSION       the grid's version (default NAME-DATE of
#                                   the first grid stage, kept in NAME/version.txt)
# Long runs: start it in the background, e.g.
#   nohup scripts/two-pass-build.sh scripts/two-pass/blackforest-north.conf \
#     >/home/claude/tmp/two-pass.out 2>&1 &
set -euo pipefail
cd "$(dirname "$0")/.."
CONF=${1:?usage: two-pass-build.sh CONF [all|plan|far|data|roads|pieces|collect|grid|seams|lod|sign|publish|summary ...]}
shift
[ $# -gt 0 ] || set -- all
# shellcheck source=/dev/null
. "$CONF"
PUBLISH_EACH=${OCW_TP_PUBLISH_EACH:-${PUBLISH_EACH:-0}}
PUBLISH_CMD=${OCW_TP_PUBLISH_CMD:-${PUBLISH_CMD:-}}
if [ "$*" = all ]; then
  if [ "$PUBLISH_EACH" = 1 ]; then
    set -- plan far data roads pieces collect grid seams lod sign publish summary
  else
    set -- plan data roads pieces collect grid seams lod sign summary
  fi
fi
case $CONF in /*) CONF_REL=${CONF#"$PWD"/} ;; *) CONF_REL=$CONF ;; esac
# OCW_TP_NAME: another run of the same config (a fresh output folder).
NAME=${OCW_TP_NAME:-$NAME}
PER=${OCW_TP_PER_MACHINE:-2}
GRID_HOST=${OCW_TP_GRID_HOST:-${GRID_HOST:-$DATA_HOST}}
TRIES=${OCW_TP_TRIES:-2}
RUN=$PWD/test-output/bf-two-pass-run/$NAME
RO=ocw-two-pass/$NAME
mkdir -p "$RUN/logs" "$RUN/state" "$RUN/machines"
exec > >(tee -a "$RUN/driver.log") 2>&1
say() { echo "$(date '+%F %T') $*"; }
# A finished step or a failure: driver.log and RUN/progress.log.
progress() { local l; l="$(date '+%F %T') $*"; echo "$l"; echo "$l" >>"$RUN/progress.log"; }
mins() { echo "$(( ($1 + 30) / 60 )) min"; }
if [ "$PUBLISH_EACH" = 1 ]; then
  [ "${LOD:-0}" = 1 ] && [ -n "${SIGN_KEY:-}" ] \
    || { say "PUBLISH_EACH=1 needs LOD=1 and SIGN_KEY in $CONF"; exit 2; }
  # The versions' common name, fixed at the run's first use.
  [ -s "$RUN/state/version-base" ] || echo "${PUBLISH_BASE:-$NAME}-$(date +%Y%m%d)" >"$RUN/state/version-base"
  BASE=$(cat "$RUN/state/version-base")
  touch "$RUN/state/published.txt"
fi
# BASE-pNN: the version of NN pieces (00: the far view alone).
version_of() { printf '%s-p%02d' "$BASE" "$1"; }
# The piece machines: the dashboard's enabled, online Linux machines (or
# those of OCW_TP_MACHINES), each also enabled for remote.sh.
usable_machines() {
  local m
  for m in $(python3 scripts/two-pass/machines.py --only "${OCW_TP_MACHINES:-}" --fallback "$DATA_HOST" "$@"); do
    scripts/remote.sh "$m" enabled >/dev/null 2>&1 && echo "$m"
  done
}
MACHINES=$(usable_machines | tr '\n' ' ')
MACHINES=${MACHINES% }
[ -n "$MACHINES" ] || { say "no enabled, online Linux build machine (OCW_TP_MACHINES='${OCW_TP_MACHINES:-}')"; exit 3; }
# Every machine that may hold pieces of this run (also those used by an
# earlier run and disabled since): their done markers still count.
touch "$RUN/state/machines-seen"
for m in $MACHINES $GRID_HOST $DATA_HOST; do grep -qx "$m" "$RUN/state/machines-seen" || echo "$m" >>"$RUN/state/machines-seen"; done
SEEN=$(tr '\n' ' ' <"$RUN/state/machines-seen")
rs() { local m=$1; shift; scripts/remote.sh "$m" ssh "$@" </dev/null; }
rs_in() { local m=$1; shift; scripts/remote.sh "$m" ssh "$@"; }
# The sources' folder on a machine (relative to its $HOME).
data_of() {
  if [ "$1" = "$DATA_HOST" ]; then echo "$DATA_REL"; else echo "ocw-two-pass/data/$(basename "$DATA_REL")"; fi
}
# run_step MACHINE LOG ARGS... : step.sh on MACHINE through remote.sh run
# (OCW_TP_VERSION, TP_PIECES, TP_PARTIAL: a version of some pieces only).
TP_PIECES='' TP_PARTIAL=
run_step() {
  local m=$1 log=$2; shift 2
  OCW_REMOTE_LABEL="world build $NAME: $*" scripts/remote.sh "$m" run "OCW_TP_NAME=$NAME ${OCW_TP_VERSION:+OCW_TP_VERSION=$OCW_TP_VERSION }${OCW_TP_SAMPLES:+OCW_TP_SAMPLES=$OCW_TP_SAMPLES }${OCW_TP_WATER_DETAIL:+OCW_TP_WATER_DETAIL=$OCW_TP_WATER_DETAIL }${OCW_ROAD_CLEARANCE_M:+OCW_ROAD_CLEARANCE_M=$OCW_ROAD_CLEARANCE_M }${TP_PIECES:+OCW_TP_PIECES='$TP_PIECES' }${TP_PARTIAL:+OCW_TP_PARTIAL=1 }OCW_TP_DATA=\$HOME/$(data_of "$m") scripts/two-pass/step.sh $CONF_REL $*" \
    </dev/null >"$log" 2>&1
}
# xfer FROM TO DIR FILE... : FILEs (relative to ~/DIR) from FROM to the same
# place on TO, streamed through deb (nothing stored here).
xfer() {
  local from=$1 to=$2 dir=$3; shift 3
  rs "$from" "cd ~/$dir && tar -cf - $*" | rs_in "$to" "mkdir -p ~/$dir && tar -xf - -C ~/$dir"
}
sha_of() { rs "$1" "sha256sum ~/$2 | cut -d' ' -f1"; }

stage_plan() {
  python3 scripts/two-pass/plan.py "$CONF" pieces >"$RUN/pieces.tsv"
  python3 scripts/two-pass/plan.py "$CONF" borders >"$RUN/borders.tsv"
  say "plan: $(wc -l <"$RUN/pieces.tsv") piece(s), $(wc -l <"$RUN/borders.tsv") border(s); piece machines: $MACHINES; roads on $DATA_HOST, grid on $GRID_HOST"
  cat "$RUN/pieces.tsv"
}

stage_data() {
  local m src dst list
  for m in $MACHINES; do
    [ "$m" = "$DATA_HOST" ] && continue
    [ -f "$RUN/state/data-$m.ok" ] && { say "data: $m has the sources (checked before)"; continue; }
    scripts/remote.sh "$m" enabled >/dev/null || { say "data: $m not enabled, left out"; continue; }
    src=$(data_of "$DATA_HOST"); dst=$(data_of "$m")
    say "data: checksums of the sources on $DATA_HOST"
    rs "$DATA_HOST" "cd ~/$src && find -L $DATA_FILES -type f -print0 | sort -z | xargs -0 sha256sum" >"$RUN/state/data-src.sha256"
    rs "$m" "mkdir -p ~/$dst && cd ~/$dst && find -L $DATA_FILES -type f -print0 2>/dev/null | sort -z | xargs -0 -r sha256sum" >"$RUN/state/data-$m.sha256" || true
    list=$RUN/state/data-$m.todo
    # Files missing on $m or with another checksum (the names, NUL-separated).
    python3 - "$RUN/state/data-src.sha256" "$RUN/state/data-$m.sha256" >"$list" <<'EOF'
import sys
have = set(open(sys.argv[2]).read().splitlines())
for line in open(sys.argv[1]).read().splitlines():
    if line not in have:
        sys.stdout.write(line.split("  ", 1)[1] + "\0")
EOF
    say "data: $(tr -cd '\0' <"$list" | wc -c) of $(wc -l <"$RUN/state/data-src.sha256") files to copy to $m"
    if [ -s "$list" ]; then
      rs_in "$DATA_HOST" "cd ~/$src && tar -cf - --null -T -" <"$list" | rs_in "$m" "cd ~/$dst && tar -xf -"
    fi
    rs "$m" "cd ~/$dst && find -L $DATA_FILES -type f -print0 | sort -z | xargs -0 sha256sum" >"$RUN/state/data-$m.sha256"
    if cmp -s "$RUN/state/data-src.sha256" "$RUN/state/data-$m.sha256"; then
      touch "$RUN/state/data-$m.ok"
      say "data: $m has the same $(wc -l <"$RUN/state/data-src.sha256") files (SHA-256)"
    else
      say "data: $m's copy differs from $DATA_HOST's – left out of the pieces"
    fi
  done
}

# The piece machines: enabled, with the sources (DATA_HOST always has them).
data_ok() { [ "$1" = "$DATA_HOST" ] || [ -f "$RUN/state/data-$1.ok" ]; }

# Puts the roads file on machine $1 unless it has the same one.
roads_to() {
  local m=$1 want have
  [ "$m" = "$DATA_HOST" ] && return 0
  want=$(rs "$DATA_HOST" "cat ~/$RO/$NAME.ocwroads.sha256")
  have=$(sha_of "$m" "$RO/$NAME.ocwroads" 2>/dev/null || true)
  [ "$want" = "$have" ] && return 0
  say "roads: copying the roads file to $m"
  xfer "$DATA_HOST" "$m" "$RO" "$NAME.ocwroads" "$NAME.ocwroads.sha256"
  have=$(sha_of "$m" "$RO/$NAME.ocwroads")
  [ "$want" = "$have" ] || { say "roads: copy to $m differs"; return 1; }
}

stage_roads() {
  if rs "$DATA_HOST" "test -f ~/$RO/roads/done && test -s ~/$RO/$NAME.ocwroads"; then
    say "roads: done before on $DATA_HOST"
  else
    scripts/remote.sh "$DATA_HOST" enabled >/dev/null 2>&1 \
      || { say "roads: $DATA_HOST (DATA_HOST, the sources) is not enabled for building – enable it or move the sources (DATA_HOST in $CONF_REL)"; exit 3; }
    say "roads: pass 1 on $DATA_HOST (log $RUN/logs/roads.log)"
    local t=$SECONDS
    run_step "$DATA_HOST" "$RUN/logs/roads.log" roads || { progress "roads: FAILED on $DATA_HOST, see $RUN/logs/roads.log"; tail -20 "$RUN/logs/roads.log"; exit 1; }
    grep '^measure\|roads: exit' "$RUN/logs/roads.log" || true
    progress "roads pass done on $DATA_HOST ($(mins $((SECONDS - t))))"
  fi
}

# The highest NN of the versions BASE-pNN published by this run (-1: none).
last_published() {
  local n
  # BASE is only set in publish-each mode; without it nothing is published.
  [ -n "${BASE:-}" ] || { echo -1; return 0; }
  n=$(sed -n "s/^$BASE-p\([0-9][0-9]*\)\$/\1/p" "$RUN/state/published.txt" 2>/dev/null | sort -n | tail -1 || true)
  if [ -n "$n" ]; then echo $((10#$n)); else echo -1; fi
}

# publish_version VERSION K: the signed version folder on the grid machine
# to PUBLISH_CMD (`PUBLISH_CMD DIR VERSION`, on deb), or – without one –
# the ping `publish-ready VERSION DIR` in progress.log and publish-queue.log.
publish_version() {
  local v=$1 k=$2 dir rc=0 total
  total=$(wc -l <"$RUN/pieces.tsv")
  if grep -qx "$v" "$RUN/state/published.txt" 2>/dev/null; then say "publish: $v published before"; return 0; fi
  dir=$(rs "$GRID_HOST" "cd ~/$RO/site/grid/$v && test -f root.json && pwd") \
    || { progress "publish $v: FAILED – no signed version folder on $GRID_HOST"; return 1; }
  if [ -n "$PUBLISH_CMD" ]; then
    bash -c "$PUBLISH_CMD \"\$@\"" publish-cmd "$dir" "$v" >>"$RUN/logs/publish-$v.log" 2>&1 </dev/null || rc=$?
    if [ $rc -ne 0 ]; then progress "publish $v: FAILED (PUBLISH_CMD exit $rc, see $RUN/logs/publish-$v.log)"; return 1; fi
    progress "published $v: $k of $total pieces$([ "$k" = 0 ] && echo ', the far view alone') (PUBLISH_CMD exit 0)"
  else
    echo "publish-ready $v $dir" | tee -a "$RUN/progress.log" "$RUN/publish-queue.log"
    say "publish: $v ready ($k of $total pieces) – no PUBLISH_CMD, pinged in publish-queue.log"
  fi
  echo "$v" >>"$RUN/state/published.txt"
}

# One publish step (in the background while pieces build): the pieces done
# now to the grid machine, their grid, the seams of borders with both
# sides done, sign, publish as BASE-pNN. Nothing when NN is all pieces
# (the final stages do that) or not newer than the last published.
publish_partial() {
  local list=$RUN/state/pub-done.txt k total t=$SECONDS v nb
  stage_collect "$list"
  total=$(wc -l <"$RUN/pieces.tsv"); k=$(wc -l <"$list")
  [ "$k" -lt "$total" ] && [ "$k" -gt "$(last_published)" ] || return 0
  v=$(version_of "$k")
  local OCW_TP_VERSION=$v TP_PARTIAL=1 TP_PIECES
  TP_PIECES=$(cut -d' ' -f1 "$list" | tr '\n' ' '); TP_PIECES=${TP_PIECES% }
  say "publish step: version $v of $k piece(s): $TP_PIECES"
  run_step "$GRID_HOST" "$RUN/logs/grid-$v.log" grid || { progress "version $v: grid FAILED, see $RUN/logs/grid-$v.log"; return 1; }
  progress "grid of $k of $total pieces done on $GRID_HOST (version $v, $(( SECONDS - t )) s)"
  nb=$(python3 scripts/two-pass/plan.py "$CONF" borders | awk -v have=" $TP_PIECES " 'index(have, " " $1 " ") && index(have, " " $2 " ")' | wc -l)
  if [ "$nb" -gt 0 ]; then
    run_step "$GRID_HOST" "$RUN/logs/seams-$v.log" seams || { progress "version $v: seams FAILED, see $RUN/logs/seams-$v.log"; return 1; }
    progress "seams of $nb border(s) with both sides done (version $v)"
  fi
  run_step "$GRID_HOST" "$RUN/logs/sign-$v.log" sign || { progress "version $v: sign FAILED, see $RUN/logs/sign-$v.log"; return 1; }
  progress "version $v signed ($k of $total pieces, $(( SECONDS - t )) s after the piece)"
  publish_version "$v" "$k"
}

# Called by the piece loop: starts a publish step when more pieces are done
# than the last one had (one at a time; `wait`: until the running one ends).
publish_tick() {
  local rc
  [ "$PUBLISH_EACH" = 1 ] || return 0
  if [ -n "$pub_pid" ]; then
    if [ "${1:-}" = wait ]; then wait "$pub_pid" && rc=0 || rc=$?
    else
      kill -0 "$pub_pid" 2>/dev/null && return 0
      rc=0; wait "$pub_pid" || rc=$?
    fi
    [ "$rc" -eq 0 ] || progress "publish step: FAILED (exit $rc) – the next finished piece tries again"
    pub_pid=''
    [ "${1:-}" = wait ] && return 0
  fi
  if [ "$pub_want" -gt "$pub_started" ] && [ "$pub_want" -lt "$total" ]; then
    pub_started=$pub_want
    publish_partial &
    pub_pid=$!
  fi
}

# Which pieces are done, and where: "PIECE MACHINE" lines.
done_pieces() {
  local m
  for m in $SEEN; do
    rs "$m" "cd ~/$RO/pieces 2>/dev/null && for d in */done; do [ -f \"\$d\" ] && echo \"\${d%/done} $m\"; done; true" 2>/dev/null || true
  done | sort -u -k1,1
}

stage_pieces() {
  local -A run_pid=() run_m=() count=() tries=() wait_until=() t0=()
  local pending=() p m rc cands pick avail total ndone pub_pid='' pub_want pub_started
  done_pieces >"$RUN/state/done.txt"
  total=$(wc -l <"$RUN/pieces.tsv"); ndone=$(wc -l <"$RUN/state/done.txt")
  # Publish-each: the newest state of done pieces, one publish step at a time.
  pub_want=$ndone; pub_started=$(last_published)
  while read -r p _; do
    grep -q "^$p " "$RUN/state/done.txt" && continue
    pending+=("$p")
  done <"$RUN/pieces.tsv"
  say "pieces: ${#pending[@]} to build of $(wc -l <"$RUN/pieces.tsv") ($(wc -l <"$RUN/state/done.txt") done before)"
  for m in $MACHINES; do count[$m]=0; wait_until[$m]=0; done
  for m in $MACHINES; do
    data_ok "$m" && roads_to "$m" || { say "pieces: $m left out (no sources or roads file)"; wait_until[$m]=999999999999; }
  done
  while [ ${#pending[@]} -gt 0 ] || [ ${#run_pid[@]} -gt 0 ]; do
    # The pieces that ended.
    for p in "${!run_pid[@]}"; do
      kill -0 "${run_pid[$p]}" 2>/dev/null && continue
      rc=0; wait "${run_pid[$p]}" || rc=$?
      m=${run_m[$p]}
      count[$m]=$((count[$m] - 1))
      unset "run_pid[$p]" "run_m[$p]"
      tries[$p]=$(( ${tries[$p]:-0} + 1 ))
      if [ $rc -eq 0 ]; then
        ndone=$((ndone + 1)); pub_want=$ndone
        say "piece $p on $m: done; $(grep -ho 'measure: package:.*' "$RUN/logs/piece-$p.log" | tail -1)"
        progress "piece $p done on $m ($ndone of $total, $(mins $((SECONDS - ${t0[$p]:-$SECONDS}))))"
      elif [ $rc -eq 3 ] || [ $rc -eq 75 ]; then
        # remote.sh refused (machine disabled meanwhile) or gave up (75: the
        # machine stayed short of memory; nothing was run): not a try.
        tries[$p]=$(( tries[$p] - 1 )); pending+=("$p"); wait_until[$m]=$((SECONDS + 600))
        say "piece $p: $m did not take the run (disabled or short of memory?), queued again"
      elif [ "${tries[$p]}" -lt "$TRIES" ]; then
        pending+=("$p"); progress "piece $p on $m: FAILED (exit $rc), will try again"
      else
        progress "piece $p on $m: FAILED (exit $rc) after ${tries[$p]} tries, see $RUN/logs/piece-$p.log"
        echo "$p $m $rc" >>"$RUN/state/failed.txt"
      fi
    done
    # Start pieces where a machine has a free place and the memory.
    while [ ${#pending[@]} -gt 0 ]; do
      cands=()
      for m in $MACHINES; do
        [ "${count[$m]}" -lt "$PER" ] && [ "${wait_until[$m]}" -le $SECONDS ] && cands+=("$m")
      done
      [ ${#cands[@]} -gt 0 ] || break
      pick=$(scripts/pick-machine.sh "${cands[@]}")
      # pick-machine.sh falls back to its first candidate when none is
      # free: a machine disabled or offline since the start gets no piece.
      if [ -z "$(usable_machines "--only=$pick")" ]; then
        say "pieces: $pick is disabled or offline now – no new pieces there"
        wait_until[$pick]=$((SECONDS + 600)); continue
      fi
      avail=$(rs "$pick" "awk '/^MemAvailable/ {print int(\$2 / 1048576)}' /proc/meminfo" 2>/dev/null || echo 0)
      # Pieces started here moments ago have not taken their memory yet.
      if [ "${avail:-0}" -lt $(( NEED_PIECE * (count[$pick] + 1) )) ]; then
        [ "${count[$pick]}" -eq 0 ] && say "pieces: $pick has $avail GB free, needs $NEED_PIECE – waiting"
        wait_until[$pick]=$((SECONDS + 300)); continue
      fi
      p=${pending[0]}; pending=("${pending[@]:1}")
      say "piece $p ($(awk -v p="$p" '$1 == p {print $2}' "$RUN/pieces.tsv")) on $pick ($avail GB free)"
      run_step "$pick" "$RUN/logs/piece-$p.log" piece "$p" &
      run_pid[$p]=$!; run_m[$p]=$pick; t0[$p]=$SECONDS
      count[$pick]=$((count[$pick] + 1))
      # Give the start some time before the next on the same machine.
      wait_until[$pick]=$((SECONDS + 120))
    done
    publish_tick
    [ ${#pending[@]} -gt 0 ] || [ ${#run_pid[@]} -gt 0 ] || break
    sleep 30
  done
  if [ -n "$pub_pid" ]; then
    say "pieces: all ended; waiting for the publish step of $pub_started piece(s)"
    pub_want=$pub_started; publish_tick wait
  fi
  done_pieces >"$RUN/state/done.txt"
  say "pieces: $(wc -l <"$RUN/state/done.txt") of $(wc -l <"$RUN/pieces.tsv") done"
}

stage_collect() {
  local p m want have list=${1:-$RUN/state/done.txt}
  done_pieces >"$list"
  while read -r p m; do
    [ "$m" = "$GRID_HOST" ] && continue
    want=$(rs "$m" "cat ~/$RO/pieces/$p.ocwpkg.sha256")
    have=$(sha_of "$GRID_HOST" "$RO/pieces/$p.ocwpkg" 2>/dev/null || true)
    if [ "$want" != "$have" ]; then
      say "collect: piece $p from $m to $GRID_HOST"
      xfer "$m" "$GRID_HOST" "$RO/pieces" "$p.ocwpkg" "$p.ocwpkg.sha256" "$p"
      have=$(sha_of "$GRID_HOST" "$RO/pieces/$p.ocwpkg")
      [ "$want" = "$have" ] || { progress "collect: piece $p differs after the copy – FAILED"; exit 1; }
    fi
  done <"$list"
  # The roads file on the grid machine too.
  [ "$GRID_HOST" = "$DATA_HOST" ] || roads_to "$GRID_HOST"
}

stage_grid() {
  local missing
  missing=$(awk '{print $1}' "$RUN/pieces.tsv" | grep -vxF -f <(awk '{print $1}' "$RUN/state/done.txt") || true)
  [ -z "$missing" ] || { say "grid: pieces not done: $(echo $missing)"; exit 1; }
  say "grid: pass 3 on $GRID_HOST (log $RUN/logs/grid.log)"
  local t=$SECONDS
  run_step "$GRID_HOST" "$RUN/logs/grid.log" grid || { progress "grid: FAILED, see $RUN/logs/grid.log"; tail -20 "$RUN/logs/grid.log"; exit 1; }
  grep -E "grid: exit|^grid: |done before" "$RUN/logs/grid.log" || true
  progress "grid of all $(wc -l <"$RUN/pieces.tsv") pieces done on $GRID_HOST${OCW_TP_VERSION:+ (version $OCW_TP_VERSION)} ($(( SECONDS - t )) s)"
}

stage_seams() {
  [ -s "$RUN/borders.tsv" ] || { say "seams: one piece, no borders"; return 0; }
  say "seams: the seam tool along $(wc -l <"$RUN/borders.tsv") borders on $GRID_HOST"
  run_step "$GRID_HOST" "$RUN/logs/seams.log" seams || { progress "seams: FAILED, see $RUN/logs/seams.log"; tail -20 "$RUN/logs/seams.log"; exit 1; }
  progress "seams of all $(wc -l <"$RUN/borders.tsv") borders done"
}

stage_lod() {
  [ "${LOD:-0}" = 1 ] || { say "lod: not asked for (LOD=1 in the config)"; return 0; }
  say "lod: the far view on $GRID_HOST (log $RUN/logs/lod.log)"
  local t=$SECONDS
  run_step "$GRID_HOST" "$RUN/logs/lod.log" lod || { progress "lod: FAILED, see $RUN/logs/lod.log"; tail -20 "$RUN/logs/lod.log"; exit 1; }
  grep -E "^lod: |^measure" "$RUN/logs/lod.log" || true
  progress "far view of the finished world done ($(( SECONDS - t )) s)"
}

stage_sign() {
  [ -n "${SIGN_KEY:-}" ] || { say "sign: not asked for (SIGN_KEY in the config)"; return 0; }
  say "sign: the root of the version on $GRID_HOST (log $RUN/logs/sign.log)"
  run_step "$GRID_HOST" "$RUN/logs/sign.log" sign || { progress "sign: FAILED, see $RUN/logs/sign.log"; tail -20 "$RUN/logs/sign.log"; exit 1; }
  grep -E "^sign: |root SHA|latest" "$RUN/logs/sign.log" || true
  progress "version ${OCW_TP_VERSION:-$(rs "$GRID_HOST" "cat ~/$RO/version.txt" 2>/dev/null)} signed"
}

# Publish-each: first the far view alone, signed and published as BASE-p00.
stage_far() {
  [ "$PUBLISH_EACH" = 1 ] || { say "far: only in publish-each mode (PUBLISH_EACH=1)"; return 0; }
  local OCW_TP_VERSION TP_PARTIAL=1 t=$SECONDS
  OCW_TP_VERSION=$(version_of 0)
  grep -qx "$OCW_TP_VERSION" "$RUN/state/published.txt" && { say "far: $OCW_TP_VERSION published before"; return 0; }
  say "far: the far view of the whole region on $GRID_HOST (log $RUN/logs/far.log)"
  run_step "$GRID_HOST" "$RUN/logs/far.log" far || { progress "far view: FAILED, see $RUN/logs/far.log"; tail -20 "$RUN/logs/far.log"; exit 1; }
  grep -E "^far: |^measure" "$RUN/logs/far.log" || true
  progress "far view done on $GRID_HOST ($(( SECONDS - t )) s): $(grep -m1 -o 'far: [0-9]* far-view tiles' "$RUN/logs/far.log" | cut -d' ' -f2-)"
  run_step "$GRID_HOST" "$RUN/logs/sign-$OCW_TP_VERSION.log" sign || { progress "far view: sign FAILED, see $RUN/logs/sign-$OCW_TP_VERSION.log"; exit 1; }
  progress "version $OCW_TP_VERSION signed (the far view alone)"
  publish_version "$OCW_TP_VERSION" 0 || exit 1
}

# Publish-each: the final version (all pieces), after sign.
stage_publish() {
  [ "$PUBLISH_EACH" = 1 ] || { say "publish: only in publish-each mode (PUBLISH_EACH=1)"; return 0; }
  local n
  n=$(wc -l <"$RUN/pieces.tsv")
  publish_version "$(version_of "$n")" "$n" || exit 1
  progress "build done: version $(version_of "$n") of all $n pieces"
}

stage_summary() {
  local m
  for m in $SEEN; do
    mkdir -p "$RUN/machines/$m"
    rs "$m" "cd ~/$RO 2>/dev/null && find . \\( -path ./grid -o -path ./site \\) -prune -o -type f ! -name '*.ocwpkg' ! -name '*.ocwroads' ! -name '*.jsonl' -print0 | tar -cf - --null -T -" \
      | tar -xf - -C "$RUN/machines/$m" 2>/dev/null || true
  done
  python3 scripts/two-pass/summary.py "$RUN" "$CONF" >"$RUN/pieces.md"
  local idx=$PWD/test-output/bf-two-pass-run/index.md
  [ -f "$idx" ] || printf '# Two-pass world builds (spec 4.7.3 Q7 (C))\n\n' >"$idx"
  echo "- $(date '+%F %T') deb: \`$NAME\` ($CONF_REL) – [pieces.md]($NAME/pieces.md): per piece box, tiles, peak RSS, wall time, checks; roads pass, grid, seams; driver log $NAME/driver.log" >>"$idx"
  say "summary: $RUN/pieces.md"
}

for s in "$@"; do
  case $s in
    plan|far|data|roads|pieces|collect|grid|seams|lod|sign|publish|summary)
      [ -f "$RUN/pieces.tsv" ] || [ "$s" = plan ] || stage_plan
      [ -f "$RUN/state/done.txt" ] || [ "$s" != grid ] || done_pieces >"$RUN/state/done.txt"
      # Publish-each: the final stages build the version of all pieces.
      if [ "$PUBLISH_EACH" = 1 ]; then
        case $s in grid|seams|lod|sign) OCW_TP_VERSION=$(version_of "$(wc -l <"$RUN/pieces.tsv")") ;; esac
      fi
      "stage_$s" ;;
    *) echo "unknown stage $s" >&2; exit 2 ;;
  esac
done
say "two-pass-build: $* done"
