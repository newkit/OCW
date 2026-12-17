//! Roads continuous across UTM-zone borders (spec 4.8.10 W2c (6), R4).
//!
//! An area that crosses a zone border is built as one package per zone
//! (spec 4.7.4 *Projection zones*); a road crossing the border is cut in
//! both at the same point (a boundary vertex each, paired by
//! [`ocw_world::border::match_border`]). Each package solves its own road
//! heights, in its own frame, so the two cut ends differ a little in height
//! (the grid test world: 0.04 m) and their end rows, square to each side's
//! own last segment, meet at a small angle.
//!
//! [`seam_packages`] makes both sides meet on **one shared seam line**:
//! for every paired cut its centre `S` is the middle of the two ends (taken
//! through latitude / longitude), its height the mean of the two road
//! heights there, its direction the mean of the two roads' directions. In
//! each package the cut road's profile is blended to the seam height over
//! a ramp ([`ramp_m`]: at least [`RAMP_MIN_M`], longer where the change
//! would add more than [`RAMP_GRADE`] of grade, never past the edge's other
//! end), the strips of that edge get the same change (so the road is drawn
//! where it is ridden), the strip that ends at the cut ends exactly at `S`
//! with its last [`ROW_M`] along the seam's direction – so the two end rows
//! (carriageway, kerbs, sidewalks: all square to the last segment) are one
//! line – and the terrain under the road follows the same change. Bridges
//! and tunnels at a cut, ends more than [`MAX_GAP_M`] apart or more than
//! [`MAX_STEP_M`] apart in height are left and reported. The stored
//! junction sections are re-stamped with the changed graph's fingerprint
//! (nothing at a junction changes: the ramp ends before the edge's other
//! end).

use ocw_world::border::{BorderLink, Placed, match_border};
use ocw_world::geo::Projection;
use ocw_world::graph::{PROFILE_STEP_M, RoadGraph, VertexId};
use ocw_world::junction::section::{NO_EDGE, strip_edges_of};
use ocw_world::package::WorldPackage;
use std::sync::Arc;

/// The shortest ramp on each side (m).
pub const RAMP_MIN_M: f64 = 20.0;
/// The ramp is long enough that the blend adds at most this mean grade.
pub const RAMP_GRADE: f64 = 0.01;
/// The last piece of each end strip laid along the seam's direction (m).
pub const ROW_M: f64 = 1.0;
/// Ends further apart than this are not seamed (m).
pub const MAX_GAP_M: f64 = 1.0;
/// Ends further apart in height than this are not seamed (m).
pub const MAX_STEP_M: f64 = 2.0;
/// Each end strip reaches this far past the seam line (m): the two sides
/// overlap by twice this, square to the seam, at one height (a crack-free
/// joint; the builder's overlap of 0.5 m laid the two roads on each other
/// at different grades).
pub const OVERLAP_M: f64 = 0.02;
/// A strip ending this close to a cut end ends there (m).
pub const END_REACH_M: f64 = 1.0;
/// The terrain follows the road's change up to this far beyond its
/// carriageway edge (m), fading out.
pub const TERRAIN_FADE_M: f64 = 6.0;

/// One paired cut and what was done there.
#[derive(Debug, Clone, PartialEq)]
pub struct SeamLink {
    /// The seam's centre, latitude / longitude.
    pub lat: f64,
    pub lon: f64,
    /// The OSM way.
    pub osm_way: i64,
    /// Distance of the two ends (m), their height step before (m) and the
    /// angle between the two roads' directions (degrees).
    pub gap_m: f64,
    pub step_m: f64,
    pub angle_deg: f64,
    /// The two carriageway widths (m).
    pub widths_m: [f64; 2],
    /// The ramp on each side (m).
    pub ramps_m: [f64; 2],
    /// The strips that ended at the cut and were laid on the seam (a, b).
    pub ends: [usize; 2],
    /// Why it was left as it is (`None`: seamed).
    pub left: Option<String>,
}

/// What [`seam_packages`] did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SeamReport {
    pub links: Vec<SeamLink>,
}

