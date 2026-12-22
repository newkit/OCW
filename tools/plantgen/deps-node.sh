#!/usr/bin/env bash
# Installs the pinned Node.js release for tools/plantgen into the user's home,
# without sudo (spec 4.6.1 *Close plant models*, T1). Node is a build tool
# here: nothing of it is linked or shipped, and the app never runs it.
#
#   ~/.local/opt/node-v$NODE_VERSION-<os>-<arch>/   the unpacked release
#   ~/.local/bin/node, npm, npx                      symlinks to it
#
# The tarball comes from nodejs.org and must match the pinned SHA-256 (from
# the release's SHASUMS256.txt). Running it again only checks the links.
set -euo pipefail

NODE_VERSION=22.24.0
case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) plat=linux-x64; sha256=d97f6cf3dcda8aac8401ffc168b0e6b6debb387a10816752e40e4bc88de33fa2 ;;
  Darwin-arm64) plat=darwin-arm64; sha256=f9ae3f7a1f6b2824904a30a5c9bb0b9cd9ef0d8fbc1f1c9545adaa5bc8f071b8 ;;
  *) echo "deps-node: no pinned Node build for $(uname -sm)" >&2; exit 1 ;;
esac

opt=$HOME/.local/opt
bin=$HOME/.local/bin
name=node-v$NODE_VERSION-$plat
dir=$opt/$name
if [ ! -x "$dir/bin/node" ] || [ "$(cat "$dir/.ocw-sha256" 2>/dev/null)" != "$sha256" ]; then
  mkdir -p "$opt"
  work=$(mktemp -d "$opt/.node-$NODE_VERSION.XXXXXX")
  trap 'rm -rf "$work"' EXIT
  url=https://nodejs.org/dist/v$NODE_VERSION/$name.tar.xz
  echo "downloading $url"
  curl --proto "=https" --tlsv1.2 -fsSL --retry 3 -o "$work/$name.tar.xz" "$url"
  got=$( (sha256sum "$work/$name.tar.xz" 2>/dev/null || shasum -a 256 "$work/$name.tar.xz") | cut -d' ' -f1)
  if [ "$got" != "$sha256" ]; then
    echo "deps-node: $name.tar.xz has SHA-256 $got, expected $sha256" >&2
    exit 1
  fi
  tar -xJf "$work/$name.tar.xz" -C "$work"
  echo "$sha256" > "$work/$name/.ocw-sha256"
  rm -rf "$dir"
  mv "$work/$name" "$dir"
fi
mkdir -p "$bin"
for t in node npm npx; do ln -sfn "$dir/bin/$t" "$bin/$t"; done
echo "node $("$bin/node" --version) in $dir"
