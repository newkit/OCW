//! The route list of a grid zone (spec 4.7.4 *The route list in the
//! root*): what the apps show of a grid's routes before any graph block is
//! fetched – name, slug, length, climb, the block it starts in, where it
//! starts and ends, and the fingerprint of its edge steps.
//!
//! - The routes themselves stay in the graph blocks (the block a route
//!   starts in, [`super::cut`]); a ride still reads them from there. The
//!   list only names them, in the signed root (`root.json` `zones[].routes`,
//!   covered by the root's signature) and in the unsigned `grid.json`.
//! - It is made from the whole zone's graph: [`zone_routes`] of a package
//!   (what `world-builder grid` cuts) or of the zone's blocks joined again
//!   (what `world-builder grid-root` and `grid-routes` read).
//! - The world id a route library names a grid world by is
//!   [`super::world_id`].
//!
//! Pure and wasm-safe.

use serde::{Deserialize, Serialize};

use crate::geo::{Projection, UtmFrame};
use crate::graph::RoadGraph;
use crate::graph_route::GraphRoute;
use crate::network::RoadNetwork;

/// A route of a zone as the root lists it. Unknown fields are ignored
/// (fields are only added; the signature covers them all).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZoneRoute {
    /// The route's name in its block ("Kandel climb").
    pub name: String,
    /// Its name for ids and files: a-z, 0-9 and '-', unique in the zone
    /// ("kandel-climb").
    pub slug: String,
    /// One lap (km, to 10 m).
    pub length_km: f64,
    /// Climbing of one lap (m, whole metres).
    pub climb_m: f64,
    /// The graph block it starts in ("32N/416/5328/16"): the one block a
    /// ride on it needs first.
    pub start_block: String,
    /// Where it starts and ends: (lat, lon) in degrees (6 decimals).
    pub start: (f64, f64),
    pub end: (f64, f64),
    /// SHA-256 (hex) of its edge steps ([`edges_fingerprint`]): the same
    /// value means the same edges with the same stable ids.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edges_sha256: Option<String>,
}

/// A name as an ASCII slug: lower case, letters and digits, German and
/// French letters spelled out (ä → ae, ß → ss, é → e), every other run one
/// `-`; "route" when nothing is left.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    let push = |s: &str, out: &mut String| {
        for c in s.chars() {
            if c.is_ascii_alphanumeric() {
                out.push(c.to_ascii_lowercase());
            } else if !out.is_empty() && !out.ends_with('-') {
                out.push('-');
            }
        }
    };
    for c in name.chars() {
        let s: &str = match c {
            'ä' | 'Ä' => "ae",
            'ö' | 'Ö' => "oe",
            'ü' | 'Ü' => "ue",
            'ß' => "ss",
            'à' | 'á' | 'â' | 'ã' | 'å' | 'À' | 'Á' | 'Â' | 'Ã' | 'Å' => "a",
            'è' | 'é' | 'ê' | 'ë' | 'È' | 'É' | 'Ê' | 'Ë' => "e",
            'ì' | 'í' | 'î' | 'ï' | 'Ì' | 'Í' | 'Î' | 'Ï' => "i",
            'ò' | 'ó' | 'ô' | 'õ' | 'ø' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ø' => "o",
            'ù' | 'ú' | 'û' | 'Ù' | 'Ú' | 'Û' => "u",
            'ñ' | 'Ñ' => "n",
            'ç' | 'Ç' => "c",
            _ => {
                let mut b = [0u8; 4];
                push(c.encode_utf8(&mut b), &mut out);
                continue;
            }
        };
        push(s, &mut out);
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() { "route".into() } else { out }
}

/// The fingerprint of a route's edge steps: the SHA-256 (hex) of its
/// `ocw-graph-route` text without its name and package line – the stable
/// edge ids, the metres along them, the U-turns, the loop flag and the
/// off-road parts.
pub fn edges_fingerprint(r: &GraphRoute) -> String {
    let bare = GraphRoute {
        name: String::new(),
        ..r.clone()
    };
    crate::manifest::sha256(bare.to_text(None).as_bytes()).to_string()
}

fn round(x: f64, places: i32) -> f64 {
    let f = 10f64.powi(places);
    (x * f).round() / f
}

fn lat_lon(proj: &Projection, p: [f64; 2]) -> (f64, f64) {
    let (lat, lon) = proj.unproject(p);
    (round(lat, 6), round(lon, 6))
}

