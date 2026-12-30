//! Wheels and tyres (the realism plan's bikes, stage BK1; spec 14 Phase
//! 15, *Realistic bikes*): every part is turned from a profile table or
//! cut from an outline, at the level of detail asked for – the same curves
//! with fewer sides and stations at the group level ([`Level`]).
//!
//! - **Tyre:** a casing wider than the rim, seated between the rim's hooks
//!   (its beads end inside the rim, it is closed underneath). The tread
//!   keeps the outline the bikes always had: the wheel radius at the crown
//!   and the crown's curvature ([`super::tyre_crown`]: the line a leaning
//!   bike rolls about), so the tyre touches the road where it did. Knobby
//!   tyres carry blocks in rows at the close level; the group level is
//!   their smooth envelope.
//! - **Rim:** a section by depth – hook, shoulder, a straight side wall,
//!   a round spoke bed – closed under the tyre; the "newk it" words lie on
//!   the straight wall ([`crate::livery::rim_wall`]).
//! - **Spokes** laced two-cross from holes in the hub flanges (leading
//!   and trailing spokes on either side of the flange) to nipples in the
//!   spoke bed; the three-spoke wheel's airfoil spokes; the disc as a lens.
//! - **Hub:** shell, flanges, end caps and the rotor's lock ring in one
//!   turned profile; the rear hub's drive-side flange stands inboard of
//!   the cassette.
//! - **Rotor:** a braking band with cut-outs on swept arms round a carrier.
//! - **Cassette:** stepped cogs with their teeth on a body.
//! - **Valve.**
//!
//! Everything is generic and our own: no maker's part is copied.

use std::f32::consts::{PI, TAU};

use glam::{Vec2, Vec3};

use super::{Design, Kit, Level, Wheel};
use crate::finish::Finish;
use crate::mesh::{Parts, Shape};
use crate::stable::Stable;

/// Where the hub flanges stand on the axle (m from the wheel's middle; x:
/// the drive side is +): the front wheel's either side, the rear wheel's
/// left one far out and its right one inboard of the cassette (the dish).
pub const FLANGE_X_FRONT: [f32; 2] = [-0.032, 0.032];
pub const FLANGE_X_REAR: [f32; 2] = [-0.032, 0.019];
/// How far inside a flange's edge its spoke holes are (m).
const FLANGE_HOLES: f32 = 0.0034;
/// How high the hub's bearing caps are, and how far short of the fork's
/// ends and the dropouts they stop (m).
const HUB_CAP: f32 = 0.0118;
/// The brake rotor's plane on the axle (m; the non-drive side).
pub const ROTOR_X: f32 = -0.048;
/// The chain's pitch (m): the cogs' teeth are this far apart.
pub use crate::finish::CHAIN_PITCH;
/// Where the cassette's largest cog stands on the axle and how far apart
/// the cogs are (m); a cog's thickness.
const CASSETTE_X: f32 = 0.027;
const COG_THICKNESS: f32 = 0.0017;
/// A cog's teeth: how far a tip stands over the chain's pitch circle and
/// the valley's floor lies under it (m), and half that floor's share of
/// the pitch: wide round valleys, small teeth between them.
const TOOTH: [f32; 2] = [0.0014, 0.0018];
const VALLEY: f32 = 0.24;
/// How wide the bright ring under a cog's teeth is; inside it the dark
/// carrier shows (m).
const COG_RING: f32 = 0.0024;
/// The rim hooks' thickness and how far they stand over the tyre's bead.
const HOOK: f32 = 0.0026;
const HOOK_LIP: f32 = 0.0012;
/// The rim shoulder's corner radius.
const SHOULDER: f32 = 0.0012;
/// Knobs lower than this are drawn, not built (m).
const MIN_KNOB: f32 = 0.0015;
/// Knobs are built this high at most (m): the casing follows the tread's
/// envelope that far below it, so the group level's smooth tyre differs
/// from the close one by no more.
const MAX_KNOB: f32 = 0.004;

/// The measures of a wheel's section (m; radii about the axle).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measures {
    /// The tyre's outer radius (the tread's tips).
    pub radius: f32,
    /// Half the tyre's width.
    pub half_width: f32,
    /// The centre of the tyre's section.
    pub centre: f32,
    /// The tread envelope's radial half-axis (above the centre): the
    /// knobs' tips, and the whole tread of a slick or a group-level tyre.
    pub tread: f32,
    /// The casing's radial half-axis between the knobs (= `tread` on a
    /// tyre whose knobs are not built).
    pub casing: f32,
    /// Half the rim's width outside and between its hooks.
    pub rim_half: f32,
    pub bead_half: f32,
    /// Where the tyre's beads sit and the top of the rim's hooks.
    pub bead: f32,
    pub rim_top: f32,
    /// The spoke bed: the rim's innermost radius.
    pub rim_nose: f32,
    /// The straight side wall: its top (x, r) below the shoulder and its
    /// foot where the round spoke bed begins.
    pub wall_top: Vec2,
    pub wall_foot: Vec2,
    /// The spoke bed's radius of curvature and the centre of its arc.
    pub nose_r: f32,
    pub nose_centre: f32,
    /// The angle (from the hub-ward direction, at the arc's centre) at
    /// which the side wall leaves the spoke bed's arc.
    pub nose_from: f32,
}

impl Measures {
    /// The angle round the tyre's section from the crown (rad, 0 … π) of a
    /// point about the hub: what [`Measures::section`] is given (with the
    /// same `b`).
    fn angle(&self, v: Vec3, b: f32) -> f32 {
        let y = v.with_x(0.0).length() - self.centre;
        let radial = if y >= 0.0 { b } else { self.half_width };
        (v.x.abs() / self.half_width).atan2_st(y / radial)
    }

    pub fn new(d: &Design) -> Self {
        let radius = d.wheel_radius;
        let a = d.tyre * 0.5;
        let tread = a * (1.0 + d.knobs);
        let knob = a * d.knobs;
        let casing = if knob >= MIN_KNOB {
            tread - knob.min(MAX_KNOB)
        } else {
            tread
        };
        let centre = radius - tread;
        let rim_half = d.rim_width * 0.5;
        let bead_half = (rim_half - HOOK.min(rim_half * 0.25)).min(a * 0.9);
        let bead = centre - (a * a - bead_half * bead_half).sqrt();
        let rim_top = bead + HOOK_LIP;
        // As deep as the plain rims were: the spoke bed where their inner
        // face was.
        let rim_nose = radius - d.tyre - d.rim_depth;
        let depth = rim_top - rim_nose;
        // The spoke bed is narrower the deeper the rim.
        let q = if depth >= 0.045 {
            0.60
        } else if depth >= 0.030 {
            0.58
        } else {
            0.52
        };
        let nose_r = (rim_half * q).min(depth * 0.4);
        let nose_centre = rim_nose + nose_r;
        let wall_top = Vec2::new(rim_half, rim_top - SHOULDER);
        // The tangent from the wall's top to the spoke bed's arc.
        let v = wall_top - Vec2::new(0.0, nose_centre);
        let dist = v.length();
        // Angles from the outward radial direction towards +x.
        let beta = v.x.atan2_st(v.y);
        let gamma = (nose_r / dist).clamp(-1.0, 1.0).acos_st();
        let at = beta + gamma;
        let wall_foot = Vec2::new(nose_r * at.sin(), nose_centre + nose_r * at.cos());
        Self {
            radius,
            half_width: a,
            centre,
            tread,
            casing,
            rim_half,
            bead_half,
            bead,
            rim_top,
            rim_nose,
            wall_top,
            wall_foot,
            nose_r,
            nose_centre,
            nose_from: PI - at,
        }
    }

    /// Whether the tread's knobs are built as blocks at the close level.
    pub fn knobby(&self) -> bool {
        self.tread - self.casing >= MIN_KNOB
    }

    /// The angle (from the crown, rad) at which the tyre's beads sit
    /// between the rim's hooks.
    pub fn bead_angle(&self) -> f32 {
        PI - (self.bead_half / self.half_width).asin_st()
    }

    /// A point of the tyre's section at `theta` from the crown (rad;
    /// positive towards +x) with the radial half-axis `b` above the
    /// section's middle: (x, r).
    pub fn section(&self, theta: f32, b: f32) -> Vec2 {
        let radial = if theta.abs() <= PI * 0.5 {
            b
        } else {
            self.half_width
        };
        Vec2::new(
            self.half_width * theta.sin(),
            self.centre + radial * theta.cos(),
        )
    }
}

/// How finely a wheel is built at a level.
#[derive(Debug, Clone, Copy)]
struct Res {
    /// Segments round the tyre; of its section from the crown to the
    /// shoulder (each side) and on to the bead.
    tyre_segs: u32,
    tread_half: u32,
    wall: u32,
    rim_segs: u32,
    /// Segments of the rim's shoulder corner and of half the spoke bed.
    shoulder: u32,
    nose: u32,
    spoke_sides: u32,
    spoke_r: f32,
    nipples: bool,
    hub_sides: u32,
    /// The braking band's columns round the rotor.
    rotor_cols: u32,
    /// Teeth on the cogs, the valve, blocks on knobby tyres, the hub's
    /// finer profile.
    fine: bool,
    /// The tyre closed under its beads.
    under_beads: bool,
}

fn res(level: Level, m: &Measures) -> Res {
    match level {
        Level::Close => Res {
            // A knobby tyre's outline is its blocks: the casing between
            // them is coarser, the more the deeper the tread.
            tyre_segs: if !m.knobby() {
                88
            } else if m.tread - m.casing >= MAX_KNOB {
                52
            } else {
                64
            },
            tread_half: if !m.knobby() {
                4
            } else if m.tread - m.casing >= MAX_KNOB {
                3
            } else {
                4
            },
            // (A knobby tyre's side wall is short.)
            wall: if m.knobby() { 1 } else { 2 },
            // (A knobby tyre stands over the rim's edge.)
            rim_segs: if m.knobby() { 48 } else { 54 },
            shoulder: 2,
            nose: 2,
            spoke_sides: 4,
            spoke_r: 0.0011,
            nipples: true,
            hub_sides: 16,
            rotor_cols: 42,
            fine: true,
            under_beads: false,
        },
        // The far level is the plain wheel of `bikes::wheel_far`.
        Level::Group | Level::Far => Res {
            tyre_segs: 48,
            tread_half: if m.half_width >= 0.018 { 4 } else { 3 },
            wall: 1,
            rim_segs: 40,
            shoulder: 1,
            nose: 1,
            spoke_sides: 3,
            spoke_r: 0.0014,
            nipples: false,
            hub_sides: 8,
            rotor_cols: 24,
            fine: false,
            under_beads: false,
        },
    }
}

/// A point of a turned profile: `x` along the axle, `r` from it; `sharp`
/// makes a crease there (a corner), else the surface is smooth through it.
#[derive(Debug, Clone, Copy)]
pub struct Pt {
    pub x: f32,
    pub r: f32,
    pub sharp: bool,
}

/// A smooth point of a profile.
pub fn pt(x: f32, r: f32) -> Pt {
    Pt { x, r, sharp: false }
}

/// A corner of a profile.
pub fn corner(x: f32, r: f32) -> Pt {
    Pt { x, r, sharp: true }
}

/// A ring of a turned surface: where (x, r) and its normal in the
/// profile's plane (along x, along r).
#[derive(Debug, Clone, Copy)]
pub struct Row {
    pub x: f32,
    pub r: f32,
    pub n: Vec2,
}

