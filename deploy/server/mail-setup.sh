#!/bin/sh
# Outgoing mail on the OCW deploy server (spec 9.2 H4, 11.6;
# deploy/server/README.md *Mail: sending and receiving*): a send-only Postfix on the
# loopback interface – mail = "send": delivering itself with DKIM signing by
# OpenDKIM; mail = "relay": through the From domain's own mail service
# (SASL login, TLS required, sender rewritten, no DKIM milter here: the
# relay signs). Idempotent like bootstrap.sh: every step checks first and
# changes only what differs.
#
#   mail-setup.sh plan  KIT    what apply would do (no change; runs without root)
#   mail-setup.sh apply KIT    do it (as root)
#
# scripts/deploy-server.sh mail-setup MACHINE copies KIT (this script,
# mail.env, postconf.list, files/ and files.list, rendered on the
# coordinator from machines.toml) to the machine, runs `plan`, asks, then –
# relay: after putting the login into KIT/sasl_passwd (0600) – runs `apply`
# with sudo.
#
# KIT/mail.env: OCW_MAIL (send | relay), OCW_MAIL_DOMAIN (Postfix's host
# name), OCW_DKIM_SELECTOR, OCW_MAIL_FROM (the sender), OCW_MAIL_RELAY
# ([host]:port, relay only). KIT/sasl_passwd (apply, relay only; secret):
# installed as /etc/postfix/sasl_passwd (root 0600, postmap'd), then deleted
# from the kit – never printed, never compared in `plan` (no root there).
#
# Receiving (OCW_MAIL_IMAP = on; step 6): the user OCW_MAIL_IMAP_USER, the
# Maildir OCW_MAIL_DIR/inbox (0700), KIT/imap_password (apply; secret)
# installed as /etc/ocw/mail/imap-password (root 0600, the fetcher's systemd
# credential) and deleted from the kit, the timer ocw-mail-fetch.timer
# enabled and one fetch run. OCW_MAIL_IMAP = off: a running timer is
# disabled (the fetched mail is kept).
#
# What it never does: listen on anything but the loopback interface, relay
# for others, receive mail from outside, copy the DKIM private key off the
# machine or print it. The private key is made here (opendkim-genkey,
# RSA-2048) and readable only by root and the opendkim user; only its public
# half is written to /etc/ocw/mail/dkim-SELECTOR.txt (the DNS TXT value).
set -eu

mode=${1:?usage: mail-setup.sh plan|apply KIT}
kit=${2:?usage: mail-setup.sh plan|apply KIT}
kit=$(cd "$kit" && pwd)
# shellcheck disable=SC1091
. "$kit/mail.env"
domain=$OCW_MAIL_DOMAIN
sel=$OCW_DKIM_SELECTOR
mail=${OCW_MAIL:-send}
imap=${OCW_MAIL_IMAP:-off}
plan=0
[ "$mode" = plan ] && plan=1
case "$mode" in plan|apply) ;; *) echo "unknown mode $mode" >&2; exit 2 ;; esac
if [ "$plan" = 0 ] && [ "$(id -u)" != 0 ]; then echo "mail-setup.sh apply must run as root (sudo)" >&2; exit 1; fi
changed_postfix=0
changed_dkim=0
changed_imap=0

say() { printf '%s\n' "$*"; }
ok() { say "[ok]   $*"; }
todo() { if [ "$plan" = 1 ]; then say "[do]   $*"; else say "[done] $*"; fi; }
run() { if [ "$plan" = 0 ]; then "$@"; fi; }

# --- 1. Packages ----------------------------------------------------------
# Postfix's debconf answers first, so the install asks nothing and starts
# it on the loopback interface only ("Local only"); step 4 sets the rest.
# relay: libsasl2-modules has the client's PLAIN / LOGIN mechanisms.
if [ "$mail" = relay ]; then pkgs="postfix libsasl2-modules ca-certificates"
else pkgs="postfix opendkim opendkim-tools ca-certificates openssl"; fi
missing=""
for p in $pkgs; do
  dpkg-query -W -f='${Status}' "$p" 2>/dev/null | grep -q 'install ok installed' || missing="$missing $p"
done
if [ -n "$missing" ]; then
  todo "install packages:$missing (Postfix preseeded: local only, mail name $domain)"
  if [ "$plan" = 0 ]; then
    printf 'postfix postfix/main_mailer_type select Local only\npostfix postfix/mailname string %s\n' "$domain" \
      | debconf-set-selections
    env DEBIAN_FRONTEND=noninteractive apt-get update -q
    # shellcheck disable=SC2086
    env DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends $missing
  fi
  changed_postfix=1; changed_dkim=1
