//! `world-builder touch-pairs` (spec 4.8.10 W2c, a measurement for the
//! junction-heights rule): every pair of touching road bands of a package,
//! classified by [`ocw_worldgen::touch_pairs`] into (A) connected in OSM,
//! (B) only touching and level already, (C) levelled only by the junction
//! heights and (D) kept apart – per class the pairs, places, metres, road
//! classes, the gap between the bands, whether the widths are OSM widths,
//! and for (B) and (C) the mapped separators between the two centre lines.
//! `--out-dir` writes a CSV of every pair, example sketches (SVG: the two
//! centre lines, their bands, shared vertices, separators) and the
//! examples' cameras (top and eye view) for `scripts/touch-vs-junction.sh`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use ocw_world::graph::RoadGraph;
use ocw_world::junction::JunctionSet;
use ocw_world::junction::plan::SurfacePlan;
use ocw_worldgen::junction_heights as jh;
use ocw_worldgen::touch_pairs::{
    self as tp, Apart, Class, Input, Link, Sep, Separators, TouchPair, WayInfo,
};

/// Pairs whose middles lie within this (m) are one spot.
const SPOT_M: f64 = 30.0;
/// The sketches' radius (m) and scale (px per m).
const SKETCH_R: f64 = 30.0;
const PX: f64 = 14.0;

fn pct(v: &mut [f64], q: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(f64::total_cmp);
    v[((v.len() - 1) as f64 * q).round() as usize]
}

fn spots(points: &[[f64; 2]]) -> usize {
    let key = |p: [f64; 2]| {
        (
            (p[0] / SPOT_M).floor() as i64,
            (p[1] / SPOT_M).floor() as i64,
        )
    };
    let mut parent: Vec<usize> = (0..points.len()).collect();
    fn find(p: &mut [usize], i: usize) -> usize {
        let mut r = i;
        while p[r] != r {
            r = p[r];
        }
        p[i] = r;
        r
    }
    let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (i, p) in points.iter().enumerate() {
        grid.entry(key(*p)).or_default().push(i);
    }
    for (i, p) in points.iter().enumerate() {
        let (x, z) = key(*p);
        for dx in -1..=1 {
            for dz in -1..=1 {
                for &j in grid.get(&(x + dx, z + dz)).into_iter().flatten() {
                    let q = points[j];
                    if (p[0] - q[0]).hypot(p[1] - q[1]) <= SPOT_M {
                        let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                        parent[a] = b;
                    }
                }
            }
        }
    }
    (0..points.len())
        .filter(|&i| find(&mut parent, i) == i)
        .count()
}

fn load(path: &Path) -> ocw_world::WorldPackage {
    crate::read_package(path)
}

fn sub_name(c: Class) -> &'static str {
    match c {
        Class::Connected(l) => l.name(),
        Class::Level => "level before",
        Class::Levelled => "levelled by the junction heights",
        Class::Apart(a) => a.name(),
    }
}

fn class_title(l: char) -> &'static str {
    match l {
        'A' => "(A) connected in OSM",
        'B' => "(B) only touching, level already (<= 0.3 m before)",
        'C' => "(C) only touching, levelled only by junction heights",
        _ => "(D) only touching, kept apart",
    }
}

fn combo(g: &RoadGraph, p: &TouchPair) -> String {
    let mut c = [
        format!("{:?}", g.edges[p.minor].class).to_lowercase(),
        format!("{:?}", g.edges[p.major].class).to_lowercase(),
    ];
    c.sort();
    format!("{} + {}", c[0], c[1])
}

