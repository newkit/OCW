//! Where a tunnel's lamps light the riders and vehicles in it (spec 4.6.7
//! *Riders, vehicles and everything with Bevy's own material*).
//!
//! The walls and the road of a bored tunnel are drawn unlit with the lamps'
//! light painted in ([`crate::tunnel_mesh`]). The light grid does not know
//! these lamps: for it a tunnel is black, and so would be everything in it
//! that takes its light. So in there the riders and vehicles keep the
//! hemisphere light, which looks like the painted walls, fading in over
//! [`MOUTH_M`] behind a mouth: [`Piece`]s of the tunnels' axes in the globals
//! every view binds (`pbr_ambient::in_lamp_light`).

use bevy::prelude::*;
use ocw_world::tunnels::{AxisSample, Section, SectionKind};

/// At most this many pieces reach the shader, the nearest.
pub const PIECES: usize = 8;
/// Vectors in the globals: how many pieces, then two for each.
pub const VECTORS: usize = 1 + 2 * PIECES;
/// So far behind a mouth the lamps' light is all there (m).
pub const MOUTH_M: f64 = 8.0;
/// Across the axis it ends between these (m) …
const SIDE_M: [f32; 2] = [6.5, 8.5];
/// … and up and down from [`MIDDLE_M`] over the road between these.
const HEIGHT_M: [f32; 2] = [2.5, 3.5];
const MIDDLE_M: f32 = 2.5;
/// Beyond its ends a piece stops between these (m): the next one goes on, or
/// it is a mouth.
const END_M: [f32; 2] = [0.5, 1.5];
/// A piece follows the axis to this (m), and the light to a twentieth.
const OFF_M: f64 = 0.4;
const OFF_SHARE: f64 = 0.05;
/// Farther than the light grid reaches nothing asks.
const REACH_M: f32 = 800.0;

/// A straight piece of a lamp-lit tunnel: the road's middle at its ends
/// (drawn metres) and how much the lamps count there (0 – 1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Piece {
    pub ends: [Vec3; 2],
    pub share: [f32; 2],
}

