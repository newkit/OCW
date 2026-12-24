//! The cycling glasses that cost hearts (spec 14 Phase 4, 4C *Cycling
//! glasses*): seven own, unbranded pairs (`ocw_core::glasses::PAIRS`),
//! own work after the common kinds of the market – a full-frame, a
//! half-frame and a rimless shield, a twin-lens half frame, a flat retro
//! shield, casual sunglasses and a small entry-level shield – and no
//! copy of any real model.
//!
//! All are built round the head's axis like the free sport wrap: a lens
//! surface a centimetre and more off the eyes, clear of every face shape
//! (4N Q35, both ends of 4S F3's slider) and under every helmet's brow,
//! notched over the nose, and flat temples back to the top of the ears,
//! inside the helmets' straps. Three paint slots: [`FRAME`] (the pair's or
//! the rider's frame colour), `lens` (tinted by the renderer) and
//! [`DARK`] (vents, nose pads, the temples' rubber ends). Checked by the
//! tests in `crate::helmet` (faces, helmets, hair) and below.

use crate::mesh::{Cap, Parts, Ring};
use glam::Vec3;

/// The frame's paint slot.
pub const FRAME: &str = "glasses_frame";
/// The lens' paint slot (as the sport wrap's).
pub const LENS: &str = "lens";
/// Vents, nose pads and rubber ends.
pub const DARK: &str = "helmet_detail";

/// A lens surface round the head's axis: an ellipse with the half-axes
/// `rx` (side) and `rz` (front), leaning in towards the cheeks and the
/// brow.
#[derive(Clone, Copy)]
struct Surface {
    skull: Vec3,
    rx: f32,
    rz: f32,
}

impl Surface {
    /// The point at `deg` (to the rider's side, 0 the middle) and height
    /// `y`, and the direction out of the head there.
    fn at(&self, deg: f32, y: f32) -> (Vec3, Vec3) {
        let (s, c) = deg.to_radians().sin_cos();
        let lean = if y < 0.0 {
            0.0035 * (y / 0.03).powi(2)
        } else {
            0.0015 * (y / 0.027).powi(2)
        };
        let r = 1.0 / ((s / self.rx).powi(2) + (c / self.rz).powi(2)).sqrt() - lean;
        let out = Vec3::new(s, 0.0, -c);
        (self.skull + Vec3::new(0.0, y, -0.012) + out * r, out)
    }
}

/// A lens' outline: the columns (degrees) with their upper and lower
/// edge (m from the skull's centre).
type Outline = Vec<(f32, f32, f32)>;

/// `half` (columns from the middle outwards) mirrored to both sides.
fn mirrored(half: &[(f32, f32, f32)]) -> Outline {
    half.iter()
        .rev()
        .filter(|c| c.0 > 0.0)
        .map(|&(d, t, b)| (-d, t, b))
        .chain(half.iter().copied())
        .collect()
}

/// The lens' front between the outline's edges.
fn lens(p: &mut Parts, s: &Surface, o: &Outline) {
    const ROWS: usize = 3;
    let n = o.len();
    let mut verts = Vec::new();
    for row in 0..ROWS {
        let k = row as f32 / (ROWS - 1) as f32;
        verts.extend(o.iter().map(|&(d, t, b)| s.at(d, t + (b - t) * k).0));
    }
    let mut tris = Vec::new();
    for row in 0..ROWS - 1 {
        for k in 0..n - 1 {
            let a = (row * n + k) as u32;
            let (b, c, d) = (a + 1, a + n as u32, a + n as u32 + 1);
            tris.extend([[a, b, c], [b, d, c]]);
        }
    }
    p.slot(LENS).add_smooth(&verts, &tris);
}

/// A flat bar along `path` (point, outward direction, half height),
/// `thick` (half) deep: three-sided, the flat face outwards and an edge
/// towards the head, where nobody looks.
fn bar(p: &mut Parts, slot: &'static str, path: &[(Vec3, Vec3, f32)], thick: f32, closed: bool) {
    let ends = if closed { Cap::Open } else { Cap::Flat };
    bar_to(p, slot, path, thick, closed, [ends, ends]);
}

