//! The rear derailleur (the realism plan's bikes, the stage after BK3;
//! spec 14 Phase 15, 15T *Rear derailleurs*), at the close and at the group
//! level.
//!
//! From the drive side it is a Z: from the hanger's bolt back and down to
//! the rear knuckle, forward under the cassette along the parallelogram's
//! two links, then down the cage, which leans forward to the lower pulley.
//! Seen from behind it leans in: the rear knuckle stands outside the
//! hanger, the front one over the chain.
//!
//! Three kinds, by the bike and its groupset ([`Derailleur`]): a road one
//! with a short cage; one for a single chainring with an extra link on the
//! hanger, a clutch under a cover and a long cage; and either of them
//! electronic, with the motor in the rear knuckle and a thin wire instead
//! of the cable. The folding bike has a hub gear and none.
//!
//! All shapes are generic and our own: no maker's part is copied.

use std::f32::consts::{PI, TAU};

use glam::{Vec2, Vec3};

use super::drivetrain::{Chain, at, housing, screw, side, teeth};
use super::frame::{FrameShape, lathe, share_at};
use super::plate::{Face, Place, plate, rounded, unit};
use super::surface::{Body, End, Net, Sec, Sweep, Tube, grid, oval, round, sec};
use super::wheel::{chain_cog, pitch_radius};
use super::{Design, Frame, Kit};
use crate::finish::Finish;
use crate::mesh::{Parts, Shape};
use crate::stable::Stable;

/// The hanger's two faces (m from the bike's middle).
pub const HANGER_X: [f32; 2] = [0.0690, 0.0740];
/// The faces of the cage's outer and of its inner plate, from the chain's
/// plane.
const OUTER: [f32; 2] = [0.0046, 0.0070];
const INNER: [f32; 2] = [-0.0066, -0.0050];
/// The middle planes of the parallelogram's outer and inner link at the
/// rear knuckle (m from the bike's middle) and at the front one (from the
/// chain's plane).
const LINKS_REAR: [f32; 2] = [0.0842, 0.0722];
const LINKS_FRONT: [f32; 2] = [0.0242, 0.0122];
/// The gap between the teeth of the upper pulley and of the cog the chain
/// runs on, on their pitch circles.
const GAP: f32 = 0.0115;

/// Where the rear derailleur's parts are, in the side view (right: the
/// front).
#[derive(Debug, Clone, Copy)]
pub struct Derailleur {
    /// Its bolt in the hanger.
    pub bolt: Vec2,
    /// What the rear knuckle turns on: the same bolt, or the extra link's
    /// second pivot.
    pub pivot: Vec2,
    /// The middles of the parallelogram's rear and front pins.
    pub rear: Vec2,
    pub front: Vec2,
    /// The front knuckle's axis: the cage turns about it.
    pub knuckle: Vec2,
    /// The upper and the lower pulley's axles.
    pub guide: Vec2,
    pub lower: Vec2,
    /// The pulleys' teeth.
    pub teeth: [u32; 2],
    /// The pulleys' plane.
    pub x: f32,
    /// One chainring: the extra link, a clutch, the long cage.
    pub clutch: bool,
}

/// A point of the side view in millimetres.
const fn mm(x: f32, y: f32) -> Vec2 {
    Vec2::new(x * 1e-3, y * 1e-3)
}

/// The rear derailleur of a bike that has one: the upper pulley under the
/// cog the chain runs on and a little in front of the axle, the cage
/// forward and down from it – long where one chainring leaves all the slack
/// to it.
pub fn derailleur(d: &Design, f: &Frame) -> Option<Derailleur> {
    if d.folding {
        return None;
    }
    let (x, cog) = chain_cog(d);
    let hub = side(f.rear_hub);
    let clutch = d.rings.1.is_none();
    let teeth = if clutch { [12, 13] } else { [11, 11] };
    // The upper pulley's place: ahead of the axle, as far from it as the
    // two pitch circles and the gap want.
    let ahead = if clutch { 0.015 } else { 0.010 };
    let far = cog + pitch_radius(teeth[0]) + GAP;
    let guide = hub + Vec2::new(ahead, -(far * far - ahead * ahead).sqrt());
    let (cage, lean) = if d.suspension {
        (0.098, 14.0f32)
    } else if clutch {
        (0.088, 14.0)
    } else {
        (0.056, 22.0)
    };
    let lean = lean.to_radians();
    let (bolt, pivot, rear, knuckle, front) = if clutch {
        let bolt = if d.suspension {
            mm(-12.0, -29.0)
        } else {
            mm(-13.0, -28.0)
        };
        (
            bolt,
            bolt + mm(-26.0, -5.0),
            mm(-43.0, -60.0),
            mm(3.0, 6.0),
            mm(-21.0, 8.0),
        )
    } else {
        let bolt = mm(-13.0, -24.0);
        (bolt, bolt, mm(-44.0, -45.0), mm(-4.0, 5.5), mm(-22.5, 9.0))
    };
    Some(Derailleur {
        bolt: hub + bolt,
        pivot: hub + pivot,
        rear: hub + rear,
        front: guide + front,
        knuckle: guide + knuckle,
        guide,
        lower: guide + Vec2::new(lean.sin(), -lean.cos()) * cage,
        teeth,
        x,
        clutch,
    })
}

/// A bolt's or a pin's dished head with its hexagon hole: radius `r`, its
/// rim `h` over the surface at `c`.
fn socket(p: &mut Parts, slot: &'static str, c: Vec3, r: f32, h: f32) {
    let hole = 0.46 * r;
    lathe(
        p.slot(slot),
        c - Vec3::X * 0.0004,
        Vec3::X,
        &[
            (0.0, r),
            (h + 0.0002, 0.95 * r),
            (h - 0.0006, hole + 0.0003),
        ],
        if slot == "alloy" { 10 } else { 12 },
    );
    lathe(
        p.slot(if slot == "component" {
            "metal"
        } else {
            "component"
        }),
        c + Vec3::X * (h - 0.0011),
        Vec3::X,
        &[(0.0, hole + 0.0009), (0.0, 0.0)],
        6,
    );
}

/// Tubes flowing into each other: each net with its sides, rows and ends.
fn casting(p: &mut Parts, slot: &'static str, tubes: Vec<(Tube, u32, u32, [End; 2])>) {
    let mut b = Body::default();
    let mut nets = Vec::new();
    for (t, sides, rows, ends) in tubes {
        nets.push((b.add(t), sides, rows, ends));
    }
    for (i, sides, rows, ends) in nets {
        Net::new(&b, i, grid(sides, rows, 1.0), ends).emit(p, |_, _| slot, slot);
    }
}

