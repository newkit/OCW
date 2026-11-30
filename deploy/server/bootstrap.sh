#!/bin/sh
# Sets up a plain Debian 13 machine as the OCW deploy server (spec 11.6,
# deploy/server/README.md). Idempotent: every step checks first and changes
# only what differs, so it can run again after any change of the kit.
#
#   bootstrap.sh plan  KIT     what apply would do (no change; runs without root)
#   bootstrap.sh apply KIT     do it (as root)
#   bootstrap.sh close-old-ports KIT
#                              sshd and the firewall on the new SSH port only
#                              (after a login on it was verified; as root)
#
# scripts/deploy-server.sh bootstrap MACHINE copies KIT (this script,
# files/ and files.list rendered on the coordinator from machines.toml,
# deploy.pub) to the machine, runs `plan`, asks, then runs `apply` with
# sudo, logs in on the new SSH port and runs `close-old-ports`.
#
# KIT/site.env: OCW_DATA_ROOT, OCW_SERVICE_USER, OCW_DEPLOY_USER,
# OCW_SSH_PORT (the port sshd listens on afterwards), OCW_SSH_OLD_PORTS
# (ports kept open until close-old-ports, e.g. 22), OCW_VOICE.
# OCW_BOOTSTRAP_SKIP: words of steps to leave out (packages, ssh, firewall,
# services) – for the container test only.
set -eu

mode=${1:?usage: bootstrap.sh plan|apply|close-old-ports KIT}
kit=${2:?usage: bootstrap.sh plan|apply|close-old-ports KIT}
kit=$(cd "$kit" && pwd)
# shellcheck disable=SC1091
. "$kit/site.env"
root=$OCW_DATA_ROOT
svc=$OCW_SERVICE_USER
dep=$OCW_DEPLOY_USER
port=$OCW_SSH_PORT
old=${OCW_SSH_OLD_PORTS:-}
skip=" ${OCW_BOOTSTRAP_SKIP:-} "
plan=0
[ "$mode" = plan ] && plan=1
case "$mode" in plan|apply|close-old-ports) ;; *) echo "unknown mode $mode" >&2; exit 2 ;; esac
if [ "$plan" = 0 ] && [ "$(id -u)" != 0 ]; then echo "bootstrap.sh $mode must run as root (sudo)" >&2; exit 1; fi
changes=0

say() { printf '%s\n' "$*"; }
# step TEXT: "[ok]" when nothing to do; "[do]" (plan) or "[done]" (apply).
ok() { say "[ok]   $*"; }
todo() { changes=$((changes + 1)); if [ "$plan" = 1 ]; then say "[do]   $*"; else say "[done] $*"; fi; }
skipped() { case "$skip" in *" $1 "*) say "[skip] $1 (OCW_BOOTSTRAP_SKIP)"; return 0 ;; esac; return 1; }
run() { if [ "$plan" = 0 ]; then "$@"; fi; }

# The SSH ports sshd listens on (and the firewall lets in) in this mode.
if [ "$mode" = close-old-ports ]; then ports=$port; else ports=$(printf '%s\n' "$port" $old | awk '!s[$0]++' | tr '\n' ' '); fi
ports=$(printf '%s' "$ports" | sed 's/ *$//')

listening() { ss -ltnH "sport = :$1" 2>/dev/null | grep -q .; }

# --- 1. Packages ----------------------------------------------------------
pkgs="dbus caddy nftables fail2ban unattended-upgrades apt-listchanges rsync curl openssl python3 ca-certificates logrotate sudo iproute2"
if ! skipped packages && [ "$mode" != close-old-ports ]; then
  missing=""
  for p in $pkgs; do
    dpkg-query -W -f='${Status}' "$p" 2>/dev/null | grep -q 'install ok installed' || missing="$missing $p"
  done
  if [ -n "$missing" ]; then
    todo "install packages:$missing"
    run env DEBIAN_FRONTEND=noninteractive apt-get update -q
    # shellcheck disable=SC2086
    run env DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends $missing
  else
    ok "packages ($pkgs)"
  fi
  # The system bus: systemctl without root (the health report, the dashboard's poll).
  if systemctl is-active dbus >/dev/null 2>&1; then ok "dbus running"; else
    todo "start dbus (systemctl for the health report without root)"
    run systemctl start dbus.socket dbus.service || true
  fi
