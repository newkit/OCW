//! Cut a candidate against the regular height grid. Complete the dry part
//! of every touched cell, so no change to the original heights is needed.
//! Work in local fixed-point x/z after clipping. Adjacent cells share
//! every cut, including on an edge passing through an existing corner.

use std::collections::{BTreeMap, BTreeSet};

use glam::DVec2;
use ocw_world::water_detail::{Cell, Face, Surface, Vertex, WaterTile};
use spade::{ConstrainedDelaunayTriangulation, Point2, Triangulation};

use super::{Grid, Sample, Skip, Triangle};

// Sub-millimetre. Also exactly representable in f32 on a 1 km tile.
const UNITS: f64 = 1024.;
type Key = [i32; 2];

fn key(p: DVec2) -> Key {
    (p * UNITS).round().as_ivec2().into()
}

fn point(k: Key) -> DVec2 {
    DVec2::from(k.map(f64::from)) / UNITS
}

fn cut(poly: Vec<Sample>, dim: usize, edge: f64, sign: f64) -> Vec<Sample> {
    let Some(mut a) = poly.last().copied() else {
        return poly;
    };
    let inside = |v: Sample| (v.p[dim] - edge) * sign >= 0.;
    let mut result = Vec::with_capacity(poly.len() + 1);
    for b in poly {
        if inside(a) != inside(b) {
            let mut s = a.interpolate(b, (edge - a.p[dim]) / (b.p[dim] - a.p[dim]));
            s.p[dim] = edge;
            result.push(s);
        }
        if inside(b) {
            result.push(b);
        }
        a = b;
    }
    result
}

struct Polygon {
    keys: Vec<Key>,
    surface: Surface,
}

impl Polygon {
    fn edges(&self) -> impl Iterator<Item = (Key, Key)> + '_ {
        let v = self.keys.iter().copied();
        v.clone().zip(v.cycle().skip(1))
    }

    fn contains(&self, p: DVec2) -> bool {
        // After rounding a very shallow corner may be slightly concave.
        self.edges().fold(false, |inside, (a, b)| {
            let (a, b) = (point(a), point(b));
            inside
                ^ ((a.y > p.y) != (b.y > p.y)
                    && p.x < a.x + (b.x - a.x) * (p.y - a.y) / (b.y - a.y))
        })
    }
}

#[derive(Default)]
struct Part {
    points: BTreeSet<Key>,
    polygons: Vec<Polygon>,
}

impl Part {
    fn faces(&self, indices: &BTreeMap<Key, u32>) -> Result<Vec<Face>, Skip> {
        let mut cdt = ConstrainedDelaunayTriangulation::<Point2<f64>>::new();
        let mut ids = BTreeMap::new();
        let mut order = Vec::new();
        for &k in &self.points {
            let [x, z] = k.map(f64::from);
            let v = cdt.insert(Point2::new(x, z)).map_err(|_| Skip::Geometry)?;
            ids.insert(k, v);
            order.push(k);
        }
        for (a, b) in self.polygons.iter().flat_map(Polygon::edges) {
            let (u, v) = (ids[&a], ids[&b]);
            if cdt.exists_constraint(u, v) {
                continue;
            }
            if !cdt.can_add_constraint(u, v) {
                return Err(Skip::Geometry);
            }
            cdt.add_constraint(u, v);
        }
        let mut faces = Vec::new();
        for f in cdt.inner_faces() {
            let mut tri = f.vertices().map(|v| order[v.index()]);
            let centre = tri.map(point).into_iter().sum::<DVec2>() / 3.;
            let mut over = self.polygons.iter().filter(|p| p.contains(centre));
            let surface = over.next().map_or(Surface::Bank, |p| p.surface);
            if over.next().is_some() {
                return Err(Skip::Overlap);
            }
            tri.swap(1, 2);
            faces.push(Face {
                indices: tri.map(|k| indices[&k]),
                surface,
            });
        }
        Ok(faces)
    }
}

#[derive(Default)]
struct Patch {
    samples: BTreeMap<Key, Sample>,
    parts: BTreeMap<u32, Part>,
}

