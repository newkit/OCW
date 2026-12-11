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
//!
//! `--join OUT.ocwpkg` also joins the pieces into one package as the grid
//! stage will (each tile and its parts from the piece that owns it; the
//! places, landmarks, traffic rules, bus stops and car parks from the
//! piece that owns their place or edge; the graph, junctions and the rest
//! package-wide from the first piece) and compares it with the whole
//! package: tiles and every section.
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

/// Merges the maps of `from` into `into`.
fn merge<K: Ord, V>(
    into: &mut Option<std::collections::BTreeMap<K, V>>,
    from: Option<std::collections::BTreeMap<K, V>>,
) {
    if let Some(m) = from {
        into.get_or_insert_with(Default::default).extend(m);
    }
}

/// A piece and its box (south, west, north, east).
type Piece = (WorldPackage, (f64, f64, f64, f64));

/// The pieces joined into one package (see the module docs).
fn join(pieces: &[Piece]) -> WorldPackage {
    let mut out = pieces[0].0.clone();
    out.tiles.clear();
    let mut landuse = None;
    let (mut buildings, mut bridges, mut obstacles, mut water_lines, mut strip_edges) =
        (None, None, None, None, None);
    let mut places: Vec<ocw_world::places::Place> = Vec::new();
    let mut landmarks = Vec::new();
    let mut traffic = out.traffic.as_deref().cloned();
    if let Some(t) = traffic.as_mut() {
        t.edges.clear();
        t.controls.clear();
        t.stops.clear();
        t.parking.clear();
    }
    let g = out.graph.clone().expect("a graph");
    let mid = |e: &ocw_world::graph::Edge| {
        let (a, c) = (g.vertices[e.from.0 as usize], g.vertices[e.to.0 as usize]);
        [(a[0] + c[0]) / 2.0, (a[1] + c[1]) / 2.0]
    };
    for (p, b) in pieces {
        let keep: BTreeSet<TileKey> = p.tiles.keys().copied().filter(|k| own(p, *b, *k)).collect();
        let c = p.cut(&keep);
        out.tiles.extend(c.tiles);
        if let Some(l) = c.landuse {
            landuse
                .get_or_insert_with(|| ocw_world::landuse::LandUse {
                    cells: l.cells,
                    tiles: Default::default(),
                })
                .tiles
                .extend(l.tiles);
        }
        merge(&mut buildings, c.buildings);
        merge(&mut bridges, c.bridges);
        merge(
            &mut obstacles,
            c.obstacles.as_ref().map(|o| o.tiles.clone()),
        );
        merge(&mut water_lines, c.look.water_lines.map(|w| w.tiles));
        merge(
            &mut strip_edges,
            c.junctions
                .as_ref()
                .and_then(|j| j.strip_edges.as_ref())
                .map(|s| s.tiles.clone()),
        );
        let own_at = |q: [f32; 2]| own_point(p, *b, [f64::from(q[0]), f64::from(q[1])]);
        if let Some(pl) = &p.places {
            places.extend(pl.places.iter().filter(|x| own_at(x.pos)).cloned());
            landmarks.extend(pl.landmarks.iter().filter(|x| own_at(x.pos)).cloned());
        }
        if let (Some(t), Some(pt)) = (traffic.as_mut(), p.traffic.as_deref()) {
            let owned: BTreeSet<ocw_world::graph::EdgeId> = g
                .edges
                .iter()
                .filter(|e| own_point(p, *b, mid(e)))
                .map(|e| e.id)
                .collect();
            t.edges.extend(
                pt.edges
                    .iter()
                    .filter(|(id, _)| owned.contains(id))
                    .map(|(k, v)| (*k, *v)),
            );
            t.controls.extend(
                pt.controls
                    .iter()
                    .filter(|c| owned.contains(&c.edge))
                    .cloned(),
            );
            t.stops
                .extend(pt.stops.iter().filter(|s| own_at(s.pos)).cloned());
            t.parking
                .extend(pt.parking.iter().filter(|s| own_at(s.pos)).cloned());
        }
    }
    out.landuse = landuse;
    out.buildings = buildings;
    out.bridges = bridges;
    out.obstacles = obstacles.map(|tiles| ocw_world::obstacles::Obstacles {
        tree_side: pieces[0].0.obstacles.as_ref().map_or(125, |o| o.tree_side),
        tiles,
    });
    out.look.water_lines = water_lines.map(|tiles| ocw_world::water_lines::WaterLines { tiles });
    if let Some(j) = out.junctions.as_mut() {
        let mut jd = (**j).clone();
        jd.strip_edges = strip_edges.map(|tiles| ocw_world::junction::section::StripEdges {
            fingerprint: g.fingerprint(),
            tiles,
        });
        *j = std::sync::Arc::new(jd);
    }
    // The stored orders: places by rank (normalised), controls by edge and
    // position, stops and car parks as the builder sorts them.
    out.places = Some(ocw_world::places::Places {
        places: {
            let mut v = places;
            ocw_world::places::Places::normalise(&mut v);
            v
        },
        landmarks: {
            let mut v = landmarks;
            ocw_world::landmarks::normalise(&mut v);
            v
        },
    });
    if let Some(mut t) = traffic {
        t.sort();
        out.traffic = Some(std::sync::Arc::new(t));
    }
    out.name = "joined".into();
    out
}

