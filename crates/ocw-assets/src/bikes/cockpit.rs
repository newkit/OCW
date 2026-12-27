//! The cockpits at the close level (spec 14 Phase 15, 15T *Cockpit, saddle
//! and small parts*): handlebars with real bends, wound tape, hoods and
//! levers, stems with their plates and bolts, the time-trial bars, the
//! flat and the swept bar with their grips.
//!
//! Everything is placed from the stem's clamp (`Frame::bar_clamp`), the
//! place the grips and the hoods' nodes are measured from: those do not
//! move, so the hands lie where they did. The hoods are as high as the
//! hands on them allow in every grip (`the_hands_lie_on_the_cockpit`).

use std::f32::consts::{PI, TAU};

use glam::{Quat, Vec2, Vec3};

use super::drivetrain::{cast, housing, screw};
use super::frame::{FrameShape, lathe};
use super::plate::{Face, Place, plate, rounded};
use super::surface::{Body, End, Net, Sec, Sweep, Tube, grid, oval, round, sec};
use super::{Bars, Cockpit, Design, Frame, Kit, Lamps};
use crate::finish::Finish;
use crate::mesh::{Parts, Shape};

/// The tape on a drop bar: its outside's radius (m).
const TAPE_R: f32 = 0.0155;
/// A winding of it along the bar.
const WINDING: f32 = crate::finish::TAPE_WINDING;
/// The bar's clamp (31.8 mm) and the bar beside it.
const CLAMP_R: f32 = 0.0159;
const BAR_R: f32 = 0.0119;
/// The rubber grips of the flat and the swept bar.
pub(super) const GRIP_R: f32 = 0.0173;
/// Where a drop bar's tape begins beside the stem.
const TAPE_FROM: f32 = 0.066;

/// The radius of the tape's outside with a kit's tape.
pub(super) fn tape_r(kit: &Kit) -> f32 {
    TAPE_R + (kit.tape - 1.0) * 0.008
}

// --- Turned and wound shapes -------------------------------------------------

/// Turned about `axis` from `at`: runs of (height, radius) that are smooth
/// inside and meet in an edge.
pub(super) fn turned(s: &mut Shape, at: Vec3, axis: Vec3, runs: &[&[(f32, f32)]], sides: u32) {
    let u = axis.any_orthonormal_vector();
    let v = axis.cross(u);
    for run in runs {
        let n: Vec<Vec2> = run
            .windows(2)
            .map(|w| Vec2::new(w[1].0 - w[0].0, w[0].1 - w[1].1).normalize_or(Vec2::X))
            .collect();
        let mut verts = Vec::new();
        for (i, (h, r)) in run.iter().enumerate() {
            let a = n[i.saturating_sub(1)];
            let b = n[i.min(n.len() - 1)];
            let m = (a + b).normalize_or(a);
            for k in 0..sides {
                let e = Vec2::from_angle(k as f32 / sides as f32 * TAU);
                let e = u * e.x + v * e.y;
                verts.push((at + axis * *h + e * *r, e * m.x + axis * m.y));
            }
        }
        let mut tris = Vec::new();
        for i in 0..run.len() as u32 - 1 {
            for k in 0..sides {
                let j = (k + 1) % sides;
                let (a, b) = (i * sides + k, i * sides + j);
                if run[i as usize].1 > 0.0 {
                    tris.push([a, b, a + sides]);
                }
                if run[i as usize + 1].1 > 0.0 {
                    tris.push([b, b + sides, a + sides]);
                }
            }
        }
        s.add_shaded(&verts, &tris);
    }
}

/// The share of a tube's line ([`Tube::frame`]) at `m` metres from its start.
fn by_length(t: &Tube) -> impl Fn(f32) -> f32 {
    const N: usize = 160;
    let share = |i: usize| i as f32 / N as f32;
    let mut far = vec![0.0f32];
    for i in 1..=N {
        let step = t.frame(share(i)).0.distance(t.frame(share(i - 1)).0);
        far.push(far[i - 1] + step);
    }
    move |m: f32| {
        let i = far.partition_point(|f| *f < m).clamp(1, N);
        let u = ((m - far[i - 1]) / (far[i] - far[i - 1]).max(1e-9)).clamp(0.0, 1.0);
        ((i - 1) as f32 + u) / N as f32
    }
}

/// A band wound round `tube` from `from` to `to` (m along it), `over`
/// its surface: `pieces` turns, each shaded as if its far edge lay over the
/// next one (the seams show, the surface is one). `lean`: how far a seam
/// runs along the tube on its way round (m). Turns inside `under` are left
/// out.
#[allow(clippy::too_many_arguments)]
fn wound(
    s: &mut Shape,
    tube: &Tube,
    [from, to]: [f32; 2],
    pieces: u32,
    sides: u32,
    over: f32,
    lean: f32,
    under: Option<&Tube>,
) {
    let share = by_length(tube);
    let ring = |i: u32, tilt: f32| -> Vec<(Vec3, Vec3)> {
        let at = from + (to - from) * i as f32 / pieces as f32;
        // The first and the last seam run straight round.
        let slant = if i == 0 || i == pieces { 0.0 } else { lean };
        (0..sides)
            .map(|k| {
                let phi = k as f32 / sides as f32 * TAU;
                let q = share(at + slant * phi.sin());
                let n = tube.out_of(q, phi);
                let (_, t, ..) = tube.frame(q);
                (tube.point(q, phi) + n * over, n + t * tilt)
            })
            .collect()
    };
    if over > 0.0 {
        // Its edges at both ends, down to the bar.
        for (i, far, way) in [(0, from, -1.0f32), (pieces, to, 1.0)] {
            let q = share(far);
            let out = tube.frame(q).1 * way;
            let mut verts: Vec<(Vec3, Vec3)> = ring(i, 0.0).iter().map(|v| (v.0, out)).collect();
            verts.extend((0..sides).map(|k| {
                let phi = k as f32 / sides as f32 * TAU;
                (tube.point(q, phi) - tube.out_of(q, phi) * 0.0006, out)
            }));
            let tris: Vec<[u32; 3]> = (0..sides)
                .flat_map(|k| {
                    let j = (k + 1) % sides;
                    let two = [[k, k + sides, j], [j, k + sides, j + sides]];
                    two.map(|t| if way < 0.0 { t } else { [t[0], t[2], t[1]] })
                })
                .collect();
            s.add_shaded(&verts, &tris);
        }
    }
    for i in 0..pieces {
        let mut verts = ring(i, -0.10);
        verts.extend(ring(i + 1, 0.24));
        if under.is_some_and(|u| verts.iter().all(|v| u.distance(v.0).0 < -0.0030)) {
            continue;
        }
        let tris: Vec<[u32; 3]> = (0..sides)
            .flat_map(|k| {
                let j = (k + 1) % sides;
                [[k, j, k + sides], [j, j + sides, k + sides]]
            })
            .collect();
        // (Round the section from its width to its front the net's quads
        // face out as they run on along the tube.)
        s.add_shaded(&verts, &tris);
    }
}

/// A closed ring round an axis: `r` outside, `inner` its bore.
fn ring(s: &mut Shape, at: Vec3, axis: Vec3, [r, inner]: [f32; 2], long: f32, sides: u32) {
    lathe(
        s,
        at - axis * 0.5 * long,
        axis,
        &[(0.0, inner), (0.0, r), (long, r), (long, inner)],
        sides,
    );
}