/// The rings of a profile, in runs that are smooth inside and meet in a
/// crease at every corner. The profile runs with the outside on its right
/// (up the +x side of a tyre, over its crown towards −x): the normals
/// point there, from the curve itself (the mean of the two segments at a
/// point).
pub fn strips(pts: &[Pt]) -> Vec<Vec<Row>> {
    let normal = |a: &Pt, b: &Pt| Vec2::new(b.r - a.r, a.x - b.x).normalize_or_zero();
    let seg: Vec<Vec2> = pts.windows(2).map(|w| normal(&w[0], &w[1])).collect();
    let mut out: Vec<Vec<Row>> = Vec::new();
    let mut run: Vec<Row> = Vec::new();
    for (i, p) in pts.iter().enumerate() {
        let before = i.checked_sub(1).map(|k| seg[k]);
        let after = seg.get(i).copied();
        let row = |n: Vec2| Row { x: p.x, r: p.r, n };
        match (before, after) {
            (None, Some(n)) => run.push(row(n)),
            (Some(n), None) => run.push(row(n)),
            (Some(a), Some(b)) if p.sharp => {
                run.push(row(a));
                out.push(std::mem::take(&mut run));
                run.push(row(b));
            }
            (Some(a), Some(b)) => run.push(row((a + b).normalize_or(a))),
            (None, None) => {}
        }
    }
    if run.len() > 1 {
        out.push(run);
    }
    out
}

/// The direction of angle `phi` round the axle (0: straight up, positive
/// towards the rear, +Z).
fn dir(phi: f32) -> Vec3 {
    Vec3::new(0.0, phi.cos(), phi.sin())
}

/// Turns a run of rings about the axle through `hub` (along X) in `segs`
/// segments, facing where the rings' normals point.
pub fn turn_strip(s: &mut Shape, hub: Vec3, rows: &[Row], segs: u32) {
    if rows.len() < 2 {
        return;
    }
    let base = s.positions.len() as u32;
    for row in rows {
        for k in 0..segs {
            let e = dir(k as f32 / segs as f32 * TAU);
            s.positions.push(hub + Vec3::X * row.x + e * row.r);
            s.normals
                .push((Vec3::X * row.n.x + e * row.n.y).normalize_or(Vec3::X));
        }
    }
    for i in 0..rows.len() as u32 - 1 {
        // On the axle a ring is one point: its triangles there are none.
        let (on_a, on_b) = (rows[i as usize].r <= 1e-6, rows[i as usize + 1].r <= 1e-6);
        for k in 0..segs {
            let k1 = (k + 1) % segs;
            let (a0, a1) = (base + i * segs + k, base + i * segs + k1);
            let (b0, b1) = (a0 + segs, a1 + segs);
            if !on_a {
                s.indices.extend([a0, b0, a1]);
            }
            if !on_b {
                s.indices.extend([b0, b1, a1]);
            }
        }
    }
}

/// Turns a whole profile ([`strips`], [`turn_strip`]).
pub fn turn(s: &mut Shape, hub: Vec3, pts: &[Pt], segs: u32) {
    for run in strips(pts) {
        turn_strip(s, hub, &run, segs);
    }
}

/// Turns the outline of a solid round the axle (a hub, a cassette, an
/// axle's end), whichever way it runs: its outside is the side away from
/// the axle.
pub fn turn_solid(s: &mut Shape, hub: Vec3, pts: &[Pt], segs: u32) {
    let along: f32 = pts
        .windows(2)
        .map(|w| (w[1].x - w[0].x) * (w[0].r + w[1].r))
        .sum();
    if along > 0.0 {
        let back: Vec<Pt> = pts.iter().rev().copied().collect();
        turn(s, hub, &back, segs);
    } else {
        turn(s, hub, pts, segs);
    }
}

/// One face of a flat ring in the plane `x` (facing along X by `face`,
/// ±1): between the radii `inner(k)` and `outer(k)` at each of `cols`
/// columns round the axle; `skip` leaves a column's piece out (a cut-out).
#[allow(clippy::too_many_arguments)]
fn ring_face(
    s: &mut Shape,
    hub: Vec3,
    x: f32,
    face: f32,
    cols: u32,
    inner: impl Fn(u32) -> f32,
    outer: impl Fn(u32) -> f32,
    skip: impl Fn(u32) -> bool,
) {
    let base = s.positions.len() as u32;
    for k in 0..cols {
        let e = dir(k as f32 / cols as f32 * TAU);
        for r in [inner(k), outer(k)] {
            s.positions.push(hub + Vec3::X * x + e * r);
            s.normals.push(Vec3::X * face);
        }
    }
    for k in 0..cols {
        if skip(k) {
            continue;
        }
        let k1 = (k + 1) % cols;
        let (i0, o0, i1, o1) = (
            base + 2 * k,
            base + 2 * k + 1,
            base + 2 * k1,
            base + 2 * k1 + 1,
        );
        if face > 0.0 {
            s.indices.extend([i0, o0, o1, i0, o1, i1]);
        } else {
            s.indices.extend([i0, o1, o0, i0, i1, o1]);
        }
    }
}

/// The angles (rad from the crown, descending from the +x bead to the −x
/// bead) of a tyre section's rings: `tread_half` steps from the crown to
/// `split` on each side and `wall` steps on to the bead. Each of `marks`
/// (where another colour begins) gets a ring: the nearest one is moved
/// onto it, or one is added where none is near.
fn section_angles(tread_half: u32, wall: u32, split: f32, bead: f32, marks: &[f32]) -> Vec<f32> {
    let mut half: Vec<(f32, bool)> = (0..=tread_half)
        .map(|i| split * i as f32 / tread_half as f32)
        .chain((1..=wall).map(|i| split + (bead - split) * i as f32 / wall as f32))
        .map(|t| (t, false))
        .collect();
    for mark in marks {
        let last = half.len() - 1;
        let nearest = (1..last)
            .filter(|i| !half[*i].1)
            .min_by(|a, b| {
                (half[*a].0 - mark)
                    .abs()
                    .total_cmp(&(half[*b].0 - mark).abs())
            })
            .filter(|i| (half[*i].0 - mark).abs() < 16f32.to_radians());
        match nearest {
            Some(i) => half[i] = (*mark, true),
            None => half.push((*mark, true)),
        }
        half.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    half.iter()
        .rev()
        .map(|t| t.0)
        .chain(half.iter().skip(1).map(|t| -t.0))
        .collect()
}

/// The tyre: its section turned round the wheel, the side walls and a
/// stripe in their own slots, closed under the beads.
fn tyre(p: &mut Parts, d: &Design, kit: &Kit, m: &Measures, hub: Vec3, r: &Res, blocks: bool) {
    let main = if d.folding { "tyre_colour" } else { "tyre" };
    // Where another colour begins (angle from the crown) and its slot:
    // tan side walls from the shoulder down, the time-trial tyres' stripe
    // round the tyre's widest line.
    let wall_from = 62f32.to_radians();
    let stripe = (90f32.to_radians(), 104f32.to_radians());
    let mut marks = Vec::new();
    if d.skinwall {
        marks.push(wall_from);
    }
    if kit.tyre_stripe {
        marks.extend([stripe.0, stripe.1]);
    }
    let slot_at = |theta: f32| -> &'static str {
        let t = theta.abs();
        if kit.tyre_stripe && t > stripe.0 && t < stripe.1 {
            "decal"
        } else if d.skinwall && t > wall_from {
            "tyre_wall"
        } else {
            main
        }
    };
    let split = if r.wall > 1 { 100f32 } else { 90f32 }.to_radians();
    let angles = section_angles(r.tread_half, r.wall, split, m.bead_angle(), &marks);
    let b = if blocks { m.casing } else { m.tread };
    let pts: Vec<Pt> = angles
        .iter()
        .map(|t| {
            let q = m.section(*t, b);
            pt(q.x, q.y)
        })
        .collect();
    // One smooth run; cut where the slot changes (the rings there are in
    // both pieces, with the same normals: no crease).
    let rows = strips(&pts).swap_remove(0);
    let mut from = 0;
    for i in 1..rows.len() {
        let here = slot_at(0.5 * (angles[i - 1] + angles[i]));
        let next = (i + 1 < rows.len()).then(|| slot_at(0.5 * (angles[i] + angles[i + 1])));
        if next != Some(here) {
            let s = p.slot(here);
            let first = s.positions.len();
            turn_strip(s, hub, &rows[from..=i], r.tyre_segs);
            if here != "decal" {
                let trail = d.suspension || m.half_width > 0.024;
                let f = match (m.knobby(), blocks) {
                    (false, _) => Finish::Tyre,
                    (true, true) => Finish::Casing,
                    (true, false) if trail => Finish::KnobsDrawn,
                    (true, false) => Finish::CentreDrawn,
                };
                s.finish_from(first, f, |v| m.angle(v - hub, b));
            }
            from = i;
        }
    }
    // Closed under the beads, inside the rim, where nobody sees it (only
    // for the tests).
    if r.under_beads {
        let (first, last) = (pts[0], pts[pts.len() - 1]);
        turn(
            p.slot(main),
            hub,
            &[corner(last.x, last.r), corner(first.x, first.r)],
            r.tyre_segs,
        );
    }
    if blocks {
        let s = p.slot(main);
        let first = s.positions.len();
        knobs(s, d, m, hub);
        s.finish_from(first, Finish::Tyre, |_| 0.0);
    }
}

/// A row of tread blocks: `count` round the tyre, each from `from` to
/// `to` across the tread (rad from the crown) and `length` of its pitch
/// long, the row turned by `phase` of a pitch.
struct KnobRow {
    count: u32,
    from: f32,
    to: f32,
    length: f32,
    phase: f32,
}

/// The tread blocks of a knobby tyre: their tops on the tread's envelope
/// (the centre blocks' at the wheel radius), their feet on the casing.
fn knob_rows(d: &Design, m: &Measures) -> Vec<KnobRow> {
    let deg = |a: f32| a.to_radians();
    let round = TAU * m.radius;
    let both = |count: u32, from: f32, to: f32, length: f32, phase: f32| {
        [
            KnobRow {
                count,
                from: deg(from),
                to: deg(to),
                length,
                phase,
            },
            KnobRow {
                count,
                from: deg(-to),
                to: deg(-from),
                length,
                phase,
            },
        ]
    };
    let mut rows = Vec::new();
    if d.suspension || m.half_width > 0.024 {
        // A trail tread: a block on the centre line, a pair beside it half
        // a pitch on, tall shoulder blocks between them.
        let n = (round / 0.067).round() as u32;
        rows.push(KnobRow {
            count: n,
            from: deg(-12.0),
            to: deg(12.0),
            length: 0.34,
            phase: 0.0,
        });
        rows.extend(both(n, 14.0, 33.0, 0.34, 0.5));
        rows.extend(both(n, 42.0, 64.0, 0.42, 0.25));
    } else {
        // A gravel tread: low, close blocks down the middle, the
        // shoulders' file tread is drawn.
        let n = (round / 0.033).round() as u32;
        rows.push(KnobRow {
            count: n,
            from: deg(-17.0),
            to: deg(17.0),
            length: 0.56,
            phase: 0.0,
        });
    }
    rows
}

