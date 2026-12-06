#!/bin/sh
# PostgreSQL and the accounts service on the OCW deploy server (spec 9.2 H2,
# 11.6; deploy/server/README.md *Accounts*). Idempotent like bootstrap.sh:
# every step checks first and changes only what differs.
#
#   accounts-setup.sh plan  KIT    what apply would do (no change; runs without root)
#   accounts-setup.sh apply KIT    do it (as root)
#
# scripts/deploy-server.sh accounts-setup MACHINE copies KIT (this script,
# accounts.env, files/, files.list and pgfiles.list, rendered on the
# coordinator from machines.toml) to the machine, runs `plan`, asks, then
# runs `apply` with sudo. Needs the bootstrap (site.env, the deploy user,
# DATA_ROOT).
#
# What it sets up: PostgreSQL 17 from Debian with its data in
# DATA_ROOT/postgresql, listening only on its Unix socket (no TCP port at
# all, not even during the install: the cluster is created here, not by the
# package), peer authentication only (no password exists); the database
# `ocw` owned by the role `ocw_accounts`, which only the service user
# `ocw-accounts` reaches (pg_ident map); the unit ocw-accounts.service
# (started once a binary is deployed: accounts-deploy), its config and
# secrets file (placeholders until set-secret), the daily encrypted backup
# (ocw-accounts-backup.timer; age), the Caddy route /id/*; the portrait
# worker (spec 9.2.1 P4): Mesa's software Vulkan (lavapipe), its user
# `ocw-portrait`, its token file shared with ocw-accounts (made once, root
# 0600, never shown) and ocw-portrait.service (started once a bundle with
# ocw-portrait is deployed).
# OCW_ACCOUNTS_SKIP: words of steps to leave out (packages, services) – for
# the container test only.
set -eu

mode=${1:?usage: accounts-setup.sh plan|apply KIT}
kit=${2:?usage: accounts-setup.sh plan|apply KIT}
kit=$(cd "$kit" && pwd)
# shellcheck disable=SC1091
. "$kit/accounts.env"
root=$OCW_DATA_ROOT
dep=$OCW_DEPLOY_USER
svc=$OCW_ACCOUNTS_USER
psvc=${OCW_PORTRAIT_USER:-ocw-portrait}
ptoken=${OCW_PORTRAIT_TOKEN_FILE:-/etc/ocw/portrait-token.env}
ver=$OCW_PG_VERSION
db=$OCW_PG_DB
role=$OCW_PG_ROLE
skip=" ${OCW_ACCOUNTS_SKIP:-} "
plan=0
[ "$mode" = plan ] && plan=1
case "$mode" in plan|apply) ;; *) echo "unknown mode $mode" >&2; exit 2 ;; esac
if [ "$plan" = 0 ] && [ "$(id -u)" != 0 ]; then echo "accounts-setup.sh apply must run as root (sudo)" >&2; exit 1; fi
[ -r "${OCW_SITE_ENV:-/etc/ocw/site.env}" ] || { echo "accounts-setup: no /etc/ocw/site.env – run the bootstrap first" >&2; exit 1; }
changes=0
changed=""

say() { printf '%s\n' "$*"; }
ok() { say "[ok]   $*"; }
todo() { changes=$((changes + 1)); if [ "$plan" = 1 ]; then say "[do]   $*"; else say "[done] $*"; fi; }
run() { if [ "$plan" = 0 ]; then "$@"; fi; }
skipped() { case "$skip" in *" $1 "*) say "[skip] $1 (OCW_ACCOUNTS_SKIP)"; return 0 ;; esac; return 1; }
mark() { changed="$changed $1 "; }
was() { case "$changed" in *" $1 "*) return 0 ;; esac; return 1; }
pgdata=$root/postgresql/$ver/main
etc=/etc/postgresql/$ver/main
cluster=postgresql@$ver-main

