//! Open seams in the drawn carriageway (spec 4.4 *Road surface without
//! holes*; bug 2026-12-21 in Andorra on the climb to Port d'Envalira:
//! "there are some very thin gaps in the road, i assume this comes from
//! the junction stitched to the road").
//!
//! Two meshes that meet along a line only close for the rasteriser when
//! both use the same vertices there: a vertex of the one lying on an edge
//! of the other (a T-vertex), or corners a fraction of a millimetre apart,
//! leave hairline cracks that come and go with the camera. This module
//! finds them in a tile's road meshes: the carriageway triangles (kind
//! `Surface`) are welded by their exact positions, and every edge only one
//! triangle uses is a boundary edge. A boundary edge with drawn surface on
//! both sides of it (2 cm out, at its height) that no other triangle
//! covers (its middle at least [`STRICT_M`] inside, or the surface just
//! inside the edge) is an **open seam**: an edge that should have been shared. The carriageway's outer
//! edges (shoulders beside them, not `Surface`) and ends never count, nor
//! an edge covered by an overlapping triangle.
//!
//! [`stitch`] closes them where the meshes are put together
//! (`junction_mesh::shaped_meshes`): a junction surface's mouth line is
//! cut every metre (`ocw_world::junction::MOUTH_STEP_M`, the star mesh
//! needs the points) while the strip ending there has only the row's two
//! corners, and the patch's outline is rounded to `f32` offsets from its
//! centre while the strip takes the arm's row – so both seams get the
//! union of their vertices: a boundary vertex a hair from another one
//! takes its position, and a triangle whose boundary edge has another
//! mesh's vertex on it is cut there.

use std::collections::HashMap;

use bevy::math::{Vec2, Vec3, Vec3Swizzles};

use crate::package::MeshArrays;
use crate::road_mesh::{Kind, decode_b};

/// Boundary vertices nearer than this are one (m, and [`STITCH_DY_M`] in
/// height).
pub const SNAP_M: f32 = 0.005;
/// A boundary vertex within this of a boundary edge cuts it (m).
pub const ON_EDGE_M: f32 = 0.005;
/// … within this height of the edge's line (m).
pub const STITCH_DY_M: f32 = 0.05;
/// Probes this far to each side of a boundary edge (m).
const SIDE_M: f32 = 0.02;
/// An edge's middle this far inside another triangle is covered (m).
pub const STRICT_M: f32 = 0.001;
/// Surface within this height of the edge counts (m).
const HEIGHT_TOL_M: f32 = 0.25;
/// Grid cell of the triangle index (m).
const CELL_M: f32 = 2.0;

/// The open seams of a mesh.
#[derive(Debug, Clone, Default)]
pub struct Seams {
    /// Carriageway triangles looked at.
    pub triangles: usize,
    /// Edges used by one triangle only.
    pub boundary: usize,
    /// Of them, open seams: their middles (x, y, z) …
    pub open: Vec<[f32; 3]>,
    /// … their ends …
    pub open_edges: Vec<[[f32; 3]; 2]>,
    /// … and how far the nearest other carriageway triangle is from their
    /// middles (m; 0: the middle lies on its edge, a T-vertex).
    pub gaps: Vec<f32>,
}

/// A position by its bits.
type PosKey = [u32; 3];
/// An edge by its ends' positions (the smaller first).
type EdgeKey = (PosKey, PosKey);

fn key(p: [f32; 3]) -> PosKey {
    // -0.0 and 0.0 are the same place.
    p.map(|c| (c + 0.0).to_bits())
}

/// The carriageway triangles of `m` (kind `Surface`, not degenerate).
pub fn surface_triangles(m: &MeshArrays) -> Vec<[[f32; 3]; 3]> {
    m.indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|t| {
            m.uvs_b
                .get(t[0] as usize)
                .is_some_and(|b| decode_b(b[0]).1 == Kind::Surface as u8)
        })
        .map(|t| t.map(|i| m.positions[i as usize]))
        .filter(|t| {
            let (a, b, c) = (Vec3::from(t[0]), Vec3::from(t[1]), Vec3::from(t[2]));
            (b - a).xz().perp_dot((c - a).xz()).abs() > 1e-8
        })
        .collect()
}

