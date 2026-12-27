//! The globe's meshes as plain data (spec 4.7.4 R-3), built here so they
//! are tested without a GPU: the sphere (an equirectangular grid that the
//! land texture fits), lines on the surface (coasts, borders, outlines;
//! long segments follow the great circle), filled areas (ear-clipped,
//! then split until no edge is longer than a few km so they hug the
//! sphere), the built worlds' tiles as quads, a ribbon for the selection's
//! bright border and a dot. Positions are km around the Earth's centre
//! ([`super::geo`]); everything above the sphere is lifted a little so the
//! layers never sink into it.

use ocw_world::area_index::{IndexedWorld, Polygon, TileRuns};

use super::geo::{EARTH_RADIUS_KM, cross, distance_km, lat_lon, normalize, scale, slerp, unit};

/// A triangle mesh (or a line list, with no indices).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeshData {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

impl MeshData {
    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }

    /// Its vertex and index bytes (the memory it takes on the GPU).
    pub fn bytes(&self) -> usize {
        self.positions.len() * 12
            + self.normals.len() * 12
            + self.uvs.len() * 8
            + self.indices.len() * 4
    }

    fn push(&mut self, lat: f64, lon: f64, radius: f64, uv: [f32; 2]) -> u32 {
        let n = unit(lat, lon);
        self.positions.push(scale(n, radius).map(|v| v as f32));
        self.normals.push(n.map(|v| v as f32));
        self.uvs.push(uv);
        (self.positions.len() - 1) as u32
    }

    fn append(&mut self, other: MeshData) {
        let base = self.positions.len() as u32;
        self.positions.extend(other.positions);
        self.normals.extend(other.normals);
        self.uvs.extend(other.uvs);
        self.indices
            .extend(other.indices.into_iter().map(|i| i + base));
    }
}

/// The globe's sphere: `stacks` × `sectors` quads, u = (lon + 180) / 360,
/// v = (90 − lat) / 180 (the land mask's layout), counter-clockwise seen
/// from outside.
pub fn sphere(stacks: u32, sectors: u32) -> MeshData {
    let mut m = MeshData::default();
    for i in 0..=stacks {
        let v = i as f32 / stacks as f32;
        let lat = 90.0 - 180.0 * f64::from(v);
        for j in 0..=sectors {
            let u = j as f32 / sectors as f32;
            m.push(lat, -180.0 + 360.0 * f64::from(u), EARTH_RADIUS_KM, [u, v]);
        }
    }
    let row = sectors + 1;
    for i in 0..stacks {
        for j in 0..sectors {
            let a = i * row + j;
            let b = a + row;
            if i > 0 {
                m.indices.extend([a, b, a + 1]);
            }
            if i + 1 < stacks {
                m.indices.extend([a + 1, b, b + 1]);
            }
        }
    }
    m
}

/// The points between `a` and `b` (lat, lon) along the great circle, so
/// that no piece is longer than `max_km`; `a` included, `b` not.
fn along(a: (f64, f64), b: (f64, f64), max_km: f64) -> Vec<(f64, f64)> {
    let n = (distance_km(a, b) / max_km).ceil().max(1.0) as usize;
    if n == 1 {
        return vec![a];
    }
    let (pa, pb) = (unit(a.0, a.1), unit(b.0, b.1));
    (0..n)
        .map(|k| lat_lon(slerp(pa, pb, k as f64 / n as f64)))
        .collect()
}

/// A line list (pairs of positions) of strips of (lat, lon) points,
/// `lift_km` above the sphere, segments longer than `max_seg_km` split
/// along the great circle; `closed` joins each strip's ends; segments for
/// which `skip` says so are left out (the data's cuts).
pub fn lines<'a, P>(
    strips: impl IntoIterator<Item = &'a [P]>,
    closed: bool,
    lift_km: f64,
    max_seg_km: f64,
    skip: impl Fn(&P, &P) -> bool,
) -> Vec<[f32; 3]>
where
    P: LatLon + 'a,
{
    let r = EARTH_RADIUS_KM + lift_km;
    let mut out = Vec::new();
    for s in strips {
        let n = s.len();
        if n < 2 {
            continue;
        }
        let segs = if closed { n } else { n - 1 };
        for i in 0..segs {
            let (a, b) = (&s[i], &s[(i + 1) % n]);
            if skip(a, b) {
                continue;
            }
            let mut pts = along(a.lat_lon(), b.lat_lon(), max_seg_km);
            pts.push(b.lat_lon());
            for w in pts.windows(2) {
                out.push(scale(unit(w[0].0, w[0].1), r).map(|v| v as f32));
                out.push(scale(unit(w[1].0, w[1].1), r).map(|v| v as f32));
            }
        }
    }
    out
}