fi

if [ "$mode" != close-old-ports ]; then
# --- 2. Users -------------------------------------------------------------
if id "$svc" >/dev/null 2>&1; then ok "service user $svc"; else
  todo "create the service user $svc (system, no login, home $root/home)"
  run useradd --system --user-group --home-dir "$root/home" --no-create-home --shell /usr/sbin/nologin "$svc"
fi
if [ "$dep" != root ]; then
  if id "$dep" >/dev/null 2>&1; then ok "deploy user $dep"; else
    todo "create the deploy user $dep (ssh login with the coordinator's key; sudo only for the kit's services)"
    run useradd --create-home --shell /bin/bash "$dep"
  fi
  home=$(getent passwd "$dep" | cut -d: -f6); home=${home:-/home/$dep}
  if [ -f "$kit/deploy.pub" ]; then
    key=$(cat "$kit/deploy.pub")
    if [ -r "$home/.ssh/authorized_keys" ] && grep -qxF "$key" "$home/.ssh/authorized_keys"; then
      ok "the coordinator's public key is authorized for $dep"
    else
      todo "authorize the coordinator's public key for $dep"
      run install -d -m 0700 -o "$dep" -g "$dep" "$home/.ssh"
      if [ "$plan" = 0 ]; then printf '%s\n' "$key" >>"$home/.ssh/authorized_keys"; chown "$dep:$dep" "$home/.ssh/authorized_keys"; chmod 0600 "$home/.ssh/authorized_keys"; fi
    fi
  fi
fi

# --- 3. Directories -------------------------------------------------------
# owner mode path
dirs="root:root:0755:$root
$dep:$dep:0755:$root/server
$dep:$dep:0755:$root/server/bin
$dep:$dep:0755:$root/worlds
$dep:$dep:0755:$root/worlds/live
$dep:$dep:0755:$root/config
$dep:$dep:0755:$root/kit
$dep:$dep:0700:$root/incoming
$dep:$dep:0755:$root/www
$dep:$dep:0755:$root/www/art
$dep:$dep:0755:$root/www/art/site
$dep:$dep:0755:$root/www/art/files
$dep:$dep:0755:$root/www/art/pictures
$dep:$dep:0755:$root/www/files
$dep:$dep:0755:$root/www/files/releases
$dep:$dep:0755:$root/www/files/worlds
$svc:$svc:0755:$root/state
$dep:$dep:0755:$root/state/syncs
$svc:$svc:0700:$root/tls
$svc:$svc:0750:$root/home
root:$dep:0750:$root/backups
root:root:0755:/etc/ocw
root:root:0755:/usr/local/lib/ocw"
while IFS=: read -r o g m d; do
  [ -n "$d" ] || continue
  if [ -d "$d" ] && [ "$(stat -c '%U:%G:0%a' "$d" 2>/dev/null)" = "$o:$g:$m" ]; then continue; fi
  todo "directory $d ($o:$g $m)"
  run install -d -o "$o" -g "$g" -m "$m" "$d"
done <<EOF_DIRS
$dirs
EOF_DIRS
ok "directories under $root"