/// A flat band along `line` in `rows` pieces: its four sides, each flat
/// across. `half`: half its width across the line's front and half its
/// thickness towards it, at a share of the line (m).
pub(super) fn strap(s: &mut Shape, line: &Tube, half: impl Fn(f32) -> [f32; 2], rows: u32) {
    let at = |i: u32| {
        let q = i as f32 / rows as f32;
        let (c, t, y, _) = line.frame(q);
        let [w, h] = half(q);
        (c, t, y.cross(t) * w, y * h)
    };
    let mut quad = |v: [(Vec3, Vec3); 4]| {
        let out = (v[1].0 - v[0].0).cross(v[2].0 - v[0].0).dot(v[0].1) > 0.0;
        let two: [[u32; 3]; 2] = if out {
            [[0, 1, 2], [0, 2, 3]]
        } else {
            [[0, 2, 1], [0, 3, 2]]
        };
        s.add_shaded(&v, &two);
    };
    for i in 0..rows {
        let (a, b) = (at(i), at(i + 1));
        for (sx, sy, ex, ey) in [
            (-1.0f32, 1.0f32, 1.0f32, 1.0f32),
            (1.0, 1.0, 1.0, -1.0),
            (1.0, -1.0, -1.0, -1.0),
            (-1.0, -1.0, -1.0, 1.0),
        ] {
            let on = |q: &(Vec3, Vec3, Vec3, Vec3), x: f32, y: f32| {
                let n = if sx == ex { q.2 * sx } else { q.3 * sy };
                (q.0 + q.2 * x + q.3 * y, n.normalize_or(Vec3::Y))
            };
            quad([
                on(&a, sx, sy),
                on(&a, ex, ey),
                on(&b, ex, ey),
                on(&b, sx, sy),
            ]);
        }
    }
    for (q, way) in [(at(0), -1.0f32), (at(rows), 1.0)] {
        let n = q.1 * way;
        quad([
            (q.0 - q.2 - q.3, n),
            (q.0 + q.2 - q.3, n),
            (q.0 + q.2 + q.3, n),
            (q.0 - q.2 + q.3, n),
        ]);
    }
}

/// The end plug of a bar at `at`, looking along `out`.
fn plug(s: &mut Shape, at: Vec3, out: Vec3, r: f32, sides: u32) {
    turned(
        s,
        at - out * 0.0006,
        out,
        &[
            &[(0.0, r), (0.0022, r), (0.0044, 0.78 * r)],
            &[(0.0044, 0.78 * r), (0.0036, 0.0)],
        ],
        sides,
    );
}

// --- Drop bars ---------------------------------------------------------------

/// One side of a drop bar as a smooth line with the bar's own section: from
/// the stem out along the tops, round into the ramp, down through the hook
/// to the end of the drops.
pub(super) fn drop_line(c: Vec3, d: &Design, side: f32, r: f32) -> Option<Tube> {
    let Bars::Drop {
        width,
        reach,
        drop,
        flare,
    } = d.bars
    else {
        return None;
    };
    let hw = 0.5 * width;
    let q = |x: f32, y: f32, z: f32| c + Vec3::new(side * x, y, z);
    let path = [
        q(0.0, 0.0, 0.0),
        q(hw - 0.090, 0.0, 0.0),
        q(hw - 0.045, 0.0, -0.0005),
        q(hw - 0.006, 0.0, -0.012),
        q(hw + 0.002, -0.001, -0.040),
        q(hw + flare * 0.10, -0.004, -reach + 0.016),
        q(hw + flare * 0.25, -0.018, -reach - 0.002),
        q(hw + flare * 0.45, -0.046, -reach - 0.007),
        q(hw + flare * 0.65, -drop * 0.66, -reach + 0.001),
        q(hw + flare * 0.85, -drop * 0.91, -reach + 0.024),
        q(hw + flare * 0.98, -drop - 0.005, -reach + 0.058),
        q(hw + flare, -drop - 0.004, -reach + 0.120),
    ];
    Some(Tube::new(Sweep {
        path: &path,
        // (Never along the line: it runs in planes of X, Y and Z, not
        // along this one.)
        front: Vec3::new(-0.36 * side, 0.80, -0.48).normalize(),
        secs: &[(0.0, round(r * 1e3))],
        k: [0.0; 2],
    }))
}

/// A hood: the rubber over a road lever's body, from the bar's ramp up to
/// the horn the palm leans against, round at its nose.
pub(super) fn hood(c: Vec3, d: &Design, side: f32) -> Option<Tube> {
    let Bars::Drop {
        width,
        reach,
        flare,
        ..
    } = d.bars
    else {
        return None;
    };
    let x = side * (0.5 * width + flare * 0.15);
    // From the hood's node (`hood_body`).
    let q = |y: f32, z: f32| c + Vec3::new(x, y, -reach - 0.012 + z);
    Some(Tube::new(Sweep {
        path: &[
            q(-0.001, 0.052),
            q(0.002, 0.036),
            q(0.011, 0.015),
            q(0.0165, -0.004),
            q(0.0155, -0.018),
            q(0.0110, -0.0290),
        ],
        front: Vec3::Y,
        secs: &[
            (0.0, sec(14.8, 14.8, 14.8, 2.0, 2.0, 0.0)),
            (0.07, sec(16.4, 16.6, 16.6, 2.0, 2.0, 0.0)),
            (0.18, sec(16.2, 18.5, 17.0, 2.0, 2.1, 0.0)),
            (0.42, sec(17.0, 34.0, 20.0, 2.3, 2.3, 0.06)),
            (0.60, sec(16.8, 34.0, 19.0, 2.5, 2.4, 0.10)),
            (0.82, sec(15.2, 26.0, 16.0, 2.5, 2.4, 0.10)),
            (1.0, sec(12.2, 15.5, 11.5, 2.4, 2.3, 0.0)),
        ],
        k: [0.0; 2],
    }))
}

/// The brake lever's blade under a hood, and the shift paddle behind it.
pub(super) fn blades(c: Vec3, d: &Design, side: f32) -> Option<[Tube; 2]> {
    let Bars::Drop {
        width,
        reach,
        drop,
        flare,
    } = d.bars
    else {
        return None;
    };
    let hw = 0.5 * width;
    // How far down (a share of the drop), how far ahead of the hood's node.
    let q = |down: f32, z: f32, x: f32| {
        let out = hw + flare * (0.15 + 0.55 * down.max(0.0)) + x;
        c + Vec3::new(side * out, -drop * down, -reach - 0.012 + z)
    };
    let blade = Tube::new(Sweep {
        path: &[
            q(-0.085, -0.0240, 0.0),
            q(0.02, -0.0252, 0.0),
            q(0.14, -0.0238, 0.0),
            q(0.31, -0.0238, 0.0),
            q(0.52, -0.0205, 0.0),
            q(0.70, -0.0140, 0.0010),
            q(0.82, -0.0095, 0.0030),
            q(0.88, -0.0110, 0.0040),
        ],
        front: Vec3::NEG_Z,
        secs: &[
            (0.0, sec(9.0, 3.4, 5.0, 2.8, 2.4, 0.0)),
            (0.10, sec(11.0, 4.2, 7.0, 2.8, 2.4, 0.0)),
            (0.20, sec(9.6, 3.8, 6.0, 2.6, 2.3, 0.0)),
            (0.32, sec(7.6, 3.0, 4.0, 2.4, 2.2, 0.0)),
            (0.50, sec(6.4, 2.6, 3.0, 2.2, 2.2, 0.0)),
            (0.85, sec(6.0, 2.4, 2.6, 2.2, 2.2, 0.0)),
            (1.0, sec(4.6, 2.0, 2.2, 2.2, 2.2, 0.0)),
        ],
        k: [0.0; 2],
    });
    let paddle = Tube::new(Sweep {
        path: &[
            q(-0.10, -0.0030, -0.0035),
            q(0.02, -0.0065, -0.0035),
            q(0.18, -0.0125, -0.0045),
            q(0.36, -0.0140, -0.0055),
            q(0.50, -0.0110, -0.0060),
        ],
        front: Vec3::NEG_Z,
        secs: &[
            (0.0, oval(5.0, 1.6, 2.4)),
            (0.7, oval(7.4, 1.4, 2.4)),
            (1.0, oval(5.6, 1.2, 2.2)),
        ],
        k: [0.0; 2],
    });
    Some([blade, paddle])
}

