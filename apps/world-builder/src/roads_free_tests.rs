//! No ground and no water on a road (spec 4.8.6 *Rule: nothing obstructs
//! the road*, stage 3), on real places cut out of the Liechtenstein build
//! of 2026-12-25 before the fix (`fixtures/*.txt`): their junctions and
//! squares made as the builder makes them, swept as both apps draw them.

use std::collections::BTreeMap;
use std::sync::Arc;

use ocw_render::road_rules::RuleFinding;
use ocw_render::road_rules::clear::{DRESS, TERRAIN, WATER, measure_clear};
use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
use ocw_world::landuse::{LandClass, LandUse, LandUseTile};
use ocw_world::package::{TileKey, WorldPackage};
use ocw_world::water_lines::{WaterLine, WaterLines};
use ocw_worldgen::road_places;

use crate::ground_marks::Marks;
use crate::{PackageArgs, SourceArgs, settle_changed, settle_under_drawn_roads};

const KEY: TileKey = TileKey { x: 0, z: 0 };
const N: usize = 201;

fn class(s: &str) -> RoadClass {
    use RoadClass::*;
    [
        Trunk,
        Primary,
        Secondary,
        Tertiary,
        Unclassified,
        Residential,
        Service,
        Track,
        Cycleway,
        Path,
    ]
    .into_iter()
    .find(|c| format!("{c:?}") == s)
    .expect("a road class")
}

fn numbers<T: std::str::FromStr>(s: &str) -> Vec<T> {
    s.split_whitespace()
        .map(|x| x.parse().ok().expect("a number"))
        .collect()
}

/// The world of a cut-out: its middle at (500, 500) of one tile, the ground
/// outside the window far below.
fn cut_out(text: &str) -> WorldPackage {
    let mut g = RoadGraph::default();
    let mut heights: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    let mut water: Vec<(u32, f32)> = Vec::new();
    let mut wet: Vec<usize> = Vec::new();
    let mut streams: Vec<WaterLine> = Vec::new();
    for l in text.lines() {
        let (tag, rest) = l.split_at(l.len().min(2));
        match tag.trim() {
            "v" => {
                let v: Vec<f64> = numbers(rest);
                g.vertices.push([v[0], v[1]]);
            }
            "e" => {
                let p: Vec<&str> = rest.split(';').collect();
                let h: Vec<&str> = p[0].split_whitespace().collect();
                let i = g.edges.len();
                g.edges.push(Edge {
                    id: EdgeId(i as u64 + 1),
                    from: VertexId(h[0].parse().expect("a vertex")),
                    to: VertexId(h[1].parse().expect("a vertex")),
                    points: numbers::<f64>(p[1]).as_chunks::<2>().0.to_vec(),
                    class: class(h[2]),
                    name: None,
                    width_m: h[3].parse().expect("a width"),
                    bridge: h[4] == "1",
                    tunnel: h[5] == "1",
                    dead_end_m: None,
                    boundary: false,
                    oneway: match h[6] {
                        "Forward" => Oneway::Forward,
                        "Backward" => Oneway::Backward,
                        _ => Oneway::No,
                    },
                    bike: Default::default(),
                    osm_way: h[7].parse().expect("a way"),
                    profile: numbers(p[2]),
                });
            }
            "h" => {
                let v: Vec<f64> = numbers(rest);
                let (k, i0) = (v[0] as usize, v[1] as usize);
                for (i, h) in v[2..].iter().enumerate() {
                    heights.insert((k, i0 + i), *h);
                }
            }
            "w" => {
                let v: Vec<f64> = numbers(rest);
                water.push(((v[1] as usize * N + v[0] as usize) as u32, v[2] as f32));
            }
            "c" => {
                let p: Vec<&str> = rest.split_whitespace().collect();
                let (k, i0): (usize, usize) = (
                    p[0].parse().expect("a row"),
                    p[1].parse().expect("a column"),
                );
                let row = p[2].bytes().enumerate().filter(|(_, c)| *c == b'1');
                wet.extend(row.map(|(i, _)| k * (N - 1) + i0 + i));
            }
            "s" => {
                let points = numbers::<f32>(rest).as_chunks::<4>().0.to_vec();
                streams.push(WaterLine {
                    width_m: points[0][3],
                    points,
                });
            }
            _ => {}
        }
    }
    let low = heights.values().fold(f64::INFINITY, |a, b| a.min(*b)) - 5.0;
    let ground = |x: f64, z: f64| {
        let q = ((z / 5.0).round() as usize, (x / 5.0).round() as usize);
        heights.get(&q).copied().unwrap_or(low)
    };
    let mut pkg = ocw_world::passages::fixture::package("Cut-out", g, &ground);
    if !water.is_empty() {
        let mut classes = vec![LandClass::default(); (N - 1) * (N - 1)];
        for c in wet {
            classes[c] = LandClass::Water;
        }
        water.sort_by_key(|w| w.0);
        pkg.landuse = Some(LandUse {
            cells: N as u32 - 1,
            tiles: BTreeMap::from([(KEY, LandUseTile { classes, water })]),
        });
    }
    if !streams.is_empty() {
        pkg.look.water_lines = Some(WaterLines::from_lines(&streams, 1000.0));
    }
    let g = pkg.graph.clone().expect("roads");
    let mut index = ocw_worldgen::junctions::junction_index(&g, true);
    index.places = road_places::places_of(&pkg, Arc::new(index.clone()))
        .0
        .into();
    pkg.junctions =
        ocw_worldgen::junctions::junction_data_with(&pkg, Arc::new(index)).map(Arc::new);
    pkg
}

