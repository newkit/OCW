//! The small parts at the close level (spec 14 Phase 15, 15T *Cockpit,
//! saddle and small parts*): pedals, bottles in their cages, the rear lamp,
//! the bar bag, the folding bike's mudguards, rack and lamps.

use std::f32::consts::PI;

use glam::{Quat, Vec2, Vec3};

use super::cockpit::{strap, turned};
use super::drivetrain::{cast, screw};
use super::frame::{FrameShape, lathe};
use super::plate::{Face, Place, plate, rounded};
use super::surface::{Body, End, Net, Sweep, Tube, grid, oval, round, sec};
use super::{Design, Frame, Kit, Lamps, Pedals};
use crate::finish::Finish;
use crate::mesh::{Parts, Shape};

// --- Pedals ------------------------------------------------------------------

/// A pedal's plan (right, ahead) mirrored for the left side, still turning
/// left.
fn plan(side: f32, corners: &[(f32, f32, f32, usize)]) -> Vec<Vec2> {
    let mut v: Vec<(Vec2, f32, usize)> = corners
        .iter()
        .map(|(x, y, r, n)| (Vec2::new(side * x, *y), *r, *n))
        .collect();
    if side < 0.0 {
        v.reverse();
    }
    rounded(&v)
}

/// The pedal on spindle `c` of side `side`: its body stands clear of the
/// crank, its tread where the shoe's sole is.
pub(super) fn pedal(p: &mut Parts, d: &Design, kit: &Kit, c: Vec3, side: f32) {
    // The spindle: a collar with flats at the crank, slimmer to the body.
    turned(
        p.slot("metal"),
        c - Vec3::X * side * 0.0400,
        Vec3::X * side,
        &[
            &[(0.0, 0.0065), (0.0050, 0.0065)],
            &[(0.0050, 0.0062), (0.0050, 0.0088)],
            &[(0.0050, 0.0088), (0.0110, 0.0088)],
            &[(0.0110, 0.0088), (0.0135, 0.0060), (0.0200, 0.0058)],
        ],
        8,
    );
    let deck = |at: Vec3| Place {
        at,
        right: Vec3::X,
        up: Vec3::NEG_Z,
    };
    match kit.pedals {
        Pedals::Stock if d.folding => flat(p, "grip", c, side, [0.0115, 0.0420, 0.0440]),
        Pedals::Stock if d.knobs > 0.0 => flat(p, "component", c, side, [0.0075, 0.0385, 0.0460]),
        Pedals::Stock | Pedals::RoadCarbon => {
            let slot = if kit.pedals == Pedals::RoadCarbon {
                "carbon"
            } else {
                "component"
            };
            // A road pedal: a broad platform with a nose, its window open
            // under the cleat, the spring's block behind.
            let at = c + Vec3::X * side * 0.0060;
            let outline = plan(
                side,
                &[
                    (-0.0290, -0.0230, 0.0070, 2),
                    (0.0310, -0.0230, 0.0070, 2),
                    (0.0325, -0.0020, 0.0080, 1),
                    (0.0260, 0.0170, 0.0100, 1),
                    (0.0150, 0.0440, 0.0070, 3),
                    (-0.0150, 0.0440, 0.0070, 3),
                    (-0.0250, 0.0170, 0.0100, 1),
                    (-0.0300, -0.0020, 0.0080, 1),
                ],
            );
            let window = plan(
                side,
                &[
                    (-0.0095, 0.0160, 0.0050, 2),
                    (0.0095, 0.0160, 0.0050, 2),
                    (0.0075, 0.0330, 0.0050, 2),
                    (-0.0075, 0.0330, 0.0050, 2),
                ],
            );
            plate(
                p.slot(slot),
                deck(at),
                &outline,
                &[window],
                [-0.0105, -0.0015],
                [Face::Bevel(0.0030), Face::Sharp],
            );
            // The spindle's housing across it, its cap outside.
            turned(
                p.slot(slot),
                c + Vec3::new(-side * 0.0215, -0.0045, 0.0),
                Vec3::X * side,
                &[
                    &[(0.0, 0.0), (0.0, 0.0082)],
                    &[(0.0, 0.0090), (0.0480, 0.0076)],
                    &[(0.0480, 0.0076), (0.0545, 0.0060), (0.0550, 0.0)],
                ],
                10,
            );
            // The clip behind and the hook in front.
            let bar =
                |p: &mut Parts, slot: &'static str, z: f32, half: f32, [w, h]: [f32; 2], y: f32| {
                    cast(
                        p,
                        slot,
                        Sweep {
                            path: &[at + Vec3::new(-half, y, z), at + Vec3::new(half, y, z)],
                            front: Vec3::Y,
                            secs: &[(0.0, oval(w, h, 2.8))],
                            k: [0.0; 2],
                        },
                        6,
                        1,
                        0.0,
                    );
                };
            bar(p, slot, 0.0265, 0.0190, [7.5, 7.0], -0.0060);
            bar(p, "metal", 0.0205, 0.0165, [3.4, 1.9], 0.0002);
            bar(p, "metal", -0.0385, 0.0100, [2.8, 1.6], -0.0002);
            screw(
                p.slot("metal"),
                at + Vec3::new(0.0, -0.0050, 0.0337),
                Vec3::Z,
                0.0026,
                0.0012,
            );
        }
        Pedals::Spd => {
            // Two-sided: the housing, a cleat's bed above and below with a
            // sprung hook behind each and a fixed one before it.
            let at = c + Vec3::X * side * 0.0040;
            turned(
                p.slot("metal"),
                c - Vec3::X * side * 0.0215,
                Vec3::X * side,
                &[
                    &[(0.0, 0.0), (0.0, 0.0098)],
                    &[(0.0, 0.0098), (0.0050, 0.0102)],
                    &[(0.0050, 0.0102), (0.0090, 0.0086), (0.0440, 0.0080)],
                    &[(0.0440, 0.0080), (0.0500, 0.0060), (0.0510, 0.0)],
                ],
                10,
            );
            for y in [-1.0f32, 1.0] {
                let q = |x: f32, h: f32, z: f32| at + Vec3::new(x, y * h, y * z);
                // The bed's two rails beside the cleat.
                for x in [-1.0f32, 1.0] {
                    cast(
                        p,
                        "metal",
                        Sweep {
                            path: &[
                                q(x * 0.0165, 0.0040, 0.0290),
                                q(x * 0.0185, 0.0088, 0.0100),
                                q(x * 0.0185, 0.0088, -0.0120),
                                q(x * 0.0130, 0.0060, -0.0310),
                            ],
                            front: Vec3::Y * y,
                            secs: &[(0.0, oval(3.2, 2.8, 3.0))],
                            k: [0.0; 2],
                        },
                        5,
                        5,
                        0.0,
                    );
                }
                // The hooks.
                for (z, half, w) in [(0.0280f32, 0.0170f32, 4.5f32), (-0.0300, 0.0125, 3.4)] {
                    cast(
                        p,
                        "metal",
                        Sweep {
                            path: &[q(-half, 0.0062, z), q(half, 0.0062, z)],
                            front: Vec3::Y * y,
                            secs: &[(0.0, oval(w, 4.4, 2.8))],
                            k: [0.0; 2],
                        },
                        6,
                        1,
                        0.0,
                    );
                }
                screw(
                    p.slot("metal"),
                    q(0.0, 0.0050, 0.0322),
                    Vec3::Z * y,
                    0.0024,
                    0.0010,
                );
            }
        }
    }
}

