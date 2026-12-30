//! The drivetrain at the close level (the realism plan's bikes, stage BK3;
//! spec 14 Phase 15, 15T *Drivetrain and brakes*): cranks, chainrings with
//! their teeth, the chain link by link round rings, cog and pulleys, both
//! derailleurs, the bottom bracket's cups and the folding bike's chain
//! guard. The group level keeps its rods and boxes, at the same places.
//!
//! Everything is laid out in the bike's side view ([`Place::side`]: right
//! is the front, up is up). The chain does not move with the cranks: the
//! rings turn under it, as they always did.
//!
//! All shapes are generic and our own: no maker's part is copied.

use std::f32::consts::{PI, TAU};

use glam::{Quat, Vec2, Vec3};

use super::derailleur::derailleur;
use super::frame::{FrameShape, lathe};
use super::plate::{Face, Place, band, circle, plate, rounded, unit};
use super::surface::{Body, End, Net, Sweep, Tube, grid, oval};
use super::wheel::{CHAIN_PITCH, chain_cog, pitch_radius};
use super::{Design, Frame, Kit};
use crate::finish::Finish;
use crate::mesh::{Parts, Shape};
use crate::stable::Stable;

/// The chainrings' middle planes (m from the bike's): the large one, the
/// small one inside it.
pub const RING_X: [f32; 2] = [0.050, 0.043];
/// Half a chainring's thickness.
const RING_HALF: f32 = 0.0009;
/// How far a tooth stands over the pitch circle, and how deep its valley is.
const TIP: f32 = 0.0027;
const ROOT: f32 = 0.0034;
/// The tooth's flat tip along its pitch (0 – 1, from valley to valley).
const TOOTH: [f32; 2] = [0.37, 0.63];
/// Half the chain's width over its outer and its inner plates (m).
const PLATES: [f32; 2] = [0.0031, 0.0020];
/// The cranks' faces towards the frame and away from it (m).
pub const ARM_X: [f32; 2] = [0.0612, 0.0750];

/// A chainring's teeth: an even number whose pitch circle is as large as
/// the design's ring (`r`, m).
pub fn ring_teeth(r: f32) -> u32 {
    2 * (PI * r / CHAIN_PITCH - 0.1).round() as u32
}

/// A point of the side view (right: the front).
pub(super) fn side(v: Vec3) -> Vec2 {
    Vec2::new(-v.z, v.y)
}

/// Back into the bike, `x` out.
pub(super) fn at(p: Vec2, x: f32) -> Vec3 {
    Vec3::new(x, p.y, -p.x)
}

/// A toothed wheel the chain runs round, in the side view.
#[derive(Debug, Clone, Copy)]
pub struct Sprocket {
    pub c: Vec2,
    /// The pitch circle's radius.
    pub r: f32,
    pub teeth: u32,
    /// +1: the chain runs round it to the left (seen from the drive side),
    /// −1: to the right, as round the ring and the cog.
    pub sense: f32,
    /// Its plane (m from the bike's middle).
    pub x: f32,
}

/// The chain's way: round the ring, along the bottom to the lower pulley,
/// in front of the upper one, over the cog and back along the top.
pub struct Chain {
    pub sprockets: Vec<Sprocket>,
    /// The way in pieces: (length, from the sprocket numbered so).
    pieces: Vec<Piece>,
    pub length: f32,
}

#[derive(Debug, Clone, Copy)]
enum Piece {
    /// Round sprocket `i`: from this angle on, this far (rad, signed).
    Round(usize, f32, f32),
    /// Straight from sprocket to sprocket.
    Line(Vec3, Vec3),
}

impl Chain {
    pub fn new(sprockets: Vec<Sprocket>) -> Self {
        let n = sprockets.len();
        // The tangent from each one to the next: where it leaves the one
        // and meets the other (unit vectors from their middles).
        let leave: Vec<Vec2> = (0..n)
            .map(|i| {
                let (a, b) = (&sprockets[i], &sprockets[(i + 1) % n]);
                let d = b.c - a.c;
                let l = d.length();
                let sin = (a.r * a.sense - b.r * b.sense) / l;
                let cos = (1.0 - sin * sin).max(0.0).sqrt();
                let d = d / l;
                let dir = d * cos + d.perp() * sin;
                -dir.perp()
            })
            .collect();
        let mut pieces = Vec::new();
        let mut length = 0.0;
        for i in 0..n {
            let s = &sprockets[i];
            let from = leave[(i + n - 1) % n] * s.sense;
            let to = leave[i] * s.sense;
            let a = from.y.atan2_st(from.x);
            let mut turn = (to.y.atan2_st(to.x) - a) * s.sense;
            while turn < 0.0 {
                turn += TAU;
            }
            while turn >= TAU {
                turn -= TAU;
            }
            pieces.push(Piece::Round(i, a, turn * s.sense));
            length += turn * s.r;
            let next = &sprockets[(i + 1) % n];
            let (p, q) = (
                at(s.c + to * s.r, s.x),
                at(next.c + leave[i] * next.sense * next.r, next.x),
            );
            pieces.push(Piece::Line(p, q));
            length += p.distance(q);
        }
        Self {
            sprockets,
            pieces,
            length,
        }
    }

    /// The point `s` metres along the chain.
    pub fn point(&self, mut s: f32) -> Vec3 {
        for p in &self.pieces {
            match *p {
                Piece::Round(i, a, turn) => {
                    let k = &self.sprockets[i];
                    let l = turn.abs() * k.r;
                    if s <= l {
                        return at(k.c + unit(a + turn * s / l.max(1e-9)) * k.r, k.x);
                    }
                    s -= l;
                }
                Piece::Line(p, q) => {
                    let l = p.distance(q);
                    if s <= l {
                        return p.lerp(q, s / l.max(1e-9));
                    }
                    s -= l;
                }
            }
        }
        self.point(0.0)
    }

    /// How far the chain runs round the sprocket about `c` (rad).
    #[cfg(test)]
    pub(super) fn wrap(&self, c: Vec2) -> f32 {
        self.pieces
            .iter()
            .find_map(|p| match p {
                Piece::Round(i, _, turn) if self.sprockets[*i].c == c => Some(turn.abs()),
                _ => None,
            })
            .expect("a sprocket there")
    }