/// The list of `routes` on the zone's whole `graph` in `frame` (the
/// package's metres). A route that does not resolve on the graph (an
/// edge missing) is left out and named in the second list.
pub fn zone_routes(
    routes: &[GraphRoute],
    graph: &RoadGraph,
    frame: &UtmFrame,
    block_km: i32,
) -> (Vec<ZoneRoute>, Vec<String>) {
    if routes.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let net = RoadNetwork::new(graph.clone());
    let proj = Projection::Utm(*frame);
    let mut out: Vec<ZoneRoute> = Vec::with_capacity(routes.len());
    let mut skipped = Vec::new();
    for r in routes {
        let plan = match r.resolve(&net) {
            Ok(p) => p,
            Err(e) => {
                skipped.push(format!("{}: {e:?}", r.name));
                continue;
            }
        };
        let pts = plan.points(&net, 50.0);
        let (Some(&first), Some(&last)) = (pts.first(), pts.last()) else {
            skipped.push(format!("{}: no points", r.name));
            continue;
        };
        let mut s = slug(&r.name);
        if out.iter().any(|o| o.slug == s) {
            let base = s.clone();
            let mut n = 2;
            while out.iter().any(|o| o.slug == s) {
                s = format!("{base}-{n}");
                n += 1;
            }
        }
        out.push(ZoneRoute {
            name: r.name.clone(),
            slug: s,
            length_km: round(plan.length_m() / 1000.0, 2),
            climb_m: plan.elevation_gain_m(&net).round(),
            start_block: super::GridBlock::at_size(frame, first, block_km).name(),
            start: lat_lon(&proj, first),
            end: lat_lon(&proj, last),
            edges_sha256: Some(edges_fingerprint(r)),
        });
    }
    (out, skipped)
}

/// The list of a package's routes on its own graph (a UTM package on the
/// grid; none for a package without a graph or off the grid).
pub fn package_routes(pkg: &crate::WorldPackage, block_km: i32) -> (Vec<ZoneRoute>, Vec<String>) {
    let (Some(g), Ok(frame)) = (pkg.graph.as_deref(), super::cut::grid_frame(pkg)) else {
        return (Vec::new(), Vec::new());
    };
    if block_km == super::BLOCK_TILES && !pkg.routes.is_empty() {
        // Keyed blocks (spec 4.7.5 E1) store the routes on the pieces of
        // the edges cut at the 8 km lines: listed as they are stored.
        let (_, cut) = super::keyed::cut_graph_keyed(g, &frame);
        let (mut list, skipped) = zone_routes(&pkg.routes, g, &frame, block_km);
        for z in &mut list {
            if let Some(r) = pkg.routes.iter().find(|r| r.name == z.name) {
                z.edges_sha256 = Some(edges_fingerprint(&cut.split_route(g, r)));
            }
        }
        return (list, skipped);
    }
    zone_routes(&pkg.routes, g, &frame, block_km)
}

/// The list of a zone from its graph blocks (`blocks`: the `.ocwblock`
/// files' bytes, the zone's in its order): the blocks joined again into
/// the zone's graph, its routes listed on it.
pub fn blocks_routes(
    zone: &super::files::ZoneEntry,
    blocks: &[Vec<u8>],
) -> Result<(Vec<ZoneRoute>, Vec<String>), String> {
    let a = super::assemble::assemble(zone, blocks)?;
    let frame = zone.frame()?;
    let base = a.package.base();
    let Some(g) = base.graph.as_deref() else {
        return Ok((Vec::new(), Vec::new()));
    };
    Ok(zone_routes(&base.routes, g, &frame, zone.block_km()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_ascii_and_readable() {
        assert_eq!(slug("Kandel – Waldkirch"), "kandel-waldkirch");
        assert_eq!(
            slug("Schauinsland über Hofsgrund"),
            "schauinsland-ueber-hofsgrund"
        );
        assert_eq!(slug("Col de l'Iseran (été)"), "col-de-l-iseran-ete");
        assert_eq!(slug("Straße 7"), "strasse-7");
        assert_eq!(slug("  --  "), "route");
        assert_eq!(slug("日本"), "route");
    }

    /// One id per area of a zone, the same for every version; the former
    /// ids of the zone still read (spec 4.7.4 *The world id of a grid*).
    #[test]
    fn grid_world_ids() {
        use crate::grid::{GridWorldName, same_world, world_id, world_id_zone};
        let name = |name, version| GridWorldName {
            zone: "32N",
            name,
            version,
            root_sha256: None,
        };
        let bf = world_id(&name("Black Forest (north)", "2026.12.14"));
        let li = world_id(&name("Liechtenstein", "2026.12.14"));
        assert_eq!(bf, "grid/32n/black-forest-north");
        assert_eq!(li, "grid/32n/liechtenstein");
        assert_eq!(bf, world_id(&name("Black Forest (north)", "2026.12.15")));
        assert_eq!(world_id_zone(&bf).as_deref(), Some("32N"));
        assert_eq!(world_id_zone("grid/32n").as_deref(), Some("32N"));
        assert_eq!(world_id_zone("local/grid-33s").as_deref(), Some("33S"));
        assert_eq!(world_id_zone("europe/liechtenstein"), None);
        assert!(same_world(&bf, &bf));
        assert!(!same_world(&li, &bf), "two areas of one zone");
        assert!(same_world("grid/32n", &bf), "the desktop's former id");
        assert!(same_world("local/grid-32n", &bf), "the browser's former id");
        assert!(!same_world("grid/33n", &bf));
        assert!(!same_world("europe/x", "europe/y"));
        // A crate's own ids validate as route library paths.
        for id in [&bf, &li] {
            assert!(id.split('/').all(|s| {
                !s.is_empty()
                    && s.chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            }));
        }
    }
}