/// A flat pedal: a hollowed platform `[middle, half width, half length]`
/// (m, the middle from the spindle's end) with pins in its rim, the
/// housing across it.
fn flat(p: &mut Parts, slot: &'static str, c: Vec3, side: f32, [mid, w, l]: [f32; 3]) {
    let at = c + Vec3::X * side * mid;
    let place = Place {
        at,
        right: Vec3::X,
        up: Vec3::NEG_Z,
    };
    let outline = plan(
        side,
        &[
            (-w + 0.004, -l, 0.0090, 2),
            (w - 0.008, -l, 0.0120, 2),
            (w, -l * 0.35, 0.0200, 1),
            (w, l * 0.35, 0.0200, 1),
            (w - 0.008, l, 0.0120, 2),
            (-w + 0.004, l, 0.0090, 2),
            (-w, 0.0, 0.0100, 1),
        ],
    );
    let hole = |s: f32| {
        let (a, b) = (0.0125, l - 0.0095);
        let (x0, x1) = (-w + 0.0110, w - 0.0140);
        let mut v = vec![
            (x0, s * a, 0.004, 1),
            (x1, s * a, 0.004, 1),
            (x1 - 0.002, s * b, 0.005, 2),
            (x0 + 0.002, s * b, 0.005, 2),
        ];
        if s < 0.0 {
            v.reverse();
        }
        plan(side, &v)
    };
    plate(
        p.slot(slot),
        place,
        &outline,
        &[hole(1.0), hole(-1.0)],
        [-0.0145, -0.0010],
        [Face::Sharp, Face::Bevel(0.0014)],
    );
    turned(
        p.slot(slot),
        c + Vec3::new(side * (mid - w - 0.0010), -0.0070, 0.0),
        Vec3::X * side,
        &[
            &[(0.0, 0.0), (0.0, 0.0092)],
            &[(0.0, 0.0092), (2.0 * w - 0.004, 0.0084)],
            &[(2.0 * w - 0.004, 0.0084), (2.0 * w + 0.0010, 0.0060)],
            &[(2.0 * w + 0.0010, 0.0060), (2.0 * w + 0.0010, 0.0)],
        ],
        9,
    );
    // The pins stand in both faces.
    for (x, z) in [
        (-w + 0.0095, l - 0.0045),
        (0.0, l - 0.0045),
        (w - 0.0140, l - 0.0055),
        (w - 0.0140, -l + 0.0055),
        (0.0, -l + 0.0045),
        (-w + 0.0095, -l + 0.0045),
    ] {
        for (h, up) in [(-0.0012f32, 1.0f32), (-0.0143, -1.0)] {
            p.slot("metal").tube(
                at + Vec3::new(side * x, h, z),
                at + Vec3::new(side * x, h + up * 0.0030, z),
                0.0019,
                0.0015,
                3,
                true,
            );
        }
    }
}

