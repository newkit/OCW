//! The brakes at the close level (the realism plan's bikes, stage BK3;
//! spec 14 Phase 15, 15T *Drivetrain and brakes*): a disc brake's calliper
//! flat on the fork's blade and on the chain stay, its pads on both sides
//! of the rotor and its hose; a rim brake's arms round the tyre with their
//! pads beside the rim and its cable. The group level keeps its boxes at
//! the same places.
//!
//! All shapes are generic and our own: no maker's part is copied.

use glam::{Quat, Vec2, Vec3};

use super::drivetrain::{housing, screw};
use super::frame::{BRIDGE, FrameShape, lathe, share_at};
use super::plate::{Face, Place, plate, rounded};
use super::surface::Tube;
use super::wheel::{Measures, ROTOR_HALF, ROTOR_X, rotor_band};
use super::{Bars, Design, Frame, Kit};
use crate::mesh::Parts;

/// The air between a disc brake's pad and the rotor's face (m).
pub const PAD_GAP: f32 = 0.0005;
/// The air between a rim brake's pad and the rim (m).
pub const RIM_GAP: f32 = 0.0016;

/// Builds the bike's brakes (its own node: they stand still); `paint` is
/// the frame's slot.
pub(super) fn build(
    p: &mut Parts,
    d: &Design,
    kit: &Kit,
    f: &Frame,
    shape: &FrameShape,
    paint: &'static str,
) {
    if d.disc_brakes {
        disc_front(p, d, kit, f, shape);
        disc_rear(p, d, f, shape, paint);
    } else {
        rim(p, d, f, shape, false);
        rim(p, d, f, shape, true);
    }
}

/// How high a calliper is over its foot (m).
const HIGH: f32 = 0.0215;

/// How far along its tube a calliper's middle is from the hub: where the
/// rotor's edge passes under it.
fn middle(d: &Design, off: f32) -> f32 {
    let [outer, _] = rotor_band(d);
    let mid = off + 0.5 * HIGH;
    (outer * outer - mid * mid).max(0.0).sqrt() - 0.002
}

