//! Lays the narrow streams on the drawn ground. Their points lie further
//! apart than the ground's grid, so on a slope the ground came up through
//! the straight faces between them and the stream looked broken into
//! dashes. Cut along the faces of the ground, no piece crosses a fold.

use bevy::math::{DVec2, Vec2};
use bevy::platform::collections::HashMap;

use super::RIBBON_LIFT_M;
use crate::package::MeshArrays;

/// The ground's grid: cells of `spacing` metres from `origin`, split along
/// (i + 1, k) – (i, k + 1) (`WorldPackage::surface_height`).
#[derive(Clone, Copy)]
pub(super) struct Grid {
    pub origin: [f64; 2],
    pub spacing: f64,
    pub cells: f64,
}

/// A corner of a piece: its place in cells, the stored level, the height
/// of the straight face there and `uv`.
#[derive(Clone, Copy, Default)]
struct Corner {
    at: DVec2,
    level: f64,
    straight: f64,
    uv: [f32; 2],
    flow: [f32; 2],
    // 0 at the mouth of a tributary, 1 upstream and on the receiving stream.
    cover: f32,
    // One plus the row number, or zero away from a fitted end.
    join: u32,
    // Bit i marks the original edge from corner i to (i + 1) % 3.
    sides: u8,
}

impl Corner {
    fn lerp(self, o: Self, t: f64) -> Self {
        let mix = |a: f32, b: f32| (f64::from(a) + f64::from(b - a) * t) as f32;
        Self {
            at: self.at.lerp(o.at, t),
            level: self.level + (o.level - self.level) * t,
            straight: self.straight + (o.straight - self.straight) * t,
            uv: [mix(self.uv[0], o.uv[0]), mix(self.uv[1], o.uv[1])],
            flow: [mix(self.flow[0], o.flow[0]), mix(self.flow[1], o.flow[1])],
            cover: mix(self.cover, o.cover),
            join: if self.join == o.join { self.join } else { 0 },
            sides: self.sides & o.sides,
        }
    }
}

/// A convex piece. Each line adds at most one corner, and a piece is
/// bounded by the triangle and by two lines of each family.
#[derive(Clone, Copy, Default)]
struct Piece {
    corners: [Corner; 12],
    len: usize,
}

impl Piece {
    fn push(&mut self, c: Corner) {
        self.corners[self.len] = c;
        self.len += 1;
    }

    fn corners(&self) -> &[Corner] {
        &self.corners[..self.len]
    }
}

/// Closer to a line than this (in cells) a corner lies on it.
const ON_LINE: f64 = 1e-6;

/// Cuts the pieces along the lines `n · at = whole number` into `out`.
fn cut(pieces: &[Piece], n: DVec2, out: &mut Vec<Piece>) {
    out.clear();
    for &piece in pieces {
        let mut piece = piece;
        let (lo, hi) = piece
            .corners()
            .iter()
            .fold((f64::MAX, f64::MIN), |(lo, hi), c| {
                let d = c.at.dot(n);
                (lo.min(d), hi.max(d))
            });
        let mut line = (lo + ON_LINE).floor() + 1.0;
        while line < hi - ON_LINE {
            let (mut low, mut high) = (Piece::default(), Piece::default());
            let corners = piece.corners();
            for (j, &a) in corners.iter().enumerate() {
                let b = corners[(j + 1) % corners.len()];
                let (da, db) = (a.at.dot(n) - line, b.at.dot(n) - line);
                if da <= ON_LINE {
                    low.push(a);
                }
                if da >= -ON_LINE {
                    high.push(a);
                }
                if da.abs() > ON_LINE && db.abs() > ON_LINE && (da < 0.0) != (db < 0.0) {
                    let c = a.lerp(b, da / (da - db));
                    low.push(c);
                    high.push(c);
                }
            }
            out.push(low);
            piece = high;
            line += 1.0;
        }
        out.push(piece);
    }
}

/// A straight face this far above the ground everywhere (m) stays whole:
/// most do on gentle ground, and each cut costs memory on a phone.
const FITS_M: std::ops::RangeInclusive<f64> = 0.03..=0.15;

