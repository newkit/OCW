# A test run's own folders (source it; spec 11.4 *Test runs are
# self-contained*): `own_test_folders DIR` gives the app an empty config,
# data and activities folder under DIR – every one the caller has not named
# itself (OCW_CONFIG_DIR, OCW_DATA_DIR, OCW_ACTIVITIES_DIR) – so that no
# test run reads the build account's settings and trainer or saves rides,
# photos and screenshots into its real ones. With OCW_HOME (a scratch
# `~/OCW` that holds all three) nothing is left to do. DIR belongs to the
# caller, who removes it.
#
# OCW_TEST_FOLDERS=home: the run tests where the app finds its folders and
# has a scratch HOME instead; refused while HOME is the account's own.
own_test_folders() {
  local dir=$1
  if [ "${OCW_TEST_FOLDERS:-}" = home ]; then
    if [ "$HOME" = "$(eval echo "~$(id -un)")" ]; then
      echo "OCW_TEST_FOLDERS=home needs a scratch HOME, not the account's own" >&2
      return 2
    fi
    return 0
  fi
  [ -z "${OCW_HOME:-}" ] || return 0
  export OCW_CONFIG_DIR=${OCW_CONFIG_DIR:-$dir/config}
  export OCW_DATA_DIR=${OCW_DATA_DIR:-$dir/data}
  export OCW_ACTIVITIES_DIR=${OCW_ACTIVITIES_DIR:-$dir/Activities/OCW}
  mkdir -p "$OCW_CONFIG_DIR" "$OCW_DATA_DIR" "$OCW_ACTIVITIES_DIR"
}