/// The area (m²) of a class on the roads.
fn area(pkg: &WorldPackage, key: &str) -> f64 {
    let r = measure_clear(pkg, None);
    r.findings
        .iter()
        .filter(|f| f.key == key)
        .map(|f| f64::from(f.value))
        .sum()
}

/// A step of the cut-out before and after the roads as drawn are settled.
fn before_and_after(text: &str, key: &str) -> (f64, WorldPackage) {
    let mut pkg = cut_out(text);
    let before = area(&pkg, key);
    settle_under_drawn_roads(&mut pkg);
    assert_eq!(area(&pkg, key), 0.0, "{key} after the settling");
    (before, pkg)
}

/// 47.10702 N 9.53270 E: the ground on a slope stood 21 – 23 cm above a
/// cobbled square, 1.5 m into it. The builder knew the strips and the
/// junction surfaces, not the square.
#[test]
fn the_ground_beside_a_square_stays_under_it() {
    let (before, pkg) = before_and_after(include_str!("fixtures/square.txt"), TERRAIN);
    assert!(before > 1.0, "{before} m²");
    // The server's and the prediction's ground is the one drawn: under the
    // square where the notch was.
    let pts =
        ocw_render::road_rules::drawn::points(&pkg, &|p| (p[0] - 500.0).hypot(p[2] - 500.0) < 6.0);
    assert!(pts.len() > 100);
    for p in pts {
        let h = pkg.surface_height(p[0], p[2]).expect("ground");
        assert!(h <= p[1] - 0.04, "{p:?}: {h}");
    }
}

/// 47.14681 N 9.53495 E: a 1.8 m path along a slope, its uphill edge under
/// the ground.
#[test]
fn the_ground_beside_a_narrow_path_stays_under_it() {
    let (before, _) = before_and_after(include_str!("fixtures/path.txt"), TERRAIN);
    assert!(before > 1.0, "{before} m²");
}

/// 47.10801 N 9.52233 E: the river's level stood 0.9 m over the cycleway
/// on its bank.
#[test]
fn a_river_beside_a_road_stays_off_it() {
    let (before, _) = before_and_after(include_str!("fixtures/lake.txt"), WATER);
    assert!(before > 20.0, "{before} m²");
}