impl Patch {
    fn clip(&mut self, g: &Grid, t: &Triangle) -> Result<(), Skip> {
        let tri = t.vertices.map(|mut s| {
            s.p -= g.origin;
            s
        });
        let (lo, hi) = tri.iter().fold((tri[0].p, tri[0].p), |(lo, hi), s| {
            (lo.min(s.p), hi.max(s.p))
        });
        if lo.min_element() < g.step || hi.max_element() > g.size - g.step {
            return Err(Skip::Border);
        }
        let [i0, j0] = (lo / g.step).floor().as_uvec2().to_array();
        let [i1, j1] = (hi / g.step).floor().as_uvec2().to_array();
        for z in j0..=j1 {
            for x in i0..=i1 {
                let mut poly = tri.to_vec();
                for (dim, start) in [x, z].into_iter().enumerate() {
                    poly = cut(poly, dim, f64::from(start) * g.step, 1.);
                    poly = cut(poly, dim, f64::from(start + 1) * g.step, -1.);
                }
                let mut keys: Vec<Key> = poly.iter().map(|s| key(s.p)).collect();
                keys.dedup();
                if keys.first() == keys.last() {
                    keys.pop();
                }
                if keys.len() < 3 {
                    continue;
                }
                for &s in &poly {
                    let old = self.samples.entry(key(s.p)).or_insert(s);
                    if (old.bed - s.bed).abs() > 0.01 || (old.level - s.level).abs() > 0.01 {
                        return Err(Skip::Overlap);
                    }
                }
                let part = self.parts.entry(z * g.n + x).or_default();
                part.points.extend(keys.iter().copied());
                part.polygons.push(Polygon {
                    keys,
                    surface: t.surface,
                });
            }
        }
        Ok(())
    }

    fn finish(mut self, g: &Grid, pond: Option<f64>) -> Result<WaterTile, Skip> {
        let mut tile = WaterTile {
            size_m: g.size as f32,
            ..Default::default()
        };
        let stride = (g.step * UNITS) as i32;
        // An edge point must also be on the neighbouring ground, even
        // where that cell only touches the bank at a single point.
        for &[x, z] in self.samples.keys() {
            for j in (z - 1) / stride..=z / stride {
                for i in (x - 1) / stride..=x / stride {
                    self.parts
                        .entry(j as u32 * g.n + i as u32)
                        .or_default()
                        .points
                        .insert([x, z]);
                }
            }
        }
        let mut ids = BTreeMap::new();
        for (&cell, part) in &mut self.parts {
            let (x, z) = (cell % g.n, cell / g.n);
            if g.protected(x, z) {
                return Err(Skip::Protected);
            }
            for j in z..=z + 1 {
                for i in x..=x + 1 {
                    part.points.insert([i as i32 * stride, j as i32 * stride]);
                }
            }
            for &k in &part.points {
                ids.entry(k).or_insert_with(|| {
                    let id = tile.vertices.len() as u32;
                    let p = point(k);
                    let v = if let Some(s) = self.samples.get(&k) {
                        s.vertex(p)
                    } else {
                        let h = g.height(k[0] / stride, k[1] / stride);
                        Vertex {
                            bed: [p.x as f32, h, p.y as f32],
                            level: h,
                            flow: [0.; 2],
                            station_m: 0.,
                            shore_m: -(g.step as f32),
                        }
                    };
                    tile.vertices.push(v);
                    id
                });
            }
            tile.cells.insert(
                cell,
                Cell {
                    replace_area: pond.is_some(),
                    faces: part.faces(&ids)?,
                },
            );
        }
        // The apron added below retains the original ground. Only
        // changed cells can cover a neighbouring draped stream.
        if pond.is_some() && tile.cells.keys().any(|k| g.ribbons.contains_key(k)) {
            return Err(Skip::Overlap);
        }
        g.area_water(&mut tile, pond)?;
        tile.check(g.n + 1).map_err(|_| Skip::Geometry)?;
        Ok(tile)
    }
}

/// A candidate either replaces complete cells and complete spans or
/// leaves the entire original in place.
pub(super) fn build(
    g: &Grid,
    triangles: &[Triangle],
    pond: Option<f64>,
) -> Result<WaterTile, Skip> {
    let mut patch = Patch::default();
    for t in triangles {
        patch.clip(g, t)?;
    }
    patch.finish(g, pond)
}