    /// The pins, one a link: a whole and even number of links (every other
    /// one is an outer one).
    pub fn pins(&self) -> Vec<Vec3> {
        let n = 2 * (0.5 * self.length / CHAIN_PITCH).round() as usize;
        (0..n)
            .map(|i| self.point(i as f32 / n as f32 * self.length))
            .collect()
    }
}

/// The chain of a bike at rest: on the large ring and the cassette's
/// middle cog.
pub fn chain(d: &Design, f: &Frame) -> Chain {
    let ring = ring_teeth(d.rings.0);
    let sprocket = |c: Vec2, teeth: u32, sense: f32, x: f32| Sprocket {
        c,
        r: pitch_radius(teeth),
        teeth,
        sense,
        x,
    };
    let (x, cog) = chain_cog(d);
    let cog_teeth = (PI / (CHAIN_PITCH / (2.0 * cog)).asin_st()).round() as u32;
    let mut list = vec![sprocket(side(f.bb), ring, -1.0, RING_X[0])];
    if let Some(r) = derailleur(d, f) {
        list.push(sprocket(r.lower, r.teeth[1], -1.0, r.x));
        list.push(sprocket(r.guide, r.teeth[0], 1.0, r.x));
    }
    list.push(sprocket(side(f.rear_hub), cog_teeth, -1.0, x));
    Chain::new(list)
}

/// The chain, link by link: outer links with their plates outside, inner
/// ones between them; a link is two plates waisted between their pins
/// with the rollers between them.
fn links(p: &mut Parts, chain: &Chain, inner: &'static str) {
    let pins = chain.pins();
    let n = pins.len();
    for i in 0..n {
        let (a, b) = (pins[i], pins[(i + 1) % n]);
        let along = b - a;
        let half = 0.5 * along.length();
        let u = along.normalize();
        // Across the link in its plane.
        let w = Vec3::X.cross(u).normalize();
        let v = u.cross(w);
        let v = v * v.x.signum();
        let mid = 0.5 * (a + b);
        let outer = i % 2 == 0;
        let x = if outer { PLATES[0] } else { PLATES[1] };
        let q3 = |along: f32, across: f32, out: f32| mid + u * along + w * across + v * out;
        // Round about each pin, narrower between them. An inner link's ends
        // lie under the outer links' round ones and are cut off there.
        let (end, high, waist) = (half + 0.0036, 0.0041, 0.0029);
        let round = [
            (half, high),
            (0.0, waist),
            (-half, high),
            (-end, 0.0017),
            (-end, -0.0017),
            (-half, -high),
            (0.0, -waist),
            (half, -high),
            (end, -0.0017),
            (end, 0.0017),
        ];
        let cut = [round[0], round[1], round[2], round[5], round[6], round[7]];
        let (rim, faces): (&[(f32, f32)], &[[u32; 3]]) = if outer {
            (
                &round,
                &[
                    [0, 1, 9],
                    [1, 8, 9],
                    [1, 7, 8],
                    [1, 6, 7],
                    [1, 2, 3],
                    [1, 3, 4],
                    [1, 4, 5],
                    [1, 5, 6],
                ],
            )
        } else {
            (&cut, &[[0, 1, 5], [1, 4, 5], [1, 2, 3], [1, 3, 4]])
        };
        // The drive side's plate.
        let turn = if u.cross(w).dot(v) > 0.0 { 1 } else { -1 };
        let mut verts: Vec<(Vec3, Vec3)> = rim.iter().map(|q| (q3(q.0, q.1, x), v)).collect();
        let mut tris: Vec<[u32; 3]> = Vec::new();
        let mut put = |t: [u32; 3]| tris.push(if turn > 0 { t } else { [t[0], t[2], t[1]] });
        for t in faces {
            put(*t);
        }
        // The other side's plate: its face.
        let base = verts.len() as u32;
        for q in [round[0], round[2], round[5], round[7]] {
            verts.push((q3(q.0, q.1, -x), -v));
        }
        for k in 1..3 {
            put([base, base + k + 1, base + k]);
        }
        // Between the plates: a bar over the rollers, its upper and its lower
        // side, so nobody looks through a link or at a plate's inside. Where
        // the chain runs straight one bar does for an outer link and the
        // inner one after it.
        let straight = |i: usize| {
            let (a, b, c) = (pins[i], pins[(i + 1) % n], pins[(i + 2) % n]);
            (b - a).normalize().dot((c - b).normalize()) > 0.9996
        };
        let (from, to) = match (outer, straight(i - i % 2)) {
            (true, true) => (-half, 3.0 * half),
            (false, true) => (0.0, 0.0),
            _ => (-half, half),
        };
        if to > from {
            let mut verts: Vec<(Vec3, Vec3)> = Vec::new();
            let mut tris: Vec<[u32; 3]> = Vec::new();
            let mut put = |t: [u32; 3]| tris.push(if turn > 0 { t } else { [t[0], t[2], t[1]] });
            for up in [1.0f32, -1.0] {
                for (e, o) in [(from, -1.0f32), (to, -1.0), (to, 1.0), (from, 1.0)] {
                    verts.push((q3(e, up * 0.0030, o * (x - 0.0002)), w * up));
                }
            }
            put([0, 2, 1]);
            put([0, 3, 2]);
            put([4, 5, 6]);
            put([4, 6, 7]);
            p.slot("component").add_shaded(&verts, &tris);
        }
        // The inner links are a shade darker (in black the chain read as a
        // dashed line from a metre on).
        p.slot(if outer { "metal" } else { inner })
            .add_shaded(&verts, &tris);
    }
}

/// The outline of a toothed wheel of `n` teeth about `c`: per tooth its
/// valley and the corners of its tip (`flat`: two); a valley stands at angle
/// `from`.
pub(super) fn teeth(c: Vec2, n: u32, from: f32, [tip, root]: [f32; 2], flat: bool) -> Vec<Vec2> {
    let r = pitch_radius(n);
    let step = TAU / n as f32;
    (0..n)
        .flat_map(|k| {
            let a = from + k as f32 * step;
            let tips: &[f32] = if flat { &TOOTH } else { &[0.5] };
            std::iter::once(c + unit(a) * (r - root))
                .chain(tips.iter().map(move |t| c + unit(a + t * step) * (r + tip)))
        })
        .collect()
}