/// 47.16977 N 9.53306 E: a stream drawn across a path that has no bridge.
#[test]
fn a_stream_ends_at_a_path_without_a_bridge() {
    let (before, pkg) = before_and_after(include_str!("fixtures/stream.txt"), WATER);
    assert!(before > 1.0, "{before} m²");
    let lines = pkg.look.water_lines.expect("the stream goes on");
    assert!(lines.tiles[&KEY].len() >= 2, "on both sides");
}

/// 47.0791 N 9.5390 E: the bank of a hairpin's upper leg over the lower
/// one is the road's own dress, not the ground: the sweep finds it as such
/// (it saw nothing of it before: a road's own dress more than 2.2 m up was
/// left to the passages), and no terrain lies on the track.
#[test]
fn a_hairpins_bank_over_its_lower_leg_is_the_roads_dress() {
    let pkg = cut_out(include_str!("fixtures/hairpin.txt"));
    let r = measure_clear(&pkg, None);
    // Over the lower leg in the middle, higher than the passages look.
    let bank = |f: &&RuleFinding| {
        let up = f
            .note
            .split_once(" from ")
            .and_then(|n| n.1.split_once(" m "));
        f.key == DRESS
            && (f.at[0] - 500.0).hypot(f.at[2] - 500.0) < 6.0
            && up.is_some_and(|u| u.0.parse::<f64>().is_ok_and(|u| (2.5..3.0).contains(&u)))
    };
    let high: f32 = r.findings.iter().filter(bank).map(|f| f.value).sum();
    assert!(high > 0.5, "{:#?}", r.findings);
    assert_eq!(area(&pkg, TERRAIN), 0.0);
}

/// A mound the tunnels' step raises beside a road after the settling
/// slopes over it.
#[test]
fn ground_raised_after_the_settling_is_laid_under_the_road_again() {
    let mut pkg = cut_out(include_str!("fixtures/path.txt"));
    settle_under_drawn_roads(&mut pkg);
    let p =
        ocw_render::road_rules::drawn::points(&pkg, &|p| (p[0] - 500.0).hypot(p[2] - 500.0) < 8.0)
            [0];
    let v = [p[0], p[2]].map(|x| (x / 5.0).round() as usize);
    pkg.tiles.get_mut(&KEY).expect("the tile").heights[v[1] * N + v[0]] += 4.0;
    assert!(area(&pkg, TERRAIN) > 0.0);
    settle_under_drawn_roads(&mut pkg);
    assert_eq!(area(&pkg, TERRAIN), 0.0);
}

/// Only what changed is settled again (Tenerife, 2026-12-27: an hour of
/// sweeps over the whole island for the ends of some tunnels): nothing
/// without a change, and a change where it is, with the same result.
#[test]
fn only_the_tiles_that_changed_are_settled_again() {
    let mut pkg = cut_out(include_str!("fixtures/path.txt"));
    let mut had = Marks::default();
    let all = settle_changed(&mut pkg, &mut had);
    assert!(all[0].contains("in 1 of 1 tiles"), "{}", all[0]);
    let none = settle_changed(&mut pkg, &mut had);
    assert!(none[0].contains("in 0 of 1 tiles"), "{}", none[0]);
    // Far from any other tile: its neighbours alone are looked at.
    let mut wide = pkg.clone();
    let far = TileKey { x: 5, z: 5 };
    wide.tiles.insert(far, pkg.tiles[&KEY].clone());
    assert_eq!(had.changed(&wide).into_iter().collect::<Vec<_>>(), [far]);
    // A change in a tile's middle is its own, near a border the next one's
    // too.
    let mut row = pkg.clone();
    let next = TileKey {
        x: KEY.x + 1,
        z: KEY.z,
    };
    row.tiles.insert(next, pkg.tiles[&KEY].clone());
    let was = Marks::of(&row);
    let changed = |i: usize| {
        let mut row = row.clone();
        row.tiles.get_mut(&KEY).expect("the tile").heights[100 * N + i] += 0.1;
        was.changed(&row).into_iter().collect::<Vec<_>>()
    };
    assert_eq!(changed(100), [KEY]);
    assert_eq!(changed(195), [KEY, next]);
    // Raised somewhere: as if all were settled.
    for h in &mut pkg.tiles.get_mut(&KEY).expect("the tile").heights {
        *h += 0.3;
    }
    let mut whole = pkg.clone();
    settle_changed(&mut pkg, &mut had);
    settle_under_drawn_roads(&mut whole);
    assert_eq!(pkg.tiles[&KEY].heights, whole.tiles[&KEY].heights);
    assert_eq!(area(&pkg, TERRAIN), 0.0);
}