/// Signed distance of `p` inside triangle `t` in the plane (negative:
/// outside), and the triangle's height there.
fn inside(t: &[[f32; 3]; 3], p: Vec2) -> (f32, f32) {
    let v = t.map(Vec3::from);
    let (a, b, c) = (v[0].xz(), v[1].xz(), v[2].xz());
    let d = (b - a).perp_dot(c - a);
    let s = d.signum();
    let side = |u: Vec2, w: Vec2| s * (w - u).perp_dot(p - u) / (w - u).length().max(1e-9);
    let dist = side(a, b).min(side(b, c)).min(side(c, a));
    let w1 = (p - a).perp_dot(c - a) / d;
    let w2 = (b - a).perp_dot(p - a) / d;
    let h = (1.0 - w1 - w2) * v[0].y + w1 * v[1].y + w2 * v[2].y;
    (dist, h)
}

/// The open seams among the carriageway triangles `tris` (see the module).
pub fn open_seams(tris: &[[[f32; 3]; 3]]) -> Seams {
    let mut edges: HashMap<EdgeKey, (u32, usize)> = HashMap::new();
    let mut cells: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
    let cell = |x: f32| (x / CELL_M).floor() as i32;
    for (ti, t) in tris.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (key(t[k]), key(t[(k + 1) % 3]));
            let e = if a <= b { (a, b) } else { (b, a) };
            edges.entry(e).or_insert((0, ti)).0 += 1;
        }
        let (lo, hi) = t.iter().fold(
            (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN)),
            |(lo, hi), q| {
                let q = Vec3::from(*q).xz();
                (lo.min(q), hi.max(q))
            },
        );
        for x in cell(lo.x)..=cell(hi.x) {
            for z in cell(lo.y)..=cell(hi.y) {
                cells.entry((x, z)).or_default().push(ti as u32);
            }
        }
    }
    let near = |p: Vec2| {
        cells
            .get(&(cell(p.x), cell(p.y)))
            .map_or(&[][..], Vec::as_slice)
    };
    let mut out = Seams {
        triangles: tris.len(),
        ..Seams::default()
    };
    let mut found: Vec<([f32; 3], [[f32; 3]; 2], f32)> = Vec::new();
    for ((a, b), (n, own)) in &edges {
        if *n != 1 {
            continue;
        }
        out.boundary += 1;
        let (pa, pb) = (
            Vec3::from(a.map(f32::from_bits)),
            Vec3::from(b.map(f32::from_bits)),
        );
        let d = (pb - pa).xz();
        if d.length() < 1e-3 {
            continue;
        }
        let m = (pa + pb) / 2.0;
        let nrm = d.perp().normalize();
        let covered_at = |p: Vec2, min: f32, skip: Option<usize>| {
            near(p).iter().any(|&ti| {
                if Some(ti as usize) == skip {
                    return false;
                }
                let (dist, h) = inside(&tris[ti as usize], p);
                dist >= min && (h - m.y).abs() < HEIGHT_TOL_M
            })
        };
        let both = [1.0f32, -1.0]
            .iter()
            .all(|s| covered_at(m.xz() + nrm * SIDE_M * s, -1e-5, None));
        // Covered: the edge's middle well inside another triangle, or the
        // surface just inside the edge drawn by another triangle too (an
        // overlap whose edge runs along an inner edge of the other mesh).
        let c = tris[*own]
            .iter()
            .fold(Vec2::ZERO, |a, q| a + Vec3::from(*q).xz() / 3.0);
        let inward = nrm * (c - m.xz()).dot(nrm).signum();
        let covered = covered_at(m.xz(), STRICT_M, Some(*own))
            || covered_at(m.xz() + inward * 2.0 * STRICT_M, -1e-6, Some(*own));
        if both && !covered {
            let gap = near(m.xz())
                .iter()
                .filter(|&&ti| ti as usize != *own)
                .map(|&ti| inside(&tris[ti as usize], m.xz()))
                .filter(|(_, h)| (h - m.y).abs() < HEIGHT_TOL_M)
                .map(|(dist, _)| (-dist).max(0.0))
                .fold(SIDE_M, f32::min);
            found.push((m.to_array(), [pa.to_array(), pb.to_array()], gap));
        }
    }
    found.sort_by(|p, q| p.0[0].total_cmp(&q.0[0]).then(p.0[2].total_cmp(&q.0[2])));
    for (m, e, g) in found {
        out.open.push(m);
        out.open_edges.push(e);
        out.gaps.push(g);
    }
    out
}

