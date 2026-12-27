#!/usr/bin/env bash
# What GitHub says about main (spec 11.2 *GitHub's CI is watched*): per
# workflow of .github/workflows/ the latest finished run, since when it fails
# and the failing jobs with their first error lines. See scripts/ci_status.py.
#   scripts/ci-status.sh                       plain words
#   scripts/ci-status.sh --json                for the build dashboard
#   scripts/ci-status.sh --quiet               the exit code only
#   scripts/ci-status.sh --since-landing SHA   only the runs of that commit
# Exit: 0 all passed, 1 one failed, 2 GitHub could not be asked,
#       3 (--since-landing) not finished yet,
#       4 no runner: nothing failed, but jobs never got a machine at GitHub.
# With a result of scripts/ci-mac-local.sh such a run is 0 (passed there) or
# 1 (failed there).
set -euo pipefail
PYTHONDONTWRITEBYTECODE=1 exec python3 "$(dirname "$0")/ci_status.py" "$@"