/// [`bar`] with its ends' caps (open where another part hides them).
fn bar_to(
    p: &mut Parts,
    slot: &'static str,
    path: &[(Vec3, Vec3, f32)],
    thick: f32,
    closed: bool,
    [start, end]: [Cap; 2],
) {
    let n = path.len();
    let rings: Vec<Ring> = (0..n)
        .map(|i| {
            let (before, after) = if closed {
                (path[(i + n - 1) % n].0, path[(i + 1) % n].0)
            } else {
                (path[i.saturating_sub(1)].0, path[(i + 1).min(n - 1)].0)
            };
            let along = (after - before).normalize();
            let (centre, out, high) = path[i];
            let up = along.cross(out).normalize();
            let out = up.cross(along).normalize();
            Ring {
                centre: centre + out * (thick / 3.0),
                u: out * (-4.0 / 3.0 * thick),
                v: up * (-high / 0.866),
            }
        })
        .collect();
    p.slot(slot).loft(&rings, 3, closed, start, end);
}

/// The points of the outline's upper (`top`) or lower edge, `down` m
/// below it, as a bar `high` m high (half).
fn edge(s: &Surface, o: &Outline, top: bool, down: f32, high: f32) -> Vec<(Vec3, Vec3, f32)> {
    o.iter()
        .map(|&(d, t, b)| {
            let (at, out) = s.at(d, if top { t } else { b } - down);
            (at, out, high)
        })
        .collect()
}

/// The rim round the whole outline.
fn rim(p: &mut Parts, s: &Surface, o: &Outline, top: f32, bottom: f32, thick: f32) {
    let mut path = edge(s, o, true, 0.0, top);
    path.extend(edge(s, o, false, 0.0, bottom).into_iter().rev());
    bar(p, FRAME, &path, thick, true);
}

/// Both temples from the lens' outer edge (`deg`, `y`) back over the
/// ears, `high` (half) at the hinge and `end` at the ear, the last third
/// rubber when `sleeve`.
fn temples(p: &mut Parts, s: &Surface, deg: f32, y: f32, high: f32, end: f32, sleeve: bool) {
    const THICK: f32 = 0.0009;
    for side in [-1.0f32, 1.0] {
        let out = Vec3::X * side;
        let hinge = s.at(side * deg, y).0;
        let mid = s.skull + Vec3::new(side * 0.0773, 0.0135, -0.040);
        let ear = s.skull + Vec3::new(side * 0.0785, 0.0125, -0.020);
        let tip = s.skull + Vec3::new(side * 0.0793, 0.0115, -0.004);
        let near = (high + end) / 2.0;
        if sleeve {
            let path = [(hinge, out, high), (mid, out, near)];
            bar_to(p, FRAME, &path, THICK, false, [Cap::Open, Cap::Open]);
            let path = [(mid, out, near + 0.0002), (ear, out, end), (tip, out, end)];
            bar_to(p, DARK, &path, THICK, false, [Cap::Open, Cap::Flat]);
        } else {
            let path = [(hinge, out, high), (mid, out, near), (tip, out, end)];
            bar(p, FRAME, &path, THICK, false);
        }
    }
}

/// The two nose pads: from the lens' notch back towards the nose.
fn pads(p: &mut Parts, s: &Surface, y: f32) {
    for side in [-1.0f32, 1.0] {
        let (a, out) = s.at(side * 7.0, y);
        let b = s.at(side * 9.5, y - 0.005).0 - out * 0.009;
        p.slot(DARK)
            .tube(a - out * 0.003, b, 0.0012, 0.002, 3, true);
    }
}

/// Dark slits on the front, `deg` from … to on both sides, `lift` out of
/// the lens or bar they lie on.
fn vents(p: &mut Parts, s: &Surface, deg: (f32, f32), y: (f32, f32), lift: f32) {
    for (a, b) in [(-deg.1, -deg.0), deg] {
        let q = [(a, y.0), (b, y.0), (a, y.1), (b, y.1)].map(|(d, y)| {
            let (at, out) = s.at(d, y);
            at + out * lift
        });
        p.slot(DARK).add_flat(&q, &[[0, 1, 2], [1, 3, 2]]);
    }
}

/// The full-frame shield: one tall lens with a rim all round.
fn shield_full(p: &mut Parts, skull: Vec3) {
    let s = Surface {
        skull,
        rx: 0.092,
        rz: 0.104,
    };
    let o = mirrored(&[
        (0.0, 0.0235, -0.0045),
        (5.5, 0.0244, -0.0135),
        (12.0, 0.0250, -0.0270),
        (24.0, 0.0250, -0.0295),
        (40.0, 0.0232, -0.0240),
        (52.0, 0.0200, -0.0050),
    ]);
    lens(p, &s, &o);
    rim(p, &s, &o, 0.0021, 0.0019, 0.0013);
    temples(p, &s, 52.0, 0.0125, 0.0030, 0.0021, false);
}