# --- 4. Files (rendered from machines.toml on the coordinator) -------------
# files.list: PATH MODE OWNER GROUP [keep]; the content is KIT/files/PATH.
# keep: installed only when missing (secrets.env: never overwritten).
while read -r path fmode owner group flag; do
  case "$path" in ''|'#'*) continue ;; esac
  src=$kit/files$path
  [ -f "$src" ] || { echo "kit: $src missing" >&2; exit 1; }
  if [ "${flag:-}" = keep ] && [ -e "$path" ]; then
    ok "$path (kept as it is)"; continue
  fi
  same=0
  if [ -r "$path" ] && cmp -s "$src" "$path" && [ "$(stat -c '%U:%G:0%a' "$path")" = "$owner:$group:$fmode" ]; then same=1; fi
  if [ "$same" = 1 ]; then ok "$path"; continue; fi
  case "$path" in
    /etc/sudoers.d/*) if [ "$plan" = 0 ] && ! visudo -cqf "$src"; then echo "kit: $path does not pass visudo" >&2; exit 1; fi ;;
  esac
  todo "install $path ($owner:$group $fmode)"
  run install -D -o "$owner" -g "$group" -m "$fmode" "$src" "$path"
  case "$path" in
    /etc/caddy/Caddyfile) echo caddy >>"$kit/.changed" ;;
    /etc/systemd/journald.conf.d/*) echo journald >>"$kit/.changed" ;;
    /etc/systemd/*) echo systemd >>"$kit/.changed" ;;
    /etc/fail2ban/*) echo fail2ban >>"$kit/.changed" ;;
    /etc/sysctl.d/*) echo sysctl >>"$kit/.changed" ;;
  esac
done <"$kit/files.list"

# --- 4b. acme.sh (the DNS challenge: OCW_ACME_CHALLENGE=dns-netcup) ---------
# A pinned release from GitHub, checked by SHA-256 before it is unpacked
# into /usr/local/lib/ocw/acme.sh (root-owned); no cron job of its own –
# ocw-acme.timer renews.
if [ "${OCW_ACME_CHALLENGE:-http}" = dns-netcup ]; then
  av=$OCW_ACME_SH_VERSION
  have=$(cat /usr/local/lib/ocw/acme.sh/.ocw-version 2>/dev/null || true)
  if [ "$have" = "$av" ] && [ -x /usr/local/lib/ocw/acme.sh/acme.sh ]; then ok "acme.sh $av"; else
    todo "install acme.sh $av (SHA-256 checked) into /usr/local/lib/ocw/acme.sh"
    if [ "$plan" = 0 ]; then
      t=$(mktemp -d)
      curl -fsSL --proto '=https' -o "$t/acme.tar.gz" "https://github.com/acmesh-official/acme.sh/archive/refs/tags/$av.tar.gz"
      echo "$OCW_ACME_SH_SHA256  $t/acme.tar.gz" | sha256sum -c --quiet - || { echo "acme.sh $av: checksum mismatch" >&2; rm -rf "$t"; exit 1; }
      tar -xzf "$t/acme.tar.gz" -C "$t"
      rm -rf /usr/local/lib/ocw/acme.sh.new
      mv "$t/acme.sh-$av" /usr/local/lib/ocw/acme.sh.new
      printf '%s\n' "$av" >/usr/local/lib/ocw/acme.sh.new/.ocw-version
      chown -R root:root /usr/local/lib/ocw/acme.sh.new
      chmod -R go-w /usr/local/lib/ocw/acme.sh.new
      rm -rf /usr/local/lib/ocw/acme.sh
      mv /usr/local/lib/ocw/acme.sh.new /usr/local/lib/ocw/acme.sh
      rm -rf "$t"
    fi
  fi
fi
fi

# --- 5. SSH on its port ---------------------------------------------------
# sshd listens on $ports: the new port and, until close-old-ports, the old
# ones. Debian 13 runs ssh.service (sshd_config.d drop-in); when ssh.socket
# is in use instead, the port is a ListenStream of the socket unit.
if ! skipped ssh; then
  socket=0
  if systemctl is-enabled ssh.socket >/dev/null 2>&1 || systemctl is-active ssh.socket >/dev/null 2>&1; then socket=1; fi
  if [ "$socket" = 1 ]; then
    conf=/etc/systemd/system/ssh.socket.d/ocw-port.conf
    want=$(printf '[Socket]\n# scripts/deploy-server.sh bootstrap (deploy/server): the SSH ports\nListenStream=\n'; for p in $ports; do printf 'ListenStream=%s\n' "$p"; done)
  else
    conf=/etc/ssh/sshd_config.d/ocw-port.conf
    want=$(printf '# scripts/deploy-server.sh bootstrap (deploy/server): the SSH ports\n'; for p in $ports; do printf 'Port %s\n' "$p"; done)
  fi
  if [ "$ports" = 22 ] && [ ! -e "$conf" ]; then
    ok "sshd on port 22 (default)"
  elif [ -r "$conf" ] && [ "$(cat "$conf")" = "$want" ]; then
    ok "sshd on port(s) $ports ($conf)"
  else
    todo "sshd on port(s) $ports ($conf)"
    if [ "$plan" = 0 ]; then
      mkdir -p "$(dirname "$conf")"
      [ -e "$conf" ] && cp -p "$conf" "$conf.ocw-prev"
      printf '%s\n' "$want" >"$conf.new"
      mv "$conf.new" "$conf"
      if [ "$socket" = 1 ]; then
        systemctl daemon-reload
        # The socket cannot be restarted while ssh.service holds it; open
        # sessions survive (Debian's ssh.service has KillMode=process).
        systemctl stop ssh.service 2>/dev/null || true
        systemctl restart ssh.socket
      else
        if ! sshd -t; then
          echo "sshd -t failed: the previous $conf is back" >&2
          if [ -e "$conf.ocw-prev" ]; then mv "$conf.ocw-prev" "$conf"; else rm -f "$conf"; fi
          exit 1
        fi
        systemctl reload ssh 2>/dev/null || systemctl reload sshd
      fi
      sleep 1
      for p in $ports; do
        listening "$p" || { echo "sshd does not listen on $p after the change" >&2; exit 1; }
      done
    fi
  fi
fi

# --- 6. Firewall (nftables) -----------------------------------------------
# Safety: the rules only go in when sshd listens on every SSH port they
# open (so the session keeps a way in); established connections stay.
if ! skipped firewall; then
  for f in ufw firewalld; do
    if systemctl is-active "$f" >/dev/null 2>&1; then echo "$f is active: turn it off first (the kit uses nftables)" >&2; exit 1; fi
  done
  rules=$(sed "s/@SSH_PORTS@/$(printf '%s' "$ports" | sed 's/ /, /g')/" "$kit/nftables.conf.in")
  web="HTTPS TCP $(sed -n 's/.*tcp dport { \([0-9, ]*\) } accept.*/\1/p' "$kit/nftables.conf.in" | head -n 1)"
  grep -q '^[[:space:]]*udp dport 443 accept' "$kit/nftables.conf.in" && web="$web, UDP 443"
  if [ -r /etc/nftables.conf ] && [ "$(cat /etc/nftables.conf)" = "$rules" ] && systemctl is-active nftables >/dev/null 2>&1; then
    ok "firewall (nftables): SSH $ports, $web, game UDP 47800/47801, voice TCP 7880/7881 UDP 7882"
  else
    todo "firewall (nftables): SSH $ports, $web, game UDP 47800/47801, voice TCP 7880/7881 UDP 7882"
    if [ "$plan" = 0 ]; then
      for p in $ports; do
        listening "$p" || { echo "refusing the firewall: sshd does not listen on $p" >&2; exit 1; }
      done
      printf '%s\n' "$rules" >/etc/nftables.conf.ocw-new
      nft -c -f /etc/nftables.conf.ocw-new
      [ -e /etc/nftables.conf ] && [ ! -e /etc/nftables.conf.ocw-orig ] && cp -p /etc/nftables.conf /etc/nftables.conf.ocw-orig
      install -m 0755 /etc/nftables.conf.ocw-new /etc/nftables.conf
      rm -f /etc/nftables.conf.ocw-new
      systemctl enable nftables >/dev/null 2>&1
      systemctl restart nftables
      # fail2ban keeps its own table: back after the flush.
      echo fail2ban >>"$kit/.changed"
    fi
  fi