/// `world-builder touch-pairs`.
pub fn run(
    world: &Path,
    before: &Path,
    pbfs: &[PathBuf],
    name: &str,
    examples: usize,
    out_dir: Option<&PathBuf>,
) {
    let pkg = load(world);
    let proj = pkg.projection();
    let Some(g) = pkg.graph.clone() else {
        eprintln!("{}: no road graph", world.display());
        std::process::exit(1);
    };
    let g: RoadGraph = (*g).clone();
    let gb: RoadGraph = match load(before).graph {
        Some(x) => (*x).clone(),
        None => {
            eprintln!("{}: no road graph", before.display());
            std::process::exit(1);
        }
    };
    if gb.edges.len() != g.edges.len()
        || gb
            .edges
            .iter()
            .zip(&g.edges)
            .any(|(a, b)| a.points != b.points || a.osm_way != b.osm_way)
    {
        eprintln!("the two packages' road graphs differ (not one build's sources)");
        std::process::exit(1);
    }
    let js = match pkg.junctions.as_ref() {
        Some(j) => JunctionSet::with_index(&g, j.index_for(&g)),
        None => JunctionSet::new(&g),
    };
    let plan = SurfacePlan::of(&g, &js);
    // The region in lat/lon (the graph's box + 100 m).
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    for v in &g.vertices {
        lo = [lo[0].min(v[0]), lo[1].min(v[1])];
        hi = [hi[0].max(v[0]), hi[1].max(v[1])];
    }
    let corners = [
        proj.unproject([lo[0] - 100.0, lo[1] - 100.0]),
        proj.unproject([hi[0] + 100.0, hi[1] + 100.0]),
        proj.unproject([lo[0] - 100.0, hi[1] + 100.0]),
        proj.unproject([hi[0] + 100.0, lo[1] - 100.0]),
    ];
    let bounds = (
        corners.iter().map(|c| c.0).fold(f64::MAX, f64::min),
        corners.iter().map(|c| c.1).fold(f64::MAX, f64::min),
        corners.iter().map(|c| c.0).fold(f64::MIN, f64::max),
        corners.iter().map(|c| c.1).fold(f64::MIN, f64::max),
    );
    let wanted: HashSet<i64> = g.edges.iter().map(|e| e.osm_way).collect();
    let mut side = tp::OsmSide::default();
    let mut wall_lines = Vec::new();
    for p in pbfs {
        match tp::read_osm(p, &wanted, bounds) {
            Ok(s) => {
                side.ways.extend(s.ways);
                side.lines.extend(s.lines);
                side.kerbs.extend(s.kerbs);
            }
            Err(e) => eprintln!("{}: {e}", p.display()),
        }
        match jh::read_walls(p, bounds) {
            Ok(w) => wall_lines.extend(w),
            Err(e) => eprintln!("{}: {e}", p.display()),
        }
    }
    let to_local = |pts: &[(f64, f64)]| -> Vec<[f64; 2]> {
        pts.iter().map(|&(la, lo)| proj.project(la, lo)).collect()
    };
    let walls_local: Vec<(jh::WallKind, Vec<[f64; 2]>)> = wall_lines
        .iter()
        .map(|(k, pts)| (*k, to_local(pts)))
        .collect();
    let walls = jh::Walls::new(walls_local.clone());
    let seps = Separators::new(
        side.lines.iter().map(|(k, pts)| (*k, to_local(pts))),
        to_local(&side.kerbs),
    );
    let ways: Vec<WayInfo> = g
        .edges
        .iter()
        .map(|e| side.ways.get(&e.osm_way).cloned().unwrap_or_default())
        .collect();
    let mut by_sep: BTreeMap<Sep, usize> = BTreeMap::new();
    for (k, _) in &side.lines {
        *by_sep.entry(*k).or_default() += 1;
    }
    println!(
        "{} roads ({} with OSM tags), {} junction surfaces, {} wall lines, separators: {} lines ({}), {} kerb nodes",
        g.edges.len(),
        side.ways.len(),
        plan.surfaces.len(),
        walls.len(),
        side.lines.len(),
        by_sep
            .iter()
            .map(|(k, n)| format!("{} {n}", k.name()))
            .collect::<Vec<_>>()
            .join(", "),
        side.kerbs.len()
    );
    let pairs = tp::classify(&Input {
        before: &gb,
        after: &g,
        surfaces: &plan.surfaces,
        ways: &ways,
        walls: &walls,
        seps: &seps,
    });
    // The places of the build with the junction heights (the grouping as
    // the build runs it, with the OSM layers).
    let places = ocw_worldgen::road_places::group(&g, &plan.surfaces, |e| ways[e].layer);
    let mut member_of: HashMap<usize, Vec<(usize, f64, f64)>> = HashMap::new();
    for (i, pl) in places.places.iter().enumerate() {
        for m in &pl.members {
            member_of
                .entry(m.edge as usize)
                .or_default()
                .push((i, m.s0, m.s1));
        }
    }
    let place_of = |p: &TouchPair| -> Option<usize> {
        let mid = p.mid();
        let a = member_of.get(&p.minor)?;
        let b = member_of.get(&p.major)?;
        a.iter()
            .filter(|x| mid.s_minor >= x.1 - 1.0 && mid.s_minor <= x.2 + 1.0)
            .find_map(|x| {
                b.iter()
                    .any(|y| y.0 == x.0 && mid.s_major >= y.1 - 1.0 && mid.s_major <= y.2 + 1.0)
                    .then_some(x.0)
            })
    };
    println!(
        "{} touching pairs (plain way splits left out), {} places in the grouping",
        pairs.len(),
        places.places.len()
    );
    let mut by: BTreeMap<char, Vec<&TouchPair>> = BTreeMap::new();
    for p in &pairs {
        by.entry(p.class.letter()).or_default().push(p);
    }
    for l in ['A', 'B', 'C', 'D'] {
        let v = by.get(&l).cloned().unwrap_or_default();
        report(l, &v, &g, &ways, &place_of);
    }
    let Some(dir) = out_dir else {
        return;
    };
    std::fs::create_dir_all(dir).unwrap_or_else(|e| {
        eprintln!("{}: {e}", dir.display());
        std::process::exit(1);
    });
    // Every pair as CSV.
    let mut csv = String::from(
        "class,reason,minor,major,minor_class,major_class,minor_way,major_way,metres,max_dh_before,max_dh_after,gap_m,minor_width_m,major_width_m,minor_osm_width,major_osm_width,separators,place,x,z,lat,lon\n",
    );
    for p in &pairs {
        let m = p.mid();
        let (lat, lon) = proj.unproject(m.at);
        let _ = writeln!(
            csv,
            "{},{},{},{},{:?},{:?},{},{},{:.0},{:.2},{:.2},{:.2},{:.1},{:.1},{},{},{},{},{:.1},{:.1},{lat:.6},{lon:.6}",
            p.class.letter(),
            sub_name(p.class),
            p.minor,
            p.major,
            g.edges[p.minor].class,
            g.edges[p.major].class,
            g.edges[p.minor].osm_way,
            g.edges[p.major].osm_way,
            p.metres(),
            p.max_before(),
            p.max_after(),
            p.gap(),
            g.edges[p.minor].width_m,
            g.edges[p.major].width_m,
            ways[p.minor].osm_width,
            ways[p.major].osm_width,
            p.seps
                .iter()
                .map(|s| s.name())
                .collect::<Vec<_>>()
                .join("|"),
            place_of(p).map_or(String::new(), |x| x.to_string()),
            m.at[0],
            m.at[1]
        );
    }
    let csv_path = dir.join(format!("{name}-pairs.csv"));
    std::fs::write(&csv_path, csv).expect("write csv");
    // The examples: per class, round robin over its sub-kinds.
    let mut cams = String::new();
    for l in ['A', 'B', 'C', 'D'] {
        let v = by.get(&l).cloned().unwrap_or_default();
        for (k, p) in pick(l, &v, examples).into_iter().enumerate() {
            let id = format!("{name}{l}{}", k + 1);
            let svg = sketch(&id, p, &g, &gb, &ways, &seps, &walls_local, &proj);
            std::fs::write(dir.join(format!("{id}-sketch.svg")), svg).expect("write svg");
            cams.push_str(&cameras(&id, p, &g, k));
            let m = p.mid();
            let (lat, lon) = proj.unproject(m.at);
            println!(
                "example {id}: {} – {}, edges {} / {} ({}), {:.0} m touching, dh {:.2} m before / {:.2} m after, gap {:.2} m, separators [{}] at ({:.1}, {:.1}) {lat:.5},{lon:.5}",
                class_title(l),
                sub_name(p.class),
                p.minor,
                p.major,
                combo(&g, p),
                p.metres(),
                p.max_before(),
                p.max_after(),
                p.gap(),
                p.seps
                    .iter()
                    .map(|s| s.name())
                    .collect::<Vec<_>>()
                    .join(", "),
                m.at[0],
                m.at[1]
            );
        }
    }
    std::fs::write(dir.join(format!("{name}-cameras.txt")), cams).expect("write cameras");
    println!(
        "wrote {} and the examples to {}",
        csv_path.display(),
        dir.display()
    );
}

