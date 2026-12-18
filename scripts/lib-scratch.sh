# Scratch folders for scripts (source it): `d=$(ocw_scratch_dir [NAME])` makes a
# fresh folder on a disk (`$OCW_SCRATCH_DIR`, default `~/.cache/ocw-scratch`),
# never in the RAM-backed /tmp of the build machines (spec 11.2: the janitor
# also clears old `tmp.*` scratch folders there, but a script cleans up after
# itself): register it for removal with `ocw_scratch_cleanup "$d"` (or use
# `trap 'rm -rf "$d"' EXIT`) *before* the work that can fail.
ocw_scratch_dir() {
  local root=${OCW_SCRATCH_DIR:-$HOME/.cache/ocw-scratch}
  mkdir -p "$root" && mktemp -d "$root/${1:-scratch}.XXXXXX"
}
OCW_SCRATCH_CLEAN=()
ocw_scratch_cleanup() {
  OCW_SCRATCH_CLEAN+=("$@")
  trap 'rm -rf ${OCW_SCRATCH_CLEAN[@]+"${OCW_SCRATCH_CLEAN[@]}"}' EXIT
}