/// Water that only dries up in the last look leaves nothing to look at (the
/// tunnels' step swept all of Tenerife again for five grid points,
/// 2026-12-28).
#[test]
fn water_drying_up_leaves_no_tile_to_settle_again() {
    use ocw_world::landuse::{LandClass, LandUse, LandUseTile};
    let mut pkg = cut_out(include_str!("fixtures/path.txt"));
    settle_under_drawn_roads(&mut pkg);
    // A sheet 10 m over the ground, far from the path.
    let heights = &pkg.tiles[&KEY].heights;
    let water: Vec<(u32, f32)> = (20..26)
        .flat_map(|k| (20..26).map(move |i| k * N + i))
        .map(|at| (at as u32, heights[at] + 10.0))
        .collect();
    let t = LandUseTile {
        classes: vec![LandClass::Meadow; 4],
        water,
    };
    pkg.landuse = Some(LandUse {
        cells: 2,
        tiles: [(KEY, t)].into(),
    });
    let mut had = Marks::default();
    settle_changed(&mut pkg, &mut had);
    assert!(pkg.landuse.as_ref().unwrap().tiles[&KEY].water.is_empty());
    assert!(had.changed(&pkg).is_empty());
}

/// A road crossing between the portals of two tunnels, under a slope of 45
/// degrees, with `more` lines.
fn between_two_portals(more: &str) -> WorldPackage {
    let level = |n: usize| "100 ".repeat(n);
    let mut text =
        String::from("v 400 502.5\nv 500 502.5\nv 508 502.5\nv 600 502.5\nv 508 450\nv 508 555\n");
    let mut road = |a: usize, b: usize, w: f64, tunnel: u8, p: [[f64; 2]; 2]| {
        let l = (p[1][0] - p[0][0]).hypot(p[1][1] - p[0][1]);
        let n = (l / 5.0).ceil() as usize + 1;
        text += &format!(
            "e {a} {b} Residential {w} 0 {tunnel} No {a}{b};{} {} {} {};{}\n",
            p[0][0],
            p[0][1],
            p[1][0],
            p[1][1],
            level(n)
        );
    };
    road(0, 1, 3.0, 1, [[400.0, 502.5], [500.0, 502.5]]);
    road(1, 2, 3.0, 0, [[500.0, 502.5], [508.0, 502.5]]);
    road(2, 3, 3.0, 1, [[508.0, 502.5], [600.0, 502.5]]);
    road(4, 2, 10.0, 0, [[508.0, 450.0], [508.0, 502.5]]);
    road(2, 5, 10.0, 0, [[508.0, 502.5], [508.0, 555.0]]);
    // A slope of 45 degrees over the tunnel, 2 m of ground over the roads.
    let hill: String = (76..=123)
        .map(|i: i32| format!("{} ", 102 + 5 * (100 - i).max(0)))
        .collect();
    for k in 86..=115 {
        text += &format!("h {k} 76 {hill}\n");
    }
    text += more;
    let mut pkg = cut_out(&text);
    use ocw_world::tunnels::{Section, SectionKind, TunnelSections};
    let whole = |kind| {
        vec![Section {
            from: 0.0,
            to: 100.0,
            kind,
        }]
    };
    pkg.look.tunnels = Some(TunnelSections {
        edges: [
            (1, whole(SectionKind::Bored)),
            (3, whole(SectionKind::Open)),
        ]
        .into(),
    });
    pkg
}