fn report(
    l: char,
    v: &[&TouchPair],
    g: &RoadGraph,
    ways: &[WayInfo],
    place_of: &dyn Fn(&TouchPair) -> Option<usize>,
) {
    let metres: f64 = v.iter().map(|p| p.metres()).sum();
    let places: BTreeSet<usize> = v.iter().filter_map(|p| place_of(p)).collect();
    let in_place = v.iter().filter(|p| place_of(p).is_some()).count();
    println!(
        "== {}: {} pairs, {:.0} m of touching run, {} places ({} pairs in a place), {} spots ({SPOT_M} m)",
        class_title(l),
        v.len(),
        metres,
        places.len(),
        in_place,
        spots(&v.iter().map(|p| p.mid().at).collect::<Vec<_>>())
    );
    if v.is_empty() {
        return;
    }
    let mut sub: BTreeMap<&str, (usize, f64)> = BTreeMap::new();
    for p in v {
        let e = sub.entry(sub_name(p.class)).or_default();
        e.0 += 1;
        e.1 += p.metres();
    }
    println!(
        "  by reason: {}",
        sub.iter()
            .map(|(k, (n, m))| format!("{k} {n} ({m:.0} m)"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    if l == 'A' {
        let away: f64 = v
            .iter()
            .map(|p| p.samples.iter().filter(|s| !s.near_vertex).count() as f64)
            .sum();
        let vx = v
            .iter()
            .filter(|p| p.class == Class::Connected(Link::Vertex))
            .filter(|p| p.samples.iter().any(|s| !s.near_vertex))
            .count();
        println!(
            "  touching away from the shared vertex (beyond the two half widths + 3 m): {away:.0} m; shared-vertex pairs that touch there too: {vx}"
        );
    }
    if l == 'D' {
        let partly = v
            .iter()
            .filter(|p| {
                matches!(
                    p.class,
                    Class::Apart(Apart::Wall | Apart::TooLarge | Apart::Left)
                )
            })
            .filter(|p| p.samples.iter().any(|s| s.dh_after.abs() <= tp_height()))
            .count();
        println!(
            "  by height (wall, over 2 m, left): partly within 0.3 m after (the grouping joins them there): {partly}"
        );
    }
    // Two carriageways of one road (both one-way, or the same name).
    let oneway = |e: usize| g.edges[e].oneway != ocw_world::graph::Oneway::No;
    let both_oneway = v
        .iter()
        .filter(|p| oneway(p.minor) && oneway(p.major))
        .count();
    let same_name = v
        .iter()
        .filter(|p| {
            g.edges[p.minor].name.is_some() && g.edges[p.minor].name == g.edges[p.major].name
        })
        .count();
    let dual = v
        .iter()
        .filter(|p| {
            oneway(p.minor) && oneway(p.major) && g.edges[p.minor].class == g.edges[p.major].class
        })
        .count();
    println!(
        "  both one-way {both_oneway} ({:.0} %), both one-way and of one class (two carriageways of one road) {dual} ({:.0} %), same name {same_name} ({:.0} %)",
        both_oneway as f64 * 100.0 / v.len() as f64,
        dual as f64 * 100.0 / v.len() as f64,
        same_name as f64 * 100.0 / v.len() as f64
    );
    let mut combos: BTreeMap<String, (usize, f64)> = BTreeMap::new();
    for p in v {
        let e = combos.entry(combo(g, p)).or_default();
        e.0 += 1;
        e.1 += p.metres();
    }
    let mut cv: Vec<_> = combos.into_iter().collect();
    cv.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(&b.0)));
    println!("  road classes (top 10):");
    for (k, (n, m)) in cv.iter().take(10) {
        println!(
            "    {k}: {n} pairs ({:.0} %), {m:.0} m",
            *n as f64 * 100.0 / v.len() as f64
        );
    }
    // Separators.
    let with = v.iter().filter(|p| !p.seps.is_empty()).count();
    let mapped = v
        .iter()
        .filter(|p| p.seps.iter().any(|s| mapped(*s)))
        .count();
    let mut per: BTreeMap<Sep, usize> = BTreeMap::new();
    for p in v {
        for s in &p.seps {
            *per.entry(*s).or_default() += 1;
        }
    }
    println!(
        "  separators: {with} pairs ({:.0} %) with any, {mapped} ({:.0} %) with a mapped line / island / kerb between the centre lines; {}",
        with as f64 * 100.0 / v.len() as f64,
        mapped as f64 * 100.0 / v.len() as f64,
        Sep::ALL
            .iter()
            .map(|s| format!("{} {}", s.name(), per.get(s).copied().unwrap_or(0)))
            .collect::<Vec<_>>()
            .join(", ")
    );
    // Gaps and widths.
    let mut gaps: Vec<f64> = v.iter().map(|p| p.gap()).collect();
    let mut mins: Vec<f64> = v
        .iter()
        .map(|p| p.samples.iter().map(|s| s.gap).fold(f64::MAX, f64::min))
        .collect();
    let mut centre: Vec<f64> = v
        .iter()
        .map(|p| {
            let m = p.mid();
            (m.at[0] - m.at_major[0]).hypot(m.at[1] - m.at_major[1])
        })
        .collect();
    println!(
        "  gap between the bands (centre distance – half widths; median per pair): p10 {:.2}, median {:.2}, p90 {:.2} m; closest per pair median {:.2} m; overlapping bands (gap < 0) {} pairs; centre distance median {:.1} m",
        pct(&mut gaps.clone(), 0.1),
        pct(&mut gaps, 0.5),
        pct(&mut gaps.clone(), 0.9),
        pct(&mut mins, 0.5),
        v.iter().filter(|p| p.gap() < 0.0).count(),
        pct(&mut centre, 0.5)
    );
    let (mut both, mut one, mut none) = (0, 0, 0);
    for p in v {
        match (ways[p.minor].osm_width, ways[p.major].osm_width) {
            (true, true) => both += 1,
            (false, false) => none += 1,
            _ => one += 1,
        }
    }
    println!("  widths: both OSM {both}, one OSM {one}, both class defaults {none}");
    if matches!(l, 'B' | 'C') {
        let mut dh: Vec<f64> = v.iter().map(|p| p.max_before()).collect();
        println!(
            "  height difference before (max per pair): median {:.2}, p90 {:.2}, max {:.2} m",
            pct(&mut dh.clone(), 0.5),
            pct(&mut dh.clone(), 0.9),
            pct(&mut dh, 1.0)
        );
    }
}

/// A separator mapped as a line, island or kerb node (not a way's tag).
fn mapped(s: Sep) -> bool {
    !matches!(s, Sep::Sidewalk | Sep::OtherHighway)
}

fn tp_height() -> f64 {
    ocw_worldgen::road_places::HEIGHT_M
}

/// A small, stable hash (the examples' order).
fn mix(a: usize, b: usize) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for x in [a as u64, b as u64] {
        for byte in x.to_le_bytes() {
            h ^= u64::from(byte);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h
}

/// The examples of a class: candidates touching for at least 5 m, round
/// robin over the class's sub-kinds, in a stable mixed order.
fn pick<'a>(l: char, v: &[&'a TouchPair], n: usize) -> Vec<&'a TouchPair> {
    let key = |p: &TouchPair| -> Option<u8> {
        match (l, p.class) {
            // The common kinds first: a shared vertex with the roads
            // touching beyond it, one surface, then the rare snapped ends.
            ('A', Class::Connected(Link::Vertex)) => {
                (p.samples.iter().filter(|s| !s.near_vertex).count() >= 5).then_some(0)
            }
            ('A', Class::Connected(Link::Surface)) => Some(1),
            ('A', Class::Connected(Link::Tie)) => Some(2),
            ('A', Class::Connected(Link::EndInBand)) => Some(3),
            ('D', Class::Apart(Apart::Wall)) => Some(0),
            ('D', Class::Apart(Apart::TooLarge)) => Some(1),
            ('D', Class::Apart(Apart::Left)) => Some(2),
            ('D', Class::Apart(Apart::Layer)) => Some(3),
            ('D', _) => None,
            // One with a mapped line, island or kerb between them, one
            // without.
            ('B' | 'C', _) => Some(if p.seps.iter().any(|s| mapped(*s)) {
                0
            } else {
                1
            }),
            _ => None,
        }
    };
    let mut groups: BTreeMap<u8, Vec<&TouchPair>> = BTreeMap::new();
    for p in v.iter().filter(|p| p.metres() >= 5.0) {
        if let Some(k) = key(p) {
            groups.entry(k).or_default().push(p);
        }
    }
    for g in groups.values_mut() {
        g.sort_by_key(|p| mix(p.minor, p.major));
    }
    let mut out = Vec::new();
    let mut i = 0;
    while out.len() < n && groups.values().any(|g| g.len() > i) {
        for g in groups.values() {
            if out.len() < n
                && let Some(p) = g.get(i)
            {
                out.push(*p);
            }
        }
        i += 1;
    }
    out
}