/// The hanger: a flat tongue out of the dropout with an eye for the bolt
/// and a step behind the eye for the stop screw.
fn hanger(p: &mut Parts, hub: Vec2, bolt: Vec2) {
    let along = (bolt - hub).normalize();
    // (Across it, to the rear.)
    let back = -along.perp();
    let len = bolt.distance(hub);
    let mut o = vec![
        hub + back * 0.0080 + along * 0.004,
        hub + back * 0.0064 + along * (0.55 * len),
        bolt + back * 0.0112 - along * 0.0040,
        bolt + back * 0.0112 + along * 0.0010,
    ];
    // Round the eye, from the rear over the bottom to the front.
    for k in 1..7 {
        let a = PI * k as f32 / 7.0;
        o.push(bolt + (back * a.cos() + along * a.sin()) * 0.0085);
    }
    o.push(bolt - back * 0.0085);
    o.push(hub - back * 0.0062 + along * (0.55 * len));
    o.push(hub - back * 0.0080 + along * 0.004);
    plate(
        p.slot("alloy"),
        Place::side(Vec3::ZERO),
        &o,
        &[],
        HANGER_X,
        [Face::Sharp, Face::Sharp],
    );
}

/// A sweep in the side view at the heights `x` over it: (point, height).
fn flat(path: &[(Vec2, f32)]) -> Vec<Vec3> {
    path.iter().map(|(q, x)| at(*q, *x)).collect()
}

fn swept(path: &[Vec3], front: Vec3, secs: &[(f32, Sec)], k: f32) -> Tube {
    Tube::new(Sweep {
        path,
        front,
        secs,
        k: [k; 2],
    })
}

/// The rear derailleur `r` with what fixes it to the frame and moves it.
pub(super) fn rear(
    p: &mut Parts,
    kit: &Kit,
    f: &Frame,
    shape: &FrameShape,
    r: &Derailleur,
    way: &Chain,
) {
    let hub = side(f.rear_hub);
    hanger(p, hub, r.bolt);
    let end = knuckle(p, kit, r);
    parallelogram(p, kit, r);
    front_knuckle(p, r);
    cage(p, kit, r);
    for (i, c) in [r.guide, r.lower].into_iter().enumerate() {
        pulley(p, r, i, c, way);
    }
    screw(
        p.slot("metal"),
        at(r.lower, r.x + OUTER[1]),
        Vec3::X,
        0.0044,
        0.0013,
    );
    line(p, kit, f, shape, r, end);
}