// --- Bottles -----------------------------------------------------------------

/// A bottle's radius, and its cage's inner one (m).
pub(super) const BOTTLE_R: f32 = 0.0365;
const CAGE_R: f32 = 0.0378;

/// Where a bottle stands: its middle, the way up along it, away from its
/// tube.
#[derive(Debug, Clone, Copy)]
pub(super) struct Spot {
    pub at: Vec3,
    pub dir: Vec3,
    pub out: Vec3,
    /// How far the tube's surface is from the bottle's middle.
    pub tube: f32,
}

/// A bottle in its cage.
pub(super) fn bottle(p: &mut Parts, kit: &Kit, spot: &Spot) {
    let r = BOTTLE_R;
    let body = if kit.dark_bottles {
        crate::livery::BOTTLE_BLACK
    } else {
        "bottle"
    };
    turned(
        p.slot(body),
        spot.at,
        spot.dir,
        &[
            &[(-0.1000, 0.0), (-0.1000, 0.0305)],
            &[(-0.1000, 0.0305), (-0.0930, r)],
            &[(-0.0930, r), (0.0080, r)],
            &[
                (0.0080, r),
                (0.0165, r - 0.0042),
                (0.0305, r - 0.0042),
                (0.0390, r),
            ],
            &[(0.0390, r), (0.0590, r)],
            &[(0.0590, r), (0.0720, 0.0290)],
        ],
        16,
    );
    // The cap, screwed on, with its nozzle.
    turned(
        p.slot("component"),
        spot.at,
        spot.dir,
        &[
            &[(0.0695, 0.0318), (0.0815, 0.0312)],
            &[(0.0815, 0.0312), (0.0850, 0.0280), (0.0900, 0.0100)],
        ],
        14,
    );
    turned(
        p.slot("component"),
        spot.at,
        spot.dir,
        &[
            &[(0.0890, 0.0104), (0.0965, 0.0092), (0.1030, 0.0110)],
            &[(0.1030, 0.0110), (0.1045, 0.0)],
        ],
        8,
    );
    cage(p, kit, spot);
}