fn yaw_of(d: [f64; 2]) -> f64 {
    d[0].atan2(-d[1]).to_degrees()
}

/// The camera lines of an example (the format of
/// `scripts/junction-heights-cameras-*.txt`): a top view over the middle of
/// the touching run, north up like the sketch, and an eye view from behind
/// and beside it, looking at it.
fn cameras(id: &str, p: &TouchPair, g: &RoadGraph, k: usize) -> String {
    let e = &g.edges[p.minor];
    let m = p.mid();
    let c = [
        (m.at[0] + m.at_major[0]) / 2.0,
        (m.at[1] + m.at_major[1]) / 2.0,
    ];
    let h = e.height_at(m.s_minor).unwrap_or(0.0);
    let len = e.length_m();
    let pos = |s: f64| ocw_worldgen::clean::point_at(&e.points, s.clamp(0.0, len));
    let ahead = pos(m.s_minor + 1.0);
    let behind = pos(m.s_minor - 1.0);
    let dir = [ahead[0] - behind[0], ahead[1] - behind[1]];
    // The eye 14 m back from the middle along the minor road and 7 m out
    // on the minor road's side (both bands in view at an angle), 2.5 m
    // above the higher of the road's heights here and 15 m back; the
    // rider 30 m back.
    let l = dir[0].hypot(dir[1]).max(1e-9);
    let u = [dir[0] / l, dir[1] / l];
    let side = [m.at[0] - m.at_major[0], m.at[1] - m.at_major[1]];
    let sl = side[0].hypot(side[1]);
    let n = if sl > 0.3 {
        [side[0] / sl, side[1] / sl]
    } else {
        [-u[1], u[0]]
    };
    let eye = [
        c[0] - 14.0 * u[0] + 7.0 * n[0],
        c[1] - 14.0 * u[1] + 7.0 * n[1],
    ];
    let look = [c[0] - eye[0], c[1] - eye[1]];
    let eh = h.max(e.height_at((m.s_minor - 15.0).max(0.0)).unwrap_or(h)) + 2.5;
    let pitch = ((h - eh) / look[0].hypot(look[1]))
        .atan()
        .to_degrees()
        .clamp(-30.0, 5.0);
    let st = [c[0] - 30.0 * u[0], c[1] - 30.0 * u[1]];
    let rider = k % 6;
    format!(
        "{id} top {:.1} {:.1} {:.1} 0 -89 {:.1} {:.1} {rider}\n{id} eye {:.1} {:.1} {:.1} {:.0} {:.0} {:.1} {:.1} {rider}\n",
        c[0],
        h + 45.0,
        c[1],
        st[0],
        st[1],
        eye[0],
        eh,
        eye[1],
        yaw_of(look),
        pitch,
        st[0],
        st[1]
    )
}