fn knobs(s: &mut Shape, d: &Design, m: &Measures, hub: Vec3) {
    let at = |theta: f32, b: f32, phi: f32| {
        let q = m.section(theta, b);
        hub + Vec3::X * q.x + dir(phi) * q.y
    };
    for row in knob_rows(d, m) {
        let pitch = TAU / row.count as f32;
        // Across the tread: the edges, and the centre line where the
        // block lies on it (its top reaches the wheel radius there).
        let mut across = vec![row.from];
        if row.from < 0.0 && row.to > 0.0 {
            across.push(0.0);
        }
        across.push(row.to);
        let n = across.len();
        // The feet stand a little wider than the tops (the blocks' draft).
        let (mid, half) = (0.5 * (row.from + row.to), 0.5 * (row.to - row.from));
        let foot = |theta: f32| mid + (theta - mid) * (1.0 + 0.0018 / (half * m.half_width));
        for k in 0..row.count {
            let centre = (k as f32 + row.phase) * pitch;
            let (p0, p1) = (
                centre - 0.5 * row.length * pitch,
                centre + 0.5 * row.length * pitch,
            );
            let (f0, f1) = (
                centre - 0.5 * (row.length + 0.07) * pitch,
                centre + 0.5 * (row.length + 0.07) * pitch,
            );
            // The top: flat, facing away from the axle.
            let top: Vec<Vec3> = across
                .iter()
                .flat_map(|t| [at(*t, m.tread, p0), at(*t, m.tread, p1)])
                .collect();
            let base = s.positions.len() as u32;
            // The envelope's normal in the block's middle.
            let up = (Vec3::X * (mid.sin() / m.half_width) + dir(centre) * (mid.cos() / m.tread))
                .normalize_or(dir(centre));
            s.positions.extend(&top);
            s.normals.extend(std::iter::repeat_n(up, top.len()));
            for i in 0..n as u32 - 1 {
                let (a, b, c, e) = (
                    base + 2 * i,
                    base + 2 * i + 1,
                    base + 2 * i + 2,
                    base + 2 * i + 3,
                );
                // Across grows towards +x; round grows towards the rear.
                s.indices.extend([a, b, c, b, e, c]);
            }
            // The sides: from the top's rim down to the feet.
            let rim: Vec<(f32, f32)> = (0..n)
                .map(|i| (across[i], p0))
                .chain((0..n).rev().map(|i| (across[i], p1)))
                .collect();
            let ring: Vec<Vec3> = rim.iter().map(|(t, ph)| at(*t, m.tread, *ph)).collect();
            let feet: Vec<Vec3> = rim
                .iter()
                .map(|(t, ph)| at(foot(*t), m.casing - 0.0011, if *ph == p0 { f0 } else { f1 }))
                .collect();
            let count = ring.len() as u32;
            let mut verts = ring;
            verts.extend(feet);
            // The rim runs towards +x on the front edge and back on the
            // rear one: its sides face out of the block.
            let tris: Vec<[u32; 3]> = (0..count)
                .flat_map(|i| {
                    let j = (i + 1) % count;
                    [[i, j, i + count], [j, j + count, i + count]]
                })
                .collect();
            s.add_smooth(&verts, &tris);
        }
    }
}

/// The rim's section from the −x hook over its outside to the +x hook
/// (the outside on the right), closed under the tyre: the hook's top, the
/// rounded shoulder, the straight side wall down to its foot, the round
/// spoke bed. A coarse rim (the group level) has neither hook nor round
/// shoulder, and its spoke bed is one point.
fn rim_profile(m: &Measures, r: &Res) -> Vec<Pt> {
    let hook = r.shoulder > 1;
    let side = |s: f32| -> Vec<Pt> {
        // From the top down to the spoke bed's middle on the side `s`.
        let mut v = Vec::new();
        if hook {
            // (Under a knobby tyre's belly nobody sees the edge's top.)
            if !m.knobby() || r.under_beads {
                v.push(corner(s * m.bead_half, m.rim_top));
            }
            // The shoulder's corner, rounded; the wall leaves it tangent.
            let c = Vec2::new(m.rim_half - SHOULDER, m.rim_top - SHOULDER);
            for i in 0..=r.shoulder {
                let a = i as f32 / r.shoulder as f32 * PI * 0.5;
                v.push(pt(s * (c.x + SHOULDER * a.sin()), c.y + SHOULDER * a.cos()));
            }
        } else {
            v.push(corner(s * m.rim_half, m.rim_top));
        }
        // (A one-point spoke bed keeps the wall flat, as the round one.)
        let foot = if r.nose > 1 { pt } else { corner };
        v.push(foot(s * m.wall_foot.x, m.wall_foot.y));
        for i in 1..r.nose {
            let a = m.nose_from * (1.0 - i as f32 / r.nose as f32);
            v.push(pt(
                s * m.nose_r * a.sin(),
                m.nose_centre - m.nose_r * a.cos(),
            ));
        }
        v
    };
    let mut pts = side(-1.0);
    pts.push(pt(0.0, m.rim_nose));
    pts.extend(side(1.0).into_iter().rev());
    // Across under the tyre, between the hooks: nobody sees it, the close
    // level leaves it out.
    if r.under_beads || !hook {
        let first = pts[0];
        pts.push(first);
    }
    pts
}

/// The lens of a disc wheel: from the −x hook down its face to the hub's
/// cap, up the other face, and closed under the tyre.
fn disc_profile(m: &Measures, r: &Res, cap_r: f32, cap_half: f32) -> Vec<Pt> {
    let side = |s: f32| -> Vec<Pt> {
        let mut v = Vec::new();
        if r.fine {
            v.push(corner(s * m.bead_half, m.rim_top));
        }
        v.push(corner(s * m.rim_half, m.rim_top));
        // A slightly swollen face: the lens.
        let stations = if r.fine { 4 } else { 1 };
        for i in 1..stations {
            let t = i as f32 / stations as f32;
            let radius = m.rim_top + (cap_r - m.rim_top) * t;
            let flat = m.rim_half + (cap_half - m.rim_half) * t;
            v.push(pt(s * (flat + 0.004 * (t * PI).sin()), radius));
        }
        v.push(corner(s * cap_half, cap_r));
        v
    };
    let mut pts = side(-1.0);
    pts.extend(side(1.0).into_iter().rev());
    let first = pts[0];
    pts.push(first);
    pts
}

/// The hub's profile from its −x end to its +x end (the outside on the
/// right): axle ends, bearing caps out to `caps` (left, right), the shell
/// between the flanges at `flanges` (their radius `flange`), and on a
/// disc-brake hub the rotor's lock ring; `fine` adds the shell's waist, the
/// caps' steps and the flanges' rounded edges. `drum`: a shell this thick
/// (a hub gear).
struct HubShape {
    flanges: [f32; 2],
    flange: f32,
    ends: [f32; 2],
    caps: [f32; 2],
    disc: bool,
    drum: Option<f32>,
}

fn hub_profile(h: &HubShape, fine: bool) -> Vec<Pt> {
    let [fl, fr] = h.flanges;
    let [el, er] = h.ends;
    let mut v = vec![corner(el, 0.0), corner(el, 0.007)];
    let cap = |x: f32, out: f32| {
        [
            corner(x, 0.007),
            corner(x, HUB_CAP - 0.0012),
            pt(x - out * 0.0012, HUB_CAP),
            corner(x - out * 0.0060, HUB_CAP),
        ]
    };
    if h.disc {
        // The lock ring beside the rotor's carrier.
        if fine {
            v.extend(cap(h.caps[0], -1.0));
        }
        v.extend([
            corner(ROTOR_X - 0.0035, if fine { HUB_CAP } else { 0.009 }),
            corner(ROTOR_X - 0.0035, 0.0195),
            corner(ROTOR_X + 0.0025, 0.0195),
            corner(ROTOR_X + 0.0025, 0.0135),
        ]);
    } else if fine {
        v.extend(cap(h.caps[0], -1.0));
        v.push(pt(fl - 0.006, 0.0135));
    } else {
        v.push(pt(fl - 0.008, 0.0105));
    }
    let shell = h.drum.unwrap_or(0.0145);
    let flange = |x: f32| {
        let (r, t) = (h.flange, 0.0016);
        if fine {
            // The edge rounded.
            vec![
                corner(x - t, shell),
                pt(x - t, r - 0.0012),
                pt(x, r),
                pt(x + t, r - 0.0012),
                corner(x + t, shell),
            ]
        } else {
            vec![
                corner(x - t, shell),
                corner(x - t, r),
                corner(x + t, r),
                corner(x + t, shell),
            ]
        }
    };
    v.extend(flange(fl));
    if fine {
        // The shell's waist between the flanges.
        let (a, b) = (fl + 0.0015, fr - 0.0015);
        v.push(pt(a + (b - a) * 0.5, h.drum.unwrap_or(0.0104)));
    }
    v.extend(flange(fr));
    if fine {
        v.push(pt(fr + 0.006, 0.0135));
        v.extend(cap(h.caps[1], 1.0).into_iter().rev());
    } else {
        v.push(pt(fr + 0.008, 0.0105));
    }
    v.extend([corner(er, 0.007), corner(er, 0.0)]);
    v
}

/// The outer radius of a hub's flanges (m): small on a front hub with rim
/// brakes, larger where a brake's or the chain's pull goes through the
/// spokes, largest round the folding bike's hub gear.
pub fn flange_r(d: &Design, rear: bool) -> f32 {
    match (rear, d.disc_brakes) {
        (true, _) if d.folding => 0.0330,
        (true, _) => 0.0240,
        (false, true) => 0.0225,
        (false, false) => 0.0185,
    }
}

/// The circle of a hub's spoke holes (m).
pub fn flange_holes_r(d: &Design, rear: bool) -> f32 {
    flange_r(d, rear) - FLANGE_HOLES
}

/// The cogs of a bike's cassette, the largest (nearest the spokes) first.
pub fn cogs(d: &Design) -> &'static [u32] {
    if d.folding {
        &[16]
    } else if d.suspension || d.knobs > 0.0 {
        // One chainring: a wide cassette.
        &[42, 36, 30, 25, 21, 18, 15, 13, 11]
    } else if d.bars == super::Bars::Aero {
        &[25, 23, 21, 19, 17, 15, 13, 12, 11]
    } else {
        &[30, 26, 23, 20, 17, 15, 13, 12, 11]
    }
}

/// The radius of the circle a chain's pins run on round a cog of `teeth`.
pub fn pitch_radius(teeth: u32) -> f32 {
    CHAIN_PITCH / (2.0 * (PI / teeth as f32).sin())
}

/// Where cog `i` of `n` stands on the axle (its middle plane).
pub fn cog_x(i: usize, n: usize) -> f32 {
    // They fill the freehub: nine, so that a gap a good way wider than a
    // cog is between two (eleven close ones read as one ragged cone).
    if n == 1 {
        // One gear: on the chain's line.
        return 0.045;
    }
    let step = 0.036 / (n - 1) as f32;
    CASSETTE_X + i as f32 * step
}

/// The cog the chain runs on in the models (the middle of the cassette):
/// (its place on the axle, its pitch radius).
pub fn chain_cog(d: &Design) -> (f32, f32) {
    let c = cogs(d);
    let i = c.len() / 2;
    (cog_x(i, c.len()), pitch_radius(c[i]))
}

