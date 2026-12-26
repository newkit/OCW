#!/bin/bash
# The macOS kiosk (spec 11.3 *Kiosks*, user 2026-12-19): keeps Open Cycling
# World running in show mode on the Mac, in the build account's own desktop
# session (user, 2026-12-19: "let the kiosk on mac run as the build account").
# Runs with macOS's /bin/bash 3.2.
#
#   ocw-kiosk-macos.sh install    write the LaunchAgent (KeepAlive, Aqua
#                                 session) and load it: the kiosk starts now
#                                 when the account has a desktop session,
#                                 else at its next desktop login
#   ocw-kiosk-macos.sh stop       stop it and keep it stopped (also across
#                                 logins) until `start`
#   ocw-kiosk-macos.sh start      start it again (after `stop`)
#   ocw-kiosk-macos.sh uninstall  stop it and remove the LaunchAgent
#   ocw-kiosk-macos.sh status     the build, the LaunchAgent, the log
#   ocw-kiosk-macos.sh dry-run    print the app's command line, start nothing
#   ocw-kiosk-macos.sh run        the kiosk loop (what the LaunchAgent runs)
#   ocw-kiosk-macos.sh plist      print the LaunchAgent's plist
#   ocw-kiosk-macos.sh deploy --stage DIR --version TEXT
#                                 install a staged build (scripts/deploy-test-macos.sh)
#   ocw-kiosk-macos.sh rollback   go back to the previous build
#
# Folder (OCW_KIOSK_DIR, default ~/ocw-kiosk, the script's own folder once
# installed): builds/ID/Open Cycling World.app (the last two builds),
# `current` and `previous` (links into builds/, swapped atomically: a deploy
# switches `current` only after the new bundle passed its check), VERSION,
# ocw-desktop.args (show mode: virtual trainer at 500 W, from
# scripts/kiosk-show.args, and the show rider's look), kiosk.env (from
# scripts/kiosk-macos.env; kiosk-local.env beside it is kept by deploys and
# read first), home/ (the app's own OCW folder, OCW_HOME: settings apart from
# the account's other runs), logs/ (kiosk.log, app.log, launchd.log).
#
# The loop starts the app fullscreen, joins the public server (OCW_KIOSK_JOIN,
# default `public`: `--join public`, its world streamed or downloaded by the
# app) and restarts it when a new build is deployed (the `current` link
# changes), when it exits or crashes (30 s pause after three quick exits) and
# when the join is given up (`Disconnected: …` / `join failed: …` in its log;
# 5 s, doubling up to 5 min). Sound is off unless OCW_KIOSK_AUDIO=on. While
# the app runs, `caffeinate -di` keeps the display and the Mac awake
# (OCW_KIOSK_AWAKE=0: not). A locked screen still holds the app's frames
# back: the account's session must be unlocked at the Mac.
set -o pipefail

label=it.newk.ocw.kiosk
app_name="Open Cycling World"
here=$(cd "$(dirname "$0")" && pwd)
if [ -n "${OCW_KIOSK_DIR:-}" ]; then
  dir=$OCW_KIOSK_DIR
elif [ -d "$here/builds" ] || [ -f "$here/kiosk.env" ]; then
  dir=$here
else
  dir=$HOME/ocw-kiosk
fi
agent_dir=${OCW_KIOSK_AGENT_DIR:-$HOME/Library/LaunchAgents}
plist_file=$agent_dir/$label.plist
logs=$dir/logs
log=$logs/kiosk.log
applog=$logs/app.log
poll=${OCW_KIOSK_POLL_S:-2}
settle=${OCW_KIOSK_SETTLE_S:-2}
quick=${OCW_KIOSK_QUICK_S:-15}

say() { mkdir -p "$logs"; echo "$(date '+%F %T') $*" | tee -a "$log"; }