/// The ground in front of a portal is cut away when drawn as far as it lies
/// over the road: laid under a road crossing there it ends sooner, and what
/// lies behind the crossing is settled too, on a tunnel's way in a cutting
/// (no strip of the package's; Andorra, 2026-12-26:
/// 44 m² on way 124674263).
#[test]
fn the_ground_behind_a_crossing_before_a_portal_is_settled() {
    let mut pkg = between_two_portals("");
    assert!(area(&pkg, TERRAIN) > 10.0);
    settle_under_drawn_roads(&mut pkg);
    assert_eq!(area(&pkg, TERRAIN), 0.0);
    // Not dug down in front of the portal.
    let h = pkg.surface_height(500.0, 502.5).expect("ground");
    assert!(h > 99.8, "{h}");
}

/// A tank on a slope too steep for any level of it dries up, and its bed,
/// dug for the water, is the slope again: no hollow is left (Tenerife,
/// 15438, -12318, 2026-12-28: up to 3.4 m deep beside the road), and the road
/// below stays free.
#[test]
fn the_bed_of_a_dried_tank_is_filled_back_to_the_land() {
    let slope = |i: usize| 100.0 + 3.0 * (i as f32 - 140.0);
    let level = format!("{} ", slope(138) + 0.1).repeat(21);
    let mut text = String::from("v 690 700\nv 690 800\n");
    text += &format!("e 0 1 Path 1.8 0 0 No 1;690 700 690 800;{level}\n");
    let tank = |i: usize, k: usize| (141..=145).contains(&i) && (147..=152).contains(&k);
    for k in 130..=170 {
        text += &format!("h {k} 130 ");
        for i in 130..=165 {
            let h = slope(i);
            text += &format!("{} ", if tank(i, k) { h.min(110.0) } else { h });
        }
        text += "\n";
    }
    for (i, k) in (147..=152).flat_map(|k| (141..=145).map(move |i| (i, k))) {
        text += &format!("w {i} {k} 111\n");
    }
    let mut pkg = cut_out(&text);
    let lines = settle_changed(&mut pkg, &mut Marks::default());
    assert!(lines.iter().any(|l| l.contains("filled back")), "{lines:?}");
    let left = pkg.landuse.as_ref().map(|l| &l.tiles[&KEY]);
    let h = &pkg.tiles[&KEY].heights;
    let mut dry = 0;
    for (i, k) in (147..=152).flat_map(|k| (141..=145).map(move |i| (i, k))) {
        let at = k * N + i;
        if left.is_some_and(|l| l.water_level(at as u32).is_some()) {
            continue;
        }
        dry += 1;
        let off = h[at] - slope(i);
        assert!((-0.5..1.5).contains(&off), "{i}, {k}: {off} m off the land");
    }
    assert!(dry >= 6, "{dry} dry");
    assert_eq!(area(&pkg, TERRAIN), 0.0);
}

/// The ground on a tube's floor is laid once, however often the ground is
/// looked at again for a bank elsewhere: each look ate one grid cell more of
/// the hill behind the portal (Tenerife, way 25344485, 2026-12-28: 10 m).
#[test]
fn a_bank_elsewhere_does_not_eat_into_the_hill_over_a_tunnel() {
    // A path on a plain of its own, 2 m under a lake.
    let mut lake = String::from("v 700 700\nv 800 700\n");
    let level = "100 ".repeat(21);
    lake += &format!("e 6 7 Path 1.8 0 0 No 67;700 700 800 700;{level}\n");
    for k in 125..=155 {
        lake += &format!("h {k} 135 {}\n", "100 ".repeat(31));
        for i in 135..=165 {
            lake += &format!("w {i} {k} 102\n");
        }
    }
    let hill = |mut pkg: WorldPackage| {
        let lines = settle_changed(&mut pkg, &mut Marks::default());
        let looks = (lines.iter())
            .filter(|l| l.contains("terrain settled under"))
            .count();
        let h = &pkg.tiles[&KEY].heights;
        let near: Vec<f32> = (86..=115)
            .flat_map(|k| h[k * N + 76..=k * N + 100].to_vec())
            .collect();
        (looks, near)
    };
    let (once, alone) = hill(between_two_portals(""));
    let (again, beside) = hill(between_two_portals(&lake));
    assert!(once == 1 && again > 1, "{once} and {again} looks");
    let other: Vec<_> = (alone.iter().zip(&beside).enumerate())
        .filter(|(_, (a, b))| a != b)
        .map(|(at, (a, b))| (76 + at % 25, 86 + at / 25, *a, *b))
        .collect();
    assert!(other.is_empty(), "column, row, alone, beside: {other:?}");
}