/// A bottle cage: the spine on the tube's bosses, two arms that reach round
/// the bottle and meet in front, the foot under it.
fn cage(p: &mut Parts, kit: &Kit, spot: &Spot) {
    let slot = if kit.carbon_cages {
        "carbon"
    } else {
        "component"
    };
    let across = spot.dir.cross(spot.out);
    // Up the bottle, round it (0: at the tube), away from its middle.
    let q = |h: f32, turn: f32, r: f32| {
        spot.at + spot.dir * h + (across * turn.sin() - spot.out * turn.cos()) * r
    };
    let r = CAGE_R + 0.0010;
    // The spine lies on the tube, its top end bent out to the bottle, its
    // foot under it.
    let back = spot.tube - 0.0036;
    let spine = Tube::new(Sweep {
        path: &[
            q(-0.1025, 0.0, 0.006),
            q(-0.1030, 0.0, 0.028),
            q(-0.0960, 0.0, r + 0.001),
            q(-0.0700, 0.0, r),
            q(-0.0520, 0.0, back),
            q(0.0300, 0.0, back),
            q(0.0420, 0.0, r - 0.0004),
        ],
        front: (spot.out + spot.dir).normalize(),
        secs: &[(0.0, round(1.0))],
        k: [0.0; 2],
    });
    strap(
        p.slot(slot),
        &spine,
        |t| [0.0080 + 0.0030 * (PI * t).sin(), 0.0018],
        11,
    );
    for h in [-0.034f32, 0.030 - 0.0005] {
        screw(
            p.slot("metal"),
            q(h, 0.0, back - 0.0020),
            spot.out,
            0.0034,
            0.0012,
        );
    }
    for side in [-1.0f32, 1.0] {
        let a = |h: f32, deg: f32| q(h, side * deg.to_radians(), r);
        // The arm: from the spine's foot round the bottle's side, up to
        // the lip in front.
        let arm = Tube::new(Sweep {
            path: &[
                a(-0.0720, 0.0),
                a(-0.0700, 24.0),
                a(-0.0620, 52.0),
                a(-0.0460, 84.0),
                a(-0.0200, 116.0),
                a(0.0060, 142.0),
                a(0.0190, 164.0),
                a(0.0210, 181.0),
            ],
            front: spot.dir,
            secs: &[(0.0, round(1.0))],
            k: [0.0; 2],
        });
        // (As broad as a finger, slimmer where the two meet.)
        strap(
            p.slot(slot),
            &arm,
            |t| [0.0015, 0.0062 - 0.0022 * t * t],
            10,
        );
    }
}

// --- Lamps and bags ----------------------------------------------------------

/// The rear lamp behind the seat post, strapped round it: the small one
/// every bike has or the light set's.
pub(super) fn rear_lamp(
    p: &mut Parts,
    kit: &Kit,
    f: &Frame,
    shape: &FrameShape,
    foot: Vec3,
    top: Vec3,
) {
    let l = shape.lines;
    let (share, w, h, deep) = match kit.lights {
        Lamps::Set => (0.45, 0.0155, 0.0290, 0.0200),
        Lamps::Basic => (0.62, 0.0120, 0.0190, 0.0150),
    };
    let on = foot.lerp(top, share);
    let back = -Vec3::new(0.0, f.seat_dir.z, -f.seat_dir.y);
    let place = |out: f32| Place {
        at: on + back * (l.post.r + out),
        // It looks to the rear (+Z).
        right: Vec3::X,
        up: back.cross(Vec3::X).normalize(),
    };
    let case = |w: f32, h: f32, r: f32| {
        rounded(&[
            (Vec2::new(-w, -h), r, 3),
            (Vec2::new(w, -h), r, 3),
            (Vec2::new(w, h), r, 3),
            (Vec2::new(-w, h), r, 3),
        ])
    };
    let behind = place(0.0);
    debug_assert!(behind.out().dot(back) > 0.99);
    plate(
        p.slot("component"),
        behind,
        &case(w, h, 0.45 * w),
        &[],
        [0.0008, deep],
        [Face::Sharp, Face::Bevel(0.0022)],
    );
    plate(
        p.slot("light_rear"),
        place(deep),
        &case(w - 0.0028, h - 0.0030, 0.36 * w),
        &[],
        [-0.0008, 0.0026],
        [Face::None, Face::Bevel(0.0016)],
    );
    // Its strap round the post.
    let half = |r: f32| r + 0.0014;
    let mut strap = Body::default();
    strap.add(Tube::bar(
        on - f.seat_dir * 0.0050,
        on + f.seat_dir * 0.0050,
        Vec3::new(0.0, f.seat_dir.z, -f.seat_dir.y),
        sec(
            half(l.post.a) * 1e3,
            half(l.post.f) * 1e3,
            half(l.post.r) * 1e3,
            l.post.nf,
            l.post.nr,
            l.post.w,
        ),
        0.0,
    ));
    Net::new(&strap, 0, grid(12, 1, 1.0), [End::Flat(0.0); 2]).emit(
        p,
        |_, _| "component",
        "component",
    );
}