# install_list LIST: PATH MODE OWNER GROUP [keep]; the content is KIT/files/PATH.
install_list() {
  while read -r path fmode owner group flag; do
    case "$path" in ''|'#'*) continue ;; esac
    src=$kit/files$path
    [ -f "$src" ] || { echo "kit: $src missing" >&2; exit 1; }
    if [ "${flag:-}" = keep ] && [ -e "$path" ]; then ok "$path (kept as it is)"; continue; fi
    if [ "$plan" = 1 ] && [ -e "$path" ] && [ ! -r "$path" ]; then
      say "[check] $path (not readable without root: compared when applied)"; continue
    fi
    if [ -r "$path" ] && cmp -s "$src" "$path" && [ "$(stat -c '%U:%G:0%a' "$path")" = "$owner:$group:$fmode" ]; then
      ok "$path"; continue
    fi
    todo "install $path ($owner:$group $fmode)"
    if [ "$plan" = 0 ]; then
      case "$path" in
        /etc/sudoers.d/*) visudo -cqf "$src" || { echo "kit: $path does not pass visudo" >&2; exit 1; } ;;
      esac
      install -D -o "$owner" -g "$group" -m "$fmode" "$src" "$path"
    fi
    case "$path" in
      /etc/systemd/*) mark systemd ;;
      /etc/ocw/accounts.toml|/etc/ocw/accounts-secrets.env) mark accounts ;;
      /etc/postgresql/*) mark postgres ;;
    esac
  done <"$1"
}

# --- 1. The cluster's place, before the package (no cluster made by it) ----
install_list "$kit/prefiles.list"

# --- 2. Packages -----------------------------------------------------------
# mesa-vulkan-drivers: lavapipe, the portrait worker's software Vulkan (9.2.1).
pkgs="postgresql postgresql-$ver age mesa-vulkan-drivers libvulkan1"
if ! skipped packages; then
  missing=""
  for p in $pkgs; do
    dpkg-query -W -f='${Status}' "$p" 2>/dev/null | grep -q 'install ok installed' || missing="$missing $p"
  done
  if [ -n "$missing" ]; then
    todo "install packages:$missing (Debian's PostgreSQL $ver; no cluster made by the package)"
    if [ "$plan" = 0 ]; then
      env DEBIAN_FRONTEND=noninteractive apt-get update -q
      # shellcheck disable=SC2086
      env DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends $missing
    fi
  else
    ok "packages ($pkgs)"
  fi
fi

# --- 3. The service user and directories ----------------------------------
if id "$svc" >/dev/null 2>&1; then ok "service user $svc"; else
  todo "create the service user $svc (system, no login, no home)"
  run useradd --system --user-group --home-dir /nonexistent --no-create-home --shell /usr/sbin/nologin "$svc"
fi
if id "$psvc" >/dev/null 2>&1; then ok "service user $psvc (the portrait worker)"; else
  todo "create the service user $psvc (the portrait worker: system, no login, no home)"
  run useradd --system --user-group --home-dir /nonexistent --no-create-home --shell /usr/sbin/nologin "$psvc"
fi
# owner group mode path (postgres exists once the package is in)
dirs="$dep:$dep:0755:$root/accounts
$dep:$dep:0755:$root/accounts/bin
$svc:$svc:0700:$root/accounts/keys
postgres:postgres:0700:$root/postgresql
root:$dep:0750:$root/backups"
while IFS=: read -r o g m d; do
  [ -n "$d" ] || continue
  if [ -d "$d" ] && [ "$(stat -c '%U:%G:0%a' "$d" 2>/dev/null)" = "$o:$g:$m" ]; then continue; fi
  todo "directory $d ($o:$g $m)"
  run install -d -o "$o" -g "$g" -m "$m" "$d"
done <<EOF_DIRS
$dirs
EOF_DIRS
ok "directories under $root/accounts and $root/postgresql"

# --- 4. Files (rendered from machines.toml on the coordinator) ------------
install_list "$kit/files.list"

# --- 4a. The portrait worker's token (spec 9.2.1 P4): made once, root 0600,
# read by systemd for ocw-accounts and ocw-portrait; never printed.
if [ -e "$ptoken" ]; then ok "$ptoken (kept as it is)"; else
  todo "make the portrait worker's token $ptoken (root 0600, random, not shown)"
  if [ "$plan" = 0 ]; then
    umask 077
    { printf '%s\n' "# The portrait worker's token (spec 9.2.1 P4): made by accounts-setup, shared by"
      printf '%s\n' "# ocw-accounts and ocw-portrait (systemd reads it as root). Never in git, never printed."
      printf 'OCW_PORTRAIT_TOKEN=%s\n' "$(head -c 32 /dev/urandom | base64 | tr -d '/+=\n')"
    } >"$ptoken"
    chown root:root "$ptoken"; chmod 0600 "$ptoken"
    mark accounts
  fi
fi

# --- 4b. The Caddy route /id/* – only that: the rest of the Caddyfile stays
# as it is, whoever rendered it (the bootstrap, the home page's home-sync).
cf=${OCW_CADDYFILE:-/etc/caddy/Caddyfile}
if [ -r "$cf" ]; then
  new=$kit/Caddyfile.new
  sh "$kit/ocw-caddy-route" "$cf" "$kit/caddy-route.txt" "$OCW_GAME_DOMAIN" >"$new"
  if cmp -s "$cf" "$new"; then ok "Caddy routes /id/*, /fonts/*, /ride/ in $cf"
  else
    todo "Caddy routes /id/*, /fonts/*, /ride/ in $cf (the accounts service, the fonts, the browser app; nothing else changes):"
    diff -u "$cf" "$new" | sed -n '3,$p' | grep '^[-+]' | sed 's/^/         /' || true
    if [ "$plan" = 0 ]; then
      cp -p "$cf" "$cf.ocw-pre-accounts"
      install -o root -g root -m 0644 "$new" "$cf"
      mark caddy
    fi
  fi
else
  echo "accounts-setup: no readable $cf – run the bootstrap first" >&2; exit 1
fi

# --- 5. The cluster: made here, socket only, peer only --------------------
if [ -f "$etc/postgresql.conf" ]; then ok "cluster $ver/main ($(sed -n "s/^data_directory = '\(.*\)'.*/\1/p" "$etc/postgresql.conf"))"
else
  todo "create the cluster $ver/main in $pgdata (UTF-8, not started yet)"
  if [ "$plan" = 0 ]; then
    pg_createcluster --datadir "$pgdata" --encoding UTF8 --locale C.UTF-8 "$ver" main -- --auth-local=peer --auth-host=reject >/dev/null
    mark postgres
  fi
