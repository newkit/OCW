#!/usr/bin/env bash
# The nightly soak (spec 11.4.2 S9, Q4 (a)): from the coordinator, on
# marge's GPU headless (weston, never the kiosk screen: 11.4.2 Q8 (b)),
# `make test-soak` – 30 minutes of riding through Tenerife's streaming,
# day to night, rain, fog, snow and a world switch – then its output
# fetched into test-output/perf/ here (the art project collects it from
# there) and one line into test-output/perf/soak.log.
#
#   scripts/soak-nightly.sh [MINUTES] [MACHINE]      (default 30, marge)
#
# 60 minutes before a release: `scripts/soak-nightly.sh 60`. Run by the
# systemd user timer scripts/systemd/ocw-soak.timer (03:00), which is NOT
# installed by default: `make soak-timer-install` enables it (the user
# decides), `make soak-timer-uninstall` removes it. Skips the night when
# the machine is disabled for building in the build dashboard or busy
# (test-perf.py waits up to 30 min for a quiet machine, then marks the
# run *not measured*). Frame-rate results warn only (11.4.2 Q3): the exit
# code is the run's, not the verdict's.
set -uo pipefail
cd "$(dirname "$0")/.."
# A test run: no sound on a real speaker, no real microphone (spec 11.4).
[ "${OCW_AUDIO:-}" = on ] || export OCW_AUDIO=off
minutes=${1:-30}
machine=${2:-marge}
day=$(date +%Y-%m-%d)
out=test-output/perf/soak-$day-${minutes}min
mkdir -p test-output/perf
log=test-output/perf/soak.log
note() { echo "$(date '+%F %T') $*" | tee -a "$log"; }
if ! scripts/remote.sh "$machine" enabled >/dev/null 2>&1; then
  note "soak skipped: $machine is disabled for building"
  exit 0
fi
note "soak $minutes min on $machine: start"
scripts/remote.sh "$machine" run "cargo build --release -p ocw-desktop && scripts/test-perf.py --soak --only soak --runs 1 --seconds $((minutes * 60)) --machine $machine --out $out"
code=$?
scripts/remote.sh "$machine" fetch "$out" test-output/perf >/dev/null 2>&1 || note "soak: nothing fetched from $machine"
status=$(sed -n 's/.*\*\*\([A-Z ]*\)\*\*.*/\1/p' "$out/index.md" 2>/dev/null | head -n 1)
note "soak $minutes min on $machine: exit $code, ${status:-no result} ($out)"
exit "$code"