/// A flat-mount calliper: beside the tube that runs through or past `hub`
/// along `along`, on its side `to`, its foot `off` from the hub's line. Its
/// two halves stand on both sides of the rotor, the bridge between them
/// over the rotor's edge, the pads in it on the braking band. Returns where
/// the hose leaves it.
fn disc(p: &mut Parts, d: &Design, hub: Vec3, along: Vec3, to: Vec3, off: f32) -> Vec3 {
    let [outer, band] = rotor_band(d);
    const HALF: f32 = 0.0265;
    let mid = off + 0.5 * HIGH;
    let t = middle(d, off);
    // Seen from the drive side.
    let place = |x: f32| Place {
        at: hub.with_x(x),
        right: along * along.cross(to).x.signum(),
        up: to,
    };
    let k = along.cross(to).x.signum();
    let q = |a: f32, b: f32| Vec2::new(k * a, b);
    let body = |lo: f32, hi: f32| {
        rounded(&[
            (q(t - HALF, lo), 0.0025, 2),
            (q(t + HALF, lo), 0.0025, 2),
            (q(t + HALF - 0.004, hi), 0.0075, 4),
            (q(t - HALF + 0.007, hi), 0.0085, 4),
        ])
    };
    let (foot, top) = (off, off + HIGH);
    // The halves: the outer one on the tube, the inner one towards the
    // spokes.
    let inner = 0.0046;
    plate(
        p.slot("component"),
        place(ROTOR_X),
        &body(foot, top),
        &[],
        [-0.0140, -inner],
        [Face::Bevel(0.0022), Face::Sharp],
    );
    plate(
        p.slot("component"),
        place(ROTOR_X),
        &body(foot + 0.0015, top),
        &[],
        [inner, 0.0118],
        [Face::Sharp, Face::Bevel(0.0022)],
    );
    // The bridge: what of the body is outside the rotor.
    let clear = outer + 0.0022;
    let from = |b: f32| (clear * clear - b * b).max(0.0).sqrt();
    let end = t + HALF - 0.0035;
    let bridge = [
        q(from(foot + 0.001).min(end - 0.004), foot + 0.001),
        q(end, foot + 0.001),
        q(end - 0.0030, top - 0.0035),
        q(from(top - 0.0015), top - 0.0015),
    ];
    plate(
        p.slot("component"),
        place(ROTOR_X),
        &bridge,
        &[],
        [-inner - 0.0004, inner + 0.0004],
        [Face::None; 2],
    );
    // The pads on the band, their backing plates in the halves; a pin
    // across holds them.
    let r = 0.5 * (outer + band);
    let tp = (r * r - mid * mid).max(0.0).sqrt();
    let turn = Quat::from_mat3(&glam::Mat3::from_cols(along, to, along.cross(to)));
    for s in [-1.0f32, 1.0] {
        let (a, b) = (ROTOR_HALF + PAD_GAP, inner + 0.0004);
        p.slot("metal").cuboid(
            hub.with_x(ROTOR_X + s * 0.5 * (a + b)) + along * tp + to * mid,
            Vec3::new(0.0105, 0.0066, 0.5 * (b - a)),
            turn,
        );
    }
    // The bolts through the outer half, the bleed screw, the hose's bolt.
    for a in [t - 0.0165, t + 0.0165] {
        screw(
            p.slot("metal"),
            hub.with_x(ROTOR_X - 0.0140) + along * a + to * (foot + 0.0075),
            Vec3::NEG_X,
            0.0038,
            0.0015,
        );
    }
    let mouth = hub.with_x(ROTOR_X - 0.0085) + along * (t + HALF - 0.004) + to * (foot + 0.0110);
    lathe(
        p.slot("metal"),
        mouth,
        along,
        &[(0.0, 0.0038), (0.0070, 0.0036), (0.0070, 0.0)],
        8,
    );
    mouth + along * 0.008
}

/// The front calliper behind the left blade, its hose up along it.
fn disc_front(p: &mut Parts, d: &Design, kit: &Kit, f: &Frame, shape: &FrameShape) {
    let hub = f.front_hub;
    let r = 0.0145;
    if d.suspension {
        let along = -f.steer_dir;
        let to = -f.rake_dir();
        // On the mount behind the leg.
        let out = disc(p, d, hub, along, to, shape.lines.fork[2].r + 0.0060);
        let leg = |t: f32, back: f32| {
            hub - Vec3::X * (shape.lines.fork_x - 0.004) + along * t + to * back
        };
        let top = (f.head_bottom - hub).dot(along);
        // Up to the left lever.
        let rise = match d.bars {
            Bars::Flat { rise, .. } => rise,
            _ => 0.0,
        };
        let lever = f.bar_clamp + super::cockpit::reservoir_end(rise, -1.0);
        hose(
            p,
            &[
                out,
                out + along * 0.030 + to * 0.004,
                leg(0.20, r + 0.013),
                leg(0.33, r + 0.012),
                leg(top - 0.13, r + 0.018),
                leg(top - 0.02, r + 0.020) - Vec3::X * 0.004,
                f.head_bottom - f.steer_dir * 0.050 - Vec3::X * 0.050 + f.rake_dir() * 0.030,
                f.bar_clamp + Vec3::new(-0.066, -0.040, -0.040),
                lever + Vec3::new(0.034, -0.004, -0.010),
                lever,
            ],
        );
        for t in [0.215, 0.315] {
            clip(p, leg(t, r + 0.0125), along);
        }
        return;
    }
    let blade = shape.blades();
    let (p0, _, y0, s0) = blade.frame(0.085);
    let (p1, _, _, s1) = blade.frame(0.155);
    let along = (p1 - p0).with_x(0.0).normalize();
    let to = -y0;
    let to = (to - along * to.dot(along)).with_x(0.0).normalize();
    let off = 0.5 * ((p0 - hub).dot(to) + s0.r + (p1 - hub).dot(to) + s1.r) + 0.0012;
    let out = disc(p, d, hub, along, to, off);
    let on = |s: f32, over: f32| {
        let (c, _, y, sec) = blade.frame(s);
        c - y * (sec.r + over)
    };
    if kit.livery {
        // Into the blade above the calliper.
        hose(
            p,
            &[
                out,
                out + along * 0.016 + to * 0.001,
                on(0.235, 0.0030),
                on(0.262, -0.0040),
            ],
        );
        return;
    }
    hose(
        p,
        &[
            out,
            out + along * 0.016 + to * 0.001,
            on(0.235, 0.0026),
            on(0.30, 0.0024),
            on(0.36, 0.0024),
            on(0.41, 0.0022),
            on(0.445, -0.0060),
        ],
    );
    for s in [0.27, 0.35] {
        let (_, t, ..) = blade.frame(s);
        clip(p, on(s, 0.0022), t);
    }
}

