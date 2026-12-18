#!/usr/bin/env bash
# Builds the pinned strace release into the user's home, without sudo, for
# the traced weekly test run of the merge check (spec 11.2 *Only what
# changed*, stage 2: scripts/check_trace.py). `make deps-strace` runs it;
# the traced run calls it first, so a build machine without strace gets it.
#
#   ~/.local/opt/strace-$STRACE_VERSION/   the built release (bin/strace)
#   ~/.local/bin/strace                    a symlink to it
#
# A strace on PATH (the distribution's package) is used as it is. The
# tarball comes from the strace project's GitHub release and must match the
# pinned SHA-256. Running it again does nothing but print the path. strace
# is a tool here: nothing of it is linked or shipped.
#   --print   print the strace to use (install it first when missing)
set -euo pipefail

STRACE_VERSION=7.3
STRACE_SHA256=529634c40910895a9a1f3c5c1e65da2ca9ed72fb158dfc4bcc89efdf05e39b72

version=${OCW_STRACE_VERSION:-$STRACE_VERSION}
sha256=${OCW_STRACE_SHA256:-$STRACE_SHA256}
mirror=${OCW_STRACE_MIRROR:-https://github.com/strace/strace/releases/download}
opt=${OCW_STRACE_OPT:-$HOME/.local/opt}
bin=${OCW_STRACE_BIN:-$HOME/.local/bin/strace}
quiet=0
[ "${1:-}" = "--print" ] && quiet=1
say() { [ $quiet = 1 ] && echo "$*" >&2 || echo "$*"; }

if [ -z "${OCW_STRACE_OPT:-}" ] && p=$(command -v strace 2>/dev/null) && [ "$p" != "$bin" ]; then
  say "strace from the system: $p"
  [ $quiet = 1 ] && echo "$p"
  exit 0
fi
[ "$(uname -s)" = Linux ] || { echo "deps-strace: Linux only" >&2; exit 1; }

dir=$opt/strace-$version
if [ -x "$dir/bin/strace" ] && [ "$(cat "$dir/.ocw-sha256" 2>/dev/null)" = "$sha256" ]; then
  say "strace $version already installed: $dir"
else
  mkdir -p "$opt"
  # Downloads and builds next to the target (never /tmp on the coordinator).
  work=$(mktemp -d "$opt/.strace-$version.XXXXXX")
  trap 'rm -rf "$work"' EXIT
  url=$mirror/v$version/strace-$version.tar.xz
  say "downloading $url"
  curl --proto "=https,file" --tlsv1.2 -fsSL --retry 3 -o "$work/s.tar.xz" "$url"
  got=$(sha256sum "$work/s.tar.xz" | cut -d' ' -f1)
  if [ "$got" != "$sha256" ]; then
    echo "deps-strace: strace-$version.tar.xz has SHA-256 $got, expected $sha256" >&2
    exit 1
  fi
  tar -xJf "$work/s.tar.xz" -C "$work"
  say "building strace $version (a minute)"
  (cd "$work/strace-$version" && ./configure --quiet --prefix="$dir" --enable-mpers=no >&2 \
    && make -s -j"$(nproc)" >&2 && make -s install >&2)
  [ -x "$dir/bin/strace" ] || { echo "deps-strace: no bin/strace after the build" >&2; exit 1; }
  echo "$sha256" >"$dir/.ocw-sha256"
fi
mkdir -p "$(dirname "$bin")"
ln -sfn "$dir/bin/strace" "$bin"
"$bin" -V | head -1 | { if [ $quiet = 1 ]; then cat >&2; else cat; fi; }
[ $quiet = 1 ] && echo "$bin"
exit 0