fi
if [ "$plan" = 1 ] && [ ! -f "$etc/postgresql.conf" ]; then
  todo "PostgreSQL settings: conf.d/ocw.conf (listen_addresses = '', the socket only), pg_hba.conf (peer only), pg_ident.conf ($svc -> $role)"
else
  install_list "$kit/pgfiles.list"
fi
if ! skipped services; then
  if [ "$plan" = 0 ]; then
    systemctl enable --quiet "$cluster" 2>/dev/null || true
    if was postgres || ! systemctl is-active --quiet "$cluster"; then
      systemctl restart "$cluster"; say "[done] $cluster (re)started"
    else ok "$cluster running"; fi
    # Nothing on TCP: a PostgreSQL listening on a TCP port is stopped.
    sleep 1
    if ss -ltnpH 2>/dev/null | grep -q '"postgres"'; then
      echo "accounts-setup: PostgreSQL listens on a TCP port – stopping it" >&2; systemctl stop "$cluster"; exit 1
    fi
    [ -S /run/postgresql/.s.PGSQL.5432 ] || { echo "accounts-setup: no socket /run/postgresql/.s.PGSQL.5432" >&2; exit 1; }
    ok "PostgreSQL on its Unix socket only (no TCP port)"
  elif systemctl is-active --quiet "$cluster" 2>/dev/null; then ok "$cluster running"
  else todo "enable and start $cluster (then: no TCP listener checked)"; fi
