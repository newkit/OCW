//! The motorbike and its rider (spec 14 Phase 18, 18E *Shapes*; realism
//! plan VS1): a generic standard motorbike with a small cowl – round tyres
//! on cast wheels one sees through, drilled discs, a telescopic fork, a
//! tank with a waist for the knees, a stepped seat, an air-cooled twin with
//! its two pipes, a swing arm with springs and chain – and a rider with the
//! cyclists' measures ([`crate::rider::body`]) in a padded jacket, gloves,
//! boots and a full-face helmet, hands on the grips, feet on the pegs. No
//! make, no model.
//!
//! The faces are flat in the file like every vehicle's; the renderer joins
//! those that meet at less than its crease angle, so a round part needs
//! eight sides or more.

// 0.318 m is a height here, not 1 / pi.
#![allow(clippy::approx_constant)]

use super::*;
use crate::rider::body;

/// Wheel centres over the ground and before / behind the origin (m).
const WHEEL_R: f32 = 0.31;
const AXLE_F: Vec3 = Vec3::new(0.0, WHEEL_R, -0.725);
const AXLE_R: Vec3 = Vec3::new(0.0, WHEEL_R, 0.725);
/// The fork's rake: up the legs from the front axle.
const RAKE: Vec3 = Vec3::new(0.0, 0.9135, 0.4067);
/// The middle of the right grip, and along it to the bar's end.
const GRIP: Vec3 = Vec3::new(0.315, 1.092, -0.31);
const GRIP_END: Vec3 = Vec3::new(0.375, 1.083, -0.279);
/// The right footpeg's middle.
const PEG: Vec3 = Vec3::new(0.205, 0.365, 0.10);
/// Between the rider's hip joints.
const HIPS: Vec3 = Vec3::new(0.0, 0.925, 0.25);

// ---------------------------------------------------------------------
// Rounded shapes.

/// `v` mirrored to the side `x` (made on the right, +1).
fn on(x: f32, v: Vec3) -> Vec3 {
    v3(v.x * x, v.y, v.z)
}

/// A ring of `n` points about `c`: `side · a` and `up · b` (`down` below)
/// on a superellipse (`pow` 2: an ellipse, more: boxier).
#[derive(Clone, Copy)]
struct Oval {
    c: Vec3,
    side: Vec3,
    up: Vec3,
    a: f32,
    b: f32,
    down: f32,
    pow: f32,
}

impl Oval {
    fn point(&self, k: usize, n: usize) -> Vec3 {
        let (s, c) = (k as f32 / n as f32 * TAU).sin_cos();
        let e = |v: f32| v.signum() * v.abs().powf(2.0 / self.pow);
        // (Exactly on the axis: `sin(PI)` is not 0.)
        let (c, s) = (
            if c.abs() < 1e-5 { 0.0 } else { c },
            if s.abs() < 1e-5 { 0.0 } else { s },
        );
        let b = if s < 0.0 { self.down } else { self.b };
        self.c + self.side * (e(c) * self.a) + self.up * (e(s) * b)
    }

    fn ring(&self, n: usize) -> Vec<Vec3> {
        (0..n).map(|k| self.point(k, n)).collect()
    }
}

/// An upright section across the bike at `z` from `y0` to `y1`, `w` to
/// each side of `x`.
fn section(x: f32, z: f32, y0: f32, y1: f32, w: f32, pow: f32) -> Oval {
    let h = 0.5 * (y1 - y0);
    Oval {
        c: v3(x, 0.5 * (y0 + y1), z),
        side: Vec3::X,
        up: Vec3::Y,
        a: w,
        b: h,
        down: h,
        pow,
    }
}