/// The rear calliper on the left chain stay, inside the rear triangle.
fn disc_rear(p: &mut Parts, d: &Design, f: &Frame, shape: &FrameShape, paint: &'static str) {
    let hub = f.rear_hub;
    let stay = shape.chain_stays()[0];
    let (p0, _, y0, s0) = stay.frame(0.78);
    let (p1, _, _, s1) = stay.frame(0.90);
    let along = (p0 - p1).with_x(0.0).normalize();
    let to = (y0 - along * y0.dot(along)).with_x(0.0).normalize();
    let off = 0.5 * ((p0 - hub).dot(to) + s0.f + (p1 - hub).dot(to) + s1.f) + 0.0040;
    let out = disc(p, d, hub, along, to, off);
    // It stands on two lugs of the stay, in the frame's paint.
    let k = along.cross(to).x.signum();
    let mid = middle(d, off);
    for a in [mid - 0.0165, mid + 0.0165] {
        let q = |t: f32, b: f32| Vec2::new(k * (a + t), off + b);
        // From the stay's middle, which runs outwards here, to under the
        // calliper.
        let (t0, t1) = ((p0 - hub).dot(along), (p1 - hub).dot(along));
        let from = p0.x + (p1.x - p0.x) * (a - t0) / (t1 - t0) - ROTOR_X;
        plate(
            p.slot(paint),
            Place {
                at: hub.with_x(ROTOR_X),
                right: along * k,
                up: to,
            },
            &[
                q(-0.0095, -0.0085),
                q(0.0095, -0.0085),
                q(0.0072, 0.0003),
                q(-0.0072, 0.0003),
            ],
            &[],
            [from.min(-0.0132), -0.0050],
            [Face::Sharp, Face::Sharp],
        );
    }
    let on = |s: f32, over: f32| {
        let (c, _, y, sec) = stay.frame(s);
        c + y * (sec.f + over)
    };
    hose(
        p,
        &[
            out,
            out + along * 0.016 - to * 0.002,
            on(0.58, 0.0028),
            on(0.46, 0.0024),
            on(0.34, 0.0022),
            on(0.27, -0.0060),
        ],
    );
    let (_, t, ..) = stay.frame(0.46);
    clip(p, on(0.46, 0.0022), t);
}

fn hose(p: &mut Parts, path: &[Vec3]) {
    housing(p.slot("component"), path, 0.0023, 2 * path.len());
}

/// A clip round a hose at `c` along `t`.
fn clip(p: &mut Parts, c: Vec3, t: Vec3) {
    lathe(
        p.slot("component"),
        c - t * 0.0035,
        t,
        &[
            (0.0, 0.0020),
            (0.0, 0.0036),
            (0.0070, 0.0036),
            (0.0070, 0.0020),
        ],
        6,
    );
}

/// Where a rim brake stands and how it is made (its plane's origin is over
/// the tyre at the bolt's height).
struct Rim {
    place: Place,
    /// The bolt's distance from the hub.
    high: f32,
    /// Half the width of its shoulders.
    wide: f32,
}