fi

# --- 6. The role and the database (no password) ----------------------------
psql_q() { runuser -u postgres -- psql -X -q -t -A -v ON_ERROR_STOP=1 -c "$1"; }
if [ "$plan" = 1 ]; then
  say "[check] role $role (LOGIN, no password) and database $db owned by it (checked when applied)"
elif ! skipped services; then
  if [ "$(psql_q "SELECT 1 FROM pg_roles WHERE rolname = '$role'")" = 1 ]; then ok "role $role"; else
    psql_q "CREATE ROLE $role LOGIN" >/dev/null; say "[done] role $role (LOGIN, no password)"; changes=$((changes + 1))
  fi
  psql_q "ALTER ROLE $role PASSWORD NULL" >/dev/null
  if [ "$(psql_q "SELECT 1 FROM pg_database WHERE datname = '$db'")" = 1 ]; then ok "database $db"; else
    runuser -u postgres -- createdb --owner "$role" --encoding UTF8 "$db"
    say "[done] database $db (owner $role)"; changes=$((changes + 1))
  fi
  psql_q "REVOKE ALL ON DATABASE $db FROM PUBLIC" >/dev/null
fi

# --- 7. Services -----------------------------------------------------------
if ! skipped services; then
  if [ "$plan" = 0 ]; then
    if was systemd; then systemctl daemon-reload; fi
    if systemctl is-enabled --quiet ocw-accounts-backup.timer 2>/dev/null; then ok "ocw-accounts-backup.timer"
    else systemctl enable --now --quiet ocw-accounts-backup.timer; say "[done] ocw-accounts-backup.timer enabled (daily)"; fi
    if [ -x "$root/accounts/current/ocw-server" ]; then
      systemctl enable --quiet ocw-accounts
      if was accounts || was systemd || ! systemctl is-active --quiet ocw-accounts; then
        systemctl restart ocw-accounts; say "[done] ocw-accounts (re)started"
      else ok "ocw-accounts running"; fi
    else
      systemctl enable --quiet ocw-accounts; ok "ocw-accounts enabled (starts with the first accounts-deploy)"
    fi
    # The portrait worker: with a bundle that has it (accounts-deploy).
    if [ -x "$root/accounts/current/ocw-portrait" ]; then
      systemctl enable --quiet ocw-portrait
      if was accounts || was systemd || ! systemctl is-active --quiet ocw-portrait; then
        systemctl restart ocw-portrait; say "[done] ocw-portrait (re)started"
      else ok "ocw-portrait running"; fi
    else
      ok "ocw-portrait (enabled and started with the first bundle that has it)"
    fi
    if was caddy; then
      if caddy validate --adapter caddyfile --config /etc/caddy/Caddyfile >/dev/null 2>&1; then
        systemctl reload caddy && say "[done] caddy reloaded (the /id, /fonts and /ride routes)"
      else
        caddy validate --adapter caddyfile --config /etc/caddy/Caddyfile || true
        if [ -f /etc/caddy/Caddyfile.ocw-pre-accounts ]; then cp -p /etc/caddy/Caddyfile.ocw-pre-accounts /etc/caddy/Caddyfile; fi
        echo "accounts-setup: the Caddyfile does not validate – the previous one is back" >&2; exit 1
      fi
    fi
  else
    say "[plan] then: daemon-reload, ocw-accounts-backup.timer enabled, ocw-accounts and ocw-portrait enabled ((re)started when a binary is deployed), caddy validated and reloaded if its file changed"
  fi
fi

if [ "$plan" = 1 ]; then say "plan: $changes change(s)"; else say "apply: $changes change(s) made"; fi
