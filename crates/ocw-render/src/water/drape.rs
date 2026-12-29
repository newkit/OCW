//! Lays the narrow streams on the drawn ground. Their points lie further
//! apart than the ground's grid, so on a slope the ground came up through
//! the straight faces between them and the stream looked broken into
//! dashes. Cut along the faces of the ground, no piece crosses a fold.

use std::collections::HashMap;

use bevy::math::DVec2;

use super::RIBBON_LIFT_M;
use crate::package::MeshArrays;

/// The ground's grid: cells of `spacing` metres from `origin`, split along
/// (i + 1, k) – (i, k + 1) (`WorldPackage::surface_height`).
#[derive(Clone, Copy)]
pub(super) struct Grid {
    pub origin: [f64; 2],
    pub spacing: f64,
}

/// A corner of a piece: its place in cells, the stored level and `uv`.
#[derive(Clone, Copy)]
struct Corner {
    at: DVec2,
    level: f64,
    uv: [f32; 2],
}

impl Corner {
    fn lerp(self, o: Self, t: f64) -> Self {
        let mix = |a: f32, b: f32| (f64::from(a) + f64::from(b - a) * t) as f32;
        Self {
            at: self.at.lerp(o.at, t),
            level: self.level + (o.level - self.level) * t,
            uv: [mix(self.uv[0], o.uv[0]), mix(self.uv[1], o.uv[1])],
        }
    }
}

/// Closer to a line than this (in cells) a corner lies on it.
const ON_LINE: f64 = 1e-6;

/// Cuts every polygon along the lines `n · at = whole number`.
fn cut(polys: &mut Vec<Vec<Corner>>, n: DVec2) {
    let mut out = Vec::with_capacity(polys.len() * 2);
    for mut poly in polys.drain(..) {
        let (lo, hi) = poly.iter().fold((f64::MAX, f64::MIN), |(lo, hi), c| {
            let d = c.at.dot(n);
            (lo.min(d), hi.max(d))
        });
        let mut line = (lo + ON_LINE).floor() + 1.0;
        while line < hi - ON_LINE {
            let (mut low, mut high) = (Vec::new(), Vec::new());
            for (j, &a) in poly.iter().enumerate() {
                let b = poly[(j + 1) % poly.len()];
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
            poly = high;
            line += 1.0;
        }
        out.push(poly);
    }
    *polys = out;
}

/// `streams` with its stored levels as heights, cut along the faces of the
/// ground and laid [`RIBBON_LIFT_M`] above it, or at its level where that
/// is higher.
pub(super) fn drape(
    streams: &MeshArrays,
    grid: Grid,
    ground: &dyn Fn(f64, f64) -> Option<f64>,
) -> MeshArrays {
    let mut m = MeshArrays::default();
    // Neighbouring pieces share their corners, so that what lowers one
    // under a road (`under_roads`) opens no gap.
    let mut known = HashMap::new();
    let mut polys = Vec::new();
    for t in streams.indices.as_chunks::<3>().0 {
        polys.clear();
        polys.push(
            t.iter()
                .map(|&i| {
                    let [x, level, z] = streams.positions[i as usize].map(f64::from);
                    Corner {
                        at: DVec2::new(x - grid.origin[0], z - grid.origin[1]) / grid.spacing,
                        level,
                        uv: streams.uvs[i as usize],
                    }
                })
                .collect(),
        );
        for n in [DVec2::X, DVec2::Y, DVec2::ONE] {
            cut(&mut polys, n);
        }
        for poly in &polys {
            let ids: Vec<u32> = poly
                .iter()
                .map(|c| {
                    let key = [
                        c.at.x * 4096.0,
                        c.at.y * 4096.0,
                        f64::from(c.uv[0]) * 1000.0,
                        c.level * 100.0,
                    ]
                    .map(|v| v.round() as i64);
                    *known.entry(key).or_insert_with(|| {
                        let x = c.at.x * grid.spacing + grid.origin[0];
                        let z = c.at.y * grid.spacing + grid.origin[1];
                        let y = ground(x, z)
                            .map_or(c.level, |g| c.level.max(g + f64::from(RIBBON_LIFT_M)));
                        m.positions.push([x as f32, y as f32, z as f32]);
                        m.normals.push([0.0, 1.0, 0.0]);
                        m.colors.push([1.0; 4]);
                        m.uvs.push(c.uv);
                        m.positions.len() as u32 - 1
                    })
                })
                .collect();
            for w in ids[1..].windows(2) {
                let face = [ids[0], w[0], w[1]];
                let [a, b, c] = face.map(|i| m.positions[i as usize]);
                let up = (b[2] - a[2]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[2] - a[2]);
                // Slivers left where a corner lies next to a line.
                if up > 1e-5 {
                    m.indices.extend(face);
                }
            }
        }
    }
    m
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
        };
        let raw = strip([3.1, 47.7]);
        let m = drape(&raw, grid, &ground);
        let mut area = 0.;
        for t in m.indices.as_chunks::<3>().0 {
            let p = t.map(|i| m.positions[i as usize].map(f64::from));
            area += 0.5
                * ((p[1][2] - p[0][2]) * (p[2][0] - p[0][0])
                    - (p[1][0] - p[0][0]) * (p[2][2] - p[0][2]));
            // Corners, edges and the middle: 8 cm above the ground.
            for w in [
                [1., 0., 0.],
                [0.5, 0.5, 0.],
                [0., 0.5, 0.5],
                [0.5, 0., 0.5],
                [0.3, 0.4, 0.3],
            ] {
                let q = [0, 1, 2].map(|c| (0..3).map(|j| w[j] * p[j][c]).sum::<f64>());
                let gap = q[1] - ground(q[0], q[2]).unwrap();
                assert!((gap - 0.08).abs() < 2e-3, "{q:?}: {gap}");
            }
        }
        // Nothing is lost and nothing drawn twice.
        assert!((area - 44.6 * 2.).abs() < 0.02, "{area}");
        // The pieces share their corners.
        assert!(m.positions.len() * 2 < m.indices.len());
    }
}
