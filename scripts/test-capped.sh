#!/usr/bin/env bash
# Test of scripts/capped.sh: the plain fallback, exit codes, arguments.
set -u
here=$(cd "$(dirname "$0")" && pwd)
fail=0
check() { if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: got '$2', want '$3'"; fail=1; fi; }
export OCW_CAPPED_FORCE_PLAIN=1
out=$("$here/capped.sh" --max 1G --name t -- echo "a b" 2>/dev/null); check "runs the command" "$out" "a b"
"$here/capped.sh" -- sh -c 'exit 7' 2>/dev/null; check "returns its exit code" "$?" 7
note=$("$here/capped.sh" -- true 2>&1 >/dev/null)
case "$note" in *"without a memory cap"*) check "says it is uncapped" 1 1 ;; *) check "says it is uncapped" "$note" "note" ;; esac
"$here/capped.sh" 2>/dev/null; check "no command is an error" "$?" 2
unset OCW_CAPPED_FORCE_PLAIN
if systemd-run --user --scope --quiet true >/dev/null 2>&1; then
  OCW_CAPPED_SWAP=0 "$here/capped.sh" --max 64M --name oomtest -- python3 -c 'b=bytearray(400*1024*1024); b[::4096]=b"x"*len(b[::4096])' 2>&1 | grep -q killed
  check "an overrun is killed and reported" "${PIPESTATUS[0]}" 137
fi
exit $fail
