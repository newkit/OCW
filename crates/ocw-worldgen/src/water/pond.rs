//! Small standing waters, fitted before cutting tiles. Use the same
//! horizontal triangles for the bed and surface. The two meet exactly at
//! each point of the shoreline, including the edge of every island.

use std::collections::{BTreeMap, BTreeSet};

use glam::DVec2;
use spade::{ConstrainedDelaunayTriangulation, Point2, Triangulation};

use super::channel::Point;
use super::network::Basin;
use crate::landuse::Area;
use crate::spatial::foot_on_segment;

/// Keep work bounded in the pilot. Large water bodies keep the existing
/// grid treatment. A projected square this wide takes at most 64² samples.
const MAX_EXTENT: f64 = 256.;
const MAX_BANK_POINTS: usize = 2048;
const SPACING: f64 = 4.;
const BANK_STEP: f64 = 3.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vertex {
    pub point: Point,
    pub shore_m: f64,
    pub depth: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pond {
    pub id: i64,
    pub level: f64,
    pub vertices: Vec<Vertex>,
    /// Indices of upward faces in x, y, z coordinates (+z south).
    pub triangles: Vec<[u32; 3]>,
    /// Indices of the shoreline, with no repeated end vertex.
    pub rings: Vec<Vec<u32>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exception {
    Flowing,
    Seasonal,
    Engineered,
    MissingLevel,
    Protected,
    TooLarge,
    InvalidOutline,
}

/// The shore moves at most this far at a corner (m).
const ROUND_M: f64 = 1.0;

/// A shoreline mapped with straight pieces, its corners rounded: each by a
/// curve that touches both sides within 45 % of their length.
fn rounded(ring: &[Point]) -> Vec<Point> {
    let mut pts: Vec<DVec2> = ring.iter().map(|&p| p.into()).collect();
    pts.dedup();
    if pts.len() > 1 && pts[0] == pts[pts.len() - 1] {
        pts.pop();
    }
    let n = pts.len();
    if n < 3 || pts.iter().any(|p| !p.is_finite()) {
        return ring.to_vec();
    }
    let mut out = Vec::new();
    for i in 0..n {
        let (a, b, c) = (pts[(i + n - 1) % n], pts[i], pts[(i + 1) % n]);
        let (u, v) = ((b - a).normalize_or_zero(), (c - b).normalize_or_zero());
        // Half the sine of the turn: the curve's middle lies cut * bend / 2
        // off the corner.
        let bend = (u - v).length() * 0.5;
        if bend < 0.05 {
            out.push(b.into());
            continue;
        }
        let cut = (0.45 * a.distance(b).min(b.distance(c))).min(2. * ROUND_M / bend);
        let (start, end) = (b - u * cut, b + v * cut);
        let steps = (4. * bend).ceil() as usize + 2;
        for k in 0..=steps {
            let t = k as f64 / steps as f64;
            out.push(start.lerp(b, t).lerp(b.lerp(end, t), t).into());
        }
    }
    out
}

fn edges<T: Copy>(ring: &[T]) -> impl Iterator<Item = (T, T)> + '_ {
    ring.iter()
        .copied()
        .zip(ring.iter().cycle().copied().skip(1))
}

fn distance(basin: &Basin, p: Point) -> f64 {
    basin
        .shape
        .rings
        .iter()
        .flat_map(|r| edges(r))
        .map(|(a, b)| foot_on_segment(p, a, b).0)
        .fold(f64::INFINITY, f64::min)
}

fn orient([a, b, c]: [DVec2; 3]) -> f64 {
    (b - a).perp_dot(c - a)
}

fn key(a: u32, b: u32) -> [u32; 2] {
    [a.min(b), a.max(b)]
}

fn wet(point: Point, shore_m: f64) -> Vertex {
    Vertex {
        point,
        shore_m,
        depth: (0.50 * shore_m).min(1.50),
    }
}

// Classify from the outside, crossing a bank toggles wet/dry. Testing a
// face's centroid against the source rings can label round-off slivers
// along a subdivided, slanted bank as water. It also scales poorly on
// detailed outlines.
fn wet_faces(
    cdt: &ConstrainedDelaunayTriangulation<Point2<f64>>,
) -> Result<Vec<Option<bool>>, Exception> {
    let mut links = vec![Vec::new(); cdt.num_all_faces()];
    for edge in cdt.undirected_edges() {
        let half = edge.as_directed();
        let a = half.face().index();
        let b = half.rev().face().index();
        links[a].push((b, edge.is_constraint_edge()));
        links[b].push((a, edge.is_constraint_edge()));
    }
    let mut wet = vec![None; links.len()];
    let mut stack = vec![(cdt.outer_face().index(), false)];
    while let Some((at, inside)) = stack.pop() {
        if let Some(already) = wet[at] {
            if already != inside {
                return Err(Exception::InvalidOutline);
            }
            continue;
        }
        wet[at] = Some(inside);
        for &(next, cross) in &links[at] {
            stack.push((next, inside ^ cross));
        }
    }
    Ok(wet)
}

impl Basin {
    /// Supply the connected water body's level. A protected shore, a
    /// doubtful level, conflicting rings or an uncertain season retain
    /// the original treatment. Never push a bank out onto a road.
    pub fn pond(
        &self,
        level: Option<f64>,
        blocked: impl Fn(Point, Point) -> bool,
    ) -> Result<Pond, Exception> {
        let mut round = self.clone();
        let rings = self.shape.rings.iter().map(|r| rounded(r)).collect();
        round.shape = Area::new(self.shape.class, rings);
        match round.fit(level, &blocked) {
            // The rounding crossed another ring or came near a road.
            Err(Exception::InvalidOutline | Exception::Protected) => self.fit(level, &blocked),
            result => result,
        }
    }

    fn fit(
        &self,
        level: Option<f64>,
        blocked: &dyn Fn(Point, Point) -> bool,
    ) -> Result<Pond, Exception> {
        if self.flowing {
            return Err(Exception::Flowing);
        }
        if self.intermittent || self.seasonal.is_some() {
            return Err(Exception::Seasonal);
        }
        if self.engineered {
            return Err(Exception::Engineered);
        }
        let level = level
            .filter(|h| h.is_finite())
            .ok_or(Exception::MissingLevel)?;
        let [x0, z0, x1, z1] = self.shape.bbox;
        if x1 - x0 > MAX_EXTENT
            || z1 - z0 > MAX_EXTENT
            || self.shape.rings.iter().map(Vec::len).sum::<usize>() > MAX_BANK_POINTS
        {
            return Err(Exception::TooLarge);
        }
        if self.outer_count == 0
            || self.outer_count > self.shape.rings.len()
            || !self.shape.bbox.iter().all(|v| v.is_finite())
        {
            return Err(Exception::InvalidOutline);
        }

        let mut mesh = Pond {
            id: self.id,
            level,
            vertices: Vec::new(),
            triangles: Vec::new(),
            rings: Vec::new(),
        };
        let mut cdt = ConstrainedDelaunayTriangulation::<Point2<f64>>::new();
        let mut boundary = BTreeSet::new();
        let mut expected = 0.;
        for (i, ring) in self.shape.rings.iter().enumerate() {
            let Some(&origin) = ring.first() else {
                return Err(Exception::InvalidOutline);
            };
            let mut ids = Vec::new();
            let mut handles = Vec::new();
            let mut area = 0.;
            for (p, q) in edges(ring) {
                if p == q {
                    continue;
                }
                let a = DVec2::from(p);
                let b = DVec2::from(q);
                if !a.is_finite() || !b.is_finite() {
                    return Err(Exception::InvalidOutline);
                }
                if blocked(p, q) {
                    return Err(Exception::Protected);
                }
                area += orient([origin.into(), a, b]) * 0.5;
                let n = (a.distance(b) / BANK_STEP).ceil() as usize;
                if mesh.vertices.len().saturating_add(n) > MAX_BANK_POINTS {
                    return Err(Exception::TooLarge);
                }
                for j in 0..n {
                    let p = a.lerp(b, j as f64 / n as f64);
                    let h = cdt
                        .insert(Point2::new(p.x, p.y))
                        .map_err(|_| Exception::InvalidOutline)?;
                    if h.index() != mesh.vertices.len() {
                        return Err(Exception::InvalidOutline);
                    }
                    ids.push(h.index() as u32);
                    handles.push(h);
                    mesh.vertices.push(wet(p.into(), 0.));
                }
            }
            if ids.len() < 3 || area.abs() < 1e-6 {
                return Err(Exception::InvalidOutline);
            }
            expected += if i < self.outer_count {
                area.abs()
            } else {
                -area.abs()
            };
            for (a, b) in edges(&handles) {
                if !cdt.can_add_constraint(a, b) {
                    return Err(Exception::InvalidOutline);
                }
                cdt.add_constraint(a, b);
                boundary.insert(key(a.index() as u32, b.index() as u32));
            }
            mesh.rings.push(ids);
        }

        // A sparse interior for broad pools. Small or narrow ponds get
        // their depth below even if the entire lattice misses them.
        for i in 1..=((x1 - x0) / SPACING) as usize {
            for j in 1..=((z1 - z0) / SPACING) as usize {
                let p = [x0 + SPACING * i as f64, z0 + SPACING * j as f64];
                if !self.contains(p) {
                    continue;
                }
                let d = distance(self, p);
                if d < 0.5 {
                    continue;
                }
                let h = cdt
                    .insert(Point2::new(p[0], p[1]))
                    .map_err(|_| Exception::InvalidOutline)?;
                if h.index() != mesh.vertices.len() {
                    return Err(Exception::InvalidOutline);
                }
                mesh.vertices.push(wet(p, d));
            }
        }

        // Every original bank segment must remain a single edge.
        if cdt.num_constraints() != boundary.len() {
            return Err(Exception::InvalidOutline);
        }
        let wet = wet_faces(&cdt)?;
        let mut splits = BTreeMap::new();
        for f in cdt.inner_faces() {
            if wet[f.index()] != Some(true) {
                continue;
            }
            let mut ids = f.vertices().map(|v| v.index() as u32);
            let pts = mesh.points(ids);
            let centre = (pts[0] + pts[1] + pts[2]) / 3.;
            if orient(pts) > 0. {
                ids.swap(1, 2);
            }
            // An interior chord joining two shore points would form a
            // zero-depth ridge. Both adjacent faces use the same wet
            // midpoint. Also give a three-sided pond its own wet centre.
            let mut outline = Vec::with_capacity(6);
            for (a, b) in edges(&ids) {
                outline.push(a);
                let [va, vb] = [a, b].map(|i| mesh.vertices[i as usize]);
                if va.depth == 0. && vb.depth == 0. && !boundary.contains(&key(a, b)) {
                    let mid = *splits.entry(key(a, b)).or_insert_with(|| {
                        let p = DVec2::from(va.point).midpoint(vb.point.into()).into();
                        mesh.interior(self, p)
                    });
                    outline.push(mid);
                }
            }
            if outline.len() == 3 && ids.iter().any(|&i| mesh.vertices[i as usize].depth > 0.) {
                mesh.triangles.push(ids);
            } else {
                let mid = mesh.interior(self, centre.into());
                mesh.triangles
                    .extend(edges(&outline).map(|(a, b)| [a, b, mid]));
            }
        }
        if mesh.triangles.is_empty()
            || mesh
                .triangles
                .iter()
                .any(|&ids| orient(mesh.points(ids)) >= -1e-10)
            || (mesh.area_m2() - expected).abs() > 1e-6 * expected
        {
            return Err(Exception::InvalidOutline);
        }
        Ok(mesh)
    }
}

impl Pond {
    fn interior(&mut self, basin: &Basin, p: Point) -> u32 {
        let i = self.vertices.len();
        self.vertices.push(wet(p, distance(basin, p)));
        i as u32
    }

    fn points(&self, ids: [u32; 3]) -> [DVec2; 3] {
        ids.map(|i| self.vertices[i as usize].point.into())
    }

    pub fn area_m2(&self) -> f64 {
        self.triangles
            .iter()
            .map(|&ids| -0.5 * orient(self.points(ids)))
            .sum()
    }
}

#[cfg(test)]
mod tests;