/// The post-steps settle what they leave: run as the build runs them, on a
/// package whose ground lies on a square.
#[test]
fn the_steps_after_the_package_lay_the_ground_under_the_roads() {
    let dir = tempfile::tempdir().expect("a folder");
    let pkg = cut_out(include_str!("fixtures/square.txt"));
    assert!(area(&pkg, TERRAIN) > 1.0);
    let before = dir.path().join("before.ocwpkg");
    std::fs::write(&before, pkg.to_bytes()).expect("written");
    let after = |name: &str| dir.path().join(format!("{name}.ocwpkg"));
    crate::tunnels(&before, Some(after("tunnels")), &[], true, None);
    let pkg = crate::read_package(&after("tunnels"));
    assert_eq!(area(&pkg, TERRAIN), 0.0);
}

/// Two ways under a road that the walls beside them closed (2026-12-27): a
/// path and a trunk road with a square beside them, whose verge and wall ran
/// straight on between two of its points over the bend of the way.
#[test]
fn nothing_beside_a_way_under_a_road_stands_in_it() {
    for (name, text) in [
        ("path", include_str!("fixtures/path-corner.txt")),
        ("roundabout", include_str!("fixtures/roundabout.txt")),
    ] {
        let (r, n) = ocw_render::passages::measure_passages(&cut_out(text), None);
        assert!(n > 0, "{name}: no passages");
        let closed: Vec<&RuleFinding> = (r.findings.iter())
            .filter(|f| f.key == ocw_render::passages::CLOSED)
            .collect();
        assert!(closed.is_empty(), "{name}: {closed:?}");
    }
}

/// A protobuf field with its bytes.
fn field(n: u64, b: &[u8]) -> Vec<u8> {
    [varint(n << 3 | 2), varint(b.len() as u64), b.to_vec()].concat()
}

fn varint(mut v: u64) -> Vec<u8> {
    let mut out = Vec::new();
    while v >= 128 {
        out.push(v as u8 | 128);
        v >>= 7;
    }
    out.push(v as u8);
    out
}

/// A field with a number.
fn number(n: u64, v: u64) -> Vec<u8> {
    [varint(n << 3), varint(v)].concat()
}