/// The closed surface through `rings` (as many points each), facing out;
/// `slot(i, j)`: the slot of the band after ring `i` at its side `j`.
fn hull(p: &mut Parts, rings: &[Vec<Vec3>], slot: impl Fn(usize, usize) -> &'static str) {
    let n = rings[0].len();
    let last = rings.len() - 1;
    let mut faces: Vec<(&'static str, [Vec3; 3])> = Vec::new();
    for (i, w) in rings.windows(2).enumerate() {
        for j in 0..n {
            let k = (j + 1) % n;
            let s = slot(i, j);
            faces.push((s, [w[0][j], w[0][k], w[1][k]]));
            faces.push((s, [w[0][j], w[1][k], w[1][j]]));
        }
    }
    for j in 1..n - 1 {
        let (a, b) = (&rings[0], &rings[last]);
        faces.push((slot(0, 0), [a[0], a[j + 1], a[j]]));
        faces.push((slot(last - 1, 0), [b[0], b[j], b[j + 1]]));
    }
    let o = rings[0][0];
    debug_assert!(
        faces.iter().all(|(_, t)| t.iter().all(|v| v.is_finite())),
        "a ring without a direction"
    );
    let volume: f32 = faces
        .iter()
        .map(|(_, t)| (t[0] - o).dot((t[1] - o).cross(t[2] - o)))
        .sum();
    for (s, [a, b, c]) in faces {
        if volume < 0.0 {
            tri(p.slot(s), a, c, b);
        } else {
            tri(p.slot(s), a, b, c);
        }
    }
}

fn hull_of(p: &mut Parts, slot: &'static str, ovals: &[Oval], n: usize) {
    let rings: Vec<_> = ovals.iter().map(|o| o.ring(n)).collect();
    hull(p, &rings, |_, _| slot);
}

/// The rings of a limb or pipe along `path`, each (half width towards
/// `side`, half depth).
fn along(path: &[Vec3], half: &[(f32, f32)], side: Vec3) -> Vec<Oval> {
    let last = path.len() - 1;
    path.iter()
        .enumerate()
        .map(|(i, &c)| {
            let before = (c - path[i.max(1) - 1]).normalize_or_zero();
            let after = (path[(i + 1).min(last)] - c).normalize_or_zero();
            let t = (before + after).normalize_or(before);
            let u = (side - t * side.dot(t)).normalize();
            let (a, b) = half[i.min(half.len() - 1)];
            Oval {
                c,
                side: u,
                up: t.cross(u),
                a,
                b,
                down: b,
                pow: 2.0,
            }
        })
        .collect()
}

/// A round pipe of radius `r` along `path`.
fn pipe(p: &mut Parts, slot: &'static str, path: &[Vec3], r: f32, n: usize) {
    let side = perp(path[path.len() - 1] - path[0]);
    hull_of(p, slot, &along(path, &[(r, r)], side), n);
}

/// A surface turned about X through `c` along `prof` (x, radius): out
/// where x grows, towards the axis where it falls. No caps.
fn turned(p: &mut Parts, slot: &'static str, c: Vec3, prof: &[(f32, f32)], n: u32) {
    let l = Lathe::new(c, Vec3::X, Vec3::Y, n);
    for w in prof.windows(2) {
        for j in 0..n {
            let q = |(x, r): (f32, f32), j: u32| l.point(x, r, 0.0, j % n);
            let (a, b, c, d) = (q(w[0], j), q(w[0], j + 1), q(w[1], j + 1), q(w[1], j));
            tri(p.slot(slot), a, b, c);
            tri(p.slot(slot), a, c, d);
        }
    }
}

/// A flat ring about X at `x`, its face towards `side`.
fn disc(p: &mut Parts, slot: &'static str, c: Vec3, x: f32, side: f32, r: [f32; 2], n: u32) {
    let prof = if side > 0.0 {
        [(x, r[1]), (x, r[0])]
    } else {
        [(x, r[0]), (x, r[1])]
    };
    turned(p, slot, c, &prof, n);
}

/// A strip bent round a wheel at `c` (a mudguard): radius `r`, from angle
/// `from` to `to` (0 up, + to the front), `w` to each side, its edges
/// `lip` lower.
#[allow(clippy::too_many_arguments)]
fn guard(
    p: &mut Parts,
    slot: &'static str,
    c: Vec3,
    r: f32,
    a: [f32; 2],
    w: f32,
    lip: f32,
    steps: usize,
) {
    let rings: Vec<Vec<Vec3>> = (0..=steps)
        .map(|k| {
            let t = k as f32 / steps as f32;
            // Narrower towards its ends.
            let w = w * (1.0 - 0.25 * (2.0 * t - 1.0).powi(4));
            let (s, co) = (a[0] + (a[1] - a[0]) * t).sin_cos();
            let q = |x: f32, r: f32| c + v3(x, co * r, -s * r);
            vec![
                q(-w, r - lip),
                q(-0.72 * w, r - 0.25 * lip),
                q(0.0, r),
                q(0.72 * w, r - 0.25 * lip),
                q(w, r - lip),
                q(0.72 * w, r - 0.25 * lip - 0.006),
                q(0.0, r - 0.006),
                q(-0.72 * w, r - 0.25 * lip - 0.006),
            ]
        })
        .collect();
    hull(p, &rings, |_, _| slot);
}

// ---------------------------------------------------------------------
// The motorbike.

pub(super) fn motorbike(b: &mut Build) {
    b.paint("body", 0x2B4F7A);
    if b.far() {
        far_bike(b);
    } else {
        near_bike(b);
    }
    lamps(b);
    if b.far() {
        far_rider(b);
    } else {
        near_rider(b);
    }
}

/// A cast wheel: a round tyre `w` to each side, the rim's bed, five double
/// spokes, the hub.
fn cast_wheel(p: &mut Parts, c: Vec3, w: f32) {
    const N: u32 = 24;
    let bead = 0.70 * w;
    turned(
        p,
        "tyre",
        c,
        &[
            (-bead, 0.218),
            (-w, 0.260),
            (-0.80 * w, 0.293),
            (-0.32 * w, WHEEL_R),
            (0.32 * w, WHEEL_R),
            (0.80 * w, 0.293),
            (w, 0.260),
            (bead, 0.218),
        ],
        N,
    );
    turned(
        p,
        "rim",
        c,
        &[
            (bead, 0.222),
            (0.75 * bead, 0.197),
            (-0.75 * bead, 0.197),
            (-bead, 0.222),
        ],
        N,
    );
    turned(
        p,
        "rim",
        c,
        &[
            (-0.055, 0.0),
            (-0.055, 0.030),
            (-0.030, 0.046),
            (0.030, 0.046),
            (0.055, 0.030),
            (0.055, 0.0),
        ],
        8,
    );
    for k in 0..10 {
        let mid = TAU * (k / 2) as f32 / 5.0;
        let turn = if k % 2 == 0 { -1.0 } else { 1.0 };
        let at = |r: f32, off: f32, x: f32, h: f32| {
            let (s, co) = (mid + turn * off).sin_cos();
            let (out, across) = (v3(0.0, co, s), v3(0.0, -s, co));
            [(x, h), (-x, h), (-x, -h), (x, -h)]
                .map(|(x, h)| c + out * r + across * h + Vec3::X * x)
        };
        let (a, b) = (
            at(0.040, 0.30, 0.022, 0.010),
            at(0.200, 0.16, 0.014, 0.0075),
        );
        let axis = (b[0] - a[0]).normalize();
        for j in 0..4 {
            let q = [a[j], a[(j + 1) % 4], b[(j + 1) % 4], b[j]];
            let mid_in = (a[0] + a[2] + b[0] + b[2]) / 4.0;
            let m = (q[0] + q[1] + q[2] + q[3]) / 4.0 - mid_in;
            poly(p.slot("rim"), &q, m - axis * m.dot(axis));
        }
    }
}

/// A brake disc on five arms, seen from both sides.
fn brake_disc(p: &mut Parts, c: Vec3, x: f32, r: [f32; 2]) {
    for side in [-1.0, 1.0] {
        disc(p, "metal", c, x + 0.002 * side, side, r, 22);
    }
    let side = x.signum();
    for k in 0..5 {
        let (s, co) = (TAU * k as f32 / 5.0).sin_cos();
        let (out, across) = (v3(0.0, co, s), v3(0.0, -s, co));
        let q = |r: f32, h: f32| c + v3(x + 0.004 * side, 0.0, 0.0) + out * r + across * h;
        poly(
            p.slot("rim"),
            &[
                q(0.035, 0.010),
                q(r[0] + 0.012, 0.007),
                q(r[0] + 0.012, -0.007),
                q(0.035, -0.010),
            ],
            Vec3::X * side,
        );
    }
}

fn near_bike(b: &mut Build) {
    b.node("wheel_front", ROOT, AXLE_F);
    b.node("wheel_rear", ROOT, AXLE_R);
    let p = b.on("wheel_front");
    cast_wheel(p, AXLE_F, 0.060);
    sides(|x| brake_disc(p, AXLE_F, 0.068 * x, [0.108, 0.158]));
    let p = b.on("wheel_rear");
    cast_wheel(p, AXLE_R, 0.088);
    brake_disc(p, AXLE_R, 0.098, [0.075, 0.120]);
    for side in [-1.0, 1.0] {
        disc(
            p,
            "metal",
            AXLE_R,
            -0.104 + 0.002 * side,
            side,
            [0.040, 0.100],
            16,
        );
    }

    let p = b.root();
    front_end(p);
    bars(p);
    tank_and_seat(p);
    frame(p);
    engine(p);
    exhaust(p);
    rear_end(p);
}

/// The fork, its clamps and calipers, the mudguard, the cowl with its
/// screen and instruments.
fn front_end(p: &mut Parts) {
    sides(|x| {
        let leg = |s: f32| AXLE_F + v3(0.103 * x, 0.0, 0.0) + RAKE * s;
        pipe(p, "chrome", &[leg(0.34), leg(0.775)], 0.0205, 8);
        hull_of(
            p,
            "metal",
            &along(
                &[leg(-0.035), leg(-0.015), leg(0.35)],
                &[(0.014, 0.014), (0.026, 0.026), (0.029, 0.029)],
                Vec3::X,
            ),
            8,
        );
        // The caliper behind the leg, the mudguard's stay.
        let at = leg(0.135) + v3(-0.022 * x, 0.0, 0.052);
        let turn = Quat::from_rotation_x(0.42);
        obox(p, all("trim"), at, v3(0.024, 0.048, 0.022), turn);
        obox(
            p,
            all("metal"),
            at + v3(0.012 * x, 0.0, 0.004),
            v3(0.016, 0.034, 0.024),
            turn,
        );
        obox(
            p,
            all("body"),
            leg(0.30) + v3(-0.030 * x, 0.0, -0.008),
            v3(0.010, 0.030, 0.026),
            turn,
        );
    });
    let turn = Quat::from_rotation_x(0.42);
    for (s, h) in [(0.525, 0.020), (0.745, 0.014)] {
        obox(
            p,
            all("trim"),
            AXLE_F + RAKE * s + v3(0.0, 0.0, 0.012),
            v3(0.130, h, 0.040),
            turn,
        );
    }
    pipe(
        p,
        "trim",
        &[AXLE_F - Vec3::X * 0.125, AXLE_F + Vec3::X * 0.125],
        0.011,
        6,
    );
    guard(p, "body", AXLE_F, 0.333, [-1.15, 0.62], 0.071, 0.030, 7);

    // The cowl round the headlamp, open behind.
    let cowl = |z: f32, y: f32, a: f32, up: f32, down: f32, pow: f32| Oval {
        c: v3(0.0, y, z),
        side: Vec3::X,
        up: Vec3::Y,
        a,
        b: up,
        down,
        pow,
    };
    let rings: Vec<_> = [
        cowl(-0.655, 0.905, 0.086, 0.086, 0.086, 2.0),
        cowl(-0.668, 0.905, 0.097, 0.097, 0.097, 2.0),
        cowl(-0.655, 0.906, 0.113, 0.119, 0.108, 2.1),
        cowl(-0.600, 0.908, 0.143, 0.162, 0.122, 2.2),
        cowl(-0.530, 0.910, 0.166, 0.196, 0.122, 2.3),
        cowl(-0.470, 0.912, 0.172, 0.205, 0.105, 2.3),
        cowl(-0.475, 0.912, 0.155, 0.188, 0.090, 2.3),
    ]
    .iter()
    .map(|o| o.ring(18))
    .collect();
    hull(
        p,
        &rings,
        |i, _| if i == 0 || i == 5 { "trim" } else { "body" },
    );
    // The low screen: a bent pane from the cowl's brow.
    let rows = [
        (0.962, -0.606, 0.122),
        (1.090, -0.572, 0.138),
        (1.180, -0.522, 0.122),
        (1.232, -0.486, 0.084),
    ];
    let pane = |thick: f32| -> Vec<Vec<Vec3>> {
        rows.iter()
            .map(|&(y, z, w)| {
                (0..=6)
                    .map(|k| {
                        let u = k as f32 / 3.0 - 1.0;
                        v3(u * w, y - 0.02 * u * u, z + 0.075 * u * u + thick)
                    })
                    .collect()
            })
            .collect()
    };
    let (outer, inner) = (pane(0.0), pane(0.006));
    let rings: Vec<Vec<Vec3>> = outer
        .iter()
        .zip(&inner)
        .map(|(o, i)| o.iter().chain(i.iter().rev()).copied().collect())
        .collect();
    hull(p, &rings, |_, _| "glass");
    // Two round clocks.
    sides(|x| {
        let l = Lathe::new(
            v3(0.058 * x, 1.075, -0.455),
            v3(0.0, 0.80, 0.60),
            Vec3::X,
            10,
        );
        l.draw(
            p,
            &[
                (-0.035, 0.030, 0.0),
                (0.0, 0.046, 0.0),
                (0.012, 0.046, 0.0),
                (0.012, 0.039, 0.0),
            ],
            |i, _| if i == 2 { "chrome" } else { "trim" },
            "glass",
        );
    });
}

/// The handlebar with its grips, levers, switches and mirrors.
fn bars(p: &mut Parts) {
    let bend = [
        v3(0.055, 1.045, -0.392),
        v3(0.130, 1.080, -0.394),
        v3(0.205, 1.104, -0.368),
        v3(0.255, 1.101, -0.341),
    ];
    let path: Vec<Vec3> = bend
        .iter()
        .rev()
        .map(|&q| on(-1.0, q))
        .chain(bend)
        .collect();
    pipe(p, "chrome", &path, 0.0125, 8);
    obox(
        p,
        all("trim"),
        v3(0.0, 1.040, -0.395),
        v3(0.045, 0.022, 0.022),
        Quat::IDENTITY,
    );
    sides(|x| {
        let at = |v: Vec3| on(x, v);
        pipe(p, "trim", &[at(bend[3]), at(GRIP_END)], 0.0175, 10);
        pipe(
            p,
            "metal",
            &[at(GRIP_END), at(GRIP_END + v3(0.020, -0.003, 0.010))],
            0.015,
            6,
        );
        // Switches and the lever's perch, the lever before the fingers.
        obox(
            p,
            all("trim"),
            at(v3(0.238, 1.106, -0.352)),
            v3(0.024, 0.021, 0.024),
            Quat::from_rotation_y(-0.45 * x),
        );
        pipe(
            p,
            "metal",
            &[
                at(v3(0.236, 1.103, -0.385)),
                at(v3(0.300, 1.090, -0.372)),
                at(v3(0.372, 1.078, -0.332)),
            ],
            0.0065,
            6,
        );
        // The mirror on its stalk, its glass to the rider.
        pipe(
            p,
            "trim",
            &[
                at(v3(0.228, 1.115, -0.362)),
                at(v3(0.255, 1.195, -0.385)),
                at(v3(0.312, 1.262, -0.372)),
            ],
            0.0065,
            6,
        );
        let mirror = |z: f32, k: f32| Oval {
            c: at(v3(0.330, 1.292, z)),
            side: Vec3::X,
            up: Vec3::Y,
            a: 0.063 * k,
            b: 0.040 * k,
            down: 0.036 * k,
            pow: 2.8,
        };
        let rings: Vec<_> = [
            mirror(-0.398, 0.55),
            mirror(-0.380, 0.95),
            mirror(-0.356, 1.0),
        ]
        .iter()
        .map(|o| o.ring(10))
        .collect();
        hull(p, &rings, |_, _| "trim");
        let face: Vec<Vec3> = mirror(-0.3545, 0.90).ring(10);
        poly(p.slot("glass"), &face, Vec3::Z);
    });
}

/// The tank with its waist, the stepped seat, the tail and side panels.
fn tank_and_seat(p: &mut Parts) {
    hull_of(
        p,
        "body",
        &[
            section(0.0, -0.418, 0.880, 0.945, 0.050, 2.0),
            section(0.0, -0.395, 0.820, 0.985, 0.105, 2.3),
            section(0.0, -0.310, 0.770, 1.028, 0.146, 2.5),
            section(0.0, -0.205, 0.752, 1.045, 0.156, 2.6),
            section(0.0, -0.115, 0.750, 1.034, 0.142, 2.5),
            section(0.0, -0.030, 0.756, 1.000, 0.112, 2.4),
            section(0.0, 0.050, 0.768, 0.946, 0.090, 2.3),
            section(0.0, 0.110, 0.780, 0.890, 0.078, 2.2),
            section(0.0, 0.130, 0.805, 0.865, 0.050, 2.0),
        ],
        16,
    );
    // The filler cap.
    Lathe::new(v3(0.0, 1.040, -0.205), Vec3::Y, Vec3::Z, 14).draw(
        p,
        &[(0.0, 0.040, 0.0), (0.009, 0.038, 0.0), (0.013, 0.028, 0.0)],
        |_, _| "chrome",
        "chrome",
    );
    hull_of(
        p,
        "trim",
        &[
            section(0.0, 0.075, 0.795, 0.868, 0.066, 2.4),
            section(0.0, 0.110, 0.780, 0.862, 0.090, 2.6),
            section(0.0, 0.220, 0.768, 0.838, 0.136, 3.0),
            section(0.0, 0.340, 0.768, 0.842, 0.150, 3.0),
            section(0.0, 0.430, 0.780, 0.872, 0.142, 2.8),
            section(0.0, 0.490, 0.790, 0.905, 0.130, 2.8),
            section(0.0, 0.620, 0.800, 0.912, 0.122, 2.8),
            section(0.0, 0.725, 0.812, 0.900, 0.092, 2.6),
            section(0.0, 0.755, 0.830, 0.878, 0.055, 2.2),
        ],
        12,
    );
    hull_of(
        p,
        "body",
        &[
            section(0.0, 0.370, 0.735, 0.790, 0.120, 2.6),
            section(0.0, 0.620, 0.755, 0.838, 0.124, 2.6),
            section(0.0, 0.780, 0.782, 0.868, 0.098, 2.6),
            section(0.0, 0.880, 0.805, 0.872, 0.074, 2.6),
            section(0.0, 0.905, 0.815, 0.862, 0.064, 2.6),
        ],
        12,
    );
    // The side panels: a rounded triangle between the frame's tubes.
    sides(|x| {
        let outline = [
            [0.085, 0.752],
            [0.240, 0.762],
            [0.395, 0.748],
            [0.372, 0.690],
            [0.300, 0.604],
            [0.235, 0.575],
            [0.165, 0.590],
            [0.110, 0.660],
        ];
        let mid = [0.235, 0.685];
        let ring = |at: f32, k: f32| -> Vec<Vec3> {
            outline
                .iter()
                .map(|q| {
                    v3(
                        x * at,
                        mid[1] + (q[1] - mid[1]) * k,
                        mid[0] + (q[0] - mid[0]) * k,
                    )
                })
                .collect()
        };
        hull(
            p,
            &[
                ring(0.090, 1.0),
                ring(0.128, 1.0),
                ring(0.140, 0.90),
                ring(0.146, 0.60),
            ],
            |_, _| "body",
        );
    });
}

/// The frame's tubes: the spine, the cradle, the seat's rails, the pegs and
/// the folded side stand.
fn frame(p: &mut Parts) {
    sides(|x| {
        let at = |a: f32, y: f32, z: f32| v3(a * x, y, z);
        pipe(
            p,
            "trim",
            &[
                at(0.025, 0.930, -0.430),
                at(0.100, 0.755, -0.240),
                at(0.122, 0.735, 0.020),
                at(0.128, 0.560, 0.150),
                at(0.122, 0.330, 0.200),
            ],
            0.019,
            6,
        );
        pipe(
            p,
            "trim",
            &[
                at(0.030, 0.840, -0.462),
                at(0.100, 0.560, -0.372),
                at(0.118, 0.300, -0.300),
                at(0.118, 0.205, -0.200),
                at(0.118, 0.205, 0.120),
                at(0.122, 0.330, 0.200),
            ],
            0.016,
            6,
        );
        pipe(
            p,
            "trim",
            &[at(0.115, 0.735, 0.060), at(0.110, 0.760, 0.640)],
            0.014,
            6,
        );
        pipe(
            p,
            "trim",
            &[at(0.126, 0.500, 0.180), at(0.112, 0.745, 0.480)],
            0.012,
            6,
        );
        // The peg, its bracket and the pedal before it.
        let peg = on(x, PEG);
        pipe(
            p,
            "trim",
            &[
                peg - v3(0.075 * x, 0.0, 0.0),
                peg + v3(0.050 * x, 0.004, 0.0),
            ],
            0.0115,
            6,
        );
        pipe(
            p,
            "metal",
            &[at(0.125, 0.330, 0.190), peg - v3(0.070 * x, 0.0, 0.0)],
            0.012,
            6,
        );
        pipe(
            p,
            "metal",
            &[
                at(0.150, 0.350, 0.085),
                at(0.168, 0.335, -0.045),
                at(0.215, 0.338, -0.052),
            ],
            0.007,
            6,
        );
    });
    // On the left, along the cradle.
    pipe(
        p,
        "metal",
        &[
            v3(-0.135, 0.215, 0.030),
            v3(-0.150, 0.190, 0.160),
            v3(-0.156, 0.196, 0.290),
            v3(-0.180, 0.190, 0.310),
        ],
        0.010,
        6,
    );
}

/// An air-cooled twin leaning forward: the case with its covers, finned
/// cylinders, the head, the carburettors.
fn engine(p: &mut Parts) {
    hull_of(
        p,
        "metal",
        &[
            section(0.0, -0.270, 0.265, 0.400, 0.115, 3.0),
            section(0.0, -0.220, 0.200, 0.460, 0.144, 3.8),
            section(0.0, 0.110, 0.205, 0.450, 0.144, 4.0),
            section(0.0, 0.165, 0.260, 0.400, 0.120, 3.0),
        ],
        12,
    );
    for (x, z, y, r) in [
        (1.0, -0.010, 0.318, 0.092),
        (-1.0, -0.130, 0.330, 0.074),
        (-1.0, 0.075, 0.345, 0.050),
    ] {
        let l = Lathe::new(v3(0.135 * x, y, z), Vec3::X * x, Vec3::Y, 12);
        l.draw(
            p,
            &[(0.0, r, 0.0), (0.026, r, 0.0), (0.038, 0.80 * r, 0.0)],
            |i, _| if i == 0 { "metal" } else { "chrome" },
            "metal",
        );
    }
    // The cylinders' axis.
    let up = v3(0.0, 0.970, -0.243);
    let foot = v3(0.0, 0.440, -0.130);
    let turn = Quat::from_rotation_x(-0.2455);
    obox(
        p,
        all("trim"),
        foot + up * 0.105,
        v3(0.112, 0.110, 0.066),
        turn,
    );
    let plate = |p: &mut Parts, slot, at: f32, h: f32, w: f32, d: f32| {
        let rings: Vec<_> = [-h, h]
            .iter()
            .map(|dy| {
                Oval {
                    c: foot + up * (at + dy),
                    side: Vec3::X,
                    up: Vec3::X.cross(up),
                    a: w,
                    b: d,
                    down: d,
                    pow: 5.0,
                }
                .ring(10)
            })
            .collect();
        hull(p, &rings, |_, _| slot);
    };
    for k in 0..5 {
        plate(p, "metal", 0.036 + 0.029 * k as f32, 0.0045, 0.142, 0.094);
    }
    plate(p, "metal", 0.198, 0.022, 0.134, 0.086);
    plate(p, "chrome", 0.236, 0.017, 0.120, 0.062);
    sides(|x| {
        // The carburettor behind each cylinder, and its trumpet.
        let q = foot + up * 0.185;
        pipe(
            p,
            "trim",
            &[q + v3(0.068 * x, 0.0, 0.070), v3(0.068 * x, 0.625, 0.080)],
            0.032,
            8,
        );
    });
    obox(
        p,
        all("trim"),
        v3(0.0, 0.640, 0.150),
        v3(0.088, 0.085, 0.100),
        Quat::IDENTITY,
    );
}

/// Two pipes from the head, one under the engine to the other's silencer.
fn exhaust(p: &mut Parts) {
    let right = [
        v3(0.068, 0.600, -0.255),
        v3(0.070, 0.588, -0.335),
        v3(0.072, 0.520, -0.385),
        v3(0.074, 0.360, -0.362),
        v3(0.078, 0.215, -0.275),
        v3(0.092, 0.168, -0.150),
        v3(0.126, 0.170, 0.080),
        v3(0.178, 0.222, 0.270),
    ];
    let left = [
        v3(-0.068, 0.600, -0.255),
        v3(-0.070, 0.588, -0.335),
        v3(-0.072, 0.520, -0.385),
        v3(-0.074, 0.360, -0.362),
        v3(-0.072, 0.215, -0.275),
        v3(-0.040, 0.168, -0.150),
        v3(0.040, 0.166, 0.020),
        v3(0.130, 0.182, 0.160),
    ];
    pipe(p, "chrome", &right, 0.0195, 8);
    pipe(p, "chrome", &left, 0.0195, 8);
    let (a, b) = (v3(0.172, 0.214, 0.245), v3(0.226, 0.372, 0.800));
    let q = |t: f32| a.lerp(b, t);
    let rings: Vec<_> = along(
        &[q(0.0), q(0.14), q(0.90), q(0.97), q(0.955)],
        &[
            (0.021, 0.021),
            (0.040, 0.046),
            (0.043, 0.049),
            (0.034, 0.040),
            (0.020, 0.024),
        ],
        Vec3::X,
    )
    .iter()
    .map(|o| o.ring(12))
    .collect();
    hull(p, &rings, |i, _| if i >= 3 { "trim" } else { "chrome" });
    // Its hanger.
    pipe(
        p,
        "trim",
        &[v3(0.170, 0.330, 0.540), v3(0.128, 0.510, 0.330)],
        0.009,
        6,
    );
}

/// The swing arm, the springs, the chain, the rear mudguard with the
/// number plate and the lamps' stalks.
fn rear_end(p: &mut Parts) {
    sides(|x| {
        let beam = |z: f32, y: f32, at: f32, h: f32| section(at * x, z, y - h, y + h, 0.014, 5.0);
        hull_of(
            p,
            "metal",
            &[
                beam(0.170, 0.372, 0.112, 0.026),
                beam(0.450, 0.345, 0.132, 0.026),
                beam(0.775, 0.310, 0.134, 0.021),
            ],
            8,
        );
        let (a, b) = (v3(0.158 * x, 0.345, 0.640), v3(0.142 * x, 0.728, 0.520));
        let coil = [0.14, 0.18, 0.78, 0.82].map(|k| a.lerp(b, k));
        let wire = [
            (0.017, 0.017),
            (0.026, 0.026),
            (0.026, 0.026),
            (0.017, 0.017),
        ];
        hull_of(p, "chrome", &along(&coil, &wire, Vec3::X), 8);
        pipe(p, "trim", &[a, b], 0.013, 6);
    });
    pipe(
        p,
        "trim",
        &[AXLE_R - Vec3::X * 0.158, AXLE_R + Vec3::X * 0.158],
        0.012,
        6,
    );
    // The chain's runs over the sprocket, its guard.
    for (y0, y1) in [(0.398, 0.411), (0.318, 0.211)] {
        let c = slab(-0.007, 0.007, 0.0, 0.006, -0.007, 0.007, 0.014, 0.006);
        let (f, r) = (v3(-0.104, y0, 0.110), v3(-0.104, y1, 0.735));
        let c = c.map(|q| v3(q.x, q.y - 0.007, 0.0) + if q.z < 0.0 { f } else { r });
        hexa(p, all("trim"), &c);
    }
    hull_of(
        p,
        "trim",
        &[
            section(-0.108, 0.330, 0.408, 0.430, 0.016, 5.0),
            section(-0.108, 0.560, 0.424, 0.446, 0.016, 5.0),
            section(-0.108, 0.740, 0.420, 0.436, 0.012, 5.0),
        ],
        8,
    );
    guard(p, "trim", AXLE_R, 0.345, [-1.05, 0.55], 0.092, 0.020, 6);
    // From the tail down to the plate.
    let c = slab(0.930, 0.942, 0.585, 0.045, 0.835, 0.885, 0.815, 0.055);
    hexa(p, all("trim"), &c);
    obox(
        p,
        all("plate"),
        v3(0.0, 0.640, 0.946),
        v3(0.100, 0.060, 0.004),
        Quat::from_rotation_x(-0.20),
    );
    sides(|x| {
        pipe(
            p,
            "trim",
            &[v3(0.020 * x, 0.762, 0.895), v3(0.112 * x, 0.766, 0.895)],
            0.008,
            6,
        );
        pipe(
            p,
            "trim",
            &[v3(0.140 * x, 0.880, -0.560), v3(0.196 * x, 0.882, -0.566)],
            0.008,
            6,
        );
    });
}

/// The headlamp in its cowl, the rear lamp in the tail, four indicators on
/// their stalks.
fn lamps(b: &mut Build) {
    let head = v3(0.0, 0.905, -0.662);
    let brake = v3(0.0, 0.838, 0.910);
    if b.far() {
        b.lamp(
            "light_head",
            ROOT,
            "light_head",
            head,
            v3(0.075, 0.075, 0.012),
            -Vec3::Z,
        );
        b.lamp(
            "light_brake",
            ROOT,
            "light_brake",
            brake,
            v3(0.050, 0.020, 0.010),
            Vec3::Z,
        );
    } else {
        // A domed glass; a wide lens that follows the tail's end.
        Lathe::new(head, -Vec3::Z, Vec3::Y, 16).draw(
            b.part("light_head", ROOT, head),
            &[
                (-0.012, 0.0, 0.0),
                (-0.012, 0.087, 0.0),
                (0.002, 0.070, 0.0),
                (0.012, 0.0, 0.0),
            ],
            |_, _| "light_head",
            "light_head",
        );
        let lens = |z: f32, k: f32| {
            section(
                0.0,
                brake.z + z,
                brake.y - 0.022 * k,
                brake.y + 0.022 * k,
                0.058 * k,
                3.0,
            )
        };
        hull_of(
            b.part("light_brake", ROOT, brake),
            "light_brake",
            &[lens(-0.012, 1.0), lens(0.004, 1.0), lens(0.012, 0.75)],
            10,
        );
    }
    sides(|x| {
        for (end, at, facing) in [
            ("f", v3(0.218 * x, 0.883, -0.570), -Vec3::Z),
            ("r", v3(0.136 * x, 0.767, 0.895), Vec3::Z),
        ] {
            let name = format!("light_indicator_{end}{}", lr(x));
            if b.far() {
                b.lamp(
                    &name,
                    ROOT,
                    "light_indicator",
                    at,
                    v3(0.026, 0.020, 0.02),
                    facing,
                );
                continue;
            }
            Lathe::new(at, facing, Vec3::Y, 8).squash(0.8, 1.15).draw(
                b.part(&name, ROOT, at),
                &[
                    (-0.028, 0.012, 0.0),
                    (0.010, 0.023, 0.0),
                    (0.022, 0.012, 0.0),
                ],
                |_, _| "light_indicator",
                "light_indicator",
            );
        }
    });
}

/// The bike from [`crate::kinds`]' far distance: its silhouette.
fn far_bike(b: &mut Build) {
    let p = b.root();
    for (c, w) in [(AXLE_F, 0.055), (AXLE_R, 0.075)] {
        wheel(p, c, 1.0, WHEEL_R, 2.0 * w, 9, false);
        for side in [-1.0, 1.0] {
            disc(p, "rim", c, side * (w + 0.004), side, [0.150, 0.215], 7);
        }
    }
    hull_of(
        p,
        "body",
        &[
            section(0.0, -0.410, 0.840, 0.970, 0.080, 2.0),
            section(0.0, -0.210, 0.752, 1.045, 0.156, 2.4),
            section(0.0, 0.110, 0.780, 0.880, 0.078, 2.0),
        ],
        8,
    );
    hull_of(
        p,
        "body",
        &[
            section(0.0, -0.655, 0.80, 1.01, 0.100, 2.0),
            section(0.0, -0.480, 0.80, 1.12, 0.170, 2.0),
        ],
        8,
    );
    hexa(
        p,
        all("trim"),
        &slab(0.08, 0.74, 0.770, 0.12, 0.10, 0.74, 0.880, 0.12),
    );
    hexa(
        p,
        all("body"),
        &slab(0.40, 0.90, 0.735, 0.10, 0.40, 0.90, 0.850, 0.07),
    );
    hexa(
        p,
        all("metal"),
        &slab(-0.25, 0.15, 0.210, 0.14, -0.27, 0.15, 0.700, 0.13),
    );
    hexa(
        p,
        all("glass"),
        &slab(-0.60, -0.58, 1.02, 0.13, -0.49, -0.48, 1.23, 0.09),
    );
    sides(|x| {
        rod(
            p,
            "chrome",
            AXLE_F + v3(0.10 * x, 0.0, 0.0),
            AXLE_F + v3(0.10 * x, 0.0, 0.0) + RAKE * 0.75,
            0.026,
            3,
        );
    });
    rod(
        p,
        "chrome",
        v3(0.172, 0.214, 0.245),
        v3(0.226, 0.372, 0.800),
        0.05,
        4,
    );
}

// ---------------------------------------------------------------------
// The rider.

/// The torso's lean to the bars (rad).
const LEAN: f32 = 0.40;

/// The rider's joints on the right side.
struct Joints {
    /// The lower back, up the spine, out of the chest.
    back: Vec3,
    spine: Vec3,
    chest: Vec3,
    shoulder: Vec3,
    elbow: Vec3,
    wrist: Vec3,
    hip: Vec3,
    knee: Vec3,
    ankle: Vec3,
}

/// The middle joint of a limb of the lengths `a` and `b` from `from` to
/// `to`, bent towards `hint`.
fn bent(from: Vec3, to: Vec3, a: f32, b: f32, hint: Vec3) -> Vec3 {
    let d = to - from;
    let l = d.length().min(a + b - 1e-3);
    let t = d.normalize();
    let k = (a * a - b * b + l * l) / (2.0 * l);
    let out = (hint - t * hint.dot(t)).normalize();
    from + t * k + out * (a * a - k * k).max(0.0).sqrt()
}

fn joints() -> Joints {
    let (s, c) = LEAN.sin_cos();
    let (spine, chest) = (v3(0.0, c, -s), v3(0.0, -s, -c));
    let back = HIPS + Vec3::from(body::TORSO_PIVOT);
    let shoulder = back + spine * body::SHOULDER_HEIGHT + Vec3::X * body::SHOULDER_HALF_WIDTH;
    let grip = (GRIP - GRIP_END).normalize();
    // The wrist behind the grip, square to it.
    let wrist = GRIP + (v3(0.0, 0.25, 1.0) - grip * grip.z).normalize() * body::HAND;
    let hip = HIPS + Vec3::X * body::HIP_HALF_WIDTH;
    // The peg under the ball of the foot.
    let ankle = PEG + v3(0.0, 0.0115, 0.0) - Vec3::from(body::CLEAT) * v3(1.0, 1.0, 0.75);
    Joints {
        back,
        spine,
        chest,
        shoulder,
        elbow: bent(
            shoulder,
            wrist,
            body::UPPER_ARM,
            body::FOREARM,
            v3(0.75, -0.65, 0.15),
        ),
        wrist,
        hip,
        knee: bent(hip, ankle, body::THIGH, body::SHIN, v3(0.24, 0.10, -1.0)),
        ankle,
    }
}

/// A section of the jacket or the trousers' seat at `s` up the spine.
fn girth(j: &Joints, s: f32, w: f32, front: f32, back: f32, pow: f32) -> Oval {
    Oval {
        c: j.back + j.spine * s,
        side: Vec3::X,
        up: j.chest,
        a: w,
        b: front,
        down: back,
        pow,
    }
}

fn clothes(b: &mut Build) {
    // (The game gives every rider a kit of its own: `vehicle.wesl`.)
    b.paint("jersey", 0x24262A);
    b.paint("accent", 0x6A6D72);
    b.paint("shorts", 0x17181B);
    b.paint("shoe", 0x121214);
    b.paint("glove", 0x121214);
}

fn near_rider(b: &mut Build) {
    clothes(b);
    let j = joints();
    let p = b.part("rider", ROOT, HIPS);
    // The seat of the trousers, then the jacket: its hem, the waist, a
    // rounded back, the shoulders, the collar.
    let seat = |y: f32, z: f32, w: f32, f: f32, r: f32| Oval {
        c: v3(0.0, y, z),
        side: Vec3::X,
        up: -Vec3::Z,
        a: w,
        b: f,
        down: r,
        pow: 2.3,
    };
    hull_of(
        p,
        "shorts",
        &[
            seat(0.832, 0.250, 0.110, 0.070, 0.085),
            seat(0.850, 0.250, 0.150, 0.095, 0.118),
            seat(0.900, 0.252, 0.172, 0.108, 0.132),
            seat(0.965, 0.262, 0.166, 0.106, 0.126),
        ],
        12,
    );
    let rings: Vec<_> = [
        girth(&j, -0.035, 0.150, 0.095, 0.112, 2.3),
        girth(&j, -0.030, 0.174, 0.116, 0.134, 2.3),
        girth(&j, 0.110, 0.168, 0.122, 0.123, 2.3),
        girth(&j, 0.280, 0.186, 0.128, 0.126, 2.4),
        girth(&j, 0.370, 0.196, 0.120, 0.124, 2.4),
        girth(&j, 0.435, 0.188, 0.100, 0.108, 2.1),
        girth(&j, 0.482, 0.128, 0.080, 0.088, 2.0),
        girth(&j, 0.510, 0.074, 0.068, 0.070, 2.0),
        girth(&j, 0.550, 0.066, 0.060, 0.062, 2.0),
    ]
    .iter()
    .map(|o| o.ring(16))
    .collect();
    hull(p, &rings, |i, _| match i {
        4 | 5 => "accent",
        _ => "jersey",
    });
    sides(|x| {
        arm(p, &j, x);
        leg(p, &j, x);
    });
    let nape = j.back + j.spine * body::TORSO;
    helmet(p, nape + v3(0.0, 0.178, -0.055), nape);
}

/// The points `k` of the way from one joint to the next.
fn toward(a: Vec3, b: Vec3, k: f32) -> Vec3 {
    a + (b - a) * k
}

fn arm(p: &mut Parts, j: &Joints, x: f32) {
    let [s, e, w] = [j.shoulder, j.elbow, j.wrist].map(|v| on(x, v));
    let rings: Vec<_> = along(
        &[
            s + on(x, v3(-0.085, 0.006, 0.0)),
            s + on(x, v3(-0.035, 0.006, 0.0)),
            s + on(x, v3(0.004, -0.012, 0.0)),
            toward(s, e, 0.24),
            toward(s, e, 0.50),
            toward(s, e, 0.80),
            e,
            toward(e, w, 0.22),
            toward(e, w, 0.80),
        ],
        &[
            (0.052, 0.056),
            (0.068, 0.068),
            (0.074, 0.070),
            (0.070, 0.068),
            (0.062, 0.061),
            (0.054, 0.056),
            (0.056, 0.058),
            (0.055, 0.056),
            (0.044, 0.044),
        ],
        // Square to the elbow's bend: never along the arm.
        (e - s).cross(w - e),
    )
    .iter()
    .map(|o| o.ring(10))
    .collect();
    hull(p, &rings, |i, _| if i == 3 { "accent" } else { "jersey" });

    // The glove: its gauntlet over the sleeve, the back of the hand, four
    // fingers round the grip and the thumb under it.
    let grip = on(x, GRIP);
    let end = on(x, GRIP_END);
    let g = (end - grip).normalize();
    hull_of(
        p,
        "glove",
        &along(
            &[
                toward(e, w, 0.74),
                toward(e, w, 1.0),
                toward(w, grip, 0.45),
                toward(w, grip, 0.80) + Vec3::Y * 0.014,
            ],
            &[
                (0.051, 0.051),
                (0.036, 0.031),
                (0.046, 0.026),
                (0.044, 0.018),
            ],
            Vec3::X,
        ),
        8,
    );
    let fist = |t: f32, r: f32| Oval {
        c: grip + g * t + v3(0.0, 0.002, -0.004),
        side: v3(0.0, 0.0, 1.0),
        up: g.cross(Vec3::Z).normalize() * x,
        a: 0.040 * r,
        b: 0.036 * r,
        down: 0.036 * r,
        pow: 2.4,
    };
    let rings: Vec<_> = [
        (-0.046, 0.74),
        (-0.036, 1.03),
        (-0.023, 0.92),
        (-0.011, 1.05),
        (0.000, 0.93),
        (0.011, 1.02),
        (0.023, 0.89),
        (0.034, 0.94),
        (0.044, 0.64),
    ]
    .iter()
    .map(|&(t, r)| fist(t, r).ring(8))
    .collect();
    hull(p, &rings, |_, _| "glove");
    pipe(
        p,
        "glove",
        &[
            grip - g * 0.040 + v3(0.0, 0.012, 0.030),
            grip - g * 0.060 + v3(0.0, -0.016, 0.012),
            grip - g * 0.050 + v3(0.0, -0.032, -0.012),
        ],
        0.013,
        6,
    );
}

fn leg(p: &mut Parts, j: &Joints, x: f32) {
    let [h, k, a] = [j.hip, j.knee, j.ankle].map(|v| on(x, v));
    hull_of(
        p,
        "shorts",
        &along(
            &[
                h + v3(-0.010 * x, 0.004, 0.050),
                toward(h, k, 0.08),
                toward(h, k, 0.35),
                toward(h, k, 0.70),
                toward(h, k, 0.90),
                k,
                toward(k, a, 0.12),
                toward(k, a, 0.34),
                toward(k, a, 0.62),
            ],
            &[
                (0.060, 0.062),
                (0.084, 0.086),
                (0.081, 0.084),
                (0.067, 0.068),
                (0.062, 0.062),
                (0.060, 0.066),
                (0.059, 0.062),
                (0.060, 0.063),
                (0.052, 0.054),
            ],
            Vec3::X,
        ),
        10,
    );
    // The boot: its shaft over the trousers, the foot along z, the sole.
    hull_of(
        p,
        "shoe",
        &along(
            &[
                toward(k, a, 0.565),
                toward(k, a, 0.80),
                a + v3(0.0, -0.030, 0.004),
            ],
            &[(0.058, 0.061), (0.050, 0.052), (0.043, 0.050)],
            Vec3::X,
        ),
        12,
    );
    let sole = PEG.y + 0.0125;
    let foot = |z: f32, y0: f32, y1: f32, w: f32| {
        section(a.x + 0.004 * x, z, sole + y0, sole + y1, w, 2.8)
    };
    let rings: Vec<_> = [
        foot(a.z + 0.068, 0.010, 0.050, 0.022),
        foot(a.z + 0.056, 0.001, 0.078, 0.036),
        foot(a.z + 0.010, 0.0, 0.098, 0.042),
        foot(a.z - 0.130, 0.0, 0.052, 0.047),
        foot(a.z - 0.178, 0.004, 0.044, 0.038),
        foot(a.z - 0.200, 0.012, 0.034, 0.020),
    ]
    .iter()
    .map(|o| o.ring(10))
    .collect();
    hull(p, &rings, |_, _| "shoe");
}

/// The helmet's shell: at a height over its middle the half width, how far
/// it reaches to the front and to the back.
const SHELL: [[f32; 4]; 11] = [
    [-0.132, 0.074, 0.096, 0.058],
    [-0.126, 0.092, 0.124, 0.078],
    [-0.095, 0.107, 0.152, 0.104],
    [-0.050, 0.119, 0.162, 0.124],
    [-0.010, 0.125, 0.156, 0.134],
    [0.030, 0.127, 0.149, 0.138],
    [0.068, 0.120, 0.136, 0.132],
    [0.098, 0.102, 0.112, 0.114],
    [0.120, 0.074, 0.080, 0.084],
    [0.133, 0.040, 0.042, 0.045],
    [0.137, 0.0, 0.0, 0.0],
];

/// The shell `out` outside itself at the height `y`, `th` round from the
/// front to the right.
fn shell(y: f32, th: f32, out: f32) -> Vec3 {
    let i = SHELL
        .windows(2)
        .position(|w| y <= w[1][0])
        .unwrap_or(SHELL.len() - 2);
    let (a, b) = (SHELL[i], SHELL[i + 1]);
    let t = ((y - a[0]) / (b[0] - a[0])).clamp(0.0, 1.0);
    let at = |k: usize| a[k] + (b[k] - a[k]) * t;
    let (s, c) = th.sin_cos();
    let reach = if c > 0.0 { at(2) } else { at(3) };
    v3(s * (at(1) + out), y, -c * (reach + out))
}

/// A piece of the shell from `y[0]` to `y[1]`, `half` round to each side,
/// standing `out` off it, `corner` cut from its ends' height.
#[allow(clippy::too_many_arguments)]
fn patch(
    p: &mut Parts,
    slot: &'static str,
    c: Vec3,
    y: [f32; 2],
    half: f32,
    out: f32,
    corner: f32,
    n: usize,
) {
    let rings: Vec<Vec<Vec3>> = (0..=n)
        .map(|k| {
            let u = 2.0 * k as f32 / n as f32 - 1.0;
            let cut = corner * u.abs().powi(4);
            let (lo, hi) = (y[0] + cut, y[1] - cut);
            let mid = 0.5 * (lo + hi);
            let q = |y: f32, o: f32| c + shell(y, u * half, o);
            vec![
                q(lo, -0.004),
                q(lo, 0.6 * out),
                q(mid, out),
                q(hi, 0.6 * out),
                q(hi, -0.004),
            ]
        })
        .collect();
    hull(p, &rings, |_, _| slot);
}

/// A full-face helmet about `c`, its neck roll down to `nape`.
fn helmet(p: &mut Parts, c: Vec3, nape: Vec3) {
    const N: usize = 20;
    let rings: Vec<Vec<Vec3>> = SHELL
        .iter()
        .map(|r| {
            (0..N)
                .map(|k| c + shell(r[0], k as f32 / N as f32 * TAU, 0.0))
                .collect()
        })
        .collect();
    // A stripe over the crown, from the brow to the nape.
    hull(p, &rings, |i, j| {
        let middle = j == 0 || j == N - 1 || j == N / 2 || j == N / 2 - 1;
        match i {
            0 => "helmet_detail",
            5.. if middle => "accent",
            _ => "helmet",
        }
    });
    // The visor's rubber, the visor, its pivots; vents at chin and brow.
    patch(
        p,
        "helmet_detail",
        c,
        [-0.046, 0.066],
        1.36,
        0.0035,
        0.030,
        10,
    );
    patch(p, "glass", c, [-0.038, 0.058], 1.28, 0.0075, 0.030, 10);
    patch(
        p,
        "helmet_detail",
        c,
        [-0.104, -0.080],
        0.26,
        0.004,
        0.004,
        2,
    );
    patch(p, "helmet_detail", c, [0.082, 0.096], 0.20, 0.004, 0.003, 2);
    sides(|x| {
        let at = c + shell(0.008, 1.42 * x, 0.002);
        Lathe::new(at, Vec3::X * x, Vec3::Y, 8).draw(
            p,
            &[(-0.006, 0.020, 0.0), (0.004, 0.018, 0.0)],
            |_, _| "helmet_detail",
            "helmet_detail",
        );
    });
    pipe(
        p,
        "helmet_detail",
        &[nape + v3(0.0, 0.010, 0.0), c - v3(0.0, 0.118, -0.010)],
        0.062,
        12,
    );
}

fn far_rider(b: &mut Build) {
    clothes(b);
    let j = joints();
    let p = b.part("rider", ROOT, HIPS);
    let rings: Vec<_> = [
        girth(&j, -0.100, 0.160, 0.110, 0.120, 2.0),
        girth(&j, 0.340, 0.200, 0.130, 0.125, 2.0),
        girth(&j, 0.500, 0.080, 0.070, 0.070, 2.0),
    ]
    .iter()
    .map(|o| o.ring(8))
    .collect();
    hull(p, &rings, |_, _| "jersey");
    let c = j.back + j.spine * body::TORSO + v3(0.0, 0.178, -0.055);
    let rings: Vec<Vec<Vec3>> = [-0.126, -0.050, 0.068, 0.137]
        .iter()
        .map(|y| {
            (0..8)
                .map(|k| c + shell(*y, (k as f32 + 0.5) / 8.0 * TAU, 0.0))
                .collect()
        })
        .collect();
    // (From the front the visor's side of the eight.)
    hull(p, &rings, |i, k| {
        if i == 1 && (k == 7 || k == 0 || k == 6) {
            "glass"
        } else {
            "helmet"
        }
    });
    sides(|x| {
        let at = |v: Vec3| on(x, v);
        let limb = |p: &mut Parts, slot, path: &[Vec3], r: &[(f32, f32)]| {
            hull_of(p, slot, &along(path, r, Vec3::X), 4);
        };
        limb(
            p,
            "jersey",
            &[at(j.shoulder), at(j.elbow), at(GRIP)],
            &[(0.075, 0.075), (0.056, 0.056), (0.042, 0.042)],
        );
        limb(
            p,
            "shorts",
            &[at(j.hip), at(j.knee), at(j.ankle)],
            &[(0.090, 0.090), (0.066, 0.066), (0.050, 0.050)],
        );
        hexa(
            p,
            all("shoe"),
            &slab(-0.03, 0.23, 0.378, 0.04, 0.05, 0.22, 0.47, 0.04)
                .map(|q| q + v3(0.205 * x, 0.0, 0.0)),
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The near triangles of the nodes that `keep` names, with their slots.
    fn triangles(m: &Model, keep: impl Fn(&str) -> bool) -> Vec<(String, [Vec3; 3])> {
        let mut out = Vec::new();
        for (i, n) in m.nodes.iter().enumerate() {
            if m.under_named(i, |s| s == "lod1" || s.starts_with("col_")) || !keep(&n.name) {
                continue;
            }
            let w = m.world(i);
            for p in &n.primitives {
                for t in p.indices.chunks(3) {
                    let q = [0, 1, 2]
                        .map(|k| w.transform_point3(Vec3::from(p.positions[t[k] as usize])));
                    out.push((m.materials[p.material].name.clone(), q));
                }
            }
        }
        out
    }

    /// Every point is a number, over the ground and in the space a
    /// motorbike takes (a bent limb without a direction gave NaN).
    #[test]
    fn every_point_is_where_a_motorbike_is() {
        let m = Vehicle::MotorbikeTouring.model();
        for (slot, t) in triangles(&m, |_| true) {
            for v in t {
                assert!(
                    v.is_finite()
                        && v.x.abs() < 0.45
                        && (-0.001..1.8).contains(&v.y)
                        && v.z.abs() < 1.1,
                    "{slot}: {v}"
                );
            }
        }
    }

    /// One sees through the wheels: between two spokes nothing is in the
    /// way, and the tyre is round (24 corners, all on the radius).
    #[test]
    fn the_wheels_are_round_and_open() {
        let m = Vehicle::MotorbikeTouring.model();
        for (name, c) in [("wheel_front", AXLE_F), ("wheel_rear", AXLE_R)] {
            let tris = triangles(&m, |n| n == name);
            // Half way between two double spokes, outside the disc.
            let (s, co) = (PI / 5.0).sin_cos();
            let from = c + v3(-1.0, co * 0.180, s * 0.180);
            assert!(
                tris.iter()
                    .all(|(_, t)| crate::mesh::ray_triangle(from, Vec3::X, t).is_none()),
                "{name} is closed"
            );
            let rim: std::collections::BTreeSet<_> = tris
                .iter()
                .filter(|(slot, _)| slot == "tyre")
                .flat_map(|(_, t)| *t)
                .filter(|v| ((*v - c).with_x(0.0).length() - WHEEL_R).abs() < 1e-3)
                .map(|v| ((v.z * 1e3).round() as i32, (v.y * 1e3).round() as i32))
                .collect();
            assert_eq!(rim.len(), 24, "{name}");
        }
    }

    /// The rider has the cyclists' measures, rests the hands on the grips,
    /// sits on the seat and stands on the pegs; elbows and knees are bent.
    #[test]
    fn the_rider_sits_on_the_bike() {
        let j = joints();
        let near = |a: f32, b: f32| (a - b).abs() < 0.002;
        assert!(near(j.shoulder.distance(j.elbow), body::UPPER_ARM));
        assert!(near(j.elbow.distance(j.wrist), body::FOREARM));
        assert!(near(j.hip.distance(j.knee), body::THIGH));
        assert!(near(j.knee.distance(j.ankle), body::SHIN));
        let bend = |a: Vec3, b: Vec3, c: Vec3| (b - a).angle_between(c - b).to_degrees();
        assert!((25.0..100.0).contains(&bend(j.shoulder, j.elbow, j.wrist)));
        assert!((60.0..125.0).contains(&bend(j.hip, j.knee, j.ankle)));

        let m = Vehicle::MotorbikeTouring.model();
        let rider = triangles(&m, |n| n == "rider");
        let bike = triangles(&m, |n| n == ROOT);
        let box_of = |tris: &[(String, [Vec3; 3])], slot: &str| {
            tris.iter()
                .filter(|(s, _)| s == slot)
                .flat_map(|(_, t)| *t)
                .fold((Vec3::MAX, Vec3::MIN), |(l, h), v| (l.min(v), h.max(v)))
        };
        // The gloves close round the grips, on both sides.
        let gloves: Vec<Vec3> = rider
            .iter()
            .filter(|(s, _)| s == "glove")
            .flat_map(|(_, t)| *t)
            .collect();
        sides(|x| {
            for way in [Vec3::Y, -Vec3::Y, Vec3::Z, -Vec3::Z] {
                let grip = on(x, GRIP);
                assert!(
                    gloves
                        .iter()
                        .any(|v| v.distance(grip) < 0.07 && (*v - grip).dot(way) > 0.02),
                    "the hand is not round the grip {grip} towards {way}"
                );
            }
        });
        // The soles on the pegs, the trousers on (a little in) the seat.
        let sole = box_of(&rider, "shoe").0.y;
        assert!((sole - PEG.y - 0.0115).abs() < 0.004, "{sole}");
        let seat = bike
            .iter()
            .filter(|(s, _)| s == "trim")
            .filter_map(|(_, t)| {
                crate::mesh::ray_triangle(v3(0.02, 2.0, 0.25), -Vec3::Y, t).map(|d| 2.0 - d)
            })
            .fold(0.0, f32::max);
        let bottom = rider
            .iter()
            .filter(|(s, _)| s == "shorts")
            .flat_map(|(_, t)| *t)
            .filter(|v| v.x.abs() < 0.03)
            .fold(f32::MAX, |l, v| l.min(v.y));
        assert!((0.0..0.03).contains(&(seat - bottom)), "{seat} {bottom}");
        // A head on the shoulders: 1.70 to 1.80 m over the road.
        let top = box_of(&rider, "helmet").1.y;
        assert!((1.68..1.80).contains(&top), "{top}");
    }

    /// The rider's left is their right mirrored.
    #[test]
    fn the_rider_is_symmetric() {
        let m = Vehicle::MotorbikeTouring.model();
        let count = |x: f32| {
            triangles(&m, |n| n == "rider")
                .iter()
                .filter(|(_, t)| (t[0] + t[1] + t[2]).x * x > 0.003)
                .count()
        };
        let (l, r) = (count(-1.0), count(1.0));
        assert!(l.abs_diff(r) <= 8, "{l} {r}");
    }
}