fn smoothstep([a, b]: [f32; 2], v: f32) -> f32 {
    let t = ((v - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Piece {
    /// The nearest place on its axis (0 – 1 along it), and how far `p` lies
    /// beyond its ends (m).
    fn nearest(&self, p: Vec3) -> (f32, Vec3, f32) {
        let [a, b] = self.ends;
        let along = b.xz() - a.xz();
        let length = along.length().max(1e-3);
        let s = (p.xz() - a.xz()).dot(along) / length;
        let t = (s / length).clamp(0.0, 1.0);
        (t, a.lerp(b, t), (s - t * length).abs())
    }

    /// How much its lamps count at `p` (0 – 1); the shader's twin.
    pub fn at(&self, p: Vec3) -> f32 {
        let (t, c, beyond) = self.nearest(p);
        let side = 1.0 - smoothstep(SIDE_M, p.xz().distance(c.xz()));
        let up = 1.0 - smoothstep(HEIGHT_M, (p.y - c.y - MIDDLE_M).abs());
        let end = 1.0 - smoothstep(END_M, beyond);
        (self.share[0] + (self.share[1] - self.share[0]) * t) * side * up * end
    }
}

/// How much the lamps of all `pieces` count at `p`.
pub fn share(pieces: &[Piece], p: Vec3) -> f32 {
    pieces.iter().map(|l| l.at(p)).fold(0.0, f32::max)
}

/// The lamp-lit pieces of a tunnel: its bored and boxed sections. `mouths`:
/// whether its ends are open (else it goes on in the next edge).
pub fn pieces(samples: &[AxisSample], sections: &[Section], mouths: [bool; 2]) -> Vec<Piece> {
    let mut runs: Vec<[f64; 2]> = Vec::new();
    let tube = |s: &&Section| matches!(s.kind, SectionKind::Bored | SectionKind::Box);
    for s in sections.iter().filter(tube) {
        match runs.last_mut() {
            Some(r) if s.from - r[1] < 0.5 => r[1] = s.to,
            _ => runs.push([s.from, s.to]),
        }
    }
    let (Some(first), Some(last)) = (samples.first(), samples.last()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for [from, to] in runs {
        let goes_on = [
            !mouths[0] && from - first.s < 0.5,
            !mouths[1] && last.s - to < 0.5,
        ];
        let light = |s: f64| {
            let a = if goes_on[0] { MOUTH_M } else { s - from };
            let b = if goes_on[1] { MOUTH_M } else { to - s };
            (a.min(b) / MOUTH_M).clamp(0.0, 1.0)
        };
        let run: Vec<&AxisSample> = samples
            .iter()
            .filter(|x| x.s > from - 1e-3 && x.s < to + 1e-3)
            .collect();
        // Whether one piece can stand for the samples i … j.
        let straight = |i: usize, j: usize| {
            let (a, b) = (run[i], run[j]);
            run[i + 1..j].iter().all(|x| {
                let t = (x.s - a.s) / (b.s - a.s).max(1e-6);
                let on = |u: f64, v: f64| u + (v - u) * t;
                let off = [
                    on(a.p[0], b.p[0]) - x.p[0],
                    on(a.road_y, b.road_y) - x.road_y,
                    on(a.p[1], b.p[1]) - x.p[1],
                ];
                off.iter().map(|v| v * v).sum::<f64>().sqrt() < OFF_M
                    && (on(light(a.s), light(b.s)) - light(x.s)).abs() < OFF_SHARE
            })
        };
        let place = |x: &AxisSample| Vec3::new(x.p[0] as f32, x.road_y as f32, x.p[1] as f32);
        let mut i = 0;
        while i + 1 < run.len() {
            let mut j = i + 1;
            while j + 1 < run.len() && straight(i, j + 1) {
                j += 1;
            }
            out.push(Piece {
                ends: [place(run[i]), place(run[j])],
                share: [light(run[i].s) as f32, light(run[j].s) as f32],
            });
            i = j;
        }
    }
    out
}

/// What the shader gets: the [`PIECES`] nearest to `at`.
pub fn vectors(all: impl Iterator<Item = Piece>, at: Vec3) -> [Vec4; VECTORS] {
    let mut near: Vec<(f32, Piece)> = all
        .map(|l| (l.nearest(at).1.distance(at), l))
        .filter(|(d, _)| *d < REACH_M)
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    near.truncate(PIECES);
    let mut out = [Vec4::ZERO; VECTORS];
    out[0].x = near.len() as f32;
    for (two, (_, l)) in out[1..].chunks_mut(2).zip(&near) {
        two[0] = l.ends[0].extend(l.share[0]);
        two[1] = l.ends[1].extend(l.share[1]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An axis along x from 0 to `len`, bending to the side from x = 100 on.
    fn axis(len: f64) -> Vec<AxisSample> {
        (0..=(len / 2.0) as usize)
            .map(|i| {
                let s = i as f64 * 2.0;
                AxisSample {
                    s,
                    p: [s, (s - 100.0).max(0.0).powi(2) / 400.0],
                    road_y: 500.0 + 0.05 * s,
                    dir: [1.0, 0.0],
                    half: 4.0,
                    cover: [20.0; 5],
                    centre: 25.0,
                    side: [25.0; 2],
                }
            })
            .collect()
    }

    fn section(from: f64, to: f64, kind: SectionKind) -> Section {
        Section { from, to, kind }
    }

    #[test]
    fn the_lamps_light_the_tube_and_nothing_else() {
        let a = axis(200.0);
        let all = [
            section(0.0, 20.0, SectionKind::Open),
            section(20.0, 120.0, SectionKind::Bored),
            section(120.0, 180.0, SectionKind::Box),
            section(180.0, 200.0, SectionKind::Gallery { hill_right: true }),
        ];
        let l = pieces(&a, &all, [true; 2]);
        assert!((3..=PIECES).contains(&l.len()), "{l:?}");
        let at = |x: f64, side: f64, up: f64| {
            let i = (x / 2.0) as usize;
            let y = a[i].road_y + up;
            share(&l, Vec3::new(x as f32, y as f32, (a[i].p[1] + side) as f32))
        };
        for x in [30.0, 60.0, 100.0, 120.0, 150.0, 170.0] {
            assert!(at(x, 1.8, 1.0) > 0.97, "{x}: {}", at(x, 1.8, 1.0));
            assert!(at(x, -3.0, 3.5) > 0.97, "a lorry at {x}");
            // On the hill over a box, beside the tube.
            assert_eq!(at(x, 0.0, 6.5), 0.0, "{x}");
            assert_eq!(at(x, 12.0, 1.0), 0.0, "{x}");
        }
        // Softly behind the mouth, nothing in the open and in the gallery.
        assert!((at(24.0, 0.0, 1.0) - 0.5).abs() < 0.06);
        for x in [0.0, 10.0, 18.0, 182.0, 198.0] {
            assert!(at(x, 0.0, 1.0) < 0.02, "{x}");
        }
        // An end in the hill is no mouth.
        let on = pieces(
            &a,
            &[section(0.0, 200.0, SectionKind::Bored)],
            [true, false],
        );
        assert_eq!(on.last().unwrap().share, [1.0; 2]);
        assert_eq!(on[0].share[0], 0.0);
        assert!(
            pieces(&a, &all[..1], [true; 2]).is_empty() && pieces(&[], &all, [true; 2]).is_empty()
        );
    }

    #[test]
    fn the_nearest_pieces_reach_the_shader() {
        let piece = |x: f32| Piece {
            ends: [Vec3::new(x, 0.0, 0.0), Vec3::new(x + 10.0, 1.0, 0.0)],
            share: [0.25, 1.0],
        };
        let v = vectors((0..30).rev().map(|i| piece(i as f32 * 40.0)), Vec3::ZERO);
        assert_eq!(v[0].x, PIECES as f32);
        assert_eq!(v[1], Vec4::new(0.0, 0.0, 0.0, 0.25));
        assert_eq!(v[2], Vec4::new(10.0, 1.0, 0.0, 1.0));
        assert_eq!(v[VECTORS - 1].x, 7.0 * 40.0 + 10.0);
        let none = vectors([piece(5000.0)].into_iter(), Vec3::ZERO);
        assert_eq!(none, [Vec4::ZERO; VECTORS]);
    }

    /// The shader does what [`Piece::at`] does.
    #[test]
    fn the_shader_follows_the_twin() {
        let s = include_str!("pbr_ambient.wesl");
        let two = |v: [f32; 2]| format!("smoothstep({:.1}, {:.1}, ", v[0], v[1]);
        for line in [
            format!("const LAMPS: u32 = {}u;", crate::hemisphere::LAMPS_AT),
            format!("1.0 - {}distance(p.xz, c.xz))", two(SIDE_M)),
            format!("1.0 - {}abs(p.y - c.y - {MIDDLE_M:.1}))", two(HEIGHT_M)),
            format!("1.0 - {}abs(s - t * len))", two(END_M)),
            "let s = dot(p.xz - a.xz, along) / len;".into(),
            "let t = clamp(s / len, 0.0, 1.0);".into(),
            "light = mix(light, grid.rgb, grid.a * (1.0 - in_lamp_light(p)));".into(),
        ] {
            assert!(s.contains(&line), "{line}");
        }
    }
}