/// The rear knuckle on its bolt with the screws in it. Returns where the
/// cable's housing or the wire ends on it, over the adjuster or the plug,
/// and that one's foot.
fn knuckle(p: &mut Parts, kit: &Kit, r: &Derailleur) -> [Vec3; 2] {
    // What it turns on, from the hanger's face out.
    let (x0, x1) = if r.clutch {
        // The extra link: a flat bracket from the hanger's bolt to the
        // second pivot, waisted between its two eyes.
        let along = (r.pivot - r.bolt).normalize();
        let up = -along.perp();
        let m = 0.5 * (r.pivot + r.bolt);
        let eye = |c: Vec2, dir: f32, rad: f32| {
            (0..5).map(move |k| {
                let a = -0.5 * PI + PI * k as f32 / 4.0;
                c + (along * dir * a.cos() + up * dir * a.sin()) * rad
            })
        };
        let mut o: Vec<Vec2> = eye(r.pivot, 1.0, 0.0090).collect();
        o.push(m + up * 0.0068);
        o.extend(eye(r.bolt, -1.0, 0.0092));
        o.push(m - up * 0.0068);
        plate(
            p.slot("component"),
            Place::side(Vec3::ZERO),
            &o,
            &[],
            [HANGER_X[1], 0.0825],
            [Face::Sharp; 2],
        );
        socket(p, "metal", at(r.bolt, 0.0825), 0.0083, 0.0024);
        (0.0768, 0.0888)
    } else {
        (HANGER_X[1], 0.0868)
    };
    let barrel = Tube::bar(
        at(r.pivot, x0),
        at(r.pivot, x1),
        Vec3::Y,
        round(9.9),
        0.0045,
    );
    let flat_end = [End::Flat(0.0), End::Flat(0.0012)];
    let out = if kit.electronic {
        // The motor's block, closed and smooth, the links' ends in it.
        let c = if r.clutch {
            r.rear + mm(-9.0, 5.0)
        } else {
            r.rear + mm(-9.0, 2.0)
        };
        let block = swept(
            &[
                at(c + mm(-0.5, 18.0), 0.0800),
                at(c + mm(1.0, -17.0), 0.0795),
            ],
            Vec3::X,
            &[
                (0.0, sec(10.5, 8.2, 8.6, 4.2, 3.6, 0.0)),
                (0.35, sec(12.8, 9.8, 9.6, 4.2, 3.6, 0.0)),
                (0.75, sec(12.8, 9.4, 9.6, 4.2, 3.6, 0.0)),
                (1.0, sec(10.8, 7.6, 8.6, 4.2, 3.6, 0.0)),
            ],
            0.006,
        );
        let mut tubes = vec![(barrel, 12, 2, flat_end)];
        if r.pivot.distance(c) > 0.022 {
            let arm = swept(
                &flat(&[
                    (r.pivot, 0.0808),
                    (r.pivot.lerp(c + mm(4.0, 8.0), 0.5) + mm(0.0, 1.0), 0.0806),
                    (c + mm(4.0, 8.0), 0.0800),
                ]),
                Vec3::X,
                &[
                    (0.0, sec(7.0, 5.4, 6.0, 2.8, 3.0, 0.0)),
                    (1.0, sec(8.5, 7.0, 7.0, 2.8, 3.0, 0.0)),
                ],
                0.006,
            );
            tubes.push((arm, 8, 3, [End::Hidden; 2]));
        }
        tubes.push((block, 12, 3, [End::Flat(0.0026); 2]));
        casting(p, "component", tubes);
        // A lid over the motor, with its joint round it.
        let q = |x: f32, y: f32| c + mm(x, y);
        plate(
            p.slot("alloy"),
            Place::side(Vec3::ZERO),
            &rounded(&[
                (q(-7.5, -9.0), 0.0030, 3),
                (q(5.0, -9.5), 0.0030, 3),
                (q(6.5, 8.5), 0.0030, 3),
                (q(-6.0, 10.0), 0.0030, 3),
            ]),
            &[],
            [0.0880, 0.0904],
            [Face::None, Face::Bevel(0.0009)],
        );
        // The wire's plug on top.
        let foot = at(c + mm(-3.5, 15.0), 0.0800);
        let up = at(Vec2::new(-0.10, 0.995), 0.0);
        lathe(
            p.slot("component"),
            foot,
            up,
            &[(0.0, 0.0036), (0.0068, 0.0032), (0.0068, 0.0014)],
            8,
        );
        [foot + up * 0.0066, foot]
    } else {
        // The casting: from the bolt back and down over the rear pins; an
        // arm at its rear corner holds the cable's adjuster.
        let (foot, spine, a) = if r.clutch {
            let foot = r.pivot + mm(-22.5, 12.0);
            (
                foot,
                flat(&[
                    (foot, 0.0820),
                    (foot + mm(2.5, -9.0), 0.0818),
                    (r.rear + mm(-6.5, 17.0), 0.0812),
                    (r.rear + mm(-2.0, 4.0), 0.0790),
                    (r.rear + mm(-1.0, -11.0), 0.0782),
                ]),
                [5.4f32, 7.6, 8.6],
            )
        } else {
            (
                r.rear + mm(-13.5, 6.5),
                flat(&[
                    (r.pivot, 0.0806),
                    (r.pivot + mm(-13.0, 0.0), 0.0806),
                    (r.rear + mm(-0.5, 16.0), 0.0806),
                    (r.rear + mm(-3.5, 2.0), 0.0792),
                    (r.rear + mm(-2.0, -11.0), 0.0782),
                ]),
                [7.4f32, 7.8, 8.4],
            )
        };
        let mut tubes = vec![(barrel, 12, 2, flat_end)];
        tubes.push((
            swept(
                &spine,
                Vec3::X,
                &[
                    (0.0, sec(a[0], 5.4, 5.0, 2.6, 3.0, 0.0)),
                    (0.45, sec(a[1], 6.4, 5.6, 2.6, 3.0, 0.0)),
                    (0.80, sec(a[2], 3.4, 3.4, 3.0, 3.0, 0.0)),
                    (1.0, sec(a[2] - 2.4, 3.0, 3.0, 2.6, 2.6, 0.0)),
                ],
                0.006,
            ),
            8,
            if r.clutch { 5 } else { 6 },
            [
                if r.clutch {
                    End::Flat(0.0)
                } else {
                    End::Hidden
                },
                End::Flat(0.0),
            ],
        ));
        if !r.clutch {
            tubes.push((
                swept(
                    &flat(&[
                        (r.rear + mm(1.0, 6.0), 0.0806),
                        (foot + mm(-5.2, 0.0), 0.0818),
                    ]),
                    Vec3::X,
                    &[(0.0, oval(6.6, 5.4, 2.4)), (1.0, oval(4.8, 5.4, 3.0))],
                    0.006,
                ),
                8,
                2,
                [End::Hidden, End::Flat(0.0)],
            ));
        }
        casting(p, "component", tubes);
        // The adjuster on it: a ribbed barrel with a bright collar.
        let lift = if r.clutch { -0.0016 } else { 0.0030 };
        let up = at(Vec2::new(-0.10, 0.995), 0.0);
        let foot = at(foot, 0.0820) + up * lift;
        ribbed(p.slot("component"), foot, up, 0.0128);
        lathe(
            p.slot("metal"),
            foot + up * 0.0124,
            up,
            &[(0.0, 0.0035), (0.0034, 0.0033), (0.0034, 0.0021)],
            6,
        );
        // The two limit screws in the knuckle's back.
        for (x, y) in [(-10.0f32, 3.5f32), (-8.0, -6.0)] {
            let c = r.rear + mm(x, y);
            screw(
                p.slot("metal"),
                at(c, 0.0786),
                at(Vec2::NEG_X, 0.0),
                0.0027,
                0.0012,
            );
        }
        [foot + up * 0.0150, foot]
    };
    socket(
        p,
        if r.clutch { "alloy" } else { "metal" },
        at(r.pivot, x1),
        if r.clutch { 0.0076 } else { 0.0081 },
        if r.clutch { 0.0011 } else { 0.0022 },
    );
    // The stop screw behind the eye, against the hanger's step: held by the
    // inner side of what turns on the bolt.
    let (tip, head, x) = if r.clutch {
        (r.bolt + mm(-11.0, -0.5), r.bolt + mm(-21.5, 1.0), 0.0734)
    } else {
        (r.bolt + mm(-11.0, 1.0), r.bolt + mm(-22.0, 5.0), 0.0748)
    };
    p.slot("metal")
        .tube(at(tip, x), at(head, x), 0.0017, 0.0017, 4, false);
    screw(
        p.slot("metal"),
        at(head, x),
        at((head - tip).normalize(), 0.0),
        0.0031,
        0.0018,
    );
    out
}

/// The adjuster's barrel: ribs round it as shaded facets.
fn ribbed(s: &mut Shape, foot: Vec3, up: Vec3, h: f32) {
    const RIBS: usize = 8;
    let u = Vec3::X;
    let v = up.cross(u).normalize();
    let ring = |r: f32, h: f32| -> Vec<Vec3> {
        (0..RIBS)
            .map(|k| {
                let a = TAU * k as f32 / RIBS as f32;
                foot + up * h + (u * a.cos() + v * a.sin()) * r
            })
            .collect()
    };
    let mut pos = ring(0.0052, 0.0);
    pos.extend(ring(0.0052, 0.82 * h));
    pos.extend(ring(0.0036, h));
    let n = RIBS as u32;
    let mut tris = Vec::new();
    for row in 0..2 {
        for k in 0..n {
            let (a, b) = (row * n + k, row * n + (k + 1) % n);
            tris.push([a, b, a + n]);
            tris.push([b, b + n, a + n]);
        }
    }
    s.add_flat(&pos, &tris);
}

/// The outer and the inner link's middle lines, from their rear to their
/// front pin.
fn links(r: &Derailleur) -> [[Vec3; 2]; 2] {
    [
        [at(r.rear, LINKS_REAR[0]), at(r.front, r.x + LINKS_FRONT[0])],
        [
            at(r.rear + mm(0.5, -3.0), LINKS_REAR[1]),
            at(r.front + mm(0.5, -6.5), r.x + LINKS_FRONT[1]),
        ],
    ]
}

/// The place of a link's outline: along it to the front, up, and out; its
/// middle halfway between the pins.
fn beside(l: [Vec3; 2]) -> (Place, f32) {
    let right = (l[1] - l[0]).normalize();
    let up = (Vec3::Y - right * right.y).normalize();
    let half = 0.5 * l[0].distance(l[1]);
    let at = 0.5 * (l[0] + l[1]);
    (Place { at, right, up }, half)
}