/// The angles of the four bolts that hold the rings (rad, the first arm
/// between the crank and the next one).
fn bolts() -> [f32; 4] {
    // Two pairs, closer beside the crank arm than across it.
    [0.62, 2.52, 3.88, 5.55]
}

/// The bolts' circle.
fn bolt_circle(d: &Design) -> f32 {
    let r = d.rings.1.unwrap_or(d.rings.0);
    pitch_radius(ring_teeth(r)) - 0.0155
}

/// Whether the ring sits on the crank itself, without a spider.
fn direct_mount(d: &Design) -> bool {
    d.suspension || d.folding
}

/// The cranks with their axle, spider and rings (the crank node, the right
/// arm up).
pub(super) fn crank(p: &mut Parts, d: &Design, kit: &Kit, f: &Frame) {
    let bb = side(f.bb);
    let l = d.crank;
    let [arm_slot, _, ring_slot] = kit.crank_slots(d.folding);
    // The axle.
    p.slot("metal").tube(
        f.bb - Vec3::X * ARM_X[0] - Vec3::X * 0.002,
        f.bb + Vec3::X * 0.0460,
        0.0120,
        0.0120,
        10,
        false,
    );
    // The rings, a valley under one of the chain's pins.
    let chain = chain(d, f);
    let from = chain
        .pins()
        .iter()
        .map(|q| side(*q) - bb)
        .find(|q| q.x > 0.9 * chain.sprockets[0].r)
        .map_or(0.0, |q| q.y.atan2_st(q.x));
    let rb = bolt_circle(d);
    let direct = direct_mount(d);
    let rings = [Some(d.rings.0), d.rings.1];
    for (i, r) in rings.iter().enumerate() {
        let Some(r) = r else { continue };
        let n = ring_teeth(*r);
        let pitch = pitch_radius(n);
        let outline = teeth(bb, n, from, [TIP, ROOT], i == 0);
        let place = Place::side(Vec3::X * RING_X[i]);
        let inner = pitch
            - if i == 0 && d.rings.1.is_some() {
                0.0165
            } else {
                0.0120
            };
        let mut holes = Vec::new();
        if direct {
            // One plate down to the axle, cut out between its arms.
            holes.push(circle(bb, 0.0165, 14));
            let arms = 5;
            for k in 0..arms {
                let a = (k as f32 + 0.5) / arms as f32 * TAU;
                let (r0, r1) = (0.029, pitch - 0.0125);
                let w = |r: f32| 0.5 * TAU / arms as f32 - 0.0052 / r;
                let q = |r: f32, da: f32| bb + unit(a + da) * r;
                holes.push(rounded(&[
                    (q(r0, -w(r0)), 0.003, 3),
                    (q(r1, -w(r1)), 0.004, 3),
                    (q(r1 + 0.0015, -0.33 * w(r1)), 0.0, 1),
                    (q(r1 + 0.0015, 0.33 * w(r1)), 0.0, 1),
                    (q(r1, w(r1)), 0.004, 3),
                    (q(r0, w(r0)), 0.003, 3),
                ]));
            }
        } else {
            // A ring with a lug inwards at each bolt.
            let mut hole = Vec::new();
            for (k, a) in bolts().iter().enumerate() {
                let w = 0.0075;
                let (wide, narrow) = (w / inner + 0.05, w / rb);
                if rb - 0.006 < inner - 0.002 {
                    hole.push(bb + unit(a - wide) * inner);
                    hole.push(bb + unit(a - narrow) * (rb + 0.001));
                    hole.push(bb + unit(a - 0.6 * narrow) * (rb - 0.006));
                    hole.push(bb + unit(a + 0.6 * narrow) * (rb - 0.006));
                    hole.push(bb + unit(a + narrow) * (rb + 0.001));
                    hole.push(bb + unit(a + wide) * inner);
                }
                let next = bolts()[(k + 1) % 4] + if k == 3 { TAU } else { 0.0 };
                let (a0, a1) = (a + wide, next - wide);
                let steps = ((a1 - a0) / 0.29).round().max(1.0) as usize;
                for j in 1..steps {
                    hole.push(bb + unit(a0 + (a1 - a0) * j as f32 / steps as f32) * inner);
                }
            }
            holes.push(hole);
        }
        let s = p.slot(ring_slot);
        let first = s.positions.len();
        plate(
            s,
            place,
            &outline,
            &holes,
            [-RING_HALF, RING_HALF],
            [Face::Sharp; 2],
        );
        if d.folding {
            s.finish_from(first, Finish::Polished, |_| 0.0);
        } else if ring_slot == "metal" {
            s.finish_from(first, Finish::Ring, |_| pitch);
        }
    }
    // The spider in front of the rings, or the crank's boss through the
    // one ring.
    let boss = if direct { 0.0205 } else { 0.0190 };
    lathe(
        p.slot(if direct { "metal" } else { "component" }),
        f.bb + Vec3::X * 0.0440,
        Vec3::X,
        &[
            (0.0, 0.0115),
            (0.0, boss),
            (ARM_X[0] - 0.0440 + 0.0010, boss),
        ],
        12,
    );
    if !direct {
        spider(p, d, kit, f, rb);
    }
    // The arms: the right one up, the left one down.
    p.pen(if arm_slot == "metal" {
        Finish::Polished
    } else {
        Finish::Own
    });
    arm(p.slot(arm_slot), f.bb, 1.0, l, kit.carbon_cranks);
    arm(p.slot(arm_slot), f.bb, -1.0, l, kit.carbon_cranks);
    p.pen(Finish::Own);
    // The axle's hollow end in the right arm, the cap that sets the play in
    // the left one with the two bolts that clamp it.
    lathe(
        p.slot("metal"),
        f.bb + Vec3::X * (ARM_X[1] - 0.0012),
        Vec3::X,
        &[
            (0.0, 0.0128),
            (0.0021, 0.0122),
            (0.0021, 0.0088),
            (0.0002, 0.0080),
            (0.0002, 0.0),
        ],
        10,
    );
    lathe(
        // (The folding bike's bright cranks have a black cap.)
        p.slot(if d.folding { "component" } else { "metal" }),
        f.bb - Vec3::X * (ARM_X[1] - 0.0012),
        -Vec3::X,
        &[(0.0, 0.0108), (0.0019, 0.0102), (0.0019, 0.0)],
        10,
    );
    if !d.folding {
        for x in [-0.0655f32, -0.0712] {
            screw(
                p.slot("metal"),
                f.bb + Vec3::new(x, -0.0245, 0.0130),
                Vec3::Z,
                0.0024,
                0.0026,
            );
        }
    }
    if kit.carbon_cranks {
        // Metal inserts for the pedals.
        for s in [-1.0f32, 1.0] {
            lathe(
                p.slot("metal"),
                f.bb + Vec3::new(s * (ARM_X[1] - 0.0010), s * l, 0.0),
                Vec3::X * s,
                &[(0.0, 0.0105), (0.0016, 0.0100), (0.0016, 0.0050)],
                12,
            );
        }
    }
}