/// A point as (lat, lon) degrees (Natural Earth's `[f32; 2]` and the area
/// index's `[f64; 2]`, both lat first).
pub trait LatLon {
    fn lat_lon(&self) -> (f64, f64);
}

impl LatLon for [f32; 2] {
    fn lat_lon(&self) -> (f64, f64) {
        (f64::from(self[0]), f64::from(self[1]))
    }
}

impl LatLon for [f64; 2] {
    fn lat_lon(&self) -> (f64, f64) {
        (self[0], self[1])
    }
}

/// Splits a triangle (lat, lon corners) at the middle of its longest edge
/// until no edge is longer than `max_km` (at most 16 rounds): the long
/// thin triangles of an ear-clipped outline split in a few pieces, not in
/// 4^n.
fn split(t: [(f64, f64); 3], max_km: f64, depth: u32, out: &mut Vec<[(f64, f64); 3]>) {
    let (i, longest) = (0..3)
        .map(|i| (i, distance_km(t[i], t[(i + 1) % 3])))
        .fold((0, 0.0), |a, b| if b.1 > a.1 { b } else { a });
    if longest <= max_km || depth >= 16 {
        out.push(t);
        return;
    }
    let (a, b, c) = (t[i], t[(i + 1) % 3], t[(i + 2) % 3]);
    let m = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    split([a, m, c], max_km, depth + 1, out);
    split([m, b, c], max_km, depth + 1, out);
}

/// The triangles (lat, lon corners) of a polygon with holes: a
/// constrained Delaunay triangulation of its rings (exact predicates; a
/// ring edge that would cross another is left out), the triangles inside
/// the polygon kept. Ear clipping lost up to half of some outlines (the
/// OSM rings touch themselves).
pub fn triangulate(p: &Polygon) -> Vec<[(f64, f64); 3]> {
    use spade::{ConstrainedDelaunayTriangulation, Point2, Triangulation};
    let mut cdt: ConstrainedDelaunayTriangulation<Point2<f64>> =
        ConstrainedDelaunayTriangulation::new();
    for ring in std::iter::once(&p.outer).chain(&p.holes) {
        let handles: Vec<_> = ring
            .iter()
            .filter_map(|q| cdt.insert(Point2::new(q[1], q[0])).ok())
            .collect();
        let n = handles.len();
        for k in 0..n {
            let (a, b) = (handles[k], handles[(k + 1) % n]);
            if a != b && cdt.can_add_constraint(a, b) {
                cdt.add_constraint(a, b);
            }
        }
    }
    cdt.inner_faces()
        .filter_map(|f| {
            let v = f.vertices().map(|h| {
                let q = h.position();
                (q.y, q.x)
            });
            let c = [
                (v[0].0 + v[1].0 + v[2].0) / 3.0,
                (v[0].1 + v[1].1 + v[2].1) / 3.0,
            ];
            p.contains(c).then_some(v)
        })
        .collect()
}

/// Filled polygons (lat, lon rings with holes) `lift_km` above the sphere,
/// no edge longer than `max_edge_km`; uv = (lon, lat) × `uv_per_deg` (the
/// hatching's texture repeats).
pub fn fill(polys: &[Polygon], lift_km: f64, max_edge_km: f64, uv_per_deg: f32) -> MeshData {
    let r = EARTH_RADIUS_KM + lift_km;
    let mut m = MeshData::default();
    for p in polys {
        if p.outer.len() < 3 {
            continue;
        }
        let mut tris = Vec::new();
        for t in triangulate(p) {
            split(t, max_edge_km, 0, &mut tris);
        }
        let mut part = MeshData::default();
        for t in tris {
            for (lat, lon) in t {
                let i = part.push(
                    lat,
                    lon,
                    r,
                    [lon as f32 * uv_per_deg, -(lat as f32) * uv_per_deg],
                );
                part.indices.push(i);
            }
        }
        m.append(part);
    }
    m
}

