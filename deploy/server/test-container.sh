#!/usr/bin/env bash
# The deploy server's bootstrap in a Debian 13 container with systemd
# (spec 11.6), on a build machine with podman (leela) – never on deb:
#
#   scripts/remote.sh leela run deploy/server/test-container.sh [service|socket]
#
# Renders the kit from machines.example.toml's deploy entry (SSH port 2222,
# first contact on 22), then in a fresh container:
#   1. `plan` as an unprivileged user: lists the changes, changes nothing
#   2. `apply` as root: packages, users, directories, files, sshd on 22 and
#      2222, the firewall (nftables), the services; the Caddyfile validated
#   3. a key login on 2222, then `close-old-ports`: sshd on 2222 only, the
#      firewall without 22
#   4. `apply` again: nothing left to change (idempotent)
# `socket` runs it with ssh.socket instead of ssh.service (the port as the
# socket's ListenStream). Also `caddy validate` of the Caddyfile with the
# upstream caddy image. Needs podman and network (Debian mirrors, images).
#
# `accounts [BIN]` (spec 9.2 H2): the bootstrap (without the SSH and
# firewall steps), then accounts-setup: plan, apply, PostgreSQL on its
# socket only (no TCP port), peer authentication only (the service user
# gets in without a password, others not), the migrations from empty
# (with BIN – an ocw-server built here – the real service runs them at its
# start under its hardened unit and answers its discovery with the /id
# issuer; without it psql applies the same files), made-up rows, the
# backup refused without an age key, then with a test key: backup ->
# decrypt -> restore -> the same rows, the restore test, apply again
# changes nothing.
set -euo pipefail
cd "$(dirname "$0")/../.."
mode=${1:-service}
if [ "$mode" = accounts ]; then exec deploy/server/test-container-accounts.sh "${2:-}"; fi
work=$(mktemp -d "${TMPDIR:-/var/tmp}/ocw-deploy-ct.XXXXXX")
name=ocw-deploy-test-$mode-$$
cleanup() { podman rm -f "$name" >/dev/null 2>&1 || true; rm -rf "$work"; }
trap cleanup EXIT
fail=0
check() { if [ "$1" = "$2" ]; then echo "ok   $3"; else echo "FAIL $3 (got '$1', want '$2')"; fail=1; fi; }

# A made-up entry like machines.example.toml's (config/ is never synced to
# the build machines): sshd moves from 22 to 2222.
mkdir -p "$work/config/ssh"
cat >"$work/config/machines.toml" <<'EOF'
[[machine]]
name = "deploy"
os = "linux"
roles = ["deploy"]
host = "deploy.test"
port = 2222
user = "ocw"
identity_file = "key"
bootstrap_user = "root"
bootstrap_port = 22
data_root = "/srv/ocw"
service_user = "ocw-server"
game_domain = "play.example.org"
art_domain = "art.example.org"
files_domain = "files.example.org"
acme_email = "admin@example.org"
EOF
OCW_DEPLOY_CONFIG=$work/config python3 deploy/server/deploy_server.py render deploy "$work/kit" >/dev/null
ssh-keygen -q -t ed25519 -N "" -C test -f "$work/key"
cut -d' ' -f1,2 "$work/key.pub" | sed 's/$/ ocw-deploy/' >"$work/kit/deploy.pub"

cat >"$work/Containerfile" <<'EOF'
FROM docker.io/library/debian:13
RUN apt-get update -q && DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends \
      systemd systemd-sysv openssh-server openssh-client sudo python3 iproute2 ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && useradd -m admin && systemctl enable ssh.service \
 && systemctl mask systemd-logind.service getty.target console-getty.service
STOPSIGNAL SIGRTMIN+3
CMD ["/sbin/init"]
EOF
podman build -q -t ocw-deploy-test:13 -f "$work/Containerfile" "$work" >/dev/null
podman run -d --name "$name" --systemd=always --cap-add NET_ADMIN,NET_RAW,AUDIT_WRITE,SYS_ADMIN \
  ocw-deploy-test:13 >/dev/null
X() { podman exec "$name" "$@"; }
for _ in $(seq 60); do
  st=$(X systemctl is-system-running 2>/dev/null || true)
  case "$st" in running|degraded) break ;; esac
  sleep 1
done
if [ "$mode" = socket ]; then
  X sh -c 'systemctl disable --now ssh.service >/dev/null 2>&1; systemctl enable --now ssh.socket >/dev/null 2>&1'
fi
podman cp "$work/kit" "$name:/root/ocw-kit"
X sh -c 'cp -r /root/ocw-kit /home/admin/ocw-kit && chown -R admin /home/admin/ocw-kit'