/// The parallelogram: a broad outer link with a dark inlay along it, a
/// plain inner one further in and lower, their four pins and the return
/// spring between them.
fn parallelogram(p: &mut Parts, kit: &Kit, r: &Derailleur) {
    let [outer, inner] = links(r);
    // Its ends slanted like the pins, its lower edge arched up between
    // them.
    let (at_outer, half) = beside(outer);
    // An electronic one's rear end is inside the motor's block.
    let cut = if kit.electronic { 6.0 } else { 0.0 };
    let h = half * 1e3;
    let c = |x: f32, y: f32, rad: f32, n: usize| (mm(x, y), rad * 1e-3, n);
    plate(
        p.slot("alloy"),
        at_outer,
        &rounded(&[
            c(-h - 4.0 + cut, -9.0, 2.5, 2),
            c(-h + 6.5, -9.6, 3.0, 1),
            c(-0.30 * h, -4.6, 12.0, 1),
            c(0.40 * h, -4.4, 12.0, 1),
            c(h - 5.5, -8.2, 3.0, 1),
            c(h + 4.5, -7.4, 2.5, 2),
            c(h + 2.0, 6.6, 3.0, 2),
            c(0.0, 8.6, 60.0, 1),
            c(-h - 7.0 + cut, 9.0, 3.0, 2),
        ]),
        &[],
        [-0.0026, 0.0032],
        [Face::Sharp, Face::Bevel(0.0014)],
    );
    // The inlay.
    plate(
        p.slot("component"),
        at_outer,
        &rounded(&[
            c(-h + 1.0, 0.4, 1.2, 1),
            c(h - 3.0, 0.2, 1.2, 1),
            c(h - 4.0, 3.8, 1.2, 1),
            c(-h, 5.0, 1.2, 1),
        ]),
        &[],
        [0.0030, 0.0035],
        [Face::None, Face::Sharp],
    );
    let (at_inner, half) = beside(inner);
    let h = half * 1e3;
    plate(
        p.slot("component"),
        at_inner,
        &[
            mm(-h - 5.0, -5.0),
            mm(h + 4.5, -5.0),
            mm(h + 5.0, 4.0),
            mm(-h - 5.5, 5.0),
        ],
        &[],
        [-0.0020, 0.0020],
        [Face::Sharp; 2],
    );
    // The pins: their ends show under and over the outer link and under the
    // inner one.
    let tilt = at(unit(PI * 0.5 + 0.20), 0.0);
    for (c, out, h) in [
        (outer[0], -1.0f32, 0.0101f32),
        (outer[0], 1.0, 0.0096),
        (outer[1], -1.0, 0.0088),
        (outer[1], 1.0, 0.0074),
        (inner[0], -1.0, 0.0062),
        (inner[1], -1.0, 0.0062),
    ] {
        lathe(
            p.slot("metal"),
            c + tilt * (out * (h - 0.0030)) - Vec3::X * 0.0004,
            tilt * out,
            &[(0.0, 0.0022), (0.0030, 0.0021), (0.0030, 0.0)],
            6,
        );
    }
    // The spring: a coil across from the rear knuckle's side low down to
    // the front one's.
    let a = outer[0].lerp(inner[0], 0.46) + at(mm(9.0, -3.0), 0.0);
    let b = outer[1].lerp(inner[1], 0.46) + at(mm(-6.5, -2.0), 0.0);
    spring(p.slot("metal"), a, b);
}

/// A coil spring between `a` and `b`: its turns as rings, bright outside
/// and dark in the gaps.
fn spring(s: &mut Shape, a: Vec3, b: Vec3) {
    const TURNS: usize = 4;
    let axis = (b - a).normalize();
    let len = a.distance(b);
    let mut profile = Vec::new();
    for k in 0..TURNS {
        let h = len * k as f32 / TURNS as f32;
        profile.push((h, 0.0022));
        profile.push((h + 0.5 * len / TURNS as f32, 0.0040));
    }
    profile.push((len, 0.0024));
    lathe(s, a, axis, &profile, 5);
}

/// The front knuckle on the cage's axis with its lug between the links; a
/// clutch under a cover on it where there is one.
fn front_knuckle(p: &mut Parts, r: &Derailleur) {
    let (c, x) = (r.knuckle, r.x + OUTER[1]);
    let [outer, inner] = links(r);
    let mid = 0.5 * (outer[1] + inner[1]) + Vec3::Y * 0.0015;
    let lug = swept(
        &[
            mid + (mid - at(c, mid.x)).normalize() * 0.0056,
            at(c, mid.x + 0.0004),
        ],
        Vec3::Y,
        &[
            (0.0, sec(3.6, 6.6, 7.2, 3.0, 3.0, 0.0)),
            (1.0, sec(4.6, 9.0, 9.0, 3.0, 3.0, 0.0)),
        ],
        0.0,
    );
    casting(
        p,
        "component",
        vec![(lug, 8, 1, [End::Flat(0.0), End::Hidden])],
    );
    if !r.clutch {
        lathe(
            p.slot("component"),
            at(c, x),
            Vec3::X,
            &[(0.0, 0.0124), (0.0156, 0.0124), (0.0190, 0.0076)],
            14,
        );
        // Its cap, let in a little.
        lathe(
            p.slot("alloy"),
            at(c, x + 0.0176),
            Vec3::X,
            &[(0.0, 0.0086), (0.0024, 0.0076), (0.0024, 0.0)],
            14,
        );
        return;
    }
    // The barrel, and over it the clutch's cover: a rounded square with a
    // round boss in its middle, held by three screws.
    lathe(
        p.slot("component"),
        at(c, x),
        Vec3::X,
        &[(0.0, 0.0140), (0.0096, 0.0140)],
        10,
    );
    let e = unit(-0.24);
    let q = |a: f32, b: f32| c + (e * a + e.perp() * b) * 1e-3;
    let (top, half) = (x + 0.0228, 15.6f32);
    plate(
        p.slot("component"),
        Place::side(Vec3::ZERO),
        &rounded(&[
            (q(-half, -half), 0.0095, 3),
            (q(half, -half), 0.0095, 3),
            (q(half, half), 0.0095, 3),
            (q(-half, half), 0.0095, 3),
        ]),
        &[],
        [x + 0.0090, top],
        [Face::Sharp, Face::Bevel(0.0030)],
    );
    lathe(
        p.slot("alloy"),
        at(c, top - 0.0002),
        Vec3::X,
        &[(0.0, 0.0092), (0.0022, 0.0084), (0.0022, 0.0)],
        12,
    );
    for (a, b) in [(-11.2, 11.2), (11.2, 11.2), (-11.2, -11.2)] {
        screw(
            p.slot("metal"),
            at(q(a, b), top - 0.0004),
            Vec3::X,
            0.0019,
            0.0009,
        );
    }
    // Its lever, out of the cover's front top.
    plate(
        p.slot("alloy"),
        Place::side(Vec3::ZERO),
        &rounded(&[
            (q(3.0, half - 2.0), 0.0, 1),
            (q(9.0, half - 2.0), 0.0, 1),
            (q(11.0, half + 6.5), 0.0022, 1),
            (q(5.0, half + 7.5), 0.0022, 2),
        ]),
        &[],
        [x + 0.0125, x + 0.0185],
        [Face::Sharp; 2],
    );
}

