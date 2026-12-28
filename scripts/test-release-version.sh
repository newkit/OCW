#!/usr/bin/env bash
# Tests the Makefile's version targets (`make version-next` / `version-bump`,
# used by `make release-prepare`) on a copy of the workspace manifests (no
# network, no git): patch (the default) / minor / major bumps change exactly the
# [workspace.package] version and the workspace crates in Cargo.lock.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
cp Cargo.toml Cargo.lock "$tmp/"
for d in apps crates services tools; do
  [ -d "$d" ] && find "$d" -name Cargo.toml -not -path '*/target/*' -exec cp --parents {} "$tmp/" \;
done
mk() { make -s --no-print-directory "$@" VERSION_ROOT="$tmp"; }
v() { sed -n '/^\[workspace\.package\]/,/^\[/s/^version *= *"\([^"]*\)".*/\1/p' "$tmp/Cargo.toml"; }
lockv() { awk -v n="$1" '/^name = "/{c=($0=="name = \"" n "\"")} c && /^version = /{gsub(/version = |"/,""); print; exit}' "$tmp/Cargo.lock"; }
fail() { echo "FAIL: $*" >&2; exit 1; }
# A realism test build's version (X.Y.Z-realism.N): the tests start from its X.Y.Z.
start=$(v); full=$start
if [ "${full%%-*}" != "$full" ]; then
  [ "$(mk version)" = "$full" ] || fail "version with a suffix"
  [ "$(mk version-next)" = "$(IFS=.; set -- ${full%%-*}; echo "$1.$2.$(($3+1))")" ] || fail "version-next drops the suffix"
  sed -i "s/\"$full\"/\"${full%%-*}\"/" "$tmp/Cargo.toml" "$tmp/Cargo.lock"
  start=${full%%-*}
fi
IFS=. read -r ma mi pa <<<"$start"
other=$(lockv serde)
[ "$(mk version)" = "$start" ] || fail "version"
[ "$(mk version-next)" = "$ma.$mi.$((pa+1))" ] || fail "version-next (default: patch)"
[ "$(v)" = "$start" ] || fail "version-next changed the file"
[ "$(mk version-bump)" = "$ma.$mi.$((pa+1))" ] || fail "patch (default)"
[ "$(v)" = "$ma.$mi.$((pa+1))" ] || fail "Cargo.toml patch"
[ "$(mk version-bump PART=minor)" = "$ma.$((mi+1)).0" ] || fail "minor"
[ "$(v)" = "$ma.$((mi+1)).0" ] || fail "Cargo.toml minor"
[ "$(lockv ocw-desktop)" = "$ma.$((mi+1)).0" ] || fail "Cargo.lock ocw-desktop"
[ "$(lockv world-builder)" = "$ma.$((mi+1)).0" ] || fail "Cargo.lock world-builder"
[ "$(lockv serde)" = "$other" ] || fail "a dependency's version changed"
[ "$(mk version-bump PART=patch)" = "$ma.$((mi+1)).1" ] || fail "patch after minor"
[ "$(mk version-bump PART=major)" = "$((ma+1)).0.0" ] || fail "major"
grep -q "^version = \"$((ma+1)).0.0\"" "$tmp/Cargo.toml" || fail "major in Cargo.toml"
# Test builds of a branch (the realism branch had them): X.(Y+1).0-realism.1, then N counts up.
[ "$(mk version-bump PART=realism)" = "$((ma+1)).1.0-realism.1" ] || fail "realism.1"
[ "$(mk version)" = "$((ma+1)).1.0-realism.1" ] || fail "realism.1 read back"
[ "$(lockv ocw-desktop)" = "$((ma+1)).1.0-realism.1" ] || fail "Cargo.lock realism.1"
[ "$(lockv serde)" = "$other" ] || fail "a dependency's version changed (realism)"
[ "$(mk version-bump PART=realism)" = "$((ma+1)).1.0-realism.2" ] || fail "realism.2"
[ "$(lockv world-builder)" = "$((ma+1)).1.0-realism.2" ] || fail "Cargo.lock realism.2"
# The latest release (a fake gh): a test build above it does not count.
mkdir "$tmp/bin"
printf '#!/bin/sh\nprintf "%%s\\n" v0.3.0-realism.1 v0.2.9 v0.2.17 web-preview-worlds v0.2.16 v0.1.0-72238db\n' >"$tmp/bin/gh"
chmod +x "$tmp/bin/gh"
[ "$(PATH="$tmp/bin:$PATH" mk release-latest)" = 0.2.17 ] || fail "latest release: $(PATH="$tmp/bin:$PATH" mk release-latest)"
echo "release version tests passed ($start -> $ma.$mi.$((pa+1)) by default, minor, patch, major, realism; dependencies untouched)"
