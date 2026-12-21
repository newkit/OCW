#!/usr/bin/env bash
# Merge a region's signed version into the earth root on marge (spec 4.7.5
# *E4b – built*): marge merges and signs the earth root, one merge at a
# time (the lock in the earth folder; decided 2026-12-20). Run from deb:
#
#   scripts/earth-merge.sh REGION_DIR NAME [MORE ARGS of `world-builder earth merge`]
#
#   REGION_DIR  the region's signed version folder ON MARGE (the `grid-root`
#               output: root.json, manifests/, the files), e.g.
#               ~/ocw-two-pass/blackforest-north/site/grid/2026.12.20
#   NAME        the region's name in the earth root (black-forest-north)
#   MORE ARGS   e.g. --contracts DIR --osm 2026-12-14 --dem "DGM1 BW"
#               --wait 600 (wait for a merge that holds the lock)
#
# Environment:
#   OCW_EARTH_DIR   the earth folder on marge (default ~/ocw-earth)
#   OCW_EARTH_KEY   the signing key on marge (default the preview test key
#                   of the two-pass configs; never printed)
#   OCW_EARTH_TEST_MACHINE=M  run on M instead of marge – tests and trial
#                   folders only: the merge gets --anywhere (its earth root
#                   is not the one marge signs)
#
# The merge runs in the fixed checkout OCW-earth on marge (`remote.sh run`
# with OCW_REMOTE_CHECKOUT=earth), with OCW_EARTH_SIGNER=marge; the
# world-builder refuses to merge anywhere else without --anywhere.
set -euo pipefail
cd "$(dirname "$0")/.."
REGION=${1:?usage: earth-merge.sh REGION_DIR NAME [ARGS...]}
NAME=${2:?usage: earth-merge.sh REGION_DIR NAME [ARGS...]}
shift 2
MACHINE=marge
EXTRA=()
if [ -n "${OCW_EARTH_TEST_MACHINE:-}" ] && [ "$OCW_EARTH_TEST_MACHINE" != marge ]; then
  MACHINE=$OCW_EARTH_TEST_MACHINE
  EXTRA=(--anywhere)
  echo "earth-merge: TEST run on $MACHINE (--anywhere): not the earth root marge signs" >&2
fi
for a in "$@"; do
  case $a in
    --anywhere) [ "$MACHINE" = marge ] || continue
      echo "earth-merge: --anywhere is for test machines (OCW_EARTH_TEST_MACHINE)" >&2; exit 2 ;;
  esac
done
EARTH=${OCW_EARTH_DIR:-'~/ocw-earth'}
KEY=${OCW_EARTH_KEY:-'~/.config/ocw/preview-keys/web-preview-2026.key'}
q() { printf '%q ' "$@"; }
# ~ expands on the remote side (left unquoted at the start of a path).
rpath() { case $1 in '~/'*) printf '"$HOME"/%q' "${1#\~/}" ;; *) printf '%q' "$1" ;; esac; }
SIGNER=marge
[ "$MACHINE" = marge ] || SIGNER=$MACHINE
CMD="OCW_EARTH_SIGNER=$SIGNER cargo run --release -q -p world-builder -- earth merge \
--earth $(rpath "$EARTH") --region $(rpath "$REGION") --name $(q "$NAME") --key $(rpath "$KEY") \
$(q "${EXTRA[@]+"${EXTRA[@]}"}" "$@")"
OCW_REMOTE_CHECKOUT=earth exec scripts/remote.sh "$MACHINE" run "$CMD"