# The settings files: OCW_KIOSK_*=VALUE lines, kiosk-local.env first; a
# variable set in the environment wins.
read_env_files() {
  local f line key value
  for f in "$dir/kiosk-local.env" "$dir/kiosk.env"; do
    [ -f "$f" ] || continue
    while IFS= read -r line || [ -n "$line" ]; do
      [[ $line =~ ^[[:space:]]*(OCW_KIOSK_[A-Z0-9_]+)=(.*)$ ]] || continue
      key=${BASH_REMATCH[1]} value=${BASH_REMATCH[2]}
      [ "$key" = OCW_KIOSK_DIR ] && continue
      eval "[ -n \"\${$key+set}\" ]" && continue
      value=${value%"${value##*[![:space:]]}"}
      if [[ $value =~ ^\"(.*)\"$ ]] || [[ $value =~ ^\'(.*)\'$ ]]; then value=${BASH_REMATCH[1]}; fi
      export "$key=$value"
    done <"$f"
  done
}

# Replaces the link $2 by one to $1 in one rename (BSD mv -h, GNU mv -T).
swap_link() {
  local tmp="$2.new.$$"
  rm -f "$tmp"
  ln -s "$1" "$tmp" || return 1
  if [ "$(uname -s)" = Darwin ]; then mv -fh "$tmp" "$2"; else mv -fT "$tmp" "$2"; fi
}

# Installs file $1 as $dir/$2 with mode $3 (copy, then rename).
put() {
  install -m "$3" "$1" "$dir/.$2.new" && mv -f "$dir/.$2.new" "$dir/$2"
}

current_bin() { echo "$dir/current/$app_name.app/Contents/MacOS/ocw-desktop"; }

# --- deploy ------------------------------------------------------------------
# deploy --stage DIR --version TEXT: DIR holds "Open Cycling World.app" and
# optionally ocw-kiosk-macos.sh, kiosk-macos.env, ocw-desktop.args. The new
# bundle is copied into builds/, checked (its binary runs `--version`, the
# signature holds), and only then made `current`; the old one becomes
# `previous`; older builds are removed. OCW_KIOSK_SKIP_VERIFY=1 checks only
# that the binary is executable (tests with a fake bundle).
deploy() {
  local stage="" version="" id old b keep_cur keep_prev
  while [ $# -gt 0 ]; do
    case "$1" in
      --stage) stage=$2; shift 2 ;;
      --version) version=$2; shift 2 ;;
      *) echo "deploy: unknown option $1" >&2; return 2 ;;
    esac
  done
  [ -d "$stage/$app_name.app" ] || { echo "deploy: no $stage/$app_name.app" >&2; return 2; }
  [ -n "$version" ] || version="unknown $(date '+%F %T')"
  mkdir -p "$dir/builds" "$logs" "$dir/home"
  id=$(date +%Y%m%d-%H%M%S)-$$
  rm -rf "$dir/builds/.$id.tmp"
  mkdir -p "$dir/builds/.$id.tmp"
  if command -v ditto >/dev/null 2>&1; then
    ditto "$stage/$app_name.app" "$dir/builds/.$id.tmp/$app_name.app" || return 1
  else
    cp -R "$stage/$app_name.app" "$dir/builds/.$id.tmp/" || return 1
  fi
  mv "$dir/builds/.$id.tmp" "$dir/builds/$id"
  local bin="$dir/builds/$id/$app_name.app/Contents/MacOS/ocw-desktop"
  if ! verify_build "$dir/builds/$id" "$bin"; then
    echo "deploy: the new build does not pass its check; the kiosk keeps $(readlink "$dir/current" 2>/dev/null || echo nothing)" >&2
    rm -rf "$dir/builds/$id"
    return 1
  fi
  # The kiosk's own files first (the running kiosk restarts on `current`).
  [ -f "$stage/ocw-kiosk-macos.sh" ] && put "$stage/ocw-kiosk-macos.sh" ocw-kiosk-macos.sh 755
  [ -f "$stage/kiosk-macos.env" ] && put "$stage/kiosk-macos.env" kiosk.env 644
  [ -f "$stage/ocw-desktop.args" ] && put "$stage/ocw-desktop.args" ocw-desktop.args 644
  old=$(readlink "$dir/current" 2>/dev/null || true)
  [ -n "$old" ] && [ -d "$dir/$old" ] && swap_link "$old" "$dir/previous"
  swap_link "builds/$id" "$dir/current" || return 1
  printf '%s\n' "$version" >"$dir/.VERSION.new" && mv -f "$dir/.VERSION.new" "$dir/VERSION"
  # Keep the current and the previous build only.
  keep_cur=$(readlink "$dir/current" 2>/dev/null)
  keep_prev=$(readlink "$dir/previous" 2>/dev/null)
  for b in "$dir"/builds/* "$dir"/builds/.*.tmp; do
    [ -e "$b" ] || continue
    case "builds/$(basename "$b")" in "$keep_cur" | "$keep_prev") continue ;; esac
    rm -rf "$b"
  done
  echo "deployed $version to $dir/current ($keep_cur; previous: ${keep_prev:-none})"
}

verify_build() {
  local build=$1 bin=$2 out
  [ -x "$bin" ] || { echo "verify: $bin is missing or not executable" >&2; return 1; }
  [ "${OCW_KIOSK_SKIP_VERIFY:-0}" = 1 ] && return 0
  if command -v codesign >/dev/null 2>&1 && [ "$(uname -s)" = Darwin ]; then
    codesign --verify --strict "$build/$app_name.app" 2>&1 || { echo "verify: the signature does not hold" >&2; return 1; }
  fi
  out=$(OCW_AUDIO=off OCW_HOME="$dir/home" "$bin" --version 2>&1) || { echo "verify: $bin --version failed: $out" >&2; return 1; }
  echo "verify: $out"
}

rollback() {
  local prev cur
  prev=$(readlink "$dir/previous" 2>/dev/null) || { echo "no previous build" >&2; return 1; }
  [ -d "$dir/$prev" ] || { echo "the previous build $prev is gone" >&2; return 1; }
  cur=$(readlink "$dir/current" 2>/dev/null || true)
  swap_link "$prev" "$dir/current" || return 1
  [ -n "$cur" ] && swap_link "$cur" "$dir/previous"
  printf '%s\n' "rollback to $prev $(date '+%F %T')" >"$dir/.VERSION.new" && mv -f "$dir/.VERSION.new" "$dir/VERSION"
  echo "current: $prev"
}

# --- the LaunchAgent -----------------------------------------------------------
xml_escape() { sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g' <<<"$1"; }

plist() {
  local d s l
  d=$(xml_escape "$dir")
  s=$(xml_escape "$dir/ocw-kiosk-macos.sh")
  l=$(xml_escape "$logs/launchd.log")
  cat <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>$label</string>
  <key>ProgramArguments</key>
  <array>
    <string>/bin/bash</string>
    <string>$s</string>
    <string>run</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>OCW_KIOSK_DIR</key><string>$d</string>
  </dict>
  <key>WorkingDirectory</key><string>$d</string>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ThrottleInterval</key><integer>10</integer>
  <key>LimitLoadToSessionType</key><string>Aqua</string>
  <key>ProcessType</key><string>Interactive</string>
  <key>StandardOutPath</key><string>$l</string>
  <key>StandardErrorPath</key><string>$l</string>
</dict>
</plist>
PLIST
}

domain() { echo "gui/$(id -u)"; }

has_gui_session() { launchctl print "$(domain)" >/dev/null 2>&1; }

load_agent() {
  launchctl enable "$(domain)/$label" 2>/dev/null
  launchctl bootout "$(domain)/$label" 2>/dev/null
  if launchctl bootstrap "$(domain)" "$plist_file" 2>/dev/null; then
    echo "kiosk started (LaunchAgent $label in $(domain)); log: $log"
  else
    echo "no desktop session of this account now: the kiosk starts at its next desktop login on the Mac"
    echo "(log in to this account once at the Mac - fast user switching or automatic login)"
  fi
}

install_agent() {
  [ -x "$dir/ocw-kiosk-macos.sh" ] || { echo "no $dir/ocw-kiosk-macos.sh: deploy first (scripts/deploy-test.sh MACHINE)" >&2; return 1; }
  mkdir -p "$agent_dir" "$logs"
  plist >"$plist_file.new" && mv -f "$plist_file.new" "$plist_file"
  command -v plutil >/dev/null 2>&1 && { plutil -lint "$plist_file" || return 1; }
  echo "LaunchAgent: $plist_file"
  load_agent
}

# --- the kiosk loop ------------------------------------------------------------
file_sig() {
  if [ "$(uname -s)" = Darwin ]; then stat -f '%m %i %z' "$1" 2>/dev/null || echo none
  else stat -c '%Y %i %s' "$1" 2>/dev/null || echo none; fi
}

self_sig() {
  local f
  for f in ocw-kiosk-macos.sh kiosk.env kiosk-local.env; do
    printf '%s ' "$(file_sig "$dir/$f")"
  done
}

build_sig() { echo "$(readlink "$dir/current" 2>/dev/null || echo none) $(cat "$dir/VERSION" 2>/dev/null)"; }

# The app's command line into CMD (an array).
app_command() {
  CMD=(env "OCW_HOME=$dir/home" "OCW_ARGS_FILE=$dir/ocw-desktop.args")
  case "${OCW_KIOSK_AUDIO:-off}" in on) ;; *) CMD+=("OCW_AUDIO=off") ;; esac
  CMD+=("$(current_bin)")
  [ "${OCW_KIOSK_FULLSCREEN:-1}" = 1 ] && CMD+=(--fullscreen)
  [ -n "${OCW_KIOSK_MONITOR:-}" ] && CMD+=(--monitor "$OCW_KIOSK_MONITOR")
  [ -n "${OCW_KIOSK_JOIN-public}" ] && CMD+=(--join "${OCW_KIOSK_JOIN-public}")
  return 0
}

# The kiosk's own settings in its OCW folder, once: a joined world of any size
# downloads without asking (nobody is at the kiosk to answer).
seed_settings() {
  local cfg=$dir/home/config/ocw.toml
  [ -f "$cfg" ] && return 0
  mkdir -p "$dir/home/config"
  printf '%s\n' "# The macOS kiosk's settings (ocw-kiosk-macos.sh wrote this once)." \
    "[settings.worlds]" "ask_above_mb = 100000" >"$cfg"
}

stop_app() {
  local pid=$1
  kill -TERM "$pid" 2>/dev/null || return 0
  for _ in $(seq 50); do kill -0 "$pid" 2>/dev/null || return 0; sleep 0.2; done
  say "app did not stop, killing it"
  kill -KILL "$pid" 2>/dev/null
  wait "$pid" 2>/dev/null
}

# "dropped LINE" when the app's log since byte $1 says the join was given up.
# Not for a rider who left the shared ride (a start picked in World -> Where
# to ride) and rides alone: that app stays (as in ocw-kiosk.sh).
link_dropped() {
  tail -c +"$(($1 + 1))" "$applog" 2>/dev/null | sed $'s/\x1b\\[[0-9;]*m//g' | LC_ALL=C awk '
    /left the shared ride: / { left = 1; next }
    / joined [^ ]+: / { left = 0; next }
    !left && match($0, /(Disconnected: |join failed: ).*/) { print substr($0, RSTART); exit }'
}