/// The cage: two plates round the pulleys. The outer one is an arm from
/// the front knuckle that widens round the lower pulley into a shroud with
/// a heel to the rear, cut out in the arm and round the pulley; the inner
/// one is a plain narrow strap. A tab across the heel keeps the chain in.
fn cage(p: &mut Parts, kit: &Kit, r: &Derailleur) {
    let along = (r.lower - r.guide).normalize();
    let ahead = along.perp();
    let len = r.guide.distance(r.lower) * 1e3;
    // The lower pulley's radius (mm).
    let w = pitch_radius(r.teeth[1]) * 1e3;
    // (`u` mm ahead of the line through the pulleys, `v` mm down it.)
    let q = |u: f32, v: f32| r.guide + (ahead * u + along * v) * 1e-3;
    let c = |u: f32, v: f32, rad: f32, n: usize| (q(u, v), rad * 1e-3, n);
    // From the lower pulley's middle in its radii.
    let low = |u: f32, v: f32, rad: f32, n: usize| c(u * w, len + v * w, rad, n);
    let mut o = vec![
        c(-12.0, 5.0, 6.0, 1),
        c(-11.5, -11.0, 9.0, if r.clutch { 1 } else { 3 }),
        c(8.0, -12.5, 9.0, if r.clutch { 1 } else { 3 }),
        c(13.5, 1.0, 7.0, 1),
    ];
    let holes = if r.clutch {
        o.extend([
            c(11.0, 0.30 * len, 40.0, 1),
            low(0.30, -0.90, 20.0, 2),
            low(0.36, -0.42, 4.0, 1),
            low(0.92, -0.16, 3.0, 2),
            low(0.98, 0.26, 4.0, 2),
            low(0.56, 0.92, 6.0, 2),
            low(-1.12, 1.00, 4.0, 2),
            low(-1.42, 0.46, 3.0, 2),
            low(-0.90, -0.46, 12.0, 1),
            low(-0.36, -1.50, 16.0, 2),
            c(-7.0, 0.28 * len, 30.0, 1),
        ]);
        vec![
            // A long slot down the arm.
            rounded(&[
                c(-3.0, 17.0, 3.0, 2),
                c(7.4, 17.0, 3.0, 2),
                low(0.12, -1.02, 2.0, 2),
                low(-0.18, -1.02, 2.0, 2),
            ]),
            // Round the pulley: behind its middle, and under it.
            rounded(&[
                low(-0.34, -0.84, 2.5, 2),
                low(-0.74, -0.40, 6.0, 1),
                low(-1.22, 0.42, 2.5, 2),
                low(-0.36, 0.06, 3.0, 1),
                low(-0.26, -0.36, 4.0, 2),
            ]),
            rounded(&[
                low(-1.12, 0.74, 2.5, 3),
                low(-0.22, 0.31, 4.0, 2),
                low(0.26, 0.31, 3.0, 2),
                low(0.72, 0.20, 3.0, 2),
                low(0.40, 0.72, 4.0, 2),
            ]),
        ]
    } else {
        o.extend([
            c(9.2, 0.50 * len, 30.0, 2),
            low(0.44, -0.46, 5.0, 1),
            low(0.92, 0.02, 4.0, 3),
            low(0.74, 0.80, 7.0, 3),
            low(-0.20, 1.08, 14.0, 1),
            low(-1.12, 1.02, 3.0, 2),
            low(-1.43, 0.60, 2.5, 2),
            low(-0.36, 0.02, 5.0, 2),
            c(-7.6, 0.50 * len, 30.0, 1),
        ]);
        vec![
            rounded(&[
                c(-2.6, 16.5, 2.4, 2),
                c(4.6, 16.5, 2.4, 2),
                c(4.6, len - 12.5, 2.4, 2),
                c(-2.6, len - 12.5, 2.4, 2),
            ]),
            rounded(&[
                low(-1.00, 0.72, 2.0, 2),
                low(-0.20, 0.38, 4.0, 1),
                low(0.30, 0.36, 3.0, 2),
                low(0.70, 0.22, 3.0, 2),
                low(0.52, 0.70, 4.0, 2),
                low(-0.18, 0.86, 12.0, 1),
            ]),
        ]
    };
    let slot = if kit.carbon_cranks { "carbon" } else { "alloy" };
    plate(
        p.slot(slot),
        Place::side(Vec3::X * r.x),
        &rounded(&o),
        &holes,
        OUTER,
        [Face::Sharp; 2],
    );
    // The inner one, no windows.
    plate(
        p.slot("component"),
        Place::side(Vec3::X * r.x),
        &rounded(&[
            c(-10.0, 3.0, 8.0, 1),
            c(-8.0, -10.5, 8.0, 2),
            c(8.0, -10.5, 8.0, 2),
            c(9.5, 4.0, 8.0, 1),
            c(5.5, 0.5 * len, 30.0, 1),
            low(0.42, 0.10, 6.0, 1),
            low(0.34, 0.50, 6.0, 2),
            low(-0.44, 0.50, 6.0, 2),
            low(-0.42, 0.0, 6.0, 1),
            c(-6.0, 0.5 * len, 30.0, 1),
        ]),
        &[],
        INNER,
        [Face::Sharp; 2],
    );
    plate(
        p.slot(slot),
        Place::side(Vec3::X * r.x),
        &tab(r),
        &[],
        [-0.0060, OUTER[0]],
        [Face::Sharp, Face::None],
    );
}

/// The cage's tab: bent in from the heel's edge, across behind the chain.
fn tab(r: &Derailleur) -> [Vec2; 4] {
    let along = (r.lower - r.guide).normalize();
    let ahead = along.perp();
    let w = pitch_radius(r.teeth[1]);
    let q = |u: f32, v: f32| r.lower + (ahead * u + along * v) * w;
    let thick = ahead * 0.0013;
    let (a, b) = (q(-1.40, 0.56), q(-1.27, 0.84));
    [a, a + thick, b + thick, b]
}