/// The half-frame shield: a brow bar with vents, the wide lens free
/// below it with angular lower corners.
fn shield_half(p: &mut Parts, skull: Vec3) {
    let s = Surface {
        skull,
        rx: 0.092,
        rz: 0.104,
    };
    let o = mirrored(&[
        (0.0, 0.0215, -0.0040),
        (5.0, 0.0225, -0.0125),
        (10.0, 0.0240, -0.0265),
        (18.0, 0.0250, -0.0315),
        (30.0, 0.0250, -0.0300),
        (42.0, 0.0235, -0.0265),
        (52.0, 0.0205, -0.0010),
    ]);
    lens(p, &s, &o);
    bar(p, FRAME, &edge(&s, &o, true, 0.0, 0.0025), 0.0015, false);
    vents(p, &s, (22.0, 32.0), (0.0205, 0.0185), 0.0006);
    pads(p, &s, -0.006);
    temples(p, &s, 52.0, 0.0165, 0.0026, 0.0018, true);
}

/// The rimless shield: a sweeping lens without any rim, the thin temples
/// clipped to it, a small nose piece.
fn shield_rimless(p: &mut Parts, skull: Vec3) {
    let s = Surface {
        skull,
        rx: 0.093,
        rz: 0.105,
    };
    let o = mirrored(&[
        (0.0, 0.0235, -0.0030),
        (5.0, 0.0250, -0.0120),
        (9.0, 0.0260, -0.0245),
        (13.0, 0.0265, -0.0318),
        (18.5, 0.0268, -0.0338),
        (25.0, 0.0266, -0.0322),
        (33.0, 0.0256, -0.0265),
        (41.0, 0.0238, -0.0180),
        (48.0, 0.0210, -0.0070),
        (53.0, 0.0175, 0.0050),
    ]);
    lens(p, &s, &o);
    // The nose piece along the notch.
    let nose: Vec<(Vec3, Vec3, f32)> = [(-8.0, -0.0180), (-4.5, -0.0095), (0.0, -0.0025)]
        .into_iter()
        .chain([(4.5, -0.0095), (8.0, -0.0180)])
        .map(|(d, y)| {
            let (at, out) = s.at(d, y);
            (at, out, 0.0013)
        })
        .collect();
    bar(p, FRAME, &nose, 0.0014, false);
    vents(p, &s, (12.0, 20.0), (0.0225, 0.0210), 0.0005);
    vents(p, &s, (44.0, 48.5), (-0.0010, -0.0040), 0.0005);
    // The clips the temples hold the lens with.
    for side in [-1.0f32, 1.0] {
        let path = [46.0, 53.0].map(|d| {
            let (at, out) = s.at(side * d, 0.0125);
            (at + out * 0.0006, out, 0.0022)
        });
        bar(p, FRAME, &path, 0.0011, false);
    }
    temples(p, &s, 53.0, 0.0125, 0.0016, 0.0013, true);
}

/// Twin lenses under a slim upper frame with a bridge, open below.
fn twin_half(p: &mut Parts, skull: Vec3) {
    let s = Surface {
        skull,
        rx: 0.090,
        rz: 0.103,
    };
    let right: Outline = vec![
        (6.0, 0.0190, 0.0035),
        (9.5, 0.0208, -0.0110),
        (15.0, 0.0222, -0.0185),
        (23.0, 0.0227, -0.0205),
        (32.0, 0.0222, -0.0185),
        (42.0, 0.0203, -0.0110),
        (51.0, 0.0165, 0.0035),
    ];
    let left: Outline = right.iter().rev().map(|&(d, t, b)| (-d, t, b)).collect();
    lens(p, &s, &left);
    lens(p, &s, &right);
    let mut brow = edge(&s, &left, true, 0.0, 0.0017);
    let (at, out) = s.at(0.0, 0.0165);
    brow.push((at, out, 0.0021));
    brow.extend(edge(&s, &right, true, 0.0, 0.0017));
    bar(p, FRAME, &brow, 0.0014, false);
    pads(p, &s, 0.0);
    temples(p, &s, 51.0, 0.0150, 0.0022, 0.0019, true);
}