/// The spider: four tapering arms from the crank to the rings' bolts; a
/// power meter is a thick housing round its middle with a lid.
fn spider(p: &mut Parts, d: &Design, kit: &Kit, f: &Frame, rb: f32) {
    let bb = side(f.bb);
    let place = Place::side(Vec3::ZERO);
    let mut outline = Vec::new();
    let list = bolts();
    for (k, a) in list.iter().enumerate() {
        let (tip, foot) = (0.0068, 0.0105);
        let e = unit(*a);
        let c = bb + e * rb;
        let side = e.perp();
        outline.push(bb + e * 0.030 - side * foot);
        for i in 0..5 {
            let t = -0.5 * PI + PI * i as f32 / 4.0;
            outline.push(c + e * tip * t.cos() + side * tip * t.sin());
        }
        outline.push(bb + e * 0.030 + side * foot);
        let next = list[(k + 1) % 4] + if k == 3 { TAU } else { 0.0 };
        outline.push(bb + unit(0.5 * (a + next)) * 0.0225);
    }
    plate(
        p.slot(kit.crank_slots(d.folding)[1]),
        place,
        &outline,
        &[],
        [RING_X[0] + RING_HALF + 0.0004, 0.0578],
        [Face::Sharp, Face::Bevel(0.0014)],
    );
    for a in list {
        // The bolt's head, and its sleeve through both rings.
        let c = at(bb + unit(a) * rb, 0.0578);
        screw(p.slot("metal"), c, Vec3::X, 0.0047, 0.0013);
        if d.rings.1.is_some() {
            p.slot("metal").tube(
                c.with_x(RING_X[1] - 0.0022),
                c.with_x(RING_X[0]),
                0.0046,
                0.0046,
                7,
                false,
            );
        }
    }
    if kit.power {
        let r = rb - 0.0105;
        plate(
            p.slot("carbon"),
            place,
            &circle(bb, r, 22),
            &[],
            [0.0530, 0.0602],
            [Face::Sharp, Face::Bevel(0.0022)],
        );
        // The battery's lid, away from the arm.
        lathe(
            p.slot("metal"),
            at(bb + unit(-0.5 * PI - 0.5) * (r - 0.0145), 0.0598),
            Vec3::X,
            &[(0.0, 0.0098), (0.0012, 0.0092), (0.0012, 0.0)],
            12,
        );
    }
}

/// A crank arm of length `l` on side `s` (the right one up, the left one
/// down): round about the axle and the pedal's thread, tapering between
/// them, its outer face crowned – fuller in carbon.
fn arm(shape: &mut Shape, bb: Vec3, s: f32, l: f32, full: bool) {
    let (r0, r1) = (0.0195f32, 0.0142f32);
    let (w0, w1) = if full {
        (0.0165, 0.0132)
    } else {
        (0.0150, 0.0112)
    };
    // Stations along the arm: (from the axle, half the width).
    let mut rows: Vec<(f32, f32)> = Vec::new();
    for a in [0.0f32, 0.42, 0.90, 1.52] {
        rows.push((-r0 * a.cos(), r0 * a.sin()));
    }
    rows.push((0.0135, (w0 + 0.0012f32).max(0.0140)));
    for t in [0.20f32, 0.84] {
        rows.push((l * t, w0 + (w1 - w0) * t));
    }
    for a in [1.70f32, 0.95, 0.42, 0.0] {
        rows.push((l + r1 * a.cos(), r1 * a.sin()));
    }
    const SIDES: usize = 10;
    let mut pos = Vec::new();
    for &(h, w) in &rows {
        let t = (h / l).clamp(0.0, 1.0);
        // The faces towards the frame and away from it; slimmer half-way.
        let slim = 4.0 * t * (1.0 - t);
        let inner = ARM_X[0] + 0.0008 * slim;
        let outer = ARM_X[1] - if full { 0.0004 } else { 0.0016 } * slim;
        let (mid, half) = (0.5 * (inner + outer), 0.5 * (outer - inner));
        for k in 0..SIDES {
            let a = (k as f32 + 0.5) / SIDES as f32 * TAU;
            let (sin, cos) = a.sin_cos();
            // Boxy towards the frame, crowned outside.
            let e = if sin < 0.0 {
                0.42
            } else if full {
                0.85
            } else {
                0.60
            };
            let x = sin.signum() * sin.abs().powf(e) * half;
            let z = cos.signum() * cos.abs().powf(0.55) * w;
            pos.push(bb + Vec3::new(s * (mid + x), s * h, z));
        }
    }
    let n = rows.len();
    let mut tris = Vec::new();
    for i in 0..n as u32 - 1 {
        for k in 0..SIDES as u32 {
            let k1 = (k + 1) % SIDES as u32;
            let (a, b) = (i * SIDES as u32 + k, i * SIDES as u32 + k1);
            let (c, e) = (a + SIDES as u32, b + SIDES as u32);
            // Turned by half a turn about Z the left arm keeps its faces'
            // sense.
            for t in [[a, b, c], [b, e, c]] {
                let q = t.map(|i| pos[i as usize]);
                if (q[1] - q[0]).cross(q[2] - q[0]).length() > 1e-10 {
                    tris.push(t);
                }
            }
        }
    }
    shape.add_smooth(&pos, &tris);
}