/// Pulley `i` of the cage about `c`: teeth between the chain's rollers
/// where it runs round, a bearing cover on both sides.
fn pulley(p: &mut Parts, r: &Derailleur, i: usize, c: Vec2, way: &Chain) {
    let k = way
        .sprockets
        .iter()
        .position(|s| s.c == c)
        .expect("a pulley");
    let pitch = way.sprockets[k].r;
    let from = way
        .pins()
        .iter()
        .map(|q| side(*q) - c)
        .find(|q| (q.length() - pitch).abs() < 2e-4)
        .map_or(0.0, |q| q.y.atan2_st(q.x));
    plate(
        p.slot("component"),
        Place::side(Vec3::X * r.x),
        &teeth(c, r.teeth[i], from, [0.0012, 0.0036], true),
        &[],
        [-0.0011, 0.0011],
        [Face::Sharp; 2],
    );
    p.slot("metal").tube(
        at(c, r.x - 0.0047),
        at(c, r.x + 0.0044),
        0.0082,
        0.0082,
        8,
        false,
    );
}

/// What moves it: the cable's housing out of the chain stay in one round
/// bow over the axle and down into the adjuster, the bare cable from there
/// to its clamp under the outer link; or the electronic one's thin wire in
/// the same bow. `end`: where it ends on the knuckle, and that part's foot.
fn line(p: &mut Parts, kit: &Kit, f: &Frame, shape: &FrameShape, r: &Derailleur, end: [Vec3; 2]) {
    let hub = side(f.rear_hub);
    let stay = shape.chain_stays()[1];
    let on = |far: f32, x: f32| {
        let (c, _, _, s) = stay.frame(share_at(stay, f.rear_hub, far));
        c + Vec3::X * (s.a + x) + Vec3::Y * 0.001
    };
    let from = on(0.040, 0.0004);
    let inside = on(0.050, -0.0075);
    let up = (end[0] - end[1]).normalize();
    let bow = |x: f32, y: f32, z: f32| at(hub + mm(x, y), z * 1e-3);
    let back = (side(end[0]) - hub).x * 1e3;
    let radius = if kit.electronic { 0.0014 } else { 0.0022 };
    housing(
        p.slot("component"),
        &[
            inside,
            from,
            from + at(mm(-12.0, 8.0), 0.0050),
            bow(13.0, 19.5, 82.0),
            bow(-6.0, 30.0, 85.0),
            bow(0.55 * back, 30.0, 86.0),
            bow(0.90 * back, 17.0, 85.0),
            bow(1.01 * back, 2.0, 83.0),
            end[0] + up * 0.007,
            end[0] - up * 0.0005,
        ],
        radius,
        16,
    );
    // The grommet where it leaves the stay.
    let out = (from - inside).normalize();
    lathe(
        p.slot("component"),
        from - out * 0.0030,
        out,
        &[(0.0, 0.0040), (0.0050, 0.0036), (0.0050, radius)],
        6,
    );
    if kit.electronic {
        return;
    }
    // The clamp under the outer link, the cable to it and its end beyond.
    let [outer, _] = links(r);
    let link = (outer[1] - outer[0]).normalize();
    let c = outer[0].lerp(outer[1], 0.40) - Vec3::Y * 0.0056 - Vec3::X * 0.001;
    lathe(
        p.slot("metal"),
        c,
        Vec3::NEG_Y,
        &[
            (0.0, 0.0044),
            (0.0014, 0.0044),
            (0.0040, 0.0032),
            (0.0040, 0.0),
        ],
        6,
    );
    let at_clamp = c - Vec3::Y * 0.0008 - Vec3::X * 0.0036;
    let foot = at(r.rear + mm(2.0, -8.5), 0.0790);
    p.slot("metal").sweep(
        &[
            foot,
            at_clamp - link * 0.004,
            at_clamp + link * 0.004,
            at_clamp + link * 0.0130 - Vec3::Y * 0.0045,
        ],
        &[0.0007; 4],
        3,
        false,
    );
}

// --- The group level ----------------------------------------------------------

/// A flat body between two outlines: `o` its points in the side view,
/// turning left, each with the heights of its back and its front. With its
/// `back` face or without it where other parts cover it; the side from its
/// last point to its first one is open, inside another part.
fn sheared(s: &mut Shape, o: &[(Vec2, f32, f32)], back: bool) {
    let n = o.len() as u32;
    let mut pos: Vec<Vec3> = o.iter().map(|q| at(q.0, q.1)).collect();
    pos.extend(o.iter().map(|q| at(q.0, q.2)));
    let mut tris = Vec::new();
    for i in 0..n - 1 {
        let j = i + 1;
        tris.push([i, j, n + j]);
        tris.push([i, n + j, n + i]);
    }
    let pts: Vec<Vec2> = o.iter().map(|q| q.0).collect();
    let flat = crate::livery::fill_leaning(&[pts], 0.0);
    let index = |v: u32| {
        let q = flat.pts[v as usize];
        o.iter()
            .position(|k| k.0 == q)
            .expect("a corner of the outline") as u32
    };
    for t in &flat.tris {
        let t = t.map(index);
        tris.push([n + t[0], n + t[1], n + t[2]]);
        if back {
            tris.push([t[0], t[2], t[1]]);
        }
    }
    s.add_flat(&pos, &tris);
}

/// The derailleur of a bike in a group: the Z – knuckle, parallelogram and
/// cage – of plain solids, and the cable's bow.
pub(super) fn group(p: &mut Parts, kit: &Kit, f: &Frame, r: &Derailleur) {
    let hub = side(f.rear_hub);
    let (z0, z1) = (HANGER_X[0], 0.0870);
    let (f0, f1) = (r.x + LINKS_FRONT[1], r.x + 0.0270);
    // From the hanger's bolt back to the rear knuckle and forward again to
    // the front one. Its back is against the cassette; the open side is the
    // one at the hanger.
    let back = if kit.electronic { 6.0 } else { 0.0 };
    sheared(
        p.slot("component"),
        &[
            (r.bolt + mm(9.0, 6.0), z0, z1),
            (r.rear + mm(-7.0 - back, 21.0), z0, z1),
            (r.rear + mm(-9.0 - back, -9.0), z0, z1),
            (r.knuckle + mm(-2.0, -12.0), f0, f1),
            (r.knuckle + mm(11.0, 6.0), f0, f1),
            (r.rear + mm(9.0, 7.0), z0, z1),
            (r.bolt + mm(7.0, -9.0), z0, z1),
        ],
        false,
    );
    // The bright face of the parallelogram's outer link.
    let on = |q: Vec2, x: f32| at(q, x + 0.0025);
    p.slot("metal").add_flat(
        &[
            on(r.rear + mm(5.0, -3.0), z1),
            on(r.knuckle + mm(-2.0, -4.5), f1),
            on(r.knuckle + mm(-0.5, -1.0), f1),
            on(r.rear + mm(5.5, 1.0), z1),
        ],
        &[[0, 1, 2], [0, 2, 3]],
    );
    // The waisted cage with its heel; its open side is in the knuckle.
    let along = (r.lower - r.guide).normalize();
    let ahead = along.perp();
    let w = pitch_radius(r.teeth[1]);
    let low = |u: f32, v: f32| r.lower + (ahead * u + along * v) * w;
    let (c0, c1) = (r.x + INNER[0], r.x + OUTER[1]);
    let waist = r.guide.lerp(r.lower, 0.45);
    let cage = [
        r.guide - ahead * 0.0105,
        waist - ahead * 0.0072,
        low(-1.20, 0.30),
        low(-0.95, 0.98),
        low(0.80, 0.60),
        waist + ahead * 0.0082,
        r.guide + ahead * 0.0120,
    ]
    .map(|q| (q, c0, c1));
    // (As grey as the close one's anodised plate.)
    p.pen(Finish::Chain);
    sheared(p.slot("metal"), &cage, true);
    p.pen(Finish::Housing);
    let top = r.rear + mm(-10.0 - back, 15.0);
    let bow = |x: f32, y: f32, z: f32| at(hub + mm(x, y), z * 1e-3);
    p.slot("component").sweep(
        &[
            bow(32.0, 0.0, 70.0),
            bow(-6.0, 27.0, 84.0),
            bow((top - hub).x * 850.0, 24.0, 85.0),
            at(top, 0.0820),
        ],
        &[if kit.electronic { 0.0016 } else { 0.0024 }; 4],
        3,
        false,
    );
    p.pen(Finish::Own);
}