/// The joined package against the whole: tiles and each section.
fn compare_joined(whole: &WorldPackage, joined: &WorldPackage) -> bool {
    let mut w = whole.clone();
    w.name.clone_from(&joined.name);
    let tiles_same = w
        .tiles
        .keys()
        .filter(|k| tile_package(&w, **k).to_bytes() == tile_package(joined, **k).to_bytes())
        .count();
    println!(
        "\njoined: {} tiles, {tiles_same} identical to the whole package's {} tiles",
        joined.tiles.len(),
        w.tiles.len()
    );
    let parts: [(&str, bool); 12] = [
        ("graph", w.graph == joined.graph),
        ("land use (LUSE)", w.landuse == joined.landuse),
        ("buildings (BLDG)", w.buildings == joined.buildings),
        ("bridges (BRDG)", w.bridges == joined.bridges),
        ("obstacles (OBST)", w.obstacles == joined.obstacles),
        ("junctions (JNCT, RDGE)", w.junctions == joined.junctions),
        (
            "places and landmarks (PLCE, LMRK)",
            w.places == joined.places,
        ),
        ("water lines (WATR) on the tiles", {
            // Ribbons also reach tiles the package does not have; no
            // grid file holds those parts (counted below).
            let on_tiles = |p: &WorldPackage| {
                p.look.water_lines.as_ref().map(|w| {
                    w.tiles
                        .iter()
                        .filter(|(k, _)| p.tiles.contains_key(k))
                        .map(|(k, v)| (*k, v.clone()))
                        .collect::<std::collections::BTreeMap<_, _>>()
                })
            };
            on_tiles(&w) == on_tiles(joined)
        }),
        (
            "road layers (RLYR)",
            w.look.road_layers == joined.look.road_layers,
        ),
        ("tunnels (TUNL)", w.look.tunnels == joined.look.tunnels),
        (
            "the rest of the look (palette, roofs, seasons, forest, vegetation, orthophotos)",
            {
                let strip = |l: &ocw_world::look::RegionLook| {
                    let mut l = l.clone();
                    l.water_lines = None;
                    l.road_layers = None;
                    l.tunnels = None;
                    l
                };
                strip(&w.look) == strip(&joined.look)
            },
        ),
        (
            "region, time zone, projection",
            (&w.region, &w.time_zone, w.projection)
                == (&joined.region, &joined.time_zone, joined.projection),
        ),
    ];
    let mut ok = tiles_same == w.tiles.len() && joined.tiles.len() == w.tiles.len();
    for (what, same) in parts {
        println!("  {what}: {}", if same { "identical" } else { "DIFFER" });
        ok &= same;
    }
    if let (Some(a), Some(b)) = (w.traffic.as_deref(), joined.traffic.as_deref()) {
        let edges = a.edges == b.edges && a.controls == b.controls;
        // As sets (the order of the extract's nodes, not a part of the
        // world).
        let set = |v: Vec<String>| v.into_iter().collect::<BTreeSet<String>>();
        let stops = set(a.stops.iter().map(|x| format!("{x:?}")).collect())
            == set(b.stops.iter().map(|x| format!("{x:?}")).collect())
            && set(a.parking.iter().map(|x| format!("{x:?}")).collect())
                == set(b.parking.iter().map(|x| format!("{x:?}")).collect());
        println!(
            "  traffic rules and signals (TRFC): {}; bus stops and car parks: {}; bus lines: {} whole, {} joined (from the first piece: {})",
            if edges { "identical" } else { "DIFFER" },
            if stops { "identical" } else { "DIFFER" },
            a.bus_routes.len(),
            b.bus_routes.len(),
            if a.bus_routes == b.bus_routes {
                "identical"
            } else {
                "DIFFER – a later stage takes them whole from the roads pass"
            }
        );
        ok &= edges && stops;
    }
    println!(
        "  aerodromes (AERO, from the first piece): {}",
        if w.aero == joined.aero {
            "identical"
        } else {
            "DIFFER – a later stage takes them whole from the roads pass"
        }
    );
    let off = |p: &WorldPackage| {
        p.look.water_lines.as_ref().map_or(0, |w| {
            w.tiles.keys().filter(|k| !p.tiles.contains_key(k)).count()
        })
    };
    println!(
        "  water line parts on tiles outside the package: {} whole, {} joined (in no tile file)",
        off(&w),
        off(joined)
    );
    let same_bytes = w.to_bytes() == joined.to_bytes();
    println!(
        "  the whole package's bytes: {}",
        if same_bytes {
            "identical"
        } else {
            "differ (see above)"
        }
    );
    ok
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let join_out = args.iter().position(|a| a == "--join").map(|i| {
        let out = args.remove(i + 1);
        args.remove(i);
        out
    });
    let mut loaded: Vec<Piece> = Vec::new();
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
        loaded.push((piece, b));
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
    if let Some(out) = join_out {
        let joined = join(&loaded);
        std::fs::write(&out, joined.to_bytes()).unwrap_or_else(|e| panic!("{out}: {e}"));
        println!("\njoined package: {out}");
        failed |= !compare_joined(&whole, &joined);
    }
    if failed {
        println!("result: NOT seamless (see above)");
        std::process::exit(1);
    }
    println!("result: every own tile and owned part identical to the whole package");
}