/// The rings of a bike in a group: plates as large as the built ones, their
/// teeth and bolts drawn ([`Finish::RingDrawn`]); the spider's arms at the
/// same places.
pub(super) fn group_rings(p: &mut Parts, d: &Design, kit: &Kit, f: &Frame) {
    let bb = side(f.bb);
    let [_, spider_slot, ring_slot] = kit.crank_slots(d.folding);
    for (i, r) in [Some(d.rings.0), d.rings.1].iter().enumerate() {
        let Some(r) = r else { continue };
        let pitch = pitch_radius(ring_teeth(*r));
        let n = if i == 0 { 32 } else { 18 };
        let outer = pitch + 0.4 * TIP;
        let inner = pitch - if d.rings.1.is_some() { 0.0165 } else { 0.0420 };
        let s = p.slot(ring_slot);
        let first = s.positions.len();
        // Two faces and the outer edge (nobody looks at the inner one).
        let ring = |r: f32, x: f32, n_: Vec3| -> Vec<(Vec3, Vec3)> {
            (0..n)
                .map(|k| (at(bb + unit(k as f32 / n as f32 * TAU) * r, x), n_))
                .collect()
        };
        let half = 0.0012;
        for way in [1.0f32, -1.0] {
            let x = RING_X[i] + way * half;
            let mut verts = ring(outer, x, Vec3::X * way);
            verts.extend(ring(inner, x, Vec3::X * way));
            let tris: Vec<[u32; 3]> = (0..n as u32)
                .flat_map(|k| {
                    let j = (k + 1) % n as u32;
                    let m = n as u32;
                    [[k, j, k + m], [j, j + m, k + m]]
                })
                .map(|t| if way > 0.0 { t } else { [t[0], t[2], t[1]] })
                .collect();
            s.add_shaded(&verts, &tris);
        }
        if i == 0 {
            let mut verts = Vec::new();
            for x in [RING_X[0] - half, RING_X[0] + half] {
                verts.extend((0..n).map(|k| {
                    let e = unit(k as f32 / n as f32 * TAU);
                    (at(bb + e * outer, x), at(e, 0.0))
                }));
            }
            let m = n as u32;
            let tris: Vec<[u32; 3]> = (0..m)
                .flat_map(|k| {
                    let j = (k + 1) % m;
                    [[k, j, k + m], [j, j + m, k + m]]
                })
                .collect();
            s.add_shaded(&verts, &tris);
        }
        if d.folding {
            s.finish_from(first, Finish::Polished, |_| 0.0);
        } else if ring_slot == "metal" {
            s.finish_from(first, Finish::RingDrawn, |_| pitch);
        }
    }
    let rb = bolt_circle(d);
    for a in bolts() {
        let turn = Quat::from_rotation_arc(Vec3::Y, at(unit(a), 0.0));
        p.slot(spider_slot).cuboid(
            f.bb + Vec3::X * 0.0545 + turn * Vec3::Y * 0.5 * (rb + 0.006),
            Vec3::new(0.0032, 0.5 * (rb + 0.006), 0.0078),
            turn,
        );
    }
}

/// A crank arm in a group: its outline – round about the axle and the
/// pedal's thread – as a plate.
pub(super) fn group_arm(s: &mut Shape, bb: Vec3, way: f32, l: f32, full: bool) {
    // (A straight taper between the two rounds is as wide as the built arm.)
    let (r0, r1) = if full {
        (0.0190f32, 0.0142f32)
    } else {
        (0.0180, 0.0132)
    };
    let o = side(bb);
    let up = Vec2::Y * way;
    let mut outline = Vec::new();
    for (c, r, from) in [(o, r0, PI), (o + up * l, r1, 0.0)] {
        // Half a circle, turning left.
        for a in [0.0f32, 0.30, 0.70, 1.0] {
            outline.push(c + Vec2::from_angle(from + a * PI).rotate(Vec2::X * way) * r);
        }
    }
    let x = [way * ARM_X[0], way * (ARM_X[1] - 0.0008)];
    plate(
        s,
        Place::side(Vec3::ZERO),
        &outline,
        &[],
        [x[0].min(x[1]), x[0].max(x[1])],
        [Face::Sharp; 2],
    );
}

/// A run of the chain in a group: a band as high and as wide as the links.
pub(super) fn rod(s: &mut Shape, a: Vec3, b: Vec3) {
    let u = (b - a).normalize();
    let w = Vec3::X.cross(u).normalize();
    let v = u.cross(w) * u.cross(w).x.signum();
    let (high, wide) = (0.0040, PLATES[0]);
    for (n, t) in [(v, w), (-v, w), (w, v), (-w, v)] {
        let (out, half) = if n.dot(v).abs() > 0.5 {
            (wide, high)
        } else {
            (high, wide)
        };
        let q = [
            a + n * out - t * half,
            b + n * out - t * half,
            b + n * out + t * half,
            a + n * out + t * half,
        ];
        let two: [[u32; 3]; 2] = if (q[1] - q[0]).cross(q[2] - q[0]).dot(n) > 0.0 {
            [[0, 1, 2], [0, 2, 3]]
        } else {
            [[0, 2, 1], [0, 3, 2]]
        };
        s.add_shaded(&q.map(|p| (p, n)), &two);
    }
}

/// A screw's head on a surface at `at`, looking `out`.
pub fn screw(s: &mut Shape, at: Vec3, out: Vec3, r: f32, h: f32) {
    let first = s.positions.len();
    lathe(
        s,
        at - out * 0.0004,
        out,
        &[(0.0, r), (h + 0.0004, 0.88 * r), (h + 0.0004, 0.0)],
        7,
    );
    s.finish_from(first, Finish::Bolt, |_| 0.0);
}

/// A small body swept along `path` in paint `slot`.
pub(super) fn cast(p: &mut Parts, slot: &'static str, s: Sweep, sides: u32, rows: u32, bevel: f32) {
    let mut b = Body::default();
    b.add(Tube::new(s));
    Net::new(&b, 0, grid(sides, rows, 1.0), [End::Flat(bevel); 2]).emit(p, |_, _| slot, slot);
}

/// A cable's housing or a hose of radius `r` along a smooth line through
/// about the points of `path`, in `n` pieces.
pub fn housing(s: &mut Shape, path: &[Vec3], r: f32, n: usize) {
    let line = Tube::new(Sweep {
        path,
        front: Vec3::X,
        secs: &[(0.0, oval(1.0, 1.0, 2.0))],
        k: [0.0; 2],
    });
    let pts: Vec<Vec3> = (0..=n).map(|i| line.frame(i as f32 / n as f32).0).collect();
    let first = s.positions.len();
    s.sweep(&pts, &vec![r; n + 1], 4, false);
    s.finish_from(first, Finish::Housing, |_| 0.0);
}