#[cfg(test)]
mod tests {
    use super::super::drivetrain::{chain, tests::eight};
    use super::super::wheel::{self, Measures, cog_x, cogs};
    use super::super::{VARIANTS, configure, design, frame};
    use super::*;
    use crate::pose::RiderRig;
    use crate::rider;

    struct Bike {
        name: String,
        d: Design,
        kit: Kit,
        f: Frame,
        shape: FrameShape,
    }

    /// The eight bikes with every groupset that fits them.
    fn bikes() -> Vec<Bike> {
        let rig = RiderRig::from_model(&rider::build(rider::Detail::High)).unwrap();
        let mut out = Vec::new();
        for (name, profile, own) in eight() {
            let mut fits: Vec<Option<&str>> = vec![None];
            fits.extend(
                VARIANTS
                    .iter()
                    .filter(|v| v.fits.contains(&profile.bike()) && v.slot == "groupset")
                    .map(|v| Some(v.id)),
            );
            for fit in fits {
                let mut v = own.clone();
                v.extend(fit);
                let (d, kit) = configure(profile, &v);
                let f = Frame::new(&design(profile), &rig);
                let shape = FrameShape::new(frame::lines(profile, kit.newkit_frame), &d, &f);
                out.push(Bike {
                    name: format!("{name} {}", fit.unwrap_or("stock")),
                    d,
                    kit,
                    f,
                    shape,
                });
            }
        }
        out
    }

    /// The bikes with a derailleur, and theirs from the hub (mm).
    fn geared() -> Vec<(Bike, Derailleur)> {
        let v: Vec<_> = bikes()
            .into_iter()
            .filter_map(|b| derailleur(&b.d, &b.f).map(|r| (b, r)))
            .collect();
        assert!(v.len() > 12, "{}", v.len());
        v
    }

    fn built(b: &Bike, r: &Derailleur) -> Parts {
        let mut p = Parts::new();
        rear(&mut p, &b.kit, &b.f, &b.shape, r, &chain(&b.d, &b.f));
        p
    }

    /// The Z of a real one, seen from the drive side: from the bolt back to
    /// the rear pins, forward and a little down to the front ones, down the
    /// cage, which leans forward; the upper pulley in front of the axle, its
    /// teeth close under the cog's without touching them. A long cage where
    /// one chainring leaves the slack to it; the folding bike has none.
    #[test]
    fn the_derailleur_is_a_z() {
        for b in bikes().iter().filter(|b| b.d.folding) {
            assert!(derailleur(&b.d, &b.f).is_none(), "{}", b.name);
        }
        for (b, r) in geared() {
            let name = &b.name;
            let hub = side(b.f.rear_hub);
            let q = |v: Vec2| (v - hub) * 1e3;
            assert!((-14.0..=-11.0).contains(&q(r.bolt).x), "{name}");
            assert!(r.rear.x < r.bolt.x - 0.020, "{name}: no rear knuckle");
            assert!(r.front.x > r.rear.x + 0.030, "{name}: a short link");
            let fall = (r.rear.y - r.front.y)
                .atan2_st(r.front.x - r.rear.x)
                .to_degrees();
            println!(
                "{name}: links fall {fall:.0} degrees, upper pulley at {:.1}, lower at {:.1}",
                q(r.guide),
                q(r.lower)
            );
            assert!((10.0..=30.0).contains(&fall), "{name}: slopes {fall}");
            assert!((8.0..=18.0).contains(&q(r.guide).x), "{name}");
            let (_, cog) = chain_cog(&b.d);
            let gap = r.guide.distance(hub) - (cog + 0.0030) - (pitch_radius(r.teeth[0]) + 0.0012);
            assert!((0.005..=0.014).contains(&gap), "{name}: {gap}");
            let cage = r.lower - r.guide;
            let lean = cage.x.atan2_st(-cage.y).to_degrees();
            assert!((6.0..=25.0).contains(&lean), "{name}: leans {lean}");
            let long = if b.d.suspension {
                0.098
            } else if b.d.rings.1.is_none() {
                0.088
            } else {
                0.056
            };
            assert!((cage.length() - long).abs() < 1e-4, "{name}");
            assert_eq!(r.clutch, b.d.rings.1.is_none(), "{name}");
        }
    }

    /// The chain's S: over the front of the upper pulley, round the rear
    /// and the bottom of the lower one, and never through the cage's tab.
    #[test]
    fn the_chain_runs_an_s_through_the_cage() {
        for (b, r) in geared() {
            let way = chain(&b.d, &b.f);
            let pins = way.pins();
            for (c, teeth, least, front) in [
                (r.guide, r.teeth[0], 60.0, true),
                (r.lower, r.teeth[1], 90.0, false),
            ] {
                let pitch = pitch_radius(teeth);
                let on: Vec<Vec2> = pins
                    .iter()
                    .map(|p| side(*p) - c)
                    .filter(|q| (q.length() - pitch).abs() < 2e-5)
                    .collect();
                assert!(on.len() >= 2, "{}: {} pins", b.name, on.len());
                let wrap = way.wrap(c).to_degrees();
                assert!(wrap >= least, "{}: wraps {wrap}", b.name);
                let mean: Vec2 = on.iter().sum::<Vec2>() / on.len() as f32;
                if front {
                    assert!(mean.x > 0.0, "{}: behind the upper pulley", b.name);
                } else {
                    assert!(mean.x < 0.0 && mean.y < 0.0, "{}: {mean}", b.name);
                }
                // The tab behind it leaves the chain's plates (4.1 mm about
                // their pins) their room.
                for t in tab(&r) {
                    let d = t.distance(c) - pitch;
                    assert!(d > 0.0056, "{}: the tab {d} from the chain", b.name);
                }
            }
        }
    }

