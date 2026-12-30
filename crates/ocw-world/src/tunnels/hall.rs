//! The room of a square under a hill (spec 4.8.6 *A square under a hill has
//! its own room*, v-next). Where tunnels meet, the junction surface is wider
//! than the tubes that come together on it: its corners lay outside every
//! tube, with no wall and no roof. A square whose ways all run in roofed
//! tunnels there gets a [`Hall`]: a room over each such corner, with walls
//! [`SIDE_M`] beside it and a flat roof [`ROOF_M`] over it, open to the
//! tubes. What draws the tunnels, what keeps plants and trunks out of them,
//! what settles the ground and what checks all that ask here.

use std::collections::BTreeMap;

use super::space::{Roof, Volume};
use super::{BOX_ROOF_M, LINING_M, SIDE_M, SectionKind, TunnelSections};
use crate::graph::{RoadClass, RoadGraph};
use crate::junction::place::{PlaceSurface, StoredPlace};

/// The roof's height over the square's surface (m): a box's.
pub const ROOF_M: f64 = BOX_ROOF_M;
/// So much ground has to lie over the surface (m), or there is no hill the
/// square could lie under.
pub const COVER_M: f64 = ROOF_M + LINING_M + 0.3;
/// The surface is looked at every so often (m) …
const LOOK_M: f64 = 0.25;
/// … and what lies no farther apart is one corner (m).
const GROUP_M: f64 = 1.0;
/// A tunnel's road this near the surface's height runs over it (m).
const SAME_M: f64 = 1.5;
/// The walls go round a corner in so many steps to the full circle.
const ROUND: usize = 16;

type P3 = [f64; 3];

/// The room over one square.
#[derive(Debug, Clone, PartialEq)]
pub struct Hall {
    /// Its number among the package's places.
    pub place: u32,
    /// The tunnels that meet there (graph edges), each once.
    pub ways: Vec<u32>,
    /// The class of the biggest of them.
    pub class: RoadClass,
    /// The square's surface, each triangle against the clock from above.
    pub floor: Vec<[P3; 3]>,
    /// The rooms over its corners outside the tubes: the feet of the walls
    /// round each, against the clock, no inner corner.
    pub corners: Vec<Vec<P3>>,
}

/// Whether the ways of `p` all run in roofed tunnels where they cross it.
pub fn under_a_roof(g: &RoadGraph, sections: Option<&TunnelSections>, p: &StoredPlace) -> bool {
    let roofed = |edge: u32, s: f64| {
        let e = &g.edges[edge as usize];
        let kinds = sections.and_then(|t| t.edges.get(&e.id.0));
        // (At the end of a section both count.)
        kinds.is_none_or(|l| {
            (l.iter())
                .filter(|x| (x.from - 1e-3..=x.to + 1e-3).contains(&s))
                .all(|x| matches!(x.kind, SectionKind::Bored | SectionKind::Box))
        })
    };
    let ends = |a: f32, b: f32| [a, (a + b) / 2.0, b].map(f64::from);
    p.solved()
        && !p.members.is_empty()
        && p.members.iter().all(|m| {
            g.edges[m.edge as usize].tunnel
                && ends(m.s0, m.s1).into_iter().all(|s| roofed(m.edge, s))
        })
}

/// `t` against the clock seen from above; `None`: it stands on edge.
fn turned(mut t: [P3; 3]) -> Option<[P3; 3]> {
    let up = -cross(t[0], t[1], t[2]);
    if up < 0.0 {
        t.swap(1, 2);
    }
    (up.abs() > 1e-6).then_some(t)
}

/// Twice the area of a triangle on the map (x to the right, z up).
fn cross(a: P3, b: P3, c: P3) -> f64 {
    (b[0] - a[0]) * (c[2] - a[2]) - (b[2] - a[2]) * (c[0] - a[0])
}

/// The smallest ring without an inner corner round `points`, against the
/// clock seen from above.
fn hull(mut points: Vec<P3>) -> Vec<P3> {
    points.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[2].total_cmp(&b[2])));
    points.dedup_by(|a, b| a[0] == b[0] && a[2] == b[2]);
    let half = |of: &mut dyn Iterator<Item = &P3>| {
        let mut out: Vec<P3> = Vec::new();
        for p in of {
            while out.len() > 1 && cross(out[out.len() - 2], out[out.len() - 1], *p) >= -1e-9 {
                out.pop();
            }
            out.push(*p);
        }
        out.pop();
        out
    };
    let mut ring = half(&mut points.iter());
    ring.extend(half(&mut points.iter().rev()));
    ring
}

/// The points of `all` in groups, those of one no farther apart than
/// [`GROUP_M`] from the next.
fn groups(all: Vec<P3>) -> Vec<Vec<P3>> {
    let cell = |p: &P3| [p[0], p[2]].map(|v| (v / GROUP_M).floor() as i64);
    let mut cells: BTreeMap<[i64; 2], Vec<P3>> = BTreeMap::new();
    for p in all {
        cells.entry(cell(&p)).or_default().push(p);
    }
    let mut out = Vec::new();
    while let Some((first, points)) = cells.pop_first() {
        let (mut open, mut group) = (vec![first], points);
        while let Some(c) = open.pop() {
            for (dx, dz) in (-1..=1).flat_map(|x| (-1..=1).map(move |z| (x, z))) {
                let n = [c[0] + dx, c[1] + dz];
                if let Some(points) = cells.remove(&n) {
                    group.extend(points);
                    open.push(n);
                }
            }
        }
        out.push(group);
    }
    out
}