/// What of the drivetrain stands still: the bottom bracket's cups, the
/// chain, the derailleurs with their cables, the chain guard (the bike's
/// own node).
pub(super) fn fixed(p: &mut Parts, d: &Design, kit: &Kit, f: &Frame, shape: &FrameShape) {
    // The cups beside the shell.
    let r = shape.lines.shell - 0.0012;
    for s in [-1.0f32, 1.0] {
        lathe(
            p.slot("metal"),
            f.bb + Vec3::X * s * 0.0350,
            Vec3::X * s,
            &[(0.0, r), (0.0062, r - 0.0006), (0.0062, 0.0118)],
            18,
        );
    }
    let way = chain(d, f);
    p.pen(Finish::Chain);
    links(p, &way, if d.folding { "metal" } else { "alloy" });
    p.pen(Finish::Own);
    if let Some(r) = derailleur(d, f) {
        super::derailleur::rear(p, kit, f, shape, &r, &way);
    } else {
        guard(p, d, f);
    }
    if d.rings.1.is_some() {
        front(p, d, kit, f, shape);
    }
}

/// The front derailleur: its cage's two plates round the chain over the
/// large ring, held from the seat tube.
fn front(p: &mut Parts, d: &Design, kit: &Kit, f: &Frame, shape: &FrameShape) {
    let bb = side(f.bb);
    let r = pitch_radius(ring_teeth(d.rings.0)) + TIP;
    let (a0, a1) = (1.28f32, 2.12f32);
    let steps = 5;
    let arc = |lo: f32, hi: [f32; 3]| {
        let mut o = Vec::new();
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            o.push(bb + unit(a0 + (a1 - a0) * t) * (r + lo));
        }
        for i in (0..=steps).rev() {
            let t = i as f32 / steps as f32;
            // Low at the nose, high in the middle, falling to the tail.
            let h = if t < 0.4 {
                hi[0] + (hi[1] - hi[0]) * (t / 0.4)
            } else {
                hi[1] + (hi[2] - hi[1]) * ((t - 0.4) / 0.6)
            };
            o.push(bb + unit(a0 + (a1 - a0) * t) * (r + h));
        }
        o
    };
    for (x, lo, hi) in [
        ([0.0556, 0.0570], 0.0028, [0.0125, 0.0190, 0.0150]),
        ([0.0436, 0.0450], 0.0028, [0.0150, 0.0230, 0.0170]),
    ] {
        plate(
            p.slot("metal"),
            Place::side(Vec3::ZERO),
            &arc(lo, hi),
            &[],
            x,
            [Face::Sharp; 2],
        );
    }
    // The plates' bridge at the tail, over the chain.
    let tail = bb + unit(a1 - 0.03) * (r + 0.0135);
    p.slot("metal")
        .tube(at(tail, 0.0440), at(tail, 0.0566), 0.0022, 0.0022, 6, false);
    // The body from the seat tube.
    let t = shape.seat_tube();
    let up = 0.150;
    let (c, _, _, s) = t.frame(up / t.length);
    let from = c + Vec3::X * (s.a * 0.35) + Vec3::Z * -0.002;
    let to = at(bb + unit(1.66) * (r + 0.0185), 0.0432);
    let big = if kit.electronic { 1.35 } else { 1.0 };
    let box_ = |a: f32, b: f32| oval(a * big, b * big, 3.2);
    cast(
        p,
        "component",
        Sweep {
            path: &[from, from.lerp(to, 0.5) + Vec3::Y * 0.004, to],
            front: Vec3::Y,
            secs: &[
                (0.0, box_(9.0, 11.0)),
                (0.5, box_(10.0, 9.0)),
                (1.0, box_(9.0, 5.5)),
            ],
            k: [0.0; 2],
        },
        8,
        3,
        0.0015,
    );
}

/// How far the chain guard's rear part stays over the chain stay's line
/// (its half thickness and some air).
const OVER_STAY: f32 = 0.0130;

/// The folding bike's chain guard: a plate over the ring and the chain's
/// upper run, open below. The drive side's chain stay starts behind the
/// plate, beside the bracket, and ends in front of it, at the axle: from
/// where it would cross the plate, the guard's lower edge runs over it.
fn guard(p: &mut Parts, d: &Design, f: &Frame) {
    let (bb, hub) = (side(f.bb), side(f.rear_hub));
    let r = pitch_radius(ring_teeth(d.rings.0)) + 0.0085;
    let (_, cog) = chain_cog(d);
    let whole = band(&[(bb, r), (hub, cog + 0.0110)], 0.16);
    // Its lower edge, from the front: under the ring's front, over the
    // stay, over the hub.
    let over_stay = |x: f32| hub.lerp(bb, x / (bb.x - hub.x)) + Vec2::Y * OVER_STAY;
    let edge = [
        bb + Vec2::new(0.094, -0.048),
        over_stay(0.300),
        over_stay(-0.060),
    ];
    let over = |q: Vec2| {
        let above = |a: Vec2, b: Vec2| -(b - a).normalize().perp_dot(q - a);
        above(edge[0], edge[1]).max(above(edge[1], edge[2]))
    };
    let n = whole.len();
    let mut outline = Vec::new();
    for i in 0..n {
        let (q, next) = (whole[i], whole[(i + 1) % n]);
        let (u, v) = (over(q), over(next));
        if u > 0.0 {
            outline.push(q);
        }
        if (u > 0.0) != (v > 0.0) {
            let cut = q + (next - q) * (u / (u - v));
            outline.push(cut);
            if u > 0.0 {
                // From the rear end along the lower edge to its bend.
                let bend = rounded(&[(cut, 0.0, 1), (edge[1], 0.090, 5), (edge[0], 0.0, 1)]);
                outline.extend(&bend[1..bend.len() - 1]);
            }
        }
    }
    // Between the lower edge and the upper one, along the chain.
    let middle = |x: f32| {
        let up = (bb.y + r - hub.y - cog - 0.0110) / (bb.x - hub.x);
        let top = hub.y + cog + 0.0110 + up * x;
        Vec2::new(hub.x + x, 0.5 * (over_stay(x).y + top))
    };
    let (from, to) = (middle(0.150), middle(0.235));
    let across = (to - from).normalize().perp() * 0.0035;
    let slot = rounded(&[
        (from - across, 0.003, 3),
        (to - across, 0.003, 3),
        (to + across, 0.003, 3),
        (from + across, 0.003, 3),
    ]);
    plate(
        p.slot("chrome"),
        Place::side(Vec3::ZERO),
        &outline,
        &[slot, circle(bb, GUARD_HOLE, 24)],
        GUARD_X,
        [Face::Sharp, Face::Bevel(0.0014)],
    );
    // Held at the bracket and at the stay.
    for q in [bb + unit(2.0) * 0.5 * r, middle(0.085)] {
        screw(p.slot("metal"), at(q, GUARD_X[1]), Vec3::X, 0.0046, 0.0014);
    }
}