/// A drop bar in a group: the same line, the bare bar beside the stem's
/// clamp, the hoods and the levers' blades with fewer sides; the tape's
/// turns are drawn.
pub(super) fn group_drop(p: &mut Parts, d: &Design, kit: &Kit, c: Vec3, tape: &'static str) {
    p.pen(Finish::Own);
    let r = tape_r(kit);
    p.slot("component").sweep(
        &[-TAPE_FROM, -0.034, 0.034, TAPE_FROM].map(|x| c + Vec3::X * x),
        &[BAR_R, CLAMP_R, CLAMP_R, BAR_R],
        7,
        false,
    );
    for side in [-1.0f32, 1.0] {
        let line = drop_line(c, d, side, r).expect("a drop bar");
        let share = by_length(&line);
        // Closer where it bends.
        let l = line.length;
        let bend = 0.5 * width_of(d) - TAPE_FROM;
        let at = |m: f32| line.frame(share(TAPE_FROM + m)).0;
        let rest = l - TAPE_FROM - bend;
        let pts: Vec<Vec3> = [
            0.0,
            bend - 0.044,
            bend - 0.012,
            bend + 0.016,
            bend + 0.055,
            bend + 0.32 * rest,
            bend + 0.45 * rest,
            bend + 0.58 * rest,
            bend + 0.72 * rest,
            bend + 0.84 * rest,
            l - TAPE_FROM,
        ]
        .map(at)
        .to_vec();
        let s = p.slot(tape);
        let first = s.positions.len();
        s.sweep(&pts, &[r; 11], 6, true);
        let along: Vec<f32> = s.positions[first..]
            .iter()
            .map(|v| {
                let q = |i: &usize| line.frame(*i as f32 / 60.0).0.distance(*v);
                let i = (0..=60usize).min_by(|a, b| q(a).total_cmp(&q(b)));
                i.unwrap_or(0) as f32 / 60.0 * l + 0.01
            })
            .collect();
        s.uv_from(first, |k| [Finish::Tape.code(), along[k]]);
        let mut b = Body::default();
        b.add(hood(c, d, side).expect("a drop bar"));
        Net::new(&b, 0, grid(6, 5, 1.0), [End::Hidden, End::Flat(0.0)]).emit(
            p,
            |_, _| "component",
            "component",
        );
        p.ink("component", Finish::Rubber);
        let [blade, _] = blades(c, d, side).expect("a drop bar");
        let line = [0.10f32, 0.42, 0.75, 1.0].map(|s| blade.frame(s).0);
        p.slot("component")
            .sweep(&line, &[0.0075, 0.0055, 0.0050, 0.0040], 4, false);
        p.ink("component", Finish::Own);
    }
}

/// A drop bar's width (m).
fn width_of(d: &Design) -> f32 {
    match d.bars {
        Bars::Drop { width, .. } => width,
        _ => 0.0,
    }
}

/// A tube's net into `slot`.
fn draw(p: &mut Parts, slot: &'static str, t: &Tube, sides: u32, rows: u32, ends: [End; 2]) {
    let mut b = Body::default();
    b.add(t.clone());
    Net::new(&b, 0, grid(sides, rows, 1.0), ends).emit(p, |_, _| slot, slot);
}

/// The one-piece cockpit (a stem that runs into a flat wing): the wing
/// first, the stem second.
fn one_piece(f: &Frame, d: &Design) -> Body {
    let c = f.bar_clamp;
    let Bars::Drop { width, .. } = d.bars else {
        return Body::default();
    };
    let end = 0.5 * width - 0.050;
    let wing = |s: f32| sec(8.6 - 1.2 * s, 20.0, 23.0, 2.2, 2.0, 0.30);
    let mut b = Body::default();
    b.add(Tube::new(Sweep {
        path: &[c - Vec3::X * end, c + Vec3::X * end],
        front: Vec3::NEG_Z,
        secs: &[
            (0.0, round(12.4)),
            (0.16, wing(1.0)),
            (0.40, wing(0.0)),
            (0.60, wing(0.0)),
            (0.84, wing(1.0)),
            (1.0, round(12.4)),
        ],
        k: [0.010; 2],
    }));
    let along = (c - f.steerer_top).normalize();
    b.add(Tube::new(Sweep {
        path: &[f.steerer_top - along * 0.0225, c + along * 0.004],
        front: Vec3::Y,
        secs: &[
            (0.0, sec(18.5, 12.0, 15.0, 2.6, 2.8, 0.0)),
            (0.30, sec(20.0, 12.0, 15.0, 3.0, 2.8, 0.0)),
            (1.0, sec(27.0, 8.0, 9.0, 2.6, 2.4, 0.0)),
        ],
        k: [0.0, 0.016],
    }));
    b
}

/// The bar's middle in the stem's clamp, out to where the tape begins.
fn bar_middle(s: &mut Shape, c: Vec3, to: f32, sides: u32) {
    let half = [(0.030, CLAMP_R), (0.047, BAR_R), (to, BAR_R)];
    let mut run: Vec<(f32, f32)> = half.iter().rev().map(|q| (-q.0, q.1)).collect();
    run.extend(half);
    turned(
        s,
        c,
        Vec3::X,
        &[&run[0..2], &run[1..3], &run[2..4], &run[3..5], &run[4..6]],
        sides,
    );
}

fn drop_bar(p: &mut Parts, d: &Design, kit: &Kit, f: &Frame) {
    let c = f.bar_clamp;
    let Bars::Drop { width, .. } = d.bars else {
        return;
    };
    let hw = 0.5 * width;
    let r = tape_r(kit);
    // Rounder where the bike's budget has the room (block tyres and the
    // livery's letters take it elsewhere).
    let fine = d.knobs == 0.0 && !kit.newkit_frame;
    let sides = if fine { 13 } else { 9 };
    let tape = if kit.tape_pink {
        crate::livery::TAPE_PINK
    } else {
        "bar_tape"
    };
    let from = match kit.cockpit {
        Cockpit::Stock | Cockpit::Extensions => TAPE_FROM,
        // Bare carbon tops.
        Cockpit::Carbon => hw - 0.070,
        Cockpit::Integrated => hw - 0.058,
    };
    match kit.cockpit {
        Cockpit::Integrated => {
            let b = one_piece(f, d);
            Net::new(&b, 0, grid(14, 15, 3.0), [End::Hidden; 2]).emit(p, |_, _| "carbon", "carbon");
        }
        Cockpit::Carbon => bar_middle(p.slot("carbon"), c, from + 0.001, 14),
        _ => bar_middle(p.slot("component"), c, from + 0.001, 12),
    }
    for side in [-1.0f32, 1.0] {
        let line = drop_line(c, d, side, r).expect("a drop bar");
        let hood = hood(c, d, side).expect("a drop bar");
        let n = ((line.length - from) / WINDING).round() as u32;
        p.pen(Finish::Tape);
        wound(
            p.slot(tape),
            &line,
            [from, line.length],
            n,
            sides,
            0.0,
            0.0035,
            Some(&hood),
        );
        p.pen(Finish::Plastic);
        // The finishing band at its end, the plug in the bar's.
        ring(
            p.slot("component"),
            c + Vec3::X * side * from,
            Vec3::X,
            [r + 0.0004, BAR_R - 0.0010],
            0.0075,
            9,
        );
        let (end, t, ..) = line.frame(1.0);
        plug(p.slot("component"), end, t, r + 0.0002, sides);
        // The rubber; the lever's hard body shows under it at the front.
        p.pen(Finish::Rubber);
        let mut b = Body::default();
        b.add(hood.clone());
        let front = hood.frame(0.62).0.z;
        let net = if fine {
            grid(18, 13, 1.0)
        } else {
            grid(14, 11, 1.0)
        };
        Net::new(&b, 0, net, [End::Hidden, End::Flat(0.0050)]).emit(
            p,
            |n, at| {
                if n.y < -0.40 && at.z < front {
                    "component"
                } else {
                    "bar_tape"
                }
            },
            "component",
        );
        p.ink("component", Finish::Plastic);
        p.pen(Finish::Own);
        let [blade, paddle] = blades(c, d, side).expect("a drop bar");
        draw(p, "component", &blade, 8, 8, [End::Flat(0.0); 2]);
        draw(p, "component", &paddle, 6, 3, [End::Hidden, End::Flat(0.0)]);
        // The lever's pivot across the hood's foot.
        let (at, ..) = blade.frame(0.20);
        for out in [-1.0f32, 1.0] {
            screw(
                p.slot("component"),
                at + Vec3::X * out * 0.0092 + Vec3::Z * 0.0016,
                Vec3::X * out,
                0.0028,
                0.0010,
            );
        }
    }
    if kit.cockpit == Cockpit::Extensions {
        for side in [-1.0f32, 1.0] {
            let reach = match d.bars {
                Bars::Drop { reach, .. } => reach,
                _ => 0.0,
            };
            let q = |x: f32, y: f32, z: f32| c + Vec3::new(side * x, y, z);
            let ext = Tube::new(Sweep {
                path: &[
                    q(0.046, 0.0455, 0.046),
                    q(0.043, 0.0480, -0.05),
                    q(0.041, 0.054, -reach - 0.16),
                    q(0.039, 0.060, -reach - 0.215),
                    q(0.036, 0.072, -reach - 0.252),
                    q(0.035, 0.082, -reach - 0.272),
                ],
                front: Vec3::X * side,
                secs: &[(0.0, round(11.0))],
                k: [0.0; 2],
            });
            extension(p, "carbon", &ext, c, side, 0.050, true);
            cup(p, q(0.050, 0.0672, 0.0), side, [0.036, 0.050]);
        }
    }
}

