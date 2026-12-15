#!/usr/bin/env bash
# The full check of this tree, split across the build machines and run in
# parallel, with a record per tree hash so a merge that adds nothing new is
# not checked twice (spec 11.2 *Faster merges*). See scripts/merge_check.py
# (or --help) for the parts, the machine plan and the skip rule.
#   scripts/merge-check.sh                 a branch's own check (its checkouts)
#   scripts/merge-check.sh --merge         a merge agent's check (warm REPO-merge
#                                          checkout, merge slot, normal priority)
#   scripts/merge-check.sh --plan          the decision and the plan only
#   scripts/merge-check.sh --force         the full check whatever the records say
set -euo pipefail
cd "$(dirname "$0")/.."
PYTHONDONTWRITEBYTECODE=1 exec python3 scripts/merge_check.py "$@"