run() {
  local lock=$dir/logs/kiosk.lock child="" fails=0 drops=0 me
  mkdir -p "$logs"
  if ! mkdir "$lock" 2>/dev/null; then
    if kill -0 "$(cat "$lock/pid" 2>/dev/null || echo 0)" 2>/dev/null; then
      echo "kiosk already running (pid $(cat "$lock/pid"))" >&2
      exit 1
    fi
    rm -rf "$lock" && mkdir "$lock"
  fi
  echo $$ >"$lock/pid"
  trap 'say "kiosk stopping"; [ -n "$child" ] && stop_app "$child"; rm -rf "$lock"; exit 0' TERM INT HUP
  seed_settings
  me=$(self_sig)
  say "kiosk started (dir $dir, join: ${OCW_KIOSK_JOIN-public}, sound: ${OCW_KIOSK_AUDIO:-off})"
  while true; do
    until [ -x "$(current_bin)" ]; do sleep "$poll"; done
    local sig started reason=exited offset dropped=""
    sig=$(build_sig)
    started=$(date +%s)
    app_command
    say "starting $(cat "$dir/VERSION" 2>/dev/null || echo 'unknown build')"
    offset=$(wc -c <"$applog" 2>/dev/null | tr -d ' ' || echo 0)
    [ -n "$offset" ] || offset=0
    "${CMD[@]}" >>"$applog" 2>&1 &
    child=$!
    # Keep the display and the Mac awake while the app runs (the Mac's
    # energy settings would let it sleep after a minute without input).
    if [ "${OCW_KIOSK_AWAKE:-1}" = 1 ] && command -v caffeinate >/dev/null 2>&1; then
      caffeinate -di -w "$child" &
    fi
    while kill -0 "$child" 2>/dev/null; do
      sleep "$poll"
      if [ "$(build_sig)" != "$sig" ]; then
        sleep "$settle"
        reason=update
        say "new build deployed, restarting"
        stop_app "$child"
        break
      fi
      if [ -n "${OCW_KIOSK_JOIN-public}" ]; then
        dropped=$(link_dropped "$offset")
        if [ -n "$dropped" ]; then
          reason=dropped
          say "join given up ($dropped); restarting the app"
          stop_app "$child"
          break
        fi
      fi
    done
    wait "$child" 2>/dev/null
    local code=$?
    child=""
    if [ "$reason" = update ]; then
      fails=0 drops=0
      if [ "$(self_sig)" != "$me" ] && [ -x "$dir/ocw-kiosk-macos.sh" ]; then
        say "new kiosk script or settings deployed, restarting the kiosk"
        rm -rf "$lock"
        exec /bin/bash "$dir/ocw-kiosk-macos.sh" run
      fi
      continue
    fi
    if [ "$reason" = dropped ]; then
      local wait=$((5 << drops))
      [ "$wait" -gt 300 ] && wait=300
      [ "$drops" -lt 6 ] && drops=$((drops + 1))
      say "rejoining in $wait s"
      sleep "$wait" & wait $!
      continue
    fi
    if [ $(($(date +%s) - started)) -lt "$quick" ]; then fails=$((fails + 1)); else fails=0 drops=0; fi
    if [ "$fails" -ge 3 ]; then
      say "app exited (code $code) $fails times in a row quickly, waiting 30 s"
      sleep 30 & wait $!
      fails=0
    else
      say "app exited (code $code), restarting in 3 s"
      sleep 3 & wait $!
    fi
  done
}