/// The cassette: every cog a toothed plate (its teeth's outline, the
/// face towards the dropout) on a stepped body; at the group level a
/// stepped cone of the same radii.
fn cassette(s: &mut Shape, carrier: &mut Shape, d: &Design, hub: Vec3, fine: bool) {
    let c = cogs(d);
    let n = c.len();
    let tip = |t: u32| pitch_radius(t) + TOOTH[0];
    let root = |t: u32| pitch_radius(t) - TOOTH[1];
    // The lock ring's end.
    let end = cog_x(n - 1, n) + 0.0035;
    if n == 1 {
        // One gear: a cog on its carrier.
        let (x, r) = (
            cog_x(0, 1),
            if fine { root(c[0]) } else { pitch_radius(c[0]) },
        );
        turn_solid(
            s,
            hub,
            &[
                corner(x - 0.006, 0.014),
                corner(x - 0.001, 0.014),
                corner(x - 0.001, r),
                corner(x + 0.001, r),
                corner(x + 0.001, 0.014),
                corner(end, 0.014),
                corner(end, 0.009),
            ],
            if fine { 16 } else { 10 },
        );
    } else if !fine {
        // A cone through four of the cogs; the others are drawn on it, a
        // step of `along` 0.2 apart.
        let r = |i: usize| pitch_radius(c[i]) + 0.5 * TOOTH[0];
        let back = cog_x(0, n) - 0.001;
        let mut pts = vec![corner(back, 0.031), corner(back, r(0))];
        for i in [n / 3, 2 * n / 3, n - 1] {
            pts.push(pt(cog_x(i, n), r(i)));
        }
        pts.push(corner(end, 0.012));
        let first = s.positions.len();
        turn_solid(s, hub, &pts, 16);
        s.finish_from(first, Finish::CogsDrawn, |v| {
            let t = (v.x - hub.x - back) / (cog_x(n - 1, n) - back);
            t.max(0.0) * (n - 1) as f32 * crate::finish::COG_STEP
        });
        return;
    } else {
        // The body under the cogs, and the lock ring at its end.
        let mut body = vec![corner(cog_x(0, n), 0.031)];
        for (i, t) in c.iter().enumerate() {
            body.push(pt(cog_x(i, n), root(*t) - COG_RING));
        }
        turn_solid(carrier, hub, &body, 20);
        let mut body = vec![corner(end - 0.006, 0.0145)];
        body.extend([
            corner(end - 0.002, 0.0145),
            corner(end, 0.0145),
            corner(end, 0.009),
        ]);
        turn_solid(s, hub, &body, 14);
    }
    if !fine {
        return;
    }
    for (i, t) in c.iter().enumerate() {
        let t = *t;
        let first = s.positions.len();
        let x = cog_x(i, n);
        let (front, back) = (x + COG_THICKNESS * 0.5, x - COG_THICKNESS * 0.5);
        let step = TAU / t as f32;
        // Inside, the face reaches a little under the carrier's cone.
        let inner = (root(t) - COG_RING - 0.0018).max(0.0135);
        // The face towards the dropout: per tooth the two ends of the
        // valley the chain's roller sits in, the tip after it.
        let outline = [(-VALLEY, root(t)), (VALLEY, root(t)), (0.5, tip(t))];
        // Each cog turned a little on: their teeth stand in no rays.
        let from = i as f32 * 0.37;
        // Shaded as if turned: the teeth lean outwards, the ring inwards.
        let lean = |e: Vec3, by: f32| (Vec3::X + e * by).normalize();
        let base = s.positions.len() as u32;
        for k in 0..t {
            let phi = from + k as f32 * step;
            for (at, r) in outline {
                let e = dir(phi + at * step);
                s.positions.push(hub + Vec3::X * front + e * r);
                s.normals.push(lean(e, if at == 0.5 { 0.30 } else { 0.08 }));
            }
        }
        // (One point inside, under the next cog, for every three teeth.)
        let inside = s.positions.len() as u32;
        for k in (0..t).step_by(3) {
            let phi = from + k as f32 * step;
            s.positions.push(hub + Vec3::X * front + dir(phi) * inner);
            s.normals.push(lean(dir(phi), -0.35));
        }
        for k in 0..t {
            let k1 = (k + 1) % t;
            let (v0, a, b, v1) = (
                base + 3 * k,
                base + 3 * k + 1,
                base + 3 * k + 2,
                base + 3 * k1,
            );
            let (i0, i1) = (inside + k / 3, inside + k1 / 3);
            s.indices.extend([i0, v0, a, i0, a, v1, a, b, v1]);
            if i0 != i1 {
                s.indices.extend([i0, v1, i1]);
            }
        }
        // The teeth's edge: valley, tip, tip …
        let base = s.positions.len() as u32;
        let cols = 3 * t;
        for k in 0..cols {
            let (at, r) = outline[(k % 3) as usize];
            let e = dir(from + ((k / 3) as f32 + at) * step);
            for xx in [back, front] {
                s.positions.push(hub + Vec3::X * xx + e * r);
                s.normals.push(e);
            }
        }
        for k in 0..cols {
            let k1 = (k + 1) % cols;
            let (b0, f0, b1, f1) = (
                base + 2 * k,
                base + 2 * k + 1,
                base + 2 * k1,
                base + 2 * k1 + 1,
            );
            // (Between two cogs the valleys' floors are in the dark.)
            if k % 3 != 0 || i == 0 || n == 1 {
                s.indices.extend([b0, b1, f0, f0, b1, f1]);
            }
        }
        if i == 0 {
            // The largest cog's back, towards the spokes: its teeth, and the
            // plate down to the freehub's body.
            let base = s.positions.len() as u32;
            for k in 0..t {
                let phi = from + k as f32 * step;
                for (at, r) in outline {
                    s.positions
                        .push(hub + Vec3::X * back + dir(phi + at * step) * r);
                    s.normals.push(Vec3::NEG_X);
                }
            }
            let inside = s.positions.len() as u32;
            for k in (0..t).step_by(3) {
                let phi = from + k as f32 * step;
                s.positions.push(hub + Vec3::X * back + dir(phi) * 0.0125);
                s.normals.push(Vec3::NEG_X);
            }
            for k in 0..t {
                let k1 = (k + 1) % t;
                let (v0, v1) = (base + 3 * k, base + 3 * k1);
                let (a, b) = (v0 + 1, v0 + 2);
                let (i0, i1) = (inside + k / 3, inside + k1 / 3);
                s.indices.extend([i0, a, v0, i0, v1, a, a, v1, b]);
                if i0 != i1 {
                    s.indices.extend([i0, i1, v1]);
                }
            }
        }
        // (How far out on its ring: in between two cogs it is dark.)
        let (low, high) = (root(t) - COG_RING, tip(t));
        s.finish_from(first, Finish::Cog, |v| {
            let r = (v - hub).with_x(0.0).length();
            ((r - low) / (high - low)).clamp(0.0, 1.0)
        });
    }
}

/// The brake rotor's outer radius and its braking band's inner one (m).
pub fn rotor_band(d: &Design) -> [f32; 2] {
    let outer = if d.suspension { 0.090 } else { 0.080 };
    [outer, outer - crate::finish::ROTOR_BAND]
}

/// Half the brake rotor's thickness (m).
pub const ROTOR_HALF: f32 = 0.0009;

/// The brake rotor: a braking band on slim swept arms round a carrier, two
/// faces a plate's thickness apart. Close: drilled in slanted groups – a
/// round hole, a long one, a round one – and with the edges' thickness.
fn rotor(s: &mut Shape, d: &Design, hub: Vec3, r: &Res) {
    let [outer, band] = rotor_band(d);
    let carrier = (0.0200, 0.0275);
    const ARMS: usize = 6;
    // An arm's middle line: swept back on its way out.
    let sweep = |t: f32| 0.62 * t * t.sqrt();
    let steps = if r.fine { 3 } else { 1 };
    let half_arm = |t: f32| 0.0044 - 0.0014 * t;
    let polar = |phi: f32, r: f32| Vec2::new(-phi.sin(), phi.cos()) * r;
    if r.fine {
        // In the plane as the bike is seen from the drive side: right is
        // the front, the angle from the top to the rear.
        let ring = |r: f32, n: usize| -> Vec<Vec2> {
            (0..n)
                .map(|i| polar(i as f32 / n as f32 * TAU, r))
                .collect()
        };
        let mut holes = vec![ring(carrier.0, 18)];
        for a in 0..ARMS {
            // The window between this arm and the next.
            let (a0, a1) = (
                a as f32 / ARMS as f32 * TAU,
                (a + 1) as f32 / ARMS as f32 * TAU,
            );
            let edge = |from: f32, t: f32, side: f32| {
                let radius = carrier.1 + (band - carrier.1) * t;
                polar(from + sweep(t) + side * half_arm(t) / radius, radius)
            };
            let mut w: Vec<Vec2> = (0..=steps)
                .map(|i| edge(a0, i as f32 / steps as f32, 1.0))
                .collect();
            let (b0, b1) = (
                a0 + sweep(1.0) + half_arm(1.0) / band,
                a1 + sweep(1.0) - half_arm(1.0) / band,
            );
            for i in 1..4 {
                w.push(polar(b0 + (b1 - b0) * i as f32 / 4.0, band));
            }
            w.extend(
                (0..=steps)
                    .rev()
                    .map(|i| edge(a1, i as f32 / steps as f32, -1.0)),
            );
            let (c0, c1) = (
                a1 - half_arm(0.0) / carrier.1,
                a0 + half_arm(0.0) / carrier.1,
            );
            w.push(polar(0.5 * (c0 + c1), carrier.1));
            holes.push(w);
        }
        let windows = holes.len();
        const GROUPS: usize = 8;
        let mid = 0.5 * (outer + band);
        for g in 0..GROUPS {
            let from = g as f32 / GROUPS as f32 * TAU;
            // Along the band and across it (m), slanted.
            for (u, w, long) in [
                (-0.0085, -0.0036, 0.0),
                (0.0, 0.0, 0.0026),
                (0.0085, 0.0036, 0.0),
            ] {
                let at = mid + w;
                let c = polar(from + u / at, at);
                let along = {
                    let e = polar(from + u / at, 1.0);
                    (Vec2::new(-e.y, e.x) * 0.78 + e * 0.62).normalize()
                };
                let across = along.perp();
                let n = if long > 0.0 { 6 } else { 5 };
                holes.push(
                    (0..n)
                        .map(|i| {
                            let e = Vec2::from_angle((i as f32 + 0.5) / n as f32 * TAU) * 0.0021;
                            c + along * (e.x + long * e.x.signum()) + across * e.y
                        })
                        .collect(),
                );
            }
        }
        let place = super::plate::Place::side(hub + Vec3::X * ROTOR_X);
        super::plate::plate_open(
            s,
            place,
            &ring(outer, r.rotor_cols as usize),
            &holes,
            windows,
            [-ROTOR_HALF, ROTOR_HALF],
        );
        return;
    }
    let cols = r.rotor_cols;
    for face in [-1.0f32, 1.0] {
        let x = ROTOR_X + face * ROTOR_HALF;
        ring_face(s, hub, x, face, cols, |_| band, |_| outer, |_| false);
        ring_face(
            s,
            hub,
            x,
            face,
            8,
            |_| carrier.0,
            |_| carrier.1 + 0.0035,
            |_| false,
        );
        for arm in 0..ARMS {
            let a0 = arm as f32 / ARMS as f32 * TAU;
            let base = s.positions.len() as u32;
            for t in [0.0f32, 1.0] {
                let radius = carrier.1 + (band + 0.001 - carrier.1) * t;
                let w = half_arm(t) / radius;
                for edge in [-w, w] {
                    s.positions
                        .push(hub + Vec3::X * x + dir(a0 + sweep(t) + edge) * radius);
                    s.normals.push(Vec3::X * face);
                }
            }
            let (a, b, c, e) = (base, base + 1, base + 2, base + 3);
            if face > 0.0 {
                s.indices.extend([a, c, b, b, c, e]);
            } else {
                s.indices.extend([a, b, c, b, e, c]);
            }
        }
    }
    // The band's outer edge.
    let base = s.positions.len() as u32;
    for k in 0..cols {
        let e = dir(k as f32 / cols as f32 * TAU);
        for x in [ROTOR_X - ROTOR_HALF, ROTOR_X + ROTOR_HALF] {
            s.positions.push(hub + Vec3::X * x + e * outer);
            s.normals.push(e);
        }
    }
    for k in 0..cols {
        let k1 = (k + 1) % cols;
        let (a0, b0, a1, b1) = (
            base + 2 * k,
            base + 2 * k + 1,
            base + 2 * k1,
            base + 2 * k1 + 1,
        );
        s.indices.extend([a0, a1, b0, b0, a1, b1]);
    }
}

