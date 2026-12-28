#!/usr/bin/env bash
# A copy of streamed regions as one earth, as the public site has it, for
# picture and timing runs of the start room (spec 3.2.8 stage 6): each
# region's root is written again (with the route list and the names of
# spec 4.7.4 / 4.7.5) and signed by a throwaway key, then all are merged
# into SITE/worlds/earth. The regions' own folders are only read.
#
#   scripts/start-room-site.sh SITE NAME=VERSION_DIR...
#
# SITE is made new (refused when it is there). Its key is trusted with
# --trust-root SITE/root.pub.json; the secret keys are gone at the end.
set -euo pipefail
cd "$(dirname "$0")/.."
SITE=${1:?usage: start-room-site.sh SITE NAME=VERSION_DIR...}; shift
[ ! -e "$SITE" ] || { echo "$SITE is there already" >&2; exit 2; }
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
cargo build -q --release -p world-builder
WB=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/release/world-builder
mkdir -p "$SITE/worlds"
SITE=$(cd "$SITE" && pwd)
W=$(mktemp -d "$SITE.work.XXXXXX")
trap 'rm -rf "$W"' EXIT
"$WB" keys init-root --name "Start room pictures test root" --dir "$W" >/dev/null
"$WB" keys new-signing --name start-room --root "$W/root.key" --days 30 --out "$W/sign.key" >/dev/null
cp "$W/root.pub.json" "$SITE/"
for r in "$@"; do
  name=${r%%=*} from=${r#*=}
  v=$(basename "$from")
  # ("/.": the files, also when the folder is reached by a link.)
  mkdir -p "$W/$name/$v"
  cp -a --reflink=auto "$from/." "$W/$name/$v/"
  rm -rf "$W/$name/$v/root.json" "$W/$name/$v/manifests"
  "$WB" grid-root "$W/$name/$v" --key "$W/sign.key" --version "$v"
  "$WB" earth merge --anywhere --earth "$SITE/worlds/earth" --region "$W/$name/$v" --name "$name" --key "$W/sign.key"
done
python3 - "$SITE/worlds/earth/root.json" <<'P'
import json, sys
s = json.load(open(sys.argv[1]))["signed"]
print("earth", s["version"])
for r in s["regions"]:
    print(r["name"], r.get("title"))
    for x in r.get("routes", []):
        print("  ", x["name"], x["length_km"], "km", x["climb_m"], "m", x["start"])
P
