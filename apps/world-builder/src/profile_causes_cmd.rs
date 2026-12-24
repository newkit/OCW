//! `world-builder profile-causes`: every too-steep stretch of a region's
//! solved roads (`.ocwroads`) with what its own profile and the raw
//! elevation data say there (spec 4.3 *Grade limits*, 4.8.10 W3): is the
//! street really that steep, or did the height solve's rows make the step –
//! and which of its ends they moved. The own profiles are made again from
//! the elevation data ([`add_profiles`]) on the stored graph, so the
//! comparison needs only the roads file and the DEM. A diagnostic: it
//! writes TSV and changes nothing.

use std::io::Write as _;
use std::path::Path;

use ocw_world::geo::Projection;
use ocw_world::graph::{PROFILE_STEP_M, RoadGraph};
use ocw_worldgen::dem::Dem;
use ocw_worldgen::junction_heights as jh;
use ocw_worldgen::profile::{add_profiles, grade_limit};
use ocw_worldgen::surface_solve::{CONNECTOR_MAX_M, point_along};

/// The arcs of a profile's samples.
fn arcs(len: f64, n: usize) -> Vec<f64> {
    (0..n)
        .map(|i| {
            if i + 1 == n {
                len
            } else {
                (i as f64 * PROFILE_STEP_M).min(len)
            }
        })
        .collect()
}

fn at(a: &[f64], p: &[f64], s: f64) -> f64 {
    let s = s.clamp(0.0, a[a.len() - 1]);
    let i = a.partition_point(|&x| x <= s).clamp(1, a.len() - 1);
    let t = (s - a[i - 1]) / (a[i] - a[i - 1]).max(1e-9);
    p[i - 1] + (p[i] - p[i - 1]) * t.clamp(0.0, 1.0)
}