/// The angle a spoke leaves its flange hole ahead of or behind its hole
/// in the rim: two-cross lacing of `n` spokes.
pub fn cross_angle(n: u32) -> f32 {
    2.0 * TAU * 2.0 / n as f32
}

/// The two ends of spoke `k` of `n` (hub-local: at the flange hole, in
/// the spoke bed): the spokes alternate between the flanges round the
/// rim, and on each flange between leading and trailing (heads in, heads
/// out: a spoke stands on its side of the flange, so crossing spokes
/// pass each other).
pub fn spoke_ends(k: u32, n: u32, flanges: [f32; 2], holes: f32, m: &Measures) -> (Vec3, Vec3) {
    let side = (k % 2) as usize;
    let leading = (k / 2).is_multiple_of(2);
    // Half a hole's step round: the valve sits between two spokes.
    let phi = (k as f32 + 0.5) / n as f32 * TAU;
    let turn = if leading { 1.0 } else { -1.0 };
    let outside = if side == 0 { -1.0 } else { 1.0 };
    // Leading spokes on the flange's outside, trailing ones inside.
    let x = flanges[side] + outside * turn * 0.0022;
    let at_hub = Vec3::X * x + dir(phi + turn * cross_angle(n)) * holes;
    let at_rim = dir(phi) * (m.rim_nose + 0.0015);
    (at_hub, at_rim)
}

/// `covered`: the right flange is behind the cassette.
#[allow(clippy::too_many_arguments)]
fn spokes(
    s: &mut Shape,
    n: u32,
    flanges: [f32; 2],
    holes: f32,
    m: &Measures,
    hub: Vec3,
    r: &Res,
    covered: bool,
) {
    let first = s.positions.len();
    for k in 0..n {
        let (a, b) = spoke_ends(k, n, flanges, holes, m);
        s.tube(hub + a, hub + b, r.spoke_r, r.spoke_r, r.spoke_sides, false);
        if r.nipples {
            let along = (b - a).normalize();
            s.tube(
                hub + b - along * 0.011,
                hub + b,
                r.spoke_r + 0.0002,
                0.0021,
                4,
                false,
            );
            // Its head on the flange's other side, unless that is behind the
            // cassette's cone.
            if covered && k % 2 == 1 {
                continue;
            }
            let at = flanges[(k % 2) as usize];
            let out = Vec3::X * (at - a.x).signum();
            let u = a.with_x(0.0).normalize();
            let v = out.cross(u);
            let ring = [u, v, -u, -v].map(|e| hub + a.with_x(at) + out * 0.0014 + e * 0.0021);
            let tip = hub + a.with_x(at) + out * 0.0026;
            s.add_smooth(
                &[ring[0], ring[1], ring[2], ring[3], tip],
                &[[0, 1, 4], [1, 2, 4], [2, 3, 4], [3, 0, 4]],
            );
        }
    }
    s.finish_from(first, Finish::Spoke, |v| {
        (m.rim_nose - (v - hub).with_x(0.0).length()).max(0.0)
    });
}

/// Half the chord of a three-spoke wheel's spoke along its length, and
/// where its two fillets lie (m).
const BLADE: f32 = 0.030;
/// Two neighbouring spokes' outlines meet this far out along each spoke
/// (on the line half-way between them, 60° from both).
const BLADE_MEET: f32 = 0.030;
const BLADE_ROOT: f32 = 0.076;
/// The fillet into the rim: along the spoke and to each side.
const BLADE_RIM: Vec2 = Vec2::new(0.050, 0.030);

/// Half the chord of a three-spoke wheel's spoke `u` metres from the axle,
/// where its fillet meets the rim at `rim`: at the hub the outlines of two
/// spokes run into each other without a corner (each at 60° to the line
/// between them), at the rim a quarter of an ellipse.
fn blade_chord(u: f32, rim: f32) -> f32 {
    // The slope that is square to the line half-way between two spokes.
    let slope = 1.0 / 3.0f32.sqrt();
    let root = 1.0 - (u - BLADE_MEET) / BLADE_ROOT;
    let hub = if root <= 0.0 {
        0.0
    } else if u < BLADE_MEET {
        slope * (0.5 * BLADE_ROOT + BLADE_MEET - u)
    } else {
        slope * 0.5 * BLADE_ROOT * root * root
    };
    let t = ((u - rim) / BLADE_RIM.x + 1.0).clamp(0.0, 1.0);
    BLADE + hub + BLADE_RIM.y * (1.0 - (1.0 - t * t).sqrt())
}

/// Half the thickness of that spoke.
fn blade_thickness(u: f32, end: f32) -> f32 {
    let t = (u / end).clamp(0.0, 1.0);
    0.0052 + 0.0128 * (1.0 - t) * (1.0 - t) + 0.0022 * t * (1.0 - t)
}

/// The three airfoil spokes of a three-spoke wheel: lens sections, long
/// in the wheel's plane. Each starts at the axle, so that at the hub the
/// three run through each other and leave no gap beside its fairing, and
/// ends inside the rim.
fn three_spokes(s: &mut Shape, m: &Measures, hub: Vec3, r: &Res) {
    let end = m.wall_foot.y + 0.004;
    // Where the fillet's outer edge is inside the rim.
    let widest = BLADE + BLADE_RIM.y;
    let rim = ((m.rim_nose + 0.002).powi(2) - widest * widest).sqrt();
    let foot = rim - BLADE_RIM.x;
    let mut stations: Vec<f32> = Vec::new();
    if r.fine {
        stations.extend([0.0, BLADE_MEET]);
        stations.extend([0.17, 0.36, 0.60, 1.0].map(|t| BLADE_MEET + BLADE_ROOT * t));
        stations.push(foot);
        // Even in the angle round the ellipse.
        stations.extend([0.30f32, 0.56, 0.78, 0.93, 1.0].map(|t| foot + BLADE_RIM.x * t));
    } else {
        stations.extend([0.0, 0.075, foot]);
    }
    stations.push(end);
    let at = |u: f32| {
        // The group level's straight pieces keep near the curves.
        if r.fine || u < rim {
            (blade_chord(u, rim), blade_thickness(u, end))
        } else {
            (widest - 0.010, blade_thickness(u, end))
        }
    };
    let sides = if r.fine { 16 } else { 6 };
    for k in 0..3 {
        let phi = k as f32 / 3.0 * TAU;
        let (out, across) = (dir(phi), dir(phi + PI * 0.5));
        let base = s.positions.len() as u32;
        for u in &stations {
            let (chord, thick) = at(*u);
            // How both change along the spoke, for the normals.
            let (c0, t0) = at((*u - 0.001).max(0.0));
            let (c1, t1) = at((*u + 0.001).min(end));
            let (dc, dt) = ((c1 - c0) / 0.002, (t1 - t0) / 0.002);
            let centre = hub + out * *u;
            for i in 0..sides {
                let a = i as f32 / sides as f32 * TAU;
                // A lens: sharper at the edges than an ellipse.
                let (c, sn) = (a.cos(), a.sin());
                let edge = c.abs().powf(0.8) * c.signum();
                s.positions
                    .push(centre + across * (chord * edge) + Vec3::X * (thick * sn));
                let along = -(c * c * dc.clamp(-2.0, 2.0) * thick + sn * sn * dt * chord);
                s.normals.push(
                    (across * (c * thick) + Vec3::X * (sn * chord) + out * along)
                        .normalize_or(Vec3::X),
                );
            }
        }
        for j in 0..stations.len() as u32 - 1 {
            for i in 0..sides {
                let i1 = (i + 1) % sides;
                let (a0, a1) = (base + j * sides + i, base + j * sides + i1);
                let (b0, b1) = (a0 + sides, a1 + sides);
                // The sections run across × X; outwards is along the
                // spoke: facing out of the lens.
                s.indices.extend([a0, a1, b0, a1, b1, b0]);
            }
        }
    }
}

/// The valve: a stem with its nut and cap, through the spoke bed towards
/// the hub.
fn valve(s: &mut Shape, m: &Measures, hub: Vec3) {
    let out = dir(0.0);
    let at = |r: f32| hub + out * r;
    let top = m.rim_nose + 0.001;
    s.tube(at(top), at(top - 0.004), 0.0045, 0.0045, 6, true);
    s.tube(at(top - 0.004), at(top - 0.019), 0.003, 0.003, 6, false);
    s.tube(at(top - 0.019), at(top - 0.028), 0.0036, 0.0030, 6, true);
}

/// The ends of a hub on the axle: between the fork's ends, between the
/// frame's dropouts.
fn hub_ends(rear: bool) -> [f32; 2] {
    if rear {
        [-0.066, 0.066]
    } else {
        [-0.058, 0.058]
    }
}

/// Where a hub's bearing caps end: just inside the fork's ends, the
/// suspension fork's bosses and the frame's dropouts.
fn hub_caps(d: &Design, rear: bool) -> [f32; 2] {
    let (l, r) = if rear {
        // (The freehub's end is under the cassette.)
        (0.0668, 0.0600)
    } else if d.suspension {
        (0.0510, 0.0510)
    } else {
        (
            super::frame::DROPOUT_FRONT[0] - 0.0006,
            super::frame::DROPOUT_FRONT[0] - 0.0006,
        )
    };
    [-l, r]
}

/// The flanges of a wheel's hub ([`FLANGE_X_FRONT`], [`FLANGE_X_REAR`]).
pub fn flanges(rear: bool) -> [f32; 2] {
    if rear { FLANGE_X_REAR } else { FLANGE_X_FRONT }
}

/// The close level's cassette without its wheel.
pub(super) fn cogs_alone(p: &mut Parts, d: &Design, hub: Vec3) {
    let mut carrier = Shape::default();
    cassette(p.slot("metal"), &mut carrier, d, hub, true);
    dark(p, &carrier);
}

/// What carries the cogs: dark between them.
fn dark(p: &mut Parts, carrier: &Shape) {
    if carrier.triangles() > 0 {
        let s = p.slot("component");
        let first = s.positions.len();
        s.append(carrier);
        s.finish_from(first, Finish::Black, |_| 0.0);
    }
}