fn zigzag(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

/// An OSM extract of the roads of `pkg` and a stream, uncompressed.
fn extract(pkg: &WorldPackage, stream: &[[f64; 2]], proj: &ocw_world::geo::Projection) -> Vec<u8> {
    let g = pkg.graph.as_deref().expect("roads");
    let mut strings: Vec<String> = vec![String::new()];
    let mut id = |s: String| {
        strings.iter().position(|x| *x == s).unwrap_or_else(|| {
            strings.push(s);
            strings.len() - 1
        }) as u64
    };
    let (mut nodes, mut ways) = (Vec::new(), Vec::new());
    let mut node = |nid: u64, p: [f64; 2]| {
        let (lat, lon) = proj.unproject(p);
        let deg = |v: f64| zigzag((v * 1e7).round() as i64);
        let n = [
            number(1, zigzag(nid as i64)),
            number(8, deg(lat)),
            number(9, deg(lon)),
        ];
        nodes.extend(field(1, &n.concat()));
    };
    for (i, v) in g.vertices.iter().enumerate() {
        node(1 + i as u64, *v);
    }
    let mut next = 1000;
    let mut lines = Vec::new();
    for e in &g.edges {
        let mut refs = vec![u64::from(e.from.0) + 1];
        for p in &e.points[1..e.points.len() - 1] {
            next += 1;
            node(next, *p);
            refs.push(next);
        }
        refs.push(u64::from(e.to.0) + 1);
        let class = format!("{:?}", e.class).to_lowercase();
        lines.push((refs, [("highway", class), ("width", e.width_m.to_string())]));
    }
    let refs = (stream.iter())
        .map(|p| {
            next += 1;
            node(next, *p);
            next
        })
        .collect();
    lines.push((refs, [("waterway", "stream".into()), ("width", "3".into())]));
    for (i, (refs, tags)) in lines.into_iter().enumerate() {
        let packed = |l: Vec<u64>| l.into_iter().flat_map(varint).collect::<Vec<u8>>();
        let keys = packed(tags.iter().map(|t| id(t.0.into())).collect());
        let values = packed(tags.iter().map(|t| id(t.1.clone())).collect());
        let steps = (0..refs.len())
            .map(|k| refs[k] as i64 - if k == 0 { 0 } else { refs[k - 1] as i64 })
            .map(zigzag);
        let w = [
            number(1, 1 + i as u64),
            field(2, &keys),
            field(3, &values),
            field(8, &packed(steps.collect())),
        ];
        ways.extend(field(3, &w.concat()));
    }
    let table: Vec<u8> = strings
        .iter()
        .flat_map(|s| field(1, s.as_bytes()))
        .collect();
    let block = [field(1, &table), field(2, &nodes), field(2, &ways)].concat();
    let header = [field(4, b"OsmSchema-V0.6"), field(4, b"DenseNodes")].concat();
    let blob = |kind: &[u8], payload: &[u8]| {
        let b = [field(1, payload), number(2, payload.len() as u64)].concat();
        let h = [field(1, kind), number(3, b.len() as u64)].concat();
        [&(h.len() as u32).to_be_bytes()[..], &h, &b].concat()
    };
    [blob(b"OSMHeader", &header), blob(b"OSMData", &block)].concat()
}

/// Streets meeting at three corners close to each other: a square.
const SQUARE: &str = "\
v 494 500
v 506 500
v 500 510
v 420 480
v 580 490
v 505 590
v 500 420
e 0 1 Residential 5 0 0 No 1; 494 500 506 500; 0
e 1 2 Residential 5 0 0 No 2; 506 500 500 510; 0
e 2 0 Residential 5 0 0 No 3; 500 510 494 500; 0
e 3 0 Residential 5 0 0 No 4; 420 480 494 500; 0
e 1 4 Residential 5 0 0 No 5; 506 500 580 490; 0
e 2 5 Residential 5 0 0 No 6; 500 510 505 590; 0
e 0 6 Residential 5 0 0 No 7; 494 500 500 420; 0
h 0 0 0";

/// `package` settles the ground and cuts the streams under the roads it
/// makes at its end: streets and a stream built from an extract and a slope,
/// as a world build does.
#[test]
fn a_built_package_has_no_ground_and_no_water_on_its_roads() {
    let dir = tempfile::tempdir().expect("a folder");
    let at = |name: &str| dir.path().join(name);
    let cut = cut_out(SQUARE);
    let stream = [
        [560.0, 440.0],
        [550.0, 480.0],
        [545.0, 520.0],
        [540.0, 560.0],
    ];
    let origin = (47.5, 9.5);
    let proj =
        ocw_world::geo::Projection::Local(ocw_world::geo::LocalProjection::new(origin.0, origin.1));
    std::fs::write(at("a.osm.pbf"), extract(&cut, &stream, &proj)).expect("written");
    // A slope of 7 in 10, every 3 seconds.
    let slope: Vec<u8> = (0..1201 * 1201)
        .flat_map(|i| {
            let (r, c) = (f64::from(i / 1201), f64::from(i % 1201));
            let h = 4000.0 + (c - 600.0) * 62.6 * 0.5 - (r - 600.0) * 92.6 * 0.5;
            (h.clamp(0.0, 8000.0) as i16).to_be_bytes()
        })
        .collect();
    std::fs::write(at("N47E009.hgt"), slope).expect("written");
    let (w, e, s, n) = (9.495, 9.515, 47.485, 47.505);
    std::fs::write(
        at("a.poly"),
        format!("a\n1\n {w} {s}\n {e} {s}\n {e} {n}\n {w} {n}\n {w} {s}\nEND\nEND\n"),
    )
    .expect("written");
    // The steep crossing of these streets breaks other rules.
    crate::quality_cmd::set_mode(ocw_worldgen::findings::Mode::Report);
    crate::package(PackageArgs {
        src: SourceArgs {
            pbf: vec![at("a.osm.pbf")],
            poly: vec![at("a.poly")],
            hgt: vec![at("N47E009.hgt")],
            dem: Vec::new(),
            dem_cell: None,
        },
        name: "A square".into(),
        samples: 201,
        margin_tiles: 0,
        tiles_near_roads: true,
        land_tiles: false,
        landuse_cells: ocw_worldgen::landuse::CELLS,
        no_areas: false,
        water_detail: false,
        no_clean: false,
        bbox: None,
        origin: Some(origin),
        projection: ocw_worldgen::build::ProjectionChoice::Local,
        time_zone: None,
        out: at("a.ocwpkg"),
        patches: Vec::new(),
        strict_patch: false,
        dem_cache_mb: 64,
        dem_spill_dir: None,
        roads: None,
        piece_margin_tiles: 2,
    });
    let pkg = crate::read_package(&at("a.ocwpkg"));
    let index = pkg.junctions.as_ref().and_then(|j| j.index.clone());
    assert!(index.is_some_and(|i| !i.places.is_empty()), "no square");
    assert!(pkg.look.water_lines.is_some(), "no stream");
    assert_eq!((area(&pkg, TERRAIN), area(&pkg, WATER)), (0.0, 0.0));
    // The build has settled it: once more moves nothing.
    let mut again = pkg.clone();
    settle_under_drawn_roads(&mut again);
    assert_eq!(again.look.water_lines, pkg.look.water_lines);
    for (a, b) in again.tiles.values().zip(pkg.tiles.values()) {
        let moved = (a.heights.iter().zip(&b.heights)).fold(0.0f32, |m, (a, b)| m.max(b - a));
        assert!(moved < 0.003, "{moved} m");
    }
}

/// The build gives water over a path its bank, along the path, before the
/// shores are closed (the step's own line says so).
#[test]
fn water_over_a_path_gets_a_bank_beside_it() {
    let mut pkg = cut_out(include_str!("fixtures/path.txt"));
    settle_under_drawn_roads(&mut pkg);
    // A lake 2 m over the ground all over the window.
    let heights = &pkg.tiles[&KEY].heights;
    let low = heights.iter().copied().fold(f32::INFINITY, f32::min);
    let water: Vec<(u32, f32)> = (heights.iter().enumerate())
        .filter(|(_, h)| **h > low)
        .map(|(i, h)| (i as u32, h + 2.0))
        .collect();
    let t = LandUseTile {
        classes: vec![LandClass::Meadow; 4],
        water,
    };
    pkg.landuse = Some(LandUse {
        cells: 2,
        tiles: [(KEY, t)].into(),
    });
    let lines = settle_changed(&mut pkg, &mut Marks::default());
    let bank = (lines.iter())
        .find(|l| l.starts_with("clean: a bank between"))
        .unwrap_or_else(|| panic!("no bank: {lines:#?}"));
    assert!(!bank.contains(" 0 vertices raised"), "{bank}");
    assert_eq!(area(&pkg, WATER), 0.0);
    assert_eq!(area(&pkg, TERRAIN), 0.0);
}