/// Writes the too-steep stretches of `solved` to `out` (TSV) and, with
/// `around` (local point, radius), every profile there.
pub fn run(
    solved: &RoadGraph,
    proj: &Projection,
    dem: &Dem,
    out: &Path,
    around: Option<([f64; 2], f64)>,
) -> std::io::Result<()> {
    let mut own = solved.clone();
    add_profiles(&mut own, dem, proj);
    let ground = |p: [f64; 2]| {
        let (la, lo) = proj.unproject(p);
        dem.elevation(la, lo).unwrap_or(f64::NAN)
    };
    let adj = solved.adjacency();
    let mut f = std::io::BufWriter::new(std::fs::File::create(out)?);
    if let Some((c, r)) = around {
        for (ei, e) in solved.edges.iter().enumerate() {
            let near = e
                .points
                .iter()
                .any(|p| (p[0] - c[0]).hypot(p[1] - c[1]) <= r);
            if !near {
                continue;
            }
            let len = e.length_m();
            let a = arcs(len, e.profile.len());
            writeln!(
                f,
                "# edge {ei} w{} {:?} {} V{} -> V{} len {len:.1} width {:.1}{}{}",
                e.osm_way,
                e.class,
                e.name.as_deref().unwrap_or("-"),
                e.from.0,
                e.to.0,
                e.width_m,
                if e.bridge { " bridge" } else { "" },
                if e.tunnel { " tunnel" } else { "" }
            )?;
            for (i, &s) in a.iter().enumerate() {
                let p = point_along(&e.points, s);
                writeln!(
                    f,
                    "{ei}\t{s:.2}\t{:.1}\t{:.1}\t{:.3}\t{:.3}\t{:.3}",
                    p[0],
                    p[1],
                    ground(p),
                    own.edges[ei].profile[i],
                    e.profile[i]
                )?;
            }
        }
        return f.flush();
    }
    // The junction heights' pairs on the own profiles (which roads touch).
    let pairs = jh::pairs(&own, |_| 0, &jh::Walls::default());
    let mut touches: Vec<Vec<usize>> = vec![Vec::new(); solved.edges.len()];
    for (k, p) in pairs.iter().enumerate() {
        if p.real.is_none() {
            touches[p.minor].push(k);
            touches[p.major].push(k);
        }
    }
    let js = ocw_worldgen::junctions::junction_set(&own);
    let check = ocw_worldgen::profile_check::check(solved);
    let mut by_edge: std::collections::BTreeMap<usize, Vec<(f64, f64)>> = Default::default();
    for x in &check.too_steep {
        by_edge.entry(x.edge).or_default().push((x.at_m, x.value));
    }
    writeln!(
        f,
        "edge\tway\tclass\tname\tlat\tlon\tfrom\tto\tlen\tintervals\tgrade\town_grade\tdem_grade\tdem_steepest10\tdem_ends\tmoved_from\tmoved_to\tconnector\tdegs\tstructure\tsurf_from\tsurf_to\ttouch\ttouch_dh"
    )?;
    for (ei, mut v) in by_edge {
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        let e = &solved.edges[ei];
        let len = e.length_m();
        let a = arcs(len, e.profile.len());
        let (s0, s1) = (v[0].0, v[v.len() - 1].0);
        let i1 = a.partition_point(|&x| x <= s1 + 1e-9);
        let s1 = a[i1.min(a.len() - 1)];
        let steepest = v
            .iter()
            .map(|x| x.1)
            .max_by(|x, y| x.abs().total_cmp(&y.abs()))
            .unwrap_or(0.0);
        let og = |s0: f64, s1: f64| {
            (at(&a, &own.edges[ei].profile, s1) - at(&a, &own.edges[ei].profile, s0))
                / (s1 - s0).max(1e-9)
        };
        // The ground over the same stretch, at least 10 m of it.
        let mid = 0.5 * (s0 + s1);
        let half = (0.5 * (s1 - s0)).max(5.0);
        let (g0, g1) = ((mid - half).max(0.0), (mid + half).min(len));
        let gr = |x: f64| ground(point_along(&e.points, x));
        let dem_grade = (gr(g1) - gr(g0)) / (g1 - g0).max(1e-9);
        let mut dem_steep = 0.0f64;
        let mut x = 0.0;
        while x + 10.0 <= len.max(10.0) + 1e-9 {
            let y = (x + 10.0).min(len);
            let g = (gr(y) - gr(x)) / (y - x).max(1.0);
            if g.abs() > dem_steep.abs() {
                dem_steep = g;
            }
            x += 1.0;
        }
        let (vf, vt) = (e.from.0 as usize, e.to.0 as usize);
        let n = e.profile.len();
        let moved = |i: usize| e.profile[i] - own.edges[ei].profile[i];
        let structure = |v: usize| {
            adj[v]
                .iter()
                .any(|&x| solved.edges[x].bridge || solved.edges[x].tunnel)
        };
        let surf = |v: usize| match js.patch(&own, v) {
            Some(p) => format!(
                "{}{}{}",
                if p.follows() { "Q" } else { "P" },
                p.members.len().max(1),
                if p.through.is_some() { "t" } else { "" }
            ),
            None => "-".into(),
        };
        let (mut touch, mut tdh) = ("-".to_string(), 0.0f64);
        for &k in &touches[ei] {
            let p = &pairs[k];
            let o = if p.minor == ei { p.major } else { p.minor };
            if p.max_dh() > tdh.abs() {
                tdh = p.max_dh();
                touch = format!("{o}:{:?}", solved.edges[o].class);
            }
        }
        let p = point_along(&e.points, mid);
        let (la, lo) = proj.unproject(p);
        let connector = len <= CONNECTOR_MAX_M && adj[vf].len() >= 3 && adj[vt].len() >= 3;
        writeln!(
            f,
            "{ei}\t{}\t{:?}\t{}\t{la:.5}\t{lo:.5}\t{s0:.0}\t{s1:.0}\t{len:.1}\t{}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.2}\t{:.2}\t{}\t{}/{}\t{}\t{}\t{}\t{touch}\t{tdh:.2}",
            e.osm_way,
            e.class,
            e.name.as_deref().unwrap_or("-"),
            v.len(),
            steepest,
            og(s0, s1),
            dem_grade,
            dem_steep,
            (gr(len) - gr(0.0)) / len.max(1.0),
            moved(0),
            moved(n - 1),
            u8::from(connector),
            adj[vf].len(),
            adj[vt].len(),
            if e.bridge || e.tunnel {
                "self"
            } else if structure(vf) || structure(vt) {
                "next"
            } else {
                "-"
            },
            surf(vf),
            surf(vt),
        )?;
    }
    // How far the ways lie from their ground: every edge that is no
    // bridge or tunnel, its worst sample.
    writeln!(
        f,
        "#off edge way class len worst_m own_off at lat lon structure_near"
    )?;
    for (ei, e) in solved.edges.iter().enumerate() {
        if e.bridge || e.tunnel || e.profile.len() < 2 {
            continue;
        }
        let len = e.length_m();
        let a = arcs(len, e.profile.len());
        let (mut w, mut wi) = (0.0f64, 0);
        for (i, &s) in a.iter().enumerate() {
            let d = e.profile[i] - gr_at(&ground, e, s);
            if d.abs() > w.abs() {
                (w, wi) = (d, i);
            }
        }
        if w.abs() < 4.0 {
            continue;
        }
        let p = point_along(&e.points, a[wi]);
        let (la, lo) = proj.unproject(p);
        let s = adj[e.from.0 as usize]
            .iter()
            .chain(&adj[e.to.0 as usize])
            .any(|&x| solved.edges[x].bridge || solved.edges[x].tunnel);
        // How far outside the ground's range within 15 and 30 m, solved
        // and own profile (the worst sample of each).
        let out = |r: f64, prof: &[f64]| {
            a.iter()
                .zip(prof)
                .map(|(&s, &h)| {
                    let c = point_along(&e.points, s);
                    if (h - ground(c)).abs() < 4.0 {
                        return 0.0;
                    }
                    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
                    let k = (r / 5.0) as i32;
                    for i in -k..=k {
                        for j in -k..=k {
                            let (x, z) = (5.0 * f64::from(i), 5.0 * f64::from(j));
                            if x.hypot(z) <= r + 1e-9 {
                                let g = ground([c[0] + x, c[1] + z]);
                                lo = lo.min(g);
                                hi = hi.max(g);
                            }
                        }
                    }
                    (h - hi).max(lo - h).max(0.0)
                })
                .fold(0.0, f64::max)
        };
        writeln!(
            f,
            "#off\t{ei}\t{}\t{:?}\t{len:.0}\t{w:.2}\t{:.2}\t{:.0}\t{la:.5}\t{lo:.5}\t{}\t{}\t{:.2}\t{:.2}\t{:.2}",
            e.osm_way,
            e.class,
            own.edges[ei].profile[wi] - ground(p),
            a[wi],
            u8::from(s),
            if grade_limit(e.class).is_some() {
                "road"
            } else {
                "path"
            },
            out(15.0, &e.profile),
            out(30.0, &e.profile),
            out(30.0, &own.edges[ei].profile),
        )?;
    }
    f.flush()
}

fn gr_at(ground: &impl Fn([f64; 2]) -> f64, e: &ocw_world::graph::Edge, s: f64) -> f64 {
    ground(point_along(&e.points, s))
}
