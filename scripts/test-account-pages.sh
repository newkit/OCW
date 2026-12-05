#!/usr/bin/env bash
# Screenshots of the sign-in (spec §9.1) against the fake providers:
#
#   scripts/test-account-pages.sh [OUT_DIR]      (default test-output/account)
#
# OCW_ACCOUNT_LIVE=URL (e.g. https://ocw.newk.it:44433/id): the generic
# sign-in's two pictures against that server instead (the desktop's
# loopback redirect is allowed there; no sign-in happens, the run stops at
# the choice page).
#
# Starts `ocw-server --auth-dev` (the accounts backend with in-process fake
# Google and Strava), then the desktop app headlessly (run-ocw's drive.sh on
# X11) three times:
#
#   OUT/account-signed-out.jpg   Settings -> Account, not signed in: one
#                                generic "Sign in" (spec 9.1.1, 2026-12-01)
#                                and "Sign in with a code (kiosk)"
#   OUT/account-waiting.jpg      after `account signin` (the generic row):
#                                waiting for the browser; the URL it opened
#                                is OUT/signin-url.txt (no provider=)
#   OUT/choice-page.png          that URL in headless Chromium: the
#                                server's own sign-in page with Google and
#                                the e-mail form (nothing is pressed)
#   OUT/account-signed-in.jpg    after `account signin google` (the "system
#                                browser" is curl following the redirects:
#                                OCW_OPEN_URL), Google linked
#   OUT/account-code.jpg         `account signin --code`: the kiosk's code
#                                and URL on the Account page
#
# and the backend's code page on the phone in headless Chromium:
#
#   OUT/device-page.png          /device?user_code=… (confirm with Google or
#                                Strava, CSRF-protected form)
set -euo pipefail
cd "$(dirname "$0")/.."
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
out=${1:-test-output/account}
mkdir -p "$out"
cargo build -q -p ocw-server
info=$(mktemp)
opener=$(mktemp)
# The fake providers' e-mail accounts on (mails as files), so the choice
# page shows the e-mail form as the live one does.
mail_dir=$(mktemp -d)
OCW_AUTH_DEV_MAIL_DIR="$mail_dir" \
  ./target/debug/ocw-server --auth-dev 127.0.0.1:0 --auth-info-file "$info" --bots 0 > "$out/server.log" 2>&1 &
server=$!
trap 'kill $server 2>/dev/null || true; rm -rf "$info" "$opener" "$mail_dir" "${OCW_ACCOUNT_FILE:-}"' EXIT
for _ in $(seq 100); do [ -s "$info" ] && break; sleep 0.2; done
issuer=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["issuer"])' "$info")
echo "accounts backend (fake providers): $issuer"
drive=.claude/skills/run-ocw/drive.sh
# Settings -> Account (queued at the start; the page follows the sign-in live).
menu=(--cmd "menu open" --cmd "menu down" --cmd "menu down" --cmd "menu down"
      --cmd "menu down" --cmd "menu down" --cmd "menu select" --cmd "menu select")
export OCW_SIZE=1280x720
# The sign-in in a throwaway file, never in this machine's keyring.
export OCW_ACCOUNT_FILE="$(mktemp -u)-ocw-account.json"
"$drive" shot "$out/account-signed-out.jpg" 12 -- --account-server "$issuer" --bots 2 "${menu[@]}"
# The generic "Sign in": the "system browser" only writes down the URL.
signin_server=${OCW_ACCOUNT_LIVE:-$issuer}
printf '#!/bin/sh\nprintf "%%s\\n" "$1" > "%s"\n' "$PWD/$out/signin-url.txt" > "$opener"
chmod +x "$opener"
rm -f "$out/signin-url.txt"
OCW_OPEN_URL="$opener" \
  "$drive" shot "$out/account-waiting.jpg" 12 -- --account-server "$signin_server" --bots 2 \
  --cmd "account signin" "${menu[@]}"
if [ -s "$out/signin-url.txt" ]; then
  url=$(head -n 1 "$out/signin-url.txt")
  case "$url" in *provider=*) echo "FAIL: the generic sign-in named a provider: $url"; exit 1 ;; esac
  chromium --headless=new --no-sandbox --mute-audio --hide-scrollbars --window-size=480,900 \
    --screenshot="$PWD/$out/choice-page.png" "$url" > /dev/null 2>&1 || true
else
  echo "FAIL: account signin opened no URL"; exit 1
fi
OCW_OPEN_URL="curl -sL -o /dev/null --max-time 30" \
  "$drive" shot "$out/account-signed-in.jpg" 12 -- --account-server "$issuer" --bots 2 \
  --cmd "account signin google" "${menu[@]}"
rm -f "$OCW_ACCOUNT_FILE"
"$drive" shot "$out/account-code.jpg" 12 -- --account-server "$issuer" --bots 2 \
  --cmd "account signin --code" "${menu[@]}"
# The phone's side: a fresh code, its confirmation page.
uri=$(curl -s -d client_id=ocw-kiosk -d scope=openid "$issuer/device_authorization" |
  python3 -c 'import json,sys; print(json.load(sys.stdin)["verification_uri_complete"])')
chromium --headless=new --no-sandbox --mute-audio --hide-scrollbars --window-size=480,860 \
  --screenshot="$PWD/$out/device-page.png" "$uri" > /dev/null 2>&1 || true
ls -l "$out"
