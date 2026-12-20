#!/usr/bin/env bash
# The merge queue (spec 11.2 *The merge queue*, *Batched merges*): a feature
# branch that passed its own check and is pushed is queued here, and the build
# dashboard merges the queue in batches (at most 6 branches, one merge commit
# each), checks the batch once and lands it. See scripts/merge_queue.py
# (or --help) for the state files, the events and the bisection hook.
#   scripts/merge-queue.sh add BRANCH         queue a pushed, checked branch
#   scripts/merge-queue.sh list | status      the queue (status: batch, events)
#   scripts/merge-queue.sh events [--branch B] the notifications (JSON lines)
#   scripts/merge-queue.sh remove BRANCH      take a branch out
set -euo pipefail
PYTHONDONTWRITEBYTECODE=1 exec python3 "$(dirname "$0")/merge_queue.py" "$@"