// --- Time trial --------------------------------------------------------------

/// The base bar of the time-trial bike: a flat wing that bends forward into
/// two round horns.
pub(super) fn base_bar(c: Vec3) -> Tube {
    let half = [
        (0.2180, 0.0000, -0.1330),
        (0.2168, -0.0020, -0.0950),
        (0.2100, -0.0040, -0.0520),
        (0.1860, -0.0030, -0.0200),
        (0.1450, -0.0010, -0.0075),
        (0.0800, 0.0000, -0.0010),
    ];
    let mut path: Vec<Vec3> = half.iter().map(|q| c + Vec3::new(-q.0, q.1, q.2)).collect();
    path.push(c);
    path.extend(half.iter().rev().map(|q| c + Vec3::new(q.0, q.1, q.2)));
    let wing = sec(21.0, 8.2, 8.2, 2.1, 2.1, 0.0);
    let horn = round(13.0);
    Tube::new(Sweep {
        path: &path,
        front: Vec3::Y,
        secs: &[
            (0.0, horn),
            (0.17, horn),
            (0.32, wing),
            (0.44, wing),
            (0.50, sec(17.0, 15.9, 15.9, 2.0, 2.0, 0.0)),
            (0.56, wing),
            (0.68, wing),
            (0.83, horn),
            (1.0, horn),
        ],
        k: [0.0; 2],
    })
}

/// The brake lever in a base bar's horn that ends at `at`: ahead of the
/// fingers and back under them. (It bends in its plane: its front is
/// across, its section's width in the plane.)
pub(super) fn base_lever(at: Vec3) -> Tube {
    Tube::new(Sweep {
        path: &[
            at + Vec3::new(0.0, -0.002, -0.006),
            at + Vec3::new(0.0, -0.011, -0.027),
            at + Vec3::new(0.0, -0.034, -0.040),
            at + Vec3::new(0.0, -0.054, -0.030),
            at + Vec3::new(0.0, -0.063, -0.008),
            at + Vec3::new(0.0, -0.066, 0.012),
        ],
        front: Vec3::X,
        secs: &[
            (0.0, oval(4.0, 6.5, 2.6)),
            (0.4, oval(2.8, 6.4, 2.6)),
            (1.0, oval(2.2, 5.0, 2.4)),
        ],
        k: [0.0; 2],
    })
}

/// An extension of the time-trial bike (side ±1) with its ski bend.
pub(super) fn aero_extension(c: Vec3, side: f32) -> Tube {
    let q = |x: f32, y: f32, z: f32| c + Vec3::new(side * x, y, z);
    Tube::new(Sweep {
        path: &[
            q(0.0600, 0.0620, 0.062),
            q(0.0580, 0.0635, -0.040),
            q(0.0560, 0.0660, -0.160),
            q(0.0548, 0.0705, -0.232),
            q(0.0530, 0.0800, -0.280),
            q(0.0508, 0.0930, -0.314),
            q(0.0500, 0.1000, -0.331),
        ],
        front: Vec3::X * side,
        secs: &[(0.0, round(11.0))],
        k: [0.0; 2],
    })
}

/// An extension drawn: the tube, its clamp on a tower over the bar at
/// `x` from the middle, the grip's tape and the shifter in its end.
fn extension(
    p: &mut Parts,
    slot: &'static str,
    t: &Tube,
    c: Vec3,
    side: f32,
    x: f32,
    shifter: bool,
) {
    draw(p, slot, t, 13, 13, [End::Flat(0.0), End::Hidden]);
    p.pen(Finish::Tape);
    wound(
        p.slot("bar_tape"),
        t,
        [t.length - 0.094, t.length - 0.001],
        5,
        13,
        0.0033,
        0.0030,
        None,
    );
    p.pen(Finish::Own);
    // The clamp and its tower down to the bar.
    let s = (0..=60)
        .map(|i| i as f32 / 60.0)
        .min_by(|a, b| {
            let far = |s: f32| (t.frame(s).0.z - c.z).abs();
            far(*a).total_cmp(&far(*b))
        })
        .unwrap_or(0.0);
    let (at, along, ..) = t.frame(s);
    ring(p.slot("component"), at, along, [0.0148, 0.0100], 0.026, 12);
    let foot = c + Vec3::new(side * x, -0.004, 0.0);
    cast(
        p,
        "component",
        Sweep {
            path: &[foot, at - Vec3::Y * 0.006],
            front: Vec3::NEG_Z,
            secs: &[
                (0.0, oval(10.0, 16.0, 3.0)),
                (0.25, oval(8.0, 12.5, 3.0)),
                (1.0, oval(9.0, 12.0, 3.0)),
            ],
            k: [0.0; 2],
        },
        10,
        3,
        0.0,
    );
    for z in [-0.0075f32, 0.0075] {
        screw(
            p.slot("metal"),
            at + Vec3::new(side * 0.0142, -0.002, z),
            Vec3::X * side,
            0.0026,
            0.0016,
        );
    }
    let (end, out, ..) = t.frame(1.0);
    if !shifter {
        plug(p.slot("component"), end, out, 0.0144, 13);
        return;
    }
    // The shifter: a plug with a lever that stands ahead of it.
    turned(
        p.slot("component"),
        end - out * 0.001,
        out,
        &[
            &[
                (0.0, 0.0144),
                (0.0100, 0.0138),
                (0.0150, 0.0098),
                (0.0168, 0.0060),
            ],
            &[(0.0168, 0.0060), (0.0168, 0.0)],
        ],
        13,
    );
    let up = Vec3::X.cross(out).normalize();
    let up = up * up.y.signum();
    cast(
        p,
        "component",
        Sweep {
            path: &[
                end + out * 0.006 + up * 0.007,
                end + out * 0.018 + up * 0.0145,
                end + out * 0.034 + up * 0.0180,
                end + out * 0.044 + up * 0.0170,
            ],
            front: up,
            secs: &[
                (0.0, oval(4.0, 2.2, 2.4)),
                (0.6, oval(5.6, 1.6, 2.4)),
                (1.0, oval(4.0, 1.2, 2.2)),
            ],
            k: [0.0; 2],
        },
        6,
        4,
        0.0,
    );
}

/// An arm cup about `at` (the middle of its bowl, on top): a shell that
/// rises on both sides, with its pad.
fn cup(p: &mut Parts, at: Vec3, side: f32, [half, long]: [f32; 2]) {
    const ACROSS: usize = 6;
    const ALONG: usize = 5;
    // Its plan: rounded at the front and the back; its section: a bowl,
    // higher outside.
    let point = |i: usize, j: usize, depth: f32| {
        let u = 2.0 * j as f32 / ACROSS as f32 - 1.0;
        let v = 2.0 * i as f32 / ALONG as f32 - 1.0;
        let w = half * (1.0 - 0.34 * v.abs().powi(4));
        let rise = 0.0155 * u.abs().powf(2.2) * (1.0 - 0.25 * v * v);
        at + Vec3::new(
            side * u * w * (1.0 + 0.05 * depth),
            rise * if u > 0.0 { 1.15 } else { 0.85 } - depth * 0.0090,
            v * long * (1.0 - 0.10 * u * u),
        )
    };
    let index = |i: usize, j: usize| (i * (ACROSS + 1) + j) as u32;
    p.pen(Finish::Cloth);
    let mut face = |slot: &'static str, depth: f32, up: bool| {
        let verts: Vec<Vec3> = (0..=ALONG)
            .flat_map(|i| (0..=ACROSS).map(move |j| (i, j)))
            .map(|(i, j)| point(i, j, depth))
            .collect();
        let mut tris = Vec::new();
        for i in 0..ALONG {
            for j in 0..ACROSS {
                let (a, b, c, d) = (
                    index(i, j),
                    index(i, j + 1),
                    index(i + 1, j + 1),
                    index(i + 1, j),
                );
                for t in [[a, d, c], [a, c, b]] {
                    tris.push(if up == (side > 0.0) {
                        t
                    } else {
                        [t[0], t[2], t[1]]
                    });
                }
            }
        }
        p.slot(slot).add_smooth(&verts, &tris);
    };
    face("bar_tape", 0.0, true);
    face("component", 1.0, false);
    // Its rim.
    let mut edge: Vec<(usize, usize)> = (0..ACROSS).map(|j| (0, j)).collect();
    edge.extend((0..ALONG).map(|i| (i, ACROSS)));
    edge.extend((1..=ACROSS).rev().map(|j| (ALONG, j)));
    edge.extend((1..=ALONG).rev().map(|i| (i, 0)));
    let n = edge.len() as u32;
    let verts: Vec<Vec3> = edge
        .iter()
        .flat_map(|&(i, j)| [point(i, j, 0.0), point(i, j, 1.0)])
        .collect();
    let tris: Vec<[u32; 3]> = (0..n)
        .flat_map(|k| {
            let (a, b) = (2 * k, 2 * ((k + 1) % n));
            [[a, b, a + 1], [b, b + 1, a + 1]]
        })
        .map(|t| if side > 0.0 { t } else { [t[0], t[2], t[1]] })
        .collect();
    p.slot("bar_tape").add_smooth(&verts, &tris);
    p.ink("component", Finish::Own);
    p.pen(Finish::Own);
}

