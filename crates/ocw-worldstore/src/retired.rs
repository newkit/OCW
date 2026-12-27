//! Published per-region grids are gone (spec 4.7.5 *The earth is the only
//! published map*): `<site>/worlds/grid/latest`,
//! `<site>/worlds/grid/<version>/root.json#ZONE`. Nothing looks for one or
//! offers one any more. What still names one – a last ride, a saved place,
//! a hosted ride, a console line, a link – is asked here:
//! [`is_published_grid`]; where its place is known it opens the same place
//! on the earth ([`on_the_earth`]), else [`GONE`] is said.
//!
//! A grid built here (a path, `file://`, a server on this computer) is a
//! local build and opens as ever. A server that still names a grid in its
//! join info is joined by that address (`ocw_client::public`), not through
//! this. Pure and wasm-safe.

use ocw_world::grid::earth::{EARTH_DIR, EARTH_ROOT_FILE};

use crate::catalogue::{GRID_DIR, resolve};
use crate::stream::grid::start_suffix;

/// What the apps say of a published grid whose place is not known.
pub const GONE: &str = "This map is no longer available; choose the place on the globe";

/// Whether `spec` is a published per-region grid: an `https` address below
/// a site's `worlds/grid/`, not one served on this computer.
pub fn is_published_grid(spec: &str) -> bool {
    let Some((scheme, rest)) = spec.split_once("://") else {
        return false;
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, path) = rest.split_at(end);
    let path = path.split(['?', '#']).next().unwrap_or_default();
    scheme.eq_ignore_ascii_case("https")
        && !is_local(host)
        && path.contains(&format!("/worlds/{GRID_DIR}/"))
}

fn is_local(authority: &str) -> bool {
    let host = authority.rsplit('@').next().unwrap_or(authority);
    host.starts_with("localhost") || host.starts_with("127.") || host.starts_with("[::1]")
}

/// The earth of the site whose world catalogue is `catalogue_url`, opened
/// at (latitude, longitude): what a published grid's place is now.
pub fn on_the_earth(catalogue_url: &str, (lat, lon): (f64, f64)) -> String {
    format!(
        "{}{}",
        resolve(catalogue_url, &format!("{EARTH_DIR}/{EARTH_ROOT_FILE}")),
        start_suffix(lat, lon)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_grids_are_told_from_local_builds_and_the_earth() {
        for s in [
            "https://files.invalid/worlds/grid/latest",
            "https://files.invalid/worlds/grid/v1/root.json#32N",
            "HTTPS://files.invalid:8443/worlds/grid/v1/root.json?x=1#32N",
        ] {
            assert!(is_published_grid(s), "{s}");
        }
        for s in [
            "https://files.invalid/worlds/earth/root.json#47.1,9.5",
            "https://files.invalid/worlds/pkg/a/1/manifest.json",
            "https://files.invalid/x?u=/worlds/grid/v1",
            "https://localhost:8443/worlds/grid/v1/root.json#32N",
            "https://127.0.0.1:9/worlds/grid/latest",
            "https://[::1]:9/worlds/grid/latest",
            "http://192.0.2.4:8080/worlds/grid/v1/root.json",
            "data/worlds/grid/v1/grid.json#32N",
            "/srv/worlds/grid/v1/root.json",
            "test/mini@3",
            "",
        ] {
            assert!(!is_published_grid(s), "{s}");
        }
    }

    #[test]
    fn a_place_opens_on_the_earth_of_the_site() {
        let s = on_the_earth("https://files.invalid/worlds/catalogue.json", (47.1, 9.5));
        assert!(
            s.starts_with("https://files.invalid/worlds/earth/root.json#"),
            "{s}"
        );
        let src = crate::stream::grid::source_of(&s).unwrap();
        assert_eq!(src.start, Some((47.1, 9.5)));
        assert!(!is_published_grid(&s));
    }
}
