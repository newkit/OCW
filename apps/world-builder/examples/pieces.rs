//! Compares a region built whole with its pieces built on the region's
//! solved roads (spec 4.7.3 Q7 (C): `world-builder roads`, then `package
//! --roads FILE --bbox PIECE` per piece): the requirement is that the
//! pieces join absolutely seamlessly, so every tile a piece owns must be
//! the whole package's tile, byte for byte.
//!
//!   cargo run --release -p world-builder --example pieces -- WHOLE.ocwpkg \
//!       A.ocwpkg=S,W,N,E B.ocwpkg=S,W,N,E …
//!
//! Prints per piece: the graph fingerprint, the junction rules and places
//! (JNCT) and the road layers (RLYR) against the whole package's; every
//! tile – its own (middle in its box) and its margin – identical or not,
//! with each difference by part and size (heights: samples and largest
//! step; land use: cells; water levels; strips; buildings; bridges;
//! obstacles; strip edges); the package-wide parts of its own tiles
//! (places and landmarks there, the traffic rules of the edges whose
//! middle is there). Exit 1 if an own tile or an owned part differs.
use std::collections::BTreeSet;

use ocw_world::WorldPackage;
use ocw_world::grid::cut::tile_package;
use ocw_world::package::TileKey;

fn load(path: &str) -> WorldPackage {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    WorldPackage::from_bytes(&bytes).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn own(p: &WorldPackage, b: (f64, f64, f64, f64), key: TileKey) -> bool {
    let s = f64::from(p.tile_size_m);
    let o = key.origin(s);
    let (lat, lon) = p.projection().unproject([o[0] + s / 2.0, o[1] + s / 2.0]);
    lat >= b.0 && lat < b.2 && lon >= b.1 && lon < b.3
}

fn own_point(p: &WorldPackage, b: (f64, f64, f64, f64), at: [f64; 2]) -> bool {
    own(p, b, TileKey::containing(at, f64::from(p.tile_size_m)))
}

/// The differences of one tile, by part (empty: identical parts).
fn tile_diff(w: &WorldPackage, p: &WorldPackage) -> Vec<String> {
    let mut out = Vec::new();
    let (tw, tp) = (
        w.tiles.values().next().expect("tile"),
        p.tiles.values().next().expect("tile"),
    );
    if tw.heights != tp.heights {
        let (mut n, mut max) = (0, 0.0f32);
        for (a, b) in tw.heights.iter().zip(&tp.heights) {
            if a != b {
                n += 1;
                max = max.max((a - b).abs());
            }
        }
        out.push(format!(
            "heights: {n} of {} samples differ, largest {:.4} m",
            tw.heights.len(),
            max
        ));
    }
    if tw.roads != tp.roads {
        let n = tw
            .roads
            .iter()
            .zip(&tp.roads)
            .filter(|(a, b)| a != b)
            .count();
        out.push(format!(
            "road strips: {} vs {}, {n} differ",
            tw.roads.len(),
            tp.roads.len()
        ));
    }
    match (&w.landuse, &p.landuse) {
        (Some(a), Some(b)) if a != b => {
            let (ta, tb) = (a.tiles.values().next(), b.tiles.values().next());
            match (ta, tb) {
                (Some(x), Some(y)) => {
                    let cells = x
                        .classes
                        .iter()
                        .zip(&y.classes)
                        .filter(|(c, d)| c != d)
                        .count();
                    if cells > 0 {
                        out.push(format!("land use: {cells} of {} cells", x.classes.len()));
                    }
                    if x.water != y.water {
                        let ya: std::collections::BTreeMap<u32, f32> =
                            y.water.iter().copied().collect();
                        let mut max = 0.0f32;
                        let mut n = 0;
                        for (i, h) in &x.water {
                            match ya.get(i) {
                                Some(g) if g == h => {}
                                Some(g) => {
                                    n += 1;
                                    max = max.max((g - h).abs());
                                }
                                None => n += 1,
                            }
                        }
                        out.push(format!(
                            "water levels: {} vs {} vertices, {n} differ (largest {max:.3} m)",
                            x.water.len(),
                            y.water.len()
                        ));
                    }
                }
                _ => out.push("land use: one side has none".into()),
            }
        }
        (Some(_), None) | (None, Some(_)) => out.push("land use: one side has none".into()),
        _ => {}
    }
    let list = |what: &str, a: usize, b: usize, same: bool, out: &mut Vec<String>| {
        if !same {
            out.push(format!("{what}: {a} vs {b}, differ"));
        }
    };
    let count = |m: &Option<std::collections::BTreeMap<TileKey, Vec<_>>>| -> usize {
        m.as_ref().map_or(0, |m| m.values().map(Vec::len).sum())
    };
    list(
        "buildings",
        count(&w.buildings),
        count(&p.buildings),
        w.buildings == p.buildings,
        &mut out,
    );
    let bcount = |m: &Option<ocw_world::bridges::Bridges>| -> usize {
        m.as_ref().map_or(0, |m| m.values().map(Vec::len).sum())
    };
    list(
        "bridges",
        bcount(&w.bridges),
        bcount(&p.bridges),
        w.bridges == p.bridges,
        &mut out,
    );
    if w.obstacles != p.obstacles {
        out.push("obstacles (OBST) differ".into());
    }
    if w.look != p.look {
        out.push("look parts (water lines, forest, …) differ".into());
    }
    if w.junctions != p.junctions {
        out.push("strip edges (RDGE) differ".into());
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    assert!(
        args.len() >= 2,
        "usage: pieces WHOLE.ocwpkg PIECE.ocwpkg=S,W,N,E …"
    );
    let whole = load(&args[0]);
    let wg = whole.graph.as_ref().expect("the whole package has a graph");
    println!(
        "whole: {} – {} tiles, {} road edges, graph {:016x}",
        args[0],
        whole.tiles.len(),
        wg.edges.len(),
        wg.fingerprint()
    );
    let mut failed = false;
    let mut owned_by: std::collections::BTreeMap<TileKey, usize> = Default::default();
    for arg in &args[1..] {
        let (path, b) = arg.split_once('=').expect("PIECE=S,W,N,E");
        let v: Vec<f64> = b.split(',').map(|x| x.parse().expect("number")).collect();
        let b = (v[0], v[1], v[2], v[3]);
        let piece = load(path);
        let pg = piece.graph.as_ref().expect("the piece has a graph");
        println!("\npiece {path} ({b:?}):");
        let same_graph = pg.fingerprint() == wg.fingerprint() && **pg == **wg;
        println!(
            "  graph {:016x}: {}",
            pg.fingerprint(),
            if same_graph {
                "the whole package's (fingerprint and every value)"
            } else {
                "DIFFERS"
            }
        );
        failed |= !same_graph;
        let idx = |p: &WorldPackage| p.junctions.as_ref().and_then(|j| j.index.clone());
        let same_jnct = idx(&whole) == idx(&piece);
        println!(
            "  junction rules and places (JNCT): {}",
            if same_jnct { "identical" } else { "DIFFER" }
        );
        failed |= !same_jnct;
        let same_rlyr = whole.look.road_layers == piece.look.road_layers;
        println!(
            "  road layers (RLYR): {}",
            if same_rlyr { "identical" } else { "DIFFER" }
        );
        failed |= !same_rlyr;
        // Tiles.
        let (mut own_same, mut own_diff, mut margin_same, mut margin_diff, mut missing) =
            (0, 0, 0, 0, 0);
        let mut lines = Vec::new();
        for key in piece.tiles.keys() {
            let is_own = own(&piece, b, *key);
            if is_own {
                *owned_by.entry(*key).or_default() += 1;
            }
            if !whole.tiles.contains_key(key) {
                missing += 1;
                lines.push(format!(
                    "  tile {},{}: not in the whole package",
                    key.x, key.z
                ));
                continue;
            }
            let (mut tw, tp) = (tile_package(&whole, *key), tile_package(&piece, *key));
            // The package's name is not the tile's.
            tw.name.clone_from(&tp.name);
            let same = tw.to_bytes() == tp.to_bytes();
            match (is_own, same) {
                (true, true) => own_same += 1,
                (false, true) => margin_same += 1,
                (true, false) => own_diff += 1,
                (false, false) => margin_diff += 1,
            }
            if !same {
                let d = tile_diff(&tw, &tp);
                lines.push(format!(
                    "  tile {},{} ({}): {}",
                    key.x,
                    key.z,
                    if is_own { "own" } else { "margin" },
                    if d.is_empty() {
                        "bytes differ (parts equal)".to_string()
                    } else {
                        d.join("; ")
                    }
                ));
            }
        }
        let whole_own = whole.tiles.keys().filter(|k| own(&whole, b, **k)).count();
        println!(
            "  own tiles: {own_same} identical, {own_diff} differ ({whole_own} in the whole package's cover there); margin tiles: {margin_same} identical, {margin_diff} differ; {missing} not in the whole package",
        );
        failed |= own_diff > 0 || own_same + own_diff != whole_own;
        for l in lines.iter().take(400) {
            println!("{l}");
        }
        if lines.len() > 400 {
            println!("  … {} more", lines.len() - 400);
        }
        // Package-wide parts owned by the piece.
        let places = |p: &WorldPackage| -> Vec<String> {
            let mut v: Vec<String> = p
                .places
                .iter()
                .flat_map(|pl| pl.places.iter())
                .filter(|x| own_point(&piece, b, [f64::from(x.pos[0]), f64::from(x.pos[1])]))
                .map(|x| format!("{:?}", x))
                .collect();
            v.sort();
            v
        };
        let marks = |p: &WorldPackage| -> Vec<String> {
            let mut v: Vec<String> = p
                .places
                .iter()
                .flat_map(|pl| pl.landmarks.iter())
                .filter(|x| own_point(&piece, b, [f64::from(x.pos[0]), f64::from(x.pos[1])]))
                .map(|x| format!("{:?}", x))
                .collect();
            v.sort();
            v
        };
        for (what, a, c) in [
            ("places (PLCE)", places(&whole), places(&piece)),
            ("landmarks (LMRK)", marks(&whole), marks(&piece)),
        ] {
            let sa: BTreeSet<&String> = a.iter().collect();
            let sc: BTreeSet<&String> = c.iter().collect();
            let d = sa.symmetric_difference(&sc).count();
            println!(
                "  {what} in its own tiles: {} whole, {} piece, {d} differ",
                a.len(),
                c.len()
            );
            failed |= d > 0;
        }
        // Traffic rules of the edges whose middle lies in the own tiles.
        if let (Some(tw), Some(tp)) = (&whole.traffic, &piece.traffic) {
            let (mut n, mut d) = (0, 0);
            let mut examples = Vec::new();
            for e in &wg.edges {
                let (a, c) = (wg.vertices[e.from.0 as usize], wg.vertices[e.to.0 as usize]);
                if !own_point(&piece, b, [(a[0] + c[0]) / 2.0, (a[1] + c[1]) / 2.0]) {
                    continue;
                }
                n += 1;
                if tw.get(e.id) != tp.get(e.id) || tw.controls_on(e.id) != tp.controls_on(e.id) {
                    d += 1;
                    if examples.len() < 5 {
                        examples.push(format!("{} (w{})", e.id.0, e.osm_way));
                    }
                }
            }
            println!(
                "  traffic rules (TRFC) of the {n} edges whose middle is its own: {d} differ{}",
                if examples.is_empty() {
                    String::new()
                } else {
                    format!(", e.g. {}", examples.join(", "))
                }
            );
            failed |= d > 0;
            let stops = |t: &ocw_world::traffic::TrafficData| -> Vec<String> {
                let mut v: Vec<String> = t
                    .stops
                    .iter()
                    .filter(|s| own_point(&piece, b, [f64::from(s.pos[0]), f64::from(s.pos[1])]))
                    .map(|s| format!("{s:?}"))
                    .collect();
                v.sort();
                v
            };
            let (sa, sb) = (stops(tw), stops(tp));
            let sd = sa
                .iter()
                .collect::<BTreeSet<_>>()
                .symmetric_difference(&sb.iter().collect())
                .count();
            println!(
                "  bus stops in its own tiles: {} whole, {} piece, {sd} differ; bus lines: {} whole, {} piece",
                sa.len(),
                sb.len(),
                tw.bus_routes.len(),
                tp.bus_routes.len()
            );
            failed |= sd > 0;
        }
        let aero = |p: &WorldPackage| p.aero.as_ref().map_or(0, |a| a.aerodromes.len());
        println!(
            "  aerodromes (AERO): {} whole, {} piece{}",
            aero(&whole),
            aero(&piece),
            if whole.aero == piece.aero {
                " (identical)"
            } else {
                ""
            }
        );
    }
    let twice = owned_by.values().filter(|n| **n > 1).count();
    let none = whole
        .tiles
        .keys()
        .filter(|k| !owned_by.contains_key(k))
        .count();
    println!(
        "\nall pieces: {} tiles owned, {twice} owned twice, {none} of the whole package's {} owned by no piece",
        owned_by.len(),
        whole.tiles.len()
    );
    failed |= twice > 0;
    if failed {
        println!("result: NOT seamless (see above)");
        std::process::exit(1);
    }
    println!("result: every own tile and owned part identical to the whole package");
}