/// The part of a polygon south of `lat` (Sutherland–Hodgman against one
/// parallel, per ring): the solid share of an area being downloaded
/// grows from its south edge.
pub fn clip_south_of(p: &Polygon, lat: f64) -> Polygon {
    let clip = |ring: &[[f64; 2]]| -> Vec<[f64; 2]> {
        let n = ring.len();
        let mut out = Vec::new();
        for i in 0..n {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            let (ina, inb) = (a[0] <= lat, b[0] <= lat);
            if ina {
                out.push(a);
            }
            if ina != inb {
                let t = (lat - a[0]) / (b[0] - a[0]);
                out.push([lat, a[1] + t * (b[1] - a[1])]);
            }
        }
        out
    };
    Polygon {
        outer: clip(&p.outer),
        holes: p
            .holes
            .iter()
            .map(|h| clip(h))
            .filter(|h| h.len() >= 3)
            .collect(),
    }
}

/// The south and north edge of polygons (degrees).
pub fn lat_range(polys: &[Polygon]) -> Option<(f64, f64)> {
    let mut it = polys.iter().flat_map(|p| p.outer.iter()).map(|q| q[0]);
    let first = it.next()?;
    Some(it.fold((first, first), |(a, b), v| (a.min(v), b.max(v))))
}

/// A built world's tiles as quads (each run of a row cut into pieces of
/// at most `piece` tiles), `lift_km` above the sphere.
pub fn tiles(world: &IndexedWorld, lift_km: f64, piece: i32) -> MeshData {
    tile_runs(world, &world.tiles, lift_km, piece)
}

/// Some tiles of a world as quads (an area's built part, 4.7.4 Q9 (a)).
pub fn tile_runs(world: &IndexedWorld, runs: &TileRuns, lift_km: f64, piece: i32) -> MeshData {
    let proj = world.projection();
    let s = world.tile_size_m;
    let r = EARTH_RADIUS_KM + lift_km;
    let mut m = MeshData::default();
    for &[z, x0, n] in &runs.0 {
        let mut x = x0;
        while x < x0 + n {
            let k = piece.max(1).min(x0 + n - x);
            let corners = [
                [f64::from(x) * s, f64::from(z) * s],
                [f64::from(x + k) * s, f64::from(z) * s],
                [f64::from(x + k) * s, f64::from(z + 1) * s],
                [f64::from(x) * s, f64::from(z + 1) * s],
            ];
            let base = m.positions.len() as u32;
            for c in corners {
                let (lat, lon) = proj.unproject(c);
                m.push(lat, lon, r, [0.0, 0.0]);
            }
            m.indices
                .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
            x += k;
        }
    }
    m
}

/// A band `2 × half_width_km` wide along rings of (lat, lon) points (the
/// selected area's bright border), one quad per piece.
pub fn ribbon(
    rings: &[&[[f64; 2]]],
    half_width_km: f64,
    lift_km: f64,
    max_seg_km: f64,
) -> MeshData {
    let r = EARTH_RADIUS_KM + lift_km;
    let w = half_width_km / EARTH_RADIUS_KM;
    let mut m = MeshData::default();
    for ring in rings {
        let n = ring.len();
        if n < 2 {
            continue;
        }
        let mut pts: Vec<(f64, f64)> = Vec::new();
        for i in 0..n {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            pts.extend(along((a[0], a[1]), (b[0], b[1]), max_seg_km));
        }
        pts.push(pts[0]);
        for q in pts.windows(2) {
            piece(
                &mut m,
                (unit(q[0].0, q[0].1), unit(q[1].0, q[1].1)),
                w,
                0.0,
                r,
            );
        }
    }
    m
}

/// A band `2 × half_width_km` wide along an open line of (lat, lon) points
/// (a chosen route); each piece reaches a little over its ends, so no bend
/// is open.
pub fn band(line: &[[f64; 2]], half_width_km: f64, lift_km: f64) -> MeshData {
    let w = half_width_km / EARTH_RADIUS_KM;
    let mut m = MeshData::default();
    for q in line.windows(2) {
        let ends = (unit(q[0][0], q[0][1]), unit(q[1][0], q[1][1]));
        piece(&mut m, ends, w, w * 0.6, EARTH_RADIUS_KM + lift_km);
    }
    m
}

