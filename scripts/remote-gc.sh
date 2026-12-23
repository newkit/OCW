#!/usr/bin/env bash
# Frees disk on the build machines (spec 11.2) by the cleanup rules of
# tools/build-dashboard/cleanup_rules.py – the rule set the dashboard's
# janitor applies by itself once a day; this is the same by hand.
#
#   scripts/remote-gc.sh [-v] [MACHINE...]     dry run: what would be freed
#   GC=1 scripts/remote-gc.sh [MACHINE...]     delete     (make remote-gc [GC=1])
#   scripts/remote-gc.sh --branch BRANCH [MACHINE...]       dry run
#   GC=1 scripts/remote-gc.sh --branch BRANCH [MACHINE...]  cleanup on merge
#                                         (make remote-gc-branch BRANCH=… [GC=1]):
#                                         copy BRANCH's test-output/ from every
#                                         reachable machine to this checkout's
#                                         test-output/ (+ the art collector), then
#                                         delete the WHOLE checkout there (not main,
#                                         HEAD, the warm checkouts, a busy one or
#                                         one synced within 1 h; data/ only under
#                                         1 GB, else it stays and is listed); a
#                                         failed copy keeps that checkout; the
#                                         coordinator runs it after merging or
#                                         abandoning a branch
#   scripts/remote-gc.sh --selftest MACHINE...   the real deletion on a scratch
#                                         checkout made for it
#   scripts/remote-gc.sh --help           the rules and their thresholds
#                                         (OCW_GC_* environment variables)
#
# A branch is finished when it is contained in an integration branch on origin
# (main, realism; OCW_GC_INTEGRATION_BRANCHES). Those branches themselves never
# are, and --branch refuses them.
#
# Besides <repo>-* the rules cover "loose" checkouts: folders remote.sh made
# next to the main one under another name (OCW_REMOTE_TREE, e.g.
# swipe-before-HEAD; proof: .ocw-sync/ and no .git). Only their target/ goes,
# after 24 h idle (OCW_GC_LOOSE_IDLE_H).
#
# Default: every machine of config/machines.toml; unreachable ones are
# skipped. Only machine names are printed, never hosts. Every deletion is
# logged to test-output/build-log/DAY/janitor.jsonl of the main checkout.
set -euo pipefail
cd "$(dirname "$0")/.."
PYTHONDONTWRITEBYTECODE=1 exec python3 tools/build-dashboard/remote_gc.py "$@"