/// The guard's two faces (m from the bike's middle), and its hole round
/// the crank's axle.
const GUARD_X: [f32; 2] = [0.0558, 0.0578];
const GUARD_HOLE: f32 = 0.0225;

#[cfg(test)]
pub(super) mod tests {
    use ocw_core::ProfileId;

    use super::super::{CRANK, Level, VARIANTS, build_close, configure, design, frame};
    use super::*;
    use crate::model::Model;
    use crate::pose::RiderRig;
    use crate::rider;

    /// The eight bikes: the profiles', and the "newk it" bike.
    pub fn eight() -> Vec<(String, ProfileId, Vec<&'static str>)> {
        let mut v: Vec<_> = ProfileId::ALL
            .into_iter()
            .map(|p| (format!("{p:?}"), p, vec![]))
            .collect();
        v.push((
            "newkit".into(),
            ProfileId::RoadAero,
            vec![crate::livery::FRAME_VARIANT],
        ));
        v
    }

    fn rig() -> (Model, RiderRig) {
        let r = rider::build(rider::Detail::High);
        let rig = RiderRig::from_model(&r).unwrap();
        (r, rig)
    }

    /// The chain runs on the pitch circles of the ring, the cog and the
    /// pulleys (to 1 mm) and touches nothing else of them; its links are a
    /// pitch long, an even number of them; it wraps every wheel.
    #[test]
    fn the_chain_runs_on_the_pitch_circles() {
        let (_, rig) = rig();
        for (name, profile, v) in eight() {
            let (d, _) = configure(profile, &v);
            let f = Frame::new(&design(profile), &rig);
            let way = chain(&d, &f);
            let pins = way.pins();
            let n = pins.len();
            assert!(n.is_multiple_of(2) && (70..130).contains(&n), "{name}: {n}");
            assert_eq!(way.sprockets.len(), if d.folding { 2 } else { 4 });
            let mut on = vec![0usize; way.sprockets.len()];
            for i in 0..n {
                let (a, b) = (pins[i], pins[(i + 1) % n]);
                let l = a.distance(b);
                assert!((l / CHAIN_PITCH - 1.0).abs() < 0.03, "{name}: a link {l}");
                for q in [a, a.lerp(b, 0.5)] {
                    for (k, s) in way.sprockets.iter().enumerate() {
                        let r = side(q).distance(s.c) - s.r;
                        assert!(r > -0.001, "{name}: {r} into wheel {k}");
                        if r < 2e-5 && q == a {
                            on[k] += 1;
                            assert!((q.x - s.x).abs() < 0.0015, "{name}: beside wheel {k}");
                        }
                    }
                }
            }
            println!("{name}: {n} links, on the wheels {on:?}");
            assert!(on.iter().all(|c| *c >= 2), "{name}: {on:?}");
            assert!(on[0] >= 14, "{name}: round the ring {on:?}");
            // The ring's and the cog's circles are the design's, the
            // cassette's own.
            assert!((way.sprockets[0].r - d.rings.0).abs() < 0.0025, "{name}");
            let (x, r) = chain_cog(&d);
            let cog = way.sprockets.last().unwrap();
            assert!((cog.r - r).abs() < 1e-5 && cog.x == x, "{name}");
        }
    }

    /// The chain and the derailleurs keep clear of the frame.
    #[test]
    fn the_chain_clears_the_frame() {
        let (_, rig) = rig();
        for (name, profile, v) in eight() {
            let (d, kit) = configure(profile, &v);
            let f = Frame::new(&design(profile), &rig);
            let shape = FrameShape::new(frame::lines(profile, kit.newkit_frame), &d, &f);
            let mut near = (f32::MAX, Vec3::ZERO);
            for q in chain(&d, &f).pins() {
                let e = shape.frame.distance(q) - 0.0042;
                if e < near.0 {
                    near = (e, q);
                }
            }
            println!(
                "{name}: chain {:.1} mm from the frame at {}",
                near.0 * 1e3,
                near.1
            );
            assert!(near.0 > 0.002, "{name}: {near:?}");
        }
    }