/// The bag on the top tube behind the stem: soft, its zip along both
/// sides, straps round the tube. `half`: its half size; `strip`: the
/// catalogue's bag with a reflective strip.
pub(super) fn bag(p: &mut Parts, shape: &FrameShape, share: f32, half: Vec3, strip: bool) {
    let t = shape.top_tube();
    let (c, dir, y, s) = t.frame(share);
    let ahead = if dir.z < 0.0 { dir } else { -dir };
    let mid = c + y * (s.f + half.y - 0.0010);
    let body = Tube::new(Sweep {
        path: &[
            mid - ahead * half.z,
            mid - ahead * half.z * 0.35,
            mid + ahead * half.z * 0.35,
            mid + ahead * half.z,
        ],
        front: y,
        secs: &[
            (
                0.0,
                sec(
                    half.x * 620.0,
                    half.y * 420.0,
                    half.y * 990.0,
                    2.8,
                    5.0,
                    0.0,
                ),
            ),
            (
                0.30,
                sec(
                    half.x * 940.0,
                    half.y * 760.0,
                    half.y * 990.0,
                    2.8,
                    5.0,
                    0.05,
                ),
            ),
            (
                0.80,
                sec(
                    half.x * 1000.0,
                    half.y * 1000.0,
                    half.y * 990.0,
                    2.8,
                    5.0,
                    0.10,
                ),
            ),
            (
                1.0,
                sec(
                    half.x * 800.0,
                    half.y * 900.0,
                    half.y * 990.0,
                    3.0,
                    5.0,
                    0.10,
                ),
            ),
        ],
        k: [0.0; 2],
    });
    let mut b = Body::default();
    b.add(body.clone());
    p.pen(Finish::Cloth);
    Net::new(&b, 0, grid(14, 6, 1.0), [End::Flat(0.0060); 2]).emit(
        p,
        |_, _| "component",
        "component",
    );
    p.pen(Finish::Own);
    // The zip under its top edge.
    for phi in [0.20 * PI, 0.80 * PI] {
        let pts: Vec<Vec3> = (0..=5)
            .map(|i| body.point(0.05 + 0.90 * i as f32 / 5.0, phi))
            .collect();
        p.slot("metal").sweep(&pts, &[0.0011; 6], 4, false);
    }
    if strip {
        let pts: Vec<Vec3> = (0..=6)
            .map(|i| body.point(0.10 + 0.80 * i as f32 / 6.0, 0.5 * PI))
            .collect();
        let verts: Vec<Vec3> = pts
            .iter()
            .flat_map(|q| [-1.0f32, 1.0].map(|x| *q + Vec3::X * x * 0.0070 + y * 0.0018))
            .collect();
        let tris: Vec<[u32; 3]> = (0..6u32)
            .flat_map(|i| {
                let a = 2 * i;
                [[a, a + 1, a + 3], [a, a + 3, a + 2]]
            })
            .collect();
        p.slot("decal").add_smooth(&verts, &tris);
    }
    // Two straps round the tube.
    for at in [-0.55f32, 0.55] {
        let s0 = share + at * half.z / t.length * dir.dot(ahead);
        let (a, along, front, q) = t.frame(s0);
        let mut b = Body::default();
        b.add(Tube::bar(
            a - along * 0.0090,
            a + along * 0.0090,
            front,
            q.grown(0.0013),
            0.0,
        ));
        Net::new(&b, 0, grid(12, 1, 1.0), [End::Flat(0.0); 2]).emit(
            p,
            |_, _| "component",
            "component",
        );
    }
}