/// Builds a wheel about `hub` into `p` at `level`: tyre, rim (or the disc
/// or the three spokes), spokes, hub, and on the rear wheel the cassette,
/// on a disc-brake bike the rotor. The far level is the plain wheel the
/// far model always had.
pub(super) fn build(
    p: &mut Parts,
    d: &Design,
    kit: &Kit,
    kind: Wheel,
    hub: Vec3,
    rear: bool,
    level: Level,
) {
    if level == Level::Far {
        super::wheel_far(p, d, kind, hub);
        return;
    }
    let m = Measures::new(d);
    let r = res(level, &m);
    let close = level == Level::Close;
    tyre(p, d, kit, &m, hub, &r, close && m.knobby());
    // Deep rims are plain rim colour, the folding bike's bright alloy.
    let rim_slot = if d.folding { "metal" } else { "rim" };
    // The "newk it" wheels: the whole hub in the green anodising, black
    // spokes.
    let newkit = kit.green && kit.rim_livery;
    let (hub_slot, spoke_slot) = if newkit {
        (crate::livery::ANODISED, crate::livery::SPOKE_BLACK)
    } else {
        ("metal", "metal")
    };
    let fl = flanges(rear);
    let ends = hub_ends(rear);
    match kind {
        Wheel::Disc => {
            turn(
                p.slot("rim"),
                hub,
                &disc_profile(&m, &r, 0.026, 0.021),
                r.rim_segs,
            );
        }
        Wheel::ThreeSpoke => {
            turn(p.slot(rim_slot), hub, &rim_profile(&m, &r), r.rim_segs);
            three_spokes(p.slot("rim"), &m, hub, &r);
            if close {
                valve(p.slot(rim_slot), &m, hub);
            }
        }
        Wheel::Spoked(n) => {
            turn(p.slot(rim_slot), hub, &rim_profile(&m, &r), r.rim_segs);
            spokes(
                p.slot(spoke_slot),
                n,
                fl,
                flange_holes_r(d, rear),
                &m,
                hub,
                &r,
                rear && !d.folding,
            );
            if close {
                valve(p.slot(rim_slot), &m, hub);
            }
        }
    }
    // The hub: a spoked wheel's with its flanges; the others' a fairing
    // of the wheel's own material with the axle's ends in metal.
    match kind {
        Wheel::Spoked(_) => turn_solid(
            p.slot(hub_slot),
            hub,
            &hub_profile(
                &HubShape {
                    flanges: fl,
                    flange: flange_r(d, rear),
                    ends,
                    caps: hub_caps(d, rear),
                    disc: d.disc_brakes,
                    drum: (d.folding && rear).then_some(0.0270),
                },
                r.fine,
            ),
            r.hub_sides,
        ),
        Wheel::ThreeSpoke | Wheel::Disc => {
            let cap = if kind == Wheel::Disc { 0.026 } else { 0.03 };
            // Rounded at the close level, and round.
            let face = |s: f32| {
                if r.fine {
                    vec![
                        corner(s * 0.024, 0.009),
                        pt(s * 0.0235, cap - 0.006),
                        pt(s * 0.0205, cap),
                    ]
                } else {
                    vec![corner(s * 0.024, 0.009), corner(s * 0.022, cap)]
                }
            };
            let mut fairing = face(-1.0);
            fairing.extend(face(1.0).into_iter().rev());
            let sides = if r.fine { 32 } else { r.hub_sides };
            turn_solid(p.slot("rim"), hub, &fairing, sides);
            // The axle's ends, into the fairing.
            let caps = hub_caps(d, rear);
            for (side, cap) in [(-1.0f32, -caps[0]), (1.0, caps[1])] {
                let end = ends[1];
                let mut v = vec![corner(side * end, 0.0), corner(side * end, 0.007)];
                if r.fine {
                    // The bearing's cap, a cone from the fairing out to the
                    // fork's end.
                    v.extend([
                        corner(side * cap, 0.007),
                        corner(side * cap, HUB_CAP - 0.0012),
                        pt(side * (cap - 0.0012), HUB_CAP),
                        pt(side * 0.034, 0.0140),
                        corner(side * 0.0236, 0.0200),
                    ]);
                } else {
                    v.push(corner(side * 0.022, 0.0095));
                }
                turn_solid(p.slot("metal"), hub, &v, r.hub_sides);
            }
        }
    }
    // The "newk it" frame with other wheels: their hubs in metal, the
    // axle's ends and the rotor's lock ring green.
    if kit.green && !newkit {
        crate::livery::green_hub(p, hub, d.disc_brakes);
    }
    if rear {
        let mut carrier = Shape::default();
        cassette(p.slot("metal"), &mut carrier, d, hub, r.fine);
        dark(p, &carrier);
    }
    if d.disc_brakes {
        let s = p.slot("metal");
        let first = s.positions.len();
        rotor(s, d, hub, &r);
        let f = if r.fine {
            Finish::Rotor
        } else {
            Finish::RotorDrawn
        };
        s.finish_from(first, f, |_| rotor_band(d)[0]);
    }
    // The "newk it" rims' letters, on the straight side walls.
    if kit.rim_livery && matches!(kind, Wheel::Spoked(_)) && d.rim_depth >= 0.04 {
        crate::livery::rim_wall(p, hub, m.wall_foot, m.wall_top, rear);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use ocw_core::ProfileId;

    use super::super::configure;
    use super::*;

    /// The eight bikes' wheels: (name, design, kit).
    fn bikes() -> Vec<(String, Design, Kit)> {
        let mut out: Vec<(String, Design, Kit)> = ProfileId::ALL
            .iter()
            .map(|p| {
                let (d, kit) = configure(*p, &[]);
                (format!("{p:?}"), d, kit)
            })
            .collect();
        let (d, kit) = configure(ProfileId::RoadAero, &[crate::livery::FRAME_VARIANT]);
        out.push((crate::livery::NAME.to_string(), d, kit));
        out
    }

    fn wheel_parts(d: &Design, kit: &Kit, rear: bool, level: Level) -> Parts {
        let mut p = Parts::new();
        let kind = if rear { d.rear } else { d.front };
        build(&mut p, d, kit, kind, Vec3::ZERO, rear, level);
        p
    }

    fn radial(v: Vec3) -> f32 {
        v.y.hypot_st(v.z)
    }

    fn is_tyre(slot: &str) -> bool {
        slot.starts_with("tyre") || slot == "decal"
    }

    /// Regression (2026-12-26, seen in a preview): hubs and cassettes were
    /// drawn towards +x and showed their insides. A turned solid's faces
    /// look out whichever way its profile runs, at every level.
    #[test]
    fn turned_parts_show_their_outside() {
        let volume =
            |s: &Shape| -> f32 { s.tris().map(|t| t[0].dot(t[1].cross(t[2])) / 6.0).sum() };
        let mut pts = vec![
            corner(-0.05, 0.0),
            corner(-0.05, 0.02),
            corner(0.05, 0.02),
            corner(0.05, 0.0),
        ];
        for _ in 0..2 {
            let mut s = Shape::default();
            turn_solid(&mut s, Vec3::ZERO, &pts, 48);
            let v = volume(&s);
            assert!((v / (PI * 0.02 * 0.02 * 0.1) - 1.0).abs() < 0.01, "{v}");
            for (p, n) in s.positions.iter().zip(&s.normals) {
                assert!(p.dot(*n) > 0.0, "{p}: {n}");
            }
            pts.reverse();
        }
    }

    /// The tyre's outline is the one the bikes always had, at the close
    /// and the group level: the tread's tips at the wheel radius, on the
    /// centre line; and rolling – at any angle of the wheel, upright and
    /// leaning about the crown line as far as riders lean – its lowest
    /// point is within 2 mm of the road and never under it.
    #[test]
    fn the_tyre_touches_the_road_where_it_did() {
        for (name, d, kit) in bikes() {
            let crown = super::super::tyre_crown(&d);
            for level in [Level::Close, Level::Group] {
                for rear in [false, true] {
                    let p = wheel_parts(&d, &kit, rear, level);
                    let verts: Vec<Vec3> = p
                        .shapes()
                        .filter(|(slot, _)| is_tyre(slot))
                        .flat_map(|(_, s)| s.positions.iter().copied())
                        .collect();
                    let top = verts.iter().map(|v| radial(*v)).fold(0.0, f32::max);
                    assert!(
                        (top - d.wheel_radius).abs() < 2e-5,
                        "{name} {level:?}: tyre radius {top}"
                    );
                    assert!(
                        verts
                            .iter()
                            .any(|v| v.x.abs() < 1e-6 && (radial(*v) - d.wheel_radius).abs() < 2e-5),
                        "{name} {level:?}: no tread on the centre line"
                    );
                    for spin in 0..48 {
                        let a = spin as f32 / 48.0 * 0.5;
                        let (sn, cs) = a.sin_cos();
                        for lean in [-0.61f32, -0.3, 0.0, 0.3, 0.61] {
                            let (ls, lc) = lean.sin_cos();
                            // The hub is the wheel radius above the road;
                            // the lean turns about the crown line.
                            let low = verts
                                .iter()
                                .map(|v| {
                                    let y = d.wheel_radius + v.y * cs - v.z * sn;
                                    crown + (y - crown) * lc + v.x * ls
                                })
                                .fold(f32::MAX, f32::min);
                            assert!(
                                (-5e-4..0.002).contains(&low),
                                "{name} {level:?} spin {spin} lean {lean}: {low} m over the road"
                            );
                        }
                    }
                }
            }
        }
    }

    /// Every part's faces look the way their normals do (none is seen
    /// from behind), and the tyre and the rim are closed: the tyre from
    /// bead to bead and underneath, the rim round its section.
    #[test]
    fn the_parts_face_out_and_tyre_and_rim_are_closed() {
        for (name, d, kit) in bikes() {
            let m = Measures::new(&d);
            for level in [Level::Close, Level::Group] {
                for rear in [false, true] {
                    let p = wheel_parts(&d, &kit, rear, level);
                    for (slot, s) in p.shapes() {
                        for t in s.indices.chunks(3) {
                            let [a, b, c] = [t[0], t[1], t[2]].map(|i| s.positions[i as usize]);
                            let n = (b - a).cross(c - a);
                            if n.length() < 1e-10 {
                                continue;
                            }
                            let shade: Vec3 = t.iter().map(|i| s.normals[*i as usize]).sum();
                            assert!(
                                n.normalize().dot(shade.normalize_or_zero()) > 0.2,
                                "{name} {level:?} {slot}: a face against its normals at {a}"
                            );
                        }
                    }
                    // The turned tyre and rim alone (no blocks, no valve).
                    let r = Res {
                        under_beads: true,
                        ..res(level, &m)
                    };
                    let mut tp = Parts::new();
                    tyre(&mut tp, &d, &kit, &m, Vec3::ZERO, &r, false);
                    let mut rim = Shape::default();
                    turn(&mut rim, Vec3::ZERO, &rim_profile(&m, &r), r.rim_segs);
                    let tyre_tris: Vec<[Vec3; 3]> = tp
                        .shapes()
                        .flat_map(|(_, s)| s.tris().collect::<Vec<_>>())
                        .collect();
                    let rim_tris: Vec<[Vec3; 3]> = rim.tris().collect();
                    for (what, tris, mid) in [
                        ("tyre", &tyre_tris, m.centre),
                        ("rim", &rim_tris, 0.5 * (m.rim_top + m.rim_nose)),
                    ] {
                        let mut edges: HashMap<([i32; 3], [i32; 3]), i32> = HashMap::new();
                        let key = |v: Vec3| (v * 1.0e5).round().as_ivec3().to_array();
                        for t in tris {
                            let c = (t[0] + t[1] + t[2]) / 3.0;
                            let n = (t[1] - t[0]).cross(t[2] - t[0]);
                            if n.length() < 1e-10 {
                                continue;
                            }
                            // Away from the section's middle.
                            let e = Vec3::new(0.0, c.y, c.z).normalize();
                            assert!(
                                n.dot(c - e * mid) > 0.0,
                                "{name} {level:?} {what}: a face looks inwards at {c}"
                            );
                            for k in 0..3 {
                                let (a, b) = (key(t[k]), key(t[(k + 1) % 3]));
                                if a == b {
                                    continue;
                                }
                                *edges.entry((a, b)).or_default() += 1;
                                *edges.entry((b, a)).or_default() -= 1;
                            }
                        }
                        assert!(
                            edges.values().all(|n| *n == 0),
                            "{name} {level:?}: the {what} is open"
                        );
                    }
                }
            }
        }
    }

    /// The tyre is wider than the rim and sits in it: its beads between
    /// the hooks, below their top; the rim has a section (as deep as the
    /// plain rims were, a tapered wall, a round spoke bed).
    #[test]
    fn the_tyre_sits_in_a_rim_with_a_section() {
        for (name, d, _) in bikes() {
            let m = Measures::new(&d);
            assert!(m.half_width > m.rim_half, "{name}: the tyre is wider");
            assert!(
                m.bead_half < m.rim_half && m.bead < m.rim_top,
                "{name}: seated"
            );
            assert!((m.rim_top - m.bead - HOOK_LIP).abs() < 1e-6, "{name}");
            assert!(
                (m.rim_nose - (d.wheel_radius - d.tyre - d.rim_depth)).abs() < 1e-6,
                "{name}: the spoke bed where the rim's inner face was"
            );
            assert!(m.wall_foot.x < m.wall_top.x, "{name}: the wall tapers");
            assert!(m.wall_foot.y < m.wall_top.y && m.wall_foot.y > m.rim_nose);
            // The wall leaves the spoke bed's arc tangent.
            let c = Vec2::new(0.0, m.nose_centre);
            let radius = (m.wall_foot - c).normalize();
            let wall = (m.wall_top - m.wall_foot).normalize();
            assert!(radius.dot(wall).abs() < 1e-3, "{name}: {radius} {wall}");
            assert!(((m.wall_foot - c).length() - m.nose_r).abs() < 1e-5);
        }
    }

    /// The three-spoke wheel is one piece: seen along the axle nothing
    /// shows through beside the hub's fairing, on any line between two
    /// spokes out to where their outlines meet, and the outline of the
    /// close level turns by less than 25° at any of its stations.
    #[test]
    fn the_three_spokes_are_one_piece_at_the_hub() {
        let (d, _) = configure(ProfileId::TimeTrial, &[]);
        assert_eq!(d.front, Wheel::ThreeSpoke);
        let m = Measures::new(&d);
        for level in [Level::Close, Level::Group] {
            let mut s = Shape::default();
            three_spokes(&mut s, &m, Vec3::ZERO, &res(level, &m));
            for i in 0..72 {
                for r in [0.004f32, 0.015, 0.03, 0.04, 0.05, 0.056] {
                    let at = dir(i as f32 / 72.0 * TAU + 0.001) * r;
                    for x in [-1.0f32, 1.0] {
                        let hit = s.tris().any(|t| {
                            crate::mesh::ray_triangle(at + Vec3::X * (0.1 * x), Vec3::X * -x, &t)
                                .is_some()
                        });
                        assert!(hit, "{level:?}: a hole {r} m from the axle at {i}");
                    }
                }
            }
        }
        let rim = 0.26;
        let line: Vec<Vec2> = (0..=60)
            .map(|i| BLADE_MEET + (rim - BLADE_RIM.x * 0.3 - BLADE_MEET) * i as f32 / 60.0)
            .map(|u| Vec2::new(u, blade_chord(u, rim)))
            .collect();
        for w in line.windows(3) {
            let (a, b) = ((w[1] - w[0]).normalize(), (w[2] - w[1]).normalize());
            assert!(
                a.dot(b) > 0.99,
                "a corner in the spoke's outline at {}",
                w[1]
            );
        }
        // On the line half-way between two spokes both outlines are square
        // to it.
        let c = blade_chord(BLADE_MEET, rim);
        assert!((c - BLADE_MEET * 3.0f32.sqrt()).abs() < 0.001, "{c}");
    }

    /// The spokes run from the holes in the hub's flanges to the spoke
    /// bed, two-cross: each crosses two others of its flange; at the
    /// close level each ends in a nipple.
    #[test]
    fn spokes_reach_the_flange_and_the_rim() {
        for (name, d, kit) in bikes() {
            let m = Measures::new(&d);
            for rear in [false, true] {
                let Wheel::Spoked(n) = (if rear { d.rear } else { d.front }) else {
                    continue;
                };
                let fl = flanges(rear);
                for k in 0..n {
                    let (a, b) = spoke_ends(k, n, fl, flange_holes_r(&d, rear), &m);
                    assert!(
                        radial(a) < flange_r(&d, rear) - 0.003,
                        "{name}: in the flange"
                    );
                    let side = fl[(k % 2) as usize];
                    assert!((a.x - side).abs() < 0.003, "{name}: at its flange");
                    assert!(
                        radial(b) >= m.rim_nose && radial(b) < m.wall_foot.y,
                        "{name}: in the spoke bed"
                    );
                    assert!(b.x.abs() < 1e-6);
                }
                // Seen along the axle, a spoke crosses two of its flange.
                let seg = |k: u32| {
                    let (a, b) = spoke_ends(k, n, fl, flange_holes_r(&d, rear), &m);
                    (Vec2::new(a.y, a.z), Vec2::new(b.y, b.z))
                };
                let crosses = |p: (Vec2, Vec2), q: (Vec2, Vec2)| {
                    let side = |a: Vec2, b: Vec2, c: Vec2| (b - a).perp_dot(c - a);
                    side(p.0, p.1, q.0) * side(p.0, p.1, q.1) < 0.0
                        && side(q.0, q.1, p.0) * side(q.0, q.1, p.1) < 0.0
                };
                for k in 0..n {
                    let count = (0..n)
                        .filter(|j| *j != k && j % 2 == k % 2 && crosses(seg(k), seg(*j)))
                        .count();
                    assert_eq!(count, 2, "{name}: spoke {k} of {n}");
                }
                // (The folding bike's rim is bright metal like its spokes.)
                for level in [Level::Close, Level::Group] {
                    if d.folding {
                        continue;
                    }
                    let p = wheel_parts(&d, &kit, rear, level);
                    let slot = if kit.green && kit.rim_livery {
                        crate::livery::SPOKE_BLACK
                    } else {
                        "metal"
                    };
                    let spokes: Vec<Vec3> = p
                        .shapes()
                        .filter(|(s, _)| *s == slot)
                        .flat_map(|(_, s)| s.positions.iter().copied())
                        .filter(|v| radial(*v) > 0.1)
                        .collect();
                    let far = spokes.iter().map(|v| radial(*v)).fold(0.0, f32::max);
                    assert!(far >= m.rim_nose, "{name} {level:?}: spokes end at {far}");
                    assert!(
                        far < m.rim_top - 0.003,
                        "{name} {level:?}: through the rim ({far})"
                    );
                }
            }
        }
    }

    /// The cogs' teeth are a chain pitch apart, the cassette stands
    /// between the spokes and the dropout, and the chain's cog is one of
    /// its cogs.
    #[test]
    fn the_cassette_has_cogs_with_teeth() {
        for (name, d, kit) in bikes() {
            let c = cogs(&d);
            assert!(c.windows(2).all(|w| w[0] > w[1]), "{name}: largest first");
            for (i, t) in c.iter().enumerate() {
                let r = pitch_radius(*t);
                let chord = 2.0 * r * (PI / *t as f32).sin();
                assert!((chord - CHAIN_PITCH).abs() < 1e-6);
                let x = cog_x(i, c.len());
                assert!(
                    x > flanges(true)[1] + 0.004 && x < hub_ends(true)[1],
                    "{name}: {x}"
                );
            }
            let (x, r) = chain_cog(&d);
            assert!(
                (0..c.len()).any(|i| cog_x(i, c.len()) == x && pitch_radius(c[i]) == r),
                "{name}"
            );
            assert!((x - 0.045).abs() < 0.002, "{name}: the chain line, {x}");
            // The close level's teeth: as many tips as teeth on the
            // largest cog's circle.
            let p = wheel_parts(&d, &kit, true, Level::Close);
            let tip = pitch_radius(c[0]) + TOOTH[0];
            let tips = p
                .shapes()
                .filter(|(s, _)| *s == "metal")
                .flat_map(|(_, s)| s.positions.iter().copied())
                .filter(|v| (radial(*v) - tip).abs() < 1e-5 && v.x > cog_x(0, c.len()))
                .count();
            // A tip is one point, on the front face and on the edge's front.
            assert_eq!(tips as u32, 2 * c[0], "{name}: teeth of the largest cog");
        }
    }

    /// The rotor is a band with cut-outs on arms, inside the fork: its
    /// faces a plate apart, nothing of it beyond its radius.
    #[test]
    fn the_rotor_is_a_band_on_arms() {
        for (name, d, _) in bikes() {
            if !d.disc_brakes {
                continue;
            }
            let m = Measures::new(&d);
            for level in [Level::Close, Level::Group] {
                let mut s = Shape::default();
                rotor(&mut s, &d, Vec3::ZERO, &res(level, &m));
                let outer = s.positions.iter().map(|v| radial(*v)).fold(0.0, f32::max);
                assert!((0.079..0.091).contains(&outer), "{name}: {outer}");
                assert!(s.positions.iter().all(|v| (v.x - ROTOR_X).abs() < 0.001));
                // Open between the arms: no face covers the ring between
                // the carrier and the band half-way between two arms.
                let at =
                    dir(TAU / 12.0 + 0.3) * 0.5 * (0.0275 + outer - 0.0145) + Vec3::X * ROTOR_X;
                let hit = s
                    .tris()
                    .any(|t| crate::mesh::ray_triangle(at - Vec3::X * 0.01, Vec3::X, &t).is_some());
                assert!(!hit, "{name} {level:?}: the rotor is a plain disc");
            }
        }
    }

    /// What a wheel set costs at each level (printed with `--nocapture`):
    /// the group level no more than the plain wheels did, the close level
    /// within its share of a close bike (the frame and the drivetrain
    /// take theirs in the next stages).
    #[test]
    fn wheel_triangles_per_level() {
        // The plain wheels' triangles (front + rear) before the profiles.
        let before = |d: &Design, kit: &Kit| -> usize {
            let tyre = if d.knobs > 0.0 { 2304 } else { 1152 };
            let extra = if d.skinwall || kit.tyre_stripe {
                640
            } else {
                0
            };
            let wheel = |kind: Wheel, rear: bool| {
                tyre + extra
                    + match kind {
                        Wheel::Disc => 320 + 28,
                        Wheel::ThreeSpoke => 320 + 36 + 28,
                        Wheel::Spoked(n) => 320 + n as usize * 6 + 100,
                    }
                    + if rear { 112 } else { 0 }
                    + if d.disc_brakes { 160 } else { 0 }
            };
            wheel(d.front, false) + wheel(d.rear, true)
        };
        let mut rows = Vec::new();
        for (name, d, kit) in bikes() {
            let count = |level| {
                [false, true]
                    .map(|rear| wheel_parts(&d, &kit, rear, level).triangles())
                    .iter()
                    .sum::<usize>()
            };
            // (The rim's words: counted apart, the livery's own budget.)
            let decals = |level| {
                [false, true]
                    .map(|rear| {
                        wheel_parts(&d, &kit, rear, level)
                            .shapes()
                            .filter(|(s, _)| s.starts_with("livery"))
                            .map(|(_, s)| s.triangles())
                            .sum::<usize>()
                    })
                    .iter()
                    .sum::<usize>()
            };
            let (close, group, far) = (count(Level::Close), count(Level::Group), count(Level::Far));
            let (close_decals, decals) = (decals(Level::Close), decals(Level::Group));
            println!(
                "wheels {name}: close {close} (decals {close_decals}), group {group} (before {}), far {far}, decals {decals}",
                before(&d, &kit) + decals
            );
            rows.push((
                name,
                close - close_decals,
                group - decals,
                before(&d, &kit),
                m_knobby(&d),
            ));
        }
        for (name, close, group, before, knobby) in rows {
            // (The "newk it" hubs are green all over now: the whole bike
            // is what counts, `group_and_far_levels_are_no_heavier…`.)
            assert!(
                group <= before || name == crate::livery::NAME,
                "{name}: group wheels {group} > {before}"
            );
            // (The "newk it" hubs' green shells and rings come on top, and
            // the mountain bike's deeper blocks.)
            let limit = if name == "Mountain" {
                18_100
            } else if knobby {
                17_400
            } else if name == crate::livery::NAME {
                15_600
            } else {
                14_200
            };
            assert!(close <= limit, "{name}: close wheels {close}");
            assert!(close > 2 * group, "{name}: the close level is finer");
        }
    }

    fn m_knobby(d: &Design) -> bool {
        Measures::new(d).knobby()
    }

    /// The group level's outline is the close level's: the same curves
    /// with fewer sides. Every vertex of the tyre lies on its section at
    /// both levels – on the tread's envelope, or (the blocks' feet of a
    /// close knobby tyre) between it and the casing –, and the rim has
    /// the same top, width and spoke bed.
    #[test]
    fn the_group_level_keeps_the_close_levels_outline() {
        for (name, d, kit) in bikes() {
            let m = Measures::new(&d);
            for level in [Level::Close, Level::Group] {
                let p = wheel_parts(&d, &kit, false, level);
                for (slot, s) in p.shapes().filter(|(slot, _)| is_tyre(slot)) {
                    for v in &s.positions {
                        // The section's radius along this vertex's ray
                        // from the section's middle.
                        let q = Vec2::new(v.x, radial(*v) - m.centre);
                        let on = |b: f32| {
                            let b = if q.y >= 0.0 { b } else { m.half_width };
                            ((q.x / m.half_width).powi(2) + (q.y / b).powi(2)).sqrt()
                        };
                        let (outer, inner) = (on(m.tread), on(m.casing));
                        let closed_under = q.y < 0.0 && q.x.abs() <= m.bead_half + 1e-5;
                        assert!(
                            closed_under || (outer < 1.0 + 2e-3 && inner > 1.0 - 0.08),
                            "{name} {level:?} {slot}: {q} off the section ({outer}, {inner})"
                        );
                        if level == Level::Group || !m.knobby() {
                            assert!(
                                closed_under || (outer - 1.0).abs() < 2e-3,
                                "{name} {level:?} {slot}: {q} off the envelope"
                            );
                        }
                    }
                }
                let rim: Vec<Vec3> = p
                    .shapes()
                    .filter(|(slot, _)| *slot == "rim" || (d.folding && *slot == "metal"))
                    .flat_map(|(_, s)| s.positions.iter().copied())
                    .filter(|v| radial(*v) > m.rim_nose - 1e-5 && radial(*v) < m.rim_top + 1e-5)
                    .collect();
                let top = rim.iter().map(|v| radial(*v)).fold(0.0, f32::max);
                let wide = rim.iter().map(|v| v.x.abs()).fold(0.0, f32::max);
                assert!((top - m.rim_top).abs() < 1e-5, "{name} {level:?}: rim top");
                assert!(
                    (wide - m.rim_half).abs() < 1e-5,
                    "{name} {level:?}: rim width"
                );
            }
        }
    }

    /// The finishes on a wheel (15T): no triangle lies between two of them,
    /// the tyre knows its place on the section (the tread at the crown, the
    /// walls at its sides), and the blocks the shader draws on a group's
    /// tyres are as many as the built ones.
    #[test]
    fn every_triangle_of_a_wheel_has_one_finish() {
        use crate::finish::Finish;
        for (name, d, kit) in bikes() {
            let m = Measures::new(&d);
            for level in [Level::Close, Level::Group] {
                let p = wheel_parts(&d, &kit, true, level);
                for (slot, s) in p.shapes() {
                    if s.uvs.is_empty() {
                        continue;
                    }
                    for t in s.indices.chunks(3) {
                        let c = [0, 1, 2].map(|k| s.uvs.get(t[k] as usize).map_or(0.0, |u| u[0]));
                        assert!(
                            c[0] == c[1] && c[1] == c[2],
                            "{name} {level:?} {slot}: {c:?}"
                        );
                    }
                    if !is_tyre(slot) {
                        continue;
                    }
                    for (v, uv) in s.positions.iter().zip(&s.uvs) {
                        let f = Finish::from_code(uv[0]).expect("a finish");
                        if f == Finish::Tyre && m.knobby() {
                            continue;
                        }
                        let q = m.section(
                            uv[1],
                            if level == Level::Close {
                                m.casing
                            } else {
                                m.tread
                            },
                        );
                        assert!(
                            (q.x - v.x.abs()).abs() < 1.5e-3,
                            "{name} {level:?}: {v} is not at {} rad",
                            uv[1]
                        );
                    }
                }
            }
            if m.knobby() {
                let count = knob_rows(&d, &m)[0].count;
                let drawn = [crate::finish::TRAIL_BLOCKS, crate::finish::GRAVEL_BLOCKS];
                assert!(drawn.contains(&count), "{name}: {count} blocks");
            }
        }
    }

    /// The "newk it" wheels at the close level too: the whole hub green,
    /// every spoke black, the rim's words whole on its wall.
    #[test]
    fn the_newkit_wheels_keep_their_colours_close() {
        use crate::livery::{ANODISED, LIGHT, PINK, SPOKE_BLACK, YELLOW};
        let (d, kit) = configure(ProfileId::RoadAero, &[crate::livery::FRAME_VARIANT]);
        let m = Measures::new(&d);
        for level in [Level::Close, Level::Group] {
            for rear in [false, true] {
                let p = wheel_parts(&d, &kit, rear, level);
                let of = |slot: &str| -> Vec<Vec3> {
                    p.shapes()
                        .filter(|(s, _)| *s == slot)
                        .flat_map(|(_, s)| s.positions.iter().copied())
                        .collect()
                };
                let green = of(ANODISED);
                let ends = hub_ends(rear);
                let x = |f: fn(f32, f32) -> f32, init: f32| green.iter().map(|v| v.x).fold(init, f);
                // (Close, the bearing caps go on to the fork's ends.)
                assert!((x(f32::min, f32::MAX) - ends[0]).abs() < 2e-3, "{level:?}");
                assert!((x(f32::max, f32::MIN) - ends[1]).abs() < 2e-3, "{level:?}");
                for fx in flanges(rear) {
                    assert!(
                        green.iter().any(|v| (v.x - fx).abs() < 0.003
                            && (radial(*v) - flange_r(&d, rear)).abs() < 1e-5),
                        "{level:?}: the flange at {fx} is not green"
                    );
                }
                let black = of(SPOKE_BLACK);
                assert!(black.len() >= 24 * 6, "{level:?}: {}", black.len());
                // Metal: only the cassette and the rotor.
                for v in of("metal") {
                    let cassette = rear && v.x > 0.025;
                    let rotor = (v.x - ROTOR_X).abs() < 0.001;
                    assert!(cassette || rotor, "{level:?}: metal at {v}");
                }
                // The words: on the straight wall, whole (between its foot
                // and its top), on both sides alike.
                let colour = if rear { YELLOW } else { PINK };
                for slot in [colour, LIGHT] {
                    let letters = of(slot);
                    assert!(letters.len() > 300, "{level:?} {slot}");
                    let mut sides = [0usize; 2];
                    for v in &letters {
                        let r = radial(*v);
                        assert!(
                            r > m.wall_foot.y - 1e-4 && r < m.wall_top.y + 1e-4,
                            "{level:?} {slot}: a letter off the wall at {r}"
                        );
                        // On the wall's line, a decal's lift above it.
                        let t = (r - m.wall_foot.y) / (m.wall_top.y - m.wall_foot.y);
                        let wall = m.wall_foot.x + (m.wall_top.x - m.wall_foot.x) * t;
                        let off = v.x.abs() - wall;
                        assert!(
                            (0.0..0.0012).contains(&off),
                            "{level:?} {slot}: {off} off the wall"
                        );
                        sides[usize::from(v.x > 0.0)] += 1;
                    }
                    assert_eq!(sides[0], sides[1], "{level:?} {slot}");
                }
            }
        }
    }

    /// How long the generator takes per bike and level (printed with
    /// `--nocapture`; the realism plan's numbers).
    #[test]
    fn generator_time_per_bike_and_level() {
        let rider = crate::rider::build(crate::rider::Detail::High);
        let low = crate::rider::build(crate::rider::Detail::Low);
        let mut bikes: Vec<(String, ProfileId, Vec<&str>)> = ProfileId::ALL
            .iter()
            .map(|p| (format!("{p:?}"), *p, Vec::new()))
            .collect();
        bikes.push((
            crate::livery::NAME.to_string(),
            ProfileId::RoadAero,
            vec![crate::livery::FRAME_VARIANT],
        ));
        for (name, p, variants) in bikes {
            let t = std::time::Instant::now();
            let both = super::super::build_with(p, &rider, &low, &variants);
            let group_far = t.elapsed();
            let t = std::time::Instant::now();
            let close = super::super::build_close(p, &rider, &variants);
            let close_time = t.elapsed();
            let far = both.node(crate::pose::bike_nodes::LOD1).unwrap();
            let far_tris = both.triangles_below(Some(far));
            let group_draws: usize = (0..both.nodes.len())
                .filter(|i| !both.is_below(*i, far))
                .map(|i| both.nodes[i].primitives.len())
                .sum();
            let far_draws: usize = (0..both.nodes.len())
                .filter(|i| both.is_below(*i, far))
                .map(|i| both.nodes[i].primitives.len())
                .sum();
            let mut file = both.clone();
            file.merge_close(&close);
            println!(
                "bike {name}: group {} tris {group_draws} draws, far {far_tris} tris {far_draws} draws, close {} tris; generator group+far {:.1} ms, close {:.1} ms",
                both.triangles() - far_tris,
                file.close_triangles(),
                group_far.as_secs_f64() * 1e3,
                close_time.as_secs_f64() * 1e3,
            );
        }
    }
}
