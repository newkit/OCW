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
# test-output/bf-two-pass-run/NAME/ (driver.log there too). Nothing is
# published, deployed or installed by this script: the signed site is
# served for pictures by scripts/grid-world-shots.sh.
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
#              OCW_ROAD_CLEARANCE_M the terrain's depth under the roads of a
#                                   trial (m; default the builder's 0.3)
#              OCW_TP_VERSION       the grid's version (default NAME-DATE of
#                                   the first grid stage, kept in NAME/version.txt)
# Long runs: start it in the background, e.g.
#   nohup scripts/two-pass-build.sh scripts/two-pass/blackforest-north.conf \
#     >/home/claude/tmp/two-pass.out 2>&1 &
set -euo pipefail
cd "$(dirname "$0")/.."
CONF=${1:?usage: two-pass-build.sh CONF [all|plan|data|roads|pieces|collect|grid|seams|lod|sign|summary ...]}
shift
[ $# -gt 0 ] || set -- all
[ "$*" = all ] && set -- plan data roads pieces collect grid seams lod sign summary
# shellcheck source=/dev/null
. "$CONF"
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
# run_step MACHINE LOG ARGS... : step.sh on MACHINE through remote.sh run.
run_step() {
  local m=$1 log=$2; shift 2
  scripts/remote.sh "$m" run "OCW_TP_NAME=$NAME ${OCW_TP_VERSION:+OCW_TP_VERSION=$OCW_TP_VERSION }${OCW_TP_SAMPLES:+OCW_TP_SAMPLES=$OCW_TP_SAMPLES }${OCW_ROAD_CLEARANCE_M:+OCW_ROAD_CLEARANCE_M=$OCW_ROAD_CLEARANCE_M }OCW_TP_DATA=\$HOME/$(data_of "$m") scripts/two-pass/step.sh $CONF_REL $*" \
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
    run_step "$DATA_HOST" "$RUN/logs/roads.log" roads || { say "roads: FAILED, see $RUN/logs/roads.log"; tail -20 "$RUN/logs/roads.log"; exit 1; }
    grep '^measure\|roads: exit' "$RUN/logs/roads.log" || true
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
  local -A run_pid=() run_m=() count=() tries=() wait_until=()
  local pending=() p m rc cands pick avail
  done_pieces >"$RUN/state/done.txt"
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
        say "piece $p on $m: done; $(grep -ho 'measure: package:.*' "$RUN/logs/piece-$p.log" | tail -1)"
      elif [ $rc -eq 3 ]; then
        # remote.sh refused (machine disabled meanwhile): not a try.
        tries[$p]=$(( tries[$p] - 1 )); pending+=("$p"); wait_until[$m]=$((SECONDS + 600))
        say "piece $p: $m refused the run (disabled?), queued again"
      elif [ "${tries[$p]}" -lt "$TRIES" ]; then
        pending+=("$p"); say "piece $p on $m: FAILED (exit $rc), will try again"
      else
        say "piece $p on $m: FAILED (exit $rc) after ${tries[$p]} tries, see $RUN/logs/piece-$p.log"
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
      run_pid[$p]=$!; run_m[$p]=$pick
      count[$pick]=$((count[$pick] + 1))
      # Give the start some time before the next on the same machine.
      wait_until[$pick]=$((SECONDS + 120))
    done
    [ ${#pending[@]} -gt 0 ] || [ ${#run_pid[@]} -gt 0 ] || break
    sleep 30
  done
  done_pieces >"$RUN/state/done.txt"
  say "pieces: $(wc -l <"$RUN/state/done.txt") of $(wc -l <"$RUN/pieces.tsv") done"
}

stage_collect() {
  local p m want have
  done_pieces >"$RUN/state/done.txt"
  while read -r p m; do
    [ "$m" = "$GRID_HOST" ] && continue
    want=$(rs "$m" "cat ~/$RO/pieces/$p.ocwpkg.sha256")
    have=$(sha_of "$GRID_HOST" "$RO/pieces/$p.ocwpkg" 2>/dev/null || true)
    if [ "$want" != "$have" ]; then
      say "collect: piece $p from $m to $GRID_HOST"
      xfer "$m" "$GRID_HOST" "$RO/pieces" "$p.ocwpkg" "$p.ocwpkg.sha256" "$p"
      have=$(sha_of "$GRID_HOST" "$RO/pieces/$p.ocwpkg")
      [ "$want" = "$have" ] || { say "collect: piece $p differs after the copy"; exit 1; }
    fi
  done <"$RUN/state/done.txt"
  # The roads file on the grid machine too.
  [ "$GRID_HOST" = "$DATA_HOST" ] || roads_to "$GRID_HOST"
}

stage_grid() {
  local missing
  missing=$(awk '{print $1}' "$RUN/pieces.tsv" | grep -vxF -f <(awk '{print $1}' "$RUN/state/done.txt") || true)
  [ -z "$missing" ] || { say "grid: pieces not done: $(echo $missing)"; exit 1; }
  say "grid: pass 3 on $GRID_HOST (log $RUN/logs/grid.log)"
  run_step "$GRID_HOST" "$RUN/logs/grid.log" grid || { say "grid: FAILED"; tail -20 "$RUN/logs/grid.log"; exit 1; }
  grep -E "grid: exit|^grid: |done before" "$RUN/logs/grid.log" || true
}

stage_seams() {
  [ -s "$RUN/borders.tsv" ] || { say "seams: one piece, no borders"; return 0; }
  say "seams: the seam tool along $(wc -l <"$RUN/borders.tsv") borders on $GRID_HOST"
  run_step "$GRID_HOST" "$RUN/logs/seams.log" seams || { say "seams: FAILED"; tail -20 "$RUN/logs/seams.log"; exit 1; }
}

stage_lod() {
  [ "${LOD:-0}" = 1 ] || { say "lod: not asked for (LOD=1 in the config)"; return 0; }
  say "lod: the far view on $GRID_HOST (log $RUN/logs/lod.log)"
  run_step "$GRID_HOST" "$RUN/logs/lod.log" lod || { say "lod: FAILED"; tail -20 "$RUN/logs/lod.log"; exit 1; }
  grep -E "^lod: |^measure" "$RUN/logs/lod.log" || true
}

stage_sign() {
  [ -n "${SIGN_KEY:-}" ] || { say "sign: not asked for (SIGN_KEY in the config)"; return 0; }
  say "sign: the root of the version on $GRID_HOST (log $RUN/logs/sign.log)"
  run_step "$GRID_HOST" "$RUN/logs/sign.log" sign || { say "sign: FAILED"; tail -20 "$RUN/logs/sign.log"; exit 1; }
  grep -E "^sign: |root SHA|latest" "$RUN/logs/sign.log" || true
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
    plan|data|roads|pieces|collect|grid|seams|lod|sign|summary)
      [ -f "$RUN/pieces.tsv" ] || [ "$s" = plan ] || stage_plan
      [ -f "$RUN/state/done.txt" ] || [ "$s" != grid ] || done_pieces >"$RUN/state/done.txt"
      "stage_$s" ;;
    *) echo "unknown stage $s" >&2; exit 2 ;;
  esac
done
say "two-pass-build: $* done"