// --- The folding bike's extras -----------------------------------------------

/// A mudguard: an arched band over the wheel about `hub` at radius `r`
/// (its middle), from angle `a0` to `a1` (0: straight up, positive: to
/// the rear), rounded at both ends. Without `thick` it is a stripe of paint
/// that lies on one: its upper face only.
pub(super) fn mudguard(
    s: &mut Shape,
    hub: Vec3,
    r: f32,
    [a0, a1]: [f32; 2],
    half: f32,
    thick: f32,
) {
    const ACROSS: usize = 4;
    const ALONG: usize = 20;
    // How deep the mudguards' band is bent across, at its half width.
    let deep = 0.0075 * (half / 0.0300) * (half / 0.0300);
    // Lower at its edges than in its middle.
    let point = |i: usize, j: usize, over: f32| {
        let u = 2.0 * j as f32 / ACROSS as f32 - 1.0;
        let v = i as f32 / ALONG as f32;
        let end = (v.min(1.0 - v) * (a1 - a0) * r / 0.022).clamp(0.0, 1.0);
        let w = half * (0.45 + 0.55 * (1.0 - (1.0 - end) * (1.0 - end)).sqrt());
        let a = a0 + (a1 - a0) * v;
        let rr = r + over - deep * u * u;
        hub + Vec3::new(u * w, a.cos() * rr, a.sin() * rr)
    };
    let index = |i: usize, j: usize| (i * (ACROSS + 1) + j) as u32;
    for (over, up) in [(thick, true), (-thick, false)] {
        let verts: Vec<Vec3> = (0..=ALONG)
            .flat_map(|i| (0..=ACROSS).map(move |j| (i, j)))
            .map(|(i, j)| point(i, j, over))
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
                // Along runs to the rear (+z), across to the right (+x).
                for t in [[a, d, c], [a, c, b]] {
                    tris.push(if up { t } else { [t[0], t[2], t[1]] });
                }
            }
        }
        s.add_smooth(&verts, &tris);
        if thick == 0.0 {
            return;
        }
    }
    let mut edge: Vec<(usize, usize)> = (0..ACROSS).map(|j| (0, j)).collect();
    edge.extend((0..ALONG).map(|i| (i, ACROSS)));
    edge.extend((1..=ACROSS).rev().map(|j| (ALONG, j)));
    edge.extend((1..=ALONG).rev().map(|i| (i, 0)));
    let n = edge.len() as u32;
    let verts: Vec<Vec3> = edge
        .iter()
        .flat_map(|&(i, j)| [point(i, j, thick), point(i, j, -thick)])
        .collect();
    let tris: Vec<[u32; 3]> = (0..n)
        .flat_map(|k| {
            let (a, b) = (2 * k, 2 * ((k + 1) % n));
            [[a, b, a + 1], [b, b + 1, a + 1]]
        })
        .collect();
    s.add_smooth(&verts, &tris);
}