dry_run() {
  app_command
  echo "kiosk dir: $dir"
  echo "build: $(cat "$dir/VERSION" 2>/dev/null || echo none) ($(readlink "$dir/current" 2>/dev/null || echo 'no current build'))"
  echo "app command:"
  printf ' %q' "${CMD[@]}"; echo
  if [ "${OCW_KIOSK_AWAKE:-1}" = 1 ]; then echo "keeps the Mac awake while the app runs: caffeinate -di -w APP_PID"; else echo "lets the Mac sleep (OCW_KIOSK_AWAKE=0)"; fi
  echo "arguments file ($dir/ocw-desktop.args):"
  grep -v '^#' "$dir/ocw-desktop.args" 2>/dev/null | sed 's/^/  /'
  return 0
}

status() {
  echo "kiosk dir: $dir"
  echo "build: $(cat "$dir/VERSION" 2>/dev/null || echo none)"
  echo "current: $(readlink "$dir/current" 2>/dev/null || echo none); previous: $(readlink "$dir/previous" 2>/dev/null || echo none)"
  if [ -f "$plist_file" ]; then echo "LaunchAgent: installed ($plist_file)"; else echo "LaunchAgent: not installed"; fi
  if has_gui_session; then
    echo "desktop session of this account: yes"
    grep -E '^[[:space:]]*(state|pid|last exit code) =' <<<"$(launchctl print "$(domain)/$label" 2>/dev/null)" | head -n 3 | sed 's/^[[:space:]]*/  /' ||
      echo "  the kiosk is not loaded"
    grep -qE "\"$label\" => (true|disabled)" <<<"$(launchctl print-disabled "$(domain)" 2>/dev/null)" && echo "  (stopped: ocw-kiosk-macos.sh start)"
  else
    echo "desktop session of this account: none (the kiosk starts at its next desktop login)"
  fi
  if [ -f "$log" ]; then tail -n 10 "$log"; fi
}

read_env_files
case "${1:-}" in
  run) run ;;
  dry-run) dry_run ;;
  install) install_agent ;;
  start)
    [ -f "$plist_file" ] || { echo "not installed: ocw-kiosk-macos.sh install" >&2; exit 1; }
    load_agent ;;
  stop)
    launchctl disable "$(domain)/$label" 2>/dev/null
    if launchctl bootout "$(domain)/$label" 2>/dev/null; then echo "kiosk stopped"; else echo "kiosk was not running"; fi
    echo "it stays stopped (also after a login) until: $dir/ocw-kiosk-macos.sh start" ;;
  uninstall)
    launchctl bootout "$(domain)/$label" 2>/dev/null && echo "kiosk stopped"
    launchctl enable "$(domain)/$label" 2>/dev/null
    rm -f "$plist_file" && echo "LaunchAgent removed" ;;
  status) status ;;
  plist) plist ;;
  deploy) shift; deploy "$@" ;;
  rollback) rollback ;;
  *) sed -n '2,22p' "$0"; exit 2 ;;
esac