impl Rim {
    /// Where the cable's housing leaves the adjuster, and to which side.
    fn cable_end(&self) -> (Vec3, Vec3) {
        let x = -self.wide * 0.80;
        let foot = self.place.point(Vec2::new(x, 0.0165), 0.0040);
        (foot + self.place.up * 0.012, self.place.right * x.signum())
    }
}

/// A rim brake: in front of the fork's crown, or behind the seat stays – on
/// their bridge, or on the stays themselves where the seat tube leaves no
/// room for one.
fn rim(p: &mut Parts, d: &Design, f: &Frame, shape: &FrameShape, rear: bool) {
    let r = rim_at(d, f, shape, rear);
    arms(p, d, &Measures::new(d), &r);
    cable(p, d, f, shape, &r, rear);
}

fn rim_at(d: &Design, f: &Frame, shape: &FrameShape, rear: bool) -> Rim {
    let l = shape.lines;
    let hub = if rear { f.rear_hub } else { f.front_hub };
    // The bolt's place on the frame and the way out of it.
    let (on, out, wide) = if rear {
        let [a, b] = shape.seat_stays();
        let high = d.wheel_radius + l.room[0] + BRIDGE;
        let q = [a, b].map(|t: &Tube| t.frame(share_at(t, hub, high)));
        let c = 0.5 * (q[0].0 + q[1].0);
        let back = -q[0].2;
        let deep = if l.hug.is_some() { q[0].3.r } else { 0.0054 };
        (c + back * deep, back, q[1].0.x.abs() + 0.004)
    } else {
        let c = shape.head[0] + f.steer_dir * (0.55 * l.fork[0].a + 0.012);
        let deep = l.fork[0].f.max(l.head[0].f * 0.96);
        (c + f.rake_dir() * deep, f.rake_dir(), 0.024)
    };
    let at = on + out * 0.0070;
    let up = (at - hub).with_x(0.0).normalize();
    // Out of the frame, square to the spoke there.
    let right = if out.cross(up).x > 0.0 {
        Vec3::X
    } else {
        Vec3::NEG_X
    };
    let place = Place { at, right, up };
    let place = if place.out().dot(out) < 0.0 {
        Place {
            right: -right,
            ..place
        }
    } else {
        place
    };
    let high = (at - hub).with_x(0.0).length();
    Rim {
        place,
        high,
        wide: wide.max(d.tyre * 0.5 + 0.012),
    }
}

