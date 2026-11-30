#!/usr/bin/env bash
# PostgreSQL and the accounts service of the deploy kit in a Debian 13
# container with systemd (spec 9.2 H2), on a build machine with podman
# (leela) – never on deb or the deploy server:
#
#   scripts/remote.sh leela run 'deploy/server/test-container.sh accounts [BIN]'
#
# BIN: an ocw-server built on that machine (e.g. target/release/ocw-server);
# with it the real service starts under its unit, runs the migrations and
# answers its discovery. See test-container.sh for the steps.
set -euo pipefail
cd "$(dirname "$0")/../.."
bin=${1:-}
work=$(mktemp -d "${TMPDIR:-/var/tmp}/ocw-accounts-ct.XXXXXX")
name=ocw-accounts-test-$$
cleanup() { podman rm -f "$name" >/dev/null 2>&1 || true; rm -rf "$work"; }
trap cleanup EXIT
fail=0
check() { if [ "$1" = "$2" ]; then echo "ok   $3"; else echo "FAIL $3 (got '$1', want '$2')"; fail=1; fi; }

# A made-up entry (config/ is never synced to the build machines).
mkdir -p "$work/config/ssh"
cat >"$work/config/machines.toml" <<'EOF'
[[machine]]
name = "deploy"
os = "linux"
roles = ["deploy"]
host = "deploy.test"
port = 22
user = "ocw"
identity_file = "key"
bootstrap_user = "root"
data_root = "/srv/ocw"
service_user = "ocw-server"
game_domain = "play.example.org"
acme_email = "admin@example.org"
public_https_port = 44433
accounts = "on"
EOF
OCW_DEPLOY_CONFIG=$work/config python3 deploy/server/deploy_server.py render deploy "$work/kit" >/dev/null
python3 - "$work" <<'PY'
import sys
from pathlib import Path
sys.path.insert(0, "deploy/server")
import deploy_server as ds
work = Path(sys.argv[1])
ds.render_accounts(ds.load("deploy", work / "config"), work / "akit")
PY
cp -r services/accounts/migrations "$work/migrations"