/// What [`stitch`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stitched {
    /// Distinct positions moved onto a neighbour's.
    pub snapped: usize,
    /// Triangles cut at vertices of the meshes beside them.
    pub cut: usize,
}

/// The carriageway triangles' boundary edges: (index of the triangle's
/// first index in `m.indices`, the edge 0–2), by their positions.
///
/// The edges are sorted by a hash of their ends and only those with the
/// same hash compared: 48 bytes a triangle, where a map by the ends took up
/// to 200 – the most a town's tile held at once (spec 10G *Where a phone's
/// memory goes*).
fn boundary_edges(m: &MeshArrays, surface: &[usize]) -> Vec<(usize, usize)> {
    let ends = |i: u32| -> EdgeKey {
        let (t, k) = (surface[i as usize / 3], i as usize % 3);
        let a = key(m.positions[m.indices[t + k] as usize]);
        let b = key(m.positions[m.indices[t + (k + 1) % 3] as usize]);
        if a <= b { (a, b) } else { (b, a) }
    };
    let mut edges: Vec<(u64, u32)> = (0..3 * surface.len() as u32)
        .map(|i| (edge_hash(&ends(i)), i))
        .collect();
    edges.sort_unstable();
    let mut out: Vec<(usize, usize)> = edges
        .chunk_by(|a, b| a.0 == b.0)
        .flat_map(|same| {
            same.iter().filter(move |a| {
                same.len() == 1 || {
                    let e = ends(a.1);
                    same.iter().filter(|b| ends(b.1) == e).count() == 1
                }
            })
        })
        .map(|&(_, i)| (surface[i as usize / 3], i as usize % 3))
        .collect();
    out.sort_unstable();
    out
}