impl SeamReport {
    pub fn seamed(&self) -> usize {
        self.links.iter().filter(|l| l.left.is_none()).count()
    }

    pub fn summary(&self) -> String {
        let left = self.links.len() - self.seamed();
        let max_step = self
            .links
            .iter()
            .filter(|l| l.left.is_none())
            .map(|l| l.step_m)
            .fold(0.0, f64::max);
        let max_angle = self
            .links
            .iter()
            .filter(|l| l.left.is_none())
            .map(|l| l.angle_deg)
            .fold(0.0, f64::max);
        format!(
            "zone seams: {} roads across the border, {} laid on a shared seam line (steps up to {max_step:.3} m, angles up to {max_angle:.2}°), {left} left",
            self.links.len(),
            self.seamed()
        )
    }
}

/// The ramp length on one side for a height change of `dh` on an edge of
/// `len` metres: at least [`RAMP_MIN_M`], [`RAMP_GRADE`] at most, never more
/// than 90 % of the edge (the other end stays where it is).
pub fn ramp_m(dh: f64, len: f64) -> f64 {
    (dh.abs() / RAMP_GRADE).max(RAMP_MIN_M).min(0.9 * len)
}

/// The share of the change at `s` metres from the cut on a ramp of `l`
/// metres (1 at the cut, 0 from `l` on; smoothstep, so no kink at either
/// end).
pub fn blend(s: f64, l: f64) -> f64 {
    if l <= 0.0 {
        return if s <= 0.0 { 1.0 } else { 0.0 };
    }
    let t = (s / l).clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}

fn sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn add(a: [f64; 2], b: [f64; 2], k: f64) -> [f64; 2] {
    [a[0] + b[0] * k, a[1] + b[1] * k]
}

fn len2(a: [f64; 2]) -> f64 {
    (a[0] * a[0] + a[1] * a[1]).sqrt()
}

fn unit(a: [f64; 2]) -> [f64; 2] {
    let l = len2(a);
    if l > 0.0 {
        [a[0] / l, a[1] / l]
    } else {
        [0.0, 0.0]
    }
}

/// A point of `from`'s metres in `to`'s (through latitude / longitude).
fn convert(p: [f64; 2], from: &Projection, to: &Projection) -> [f64; 2] {
    let (lat, lon) = from.unproject(p);
    to.project(lat, lon)
}

/// The point `d` metres from `from` along `pts` (clamped).
fn point_along(pts: &[[f64; 2]], d: f64) -> [f64; 2] {
    let mut left = d.max(0.0);
    for w in pts.windows(2) {
        let l = len2(sub(w[1], w[0]));
        if left <= l && l > 0.0 {
            return add(w[0], sub(w[1], w[0]), left / l);
        }
        left -= l;
    }
    *pts.last().unwrap_or(&[0.0, 0.0])
}