fn aero_bar(p: &mut Parts, c: Vec3) {
    let base = base_bar(c);
    draw(p, "component", &base, 14, 25, [End::Hidden; 2]);
    let l = base.length;
    for (range, end) in [([0.001, 0.102], 0.0f32), ([l - 0.102, l - 0.001], 1.0)] {
        p.pen(Finish::Tape);
        wound(
            p.slot("bar_tape"),
            &base,
            range,
            6,
            14,
            0.0034,
            0.0030,
            None,
        );
        p.pen(Finish::Own);
        let (at, t, ..) = base.frame(end);
        let out = if end == 0.0 { -t } else { t };
        // The brake lever's body in the horn, its blade ahead of the
        // fingers and back under them.
        turned(
            p.slot("component"),
            at - out * 0.002,
            out,
            &[
                &[
                    (0.0, 0.0166),
                    (0.0100, 0.0158),
                    (0.0165, 0.0112),
                    (0.0180, 0.0070),
                ],
                &[(0.0180, 0.0070), (0.0180, 0.0)],
            ],
            14,
        );
        draw(p, "component", &base_lever(at), 6, 8, [End::Flat(0.0); 2]);
    }
    for side in [-1.0f32, 1.0] {
        let ext = aero_extension(c, side);
        extension(p, "component", &ext, c, side, 0.066, true);
        let at = c + Vec3::new(side * 0.0750, 0.0790, 0.0);
        cup(p, at, side, [0.040, 0.055]);
    }
}

// --- Flat and swept bars -----------------------------------------------------

/// A flat bar from grip to grip.
pub(super) fn flat_bar(c: Vec3, width: f32, rise: f32) -> Tube {
    let hw = 0.5 * width;
    let half = [
        (hw - 0.120, rise, 0.0223),
        (0.205, rise, 0.0150),
        (0.150, rise * 0.96, 0.0085),
        (0.105, rise * 0.55, 0.0035),
        (0.070, rise * 0.05, 0.0004),
        (0.030, 0.0, 0.0),
    ];
    let mut path: Vec<Vec3> = half.iter().map(|q| c + Vec3::new(-q.0, q.1, q.2)).collect();
    path.push(c);
    path.extend(half.iter().rev().map(|q| c + Vec3::new(q.0, q.1, q.2)));
    let (thin, thick) = (round(11.0), round(CLAMP_R * 1e3));
    Tube::new(Sweep {
        path: &path,
        front: Vec3::Y,
        secs: &[
            (0.0, thin),
            (0.36, thin),
            (0.45, thick),
            (0.55, thick),
            (0.64, thin),
            (1.0, thin),
        ],
        k: [0.0; 2],
    })
}