/// A hash of an edge's ends.
fn edge_hash(e: &EdgeKey) -> u64 {
    e.0.iter().chain(&e.1).fold(0u64, |h, &c| {
        let h = (h ^ u64::from(c)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        h ^ (h >> 32)
    })
}

/// Closes the open seams of the carriageway in `m` (see the module): the
/// boundary vertices of the `Surface` triangles a hair apart get one
/// position (every vertex there moves, the verges' too), then each such
/// triangle with another boundary vertex on one of its boundary edges is
/// cut there (the new vertices interpolate the triangle's attributes).
/// Nothing moves farther than [`SNAP_M`]; the drawn area stays the same.
/// Repeated (at most three rounds) while a round still finds something: a
/// cut can bring two vertices a hair apart onto one boundary.
pub fn stitch(m: &mut MeshArrays) -> Stitched {
    let mut done = Stitched::default();
    for _ in 0..3 {
        let s = stitch_once(m);
        if s == Stitched::default() {
            break;
        }
        done.snapped += s.snapped;
        done.cut += s.cut;
    }
    done
}

fn stitch_once(m: &mut MeshArrays) -> Stitched {
    let mut done = Stitched::default();
    let n = m.positions.len();
    if m.normals.len() != n || m.colors.len() != n || m.uvs.len() != n || m.uvs_b.len() != n {
        return done;
    }
    let surface: Vec<usize> = (0..m.indices.len() / 3)
        .map(|t| 3 * t)
        .filter(|&t| {
            let i = m.indices[t] as usize;
            decode_b(m.uvs_b[i][0]).1 == Kind::Surface as u8 && {
                let p = [0, 1, 2].map(|k| Vec3::from(m.positions[m.indices[t + k] as usize]));
                (p[1] - p[0]).xz().perp_dot((p[2] - p[0]).xz()).abs() > 1e-8
            }
        })
        .collect();
    if surface.is_empty() {
        return done;
    }
    // 1. One position for boundary vertices a hair apart.
    let edges = boundary_edges(m, &surface);
    let mut verts: Vec<[u32; 3]> = edges
        .iter()
        .flat_map(|&(t, k)| [k, (k + 1) % 3].map(|j| key(m.positions[m.indices[t + j] as usize])))
        .collect();
    verts.sort_unstable();
    verts.dedup();
    let pos = |k: &[u32; 3]| Vec3::from(k.map(f32::from_bits));
    let snap_cell = |p: Vec3| ((p.x / 0.01).floor() as i32, (p.z / 0.01).floor() as i32);
    let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (i, k) in verts.iter().enumerate() {
        grid.entry(snap_cell(pos(k))).or_default().push(i);
    }
    // Union-find; the smallest key of a group is its position.
    let mut parent: Vec<usize> = (0..verts.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for (i, k) in verts.iter().enumerate() {
        let p = pos(k);
        let (cx, cz) = snap_cell(p);
        for dx in -1..=1 {
            for dz in -1..=1 {
                for &j in grid.get(&(cx + dx, cz + dz)).map_or(&[][..], Vec::as_slice) {
                    if j <= i {
                        continue;
                    }
                    let q = pos(&verts[j]);
                    if (q - p).xz().length() < SNAP_M && (q.y - p.y).abs() < STITCH_DY_M {
                        let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                        if a != b {
                            parent[a.max(b)] = a.min(b);
                        }
                    }
                }
            }
        }
    }
    let mut moved: HashMap<[u32; 3], [f32; 3]> = HashMap::new();
    for i in 0..verts.len() {
        let r = root(&mut parent, i);
        if r != i {
            moved.insert(verts[i], verts[r].map(f32::from_bits));
        }
    }
    if !moved.is_empty() {
        done.snapped = moved.len();
        for p in &mut m.positions {
            if let Some(q) = moved.get(&key(*p)) {
                *p = *q;
            }
        }
    }
    // 2. Each boundary edge cut at the boundary vertices on it.
    let edges = if moved.is_empty() {
        edges
    } else {
        boundary_edges(m, &surface)
    };
    let mut verts: Vec<[u32; 3]> = edges
        .iter()
        .flat_map(|&(t, k)| [k, (k + 1) % 3].map(|j| key(m.positions[m.indices[t + j] as usize])))
        .collect();
    verts.sort_unstable();
    verts.dedup();
    let cell = |x: f32| (x / 1.0).floor() as i32;
    let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (i, k) in verts.iter().enumerate() {
        let p = pos(k);
        grid.entry((cell(p.x), cell(p.z))).or_default().push(i);
    }
    // Per triangle (its first index) and edge: the cuts (t along, key).
    let mut cuts: HashMap<usize, [Vec<(f32, PosKey)>; 3]> = HashMap::new();
    for &(t, k) in &edges {
        let (ka, kb) = (
            key(m.positions[m.indices[t + k] as usize]),
            key(m.positions[m.indices[t + (k + 1) % 3] as usize]),
        );
        let (a, b) = (pos(&ka), pos(&kb));
        let d = (b - a).xz();
        let l2 = d.length_squared();
        if l2 < (2.0 * SNAP_M).powi(2) {
            continue;
        }
        let (lo, hi) = (a.xz().min(b.xz()), a.xz().max(b.xz()));
        let mut on: Vec<(f32, [u32; 3])> = Vec::new();
        for x in cell(lo.x - ON_EDGE_M)..=cell(hi.x + ON_EDGE_M) {
            for z in cell(lo.y - ON_EDGE_M)..=cell(hi.y + ON_EDGE_M) {
                for &j in grid.get(&(x, z)).map_or(&[][..], Vec::as_slice) {
                    let kv = verts[j];
                    if kv == ka || kv == kb {
                        continue;
                    }
                    let v = pos(&kv);
                    let s = (v - a).xz().dot(d) / l2;
                    let along = s * l2.sqrt();
                    if along < SNAP_M || along > l2.sqrt() - SNAP_M {
                        continue;
                    }
                    let foot = a + (b - a) * s;
                    if (v - foot).xz().length() < ON_EDGE_M && (v.y - foot.y).abs() < STITCH_DY_M {
                        on.push((s, kv));
                    }
                }
            }
        }
        if on.is_empty() {
            continue;
        }
        on.sort_by(|x, y| x.0.total_cmp(&y.0));
        on.dedup_by(|x, y| x.1 == y.1);
        cuts.entry(t).or_default()[k] = on;
    }
    let mut tris: Vec<usize> = cuts.keys().copied().collect();
    tris.sort_unstable();
    for t in tris {
        let c = &cuts[&t];
        let corner = [0, 1, 2].map(|k| m.indices[t + k]);
        // A new vertex at `p` with the attributes of `w` · the corners.
        let add = |m: &mut MeshArrays, p: [f32; 3], w: [f32; 3]| -> u32 {
            let mix4 = |a: &[[f32; 4]]| -> [f32; 4] {
                std::array::from_fn(|i| (0..3).map(|k| w[k] * a[corner[k] as usize][i]).sum())
            };
            let mix3 = |a: &[[f32; 3]]| -> [f32; 3] {
                std::array::from_fn(|i| (0..3).map(|k| w[k] * a[corner[k] as usize][i]).sum())
            };
            let mix2 = |a: &[[f32; 2]]| -> [f32; 2] {
                std::array::from_fn(|i| (0..3).map(|k| w[k] * a[corner[k] as usize][i]).sum())
            };
            let (nrm, col, uv, uvb) = (
                mix3(&m.normals),
                mix4(&m.colors),
                mix2(&m.uvs),
                mix2(&m.uvs_b),
            );
            m.positions.push(p);
            m.normals.push(nrm);
            m.colors.push(col);
            m.uvs.push(uv);
            m.uvs_b.push(uvb);
            (m.positions.len() - 1) as u32
        };
        // The polygon round the triangle: each corner, then the cuts on
        // its edge to the next.
        let mut ring: Vec<u32> = Vec::new();
        for k in 0..3 {
            ring.push(corner[k]);
            for &(s, kv) in &c[k] {
                let mut w = [0.0f32; 3];
                w[k] = 1.0 - s;
                w[(k + 1) % 3] = s;
                ring.push(add(m, kv.map(f32::from_bits), w));
            }
        }
        let cut_edges = c.iter().filter(|e| !e.is_empty()).count();
        let mut out: Vec<[u32; 3]> = Vec::new();
        if cut_edges == 1 {
            // A fan from the corner across the cut edge.
            let k = (0..3).find(|&k| !c[k].is_empty()).expect("one cut edge");
            let apex = corner[(k + 2) % 3];
            let start = ring.iter().position(|&i| i == corner[k]).expect("corner");
            let row: Vec<u32> = (0..c[k].len() + 2)
                .map(|j| ring[(start + j) % ring.len()])
                .collect();
            for w in row.windows(2) {
                out.push([w[0], w[1], apex]);
            }
        } else {
            // A fan from the middle round the whole polygon.
            let p = [0, 1, 2].map(|k| Vec3::from(m.positions[corner[k] as usize]));
            let mid = ((p[0] + p[1] + p[2]) / 3.0).to_array();
            let apex = add(m, mid, [1.0 / 3.0; 3]);
            for i in 0..ring.len() {
                out.push([ring[i], ring[(i + 1) % ring.len()], apex]);
            }
        }
        // The first piece in the triangle's place, the others after.
        m.indices[t..t + 3].copy_from_slice(&out[0]);
        for q in &out[1..] {
            m.indices.extend_from_slice(q);
        }
        done.cut += 1;
    }
    done
}

/// A tile's open seams, and how many of them lie at a junction surface
/// (within half a metre of a patch's box).
#[derive(Debug, Clone)]
pub struct TileSeams {
    pub key: ocw_world::TileKey,
    pub seams: Seams,
    pub at_junctions: usize,
}

/// The open seams of a package's tiles (all, or `tiles`), meshed as both
/// apps draw them (`package::tile_road_meshes` with the package's junction
/// surfaces).
pub fn package_seams(
    pkg: &ocw_world::WorldPackage,
    tiles: Option<&std::collections::BTreeSet<ocw_world::TileKey>>,
) -> Vec<TileSeams> {
    let junctions = crate::junction_mesh::PackageJunctions::new(pkg);
    let mut keys: Vec<ocw_world::TileKey> = pkg
        .tiles
        .keys()
        .filter(|k| tiles.is_none_or(|t| t.contains(k)))
        .copied()
        .collect();
    keys.sort_by_key(|k| (k.z, k.x));
    let one = |k: &ocw_world::TileKey| -> TileSeams {
        let tile = &pkg.tiles[k];
        let near = crate::bridges::bridges_near(pkg, *k);
        let m = crate::package::tile_road_meshes(pkg, tile, &near, None, junctions.as_ref());
        let seams = open_seams(&surface_triangles(&m.roads));
        let boxes: Vec<([f64; 2], [f64; 2])> = match (junctions.as_ref(), pkg.graph.as_ref()) {
            (Some(pj), Some(g)) => crate::junction_mesh::patches_near(g, pj, *k)
                .iter()
                .map(|p| (p.min, p.max))
                .collect(),
            _ => Vec::new(),
        };
        let at_junctions = seams
            .open
            .iter()
            .filter(|q| {
                let (x, z) = (f64::from(q[0]), f64::from(q[2]));
                boxes.iter().any(|(lo, hi)| {
                    x >= lo[0] - 0.5 && x <= hi[0] + 0.5 && z >= lo[1] - 0.5 && z <= hi[1] + 0.5
                })
            })
            .count();
        TileSeams {
            key: *k,
            seams,
            at_junctions,
        }
    };
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    let chunk = keys.len().div_ceil(workers.max(1)).max(1);
    std::thread::scope(|s| {
        let hs: Vec<_> = keys
            .chunks(chunk)
            .map(|c| s.spawn(move || c.iter().map(one).collect::<Vec<_>>()))
            .collect();
        hs.into_iter()
            .flat_map(|h| h.join().expect("seam worker"))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(x0: f32, x1: f32, z0: f32, z1: f32) -> [[[f32; 3]; 3]; 2] {
        [
            [[x0, 0.0, z0], [x1, 0.0, z0], [x1, 0.0, z1]],
            [[x0, 0.0, z0], [x1, 0.0, z1], [x0, 0.0, z1]],
        ]
    }

    /// The boundary of a sheet of triangles is its rim, each edge once –
    /// also with one triangle lying double and -0.0 beside 0.0.
    #[test]
    fn the_boundary_edges_are_those_of_one_triangle() {
        let mut m = MeshArrays::default();
        let n = 12u32;
        for z in 0..=n {
            for x in 0..=n {
                let zero = if x % 2 == 0 { -0.0 } else { 0.0 };
                m.positions.push([x as f32, zero, z as f32]);
            }
        }
        let at = |x: u32, z: u32| z * (n + 1) + x;
        for z in 0..n {
            for x in 0..n {
                m.indices.extend([at(x, z), at(x, z + 1), at(x + 1, z)]);
                m.indices
                    .extend([at(x + 1, z), at(x, z + 1), at(x + 1, z + 1)]);
            }
        }
        let all = |m: &MeshArrays| (0..m.indices.len()).step_by(3).collect::<Vec<_>>();
        let rim = boundary_edges(&m, &all(&m));
        assert_eq!(rim.len(), 4 * n as usize);
        assert!(rim.is_sorted());
        for &(t, k) in &rim {
            let p = [k, (k + 1) % 3].map(|j| m.positions[m.indices[t + j] as usize]);
            let on = |c: usize| p[0][c] == p[1][c] && (p[0][c] == 0.0 || p[0][c] == n as f32);
            assert!(on(0) || on(2), "{p:?}");
        }
        // The first triangle twice: its edges on the rim are no boundary.
        let first: [u32; 3] = m.indices[..3].try_into().unwrap();
        m.indices.extend(first);
        assert_eq!(boundary_edges(&m, &all(&m)).len(), 4 * n as usize - 2);
    }

    #[test]
    fn shared_edges_are_closed_and_a_t_vertex_or_a_gap_is_open() {
        // Two quads sharing an edge: closed.
        let mut t: Vec<_> = quad(0.0, 1.0, 0.0, 1.0).into();
        t.extend(quad(1.0, 2.0, 0.0, 1.0));
        assert!(open_seams(&t).open.is_empty());
        // The right one split in two along z: a T-vertex at (1, 0.5).
        let mut t: Vec<_> = quad(0.0, 1.0, 0.0, 1.0).into();
        t.extend(quad(1.0, 2.0, 0.0, 0.5));
        t.extend(quad(1.0, 2.0, 0.5, 1.0));
        assert!(!open_seams(&t).open.is_empty());
        // 0.1 mm apart.
        let mut t: Vec<_> = quad(0.0, 1.0, 0.0, 1.0).into();
        t.extend(quad(1.0001, 2.0, 0.0, 1.0));
        assert!(!open_seams(&t).open.is_empty());
        // Overlapping by 3 cm: covered.
        let mut t: Vec<_> = quad(0.0, 1.03, 0.0, 1.0).into();
        t.extend(quad(1.0, 2.0, 0.0, 1.0));
        assert!(open_seams(&t).open.is_empty());
    }

    fn mesh(tris: &[[[f32; 3]; 3]]) -> MeshArrays {
        let mut m = MeshArrays::default();
        let b = crate::road_mesh::code_b(0, Kind::Surface, 0);
        for t in tris {
            for p in t {
                m.positions.push(*p);
                m.normals.push([0.0, 1.0, 0.0]);
                m.colors.push([1.0; 4]);
                m.uvs.push([p[0], p[2]]);
                m.uvs_b.push([b, 0.0]);
                m.indices.push((m.positions.len() - 1) as u32);
            }
        }
        m
    }

    fn area(m: &MeshArrays) -> f32 {
        surface_triangles(m)
            .iter()
            .map(|t| {
                let (a, b, c) = (Vec3::from(t[0]), Vec3::from(t[1]), Vec3::from(t[2]));
                (b - a).xz().perp_dot((c - a).xz()).abs() / 2.0
            })
            .sum()
    }

    #[test]
    fn stitching_closes_t_vertices_and_hairline_offsets() {
        // A mouth cut every metre beside a strip end with two corners, the
        // strip's corner 0.4 mm off.
        let mut t: Vec<[[f32; 3]; 3]> = Vec::new();
        for i in 0..4 {
            let (z0, z1) = (i as f32, i as f32 + 1.0);
            t.push([[0.0, 0.0, z0], [1.0, 0.0, z0], [0.0, 0.0, z1]]);
            t.push([[1.0, 0.0, z0], [1.0, 0.0, z1], [0.0, 0.0, z1]]);
        }
        t.extend(quad(1.0, 3.0, 0.0, 4.0004));
        let mut m = mesh(&t);
        let before = area(&m);
        assert!(!open_seams(&surface_triangles(&m)).open.is_empty());
        let s = stitch(&mut m);
        assert!(s.snapped >= 1 && s.cut >= 1, "{s:?}");
        assert!(open_seams(&surface_triangles(&m)).open.is_empty());
        assert!((area(&m) - before).abs() < 0.01);
        // All triangles still face the same way (up, as built).
        for t in surface_triangles(&m) {
            let (a, b, c) = (Vec3::from(t[0]), Vec3::from(t[1]), Vec3::from(t[2]));
            assert!((b - a).xz().perp_dot((c - a).xz()) > 0.0, "{t:?}");
        }
        // A second pass has nothing left to do.
        assert_eq!(stitch(&mut m), Stitched::default());
    }
}