/// The retro shield: a big, flat, almost rectangular lens under a thick
/// straight brow, broad flat temples.
fn retro(p: &mut Parts, skull: Vec3) {
    let s = Surface {
        skull,
        rx: 0.150,
        rz: 0.104,
    };
    let o = mirrored(&[
        (0.0, 0.0215, -0.0040),
        (5.0, 0.0215, -0.0130),
        (10.0, 0.0215, -0.0290),
        (18.0, 0.0215, -0.0345),
        (28.0, 0.0215, -0.0345),
        (36.0, 0.0215, -0.0335),
        (38.5, 0.0215, -0.0290),
    ]);
    lens(p, &s, &o);
    bar(p, FRAME, &edge(&s, &o, true, 0.0, 0.0050), 0.0021, false);
    vents(p, &s, (12.0, 20.0), (0.0230, 0.0205), 0.0028);
    vents(p, &s, (24.0, 32.0), (0.0230, 0.0205), 0.0028);
    pads(p, &s, -0.006);
    temples(p, &s, 38.5, 0.0165, 0.0050, 0.0030, false);
}

/// Casual sunglasses: two rounded lenses in a thick plastic frame with
/// little wrap, wide temples.
fn casual(p: &mut Parts, skull: Vec3) {
    let s = Surface {
        skull,
        rx: 0.170,
        rz: 0.1035,
    };
    // One lens: its middle and the outline round it (degrees, m).
    const ROUND: [(f32, f32); 11] = [
        (0.0, 0.0198),
        (8.0, 0.0200),
        (13.4, 0.0165),
        (14.0, 0.0065),
        (12.2, -0.0070),
        (7.0, -0.0170),
        (0.0, -0.0198),
        (-7.0, -0.0170),
        (-11.4, -0.0070),
        (-12.8, 0.0060),
        (-10.2, 0.0178),
    ];
    let (mid, y) = (18.2, 0.0025);
    for side in [-1.0f32, 1.0] {
        let outline: Vec<(Vec3, Vec3, f32)> = ROUND
            .iter()
            .map(|&(d, h)| {
                let (at, out) = s.at(side * (mid + d), y + h);
                (at, out, 0.0024)
            })
            .collect();
        let mut fan = vec![s.at(side * mid, y).0];
        fan.extend(outline.iter().map(|q| q.0));
        let n = ROUND.len() as u32;
        let tris: Vec<[u32; 3]> = (0..n)
            .map(|k| {
                let (a, b) = (1 + k, 1 + (k + 1) % n);
                if side > 0.0 { [0, a, b] } else { [0, b, a] }
            })
            .collect();
        p.slot(LENS).add_smooth(&fan, &tris);
        bar(p, FRAME, &outline, 0.0018, true);
    }
    let bridge = [-6.0, 0.0, 6.0].map(|d| {
        let (at, out) = s.at(d, if d == 0.0 { 0.0135 } else { 0.0120 });
        (at, out, 0.0028)
    });
    bar(p, FRAME, &bridge, 0.0018, false);
    temples(p, &s, 32.5, 0.0160, 0.0040, 0.0026, false);
}

/// The entry-level shield: a small, plain half frame with even temples.
fn budget(p: &mut Parts, skull: Vec3) {
    let s = Surface {
        skull,
        rx: 0.088,
        rz: 0.102,
    };
    let o = mirrored(&[
        (0.0, 0.0200, 0.0005),
        (6.0, 0.0200, -0.0080),
        (12.0, 0.0200, -0.0170),
        (22.0, 0.0195, -0.0195),
        (34.0, 0.0180, -0.0150),
        (47.0, 0.0155, 0.0020),
    ]);
    lens(p, &s, &o);
    bar(p, FRAME, &edge(&s, &o, true, 0.0, 0.0018), 0.0014, false);
    pads(p, &s, -0.002);
    temples(p, &s, 47.0, 0.0148, 0.0019, 0.0019, false);
}