fn arms(p: &mut Parts, d: &Design, m: &Measures, r: &Rim) {
    let Rim { place, high, wide } = r;
    let (high, wide) = (*high, *wide);
    // The pads on the rim's wall, close under the tyre.
    let rp = m.wall_top.y - 0.0062;
    let t = ((rp - m.wall_foot.y) / (m.wall_top.y - m.wall_foot.y)).clamp(0.0, 1.0);
    let wall = m.wall_foot.x + (m.wall_top.x - m.wall_foot.x) * t;
    let pad = wall.max(m.wall_top.x) + RIM_GAP;
    let shoe = 0.0085;
    let yp = rp - high;
    // Clear of the tyre: beside it and over it.
    let tyre = 0.5 * d.tyre;
    let beside = (tyre + 0.0065).max(pad + shoe + 0.0005);
    let over = m.radius - high + 0.0035;
    let yt = m.centre - high;
    let q = Vec2::new;
    let side = |s: f32, hi: f32| {
        // From the middle on top round to the pad's bolt and back inside.
        [
            (q(s * wide * 0.62, hi), 0.007, 3),
            (q(s * (beside + 0.0095), yt + 0.5 * tyre + 0.002), 0.012, 3),
            (q(s * (beside + 0.0085), yp - 0.0085), 0.004, 3),
            (q(s * (beside - 0.0005), yp - 0.0085), 0.002, 2),
            (q(s * beside, yt + 0.1 * tyre), 0.004, 2),
            (q(s * (tyre * 0.55 + 0.004), over), 0.008, 3),
        ]
    };
    // One arm to each side, the front one over the rear one.
    let hi = 0.0125;
    let a: Vec<(Vec2, f32, usize)> = side(-1.0, hi)
        .into_iter()
        .chain([
            (q(0.010, over.max(-0.0085)), 0.003, 2),
            (q(0.0135, 0.4 * hi), 0.006, 3),
        ])
        .collect();
    let b: Vec<(Vec2, f32, usize)> = side(1.0, hi - 0.002)
        .into_iter()
        .chain([
            (q(-0.012, over.max(-0.0080)), 0.003, 2),
            (q(-wide * 0.80, 0.5 * hi - 0.004), 0.006, 3),
            (q(-wide * 0.80, 1.45 * hi), 0.006, 3),
        ])
        .collect();
    for (o, z) in [(a, [-0.0066f32, 0.0004]), (b, [0.0010, 0.0076])] {
        plate(
            p.slot("component"),
            *place,
            &rounded(&o),
            &[],
            z,
            [Face::Sharp, Face::Bevel(0.0016)],
        );
    }
    // The bolt in the middle, the second arm's pivot.
    for (c, h, big) in [
        (q(0.0, 0.002), 0.0074, 0.0056),
        (q(-wide * 0.62, 0.0085), 0.0074, 0.0044),
    ] {
        screw(p.slot("metal"), place.point(c, h), place.out(), big, 0.0020);
    }
    for s in [-1.0f32, 1.0] {
        // The shoe along the rim and the bolt that holds it.
        let shoe_place = Place {
            at: place.point(q(0.0, yp), 0.0),
            right: place.out(),
            up: place.up,
        };
        let sign = if shoe_place.out().dot(place.right) > 0.0 {
            s
        } else {
            -s
        };
        let z = [sign * pad, sign * (pad + shoe)];
        let z = [z[0].min(z[1]), z[0].max(z[1])];
        plate(
            p.slot("component"),
            shoe_place,
            &rounded(&[
                (q(-0.0225, -0.0050), 0.0035, 2),
                (q(0.0255, -0.0050), 0.0035, 2),
                (q(0.0255, 0.0050), 0.0035, 2),
                (q(-0.0225, 0.0050), 0.0035, 2),
            ]),
            &[],
            z,
            [Face::Sharp; 2],
        );
        // Beside a wide tyre the arm stands off: the shoe on its stud.
        let foot = place.point(q(s * (pad + shoe), yp), 0.0005);
        if beside - pad - shoe > 0.0010 {
            p.slot("metal").tube(
                foot,
                foot + place.right * s * (beside - pad),
                0.003,
                0.003,
                6,
                false,
            );
        }
        let bolt = place.point(q(s * (beside + 0.0080), yp), 0.0005);
        screw(p.slot("metal"), bolt, place.right * s, 0.0040, 0.0026);
    }
}

