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
/// `rx` (side) and `rz` (front) `back` m behind the usual place, leaning
/// in towards the cheeks and the brow.
#[derive(Clone, Copy)]
struct Surface {
    skull: Vec3,
    rx: f32,
    rz: f32,
    /// Moved back towards the face (m).
    back: f32,
    /// The radius of the lens' vertical curve (m), for its shading.
    dome: f32,
}

/// The usual vertical curve of a shield (m): a sport lens is part of a
/// torus.
const DOME: f32 = 0.11;

impl Surface {
    fn new(skull: Vec3, rx: f32, rz: f32) -> Self {
        Self {
            skull,
            rx,
            rz,
            back: 0.0,
            dome: DOME,
        }
    }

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
        let axis = self.skull + Vec3::new(0.0, y, -0.012 + self.back);
        (axis + out * r, out)
    }

    /// The point at `deg` and `y` with the lens' normal there: the curve
    /// round the head and the vertical one, so a lens of few triangles is
    /// lit and mirrors like a curved one.
    fn shaded(&self, deg: f32, y: f32) -> (Vec3, Vec3) {
        let (at, _) = self.at(deg, y);
        let (s, c) = deg.to_radians().sin_cos();
        let n = Vec3::new(s / self.rx.powi(2), 0.0, -c / self.rz.powi(2)).normalize();
        (at, n + Vec3::Y * (y / self.dome))
    }
}

/// An edge of a lens: points (degrees, height from the skull's centre in
/// m) from the rider's left to the right.
type Edge = Vec<(f32, f32)>;

/// Metres round the lens per degree (at 0.1 m from the axis).
const M_PER_DEG: f32 = 0.0018;

/// The round curve along `ctrl` (from the middle, or an end, outwards),
/// its corners cut three times (Chaikin).
fn cut_corners(ctrl: &[(f32, f32)]) -> Edge {
    let mut c = ctrl.to_vec();
    for _ in 0..3 {
        let mut next = vec![c[0]];
        for w in c.windows(2) {
            let mix = |k: f32| {
                (
                    w[0].0 + (w[1].0 - w[0].0) * k,
                    w[0].1 + (w[1].1 - w[0].1) * k,
                )
            };
            next.extend([mix(0.25), mix(0.75)]);
        }
        next.push(c[c.len() - 1]);
        c = next;
    }
    c
}

/// The `n` points of `curve` that follow it best: the ends, then always
/// the point farthest from the line so far – many in a corner, few along
/// a straight edge.
fn thinned(curve: &[(f32, f32)], n: usize) -> Edge {
    let m = |p: (f32, f32)| glam::Vec2::new(p.0 * M_PER_DEG, p.1);
    let mut keep = vec![0, curve.len() - 1];
    while keep.len() < n {
        let far = keep
            .windows(2)
            .flat_map(|w| {
                let (a, b) = (m(curve[w[0]]), m(curve[w[1]]));
                let dir = (b - a).normalize_or_zero();
                ((w[0] + 1)..w[1]).map(move |i| (i, (m(curve[i]) - a).perp_dot(dir).abs()))
            })
            .max_by(|a, b| a.1.total_cmp(&b.1));
        let Some((i, _)) = far else { break };
        let at = keep.partition_point(|k| *k < i);
        keep.insert(at, i);
    }
    keep.into_iter().map(|i| curve[i]).collect()
}

/// The edge of a shield round the curve along `half` (its corners from
/// the middle to the rider's right end) with `n` points a side beside the
/// middle one, the same on both sides.
fn mirrored(half: &[(f32, f32)], n: usize) -> Edge {
    // Level through the middle: the first corner's mirror is cut too.
    let mut ctrl = vec![(-half[0].0.max(half[1].0 * 0.5), half[0].1)];
    ctrl.push((half[1].0 * 0.5, half[0].1));
    ctrl.extend(&half[1..]);
    let curve: Edge = std::iter::once((0.0, half[0].1))
        .chain(cut_corners(&ctrl).into_iter().filter(|p| p.0 > 0.01))
        .collect();
    let right = thinned(&curve, n + 1);
    right
        .iter()
        .skip(1)
        .rev()
        .map(|&(d, y)| (-d, y))
        .chain(right.iter().copied())
        .collect()
}