/// Pair `k` of `ocw_core::glasses::PAIRS`, in rest-pose model
/// coordinates round the skull's centre.
pub fn build(k: usize, skull: Vec3) -> Parts {
    let mut p = Parts::new();
    match ocw_core::glasses::PAIRS[k].kind {
        "budget" => budget(&mut p, skull),
        "retro" => retro(&mut p, skull),
        "casual" => casual(&mut p, skull),
        "twin-half" => twin_half(&mut p, skull),
        "shield-half" => shield_half(&mut p, skull),
        "shield-rimless" => shield_rimless(&mut p, skull),
        "shield-full" => shield_full(&mut p, skull),
        kind => unreachable!("no model for the glasses {kind}"),
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rider::skull_centre;
    use crate::rider_split::GLASSES_BUDGET;
    use ocw_core::glasses::PAIRS;

    /// Every pair has a frame and a lens within the budget, is the same
    /// on both sides, sits in front of the eyes, faces outwards and ends
    /// at the ears.
    #[test]
    fn every_pair_is_built_and_within_its_budget() {
        let skull = skull_centre();
        for (k, pair) in PAIRS.iter().enumerate() {
            let p = build(k, skull);
            let n = p.triangles();
            println!("{}: {n} triangles", pair.kind);
            assert!((60..=GLASSES_BUDGET).contains(&n), "{}: {n}", pair.kind);
            let slots: Vec<&str> = p.shapes().map(|(s, _)| s).collect();
            assert!(slots.contains(&FRAME) && slots.contains(&LENS), "{slots:?}");
            let (mut lo, mut hi) = (Vec3::MAX, Vec3::MIN);
            for (slot, s) in p.shapes() {
                for v in &s.positions {
                    let q = Vec3::from(*v) - skull;
                    (lo, hi) = (lo.min(q), hi.max(q));
                }
                if slot == LENS {
                    for [a, b, c] in s.tris() {
                        let out = (b - a).cross(c - a);
                        let from = (a + b + c) / 3.0 - skull;
                        assert!(out.dot(from) > 0.0, "{}: a lens inside out", pair.kind);
                    }
                }
            }
            assert!((lo.x + hi.x).abs() < 1e-4, "{}: lopsided", pair.kind);
            // 130 to 162 mm wide with the temples, in front of the eyes,
            // the ends over the ears.
            assert!((0.065..0.082).contains(&hi.x), "{}: {hi}", pair.kind);
            assert!((-0.122..-0.105).contains(&lo.z), "{}: {lo}", pair.kind);
            assert!((-0.01..0.0).contains(&hi.z), "{}: {hi}", pair.kind);
        }
    }

    /// The pairs differ at a glance: in the lens' area, the frame's area
    /// from the front, how far the lens wraps round the head, or one lens
    /// against two.
    #[test]
    fn the_pairs_differ_in_shape() {
        let skull = skull_centre();
        let shape = |k: usize| {
            let p = build(k, skull);
            let area = |slot: &str| -> f32 {
                p.shapes()
                    .filter(|(s, _)| *s == slot)
                    .flat_map(|(_, s)| s.tris())
                    .map(|[a, b, c]| (b - a).cross(c - a).z.abs() / 2.0 * 1e4)
                    .sum()
            };
            let one = p
                .shapes()
                .filter(|(s, _)| *s == LENS)
                .flat_map(|(_, s)| &s.positions)
                .any(|v| v[0].abs() < 0.004);
            let z: Vec<f32> = p
                .shapes()
                .filter(|(s, _)| *s == LENS)
                .flat_map(|(_, s)| s.positions.iter().map(|v| v[2]))
                .collect();
            let wrap = z.iter().fold(f32::MIN, |a, b| a.max(*b))
                - z.iter().fold(f32::MAX, |a, b| a.min(*b));
            (area(LENS), area(FRAME), one, wrap)
        };
        let all: Vec<(f32, f32, bool, f32)> = (0..PAIRS.len()).map(shape).collect();
        for (i, a) in all.iter().enumerate() {
            println!(
                "{}: lens {:.1} cm2, frame {:.1} cm2",
                PAIRS[i].kind, a.0, a.1
            );
            for (j, b) in all.iter().enumerate().skip(i + 1) {
                let d = (a.0 - b.0).abs() / a.0.max(b.0) + (a.1 - b.1).abs() / a.1.max(b.1);
                let d = d + f32::from(u8::from(a.2 != b.2)) + (a.3 - b.3).abs() / 0.05;
                assert!(d > 0.2, "{} and {}: {d}", PAIRS[i].kind, PAIRS[j].kind);
            }
        }
    }
}
