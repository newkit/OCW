# The routes of a package build (spec 2.7 *Routes come from GPX files*):
# sourced by scripts/build-*.sh after `$WB package`.
#
#   world_routes STEM PACKAGE ROUTE_FILE_DIR [SOURCE_ARGS...]
#
# takes the world's routes from routes/STEM/*.gpx of this repository, one
# route per file, named by its GPX track name:
#
# 1. a route file (`ocw-route`, for --route-file) per GPX file, with the
#    same start and end on the source graph: ROUTE_FILE_DIR/<file stem>.route
#    (`world-builder route SOURCE_ARGS --gpx FILE`; OCW_NO_ROUTE_FILES=1
#    leaves them out);
# 2. the package's routes (section ROUT), every GPX file matched strictly
#    onto the package's road graph (`world-builder gpx-routes`): a route
#    that no longer matches fails the build, naming the route, the file
#    and the place.
#
# Needs $WB (the world-builder binary).
world_routes() {
  local stem=$1 pkg=$2 rdir=$3 g
  shift 3
  local dir=routes/$stem
  if ! compgen -G "$dir/*.gpx" > /dev/null; then
    echo "error: no routes in $dir/*.gpx (spec 2.7: a world's routes are GPX files in the repository)" >&2
    return 1
  fi
  if [ -z "${OCW_NO_ROUTE_FILES:-}" ]; then
    for g in "$dir"/*.gpx; do
      $WB route "$@" --gpx "$g" --out "$rdir/$(basename "$g" .gpx).route"
    done
  fi
  $WB gpx-routes --world "$pkg" --dir "$dir"
}