fi

# --- 7. Services ----------------------------------------------------------
if ! skipped services && [ "$mode" != close-old-ports ]; then
  changed() { [ -f "$kit/.changed" ] && grep -qx "$1" "$kit/.changed"; }
  if [ "$plan" = 0 ]; then
    if changed systemd; then systemctl daemon-reload; fi
    if changed sysctl; then sysctl --system >/dev/null || echo "sysctl --system failed: the limits apply after the next boot" >&2; fi
    if changed journald; then systemctl restart systemd-journald || echo "journald did not restart: its limits apply after the next boot" >&2; fi
    if [ "${OCW_ACME_CHALLENGE:-http}" = dns-netcup ] && ! /usr/local/lib/ocw/ocw-acme ready >/dev/null 2>&1; then
      # No certificate yet: nothing to validate it with, and Caddy stays
      # stopped – nothing is served on 443 without a valid certificate.
      echo "no certificate yet: Caddy stays stopped until scripts/deploy-server.sh certs MACHINE"
      systemctl stop caddy 2>/dev/null || true
    elif [ -f /etc/caddy/Caddyfile ] && ! caddy validate --adapter caddyfile --config /etc/caddy/Caddyfile >/dev/null 2>&1; then
      caddy validate --adapter caddyfile --config /etc/caddy/Caddyfile || true
      echo "the Caddyfile does not validate" >&2; exit 1
    fi
  fi
  units="caddy fail2ban unattended-upgrades ocw-health.timer ocw-backup.timer"
  [ "${OCW_ACME_CHALLENGE:-http}" = dns-netcup ] && units="$units ocw-acme.timer"
  [ "${OCW_VOICE:-bundled}" = livekit ] && units="$units livekit"
  # The game server: enabled now, started once a bundle is deployed
  # (scripts/deploy-server.sh deploy restarts it).
  if [ -x "$root/server/current/ocw-server" ]; then units="$units ocw-server"
  elif systemctl is-enabled ocw-server >/dev/null 2>&1; then ok "service ocw-server enabled (starts with the first deploy)"
  else
    todo "enable ocw-server (starts with the first deploy)"
    run systemctl enable ocw-server >/dev/null 2>&1 || true
  fi
  for u in $units; do
    if [ "$u" = caddy ] && [ "${OCW_ACME_CHALLENGE:-http}" = dns-netcup ] && ! /usr/local/lib/ocw/ocw-acme ready >/dev/null 2>&1; then
      # Started by ocw-acme once the certificate is there.
      if systemctl is-enabled caddy >/dev/null 2>&1; then ok "service caddy enabled (starts with the first certificate)"
      else todo "enable caddy (starts with the first certificate)"; run systemctl enable caddy >/dev/null 2>&1 || true; fi
      continue
    fi
    if systemctl is-enabled "$u" >/dev/null 2>&1 && systemctl is-active "$u" >/dev/null 2>&1; then ok "service $u"; else
      todo "enable and start $u"
      run systemctl enable --now "$u" || true
    fi
  done
  if [ "$plan" = 0 ]; then
    if changed caddy || changed systemd; then
      if [ "${OCW_ACME_CHALLENGE:-http}" = dns-netcup ] && ! /usr/local/lib/ocw/ocw-acme ready >/dev/null 2>&1; then
        systemctl stop caddy 2>/dev/null || true
      else
        systemctl reload caddy || systemctl restart caddy || echo "caddy did not start: journalctl -u caddy" >&2
      fi
    fi
    if changed fail2ban; then systemctl restart fail2ban || true; fi
  fi
fi
rm -f "$kit/.changed"

if [ "$plan" = 1 ]; then
  say "plan: $changes change(s)"
else
  say "$mode: $changes change(s) made"
fi