else
  ok "packages ($pkgs)"
fi

# --- 2. Files (rendered from machines.toml on the coordinator) -------------
# files.list: PATH MODE OWNER GROUP; the content is KIT/files/PATH. A file
# replaced for the first time is kept as PATH.ocw-orig.
while read -r path fmode owner group; do
  case "$path" in ''|'#'*) continue ;; esac
  src=$kit/files$path
  [ -f "$src" ] || { echo "kit: $src missing" >&2; exit 1; }
  case "$path" in
    /etc/sudoers.d/*) if [ "$plan" = 0 ] && ! visudo -cqf "$src"; then echo "kit: $path does not pass visudo" >&2; exit 1; fi ;;
  esac
  if [ -r "$path" ] && cmp -s "$src" "$path" && [ "$(stat -c '%U:%G:0%a' "$path")" = "$owner:$group:$fmode" ]; then
    ok "$path"; continue
  fi
  todo "install $path ($owner:$group $fmode)"
  if [ "$plan" = 0 ]; then
    if [ -f "$path" ] && [ ! -e "$path.ocw-orig" ]; then cp -p "$path" "$path.ocw-orig"; fi
    install -D -o "$owner" -g "$group" -m "$fmode" "$src" "$path"
  fi
  case "$path" in
    /etc/opendkim.conf) changed_dkim=1 ;;
    /etc/mailname|/etc/postfix/*) changed_postfix=1 ;;
    /etc/systemd/system/ocw-mail-fetch.*) changed_imap=1 ;;
  esac
done <"$kit/files.list"

# --- 3. The DKIM key (made here, never copied off) – send only ------------
# relay: the relay's login instead (secret: compared and installed as root,
# never printed).
if [ "$mail" = relay ]; then
  sasl=/etc/postfix/sasl_passwd
  if [ "$plan" = 1 ]; then
    if [ -e "$sasl.db" ]; then say "[check] the relay login in $sasl (root 0600; compared when applied, never shown)"
    else todo "the relay login for $OCW_MAIL_RELAY into $sasl (root 0600, postmap; never shown)"; fi
  else
    [ -s "$kit/sasl_passwd" ] || { echo "mail-setup: the relay login is missing in the kit (run it through scripts/deploy-server.sh mail-setup)" >&2; exit 1; }
    if [ -s "$sasl" ] && cmp -s "$kit/sasl_passwd" "$sasl" && [ -s "$sasl.db" ] \
       && [ "$(stat -c '%U:0%a' "$sasl")" = "root:0600" ] && [ "$(stat -c '%U:0%a' "$sasl.db")" = "root:0600" ]; then
      ok "the relay login in $sasl (root 0600)"
    else
      (umask 077; install -o root -g root -m 0600 "$kit/sasl_passwd" "$sasl" && postmap "hash:$sasl")
      chown root:root "$sasl.db"; chmod 0600 "$sasl.db"
      say "[done] the relay login for $OCW_MAIL_RELAY into $sasl (root 0600, postmap)"
      changed_postfix=1
    fi
    rm -f "$kit/sasl_passwd"
  fi
else
keydir=/etc/opendkim/keys/$domain
key=$keydir/$sel.private
pub=/etc/ocw/mail/dkim-$sel.txt
# The public record file says the key exists (the key's folder is not
# readable without root, so `plan` looks at this one).
if [ -s "$pub" ] && { [ "$plan" = 1 ] || [ -s "$key" ]; }; then
  ok "DKIM key $sel for $domain (RSA-2048; public record in $pub)"
else
  todo "make the DKIM key $sel for $domain (RSA-2048, $key: opendkim 0600) and its public record $pub"
  if [ "$plan" = 0 ]; then
    install -d -o root -g opendkim -m 0750 /etc/opendkim/keys
    install -d -o opendkim -g opendkim -m 0700 "$keydir"
    if [ ! -s "$key" ]; then
      opendkim-genkey -b 2048 -h sha256 -r -s "$sel" -d "$domain" -D "$keydir"
      chown opendkim:opendkim "$key" "$keydir/$sel.txt"
      chmod 0600 "$key"
    fi
    install -d -o root -g root -m 0755 /etc/ocw/mail
    p=$(openssl rsa -in "$key" -pubout -outform DER 2>/dev/null | openssl base64 -A)
    [ -n "$p" ] || { echo "mail-setup: no public key from $key" >&2; exit 1; }
    printf 'v=DKIM1; h=sha256; k=rsa; s=email; p=%s\n' "$p" >"$pub.tmp"
    chmod 0644 "$pub.tmp"; mv "$pub.tmp" "$pub"
    changed_dkim=1
  fi
fi
fi

# --- 4. Postfix: send only, loopback only ----------------------------------
# postconf.list: "NAME = VALUE" lines; each set only when it differs.
if command -v postconf >/dev/null 2>&1; then
  while IFS= read -r line; do
    case "$line" in ''|'#'*) continue ;; esac
    name=${line%% = *}; value=${line#* = }
    have=$(postconf -h "$name" 2>/dev/null || true)
    if [ "$have" = "$value" ]; then continue; fi
    todo "postfix $name = $value"
    run postconf -e "$name = $value"
    changed_postfix=1
  done <"$kit/postconf.list"
  ok "postfix main.cf settings ($(grep -c ' = ' "$kit/postconf.list") checked)"
else
  todo "postfix settings ($(grep -c ' = ' "$kit/postconf.list")) after the install"
  changed_postfix=1
fi
# The default sender's mailbox: bounces made here (a receiver refusing the
# mail during delivery) reach root's mailbox on this machine.
user=${OCW_MAIL_FROM%@*}
if [ -r /etc/aliases ] && grep -q "^$user:" /etc/aliases; then ok "alias $user -> root"; else
  todo "alias $user -> root in /etc/aliases (bounces of mail sent as $OCW_MAIL_FROM stay on this machine)"
  if [ "$plan" = 0 ]; then printf '%s: root\n' "$user" >>/etc/aliases; newaliases; fi
fi

# --- 5. Services -----------------------------------------------------------
if [ "$plan" = 0 ] && [ "$mail" = relay ]; then
  postfix check
  systemctl enable --quiet postfix
  # Our DKIM milter is off with the relay (Postfix no longer calls it); a
  # running OpenDKIM from mail = "send" is stopped, its key kept for later.
  if systemctl is-enabled --quiet opendkim 2>/dev/null || systemctl is-active --quiet opendkim 2>/dev/null; then
    systemctl disable --now --quiet opendkim; say "[done] opendkim stopped and disabled (the relay signs; key kept)"
  fi
  if [ "$changed_postfix" = 1 ] || ! systemctl is-active --quiet postfix; then
    systemctl restart postfix; say "[done] postfix (re)started"
  else ok "postfix running"; fi
  sleep 1
  bad=$(ss -ltnH 'sport = :25' | awk '{print $4}' | grep -vE '^(127\.0\.0\.1|\[::1\]|::1):25$' || true)
  if [ -n "$bad" ]; then echo "mail-setup: something listens on 25 beyond loopback – stopping postfix" >&2
    systemctl stop postfix; exit 1; fi
  ss -ltnH 'sport = :25' | grep -q . || { echo "mail-setup: postfix does not listen on 127.0.0.1:25" >&2; exit 1; }
  ok "listening on loopback only (SMTP 25); mail goes out through the relay $OCW_MAIL_RELAY"
elif [ "$plan" = 0 ]; then
  postfix check
  systemctl enable --quiet opendkim postfix
  if [ "$changed_dkim" = 1 ] || ! systemctl is-active --quiet opendkim; then
    systemctl restart opendkim; say "[done] opendkim (re)started"
  else ok "opendkim running"; fi
  if [ "$changed_postfix" = 1 ] || ! systemctl is-active --quiet postfix; then
    systemctl restart postfix; say "[done] postfix (re)started"
  else ok "postfix running"; fi
  # Nothing may listen on anything but loopback: SMTP 25 and the milter.
  sleep 1
  bad=$(ss -ltnH '( sport = :25 or sport = :8891 )' | awk '{print $4}' \
        | grep -vE '^(127\.0\.0\.1|\[::1\]|::1):(25|8891)$' || true)
  if [ -n "$bad" ]; then echo "mail-setup: something listens on 25 / 8891 beyond loopback – stopping postfix" >&2
    systemctl stop postfix; exit 1; fi
  ss -ltnH 'sport = :25' | grep -q . || { echo "mail-setup: postfix does not listen on 127.0.0.1:25" >&2; exit 1; }
  ss -ltnH 'sport = :8891' | grep -q . || { echo "mail-setup: opendkim does not listen on 127.0.0.1:8891" >&2; exit 1; }
  ok "listening on loopback only (SMTP 25, DKIM milter 8891)"
elif [ "$mail" = relay ]; then
  say "[plan] then: postfix check, opendkim stopped and disabled if it runs (the relay signs), postfix enabled and (re)started, a check that 25 listens on loopback only"
else
  say "[plan] then: postfix check, opendkim and postfix enabled and (re)started, a check that 25 and 8891 listen on loopback only"
fi

# --- 6. Receiving: the IMAP mailbox fetched into a local Maildir -----------
# Read-only on the IMAP server (the provider keeps the master copy); the
# fetcher runs as its own user with the password as a systemd credential.
if [ "$imap" = on ]; then
  iu=$OCW_MAIL_IMAP_USER
  md=$OCW_MAIL_DIR
  pw=/etc/ocw/mail/imap-password
  if id -u "$iu" >/dev/null 2>&1; then ok "user $iu"; else
    todo "system user $iu (no login, no home)"
    run useradd --system --user-group --home-dir /nonexistent --no-create-home --shell /usr/sbin/nologin "$iu"
  fi
  if [ -d "$md/inbox" ] && [ "$(stat -c '%U:0%a' "$md" 2>/dev/null)" = "$iu:0750" ] \
     && [ "$(stat -c '%U:0%a' "$md/inbox" 2>/dev/null)" = "$iu:0700" ]; then ok "$md (0750) and $md/inbox (0700) of $iu"; else
    todo "$md ($iu 0750) with the Maildir $md/inbox (0700)"
    if [ "$plan" = 0 ]; then
      install -d -o "$iu" -g "$iu" -m 0750 "$md"
      for sub in inbox inbox/tmp inbox/new inbox/cur; do install -d -o "$iu" -g "$iu" -m 0700 "$md/$sub"; done
    fi
  fi
  if [ "$plan" = 1 ]; then
    if [ -e "$pw" ]; then say "[check] the IMAP password in $pw (root 0600; compared when applied, never shown)"
    else todo "the IMAP password into $pw (root 0600, the fetcher's credential; never shown)"; fi
    say "[plan] then: systemctl daemon-reload, ocw-mail-fetch.timer enabled (every 5 minutes), one fetch now"
  else
    [ -s "$kit/imap_password" ] || { echo "mail-setup: the IMAP password is missing in the kit (run it through scripts/deploy-server.sh mail-setup)" >&2; exit 1; }
    install -d -o root -g root -m 0755 /etc/ocw/mail
    if [ -s "$pw" ] && cmp -s "$kit/imap_password" "$pw" && [ "$(stat -c '%U:0%a' "$pw")" = "root:0600" ]; then
      ok "the IMAP password in $pw (root 0600)"
    else
      (umask 077; install -o root -g root -m 0600 "$kit/imap_password" "$pw")
      say "[done] the IMAP password into $pw (root 0600)"
      changed_imap=1
    fi
    rm -f "$kit/imap_password"
    systemctl daemon-reload
    systemctl enable --quiet ocw-mail-fetch.timer
    if [ "$changed_imap" = 1 ] || ! systemctl is-active --quiet ocw-mail-fetch.timer; then
      systemctl restart ocw-mail-fetch.timer; say "[done] ocw-mail-fetch.timer (re)started (every 5 minutes)"
    else ok "ocw-mail-fetch.timer running"; fi
    if systemctl start ocw-mail-fetch.service; then
      ok "first fetch: $(journalctl -q --no-pager -u ocw-mail-fetch.service -n 1 -o cat 2>/dev/null | tail -n 1)"
    else
      say "[warn] the first fetch failed: $(journalctl -q --no-pager -u ocw-mail-fetch.service -n 3 -o cat 2>/dev/null | grep 'ocw-mail-fetch:' | tail -n 1)"
      say "       (the timer tries again every 5 minutes; mail-inbox shows the last error)"
    fi
  fi
elif systemctl is-enabled --quiet ocw-mail-fetch.timer 2>/dev/null; then
  todo "ocw-mail-fetch.timer disabled (mail_imap = \"off\"; the fetched mail in ${OCW_MAIL_DIR:-DATA_ROOT/mail} is kept)"
  run systemctl disable --now --quiet ocw-mail-fetch.timer
fi