cat >"$work/Containerfile" <<'EOF'
FROM docker.io/library/debian:13
RUN apt-get update -q && DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends \
      systemd systemd-sysv sudo python3 iproute2 ca-certificates curl \
 && rm -rf /var/lib/apt/lists/* \
 && useradd -m admin \
 && systemctl mask systemd-logind.service getty.target console-getty.service
STOPSIGNAL SIGRTMIN+3
CMD ["/sbin/init"]
EOF
podman build -q -t ocw-accounts-test:13 -f "$work/Containerfile" "$work" >/dev/null
podman run -d --name "$name" --systemd=always --cap-add NET_ADMIN,NET_RAW,AUDIT_WRITE,SYS_ADMIN \
  ocw-accounts-test:13 >/dev/null
X() { podman exec "$name" "$@"; }
for _ in $(seq 60); do
  st=$(X systemctl is-system-running 2>/dev/null || true)
  case "$st" in running|degraded) break ;; esac
  sleep 1
done
podman cp "$work/kit" "$name:/root/ocw-kit"
podman cp "$work/akit" "$name:/root/ocw-accounts-kit"
podman cp "$work/migrations" "$name:/root/migrations"
X sh -c 'cp -r /root/ocw-accounts-kit /home/admin/ocw-accounts-kit && chown -R admin /home/admin/ocw-accounts-kit'

echo "== bootstrap (no SSH / firewall steps)"
X env OCW_BOOTSTRAP_SKIP="ssh firewall" sh /root/ocw-kit/bootstrap.sh apply /root/ocw-kit | tail -n 1

echo "== accounts-setup plan (as an unprivileged user)"
X su admin -s /bin/sh -c 'sh ~/ocw-accounts-kit/accounts-setup.sh plan ~/ocw-accounts-kit' >"$work/plan.log" 2>&1 || true
grep -v '^\[ok\]' "$work/plan.log" | head -n 14
check "$(grep -c '^\[do\]' "$work/plan.log" | awk '{ print ($1 > 5) }')" 1 "plan lists the changes"
check "$(X sh -c 'dpkg -s postgresql >/dev/null 2>&1 && echo installed || echo none')" none "plan changed nothing"

echo "== accounts-setup apply"
X sh /root/ocw-accounts-kit/accounts-setup.sh apply /root/ocw-accounts-kit | tee "$work/apply.log" | grep -v '^\[ok\]'
check "$(tail -n 1 "$work/apply.log" | grep -c 'change(s) made')" 1 "apply finished"
check "$(X systemctl is-active postgresql@17-main)" active "PostgreSQL 17 running"
check "$(X sh -c "ss -ltnpH | grep -c postgres" || true)" 0 "PostgreSQL listens on no TCP port"
check "$(X sh -c 'test -S /run/postgresql/.s.PGSQL.5432 && echo socket')" socket "its Unix socket"
check "$(X sh -c "runuser -u postgres -- psql -tAc 'SHOW data_directory'")" /srv/ocw/postgresql/17/main \
  "the data on the data root"
check "$(X sh -c "runuser -u postgres -- psql -tAc 'SHOW listen_addresses'")" "" "listen_addresses is empty"
check "$(X sh -c "runuser -u postgres -- psql -tAc \"SELECT rolpassword IS NULL FROM pg_authid WHERE rolname = 'ocw_accounts'\"")" t \
  "the role has no password"
url='postgres:///ocw?host=/run/postgresql&user=ocw_accounts'
check "$(X runuser -u ocw-accounts -- psql "$url" -tAc 'SELECT current_user')" ocw_accounts \
  "the service user gets in by peer authentication (no password)"
check "$(X sh -c "runuser -u admin -- psql '$url' -tAc 'SELECT 1' >/dev/null 2>&1 && echo in || echo refused")" refused \
  "another user is refused"
check "$(X sh -c "runuser -u ocw-accounts -- psql 'postgres:///ocw?host=127.0.0.1&user=ocw_accounts' -tAc 'SELECT 1' >/dev/null 2>&1 && echo in || echo refused")" refused \
  "no TCP connection"
check "$(X stat -c '%U:%G %a' /srv/ocw/accounts/keys)" "ocw-accounts:ocw-accounts 700" "keys folder only for the service"
check "$(X stat -c '%U:%G %a' /etc/ocw/accounts.toml)" "root:ocw-accounts 640" "accounts.toml"
check "$(X stat -c '%U:%G %a' /etc/ocw/accounts-secrets.env)" "root:root 600" "accounts-secrets.env root only"
check "$(X visudo -cqf /etc/sudoers.d/ocw-accounts && echo ok)" ok "sudoers drop-in valid"
check "$(X systemctl is-enabled ocw-accounts-backup.timer)" enabled "backup timer enabled"
check "$(X sh -c 'caddy validate --adapter caddyfile --config /etc/caddy/Caddyfile >/dev/null 2>&1 && echo valid')" valid \
  "the Caddyfile with the /id route validates"
check "$(X grep -c 'handle_path /id/\*' /etc/caddy/Caddyfile)" 1 "the /id route"

echo "== apply again (idempotent)"
X sh /root/ocw-accounts-kit/accounts-setup.sh apply /root/ocw-accounts-kit >"$work/again.log" 2>&1 || true
grep '^\[done\]' "$work/again.log" || true
check "$(tail -n 1 "$work/again.log")" "apply: 0 change(s) made" "second apply: nothing to do"
echo "== the migrations from empty"
if [ -n "$bin" ] && [ -x "$bin" ]; then
  # The unit's namespaces (ProtectSystem, PrivateDevices, …) are not allowed
  # inside the container (226/NAMESPACE): a test-only drop-in turns them
  # off here; on the deploy server the unit runs with all of them.
  X sh -c 'mkdir -p /etc/systemd/system/ocw-accounts.service.d && printf "%s\n" "[Service]" \
    "PrivateTmp=no" "PrivateDevices=no" "ProtectSystem=no" "ProtectHome=no" "ProtectKernelTunables=no" \
    "ProtectKernelModules=no" "ProtectKernelLogs=no" "ProtectControlGroups=no" "ProtectClock=no" \
    "ProtectHostname=no" "RestrictNamespaces=no" "ReadWritePaths=" \
    >/etc/systemd/system/ocw-accounts.service.d/container-test.conf && systemctl daemon-reload'
  X install -d -o ocw -g ocw /srv/ocw/accounts/bin/test
  podman cp "$bin" "$name:/srv/ocw/accounts/bin/test/ocw-server"
  X sh -c 'chmod 755 /srv/ocw/accounts/bin/test/ocw-server && ln -sfn bin/test /srv/ocw/accounts/current && systemctl restart ocw-accounts'
  for _ in $(seq 30); do X curl -fsS http://127.0.0.1:8480/.well-known/openid-configuration >"$work/disc.json" 2>/dev/null && break; sleep 1; done
  [ -s "$work/disc.json" ] || X systemctl status ocw-accounts --no-pager -l -n 25 || true
  check "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["issuer"])' "$work/disc.json" 2>/dev/null)" \
    "https://play.example.org:44433/id" "the service answers with the /id issuer"
  check "$(python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(all(v.startswith("https://play.example.org:44433/id/") for k, v in d.items() if k.endswith(("_endpoint", "_uri"))))' "$work/disc.json" 2>/dev/null)" \
    True "every endpoint under /id"
  check "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["ocw_providers"])' "$work/disc.json" 2>/dev/null)" \
    "[]" "Google and Strava not available (placeholders)"
  check "$(X runuser -u postgres -- psql -d ocw -tAc 'SELECT count(*) FROM _sqlx_migrations WHERE success')" \
    "$(ls services/accounts/migrations/*.sql | wc -l)" "the service ran every migration at its start"
  check "$(X sh -c 'ls /srv/ocw/accounts/keys/signing | wc -l | awk "{ print (\$1 > 0) }"')" 1 "signing key made on the server"
  check "$(X sh -c 'grep -il password /proc/$(systemctl show -p MainPID --value ocw-accounts)/environ >/dev/null 2>&1 && echo yes || echo no')" \
    no "no password in the service's environment"
else
  for f in "$work"/migrations/*.sql; do
    X runuser -u ocw-accounts -- psql "$url" -q -v ON_ERROR_STOP=1 -f "/root/migrations/$(basename "$f")" >/dev/null
  done
  echo "ok   migrations applied by psql as the service user (no BIN given)"
fi
X runuser -u ocw-accounts -- psql "$url" -q -v ON_ERROR_STOP=1 -c "
  INSERT INTO accounts VALUES ('acc-ada', 'Ada Rider', 1), ('acc-bea', 'Bea Climber', 2);
  INSERT INTO identities (provider, subject, account, name, email, linked_at) VALUES
    ('google', 'g-1', 'acc-ada', 'Ada Rider', 'ada@example.org', 1),
    ('strava', 's-2', 'acc-bea', 'Bea Climber', NULL, 2);"
check "$(X runuser -u ocw-accounts -- psql "$url" -tAc 'SELECT count(*) FROM accounts')" 2 "made-up rows written"

echo "== the encrypted backup"
X sh -c '/usr/local/lib/ocw/ocw-accounts-backup backup >/dev/null 2>&1; echo $?' >"$work/rc"
check "$(cat "$work/rc")" 3 "backup refused while the age key is a placeholder"
check "$(X sh -c 'ls /srv/ocw/backups/ | grep -c "^ocw-accounts-" || true')" 0 "no backup file made"
X sh -c '/usr/local/lib/ocw/ocw-accounts-backup restore-test' | tee "$work/rt.log"
check "$(grep -c 'the same as the live database' "$work/rt.log")" 1 "restore test without a key"
X sh -c 'age-keygen -o /root/test-age.key 2>/dev/null && age-keygen -y /root/test-age.key >/etc/ocw/backup-age-recipients'
X systemctl start ocw-accounts-backup.service
f=$(X sh -c 'ls -1 /srv/ocw/backups/ | grep "^ocw-accounts-.*\.tar\.age$" | tail -n 1')
check "$([ -n "$f" ] && echo made)" made "backup made with the key"
check "$(X stat -c '%U:%G %a' "/srv/ocw/backups/$f")" "root:ocw 640" "backup root:DEPLOY 0640"
check "$(X sh -c "head -c 21 /srv/ocw/backups/$f")" "age-encryption.org/v1" "the backup is age-encrypted"
check "$(X sh -c "grep -c 'Ada Rider' /srv/ocw/backups/$f || true")" 0 "no plain text in the backup"
check "$(X sh -c 'ls -A /srv/ocw/backups/ | grep -c "^\.accounts-work" || true')" 0 "no unencrypted dump left"
X sh -c "mkdir -p /root/r && age -d -i /root/test-age.key /srv/ocw/backups/$f | tar -xf - -C /root/r"
check "$(X sh -c 'ls /root/r | sort | tr "\n" " "')" "accounts.toml keys ocw.dump rows.txt " "the backup holds dump, rows, keys, config"
X sh -c 'runuser -u postgres -- createdb ocw_from_backup && runuser -u postgres -- pg_restore --no-owner -d ocw_from_backup </root/r/ocw.dump'
q="SELECT string_agg(id || ':' || display_name, ',' ORDER BY id) FROM accounts"
check "$(X runuser -u postgres -- psql -d ocw_from_backup -tAc "$q")" "$(X runuser -u postgres -- psql -d ocw -tAc "$q")" \
  "backup -> decrypt -> restore: the same rows"
check "$(X runuser -u postgres -- psql -d ocw_from_backup -tAc 'SELECT count(*) FROM identities')" 2 "the identities too"

exit $fail