impl Hall {
    /// The room of place `place`, whose ways are [`under_a_roof`] in `tubes`
    /// (the insides of those ways), if `ground` lies over all of it by
    /// [`COVER_M`] (where none is loaded yet it does).
    pub fn of(
        g: &RoadGraph,
        place: u32,
        p: &StoredPlace,
        tubes: &[Volume],
        ground: &dyn Fn(f64, f64) -> Option<f64>,
    ) -> Option<Self> {
        let surface = PlaceSurface::of(p)?;
        let mut ways: Vec<u32> = p.members.iter().map(|m| m.edge).collect();
        ways.sort_unstable();
        ways.dedup();
        let class = (ways.iter().map(|&i| g.edges[i as usize].class)).max_by(|a, b| {
            let m = crate::passages::headroom_m;
            m(*a).total_cmp(&m(*b))
        })?;
        let floor: Vec<[P3; 3]> = (surface.triangles.iter())
            .filter_map(|t| turned(t.map(|i| surface.vertices[i as usize])))
            .collect();
        // Every so often on its outline and inside: what no tube holds.
        let bare = |q: &P3| {
            !(tubes.iter()).any(|v| {
                let (d, _, y) = v.nearest([q[0], q[2]]);
                v.roof != Roof::Sky && d < v.half - 0.02 && (y - q[1]).abs() < SAME_M
            })
        };
        let mut corners = Vec::new();
        for [a, b, c] in &floor {
            let longest = [(a, b), (b, c), (c, a)]
                .map(|(p, q)| (p[0] - q[0]).hypot(p[2] - q[2]))
                .into_iter()
                .fold(0.0, f64::max);
            let n = (longest / LOOK_M).ceil().max(1.0) as usize;
            for i in 0..=n {
                for k in 0..=n - i {
                    let (u, v) = (i as f64 / n as f64, k as f64 / n as f64);
                    let q = std::array::from_fn(|j| a[j] + (b[j] - a[j]) * u + (c[j] - a[j]) * v);
                    corners.extend(Some(q).filter(bare));
                }
            }
        }
        let wide = |group: Vec<P3>| {
            let round = |q: &P3| {
                let q = *q;
                (0..ROUND).map(move |i| {
                    let (sin, cos) = (std::f64::consts::TAU * i as f64 / ROUND as f64).sin_cos();
                    [q[0] + SIDE_M * cos, q[1], q[2] + SIDE_M * sin]
                })
            };
            hull(
                hull(group.clone())
                    .iter()
                    .chain(&group[..1])
                    .flat_map(round)
                    .collect(),
            )
        };
        let out = Self {
            place,
            ways,
            class,
            floor,
            corners: groups(corners).into_iter().map(wide).collect(),
        };
        let covered = |q: &P3| ground(q[0], q[2]).is_none_or(|h| h - q[1] >= COVER_M);
        (out.floor
            .iter()
            .flatten()
            .chain(out.corners.iter().flatten()))
        .all(covered)
        .then_some(out)
    }

    /// The floors of the rooms over its corners.
    pub fn rooms(&self) -> impl Iterator<Item = [P3; 3]> + '_ {
        self.corners.iter().flat_map(|r| {
            let n = r.len().max(1);
            let sum = |j: usize| r.iter().map(|q| q[j]).sum::<f64>() / n as f64;
            let mid = std::array::from_fn(sum);
            (0..r.len()).map(move |i| [mid, r[i], r[(i + 1) % n]])
        })
    }

    /// The floor's height at (x, z) `p`; `None`: `p` is not in the hall.
    pub fn floor_at(&self, p: [f64; 2]) -> Option<f64> {
        let p = [p[0], 0.0, p[1]];
        (self.floor.iter().copied().chain(self.rooms())).find_map(|[a, b, c]| {
            let all = cross(a, b, c);
            let w = [cross(b, c, p), cross(c, a, p), cross(a, b, p)].map(|v| v / all);
            (w.iter().all(|v| *v >= -1e-6)).then(|| a[1] * w[0] + b[1] * w[1] + c[1] * w[2])
        })
    }

    /// The box round it: the least x and z, the greatest.
    pub fn bounds(&self) -> [[f64; 2]; 2] {
        let none = f64::INFINITY;
        let all = self
            .floor
            .iter()
            .flatten()
            .chain(self.corners.iter().flatten());
        all.fold([[none; 2], [-none; 2]], |[lo, hi], q| {
            [
                [lo[0].min(q[0]), lo[1].min(q[2])],
                [hi[0].max(q[0]), hi[1].max(q[2])],
            ]
        })
    }

    /// The rooms over its corners as volumes for what keeps out of the
    /// tunnels: a box round each piece, a little too big at its ends.
    pub fn volumes(&self) -> Vec<Volume> {
        (self.rooms())
            .filter_map(|t| {
                let len = |i: usize| {
                    let (a, b) = (t[i], t[(i + 1) % 3]);
                    (b[0] - a[0]).hypot(b[2] - a[2])
                };
                let i = (0..3).max_by(|a, b| len(*a).total_cmp(&len(*b)))?;
                let (a, b, c) = (t[i], t[(i + 1) % 3], t[(i + 2) % 3]);
                let l = len(i);
                let d = [(b[0] - a[0]) / l, (b[2] - a[2]) / l];
                // How far the third corner lies beside the longest side.
                let w = -(c[0] - a[0]) * d[1] + (c[2] - a[2]) * d[0];
                let mid = [-d[1] * w / 2.0, d[0] * w / 2.0];
                let y = (a[1] + b[1] + c[1]) / 3.0;
                (w.abs() > 0.05).then(|| Volume {
                    a: [a[0] + mid[0], a[2] + mid[1]],
                    b: [b[0] + mid[0], b[2] + mid[1]],
                    ya: y,
                    yb: y,
                    half: w.abs() / 2.0,
                    roof: Roof::Flat(ROOF_M),
                    class: self.class,
                    edge: self.ways[0],
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
