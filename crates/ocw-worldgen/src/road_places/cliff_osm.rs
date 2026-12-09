//! Measurement only (spec 4.8.10 W2c, the cliff places): how many of a
//! package's problem places – a cliff edge in the solved surface
//! ([`PlaceSurface::steps`]) or a hand-over sample over 30 cm – have a
//! mapped OSM line between their member roads that could keep the roads
//! apart (`barrier=retaining_wall | wall | kerb`, `man_made=embankment |
//! dyke`, `natural=cliff`, `area:highway=*`), and how many have only a
//! `width` tag on a member road. Changes nothing in the world building.
//!
//! Run on a build machine:
//! `OCW_PLACES_PKG=pkg OCW_CLIFF_PBF=a.osm.pbf[,b.osm.pbf] cargo test -p
//! ocw-worldgen --release --lib cliff_lines_of_a_package -- --ignored
//! --nocapture`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use ocw_world::junction::JunctionSet;
use ocw_world::junction::place::{HAND_OVER_M, PlaceSurface, StoredPlace};
use ocw_world::junction::placed::station;
use ocw_world::junction::{cumulative_lengths, frame_at};

type P2 = [f64; 2];

/// The line kinds, in the order of the exclusive split.
const KINDS: [&str; 7] = [
    "retaining_wall",
    "embankment",
    "kerb",
    "wall",
    "cliff",
    "dyke",
    "area:highway",
];

fn kind_of<'a>(mut tags: impl Iterator<Item = (&'a str, &'a str)>) -> Option<&'static str> {
    tags.find_map(|(k, v)| match (k, v) {
        ("barrier", "retaining_wall") => Some("retaining_wall"),
        ("barrier", "wall") => Some("wall"),
        ("barrier", "kerb") => Some("kerb"),
        ("man_made", "embankment") => Some("embankment"),
        ("man_made", "dyke") => Some("dyke"),
        ("natural", "cliff") => Some("cliff"),
        ("area:highway", _) => Some("area:highway"),
        _ => None,
    })
}

