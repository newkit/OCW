#!/usr/bin/env bash
# Screenshots of the e-mail accounts' pages (spec 9.2 H5) against a local
# development backend – nothing is sent, the mails are files:
#
#   scripts/test-email-pages.sh [OUT_DIR]      (default test-output/email-pages)
#
# Starts `ocw-server --auth-dev` with OCW_AUTH_DEV_MAIL_DIR (the accounts
# backend with fake Google and Strava, e-mail accounts on, each mail written
# as a .eml file), walks a sign-up with curl (cookies, the CSRF token and
# the signed form time like a browser: the forms are sent 3 s after they
# were shown) and renders each page in headless Chromium at desktop
# (1280 px) and phone (390 px) width:
#
#   choice        /authorize: Google, Strava and the e-mail form
#   signup        /signup from the app's sign-in
#   signup-errors the form again with what is wrong
#   sent          "We sent a link to …"
#   confirm       the mailed link: the button
#   confirm-click the link clicked in a "webmail" on another site and the
#                 button pressed at once, in real Chromium (Playwright,
#                 scripts/test-email-click.py): -page / -done ("Your
#                 account is ready"; the bug of 2026-11-30)
#   reset         "Forgot your password?"
#   reset-new     the mailed reset link: the new password
#   reset-click   the reset link likewise, a new password saved
#   device        the kiosk's code page with the e-mail form
#
# Made-up names only (Ada Rider, ada.rider@example.org). Run it on marge.
set -euo pipefail
cd "$(dirname "$0")/.."
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
out=${1:-test-output/email-pages}
mkdir -p "$out"
cargo build -q -p ocw-server
work=$(mktemp -d)
info="$work/info.json"
export OCW_AUTH_DEV_MAIL_DIR="$work/mail"
mkdir -p "$OCW_AUTH_DEV_MAIL_DIR"
./target/debug/ocw-server --auth-dev 127.0.0.1:0 --auth-info-file "$info" --bots 0 > "$out/server.log" 2>&1 &
server=$!
trap 'kill $server 2>/dev/null || true; rm -rf "$work"' EXIT
for _ in $(seq 150); do [ -s "$info" ] && break; sleep 0.2; done
issuer=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["issuer"])' "$info")
echo "accounts backend (development, mails to files): $issuer"
jar="$work/cookies"
field() { python3 -c 'import html,re,sys; m=re.search(r"name=\"%s\" value=\"([^\"]*)\"" % sys.argv[2], open(sys.argv[1]).read()); print(html.unescape(m.group(1)) if m else "")' "$1" "$2"; }
fetch() { curl -s -b "$jar" -c "$jar" -H 'Accept-Language: en' "$@"; }
# A form sent like the page would: the CSRF cookie, the field, the Origin.
send() { local url=$1; shift; sleep 3; fetch -H "Origin: $issuer" -X POST "$url" "$@"; }
shot() {
  local name=$1 html=$2
  chromium --headless=new --no-sandbox --mute-audio --hide-scrollbars --window-size=1280,860 \
    --screenshot="$PWD/$out/$name-desktop.png" "file://$html" > /dev/null 2>&1 || true
  chromium --headless=new --no-sandbox --mute-audio --hide-scrollbars --window-size=390,1180 \
    --screenshot="$PWD/$out/$name-phone.png" "file://$html" > /dev/null 2>&1 || true
}
last_link() {
  python3 - "$OCW_AUTH_DEV_MAIL_DIR" "$1" <<'EOF'
import email, glob, os, re, sys
files = sorted(glob.glob(os.path.join(sys.argv[1], "*.eml")), key=os.path.getmtime)
msg = email.message_from_bytes(open(files[-1], "rb").read())
for part in msg.walk():
    if part.get_content_type() == "text/plain":
        text = part.get_payload(decode=True).decode()
        print(re.search(re.escape(sys.argv[2]) + r"\S+", text).group(0))
        break
EOF
}
wait_mail() { for _ in $(seq 50); do [ "$(ls "$OCW_AUTH_DEV_MAIL_DIR" | wc -l)" -ge "$1" ] && return; sleep 0.2; done; }

challenge=E9Melhoe2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM
fetch "$issuer/authorize?client_id=ocw-desktop&redirect_uri=http%3A%2F%2F127.0.0.1%3A5999%2Fcallback&response_type=code&state=pages&nonce=n&code_challenge=$challenge&code_challenge_method=S256&scope=openid" > "$work/choice.html"
shot choice "$work/choice.html"
req=$(field "$work/choice.html" req)
fetch "$issuer/signup?req=$req" > "$work/signup.html"
shot signup "$work/signup.html"
csrf=$(field "$work/signup.html" csrf); t=$(field "$work/signup.html" t)
send "$issuer/signup" --data-urlencode "csrf=$csrf" --data-urlencode "t=$t" --data-urlencode "req=$req" \
  --data-urlencode "email=ada.rider@example" --data-urlencode "password=Password1234" \
  --data-urlencode "name=A" > "$work/signup-errors.html"
shot signup-errors "$work/signup-errors.html"
fetch "$issuer/signup" > "$work/signup2.html"
csrf=$(field "$work/signup2.html" csrf); t=$(field "$work/signup2.html" t)
send "$issuer/signup" --data-urlencode "csrf=$csrf" --data-urlencode "t=$t" \
  --data-urlencode "email=ada.rider@example.org" --data-urlencode "password=violet tandem lighthouse" \
  --data-urlencode "name=Ada Rider" --data-urlencode "age=yes" > "$work/sent.html"
shot sent "$work/sent.html"
wait_mail 1
confirm=$(last_link "$issuer/confirm?token=")
fetch "$confirm" > "$work/confirm.html"
shot confirm "$work/confirm.html"
# The link from a webmail (another site), the button pressed at once, in
# real Chromium: what the curl walk above cannot show (the browser's own
# Origin, cookies and Sec-Fetch-Site).
python3 scripts/test-email-click.py "$confirm" "Your account is ready" "$out/confirm-click"
fetch "$issuer/reset" > "$work/reset.html"
shot reset "$work/reset.html"
send "$issuer/reset" --data-urlencode "csrf=$(field "$work/reset.html" csrf)" \
  --data-urlencode "t=$(field "$work/reset.html" t)" --data-urlencode "email=ada.rider@example.org" > "$work/reset-sent.html"
wait_mail 2
reset_link=$(last_link "$issuer/reset/new?token=")
fetch "$reset_link" > "$work/reset-new.html"
shot reset-new "$work/reset-new.html"
python3 scripts/test-email-click.py "$reset_link" "Your password is changed" "$out/reset-click" \
  --password "copper saddle meadow"
uri=$(curl -s -d client_id=ocw-kiosk -d scope=openid "$issuer/device_authorization" |
  python3 -c 'import json,sys; print(json.load(sys.stdin)["verification_uri_complete"])')
fetch "$uri" > "$work/device.html"
shot device "$work/device.html"
grep -c "mail sent" "$out/server.log" || true
ls -l "$out"