/// The lens' front between its `top` and `bottom` edge: one band of
/// triangles, each edge with its own points.
fn lens(p: &mut Parts, s: &Surface, top: &Edge, bottom: &Edge) {
    let verts: Vec<(Vec3, Vec3)> = top
        .iter()
        .chain(bottom)
        .map(|&(d, y)| s.shaded(d, y))
        .collect();
    let (nt, nb) = (top.len(), bottom.len());
    let (mut i, mut k) = (0, 0);
    let mut tris = Vec::new();
    while i + 1 < nt || k + 1 < nb {
        let (a, b) = (i as u32, (nt + k) as u32);
        // The edge whose next point is the nearer one goes on.
        let up = k + 1 == nb || (i + 1 < nt && top[i + 1].0 <= bottom[k + 1].0);
        if up {
            tris.push([a, a + 1, b]);
            i += 1;
        } else {
            tris.push([a, b + 1, b]);
            k += 1;
        }
    }
    p.slot(LENS).add_shaded(&verts, &tris);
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

/// The points of an edge as a bar `high` m high (half).
fn along(s: &Surface, e: &Edge, high: f32) -> Vec<(Vec3, Vec3, f32)> {
    e.iter()
        .map(|&(d, y)| {
            let (at, out) = s.at(d, y);
            (at, out, high)
        })
        .collect()
}

/// The rim round the whole lens.
fn rim(p: &mut Parts, s: &Surface, top: &Edge, bottom: &Edge, high: f32, thick: f32) {
    let mut path = along(s, top, high);
    path.extend(along(s, bottom, high).into_iter().rev());
    bar(p, FRAME, &path, thick, true);
}

/// A closed rim round a single lens of the outline `path` with its middle
/// at `mid`: the flat front and the outer side, `high` (half) wide and
/// `thick` deep. (Its inner side lies on the lens.)
fn band(p: &mut Parts, path: &[(Vec3, Vec3)], mid: Vec3, high: f32, thick: f32) {
    let n = path.len() as u32;
    let mut verts = Vec::new();
    for &(at, out) in path {
        let away = (at - mid) - out * (at - mid).dot(out);
        let away = away.normalize();
        verts.extend([
            at - away * high + out * thick * 0.7,
            at + away * high + out * thick * 0.7,
            at + away * high * 0.6 - out * thick,
        ]);
    }
    // The way round the lens decides which side is out.
    let turn = (path[1].0 - path[0].0)
        .cross(path[0].0 - mid)
        .dot(path[0].1);
    let mut tris = Vec::new();
    for i in 0..n {
        let (a, b) = (3 * i, 3 * ((i + 1) % n));
        for [x, y] in [[0, 1], [1, 2]] {
            tris.extend([[a + x, b + x, a + y], [a + y, b + x, b + y]]);
        }
    }
    if turn < 0.0 {
        for t in &mut tris {
            t.swap(1, 2);
        }
    }
    p.slot(FRAME).add_smooth(&verts, &tris);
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
    let s = Surface::new(skull, 0.092, 0.104);
    let top = mirrored(
        &[
            (0.0, 0.0235),
            (16.0, 0.0252),
            (38.0, 0.0242),
            (52.0, 0.0195),
        ],
        4,
    );
    let bottom = mirrored(
        &[
            (0.0, -0.0040),
            (5.0, -0.0065),
            (10.5, -0.0265),
            (17.0, -0.0315),
            (32.0, -0.0295),
            (46.0, -0.0235),
            (52.0, -0.0110),
            (52.0, 0.0040),
        ],
        8,
    );
    lens(p, &s, &top, &bottom);
    rim(p, &s, &top, &bottom, 0.0020, 0.0013);
    temples(p, &s, 52.0, 0.0125, 0.0030, 0.0021, false);
}

/// The half-frame shield: a brow bar with vents, the wide lens free
/// below it, pulled down to the cheeks.
fn shield_half(p: &mut Parts, skull: Vec3) {
    let s = Surface::new(skull, 0.092, 0.104);
    let top = mirrored(
        &[
            (0.0, 0.0215),
            (14.0, 0.0250),
            (34.0, 0.0252),
            (52.0, 0.0205),
        ],
        5,
    );
    let bottom = mirrored(
        &[
            (0.0, -0.0035),
            (4.5, -0.0060),
            (9.0, -0.0270),
            (16.0, -0.0335),
            (30.0, -0.0310),
            (45.0, -0.0280),
            (51.0, -0.0120),
            (52.0, 0.0050),
        ],
        13,
    );
    lens(p, &s, &top, &bottom);
    bar(p, FRAME, &along(&s, &top, 0.0025), 0.0015, false);
    vents(p, &s, (22.0, 32.0), (0.0205, 0.0185), 0.0006);
    pads(p, &s, -0.006);
    temples(p, &s, 52.0, 0.0165, 0.0026, 0.0018, true);
}

/// The rimless shield: a sweeping lens without any rim, the thin temples
/// clipped to it, a small nose piece.
fn shield_rimless(p: &mut Parts, skull: Vec3) {
    let s = Surface::new(skull, 0.093, 0.105);
    let top = mirrored(
        &[
            (0.0, 0.0235),
            (10.0, 0.0262),
            (24.0, 0.0272),
            (42.0, 0.0245),
            (53.0, 0.0185),
        ],
        9,
    );
    let bottom = mirrored(
        &[
            (0.0, -0.0025),
            (4.0, -0.0045),
            (8.5, -0.0245),
            (15.0, -0.0350),
            (24.0, -0.0335),
            (38.0, -0.0225),
            (49.0, -0.0090),
            (53.0, -0.0005),
            (53.0, 0.0100),
        ],
        18,
    );
    lens(p, &s, &top, &bottom);
    // The nose piece along the notch.
    let nose: Edge = bottom
        .iter()
        .copied()
        .filter(|(d, y)| d.abs() < 9.0 && *y > -0.021)
        .collect();
    bar(p, FRAME, &along(&s, &nose, 0.0013), 0.0014, false);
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
    let s = Surface::new(skull, 0.090, 0.103);
    let top = thinned(
        &cut_corners(&[
            (6.0, 0.0185),
            (14.0, 0.0225),
            (32.0, 0.0230),
            (51.0, 0.0165),
        ]),
        6,
    );
    let bottom = thinned(
        &cut_corners(&[
            (6.0, 0.0060),
            (6.5, -0.0060),
            (11.5, -0.0205),
            (24.0, -0.0225),
            (39.0, -0.0185),
            (49.0, -0.0050),
            (51.0, 0.0060),
        ]),
        13,
    );
    let flip = |e: &Edge| -> Edge { e.iter().rev().map(|&(d, y)| (-d, y)).collect() };
    let left = flip(&top);
    lens(p, &s, &left, &flip(&bottom));
    lens(p, &s, &top, &bottom);
    let mut brow = along(&s, &left, 0.0017);
    let (at, out) = s.at(0.0, 0.0165);
    brow.push((at, out, 0.0021));
    brow.extend(along(&s, &top, 0.0017));
    bar(p, FRAME, &brow, 0.0014, false);
    pads(p, &s, 0.0);
    temples(p, &s, 51.0, 0.0150, 0.0022, 0.0019, true);
}

/// The retro shield: a big, flat, almost rectangular lens with round
/// lower corners under a thick straight brow, broad flat temples.
fn retro(p: &mut Parts, skull: Vec3) {
    let s = Surface {
        back: 0.003,
        dome: 0.12,
        ..Surface::new(skull, 0.150, 0.104)
    };
    let top: Edge = [-38.5, -30.0, -20.0, -10.0, 0.0, 10.0, 20.0, 30.0, 38.5]
        .map(|d| (d, 0.0215))
        .to_vec();
    let bottom = mirrored(
        &[
            (0.0, -0.0035),
            (4.5, -0.0060),
            (9.0, -0.0290),
            (15.0, -0.0350),
            (26.0, -0.0352),
            (38.5, -0.0350),
            (38.5, -0.0130),
            (38.5, 0.0000),
        ],
        12,
    );
    lens(p, &s, &top, &bottom);
    bar(p, FRAME, &along(&s, &top, 0.0050), 0.0021, false);
    vents(p, &s, (12.0, 20.0), (0.0230, 0.0205), 0.0028);
    vents(p, &s, (24.0, 32.0), (0.0230, 0.0205), 0.0028);
    pads(p, &s, -0.006);
    temples(p, &s, 38.5, 0.0165, 0.0050, 0.0030, false);
}

/// Casual sunglasses: two rounded lenses in a thick plastic frame with
/// little wrap, close to the face, wide temples.
fn casual(p: &mut Parts, skull: Vec3) {
    let s = Surface {
        back: 0.0135,
        ..Surface::new(skull, 0.150, 0.1035)
    };
    // One lens: its middle and the outline round it (degrees, m): wider
    // above than below, one point every 1/16 turn.
    const POINTS: usize = 16;
    let (mid, y) = (18.2, 0.0020);
    for side in [-1.0f32, 1.0] {
        let outline: Vec<(Vec3, Vec3)> = (0..POINTS)
            .map(|k| {
                let a = (k as f32 + 0.5) / POINTS as f32 * std::f32::consts::TAU;
                // A squarish round (a superellipse), narrower below and
                // towards the nose.
                let round = |v: f32| v.signum() * v.abs().powf(0.78);
                let (c, h) = (round(a.sin()), round(a.cos()));
                let wide = if c < 0.0 { 11.6 } else { 13.6 } - 1.4 * (0.5 - 0.5 * h);
                s.at(side * (mid + c * wide), y + h * 0.0195)
            })
            .collect();
        let (centre, front) = s.at(side * mid, y);
        // Each lens is a dome of its own.
        let normal = |q: Vec3| front + (q - centre) / 0.09;
        let mut fan = vec![(centre, front)];
        fan.extend(outline.iter().map(|q| (q.0, normal(q.0))));
        let n = POINTS as u32;
        let tris: Vec<[u32; 3]> = (0..n)
            .map(|k| {
                let (a, b) = (1 + k, 1 + (k + 1) % n);
                if side > 0.0 { [0, a, b] } else { [0, b, a] }
            })
            .collect();
        p.slot(LENS).add_shaded(&fan, &tris);
        band(p, &outline, centre, 0.0024, 0.0018);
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
    let s = Surface::new(skull, 0.088, 0.102);
    let top = mirrored(&[(0.0, 0.0200), (24.0, 0.0200), (47.0, 0.0155)], 4);
    let bottom = mirrored(
        &[
            (0.0, 0.0005),
            (5.0, -0.0015),
            (9.5, -0.0165),
            (17.0, -0.0205),
            (30.0, -0.0195),
            (43.0, -0.0100),
            (47.0, 0.0050),
        ],
        10,
    );
    lens(p, &s, &top, &bottom);
    bar(p, FRAME, &along(&s, &top, 0.0018), 0.0014, false);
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
                    let q = *v - skull;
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
            assert!((-0.122..-0.100).contains(&lo.z), "{}: {lo}", pair.kind);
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