    /// Regression (the review of the bikes): the folding bike's drive side
    /// chain stay went through its chain guard and ended in the plate in a
    /// point. The guard keeps clear of the whole frame, of the chain and –
    /// all the way round – of the cranks.
    #[test]
    fn the_chain_guard_goes_through_nothing() {
        let (r, rig) = rig();
        let profile = ProfileId::Folding;
        let (d, kit) = configure(profile, &[]);
        let f = Frame::new(&design(profile), &rig);
        let shape = FrameShape::new(frame::lines(profile, kit.newkit_frame), &d, &f);
        let samples = |positions: &[Vec3], indices: &[u32]| -> Vec<Vec3> {
            let mut out = Vec::new();
            for t in indices.chunks(3) {
                let [a, b, c] = [0, 1, 2].map(|k| positions[t[k] as usize]);
                let long = a.distance(b).max(b.distance(c)).max(c.distance(a));
                let n = (long / 0.0015).ceil().max(1.0) as usize;
                for i in 0..=n {
                    for j in 0..=n - i {
                        let (u, v) = (i as f32 / n as f32, j as f32 / n as f32);
                        out.push(a + (b - a) * u + (c - a) * v);
                    }
                }
            }
            out
        };
        let mut p = Parts::new();
        guard(&mut p, &d, &f);
        let plate = p.slot("chrome");
        let plate = samples(&plate.positions, &plate.indices);
        let mut near = (f32::MAX, Vec3::ZERO);
        for q in &plate {
            let e = shape.frame.distance(*q);
            if e < near.0 {
                near = (e, *q);
            }
        }
        println!("frame {:.1} mm from the guard at {}", near.0 * 1e3, near.1);
        let pins = chain(&d, &f).pins();
        let links = pins
            .iter()
            .flat_map(|c| plate.iter().map(move |q| c.distance(*q)))
            .fold(f32::MAX, f32::min);
        println!("chain's middle {:.1} mm from the guard", links * 1e3);
        // The cranks sweep a turned body: only distance and side count.
        let m = build_close(profile, &r, &[]);
        let node = m.node(&crate::model::close_name(CRANK)).unwrap();
        let ring = |q: Vec3| q.y.hypot_st(q.z);
        let cranks: Vec<Vec2> = m.nodes[node]
            .primitives
            .iter()
            .flat_map(|p| {
                let v: Vec<Vec3> = p.positions.iter().map(|q| Vec3::from(*q)).collect();
                samples(&v, &p.indices)
            })
            .map(|q| Vec2::new(ring(q), q.x))
            .filter(|q| (GUARD_X[0] - 0.004..GUARD_X[1] + 0.004).contains(&q.y))
            .collect();
        let turning: Vec<Vec2> = plate
            .iter()
            .step_by(3)
            .map(|q| Vec2::new(ring(*q - f.bb), q.x))
            .collect();
        let crank = cranks
            .iter()
            .flat_map(|c| turning.iter().map(move |q| (c.distance(*q), *c)))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap();
        println!(
            "cranks {:.2} mm from the guard at {}",
            crank.0 * 1e3,
            crank.1
        );
        assert!(near.0 > 0.0015, "the frame: {near:?}");
        assert!(links > 0.0045, "the chain: {links}");
        assert!(crank.0 > 0.0012, "the cranks: {crank:?}");
    }

    /// The cranks pass the chain stays with 4 mm to spare, all the way
    /// round.
    #[test]
    fn the_cranks_pass_the_chain_stays() {
        let (r, rig) = rig();
        for (name, profile, v) in eight() {
            let (d, kit) = configure(profile, &v);
            let f = Frame::new(&design(profile), &rig);
            let shape = FrameShape::new(frame::lines(profile, kit.newkit_frame), &d, &f);
            let m = build_close(profile, &r, &v);
            let node = m.node(&crate::model::close_name(CRANK)).unwrap();
            let mut near = f32::MAX;
            for q in m.nodes[node].primitives.iter().flat_map(|p| &p.positions) {
                let q = Vec3::from(*q);
                // The arms (the rings stand between them and the stays).
                if q.x.abs() < 0.0600 || q.y.hypot_st(q.z) < 0.030 {
                    continue;
                }
                for k in 0..48 {
                    let turned = glam::Quat::from_rotation_x(k as f32 / 48.0 * TAU) * q;
                    for stay in shape.chain_stays() {
                        near = near.min(stay.distance(f.bb + turned).0);
                    }
                }
            }
            println!("{name}: cranks {:.1} mm from the chain stays", near * 1e3);
            assert!(near > 0.004, "{name}: {near}");
        }
    }

    /// The drivetrain and the brakes keep to their share of a close bike,
    /// whatever is fitted.
    #[test]
    fn the_drivetrain_and_the_brakes_keep_their_share() {
        let (_, rig) = rig();
        let mut worst: Vec<(usize, String)> = Vec::new();
        for (name, profile, own) in eight() {
            let mut fits: Vec<Option<&str>> = vec![None];
            fits.extend(
                VARIANTS
                    .iter()
                    .filter(|v| {
                        v.fits.contains(&profile.bike())
                            && matches!(v.slot, "groupset" | "crankset" | "wheels" | "tyres")
                    })
                    .map(|v| Some(v.id)),
            );
            for fit in fits {
                let mut v = own.clone();
                v.extend(fit);
                let (d, kit) = configure(profile, &v);
                let f = Frame::new(&design(profile), &rig);
                let shape = FrameShape::new(frame::lines(profile, kit.newkit_frame), &d, &f);
                let count = |b: &dyn Fn(&mut Parts)| {
                    let mut p = Parts::new();
                    b(&mut p);
                    p.triangles()
                };
                let cranks = count(&|p| crank(p, &d, &kit, &f));
                let still = count(&|p| fixed(p, &d, &kit, &f, &shape));
                let brakes =
                    count(&|p| super::super::brakes::build(p, &d, &kit, &f, &shape, "frame"));
                let all = cranks + still + brakes;
                println!(
                    "{name} {fit:?}: cranks {cranks}, chain and derailleurs {still}, brakes {brakes} = {all}"
                );
                worst.push((all, format!("{name} {fit:?}: {all}")));
            }
        }
        let _ = Level::Close;
        let (all, what) = worst.into_iter().max().expect("some bikes");
        assert!(all <= 6_500, "{what}");
    }

    /// Each groupset and crankset differs from the stock one close by: in
    /// its shapes or in its materials.
    #[test]
    fn fitted_drivetrains_can_be_told_apart() {
        let (r, _) = rig();
        let looks = |profile: ProfileId, v: &[&str]| -> Vec<(String, usize)> {
            let m = build_close(profile, &r, v);
            let mut out: Vec<(String, usize)> = m
                .nodes
                .iter()
                .flat_map(|n| {
                    n.primitives.iter().map(|p| {
                        (
                            format!("{} {}", n.name, m.materials[p.material].name),
                            p.indices.len(),
                        )
                    })
                })
                .collect();
            out.sort();
            out
        };
        for profile in ProfileId::ALL {
            let mut seen = vec![("stock".to_string(), looks(profile, &[]))];
            for v in VARIANTS.iter().filter(|v| {
                v.fits.contains(&profile.bike()) && matches!(v.slot, "groupset" | "crankset")
            }) {
                let l = looks(profile, &[v.id]);
                for (other, o) in &seen {
                    // (The mechanical groupset is the stock one with its
                    // housings from the levers.)
                    assert!(l != *o, "{profile:?}: {} looks like {other}", v.id);
                }
                seen.push((v.id.into(), l));
            }
        }
    }
}
