#!/bin/sh
# The cargo target runner of the traced test run (spec 11.2 *Only what
# changed*, stage 2; scripts/check_trace.py sets it as
# CARGO_TARGET_<triple>_RUNNER): runs one test binary (nextest starts one per
# test, and one to list them) under strace and writes beside the trace who
# ran it – the crate (CARGO_PKG_NAME, set by cargo / nextest), the working
# directory, the binary and its arguments. Child processes are traced too.
#   OCW_TRACE_DIR  where the .meta / .trace pairs go
#   OCW_STRACE     the strace to use (default: strace on PATH)
out="$OCW_TRACE_DIR/$(date +%s%N)-$$"
{
  printf 'crate=%s\n' "${CARGO_PKG_NAME:-}"
  printf 'manifest=%s\n' "${CARGO_MANIFEST_DIR:-}"
  printf 'cwd=%s\n' "$PWD"
  printf 'bin=%s\n' "$1"
  shift_done=0
  for a in "$@"; do
    [ $shift_done = 0 ] && { shift_done=1; continue; }
    printf 'arg=%s\n' "$a"
  done
} >"$out.meta"
# %file: every call with a path (open, openat, stat, statx, access, readlink,
# execve, …) and chdir; -y names the directory of an openat(dirfd, …).
exec "${OCW_STRACE:-strace}" -f -qq -y -s 4096 -e trace=%file,chdir,fchdir -o "$out.trace" -- "$@"