/// A rubber grip from `a` out to `b`: ribbed, between two collars (the
/// clamps of a lock-on grip, or a plain flange).
fn grip(
    p: &mut Parts,
    [slot, collar]: [&'static str; 2],
    [a, b]: [Vec3; 2],
    bolts: bool,
    sides: u32,
) {
    let out = (b - a).normalize();
    let long = a.distance(b);
    let tube = Tube::bar(a, b, Vec3::Y, round(GRIP_R * 1e3), 0.0);
    p.pen(Finish::Rubber);
    wound(
        p.slot(slot),
        &tube,
        [0.0085, long - 0.0085],
        8,
        sides,
        0.0,
        0.0,
        None,
    );
    p.pen(if collar == slot {
        Finish::Rubber
    } else {
        Finish::Own
    });
    for (at, dir) in [(a + out * 0.0042, -out), (b - out * 0.0042, out)] {
        ring(
            p.slot(collar),
            at,
            dir,
            [GRIP_R + 0.0012, 0.0100],
            0.0088,
            sides + 2,
        );
        if bolts {
            // The clamp's screw, below.
            let down = Vec3::new(0.0, -0.80, 0.60);
            screw(
                p.slot("metal"),
                at + down * (GRIP_R + 0.0008),
                down,
                0.0024,
                0.0014,
            );
        }
    }
    // The end's cap.
    turned(
        p.slot(collar),
        b,
        out,
        &[&[(-0.0002, 0.0168), (0.0018, 0.0136), (0.0026, 0.0)]],
        sides + 2,
    );
    p.pen(Finish::Own);
}

/// The blade of a flat bar's brake lever, ahead of the fingers.
pub(super) fn flat_blade(c: Vec3, rise: f32, side: f32) -> Tube {
    let q = |x: f32, y: f32, z: f32| c + Vec3::new(side * x, rise + y, z);
    Tube::new(Sweep {
        path: &[
            q(0.1960, 0.0000, -0.0240),
            q(0.2140, -0.0005, -0.0345),
            q(0.2420, -0.0020, -0.0400),
            q(0.2720, -0.0035, -0.0390),
            q(0.2920, -0.0040, -0.0405),
            q(0.3012, -0.0040, -0.0455),
        ],
        front: Vec3::Y,
        secs: &[
            (0.0, oval(3.6, 6.0, 2.6)),
            (0.35, oval(2.8, 5.2, 2.4)),
            (0.85, oval(2.6, 5.4, 2.4)),
            (1.0, oval(2.4, 4.0, 2.2)),
        ],
        k: [0.0; 2],
    })
}

/// A flat bar's brake lever (side ±1): the clamp, the reservoir along the
/// bar and the blade ahead of the fingers.
fn flat_lever(p: &mut Parts, c: Vec3, rise: f32, side: f32) {
    let q = |x: f32, y: f32, z: f32| c + Vec3::new(side * x, rise + y, z);
    ring(
        p.slot("component"),
        q(0.2060, 0.0, 0.0150),
        Vec3::X,
        [0.0148, 0.0105],
        0.0105,
        10,
    );
    // The body: from the pivot to the reservoir beside the bar.
    cast(
        p,
        "component",
        Sweep {
            path: &[
                q(0.2200, -0.0005, -0.0235),
                q(0.2020, 0.0005, -0.0145),
                q(0.1720, 0.0020, -0.0135),
                q(0.1420, 0.0010, -0.0150),
            ],
            front: Vec3::Y,
            secs: &[
                (0.0, oval(5.5, 6.5, 2.8)),
                (0.25, oval(9.5, 8.5, 2.8)),
                (0.7, oval(9.0, 9.5, 3.2)),
                (1.0, oval(5.2, 5.6, 2.4)),
            ],
            k: [0.0; 2],
        },
        8,
        6,
        0.0012,
    );
    // The reservoir's lid.
    plate(
        p.slot("component"),
        Place {
            at: q(0.1700, 0.0112, -0.0137),
            right: Vec3::X,
            up: Vec3::NEG_Z,
        },
        &rounded(&[
            (Vec2::new(-0.0150, -0.0068), 0.004, 2),
            (Vec2::new(0.0150, -0.0068), 0.004, 2),
            (Vec2::new(0.0150, 0.0068), 0.004, 2),
            (Vec2::new(-0.0150, 0.0068), 0.004, 2),
        ]),
        &[],
        [-0.0010, 0.0016],
        [Face::None, Face::Sharp],
    );
    for x in [0.1590f32, 0.1810] {
        screw(
            p.slot("metal"),
            q(x, 0.0128, -0.0137),
            Vec3::Y,
            0.0018,
            0.0008,
        );
    }
    // The blade: out along the bar, its tip bent forward.
    draw(
        p,
        "component",
        &flat_blade(c, rise, side),
        6,
        7,
        [End::Hidden, End::Flat(0.0)],
    );
    screw(
        p.slot("metal"),
        q(0.2070, 0.0058, -0.0262),
        Vec3::Y,
        0.0030,
        0.0012,
    );
    // Under the bar: the shifter's thumb lever, on the left the dropper
    // post's.
    ring(
        p.slot("component"),
        q(0.1880, 0.0, 0.0125),
        Vec3::X,
        [0.0140, 0.0105],
        0.0080,
        8,
    );
    cast(
        p,
        "component",
        Sweep {
            path: &[
                q(0.1720, -0.0170, 0.0040),
                q(0.1880, -0.0190, 0.0070),
                q(0.2020, -0.0190, 0.0100),
            ],
            front: Vec3::Y,
            secs: &[(0.0, oval(8.0, 5.5, 2.6)), (1.0, oval(10.0, 6.0, 2.6))],
            k: [0.0; 2],
        },
        8,
        2,
        0.0,
    );
    cast(
        p,
        "component",
        Sweep {
            path: &[
                q(0.1960, -0.0230, 0.0130),
                q(0.2080, -0.0275, 0.0260),
                q(0.2220, -0.0280, 0.0360),
            ],
            front: Vec3::Y,
            secs: &[(0.0, oval(5.0, 1.8, 2.4)), (1.0, oval(7.0, 1.6, 2.6))],
            k: [0.0; 2],
        },
        6,
        2,
        0.0,
    );
}

/// Where the hose leaves a flat bar's brake lever (from the stem's clamp).
pub(super) fn reservoir_end(rise: f32, side: f32) -> Vec3 {
    Vec3::new(side * 0.1420, rise + 0.0010, -0.0150)
}

fn mountain_bar(p: &mut Parts, f: &Frame, shape: &FrameShape, width: f32, rise: f32) {
    let c = f.bar_clamp;
    draw(
        p,
        "component",
        &flat_bar(c, width, rise),
        9,
        13,
        [End::Hidden; 2],
    );
    let hw = 0.5 * width;
    for side in [-1.0f32, 1.0] {
        let (a, b, _) = super::flat_grip(hw, rise);
        let s = |v: Vec3| c + Vec3::new(v.x * side, v.y, v.z);
        grip(
            p,
            ["tyre", "component"],
            [s(a - Vec3::X * 0.008), s(b - Vec3::X * 0.003)],
            true,
            10,
        );
        flat_lever(p, c, rise, side);
    }
    // The rear brake's hose and the two cables: from the levers in a bow
    // ahead of the head tube into the ports in the down tube's sides.
    let down = shape.down_tube();
    for (from, at, r) in [
        (c + reservoir_end(rise, 1.0), 0.875f32, 0.0023f32),
        (c + Vec3::new(0.172, rise - 0.018, 0.004), 0.835, 0.0020),
        (c + Vec3::new(-0.172, rise - 0.018, 0.004), 0.855, 0.0020),
    ] {
        let x = Vec3::X * (from.x - c.x).signum();
        let (into, t, _, s) = down.frame(at);
        let into = into + x * (s.a - 0.002);
        let t = t * -t.y.signum();
        housing(
            p.slot("component"),
            &[
                from,
                from - x * 0.030 + Vec3::new(0.0, -0.002, -0.008),
                c + x * 0.082 + Vec3::new(0.0, -0.026, -0.040),
                f.head_top.lerp(f.head_bottom, 0.35) + f.rake_dir() * 0.030 + x * 0.054,
                into + x * 0.014 - t * 0.050,
                into + x * 0.004 - t * 0.012,
                into,
            ],
            r,
            10,
        );
    }
}

fn city_bar(p: &mut Parts, d: &Design, c: Vec3) {
    let Bars::Swept { width, rise, sweep } = d.bars else {
        return;
    };
    let hw = 0.5 * width;
    let line = swept_line(c, hw, rise, sweep);
    draw(p, "chrome", &line, 14, 25, [End::Hidden; 2]);
    for side in [-1.0f32, 1.0] {
        let s = |v: Vec3| c + Vec3::new(v.x * side, v.y, v.z);
        let (a, b, _) = super::swept_grip(hw, rise, sweep);
        grip(p, ["grip"; 2], [s(a), s(b)], false, 16);
        // The brake lever ahead of the fingers, on its clamp.
        let q = |x: f32, y: f32, z: f32| s(Vec3::new(x, rise + y, sweep + z));
        let x = hw - 0.146;
        let on = (0..=200)
            .map(|i| line.frame(i as f32 / 200.0))
            .min_by(|a, b| {
                let far = |p: Vec3| (p.x - c.x - side * (x - 0.016)).abs();
                far(a.0).total_cmp(&far(b.0))
            })
            .unwrap_or(line.frame(0.0));
        ring(p.slot("chrome"), on.0, on.1, [0.0146, 0.0105], 0.0120, 10);
        draw(
            p,
            "chrome",
            &city_blade(c, d, side),
            6,
            9,
            [End::Flat(0.0); 2],
        );
        screw(
            p.slot("metal"),
            q(x - 0.020, 0.0045, -0.030),
            Vec3::Y,
            0.0032,
            0.0014,
        );
    }
    // The bell on the left, inside the lever: a dome on its clamp.
    let s = 0.245;
    let (at, along, ..) = line.frame(s);
    ring(p.slot("metal"), at, along, [0.0140, 0.0105], 0.0100, 10);
    let up = Vec3::new(0.10, 0.97, -0.20).normalize();
    let up = (up - along * up.dot(along)).normalize();
    turned(
        p.slot("metal"),
        at + up * 0.0110,
        up,
        &[&[(0.0, 0.0060), (0.0090, 0.0060)]],
        8,
    );
    turned(
        p.slot("chrome"),
        at + up * 0.0190,
        up,
        &[
            &[(0.0012, 0.0), (0.0, 0.0245)],
            &[(0.0, 0.0250), (0.0030, 0.0256), (0.0040, 0.0244)],
            &[
                (0.0040, 0.0244),
                (0.0100, 0.0215),
                (0.0150, 0.0150),
                (0.0175, 0.0070),
                (0.0180, 0.0),
            ],
        ],
        24,
    );
    screw(p.slot("metal"), at + up * 0.0370, up, 0.0036, 0.0016);
    // Its thumb striker.
    cast(
        p,
        "metal",
        Sweep {
            path: &[
                at + up * 0.0200 + Vec3::Z * 0.020,
                at + up * 0.0195 + Vec3::new(-0.010, 0.0, 0.034),
            ],
            front: up,
            secs: &[(0.0, oval(3.0, 1.2, 2.2)), (1.0, oval(4.2, 1.4, 2.2))],
            k: [0.0; 2],
        },
        6,
        2,
        0.0004,
    );
}

/// The city bar's brake lever, ahead of the fingers.
pub(super) fn city_blade(c: Vec3, d: &Design, side: f32) -> Tube {
    let Bars::Swept { width, rise, sweep } = d.bars else {
        unreachable!("a city bar");
    };
    let x = 0.5 * width - 0.146;
    let q = |x: f32, y: f32, z: f32| c + Vec3::new(side * x, rise + y, sweep + z);
    Tube::new(Sweep {
        path: &[
            q(x - 0.018, -0.001, -0.010),
            q(x - 0.021, -0.002, -0.038),
            q(x - 0.006, -0.003, -0.066),
            q(x + 0.046, -0.005, -0.073),
            q(x + 0.090, -0.008, -0.067),
            q(x + 0.106, -0.009, -0.071),
        ],
        front: Vec3::Y,
        secs: &[
            (0.0, oval(6.0, 7.0, 2.6)),
            (0.3, oval(3.4, 6.0, 2.5)),
            (1.0, oval(2.4, 4.6, 2.2)),
        ],
        k: [0.0; 2],
    })
}

/// Where the brake's cable leaves the city bar's lever on side ±1.
pub(super) fn city_lever(f: &Frame, d: &Design, side: f32) -> Vec3 {
    let Bars::Swept { width, rise, sweep } = d.bars else {
        return f.bar_clamp;
    };
    let x = 0.5 * width - 0.166;
    f.bar_clamp + Vec3::new(side * x, rise - 0.002, sweep - 0.026)
}

/// The city bar's line: out from the clamp, up and back to the grips.
pub(super) fn swept_line(c: Vec3, hw: f32, rise: f32, sweep: f32) -> Tube {
    let half = [
        (hw - 0.118, rise, sweep),
        (hw - 0.150, rise, sweep - 0.0005),
        (hw - 0.172, rise * 0.95, sweep - 0.012),
        (0.105, rise * 0.60, sweep * 0.30),
        (0.078, rise * 0.16, -0.0060),
        (0.040, 0.0, 0.0),
    ];
    let mut path: Vec<Vec3> = half.iter().map(|q| c + Vec3::new(-q.0, q.1, q.2)).collect();
    path.push(c);
    path.extend(half.iter().rev().map(|q| c + Vec3::new(q.0, q.1, q.2)));
    Tube::new(Sweep {
        path: &path,
        front: Vec3::new(0.0, 0.6, 0.8),
        secs: &[
            (0.0, round(11.0)),
            (0.42, round(11.0)),
            (0.47, round(12.7)),
            (0.53, round(12.7)),
            (0.58, round(11.0)),
            (1.0, round(11.0)),
        ],
        k: [0.0; 2],
    })
}

// --- What the handlebar's node holds -----------------------------------------

/// The handlebar node's parts at the close level: the bar with its levers
/// and grips, the front lamp, the computer.
pub(super) fn build(p: &mut Parts, d: &Design, kit: &Kit, f: &Frame, shape: &FrameShape) {
    match d.bars {
        Bars::Drop { .. } => drop_bar(p, d, kit, f),
        Bars::Aero => aero_bar(p, f.bar_clamp),
        Bars::Flat { width, rise } => mountain_bar(p, f, shape, width, rise),
        Bars::Swept { .. } => city_bar(p, d, f.bar_clamp),
    }
    p.pen(Finish::Plastic);
    lamp(p, d, kit, f.bar_clamp);
    if kit.computer {
        computer(p, f.bar_clamp);
    }
    p.pen(Finish::Own);
}

/// The front lamp: a small one under the stem's plate, or the light set's
/// on the bar beside the stem.
fn lamp(p: &mut Parts, d: &Design, kit: &Kit, c: Vec3) {
    let (at, r, long, strap) = match kit.lights {
        Lamps::Set => (c + Vec3::new(0.060, -0.0345, -0.004), 0.0150, 0.056, true),
        // The folding bike's is on its head tube.
        Lamps::Basic if d.folding => return,
        Lamps::Basic => (c + Vec3::new(0.0, -0.0345, -0.002), 0.0100, 0.040, false),
    };
    let front = Vec3::NEG_Z;
    let back = at - front * 0.5 * long;
    turned(
        p.slot("component"),
        back,
        front,
        &[
            &[(0.0, 0.0), (0.0, 0.62 * r)],
            &[(0.0, 0.62 * r), (0.14 * long, 0.92 * r)],
            &[(0.14 * long, 0.92 * r), (0.62 * long, 0.92 * r)],
            &[(0.62 * long, 0.90 * r), (0.62 * long, r)],
            &[(0.62 * long, r), (long, r)],
            &[(long, r), (0.95 * long, 0.80 * r)],
        ],
        11,
    );
    turned(
        p.slot("light_front"),
        back,
        front,
        &[&[
            (0.95 * long, 0.81 * r),
            (0.985 * long, 0.50 * r),
            (long, 0.0),
        ]],
        11,
    );
    // What holds it (under the one-piece wing there is no plate).
    let one = kit.cockpit == Cockpit::Integrated;
    let top = if strap {
        ring(
            p.slot("component"),
            c + Vec3::X * 0.060,
            Vec3::X,
            [BAR_R + 0.0034, BAR_R - 0.0010],
            0.0140,
            10,
        );
        c + Vec3::new(0.060, -BAR_R, -0.004)
    } else {
        c + Vec3::new(0.0, if one { -0.0060 } else { -0.0170 }, -0.002)
    };
    cast(
        p,
        "component",
        Sweep {
            path: &[top, at + Vec3::Y * 0.5 * r],
            front,
            secs: &[(0.0, oval(5.0, 7.5, 3.0)), (1.0, oval(4.2, 6.5, 3.0))],
            k: [0.0; 2],
        },
        6,
        1,
        0.0,
    );
}

/// The computer on its mount ahead of the bar.
fn computer(p: &mut Parts, c: Vec3) {
    let tilt = Quat::from_rotation_x(0.25);
    let unit = c + Vec3::new(0.0, 0.0240, -0.0850);
    let place = |h: f32| Place {
        at: unit + tilt * Vec3::Y * h,
        right: tilt * Vec3::X,
        up: tilt * Vec3::NEG_Z,
    };
    let case = |w: f32, l: f32, r: f32| {
        rounded(&[
            (Vec2::new(-w, -l), r, 3),
            (Vec2::new(w, -l), r, 3),
            (Vec2::new(w, l), r, 3),
            (Vec2::new(-w, l), r, 3),
        ])
    };
    plate(
        p.slot("component"),
        place(0.0),
        &case(0.0290, 0.0450, 0.0085),
        &[],
        [-0.0090, 0.0072],
        [Face::Bevel(0.0030), Face::Bevel(0.0018)],
    );
    plate(
        p.slot("lens"),
        place(0.0072),
        &case(0.0250, 0.0375, 0.0040),
        &[],
        [-0.0010, 0.0005],
        [Face::None, Face::Sharp],
    );
    // Buttons on both sides.
    for (x, z) in [
        (-1.0f32, 0.020f32),
        (-1.0, -0.004),
        (1.0, 0.020),
        (1.0, -0.004),
    ] {
        p.slot("component").cuboid(
            unit + tilt * Vec3::new(x * 0.0292, -0.0008, z),
            Vec3::new(0.0010, 0.0022, 0.0060),
            tilt,
        );
    }
    // The mount: a puck under the unit, an arm back to a ring on the bar.
    turned(
        p.slot("component"),
        unit + tilt * Vec3::Y * -0.0170,
        tilt * Vec3::Y,
        &[
            &[(0.0, 0.0), (0.0, 0.0125)],
            &[(0.0, 0.0140), (0.0085, 0.0140)],
        ],
        12,
    );
    cast(
        p,
        "component",
        Sweep {
            path: &[
                c + Vec3::new(0.0300, 0.0060, -0.0130),
                c + Vec3::new(0.0290, 0.0080, -0.0320),
                c + Vec3::new(0.0200, 0.0070, -0.0600),
                c + Vec3::new(0.0040, 0.0085, -0.0800),
            ],
            front: Vec3::Y,
            secs: &[(0.0, oval(6.5, 5.0, 3.0)), (1.0, oval(8.0, 3.6, 3.0))],
            k: [0.0; 2],
        },
        6,
        5,
        0.0,
    );
    ring(
        p.slot("component"),
        c + Vec3::X * 0.0300,
        Vec3::X,
        [0.0198, 0.0120],
        0.0110,
        12,
    );
}

// --- The stem and what stands under it ---------------------------------------

/// The stem on the steerer with its plate and bolts, the spacers, the
/// headset's cover and the top cap (the bike node's parts; the folding
/// bike's handlepost stands in place of the steerer).
pub(super) fn stem(p: &mut Parts, d: &Design, kit: &Kit, f: &Frame, shape: &FrameShape) {
    let up = -f.steer_dir;
    let c = f.bar_clamp;
    let l = f.steerer_top.distance(c);
    let along = (c - f.steerer_top) / l;
    let own = if d.folding { "chrome" } else { "component" };
    let slot = match kit.cockpit {
        Cockpit::Carbon | Cockpit::Integrated => "carbon",
        _ => own,
    };
    // Down on the steerer to the spacers, at most 21 mm.
    let below = (d.spacers + 0.015 - 0.004).min(0.021);
    let head = shape.lines.head[1];
    if d.folding {
        handlepost(p, f);
    } else {
        // (A deep head tube's tail runs into the top tube.)
        let foot = Sec {
            r: head.r.min(0.024),
            ..head.grown(-0.0006)
        };
        // The headset's cover on the head tube, in its shape, drawn in to
        // the round spacers on it.
        cast(
            p,
            "component",
            Sweep {
                path: &[f.head_top - up * 0.001, f.head_top + up * 0.0080],
                front: f.rake_dir(),
                secs: &[(0.0, foot), (0.25, foot.grown(-0.0004)), (1.0, round(18.4))],
                k: [0.0; 2],
            },
            16,
            3,
            0.0,
        );
        let top = d.spacers + 0.015 - below;
        let n = (((top - 0.008) / 0.0105).round().max(0.0)) as u32;
        for i in 0..n {
            let h = (top - 0.008) / n as f32;
            ring(
                p.slot("component"),
                f.head_top + up * (0.0072 + h * (i as f32 + 0.5)),
                up,
                [0.0182, 0.0165],
                h - 0.0003,
                14,
            );
        }
        if n == 0 {
            p.slot("component").tube(
                f.head_top,
                f.head_top + up * (top + 0.002),
                0.0165,
                0.0165,
                12,
                false,
            );
        }
    }
    if kit.cockpit == Cockpit::Integrated {
        let b = one_piece(f, d);
        Net::new(&b, 1, grid(14, 7, 3.0), [End::Flat(0.0030), End::Hidden]).emit(
            p,
            |_, _| slot,
            slot,
        );
        // Its clamp's screws behind.
        for h in [-0.0055f32, 0.0045] {
            screw(
                p.slot("metal"),
                f.steerer_top - along * 0.0222 + up * h,
                -along,
                0.0026,
                0.0010,
            );
        }
        // (Flat on the wing's top, not square to the steerer.)
        let flat = Vec3::X.cross(along).normalize();
        cap(p, f, flat * flat.y.signum(), 0.0112, 0.0135);
        return;
    }
    let mut b = Body::default();
    b.add(Tube::bar(
        f.steerer_top - up * below,
        f.steerer_top + up * 0.0190,
        along,
        sec(18.6, 18.0, 21.0, 2.1, 2.8, 0.18),
        0.0,
    ));
    let square = if d.suspension { 3.2 } else { 2.6 };
    b.add(Tube::new(Sweep {
        path: &[f.steerer_top, c - along * 0.004],
        front: Vec3::Y,
        secs: &[
            (0.0, oval(17.0, 16.5, square)),
            (0.45, oval(14.2, 14.2, square)),
            (1.0, oval(18.5, 15.6, square)),
        ],
        k: [0.007, 0.007],
    }));
    // The bar's clamp behind the plate.
    let half = 0.0225;
    b.add(Tube::bar(
        c - Vec3::X * half,
        c + Vec3::X * half,
        along,
        sec(19.6, 6.4, 19.0, 9.0, 2.1, 0.0),
        0.006,
    ));
    let flat = End::Flat(0.0012);
    Net::new(&b, 0, grid(14, 3, 2.0), [flat, flat]).emit(p, |_, _| slot, slot);
    Net::new(
        &b,
        1,
        grid(12, if l > 0.07 { 6 } else { 5 }, 3.0),
        [End::Hidden; 2],
    )
    .emit(p, |_, _| slot, slot);
    Net::new(&b, 2, grid(14, 3, 1.0), [flat, flat]).emit(p, |_, _| slot, slot);
    // The plate in front of the bar, a gap away, with its four bolts.
    let face = Tube::bar(
        c + along * 0.0085 - Vec3::X * half,
        c + along * 0.0085 + Vec3::X * half,
        along,
        sec(19.4, 11.6, 0.6, 2.7, 8.0, 0.0),
        0.0,
    );
    draw(p, slot, &face, 14, 1, [flat, flat]);
    for s in [0.17f32, 0.83] {
        for phi in [0.26 * PI, 0.74 * PI] {
            // (At the sides of the bar, above and below it.)
            let at = face.point(s, phi);
            screw(p.slot("metal"), at - along * 0.0016, along, 0.0031, 0.0030);
        }
    }
    // The clamp's two bolts on the steerer, from the side.
    let clamp = &b.tubes[0];
    for (at, phi) in [(0.20f32, -0.08 * PI), (0.72, -0.92 * PI)] {
        let q = clamp.point(at, phi);
        let out = Vec3::X * (q.x - c.x).signum();
        screw(p.slot("metal"), q - out * 0.0012, out, 0.0030, 0.0022);
    }
    if d.folding {
        return;
    }
    cap(p, f, up, 0.0186, 0.0166);
}

/// The top cap on the steerer, its foot `h` above the stem's line,
/// `r` its radius.
fn cap(p: &mut Parts, f: &Frame, up: Vec3, h: f32, r: f32) {
    let at = f.steerer_top + up * h;
    turned(
        p.slot("component"),
        at,
        up,
        &[
            &[(0.0, r), (0.0024, r)],
            &[(0.0024, r), (0.0040, 0.84 * r), (0.0044, 0.0)],
        ],
        14,
    );
    screw(p.slot("metal"), at + up * 0.0042, up, 0.0044, 0.0012);
}

/// The folding bike's tall post with its fold joint above the head tube
/// and the joint's lever.
fn handlepost(p: &mut Parts, f: &Frame) {
    let up = -f.steer_dir;
    p.slot("chrome").tube(
        f.head_top,
        f.steerer_top + up * 0.0180,
        0.0160,
        0.0160,
        18,
        true,
    );
    // The two flanges of the joint, a dark gap between them.
    let at = f.head_top + up * 0.050;
    for (from, axis) in [(at + up * 0.0010, up), (at - up * 0.0010, -up)] {
        turned(
            p.slot("chrome"),
            from,
            axis,
            &[
                &[(0.0, 0.0), (0.0, 0.0238)],
                &[(0.0, 0.0240), (0.0060, 0.0240)],
                &[(0.0060, 0.0240), (0.0130, 0.0200), (0.0300, 0.0172)],
                &[(0.0300, 0.0172), (0.0300, 0.0160)],
            ],
            18,
        );
    }
    p.slot("component")
        .tube(at - up * 0.002, at + up * 0.002, 0.0225, 0.0225, 14, false);
    // The hinge's pin on the right, the clamp and its lever on the left.
    p.slot("metal").tube(
        at + Vec3::new(0.0245, 0.0, 0.0) + f.rake_dir() * 0.011,
        at + Vec3::new(0.0245, 0.0, 0.0) - f.rake_dir() * 0.011,
        0.0038,
        0.0038,
        8,
        true,
    );
    cast(
        p,
        "metal",
        Sweep {
            path: &[
                at + Vec3::new(-0.0235, 0.0, 0.0) + f.rake_dir() * 0.012,
                at + Vec3::new(-0.0275, 0.0, 0.0),
                at + Vec3::new(-0.0290, 0.0, 0.0) - f.rake_dir() * 0.020 - up * 0.014,
                at + Vec3::new(-0.0290, 0.0, 0.0) - f.rake_dir() * 0.027 - up * 0.040,
            ],
            front: Vec3::NEG_X,
            secs: &[
                (0.0, oval(6.0, 5.0, 2.6)),
                (0.4, oval(5.6, 3.6, 2.6)),
                (1.0, oval(5.0, 2.0, 2.4)),
            ],
            k: [0.0; 2],
        },
        8,
        7,
        0.0008,
    );
    // The head tube's cover.
    turned(
        p.slot("chrome"),
        f.head_top - up * 0.001,
        up,
        &[&[(0.0, 0.0215), (0.0030, 0.0212), (0.0065, 0.0165)]],
        18,
    );
}

/// The cables of mechanical shifting (drop bars): out of the tape beside
/// the stem, round the head tube in a loose bow, into the down tube.
pub(super) fn cables(p: &mut Parts, f: &Frame, shape: &FrameShape) {
    let down = shape.down_tube();
    let (c, _, _, s) = down.frame(0.84);
    for side in [-1.0f32, 1.0] {
        let from = f.bar_clamp + Vec3::new(side * (TAPE_FROM + 0.002), -0.0105, -0.0030);
        let into = c + Vec3::X * side * (s.a - 0.004);
        let mid = f.head_top.lerp(f.head_bottom, 0.30);
        housing(
            p.slot("component"),
            &[
                from,
                from + Vec3::new(-side * 0.012, -0.006, -0.018),
                f.head_top.lerp(f.bar_clamp, 0.62) + Vec3::new(side * 0.046, -0.022, -0.030),
                mid + f.rake_dir() * 0.034 + Vec3::X * side * 0.040,
                into + Vec3::X * side * 0.012 + Vec3::new(0.0, 0.030, -0.020),
                into + Vec3::X * side * 0.004,
                into,
            ],
            0.0025,
            12,
        );
    }
}