echo "== plan (as an unprivileged user)"
X su admin -s /bin/sh -c 'sh ~/ocw-kit/bootstrap.sh plan ~/ocw-kit' | tee "$work/plan.log" | grep -v '^\[ok\]' | head -n 12
check "$(grep -c '^\[do\]' "$work/plan.log" | awk '{ print ($1 > 10) }')" 1 "plan lists the changes"
check "$(X sh -c 'id ocw-server >/dev/null 2>&1 && echo made || echo none')" none "plan changed nothing"

echo "== apply"
X sh /root/ocw-kit/bootstrap.sh apply /root/ocw-kit | tee "$work/apply.log"
check "$(tail -n 1 "$work/apply.log" | grep -c 'change(s) made')" 1 "apply finished"
check "$(X sh -c 'for p in 22 2222; do ss -ltnH "sport = :$p" | grep -q . && echo 1 || echo 0; done' | tr '\n' ' ')" "1 1 " \
  "sshd on 22 and 2222 before the switch"
check "$(X nft list ruleset 2>/dev/null | grep -c 'tcp dport { 22, 2222 }\|tcp dport { 2222, 22 }')" 1 "firewall lets in both SSH ports"
check "$(X caddy validate --adapter caddyfile --config /etc/caddy/Caddyfile >/dev/null 2>&1 && echo valid)" valid \
  "the rendered Caddyfile validates with Debian's caddy"
check "$(X sh -c 'id -u ocw-server >/dev/null && id -u ocw >/dev/null && echo users')" users "service and deploy users"
check "$(X stat -c '%U %a' /etc/ocw/secrets.env)" "root 640" "secrets.env root:SERVICE 0640"
check "$(X stat -c '%U:%G %a' /srv/ocw/tls)" "ocw-server:ocw-server 700" "tls/ only for the service user"
check "$(X visudo -cqf /etc/sudoers.d/ocw-deploy && echo ok)" ok "sudoers drop-in valid"
for u in ocw-health.timer ocw-backup.timer fail2ban nftables; do
  check "$(X systemctl is-enabled "$u" 2>/dev/null)" enabled "$u enabled"
done
X sh -c 'systemctl start ocw-backup.service && ls /srv/ocw/backups/' | grep -q 'ocw-backup-' && echo "ok   backup made" ||
  { echo "FAIL backup"; fail=1; }
X sh -c 'systemctl start ocw-health.service; cat /srv/ocw/state/health.json' | python3 -c \
  'import json,sys; h=json.load(sys.stdin); assert h["services"].get("caddy") and "certs" in h; print("ok   health report", sorted(h["services"]))' ||
  { X cat /srv/ocw/state/health.json || true; echo "FAIL health report"; fail=1; }

echo "== login on 2222 with the deploy key, then close 22"
podman cp "$work/key" "$name:/root/testkey"
X sh -c 'chmod 600 /root/testkey; ssh -i /root/testkey -p 2222 -o StrictHostKeyChecking=no -o BatchMode=yes ocw@127.0.0.1 echo login-ok' \
  | grep -q login-ok && echo "ok   deploy user logs in on 2222" || { echo "FAIL login on 2222"; fail=1; }
X sh /root/ocw-kit/bootstrap.sh close-old-ports /root/ocw-kit | tail -n 3
check "$(X sh -c 'for p in 22 2222; do ss -ltnH "sport = :$p" | grep -q . && echo 1 || echo 0; done' | tr '\n' ' ')" "0 1 " \
  "after close-old-ports: sshd on 2222 only"
check "$(X nft list ruleset 2>/dev/null | grep -c 'tcp dport 2222 accept')/$(X nft list ruleset 2>/dev/null | grep -c 'dport { 22, 2222 }\|dport { 2222, 22 }')" 1/0 "firewall: SSH on 2222 only"

echo "== apply again (idempotent)"
X sh -c 'sed -i "s/^OCW_SSH_OLD_PORTS=.*/OCW_SSH_OLD_PORTS=\"\"/" /root/ocw-kit/site.env /root/ocw-kit/files/etc/ocw/site.env'
X sh /root/ocw-kit/bootstrap.sh apply /root/ocw-kit >"$work/again.log" || true
grep '^\[done\]' "$work/again.log" || true
check "$(tail -n 1 "$work/again.log")" "apply: 1 change(s) made" "second apply: only site.env (old ports gone) changes"
X sh /root/ocw-kit/bootstrap.sh apply /root/ocw-kit >"$work/third.log" || true
check "$(tail -n 1 "$work/third.log")" "apply: 0 change(s) made" "third apply: nothing to do"

echo "== caddy validate (upstream image)"
if podman run --rm -v "$work/kit/files/etc/caddy:/k:ro,Z" docker.io/library/caddy:2 \
     caddy validate --adapter caddyfile --config /k/Caddyfile >"$work/caddy.log" 2>&1; then
  echo "ok   Caddyfile validates with upstream caddy 2"
else
  tail -n 5 "$work/caddy.log"; echo "FAIL upstream caddy validate"; fail=1
fi
exit $fail