/// The folding bike's lamps: a bullet on the head tube, a reflector lamp
/// at the rack's end (`tail`).
pub(super) fn folding_lamps(p: &mut Parts, f: &Frame, tail: Vec3) {
    let at = f.head_top.lerp(f.head_bottom, 0.45) + f.rake_dir() * 0.050;
    let front = Vec3::NEG_Z;
    let back = at + Vec3::Z * 0.0240;
    turned(
        p.slot("chrome"),
        back,
        front,
        &[
            &[
                (0.0, 0.0),
                (0.0020, 0.0110),
                (0.0100, 0.0200),
                (0.0240, 0.0252),
                (0.0400, 0.0268),
            ],
            &[(0.0400, 0.0276), (0.0460, 0.0276)],
            &[(0.0460, 0.0276), (0.0465, 0.0238)],
            &[(0.0465, 0.0238), (0.0430, 0.0225)],
        ],
        26,
    );
    turned(
        p.slot("light_front"),
        back,
        front,
        &[&[(0.0430, 0.0228), (0.0465, 0.0170), (0.0485, 0.0)]],
        26,
    );
    // Its bracket on the head tube.
    cast(
        p,
        "chrome",
        Sweep {
            path: &[
                f.head_top.lerp(f.head_bottom, 0.45) + f.rake_dir() * 0.014,
                at + Vec3::new(0.0, -0.006, 0.012),
            ],
            front: Vec3::Y,
            secs: &[(0.0, oval(8.0, 6.0, 2.8)), (1.0, oval(6.0, 5.0, 2.8))],
            k: [0.0; 2],
        },
        10,
        2,
        0.0004,
    );
    // The rack's last bar and the tongue the rear lamp hangs on.
    let bar = tail + Vec3::new(0.0, 0.0350, -0.0120);
    p.slot("frame").tube(
        bar - Vec3::X * 0.070,
        bar + Vec3::X * 0.070,
        0.004,
        0.004,
        8,
        false,
    );
    p.slot("frame").cuboid(
        bar - Vec3::Y * 0.0180,
        Vec3::new(0.0110, 0.0180, 0.0024),
        Quat::IDENTITY,
    );
    let place = |z: f32| Place {
        at: tail + Vec3::Z * z,
        right: Vec3::X,
        up: Vec3::Y,
    };
    let case = |w: f32, h: f32, r: f32| {
        rounded(&[
            (Vec2::new(-w, -h), r, 4),
            (Vec2::new(w, -h), r, 4),
            (Vec2::new(w, h), r, 4),
            (Vec2::new(-w, h), r, 4),
        ])
    };
    plate(
        p.slot("component"),
        place(0.0),
        &case(0.0350, 0.0220, 0.0080),
        &[],
        [-0.0100, 0.0100],
        [Face::Bevel(0.0030), Face::Bevel(0.0015)],
    );
    plate(
        p.slot("light_rear"),
        place(0.0100),
        &case(0.0290, 0.0165, 0.0060),
        &[],
        [-0.0008, 0.0030],
        [Face::None, Face::Bevel(0.0018)],
    );
}

/// The bottle dynamo on the right fork blade, its roller at the tyre's
/// wall.
pub(super) fn dynamo(p: &mut Parts, f: &Frame, at: Vec3) {
    let up = -f.steer_dir;
    turned(
        p.slot("chrome"),
        at - up * 0.0300,
        up,
        &[
            &[(0.0, 0.0), (0.0, 0.0095)],
            &[(0.0, 0.0095), (0.0060, 0.0128), (0.0140, 0.0140)],
            &[(0.0140, 0.0140), (0.0520, 0.0150)],
            &[(0.0520, 0.0156), (0.0600, 0.0156)],
            &[(0.0600, 0.0156), (0.0680, 0.0110), (0.0720, 0.0060)],
        ],
        14,
    );
    lathe(
        p.slot("component"),
        at + up * 0.0410,
        up,
        &[
            (0.0, 0.0),
            (0.0, 0.0078),
            (0.0040, 0.0086),
            (0.0080, 0.0086),
            (0.0120, 0.0078),
            (0.0120, 0.0),
        ],
        10,
    );
    // Its bracket to the blade.
    cast(
        p,
        "metal",
        Sweep {
            path: &[at + up * 0.0060, at + up * 0.0060 - Vec3::X * 0.0420],
            front: up,
            secs: &[(0.0, oval(8.0, 2.0, 3.0)), (1.0, oval(9.0, 2.0, 3.0))],
            k: [0.0; 2],
        },
        8,
        2,
        0.0005,
    );
}

/// A bent rod of the rack: a round bar with closed ends.
pub(super) fn rod(s: &mut Shape, path: &[Vec3], r: f32, sides: u32, n: usize) {
    let line = Tube::new(Sweep {
        path,
        front: Vec3::new(0.31, 0.83, -0.47).normalize(),
        secs: &[(0.0, round(1.0))],
        k: [0.0; 2],
    });
    let pts: Vec<Vec3> = (0..=n).map(|i| line.frame(i as f32 / n as f32).0).collect();
    s.sweep(&pts, &vec![r; n + 1], sides, true);
}