/// A quad `2 × w` wide (in Earth radii) between two points of the unit
/// sphere, `over` longer at each end, at radius `r`.
fn piece(m: &mut MeshData, (pa, pb): ([f64; 3], [f64; 3]), w: f64, over: f64, r: f64) {
    use super::geo::add;
    let side = normalize(cross(pa, pb));
    if side == [0.0; 3] {
        return;
    }
    let ahead = normalize(cross(side, pa));
    let (pa, pb) = (add(pa, scale(ahead, -over)), add(pb, scale(ahead, over)));
    let base = m.positions.len() as u32;
    for (p, s) in [(pa, w), (pa, -w), (pb, -w), (pb, w)] {
        let v = normalize(add(p, scale(side, s)));
        m.positions.push(scale(v, r).map(|x| x as f32));
        m.normals.push(v.map(|x| x as f32));
        m.uvs.push([0.0, 0.0]);
    }
    m.indices
        .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
}

/// A round dot of `radius_km` at (lat, lon) (an update available).
pub fn dot_at(lat: f64, lon: f64, radius_km: f64, lift_km: f64) -> MeshData {
    let r = EARTH_RADIUS_KM + lift_km;
    let c = unit(lat, lon);
    let east = normalize(cross([0.0, 1.0, 0.0], c));
    let east = if east == [0.0; 3] {
        [1.0, 0.0, 0.0]
    } else {
        east
    };
    let north = cross(c, east);
    let a = radius_km / EARTH_RADIUS_KM;
    let mut m = MeshData::default();
    m.positions.push(scale(c, r).map(|x| x as f32));
    m.normals.push(c.map(|x| x as f32));
    m.uvs.push([0.0, 0.0]);
    const N: u32 = 20;
    for k in 0..N {
        let t = std::f64::consts::TAU * f64::from(k) / f64::from(N);
        let v = normalize(super::geo::add(
            c,
            super::geo::add(scale(east, a * t.cos()), scale(north, a * t.sin())),
        ));
        m.positions.push(scale(v, r).map(|x| x as f32));
        m.normals.push(v.map(|x| x as f32));
        m.uvs.push([0.0, 0.0]);
        m.indices.extend([0, 1 + k, 1 + (k + 1) % N]);
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A route's band: a quad per piece, on the ground of both its ends, as
    /// wide as asked; a point given twice makes none.
    #[test]
    fn a_route_is_a_band_on_the_ground() {
        let line = [[28.1, -16.7], [28.2, -16.7], [28.2, -16.7], [28.2, -16.6]];
        let m = band(&line, 0.05, 0.02);
        assert_eq!((m.positions.len(), m.indices.len()), (8, 12));
        let r = |p: &[f32; 3]| {
            f64::from(p[0])
                .hypot(f64::from(p[1]))
                .hypot(f64::from(p[2]))
        };
        for p in &m.positions {
            assert!((r(p) - EARTH_RADIUS_KM - 0.02).abs() < 0.01, "{p:?}");
        }
        let d = |a: [f32; 3], b: [f32; 3]| {
            (0..3)
                .map(|i| f64::from(a[i] - b[i]).powi(2))
                .sum::<f64>()
                .sqrt()
        };
        assert!((d(m.positions[0], m.positions[1]) - 0.1).abs() < 0.01);
    }

    fn radius(p: [f32; 3]) -> f64 {
        p.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>().sqrt()
    }

    #[test]
    fn sphere_wraps_the_land_mask() {
        let m = sphere(8, 16);
        assert_eq!(m.positions.len(), 9 * 17);
        // The pole caps have one triangle per sector, the rest two.
        assert_eq!(m.indices.len(), 3 * (16 * 2 + 16 * 6 * 2));
        for (p, uv) in m.positions.iter().zip(&m.uvs) {
            assert!((radius(*p) - EARTH_RADIUS_KM).abs() < 0.01);
            let (lat, lon) = lat_lon(p.map(f64::from));
            assert!((f64::from(uv[1]) - (90.0 - lat) / 180.0).abs() < 1e-5);
            if lat.abs() < 89.0 && uv[0] > 0.01 && uv[0] < 0.99 {
                assert!((f64::from(uv[0]) - (lon + 180.0) / 360.0).abs() < 1e-5);
            }
        }
        // Counter-clockwise from outside: each normal points away.
        for t in m.indices.chunks(3) {
            let [a, b, c] = [0, 1, 2].map(|i| m.positions[t[i] as usize].map(f64::from));
            let n = cross(super::super::geo::sub(b, a), super::super::geo::sub(c, a));
            assert!(super::super::geo::dot(n, a) > 0.0);
        }
    }

    #[test]
    fn long_lines_follow_the_great_circle() {
        let strip: Vec<[f64; 2]> = vec![[0.0, 0.0], [0.0, 10.0]];
        let l = lines([strip.as_slice()], false, 1.0, 50.0, |_, _| false);
        // 1,112 km in pieces of ≤ 50 km: 23 segments.
        assert_eq!(l.len(), 2 * 23);
        for p in &l {
            assert!((radius(*p) - EARTH_RADIUS_KM - 1.0).abs() < 1e-3);
        }
        let ring: Vec<[f32; 2]> = vec![[0.0, 0.0], [0.0, 0.1], [0.1, 0.1]];
        assert_eq!(
            lines([ring.as_slice()], true, 0.0, 100.0, |_, _| false).len(),
            6
        );
        let skipped = lines([ring.as_slice()], true, 0.0, 100.0, |a, _| a[1] > 0.05);
        assert_eq!(skipped.len(), 2);
    }

    fn square(lat: f64, lon: f64, d: f64) -> Polygon {
        Polygon {
            outer: vec![
                [lat, lon],
                [lat, lon + d],
                [lat + d, lon + d],
                [lat + d, lon],
            ],
            holes: Vec::new(),
        }
    }

    #[test]
    fn fills_hug_the_sphere() {
        // A 4° square (about 440 km): split until edges ≤ 20 km.
        let m = fill(&[square(46.0, 6.0, 4.0)], 0.5, 20.0, 1.0);
        for t in m.indices.chunks(3) {
            let pts: Vec<(f64, f64)> = t
                .iter()
                .map(|i| lat_lon(m.positions[*i as usize].map(f64::from)))
                .collect();
            for k in 0..3 {
                assert!(distance_km(pts[k], pts[(k + 1) % 3]) <= 20.0 + 1e-6);
            }
        }
        // Its area is the square's (≈ 444 × 4° · cos 48° · 111 km).
        let area: f64 = m
            .indices
            .chunks(3)
            .map(|t| {
                let [a, b, c] = [0, 1, 2].map(|i| m.positions[t[i] as usize].map(f64::from));
                super::super::geo::length(cross(
                    super::super::geo::sub(b, a),
                    super::super::geo::sub(c, a),
                )) / 2.0
            })
            .sum();
        let want = 4.0 * 111.2 * 4.0 * 111.2 * 48.0f64.to_radians().cos();
        assert!((area / want - 1.0).abs() < 0.02, "{area} vs {want}");
        // A hole leaves its area out.
        let mut holed = square(46.0, 6.0, 4.0);
        holed
            .holes
            .push(vec![[47.0, 7.0], [47.0, 8.0], [48.0, 8.0], [48.0, 7.0]]);
        let h = fill(&[holed], 0.5, 1000.0, 1.0);
        let centre = unit(47.5, 7.5);
        for t in h.indices.chunks(3) {
            let c = t
                .iter()
                .fold([0.0; 3], |s, i| super::super::geo::add(s, m_pos(&h, *i)));
            let (lat, lon) = lat_lon(c);
            assert!(
                !(lat > 47.05 && lat < 47.95 && lon > 7.05 && lon < 7.95),
                "a triangle in the hole at {lat} {lon} ({centre:?})"
            );
        }
    }

    fn m_pos(m: &MeshData, i: u32) -> [f64; 3] {
        m.positions[i as usize].map(f64::from)
    }

    #[test]
    fn clipping_keeps_the_south() {
        let p = square(47.0, 7.0, 2.0);
        let half = clip_south_of(&p, 48.0);
        assert!(half.outer.iter().all(|q| q[0] <= 48.0 + 1e-12));
        assert_eq!(lat_range(&[half]), Some((47.0, 48.0)));
        assert!(clip_south_of(&p, 46.0).outer.is_empty());
        assert_eq!(clip_south_of(&p, 50.0).outer.len(), 4);
    }

    /// 4.7.4 Q9 (a): a partly built district's built part is its tiles,
    /// drawn inside the district's box (a tile reaches at most 1 km out).
    #[test]
    fn built_part_of_an_area_is_its_tiles() {
        let index = crate::region_selection::bundled_index().unwrap();
        let a = index
            .areas
            .iter()
            .find(|a| a.name == "Landkreis Lörrach")
            .unwrap();
        assert!(!a.fully_built());
        let b = a.bbox().unwrap();
        let mut quads = 0;
        for t in &a.tiles {
            let w = index.world(&t.world).unwrap();
            let m = tile_runs(w, &t.tiles, 0.5, 1);
            assert_eq!(m.indices.len(), 6 * t.tiles.len());
            quads += t.tiles.len();
            for p in &m.positions {
                let (lat, lon) = lat_lon(p.map(f64::from));
                assert!(
                    lat > b[0] - 0.02
                        && lat < b[2] + 0.02
                        && lon > b[1] - 0.03
                        && lon < b[3] + 0.03
                );
            }
        }
        // About its built 311 km² in 1 km tiles (border tiles whole).
        assert!((300..500).contains(&quads), "{quads}");
    }

    /// Every area of the shipped index fills its whole outline (an
    /// ear-clipping failure left a stripe through Baden-Württemberg).
    #[test]
    fn every_area_fills_its_outline() {
        let index = crate::region_selection::bundled_index().unwrap();
        let ring_area = |r: &[[f64; 2]]| {
            let n = r.len();
            (0..n)
                .map(|i| r[i][1] * r[(i + 1) % n][0] - r[(i + 1) % n][1] * r[i][0])
                .sum::<f64>()
                .abs()
                / 2.0
        };
        let mut bad = Vec::new();
        for a in index
            .areas
            .iter()
            .map(|a| (&a.name, &a.outline))
            .chain(index.ready_made.iter().map(|r| (&r.name, &r.outline)))
        {
            let want: f64 = a
                .1
                .iter()
                .map(|p| ring_area(&p.outer) - p.holes.iter().map(|h| ring_area(h)).sum::<f64>())
                .sum();
            let m = fill(a.1, 0.0, 1e9, 1.0);
            let got: f64 = m
                .indices
                .chunks(3)
                .map(|t| {
                    let q: Vec<(f64, f64)> = t
                        .iter()
                        .map(|i| lat_lon(m.positions[*i as usize].map(f64::from)))
                        .collect();
                    ((q[1].1 - q[0].1) * (q[2].0 - q[0].0) - (q[2].1 - q[0].1) * (q[1].0 - q[0].0))
                        .abs()
                        / 2.0
                })
                .sum();
            if (got / want - 1.0).abs() > 0.01 {
                bad.push(format!("{}: {:.4} of {:.4}", a.0, got, want));
            }
        }
        assert!(bad.is_empty(), "{bad:?}");
    }

    #[test]
    fn ribbon_and_dot() {
        let ring: Vec<[f64; 2]> = vec![[47.0, 7.0], [47.0, 8.0], [48.0, 8.0], [48.0, 7.0]];
        let r = ribbon(&[ring.as_slice()], 1.0, 0.5, 10.0);
        assert_eq!(r.indices.len() % 6, 0);
        assert!(r.indices.len() / 6 >= 4 * 7, "split into ≤ 10 km pieces");
        for p in &r.positions {
            assert!((radius(*p) - EARTH_RADIUS_KM - 0.5).abs() < 1e-3);
        }
        let d = dot_at(48.0, 8.0, 5.0, 0.5);
        assert_eq!(d.indices.len(), 60);
        let far = d
            .positions
            .iter()
            .map(|p| distance_km((48.0, 8.0), lat_lon(p.map(f64::from))))
            .fold(0.0, f64::max);
        assert!((far - 5.0).abs() < 0.05, "{far}");
    }
}
