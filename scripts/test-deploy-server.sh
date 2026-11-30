#!/usr/bin/env bash
# Tests of the deploy server kit and the deploy role (spec 11.6), without a
# server: the kit's unit tests (machine entry, rendering, checksums, the
# server-side helper, transfers against a local directory with a fake ssh
# and rsync that check the SSH port), the dashboard side (role exclusion in
# scheduling, janitor, remote-gc, battery; health poll), and shellcheck of
# the kit's scripts when shellcheck is installed. Part of `make test-unit`.
# The bootstrap in a Debian 13 container: deploy/server/test-container.sh
# (podman, on leela).
set -euo pipefail
cd "$(dirname "$0")/.."
fail=0
export PYTHONDONTWRITEBYTECODE=1
for t in deploy/server/test_deploy_server.py deploy/server/test_home.py tools/build-dashboard/test_deploy_servers.py; do
  if python3 "$t" >"${TMPDIR:-/var/tmp}/ocw-deploy-test.$$.log" 2>&1; then
    echo "ok   $t ($(sed -n 's/^Ran \([0-9]*\) tests.*/\1/p' "${TMPDIR:-/var/tmp}/ocw-deploy-test.$$.log") tests)"
  else
    cat "${TMPDIR:-/var/tmp}/ocw-deploy-test.$$.log"; echo "FAIL $t"; fail=1
  fi
done
rm -f "${TMPDIR:-/var/tmp}/ocw-deploy-test.$$.log"
if command -v shellcheck >/dev/null; then
  if shellcheck -S warning deploy/server/bootstrap.sh deploy/server/kit/ocw-start deploy/server/kit/ocw-backup \
       deploy/server/kit/ocw-secret deploy/server/kit/ocw-mail deploy/server/mail-setup.sh \
       deploy/server/accounts-setup.sh deploy/server/kit/ocw-accounts-backup deploy/server/kit/ocw-caddy-route \
       deploy/server/test-container.sh scripts/deploy-server.sh; then
    echo "ok   shellcheck"
  else
    echo "FAIL shellcheck"; fail=1
  fi
else
  echo "skip shellcheck (not installed)"
fi
exit $fail