/// Distance along `pts` of the point of the polyline nearest to `p`, and
/// how far `p` lies off it.
fn along_of(pts: &[[f64; 2]], p: [f64; 2]) -> (f64, f64) {
    let mut best = (0.0, f64::INFINITY);
    let mut at = 0.0;
    for w in pts.windows(2) {
        let ab = sub(w[1], w[0]);
        let l = len2(ab);
        let t = if l > 0.0 {
            (((p[0] - w[0][0]) * ab[0] + (p[1] - w[0][1]) * ab[1]) / (l * l)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let q = add(w[0], ab, t);
        let off = len2(sub(p, q));
        if off < best.1 {
            best = (at + t * l, off);
        }
        at += l;
    }
    best
}

/// One side of a paired cut.
struct Side {
    edge: usize,
    /// The cut is at the edge's `from` end.
    at_from: bool,
    /// The cut end (local metres) and its road height.
    p: [f64; 2],
    h: f64,
    /// The road's direction at the cut, pointing out of this package
    /// (towards the border).
    out: [f64; 2],
    len: f64,
    width: f64,
    structure: bool,
}

fn side(g: &RoadGraph, v: VertexId, edge: usize) -> Option<Side> {
    let e = &g.edges[edge];
    if e.points.len() < 2 || e.profile.is_empty() {
        return None;
    }
    let at_from = e.from == v;
    let len = e.length_m();
    let (p, inner) = if at_from {
        (e.points[0], point_along(&e.points, 2.0f64.min(len)))
    } else {
        let mut rev = e.points.clone();
        rev.reverse();
        (rev[0], point_along(&rev, 2.0f64.min(len)))
    };
    let h = if at_from {
        e.profile[0]
    } else {
        *e.profile.last()?
    };
    Some(Side {
        edge,
        at_from,
        p,
        h,
        out: unit(sub(p, inner)),
        len,
        width: e.width_m,
        structure: e.bridge || e.tunnel,
    })
}

/// What one package does at one seam.
struct Plan {
    edge: usize,
    at_from: bool,
    len: f64,
    /// Height change at the cut (m) and the ramp (m).
    dh: f64,
    ramp: f64,
    /// The seam's centre (this package's metres), the seam height and the
    /// road's direction at the seam, out of this package.
    centre: [f64; 2],
    out: [f64; 2],
    /// The cut end before (to find the strip that ends there).
    end: [f64; 2],
    half: f64,
}

impl Plan {
    /// The change of the profile sample `i` of an edge with `n` samples.
    fn sample_dh(&self, i: usize, n: usize) -> f64 {
        let d = if i + 1 == n {
            self.len
        } else {
            (i as f64 * PROFILE_STEP_M).min(self.len)
        };
        let s = if self.at_from { d } else { self.len - d };
        self.dh * blend(s, self.ramp)
    }

    /// The change at `d` metres from the edge's `from` end, linear between
    /// the profile's samples (as the rider rides it).
    fn dh_at(&self, d: f64, n: usize) -> f64 {
        if n < 2 {
            return self.dh;
        }
        let d = d.clamp(0.0, self.len);
        let f = d / PROFILE_STEP_M;
        let i = (f.floor() as usize).min(n - 1);
        if i + 1 >= n {
            return self.sample_dh(n - 1, n);
        }
        let seg = (self.len - i as f64 * PROFILE_STEP_M).clamp(1e-9, PROFILE_STEP_M);
        let t = ((d - i as f64 * PROFILE_STEP_M) / seg).clamp(0.0, 1.0);
        let (a, b) = (self.sample_dh(i, n), self.sample_dh(i + 1, n));
        a + (b - a) * t
    }
}

/// The strips' points of `edge` within `reach` metres of its end `end`:
/// (distance from the end, drawn height, the profile's height there,
/// latitude, longitude).
pub fn strip_heights_near(
    pkg: &WorldPackage,
    edge: usize,
    end: [f64; 2],
    reach: f64,
) -> Vec<(f64, f32, f64, f64, f64)> {
    let Some(g) = pkg.graph.as_deref() else {
        return Vec::new();
    };
    let e = &g.edges[edge];
    let m = strip_edges_of(pkg, g);
    let mut out = Vec::new();
    for (key, t) in &pkg.tiles {
        let Some(ix) = m.tiles.get(key) else { continue };
        for (si, s) in t.roads.iter().enumerate() {
            if ix.get(si) != Some(&(edge as u32)) {
                continue;
            }
            for q in &s.points {
                let p = [f64::from(q[0]), f64::from(q[2])];
                let r = len2(sub(p, end));
                if r <= reach {
                    let (d, _) = along_of(&e.points, p);
                    let (lat, lon) = pkg.projection().unproject(p);
                    out.push((r, q[1], e.height_at(d).unwrap_or(f64::NAN), lat, lon));
                }
            }
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

/// Lays the roads crossing the border between `a` and `b` (two packages
/// in different frames, usually two UTM zones) on shared seam lines; both
/// packages are changed. Packages without graphs, or without a road
/// crossing between them, are left as they are.
pub fn seam_packages(a: &mut WorldPackage, b: &mut WorldPackage) -> SeamReport {
    let mut report = SeamReport::default();
    let (Some(ga), Some(gb)) = (a.graph.clone(), b.graph.clone()) else {
        return report;
    };
    let (pa, pb) = (a.projection(), b.projection());
    let links: Vec<BorderLink> = match_border(
        Placed {
            graph: &ga,
            projection: pa,
        },
        Placed {
            graph: &gb,
            projection: pb,
        },
    );
    let mut plans_a: Vec<Plan> = Vec::new();
    let mut plans_b: Vec<Plan> = Vec::new();
    for l in &links {
        let (Some(sa), Some(sb)) = (
            side(&ga, l.here, l.here_edge),
            side(&gb, l.there, l.there_edge),
        ) else {
            continue;
        };
        // b's end and direction in a's metres.
        let pb_a = convert(sb.p, &pb, &pa);
        let into_b_a = unit(sub(convert(add(sb.p, sb.out, -5.0), &pb, &pa), pb_a));
        let gap = len2(sub(sa.p, pb_a));
        let step = sb.h - sa.h;
        let cos = (sa.out[0] * into_b_a[0] + sa.out[1] * into_b_a[1]).clamp(-1.0, 1.0);
        let angle = cos.acos().to_degrees();
        let centre_a = add(sa.p, sub(pb_a, sa.p), 0.5);
        let (lat, lon) = pa.unproject(centre_a);
        let mut link = SeamLink {
            lat,
            lon,
            osm_way: ga.edges[sa.edge].osm_way,
            gap_m: gap,
            step_m: step.abs(),
            angle_deg: angle,
            widths_m: [sa.width, sb.width],
            ramps_m: [0.0, 0.0],
            ends: [0, 0],
            left: None,
        };
        let why = if sa.structure || sb.structure {
            Some("a bridge or tunnel at the cut".to_string())
        } else if gap > MAX_GAP_M {
            Some(format!("ends {gap:.2} m apart"))
        } else if step.abs() > MAX_STEP_M {
            Some(format!("ends {:.2} m apart in height", step.abs()))
        } else if angle > 30.0 {
            Some(format!("roads {angle:.0}° apart"))
        } else {
            None
        };
        if let Some(w) = why {
            link.left = Some(w);
            report.links.push(link);
            continue;
        }
        let h = 0.5 * (sa.h + sb.h);
        let dir_a = unit(add(sa.out, into_b_a, 1.0));
        let centre_b = convert(centre_a, &pa, &pb);
        let dir_b = unit(sub(convert(add(centre_a, dir_a, 5.0), &pa, &pb), centre_b));
        let ra = ramp_m(h - sa.h, sa.len);
        let rb = ramp_m(h - sb.h, sb.len);
        link.ramps_m = [ra, rb];
        // The common width: both sides' carriageways are one width (the
        // same OSM way, the same class); a difference is reported.
        plans_a.push(Plan {
            edge: sa.edge,
            at_from: sa.at_from,
            len: sa.len,
            dh: h - sa.h,
            ramp: ra,
            centre: centre_a,
            out: dir_a,
            end: sa.p,
            half: sa.width / 2.0,
        });
        // In b the direction out of b is the opposite of the way into it.
        plans_b.push(Plan {
            edge: sb.edge,
            at_from: sb.at_from,
            len: sb.len,
            dh: h - sb.h,
            ramp: rb,
            centre: centre_b,
            out: [-dir_b[0], -dir_b[1]],
            end: sb.p,
            half: sb.width / 2.0,
        });
        report.links.push(link);
    }
    let ends_a = apply(a, &plans_a);
    let ends_b = apply(b, &plans_b);
    for (k, l) in report
        .links
        .iter_mut()
        .filter(|l| l.left.is_none())
        .enumerate()
    {
        l.ends = [ends_a[k], ends_b[k]];
    }
    report
}

/// Applies the plans to one package: profiles, strips, terrain, the
/// junction sections' fingerprints. Returns the number of strips laid on
/// each seam.
fn apply(pkg: &mut WorldPackage, plans: &[Plan]) -> Vec<usize> {
    if plans.is_empty() {
        return Vec::new();
    }
    let Some(g0) = pkg.graph.clone() else {
        return vec![0; plans.len()];
    };
    let old_fp = g0.fingerprint();
    let matched = strip_edges_of(pkg, &g0);
    let size = f64::from(pkg.tile_size_m);
    let mut ends = vec![0usize; plans.len()];
    // Profiles.
    let mut g = (*g0).clone();
    for plan in plans {
        let e = &mut g.edges[plan.edge];
        let n = e.profile.len();
        for i in 0..n {
            e.profile[i] += plan.sample_dh(i, n);
        }
    }
    // Strips: the change along the edge, the end on the seam.
    for (key, tile) in pkg.tiles.iter_mut() {
        let Some(m) = matched.tiles.get(key) else {
            continue;
        };
        for (si, s) in tile.roads.iter_mut().enumerate() {
            let Some(&ei) = m.get(si) else { continue };
            if ei == NO_EDGE {
                continue;
            }
            for (pi, plan) in plans.iter().enumerate() {
                if plan.edge != ei as usize {
                    continue;
                }
                let e = &g0.edges[plan.edge];
                let n = e.profile.len();
                for q in &mut s.points {
                    let (d, _) = along_of(&e.points, [f64::from(q[0]), f64::from(q[2])]);
                    let s_cut = if plan.at_from { d } else { plan.len - d };
                    if s_cut <= plan.ramp + PROFILE_STEP_M {
                        q[1] += plan.dh_at(d, n) as f32;
                    }
                }
                if lay_end(&mut s.points, plan, &g.edges[plan.edge]) {
                    ends[pi] += 1;
                }
            }
        }
    }
    // The terrain under the road follows (fading out beside it).
    let n = pkg.samples as usize;
    let sp = pkg.spacing_m();
    for (key, tile) in pkg.tiles.iter_mut() {
        let o = key.origin(size);
        for plan in plans {
            let e = &g0.edges[plan.edge];
            let reach = plan.ramp + plan.half + TERRAIN_FADE_M + PROFILE_STEP_M;
            // Cheap reject: the tile far from the seam.
            let c = plan.end;
            if c[0] < o[0] - reach
                || c[0] > o[0] + size + reach
                || c[1] < o[1] - reach
                || c[1] > o[1] + size + reach
            {
                continue;
            }
            let np = e.profile.len();
            for k in 0..n {
                for i in 0..n {
                    let p = [o[0] + i as f64 * sp, o[1] + k as f64 * sp];
                    if len2(sub(p, c)) > reach {
                        continue;
                    }
                    let (d, off) = along_of(&e.points, p);
                    let s_cut = if plan.at_from { d } else { plan.len - d };
                    // Beyond the cut (the other package's ground) `off` is
                    // the distance from the cut end: the change fades out
                    // round it.
                    let side = off;
                    let w = 1.0 - ((side - plan.half) / TERRAIN_FADE_M).clamp(0.0, 1.0);
                    if w <= 0.0 || s_cut > plan.ramp {
                        continue;
                    }
                    tile.heights[k * n + i] += (w * plan.dh_at(d, np)) as f32;
                }
            }
        }
    }
    let new_fp = g.fingerprint();
    pkg.graph = Some(Arc::new(g));
    if let Some(j) = pkg.junctions.as_mut() {
        let j = Arc::make_mut(j);
        if let Some(ix) = j.index.as_mut()
            && ix.fingerprint == old_fp
        {
            Arc::make_mut(ix).fingerprint = new_fp;
        }
        if let Some(s) = j.strip_edges.as_mut()
            && s.fingerprint == old_fp
        {
            s.fingerprint = new_fp;
        }
    }
    ends
}

/// The strip's end at the cut (within [`END_REACH_M`] of it: the builder
/// draws a cut road on 0.5 m past its boundary vertex) moved onto the
/// seam: the end point at the seam's centre, the last [`ROW_M`] along the
/// seam's direction (points closer to the end dropped, one put in at the
/// height the rider rides there on `edge`, the changed edge), so its end
/// row lies on the seam line. Heights were changed already.
fn lay_end(pts: &mut Vec<[f32; 3]>, plan: &Plan, edge: &ocw_world::graph::Edge) -> bool {
    let n = pts.len();
    if n < 2 {
        return false;
    }
    let xz = |q: &[f32; 3]| [f64::from(q[0]), f64::from(q[2])];
    let first = len2(sub(xz(&pts[0]), plan.end)) <= END_REACH_M;
    let last = len2(sub(xz(&pts[n - 1]), plan.end)) <= END_REACH_M;
    if !first && !last {
        return false;
    }
    if first {
        pts.reverse();
    }
    // The heights the rider rides (the strips are drawn at the profile's
    // heights): at the seam and at the row point.
    let cut = if plan.at_from { 0.0 } else { plan.len };
    let end_y = pts.last().expect("two points")[1];
    let y_seam = edge.height_at(cut).map_or(end_y, |h| h as f32);
    let row = add(plan.centre, plan.out, -ROW_M);
    // Drop the points within ROW_M (+ a little) of the seam, keep one.
    while pts.len() > 2 && len2(sub(xz(&pts[pts.len() - 2]), plan.centre)) < ROW_M * 1.5 {
        pts.remove(pts.len() - 2);
    }
    let inner = pts[pts.len() - 2];
    let span = len2(sub(xz(&inner), plan.centre)).max(1e-6);
    let (d_row, _) = along_of(&edge.points, row);
    let y = edge.height_at(d_row).map_or(y_seam, |h| h as f32);
    // The end a hair past the seam ([`OVERLAP_M`]), on along the grade of
    // its last metre: the other side's end lies as far past it the other
    // way, so the two meshes share the seam without a hairline crack.
    let tip = add(plan.centre, plan.out, OVERLAP_M);
    let y_tip = y_seam + (y_seam - y) * (OVERLAP_M / ROW_M) as f32;
    let k = pts.len() - 1;
    pts[k] = [tip[0] as f32, y_tip, tip[1] as f32];
    if span > ROW_M * 1.01 {
        pts.insert(k, [row[0] as f32, y, row[1] as f32]);
    }
    if first {
        pts.reverse();
    }
    true
}

/// A made-up test case (tests here and in the world builder): a road at
/// 47.5 N running east up to the zone border at 6 E in a package of zone
/// 31N (`a`) and on from it in one of zone 32N (`b`), each cut at the
/// border, `b`'s road `step_m` higher and leaving the border turned by
/// `turn_deg` (towards the north). One 1 km tile per side at 100 m
/// terrain spacing, one strip per edge.
#[doc(hidden)]
pub mod fixture {
    use ocw_world::geo::{Projection, UtmFrame, UtmZone};
    use ocw_world::graph::{Edge, EdgeId, Oneway, PROFILE_STEP_M, RoadClass, RoadGraph, VertexId};
    use ocw_world::package::{RoadStrip, Tile, TileKey, WorldPackage};
    use ocw_world::road_dress::RoadDress;
    use ocw_world::road_surface::RoadSurface;
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;

    /// Road height in `a` (m).
    pub const H: f64 = 500.0;
    pub const WIDTH_M: f64 = 6.0;

    fn package(name: &str, zone: u8, lon0: f64, pts: &[(f64, f64)], h: f64) -> WorldPackage {
        // The frame puts the cut 900 m (a) or 100 m (b) into tile (0, 0),
        // so each road lies in one tile.
        let z = UtmZone::new(zone, false).expect("zone");
        let (e, n) = z.forward(47.5, 6.0);
        let frame = UtmFrame {
            zone: z,
            easting0: e - if zone == 31 { 900.0 } else { 100.0 },
            northing0: n + 500.0,
        };
        let proj = Projection::Utm(frame);
        let points: Vec<[f64; 2]> = pts.iter().map(|&(la, lo)| proj.project(la, lo)).collect();
        // The cut at the border is the last point in a, the first in b.
        let (from, to) = (points[0], *points.last().expect("points"));
        let mut e = Edge {
            id: EdgeId(7),
            from: VertexId(0),
            to: VertexId(1),
            points: points.clone(),
            class: RoadClass::Secondary,
            name: Some("Ada-Landstrasse".into()),
            width_m: WIDTH_M,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: true,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: 1,
            profile: Vec::new(),
        };
        let len = e.length_m();
        let n = (len / PROFILE_STEP_M).ceil() as usize;
        e.profile = vec![h; n + 1];
        let cut = if zone == 31 { VertexId(1) } else { VertexId(0) };
        let g = RoadGraph {
            vertices: vec![from, to],
            edges: vec![e],
            boundary_vertices: BTreeSet::from([cut]),
        };
        // The strip: a point every 5 m along the edge.
        let mut strip = Vec::new();
        let mut d = 0.0;
        while d < len {
            let q = super::point_along(&points, d);
            strip.push([q[0] as f32, h as f32, q[1] as f32]);
            d += PROFILE_STEP_M;
        }
        strip.push([to[0] as f32, h as f32, to[1] as f32]);
        // As the builder draws a cut road: on 0.5 m past its cut, under
        // the neighbour's strip.
        let n = strip.len();
        let (e, i) = if zone == 31 { (n - 1, n - 2) } else { (0, 1) };
        let (dx, dz) = (strip[e][0] - strip[i][0], strip[e][2] - strip[i][2]);
        let l = (dx * dx + dz * dz).sqrt();
        let past = [
            strip[e][0] + dx / l * crate::package::BORDER_OVERLAP_M as f32,
            h as f32,
            strip[e][2] + dz / l * crate::package::BORDER_OVERLAP_M as f32,
        ];
        if zone == 31 {
            strip.push(past);
        } else {
            strip.insert(0, past);
        }
        let mut tiles = BTreeMap::new();
        let samples = 11u32;
        let key = TileKey { x: 0, z: 0 };
        let roads = vec![RoadStrip {
            class: RoadClass::Secondary,
            width_m: WIDTH_M as f32,
            points: strip,
            surface: RoadSurface::of_class(RoadClass::Secondary),
            dress: RoadDress::of_class(RoadClass::Secondary, WIDTH_M as f32),
            lit: Default::default(),
            condition: Default::default(),
        }];
        tiles.insert(
            key,
            Tile {
                key,
                heights: vec![(h - 0.3) as f32; (samples * samples) as usize],
                roads,
            },
        );
        WorldPackage {
            name: name.into(),
            origin: (47.5, lon0),
            tile_size_m: 1000.0,
            samples,
            tiles,
            graph: Some(Arc::new(g)),
            landuse: None,
            buildings: None,
            bridges: None,
            routes: Vec::new(),
            region: None,
            time_zone: None,
            look: Default::default(),
            obstacles: None,
            places: None,
            junctions: None,
            traffic: None,
            aero: None,
            projection: Some(proj),
        }
    }

    /// The two packages (`a` west in 31N, `b` east in 32N).
    pub fn two_zones(step_m: f64, turn_deg: f64) -> (WorldPackage, WorldPackage) {
        let lat = 47.5;
        // About 75 m per 0.001° of longitude here, 111 m per 0.001° of
        // latitude.
        let west: Vec<(f64, f64)> = (0..=4).map(|k| (lat, 5.996 + 0.001 * k as f64)).collect();
        let t = turn_deg.to_radians();
        let east: Vec<(f64, f64)> = (0..=4)
            .map(|k| {
                let m = 75.2 * k as f64;
                (lat + m * t.sin() / 111_200.0, 6.0 + m * t.cos() / 75_200.0)
            })
            .collect();
        (
            package("Made-up West (test)", 31, 5.998, &west, H),
            package("Made-up East (test)", 32, 6.002, &east, H + step_m),
        )
    }
}

#[cfg(test)]
mod tests;