/// The cable: from the adjuster on the arm's shoulder up to the bars, or
/// round the seat tube into the top tube. A bike whose cables run inside
/// shows the stub into its frame.
fn cable(p: &mut Parts, d: &Design, f: &Frame, shape: &FrameShape, r: &Rim, rear: bool) {
    let q = |x: f32, y: f32, z: f32| r.place.point(Vec2::new(x, y), z);
    let x = -r.wide * 0.80;
    let foot = q(x, 0.0165, 0.0040);
    let up = r.place.up;
    lathe(
        p.slot("metal"),
        foot,
        up,
        &[(0.0, 0.0), (0.0, 0.0034), (0.0110, 0.0032), (0.0110, 0.0)],
        8,
    );
    // Down from it the bare cable to the other arm.
    p.slot("metal")
        .tube(foot, q(x, -0.004, 0.0040), 0.0008, 0.0008, 4, false);
    let (from, side) = r.cable_end();
    let hidden = d.bars == Bars::Aero || shape.lines.hug.is_some();
    if hidden {
        let into = if rear {
            let t = shape.seat_tube();
            let (c, _, y, s) = t.frame((shape.lines.stays_at + 0.075) / t.length);
            c - y * (s.r - 0.004)
        } else {
            shape.head[0].lerp(shape.head[1], 0.42) + f.rake_dir() * (shape.lines.head[1].f - 0.004)
        };
        housing(
            p.slot("component"),
            &[
                from,
                from + up * 0.018,
                (from + up * 0.040).lerp(into, 0.55) + r.place.out() * 0.006,
                into,
            ],
            0.0022,
            9,
        );
        return;
    }
    if rear {
        let path = rear_cable(d, f, shape, r);
        housing(p.slot("component"), &path, 0.0022, 15);
    } else {
        if d.folding {
            // Up beside the handlepost to the lever.
            let lever = super::cockpit::city_lever(f, d, side.x.signum());
            let mid = f.steerer_top.lerp(f.head_top, 0.5) + f.rake_dir() * 0.040;
            housing(
                p.slot("component"),
                &[
                    from,
                    from + up * 0.020 + side * 0.002,
                    from.lerp(mid, 0.5) + f.rake_dir() * 0.020 + side * 0.012,
                    mid + side * 0.018,
                    f.bar_clamp + Vec3::new(0.0, 0.010, -0.052) + side * 0.056,
                    lever - side * 0.030 + Vec3::new(0.0, -0.004, -0.012),
                    lever,
                ],
                0.0022,
                16,
            );
            return;
        }
        // Under the tape's end.
        let bar = f.bar_clamp + side * 0.068 + Vec3::new(0.0, -0.0105, -0.004);
        housing(
            p.slot("component"),
            &[
                from,
                from + up * 0.020 + side * 0.002,
                from.lerp(bar, 0.45) + f.rake_dir() * 0.032 + side * 0.008,
                from.lerp(bar, 0.78) + f.rake_dir() * 0.036 + side * 0.006,
                bar + f.rake_dir() * 0.014,
                bar,
            ],
            0.0022,
            12,
        );
    }
}

/// The rear rim brake's cable from its adjuster at `from`: round the seat
/// tube's side into the top tube (the folding bike: into its beam).
fn rear_cable(d: &Design, f: &Frame, shape: &FrameShape, r: &Rim) -> Vec<Vec3> {
    let (from, side) = r.cable_end();
    let up = r.place.up;
    let seat = shape.seat_tube();
    let top = shape.top_tube();
    let (c, t, y, s) = top.frame(0.16);
    let x = side.x.signum();
    let into = c - y * (s.r - 0.003) * if d.folding { -1.0 } else { 1.0 };
    let at = ((into - f.bb).dot(f.seat_dir) / seat.length).clamp(0.1, 0.95);
    let (sc, _, front, ss) = seat.frame(at);
    // The line runs only about its points: two of them beside the tube keep
    // it out of it.
    let beside = sc + Vec3::X * x * (ss.a + 0.0065);
    let ahead = -t * t.z.signum();
    // Past the outside of the stay, or between the folding bike's wide ones.
    let out: f32 = if d.folding { -0.012 } else { 0.010 };
    vec![
        from,
        from + up * 0.020 + side * 0.5 * out.min(0.0),
        from.lerp(beside, 0.55) + up * 0.022 + side * out,
        beside - front * ss.r,
        beside + front * ss.f,
        into - ahead * 0.030 + Vec3::X * x * (s.a + 0.006),
        into + ahead * 0.010 + Vec3::X * x * 0.5 * s.a,
        into,
    ]
}

#[cfg(test)]
mod tests {
    use ocw_core::ProfileId;

    use super::super::surface::{Sweep, oval};
    use super::super::{Level, configure, design, frame, wheel};
    use super::*;
    use crate::mesh::Shape;
    use crate::pose::RiderRig;
    use crate::rider;