/// `streams` with its stored levels as heights, laid [`RIBBON_LIFT_M`]
/// above the ground, or at its level where that is higher. A face that
/// does not fit the ground is cut along the ground's own faces.
pub(super) fn drape(
    streams: &MeshArrays,
    grid: Grid,
    ground: &dyn Fn(f64, f64) -> Option<f64>,
    joins: &[super::Join],
    borders: &[u32],
) -> MeshArrays {
    let mut m = MeshArrays::default();
    // Neighbouring pieces share their corners, so that what lowers one
    // under a road (`under_roads`) opens no gap.
    let mut known = HashMap::<[i32; 5], u32>::default();
    let lift = f64::from(RIBBON_LIFT_M);
    let place = |at: DVec2| at * grid.spacing + DVec2::from(grid.origin);
    let height = |c: &Corner| {
        let p = place(c.at);
        ground(p.x, p.y)
    };
    let (mut pieces, mut next) = (Vec::new(), Vec::new());
    let mut heights = Vec::new();
    let mut seams = Seams::default();
    for t in streams.indices.as_chunks::<3>().0 {
        let mut whole = Piece::default();
        for (corner, &i) in t.iter().enumerate() {
            let [x, level, z] = streams.positions[i as usize].map(f64::from);
            let mut c = Corner {
                at: (DVec2::new(x, z) - DVec2::from(grid.origin)) / grid.spacing,
                level,
                sides: [0b101, 0b011, 0b110][corner],
                straight: level,
                uv: streams.uvs[i as usize],
                cover: streams.colors.get(i as usize).map_or(1., |c| c[3]),
                flow: streams.uvs_b.get(i as usize).copied().unwrap_or_default(),
                join: if joins.binary_search_by_key(&(i / 3), |j| j.row).is_ok() {
                    i / 3 + 1
                } else {
                    0
                },
            };
            c.straight = height(&c).map_or(level, |g| level.max(g + lift));
            whole.push(c);
        }
        pieces.clear();
        pieces.push(whole);
        for n in [DVec2::X, DVec2::Y, DVec2::ONE] {
            cut(&pieces, n, &mut next);
            std::mem::swap(&mut pieces, &mut next);
        }
        // A part across a tile border must follow the neighbouring
        // grid, even when that grid arrives after this mesh is made.
        let span = t[0].min(t[1]).min(t[2]) / 3;
        let mut fits = borders.binary_search(&span).is_err()
            && whole.corners().iter().all(|c| {
                c.at.min_element() >= -ON_LINE && c.at.max_element() <= grid.cells + ON_LINE
            });
        heights.clear();
        for c in pieces.iter().flat_map(|p| p.corners()) {
            let g = height(c);
            fits &= g.is_none_or(|g| FITS_M.contains(&(c.straight - g)));
            // The bed shares the straight bank-to-centre edges. A new
            // point *on* one must stay on that edge even if a fold of
            // the old terrain passes through it. All other cuts drape.
            heights.push(if c.join != 0 {
                c.straight
            } else {
                g.map_or(c.level, |g| c.level.max(g + lift))
            });
        }
        let simplified = fits && pieces.len() > 1;
        if fits {
            heights.clear();
            heights.extend(whole.corners().iter().map(|c| c.straight));
            pieces.clear();
            pieces.push(whole);
        }
        let mut heights = heights.iter();
        for piece in &pieces {
            let mut ids = [0; 12];
            for ((id, c), &y) in ids.iter_mut().zip(piece.corners()).zip(&mut heights) {
                let key = [
                    c.at.x * 4096.0,
                    c.at.y * 4096.0,
                    f64::from(c.uv[0]) * 1000.0,
                    c.level * 100.0,
                    // Two streams can share a sample at a confluence.
                    // Keep the continuing water opaque at the same spot.
                    f64::from(c.cover) * 255.0,
                ]
                .map(|v| v.round() as i32);
                *id = *known.entry(key).or_insert_with(|| {
                    let p = place(c.at);
                    m.positions.push([p.x as f32, y as f32, p.y as f32]);
                    m.normals.push([0.0, 1.0, 0.0]);
                    m.colors.push([1.0, 1.0, 1.0, c.cover]);
                    m.uvs.push(c.uv);
                    if c.flow != [0.; 2] || !m.uvs_b.is_empty() {
                        m.uvs_b.resize(m.positions.len() - 1, [0.; 2]);
                        m.uvs_b.push(c.flow);
                    }
                    let id = m.positions.len() as u32 - 1;
                    if c.sides.is_power_of_two() {
                        let i = c.sides.trailing_zeros() as usize;
                        seams
                            .cuts
                            .entry(side(t, i))
                            .or_default()
                            .push((id, c.straight as f32));
                    }
                    id
                });
            }
            if simplified {
                seams.kept.push((*t, [ids[0], ids[1], ids[2]]));
            } else {
                for w in ids[1..piece.len].windows(2) {
                    face(&mut m, [ids[0], w[0], w[1]]);
                }
            }
        }
    }
    seams.finish(&mut m);
    m
}

