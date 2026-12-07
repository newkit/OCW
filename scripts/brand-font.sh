#!/usr/bin/env bash
# The brand font Gobold Uplow (spec 3.2.7 *Brand font*): licensed to the
# project's owner, NOT open – its files are private until its author allows
# redistribution. They live on deb in the git-ignored config/fonts/
# (gobold/: the licensed originals; brand/: the served files made from
# them) and travel only by this script and the deploy kit's `fonts-sync`
# (private repository, spec 10).
# Never commit, upload (GitHub: no commits, Actions artifacts or Pages),
# print or embed them; the test `no_private_font_is_tracked` guards git.
#
#   scripts/brand-font.sh build [MACHINE]  make brand/ from gobold/ on a build
#                                          machine (default marge; fontTools in
#                                          its ~/.cache/ocw/fonttools-venv):
#                                          the two OTFs go over ssh's stdin into
#                                          a temporary folder there, the subset
#                                          files come back the same way, the
#                                          folder is deleted – nothing stays
#   scripts/brand-font.sh push MACHINE     copy brand/gobold-uplow.otf into
#                                          MACHINE's main checkout
#                                          config/fonts/brand/ (git-ignored,
#                                          never synced by remote.sh): tests
#                                          (OCW_BRAND_FONT_DIR) and screenshots
#                                          (ocw-desktop --fonts DIR) that show
#                                          the real font
#   scripts/brand-font.sh remove MACHINE   delete that copy there
#   scripts/brand-font.sh status           what deb has (names and sizes only)
#   scripts/brand-font.sh bundle DIR       for the release scripts: copy
#                                          brand/gobold-uplow.otf into DIR/fonts/
#                                          ONLY with OCW_BUNDLE_BRAND_FONT=1 –
#                                          off until the author confirms that
#                                          the licence allows it (spec 3.2)
#
# Without the font, everything builds and runs with the open fallback
# Oswald Bold (crates/ocw-render/assets/fonts/).
set -euo pipefail
cd "$(dirname "$0")/.."
here=$(pwd)
# deb's config/ is the main checkout's (also when run from a worktree).
if common=$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null); then main=$(cd "$common/.." && pwd); else main=$here; fi
# A build machine's checkout has no .git: its own config/ (or OCW_BRAND_FONT_DIR).
priv="$main/config/fonts"
src="$priv/gobold"
brand=${OCW_BRAND_FONT_DIR:-$priv/brand}
venv='$HOME/.cache/ocw/fonttools-venv'
remote() { "$here/scripts/remote.sh" "$@"; }

usage() { sed -n '2,31p' "$0" | sed 's/^# \{0,1\}//'; exit 2; }

case "${1:-}" in
  build)
    m=${2:-marge}
    for f in "Gobold Uplow.otf" "Gobold Uplow Italic.otf"; do
      [ -f "$src/$f" ] || { echo "brand-font: $src/$f missing (the licensed originals)" >&2; exit 1; }
    done
    remote "$m" enabled >/dev/null || { echo "brand-font: $m is not enabled for building" >&2; exit 3; }
    stage=$(mktemp -d "${TMPDIR:-/home/claude/tmp}/ocw-brand-font.XXXXXX")
    trap 'rm -rf "$stage"' EXIT
    cp "$src/Gobold Uplow.otf" "$src/Gobold Uplow Italic.otf" scripts/brand_font_subset.py "$stage/"
    mkdir -p "$stage/out"
    # One ssh: the inputs in, the outputs out (tar on stdin / stdout), the
    # temporary folder there removed in any case.
    tar -cf - -C "$stage" "Gobold Uplow.otf" "Gobold Uplow Italic.otf" brand_font_subset.py |
      remote "$m" ssh "set -e; v=$venv; d=\$(mktemp -d /tmp/ocw-brand-font.XXXXXX); trap 'rm -rf \"\$d\"' EXIT;
        if [ ! -x \"\$v/bin/python\" ]; then python3 -m venv \"\$v\" >&2 && \"\$v/bin/pip\" install -q 'fonttools==4.55.3' 'brotli==1.1.0' >&2; fi;
        tar -xf - -C \"\$d\"; \"\$v/bin/python\" \"\$d/brand_font_subset.py\" \"\$d\" \"\$d/out\" >&2; tar -cf - -C \"\$d/out\" ." |
      tar -xf - -C "$stage/out"
    n=$(find "$stage/out" -type f \( -name '*.woff2' -o -name '*.otf' \) | wc -l)
    [ "$n" -ge 3 ] || { echo "brand-font: only $n file(s) came back from $m" >&2; exit 1; }
    mkdir -p "$brand"
    chmod 700 "$priv" "$brand" 2>/dev/null || true
    cp "$stage"/out/*.woff2 "$stage"/out/*.otf "$brand/"
    echo "brand-font: $n file(s) made on $m into config/fonts/brand/ (private; fonts-sync sends them to the deploy server)"
    ;;
  push)
    m=${2:?usage: brand-font.sh push MACHINE}
    [ -f "$brand/gobold-uplow.otf" ] || { echo "brand-font: no $brand/gobold-uplow.otf: run build first" >&2; exit 1; }
    repo=$(remote "$m" field repo_path)
    remote "$m" ssh "mkdir -p $repo/config/fonts/brand && cat > $repo/config/fonts/brand/gobold-uplow.otf" \
      < "$brand/gobold-uplow.otf"
    echo "brand-font: gobold-uplow.otf on $m in the main checkout's config/fonts/brand/ (git-ignored)"
    ;;
  remove)
    m=${2:?usage: brand-font.sh remove MACHINE}
    repo=$(remote "$m" field repo_path)
    remote "$m" ssh "rm -rf $repo/config/fonts/brand"
    echo "brand-font: removed from $m"
    ;;
  status)
    for d in "$src" "$brand"; do
      if [ -d "$d" ]; then
        echo "${d#"$main"/}: $(find "$d" -maxdepth 1 -type f | wc -l) file(s)"
        find "$d" -maxdepth 1 -type f \( -name '*.woff2' -o -name '*.otf' \) -printf '  %f %s bytes\n' | sort | head -40
      else
        echo "${d#"$main"/}: none"
      fi
    done
    echo "release bundling (OCW_BUNDLE_BRAND_FONT): ${OCW_BUNDLE_BRAND_FONT:-0} – off until the author's answer"
    ;;
  bundle)
    out=${2:?usage: brand-font.sh bundle DIR}
    if [ "${OCW_BUNDLE_BRAND_FONT:-0}" != 1 ]; then
      echo "brand-font: not bundled (OCW_BUNDLE_BRAND_FONT is off until the author allows it; the app uses Oswald)"
      exit 0
    fi
    [ -f "$brand/gobold-uplow.otf" ] || { echo "brand-font: OCW_BUNDLE_BRAND_FONT=1 but no $brand/gobold-uplow.otf" >&2; exit 1; }
    mkdir -p "$out/fonts"
    cp "$brand/gobold-uplow.otf" "$out/fonts/"
    echo "brand-font: bundled into $out/fonts/ (OCW_BUNDLE_BRAND_FONT=1)"
    ;;
  *) usage ;;
esac