    /// Regression (the review of the bikes): the rear rim brake's cable
    /// went through the seat tube on its way to the top tube. It passes
    /// beside it, its own thickness away from every tube until it goes in.
    #[test]
    fn the_rear_cable_passes_beside_the_seat_tube() {
        let rig = RiderRig::from_model(&rider::build(rider::Detail::High)).unwrap();
        let mut seen = 0;
        for profile in ProfileId::ALL {
            let (d, kit) = configure(profile, &[]);
            let f = Frame::new(&design(profile), &rig);
            let shape = FrameShape::new(frame::lines(profile, kit.newkit_frame), &d, &f);
            if d.disc_brakes || d.bars == Bars::Aero || shape.lines.hug.is_some() {
                continue;
            }
            let list = rear_cable(&d, &f, &shape, &rim_at(&d, &f, &shape, true));
            let mut near = (f32::MAX, 0.0);
            let line = Tube::new(Sweep {
                path: &list,
                front: Vec3::X,
                secs: &[(0.0, oval(1.0, 1.0, 2.0))],
                k: [0.0; 2],
            });
            for i in 0..=200 {
                let s = i as f32 / 200.0;
                let q = line.frame(s).0;
                if q.distance(*list.last().unwrap()) < 0.028 {
                    break;
                }
                let e = shape.frame.distance(q);
                if e < near.0 {
                    near = (e, s);
                }
            }
            println!("{profile:?}: cable {:.1} mm from the frame", near.0 * 1e3);
            assert!(near.0 > 0.0022, "{profile:?}: {near:?}");
            seen += 1;
        }
        assert!(seen >= 3, "{seen}");
    }

    type Built = (String, Design, Kit, Frame, Parts);

    fn brakes() -> Vec<Built> {
        let rig = RiderRig::from_model(&rider::build(rider::Detail::High)).unwrap();
        let mut list: Vec<(String, ProfileId, Vec<&str>)> = ProfileId::ALL
            .into_iter()
            .map(|p| (format!("{p:?}"), p, vec![]))
            .collect();
        list.push((
            "newkit".into(),
            ProfileId::RoadAero,
            vec![crate::livery::FRAME_VARIANT],
        ));
        // The narrowest and the widest rims and tyres on rim brakes.
        for v in ["wheel-alloy-training", "wheel-carbon-50", "tyre-road-28"] {
            list.push((format!("Road {v}"), ProfileId::Road, vec![v]));
        }
        list.push((
            "TimeTrial wheel-disc-tt".into(),
            ProfileId::TimeTrial,
            vec!["wheel-disc-tt"],
        ));
        list.into_iter()
            .map(|(name, p, v)| {
                let (d, kit) = configure(p, &v);
                let f = Frame::new(&design(p), &rig);
                let shape = FrameShape::new(frame::lines(p, kit.newkit_frame), &d, &f);
                let mut parts = Parts::new();
                build(&mut parts, &d, &kit, &f, &shape, "frame");
                (name, d, kit, f, parts)
            })
            .collect()
    }