fn face(m: &mut MeshArrays, t: [u32; 3]) {
    let [a, b, c] = t.map(|i| m.positions[i as usize]);
    let up = (b[2] - a[2]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[2] - a[2]);
    // Slivers left where a corner lies next to a line.
    if up > 1e-5 {
        m.indices.extend(t);
    }
}

fn side(t: &[u32; 3], i: usize) -> [u32; 2] {
    let (a, b) = (t[i], t[(i + 1) % 3]);
    [a.min(b), a.max(b)]
}

/// Where one triangle fits and its neighbour bends, keep the same
/// vertices along their shared edge. Otherwise a road lowering one of
/// those vertices can open a visible wedge in the middle of a stream.
/// Keep the interiors of the simple triangles free of grid cuts.
#[derive(Default)]
struct Seams {
    cuts: HashMap<[u32; 2], Vec<(u32, f32)>>,
    kept: Vec<([u32; 3], [u32; 3])>,
}

impl Seams {
    fn finish(mut self, m: &mut MeshArrays) {
        let mut faces = Vec::new();
        for (raw, ends) in self.kept {
            faces.push(ends);
            for i in 0..3 {
                let Some(mut cuts) = self.cuts.remove(&side(&raw, i)) else {
                    continue;
                };
                let (a, b) = (ends[i], ends[(i + 1) % 3]);
                if a == b {
                    continue;
                }
                // A previous side may already have split this face.
                // Exactly one of the resulting pieces still has a-b.
                let Some(k) = faces.iter().position(|f| f.contains(&a) && f.contains(&b)) else {
                    continue;
                };
                let Some(c) = faces[k].into_iter().find(|&v| v != a && v != b) else {
                    continue;
                };
                faces.swap_remove(k);
                let pos = |v: u32| {
                    let [x, _, z] = m.positions[v as usize];
                    Vec2::new(x, z)
                };
                let start = pos(a);
                let dir = pos(b) - start;
                let along = |v| (pos(v) - start).dot(dir);
                cuts.sort_unstable_by(|u, v| along(u.0).total_cmp(&along(v.0)));
                let mut prev = a;
                for (v, y) in cuts {
                    // The straight edge passed the clearance test at
                    // this cut. Keep it straight until road fitting.
                    m.positions[v as usize][1] = y;
                    faces.push([prev, v, c]);
                    prev = v;
                }
                faces.push([prev, b, c]);
            }
            for t in faces.drain(..) {
                face(m, t);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ground like a tile's: heights at the grid's corners, two faces a cell.
    fn faceted(h: impl Fn(f64, f64) -> f64) -> impl Fn(f64, f64) -> Option<f64> {
        move |x, z| {
            let (u, v) = (x / 5.0, z / 5.0);
            let (i, k) = (u.floor(), v.floor());
            let (s, t) = (u - i, v - k);
            let at = |i: f64, k: f64| h(i * 5.0, k * 5.0);
            Some(if s + t <= 1.0 {
                at(i, k) + s * (at(i + 1., k) - at(i, k)) + t * (at(i, k + 1.) - at(i, k))
            } else {
                let far = at(i + 1., k + 1.);
                far + (1. - s) * (at(i, k + 1.) - far) + (1. - t) * (at(i + 1., k) - far)
            })
        }
    }

    fn strip(x: [f32; 2]) -> MeshArrays {
        MeshArrays {
            positions: vec![
                [x[0], 0., 21.3],
                [x[0], 0., 23.3],
                [x[1], 0., 26.3],
                [x[1], 0., 24.3],
            ],
            uvs: vec![[0., 1.], [0.35, 1.], [0.35, 1.], [0., 1.]],
            indices: vec![0, 1, 2, 0, 2, 3],
            ..Default::default()
        }
    }

    #[test]
    fn no_ground_comes_up_through_a_stream_on_a_rough_slope() {
        let ground = faceted(|x, z| 100. + 0.8 * x + 3. * (x * 0.9).sin() + 2. * (z * 1.3).cos());
        let grid = Grid {
            origin: [0.; 2],
            spacing: 5.,
            cells: 10.,
        };
        let raw = strip([3.1, 47.7]);
        let m = drape(&raw, grid, &ground, &[], &[]);
        let mut area = 0.;
        for t in m.indices.as_chunks::<3>().0 {
            let p = t.map(|i| m.positions[i as usize].map(f64::from));
            area += 0.5
                * ((p[1][2] - p[0][2]) * (p[2][0] - p[0][0])
                    - (p[1][0] - p[0][0]) * (p[2][2] - p[0][2]));
            // Corners, edges and the middle lie closely above the ground.
            for w in [
                [1., 0., 0.],
                [0.5, 0.5, 0.],
                [0., 0.5, 0.5],
                [0.5, 0., 0.5],
                [0.3, 0.4, 0.3],
            ] {
                let q = [0, 1, 2].map(|c| (0..3).map(|j| w[j] * p[j][c]).sum::<f64>());
                let gap = q[1] - ground(q[0], q[2]).unwrap();
                assert!((0.028..0.152).contains(&gap), "{q:?}: {gap}");
            }
        }
        // Nothing is lost and nothing drawn twice.
        assert!((area - 44.6 * 2.).abs() < 0.02, "{area}");
        // The pieces share their corners.
        assert!(m.positions.len() * 2 < m.indices.len());
    }
    #[test]
    fn a_flat_face_and_a_cut_face_share_the_same_edge() {
        // The small bump on the common edge fits under the straight
        // face. The steep bank to its south needs a grid cut. Lifting
        // only that side of the midpoint used to open a 32 mm wedge
        // even before a road pushed on the new vertex.
        let grid = Grid {
            origin: [0.; 2],
            spacing: 5.,
            cells: 10.,
        };
        let ground = faceted(|x, z| {
            100. + if x != 5. {
                0.
            } else if z == 0. {
                2.
            } else {
                0.04
            }
        });
        for reversed in [false, true] {
            let mut raw = strip([1., 9.]);
            raw.positions = vec![[1., 0., 5.], [1., 0., 8.], [9., 0., 5.], [6., 0., 1.]];
            if reversed {
                raw.indices.rotate_left(3);
            }
            let m = drape(&raw, grid, &ground, &[], &[]);
            let corner = |x| {
                m.positions
                    .iter()
                    .position(|p| p[0] == x && p[2] == 5.)
                    .unwrap() as u32
            };
            let (a, b, c) = (corner(1.), corner(5.), corner(9.));
            let count = |i, j| {
                m.indices
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .filter(|t| t.contains(&i) && t.contains(&j))
                    .count()
            };
            assert_eq!(count(a, c), 0);
            assert_eq!(count(a, b), 2);
            assert_eq!(count(b, c), 2);
            assert!((m.positions[b as usize][1] - 100.088).abs() < 0.001);
        }
    }

    #[test]
    fn a_face_that_fits_the_ground_stays_whole() {
        let grid = Grid {
            origin: [0.; 2],
            spacing: 5.,
            cells: 10.,
        };
        let raw = strip([3.1, 47.7]);
        let m = drape(
            &raw,
            grid,
            &faceted(|x, z| 100. + 0.3 * x - 0.1 * z),
            &[],
            &[],
        );
        assert_eq!(m.indices.len(), raw.indices.len());
        assert_eq!(m.positions.len(), raw.positions.len());
    }
}