fn sep_colour(s: Sep) -> &'static str {
    match s {
        Sep::Kerb => "#6a1b9a",
        Sep::Wall => "#795548",
        Sep::Fence => "#c62828",
        Sep::Hedge => "#2e7d32",
        Sep::GuardRail => "#ef6c00",
        Sep::Island => "#7cb342",
        Sep::Sidewalk | Sep::OtherHighway => "#000",
    }
}

/// A plan sketch of an example (SVG, north up): nearby roads grey, the
/// minor road orange and the major blue (band at its width, centre line),
/// shared vertices red, dead ends as squares, the touching samples as thin
/// ties, the mapped separators and OSM walls in their colours.
#[allow(clippy::too_many_arguments)]
fn sketch(
    id: &str,
    p: &TouchPair,
    g: &RoadGraph,
    gb: &RoadGraph,
    ways: &[WayInfo],
    seps: &Separators,
    walls: &[(jh::WallKind, Vec<[f64; 2]>)],
    proj: &ocw_world::geo::Projection,
) -> String {
    let m = p.mid();
    let c = [
        (m.at[0] + m.at_major[0]) / 2.0,
        (m.at[1] + m.at_major[1]) / 2.0,
    ];
    let w = 2.0 * SKETCH_R * PX;
    let top = 215.0;
    let (sw, sh) = (w, w + top + 40.0);
    let xy = |q: [f64; 2]| {
        (
            (q[0] - c[0] + SKETCH_R) * PX,
            (q[1] - c[1] + SKETCH_R) * PX + top,
        )
    };
    let poly = |pts: &[[f64; 2]]| {
        pts.iter()
            .map(|&q| {
                let (x, y) = xy(q);
                format!("{x:.1},{y:.1}")
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let near = |pts: &[[f64; 2]]| {
        pts.windows(2).any(|s| {
            let (d, _) = {
                let a = s[0];
                let b = s[1];
                let ab = [b[0] - a[0], b[1] - a[1]];
                let l2 = ab[0] * ab[0] + ab[1] * ab[1];
                let t = if l2 < 1e-12 {
                    0.0
                } else {
                    (((c[0] - a[0]) * ab[0] + (c[1] - a[1]) * ab[1]) / l2).clamp(0.0, 1.0)
                };
                ((c[0] - a[0] - ab[0] * t).hypot(c[1] - a[1] - ab[1] * t), t)
            };
            d < SKETCH_R * 1.5
        })
    };
    let mut s = String::new();
    let _ = writeln!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{sw:.0}" height="{sh:.0}" viewBox="0 0 {sw:.0} {sh:.0}" font-family="DejaVu Sans, sans-serif">"#
    );
    let _ = writeln!(
        s,
        r##"<rect width="100%" height="100%" fill="#fafafa"/><rect x="0" y="{top}" width="{w}" height="{w}" fill="#eef0ea"/>"##
    );
    let _ = writeln!(
        s,
        r#"<clipPath id="map"><rect x="0" y="{top}" width="{w}" height="{w}"/></clipPath><g clip-path="url(#map)">"#
    );
    // Other roads.
    for (i, e) in g.edges.iter().enumerate() {
        if i == p.minor || i == p.major || !near(&e.points) {
            continue;
        }
        let _ = writeln!(
            s,
            r##"<polyline points="{}" fill="none" stroke="#9e9e9e" stroke-opacity="0.45" stroke-width="{:.1}" stroke-linecap="round" stroke-linejoin="round"/><polyline points="{}" fill="none" stroke="#616161" stroke-width="1.2" stroke-dasharray="4 3"/>"##,
            poly(&e.points),
            e.width_m * PX,
            poly(&e.points)
        );
    }
    // The pair's bands.
    for (e, col) in [(p.major, "#1e88e5"), (p.minor, "#fb8c00")] {
        let ed = &g.edges[e];
        let _ = writeln!(
            s,
            r#"<polyline points="{}" fill="none" stroke="{col}" stroke-opacity="0.35" stroke-width="{:.1}" stroke-linecap="butt" stroke-linejoin="round"/>"#,
            poly(&ed.points),
            ed.width_m * PX
        );
    }
    // Islands and separator lines, walls.
    for (k, a, b) in seps.near(c, SKETCH_R * 1.5) {
        let (x1, y1) = xy(a);
        let (x2, y2) = xy(b);
        let _ = writeln!(
            s,
            r#"<line x1="{x1:.1}" y1="{y1:.1}" x2="{x2:.1}" y2="{y2:.1}" stroke="{}" stroke-width="3.5"/>"#,
            sep_colour(k)
        );
    }
    for k in seps.kerbs_near(c, SKETCH_R * 1.5) {
        let (x, y) = xy(k);
        let _ = writeln!(
            s,
            r##"<circle cx="{x:.1}" cy="{y:.1}" r="5" fill="#6a1b9a"/>"##
        );
    }
    for (_, pts) in walls.iter().filter(|w| near(&w.1)) {
        let _ = writeln!(
            s,
            r##"<polyline points="{}" fill="none" stroke="#4e342e" stroke-width="5" stroke-dasharray="10 4"/>"##,
            poly(pts)
        );
    }
    // Touching ties (every third sample).
    for t in p.samples.iter().step_by(3) {
        let (x1, y1) = xy(t.at);
        let (x2, y2) = xy(t.at_major);
        let _ = writeln!(
            s,
            r##"<line x1="{x1:.1}" y1="{y1:.1}" x2="{x2:.1}" y2="{y2:.1}" stroke="#d81b60" stroke-width="1" stroke-opacity="0.6"/>"##
        );
    }
    // Centre lines, vertices.
    let adj = g.adjacency();
    for (e, col) in [(p.major, "#0d47a1"), (p.minor, "#e65100")] {
        let ed = &g.edges[e];
        let _ = writeln!(
            s,
            r#"<polyline points="{}" fill="none" stroke="{col}" stroke-width="2.5"/>"#,
            poly(&ed.points)
        );
        for v in [ed.from, ed.to] {
            let (x, y) = xy(g.vertices[v.0 as usize]);
            let deg = adj[v.0 as usize].len();
            if p.shared.contains(&v.0) {
                let _ = writeln!(
                    s,
                    r##"<circle cx="{x:.1}" cy="{y:.1}" r="9" fill="#e53935" stroke="#000" stroke-width="1.5"/>"##
                );
            } else if deg == 1 {
                let _ = writeln!(
                    s,
                    r##"<rect x="{:.1}" y="{:.1}" width="12" height="12" fill="{col}" stroke="#000"/>"##,
                    x - 6.0,
                    y - 6.0
                );
            } else {
                let _ = writeln!(
                    s,
                    r##"<circle cx="{x:.1}" cy="{y:.1}" r="5" fill="#fff" stroke="{col}" stroke-width="2"/>"##
                );
            }
        }
    }
    let _ = writeln!(s, "</g>");
    // Scale bar (10 m), north arrow.
    let y0 = top + w + 22.0;
    let _ = writeln!(
        s,
        r##"<line x1="20" y1="{y0}" x2="{:.1}" y2="{y0}" stroke="#000" stroke-width="3"/><text x="{:.1}" y="{:.1}" font-size="16">10 m</text><text x="{:.1}" y="{:.1}" font-size="16">N ↑</text>"##,
        20.0 + 10.0 * PX,
        30.0 + 10.0 * PX,
        y0 + 6.0,
        w - 50.0,
        y0 + 6.0
    );
    // Header.
    let (ea, eb) = (&g.edges[p.minor], &g.edges[p.major]);
    let (lat, lon) = proj.unproject(m.at);
    let hb = |gr: &RoadGraph| {
        (
            gr.edges[p.minor].height_at(m.s_minor).unwrap_or(0.0),
            gr.edges[p.major].height_at(m.s_major).unwrap_or(0.0),
        )
    };
    let (b0, b1) = hb(gb);
    let (a0, a1) = hb(g);
    let wsrc = |e: usize| {
        if ways[e].osm_width {
            "OSM width"
        } else {
            "default width"
        }
    };
    let hw = |e: usize| {
        if ways[e].highway.is_empty() {
            "?".to_string()
        } else {
            ways[e].highway.clone()
        }
    };
    let lines = [
        format!("{id}: class {} – {}", p.class.letter(), sub_name(p.class)),
        format!(
            "minor (orange): edge {} way {} highway={} {:.1} m ({})",
            p.minor,
            ea.osm_way,
            hw(p.minor),
            ea.width_m,
            wsrc(p.minor)
        ),
        format!(
            "major (blue): edge {} way {} highway={} {:.1} m ({})",
            p.major,
            eb.osm_way,
            hw(p.major),
            eb.width_m,
            wsrc(p.major)
        ),
        format!(
            "touching {:.0} m; middle: {:.2} / {:.2} m before, {:.2} / {:.2} m after; max step {:.2} / {:.2} m",
            p.metres(),
            b0,
            b1,
            a0,
            a1,
            p.max_before(),
            p.max_after()
        ),
        format!(
            "band gap {:.2} m (median); shared vertex: {}; separators: {}",
            p.gap(),
            if p.shared.is_empty() {
                "none"
            } else {
                "yes (red)"
            },
            if p.seps.is_empty() {
                "none".to_string()
            } else {
                p.seps
                    .iter()
                    .map(|s| s.name())
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        ),
        format!("({:.1}, {:.1}) {lat:.5},{lon:.5}", m.at[0], m.at[1]),
        "pink: touching samples; squares: dead ends; dashed brown: OSM wall / cliff".to_string(),
    ];
    for (i, t) in lines.iter().enumerate() {
        let _ = writeln!(
            s,
            r#"<text x="12" y="{}" font-size="{}">{}</text>"#,
            26 + i * 26,
            if i == 0 { 18 } else { 15 },
            t.replace('&', "&amp;").replace('<', "&lt;")
        );
    }
    s.push_str("</svg>\n");
    s
}