enum Found {
    Line(&'static str, Vec<i64>),
    Width(i64),
}

fn sub(a: P2, b: P2) -> P2 {
    [a[0] - b[0], a[1] - b[1]]
}

fn dist_seg(p: P2, a: P2, b: P2) -> f64 {
    let ab = sub(b, a);
    let l2 = ab[0] * ab[0] + ab[1] * ab[1];
    let t = if l2 < 1e-12 {
        0.0
    } else {
        ((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / l2
    }
    .clamp(0.0, 1.0);
    (p[0] - a[0] - ab[0] * t).hypot(p[1] - a[1] - ab[1] * t)
}

fn inside(p: P2, ring: &[P2]) -> bool {
    let mut c = false;
    let n = ring.len();
    for i in 0..n {
        let (a, b) = (ring[i], ring[(i + n - 1) % n]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            c = !c;
        }
    }
    c
}

/// A problem place and what was found for it.
#[derive(Default)]
struct Row {
    place: usize,
    rise: f64,
    hand_over: f64,
    /// Kinds of lines between two members at different heights, parallel.
    between: BTreeSet<&'static str>,
    /// Kinds of lines anywhere in the region (loose).
    near: BTreeSet<&'static str>,
    width_any: bool,
    width_all: bool,
}

#[test]
#[ignore = "needs a world package and its OSM extract"]
fn cliff_lines_of_a_package() {
    let (Ok(path), Ok(pbfs)) = (
        std::env::var("OCW_PLACES_PKG"),
        std::env::var("OCW_CLIFF_PBF"),
    ) else {
        return;
    };
    let pkg = ocw_world::WorldPackage::from_bytes(&std::fs::read(&path).unwrap()).unwrap();
    let proj = pkg.projection();
    let g = pkg.graph.clone().unwrap();
    let js = JunctionSet::with_index(&g, pkg.junctions.as_ref().and_then(|j| j.index_for(&g)));
    let recs = js.stored_places();

    // 1. The problem places: cliffs and hand-over.
    let mut rows: Vec<Row> = Vec::new();
    for (i, r) in recs.iter().enumerate() {
        let Some(f) = PlaceSurface::of(r) else {
            continue;
        };
        let rise = f.steps().iter().map(|s| s.dh).fold(0.0, f64::max);
        let has_step = !f.steps().is_empty();
        let mut hand_over = 0.0f64;
        if let Some(d) = js.place_surface(&g, i) {
            for (mi, m) in r.members.iter().enumerate() {
                let e = &g.edges[m.edge as usize];
                if e.points.len() < 2 {
                    continue;
                }
                let cum = cumulative_lengths(&e.points);
                let (s0, s1) = (f64::from(m.s0), f64::from(m.s1));
                let blend = HAND_OVER_M.min((s1 - s0) / 2.0);
                for (k, a, dir) in [(0, s0, 1.0), (1, s1, -1.0)] {
                    if !m.open[k] {
                        continue;
                    }
                    let mut t = 0.0;
                    while t <= blend {
                        let s = a + dir * t;
                        let (c, fw) = frame_at(&e.points, &cum, s);
                        for off in [-0.25, 0.0, 0.25] {
                            let u = off * e.width_m;
                            let q = [c[0] - fw[1] * u, c[1] + fw[0] * u];
                            if let (Some(dh), Some(want)) = (
                                d.height_at(q),
                                f.height_on(r, mi, s, q, || {
                                    js.strip_height(&g, m.edge as usize, s, q)
                                }),
                            ) {
                                hand_over = hand_over.max((dh - want).abs());
                            }
                        }
                        t += 0.1;
                    }
                }
            }
        }
        if has_step || hand_over > 0.3 {
            rows.push(Row {
                place: i,
                rise,
                hand_over,
                ..Row::default()
            });
        }
    }

    // 2. The OSM lines and the member roads' width tags.
    let member_ways: HashSet<i64> = rows
        .iter()
        .flat_map(|w| recs[w.place].members.iter())
        .map(|m| g.edges[m.edge as usize].osm_way)
        .collect();
    let mut lines: Vec<(&'static str, Vec<i64>)> = Vec::new();
    let mut widths: HashSet<i64> = HashSet::new();
    let mut node_pos: HashMap<i64, (f64, f64)> = HashMap::new();
    for pbf in pbfs.split(',') {
        let p = std::path::Path::new(pbf.trim());
        let found = crate::osm::par_elements(p, |el, out| {
            if let osmpbf::Element::Way(w) = el {
                if let Some(k) = kind_of(w.tags()) {
                    out.push(Found::Line(k, w.refs().collect()));
                }
                if member_ways.contains(&w.id()) && w.tags().any(|(k, _)| k == "width") {
                    out.push(Found::Width(w.id()));
                }
            }
        })
        .unwrap();
        let first = lines.len();
        for f in found {
            match f {
                Found::Line(k, n) => lines.push((k, n)),
                Found::Width(id) => {
                    widths.insert(id);
                }
            }
        }
        let needed: HashSet<i64> = lines[first..]
            .iter()
            .flat_map(|l| l.1.iter().copied())
            .collect();
        let nodes = crate::osm::par_elements(p, |el, out| match el {
            osmpbf::Element::Node(n) if needed.contains(&n.id()) => {
                out.push((n.id(), (n.lat(), n.lon())));
            }
            osmpbf::Element::DenseNode(n) if needed.contains(&n.id()) => {
                out.push((n.id(), (n.lat(), n.lon())));
            }
            _ => {}
        })
        .unwrap();
        node_pos.extend(nodes);
    }
    // Segments in package metres, bucketed by 50 m.
    const CELL: f64 = 50.0;
    let mut segs: Vec<(&'static str, P2, P2)> = Vec::new();
    let mut grid: HashMap<(i64, i64), Vec<u32>> = HashMap::new();
    let mut kind_count: BTreeMap<&'static str, usize> = BTreeMap::new();
    for (k, nodes) in &lines {
        let pts: Vec<P2> = nodes
            .iter()
            .filter_map(|n| node_pos.get(n))
            .map(|&(lat, lon)| proj.project(lat, lon))
            .collect();
        let mut used = false;
        for w in pts.windows(2) {
            if w[0][0].abs() > 2e5 || w[0][1].abs() > 2e5 {
                continue;
            }
            used = true;
            let id = segs.len() as u32;
            segs.push((k, w[0], w[1]));
            let (x0, x1) = (w[0][0].min(w[1][0]), w[0][0].max(w[1][0]));
            let (z0, z1) = (w[0][1].min(w[1][1]), w[0][1].max(w[1][1]));
            for x in (x0 / CELL).floor() as i64..=(x1 / CELL).floor() as i64 {
                for z in (z0 / CELL).floor() as i64..=(z1 / CELL).floor() as i64 {
                    grid.entry((x, z)).or_default().push(id);
                }
            }
        }
        if used {
            *kind_count.entry(k).or_default() += 1;
        }
    }
    eprintln!(
        "osm: {} lines of the kinds read ({} segments), in the package's range by kind {kind_count:?}; {} member ways, {} with a width tag",
        lines.len(),
        segs.len(),
        member_ways.len(),
        widths.len()
    );

    // 3. Per problem place: lines in its region, between two members.
    for row in &mut rows {
        let r: &StoredPlace = &recs[row.place];
        let rings: Vec<Vec<P2>> = r
            .outer
            .iter()
            .map(|ring| ring.pts.iter().map(|&q| r.at(q)).collect())
            .collect();
        let in_region = |p: P2| {
            rings.iter().any(|ring| {
                inside(p, ring)
                    || (0..ring.len())
                        .any(|k| dist_seg(p, ring[k], ring[(k + 1) % ring.len()]) <= 2.0)
            })
        };
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for p in rings.iter().flatten() {
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
        }
        let mut cand: BTreeSet<u32> = BTreeSet::new();
        for x in ((lo[0] - 2.0) / CELL).floor() as i64..=((hi[0] + 2.0) / CELL).floor() as i64 {
            for z in ((lo[1] - 2.0) / CELL).floor() as i64..=((hi[1] + 2.0) / CELL).floor() as i64 {
                if let Some(v) = grid.get(&(x, z)) {
                    cand.extend(v);
                }
            }
        }
        let mems: Vec<_> = r
            .members
            .iter()
            .map(|m| {
                let e = &g.edges[m.edge as usize];
                (e, cumulative_lengths(&e.points))
            })
            .collect();
        row.width_any = mems.iter().any(|(e, _)| widths.contains(&e.osm_way));
        row.width_all = mems.iter().all(|(e, _)| widths.contains(&e.osm_way));
        for id in cand {
            let (k, a, b) = segs[id as usize];
            let ab = sub(b, a);
            let len = ab[0].hypot(ab[1]);
            if len < 1e-6 {
                continue;
            }
            let dir = [ab[0] / len, ab[1] / len];
            let n = (len / 0.5).ceil() as usize;
            for j in 0..=n {
                let t = j as f64 / n as f64;
                let p = [a[0] + ab[0] * t, a[1] + ab[1] * t];
                if !in_region(p) {
                    continue;
                }
                row.near.insert(k);
                if row.between.contains(k) {
                    continue;
                }
                // Between two members at different heights, parallel.
                'pairs: for (x, (ea, ca)) in mems.iter().enumerate() {
                    for (eb, cb) in &mems[x + 1..] {
                        if ea.id == eb.id || ea.points.len() < 2 || eb.points.len() < 2 {
                            continue;
                        }
                        let (sa, _) = station(ea, ca, p);
                        let (sb, _) = station(eb, cb, p);
                        let (pa, fa) = frame_at(&ea.points, ca, sa);
                        let (pb, _) = frame_at(&eb.points, cb, sb);
                        let gap = (pa[0] - pb[0]).hypot(pa[1] - pb[1]);
                        if gap < 0.5 {
                            continue;
                        }
                        let ell =
                            (p[0] - pa[0]).hypot(p[1] - pa[1]) + (p[0] - pb[0]).hypot(p[1] - pb[1]);
                        if ell > gap * 1.15 + 1.0 {
                            continue;
                        }
                        if (dir[0] * fa[0] + dir[1] * fa[1]).abs() < 35f64.to_radians().cos() {
                            continue;
                        }
                        let dh = ea.height_at(sa).unwrap_or(0.0) - eb.height_at(sb).unwrap_or(0.0);
                        if dh.abs() > 0.3 {
                            row.between.insert(k);
                            break 'pairs;
                        }
                    }
                }
            }
        }
    }

    // 4. The tables.
    let report = |name: &str, sel: &dyn Fn(&Row) -> bool| {
        let rs: Vec<&Row> = rows.iter().filter(|r| sel(r)).collect();
        let with_line = rs.iter().filter(|r| !r.between.is_empty()).count();
        let only_width = rs
            .iter()
            .filter(|r| r.between.is_empty() && r.width_any)
            .count();
        let only_width_all = rs
            .iter()
            .filter(|r| r.between.is_empty() && r.width_all)
            .count();
        let remain = rs.len() - with_line - only_width;
        let mut by_tag = String::new();
        let mut first = String::new();
        let mut near = String::new();
        for k in KINDS {
            by_tag += &format!(
                " {k} {}",
                rs.iter().filter(|r| r.between.contains(k)).count()
            );
            first += &format!(
                " {k} {}",
                rs.iter()
                    .filter(|r| r
                        .between
                        .iter()
                        .min_by_key(|x| { KINDS.iter().position(|y| y == *x) })
                        == Some(&k))
                    .count()
            );
            near += &format!(" {k} {}", rs.iter().filter(|r| r.near.contains(k)).count());
        }
        let near_any = rs.iter().filter(|r| !r.near.is_empty()).count();
        eprintln!("== {name}: {} problem places", rs.len());
        eprintln!("   with a line between members at different heights: {with_line}");
        eprintln!("     by tag (a place may count twice):{by_tag}");
        eprintln!("     exclusive (first kind in that order):{first}");
        eprintln!(
            "   only a width tag (any member): {only_width} (all members tagged: {only_width_all})"
        );
        eprintln!("   remain (nothing usable): {remain}");
        eprintln!("   loose: any such line in the region at all: {near_any} –{near}");
        rs
    };
    let all = report("all problem places", &|_| true);
    let _ = all;
    let serious = report("serious (rise > 1 m or hand-over > 1 m)", &|r| {
        r.rise > 1.0 || r.hand_over > 1.0
    });
    let mut remain: Vec<&Row> = serious
        .into_iter()
        .filter(|r| r.between.is_empty() && !r.width_any)
        .collect();
    remain.sort_by(|a, b| b.rise.max(b.hand_over).total_cmp(&a.rise.max(a.hand_over)));
    eprintln!("remain examples (serious, worst first):");
    for row in remain.iter().take(8) {
        let r = &recs[row.place];
        let (lat, lon) = proj.unproject(r.centre);
        let classes: BTreeSet<String> = r
            .members
            .iter()
            .map(|m| format!("{:?}", g.edges[m.edge as usize].class))
            .collect();
        eprintln!(
            "  place {} at ({:.1}, {:.1}) = {lat:.6}, {lon:.6}: rise {:.2} m, hand-over {:.2} m, {} members, classes {classes:?}, ways {:?}, lines near {:?}",
            row.place,
            r.centre[0],
            r.centre[1],
            row.rise,
            row.hand_over,
            r.members.len(),
            r.members
                .iter()
                .map(|m| g.edges[m.edge as usize].osm_way)
                .collect::<BTreeSet<_>>(),
            row.near
        );
    }
}