    /// Nothing of it stands in the spokes, the cogs, the frame, the rim or
    /// the ground, and it stands no further out than a real one.
    #[test]
    fn the_derailleur_keeps_clear() {
        for (b, r) in geared() {
            let name = &b.name;
            let hub = b.f.rear_hub;
            let m = Measures::new(&b.d);
            let flange = wheel::flanges(true)[1] + 0.0022;
            let holes = wheel::flange_holes_r(&b.d, true);
            let list = cogs(&b.d);
            let (mut spoke, mut cog, mut low, mut out) = (f32::MAX, f32::MAX, f32::MAX, f32::MIN);
            let mut frame = f32::MAX;
            for (_, s) in built(&b, &r).shapes() {
                for v in &s.positions {
                    let q = *v - hub;
                    let far = q.with_x(0.0).length();
                    // The hanger and the housing's start are in the frame.
                    if far > 0.0145 && !(q.z < -0.012 && q.y > -0.030) {
                        frame = frame.min(b.shape.frame.distance(*v));
                    }
                    if far > holes && far < m.rim_nose {
                        let t = (far - holes) / (m.rim_nose - holes);
                        spoke = spoke.min(q.x - flange * (1.0 - t));
                    }
                    assert!(q.x > 0.035, "{name}: {q}");
                    for (i, t) in list.iter().enumerate() {
                        let x = cog_x(i, list.len());
                        if (q.x - x).abs() < 0.0022 {
                            cog = cog.min(far - pitch_radius(*t) - 0.0030);
                        }
                    }
                    if q.y < 0.0 {
                        assert!(far < m.rim_nose - 0.01, "{name}: at the rim {q}");
                    }
                    low = low.min(v.y);
                    out = out.max(q.x);
                }
            }
            println!(
                "{name}: {:.1} mm from the spokes, {:.1} from the cogs, {:.1} from the frame, {:.0} over the ground, {:.1} out",
                spoke * 1e3,
                cog * 1e3,
                frame * 1e3,
                low * 1e3,
                out * 1e3
            );
            assert!(spoke > 0.015, "{name}: {spoke} from the spokes");
            assert!(cog > 0.0015, "{name}: {cog} from a cog");
            assert!(frame > 0.002, "{name}: {frame} from the frame");
            assert!(low > 0.100, "{name}: {low} over the ground");
            assert!(out < HANGER_X[1] + 0.020, "{name}: {out}");
        }
    }

    /// Its parts hang together: the links' ends in the knuckles, the
    /// adjuster on its arm, the housing's end in the adjuster, the pulleys
    /// between the plates; and there is air between the two links.
    #[test]
    fn the_derailleur_hangs_together() {
        for (b, r) in geared() {
            let name = &b.name;
            let mut black = Parts::new();
            let end = knuckle(&mut black, &b.kit, &r);
            let near = |p: &Parts, slot: &str, q: Vec3| {
                p.shapes()
                    .filter(|(s, _)| *s == slot)
                    .flat_map(|(_, s)| s.tris().collect::<Vec<_>>())
                    .map(|t| to_triangle(q, t))
                    .fold(f32::MAX, f32::min)
            };
            assert!(near(&black, "component", end[1]) < 0.0052, "{name}");
            let [outer, inner] = links(&r);
            for l in [outer, inner] {
                let d = near(&black, "component", l[0]);
                assert!(d < 0.008, "{name}: a link {d} from the rear knuckle");
            }
            // The air between them along their middle half, from the outer
            // one's inside to the inner one's outside.
            for t in [0.25f32, 0.5, 0.75] {
                let air = (outer[0].lerp(outer[1], t) - inner[0].lerp(inner[1], t)).x - 0.0054;
                assert!(air > 0.005, "{name}: {air} between the links");
            }
            let front = outer[1].distance(at(r.knuckle, outer[1].x));
            assert!(front < 0.0260, "{name}: {front} to the front knuckle");
        }
    }

    fn to_triangle(p: Vec3, [a, b, c]: [Vec3; 3]) -> f32 {
        let n = (b - a).cross(c - a);
        if n.length() < 1e-12 {
            return p.distance(a);
        }
        let n = n.normalize();
        let q = p - n * n.dot(p - a);
        let inside = [(a, b), (b, c), (c, a)]
            .iter()
            .all(|(u, v)| (*v - *u).cross(q - *u).dot(n) >= 0.0);
        if inside {
            return p.distance(q);
        }
        [(a, b), (b, c), (c, a)]
            .iter()
            .map(|(u, v)| {
                let e = *v - *u;
                let t = ((p - *u).dot(e) / e.length_squared().max(1e-12)).clamp(0.0, 1.0);
                p.distance(*u + e * t)
            })
            .fold(f32::MAX, f32::min)
    }

    /// Three tones, and a share of the drivetrain's triangles; the group
    /// level's Z is a few plain solids.
    #[test]
    fn the_derailleur_keeps_its_share() {
        for (b, r) in geared() {
            let p = built(&b, &r);
            let slots: Vec<String> = p
                .shapes()
                .map(|(s, m)| format!("{s} {}", m.triangles()))
                .collect();
            let piece = |b: &dyn Fn(&mut Parts)| {
                let mut p = Parts::new();
                b(&mut p);
                p.triangles()
            };
            println!(
                "  knuckle {}, links {}, front {}, cage {}",
                piece(&|p| {
                    knuckle(p, &b.kit, &r);
                }),
                piece(&|p| parallelogram(p, &b.kit, &r)),
                piece(&|p| front_knuckle(p, &r)),
                piece(&|p| cage(p, &b.kit, &r)),
            );
            let mut g = Parts::new();
            group(&mut g, &b.kit, &b.f, &r);
            println!(
                "{}: {} ({}), group {}",
                b.name,
                p.triangles(),
                slots.join(", "),
                g.triangles()
            );
            for s in ["component", "alloy", "metal"] {
                assert!(p.shapes().any(|(n, m)| n == s && m.triangles() > 0));
            }
            assert!(p.triangles() <= 1_800, "{}: {}", b.name, p.triangles());
            assert!(g.triangles() <= 60, "{}: {}", b.name, g.triangles());
        }
    }
}