    fn corners(p: &Parts) -> impl Iterator<Item = Vec3> + '_ {
        p.shapes().flat_map(|(_, s)| s.positions.iter().copied())
    }

    /// A disc brake's calliper sits on its rotor: its pads on both sides of
    /// the braking band, no closer than 0.3 mm and no further than 1 mm,
    /// and nothing of it in the rotor's way.
    #[test]
    fn the_pads_are_beside_the_rotor() {
        for (name, d, _, f, p) in brakes() {
            if !d.disc_brakes {
                continue;
            }
            let [outer, band] = rotor_band(&d);
            for hub in [f.front_hub, f.rear_hub] {
                let mut gap = [f32::MAX; 2];
                for s in p.shapes().map(|(_, s)| s) {
                    for t in s.tris() {
                        // Points all over the triangle.
                        for (a, b) in [
                            (0.0, 0.0),
                            (1.0, 0.0),
                            (0.0, 1.0),
                            (0.5, 0.0),
                            (0.0, 0.5),
                            (0.5, 0.5),
                            (0.33, 0.33),
                        ] {
                            let q = t[0] + (t[1] - t[0]) * a + (t[2] - t[0]) * b - hub;
                            if q.with_x(0.0).length() > outer + 0.0008 {
                                continue;
                            }
                            let x = q.x - ROTOR_X;
                            let off = x.abs() - ROTOR_HALF;
                            assert!(off >= 0.0003, "{name}: {q} in the rotor");
                            if q.with_x(0.0).length() > band {
                                let i = usize::from(x > 0.0);
                                gap[i] = gap[i].min(off);
                            }
                        }
                    }
                }
                assert!(gap.iter().all(|g| *g < 0.001), "{name}: pads {gap:?}");
            }
        }
    }

    /// A rim brake's pads are beside the rim's wall, on it from the hook
    /// down, and its arms clear of the tyre.
    #[test]
    fn rim_brakes_hold_the_rim_and_clear_the_tyre() {
        for (name, d, _, f, p) in brakes() {
            if d.disc_brakes {
                continue;
            }
            let m = Measures::new(&d);
            for (hub, rear) in [(f.front_hub, false), (f.rear_hub, true)] {
                let clear = |q: Vec3| {
                    let q = q - hub;
                    let (x, r) = (q.x.abs(), q.with_x(0.0).length());
                    if r > m.radius + 0.06 || r < m.rim_nose {
                        return f32::MAX;
                    }
                    // Outside the tyre's section and beside the rim.
                    let tyre = Vec2::new(x, r - m.centre).length() - m.half_width.max(m.tread);
                    let t = ((r - m.wall_foot.y) / (m.wall_top.y - m.wall_foot.y)).clamp(0.0, 1.0);
                    let wall = m.wall_foot.x + (m.wall_top.x - m.wall_foot.x) * t;
                    if r < m.rim_top {
                        tyre.min(x - wall)
                    } else {
                        tyre
                    }
                };
                let near = corners(&p).map(clear).fold(f32::MAX, f32::min);
                println!("{name} rear {rear}: {:.1} mm to tyre and rim", near * 1e3);
                assert!((0.001..0.004).contains(&near), "{name} rear {rear}: {near}");
                // The pads are there on both sides, at the rim's height.
                for s in [-1.0f32, 1.0] {
                    let on = corners(&p).any(|q| {
                        let q = q - hub;
                        let r = q.with_x(0.0).length();
                        (q.x * s - m.rim_half).abs() < 0.004 && (r - m.wall_top.y).abs() < 0.012
                    });
                    assert!(on, "{name} rear {rear}: no pad on side {s}");
                }
            }
        }
    }

    /// The callipers clear the turning spokes (3 mm).
    #[test]
    fn callipers_clear_the_spokes() {
        for (name, d, _, f, p) in brakes() {
            if !d.disc_brakes {
                continue;
            }
            let m = Measures::new(&d);
            for (hub, rear) in [(f.front_hub, false), (f.rear_hub, true)] {
                let super::super::Wheel::Spoked(n) = (if rear { d.rear } else { d.front }) else {
                    continue;
                };
                let fl = wheel::flanges(rear);
                let holes = wheel::flange_holes_r(&d, rear);
                // The spokes' cone: how far left it is at each radius.
                let (a, b) = wheel::spoke_ends(0, n, fl, holes, &m);
                let (ra, rb) = (a.with_x(0.0).length(), b.with_x(0.0).length());
                for q in corners(&p) {
                    let q = q - hub;
                    let r = q.with_x(0.0).length();
                    if !(ra..0.13).contains(&r) {
                        continue;
                    }
                    let left = a.x + (b.x - a.x) * (r - ra) / (rb - ra) - 0.0025;
                    assert!(q.x < left - 0.003, "{name} rear {rear}: {q} at the spokes");
                }
            }
        }
        let _ = (Level::Close, Shape::default());
    }
}
