//! The base bodies' figures (spec 14 Phase 4, 4N N2, 4S F2): body A, the
//! three feminine shapes B, B-athletic and B-curvy, and C in between,
//! with the kit's cut (standard or the women's: a jersey that follows the
//! waist).
//!
//! Every body shares the rig, the node names, the anchors and the limb
//! lengths (the pose code, the IK and `BodyFit` stay as they are). What
//! differs:
//!
//! - **the joints' spread**: the shoulder joints and the hip joints move
//!   in or out with the body's shoulder and hip widths
//!   ([`crate::rider::node_translation`], [`crate::pose::RiderRig::for_body`]);
//! - **the limbs', neck's, hands' and feet's girth** ([`Proportions`],
//!   [`crate::rider::girth_of`]);
//! - **the torso's outline**: one smooth field over the rest pose's
//!   height ([`warp`]) narrows the shoulders, draws the waist in and
//!   widens the hips, the same for every layer on the torso and the
//!   pelvis (jersey, bib, skinsuit, pockets, bands, collar, the base
//!   bodies' shoulder caps and chests), so the layers keep their order;
//!   [`shaped`] applies it to the rider model's meshes once per figure
//!   (`crate::shipped::rider_model_for`);
//! - **the chest** ([`Chest`], 4S F2 *The chest*, reworked 2026-12-13):
//!   one smooth shape change of the torso's front, part of the body, not
//!   separate pieces – [`warp`] pushes every torso layer forward by the
//!   jersey's field ([`jersey_push`]): one rounded mass with a shallow
//!   central dip, a gentle top edge below the collarbone, the fullest
//!   point at about the 4th rib, and below it the jersey spanning down to
//!   the waist instead of following the underside ([`body_push`] is the
//!   body under it);
//! - **the shoulders' caps**: the part files `wear/body-shoulders-*.glb`.
//!
//! Body A with the standard cut is the rider model as it is, byte for
//! byte. Looks only, never physics.

use glam::Vec3;
use ocw_core::{BaseBody, KitCut, RiderLook};

use crate::model::Model;
use crate::pose::nodes::*;

/// A body as drawn: its base body and whether the kit has the women's
/// cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Figure {
    pub base: BaseBody,
    pub women_cut: bool,
}

impl Figure {
    /// Every figure: each base body in both cuts.
    pub fn all() -> impl Iterator<Item = Figure> {
        BaseBody::ALL
            .into_iter()
            .flat_map(|base| [false, true].map(|women_cut| Figure { base, women_cut }))
    }

    /// The figure of `base` in `cut`.
    pub fn new(base: BaseBody, cut: KitCut) -> Self {
        Self {
            base,
            women_cut: cut.women_on(base),
        }
    }

    /// The figure of a look.
    pub fn of(look: &RiderLook) -> Self {
        Self::new(look.character.validated().base, look.design.cut)
    }

    /// The model as shipped: body A, standard cut.
    pub fn is_plain(self) -> bool {
        self == Self::default()
    }
}

/// A base body's proportions against body A (factors; 1 = A).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Proportions {
    /// The shoulders' width: the jersey's top and the shoulder joints.
    pub shoulders: f32,
    /// The chest's width (the jersey at the chest's height).
    pub chest: f32,
    /// The waist's width (the body; the women's cut follows it).
    pub waist: f32,
    /// The waist's depth.
    pub waist_depth: f32,
    /// The hips' width: the bib's seat, the jersey's hem, the hip joints.
    pub hips: f32,
    /// The seat's depth (the glutes).
    pub seat_depth: f32,
    /// The neck's girth.
    pub neck: f32,
    /// Hands and feet (all three axes).
    pub hands: f32,
    pub feet: f32,
    /// The limbs' girth: upper arms, forearms, thighs, shins.
    pub upper_arm: f32,
    pub forearm: f32,
    pub thigh: f32,
    pub shin: f32,
}

impl Proportions {
    /// Body A.
    pub const A: Proportions = Proportions {
        shoulders: 1.0,
        chest: 1.0,
        waist: 1.0,
        waist_depth: 1.0,
        hips: 1.0,
        seat_depth: 1.0,
        neck: 1.0,
        hands: 1.0,
        feet: 1.0,
        upper_arm: 1.0,
        forearm: 1.0,
        thigh: 1.0,
        shin: 1.0,
    };

    /// The shoulder joints' spread: a quarter of the shoulders' narrowing
    /// (the outline narrows the jersey by all of it; the arms hang a
    /// little further out, under the shoulders' caps, so the hands still
    /// wrap the widest bars – a mountain bike's flat bar, standing, for a
    /// 1.52 m rider).
    pub fn shoulder_joints(&self) -> f32 {
        1.0 - (1.0 - self.shoulders) * 0.25
    }

    /// The hip joints' spread: half the hips' widening (the outline widens
    /// the seat by all of it, the thighs' girth fills it; with the joints
    /// further out the feet would leave the pedals' line on a small rider).
    pub fn hip_joints(&self) -> f32 {
        1.0 - (1.0 - self.hips) * 0.5
    }

    /// The jersey's waist in the cut: the women's cut follows the body's
    /// waist (on body A a little), the standard cut hangs straighter
    /// (a share of it).
    pub fn jersey_waist(&self, women_cut: bool) -> f32 {
        if women_cut {
            self.waist.min(0.95)
        } else {
            1.0 - (1.0 - self.waist) * 0.35
        }
    }

    /// The jersey's waist depth in the cut.
    pub fn jersey_waist_depth(&self, women_cut: bool) -> f32 {
        if women_cut {
            self.waist_depth.min(0.97)
        } else {
            1.0 - (1.0 - self.waist_depth) * 0.35
        }
    }
}

/// The proportions of `base` (4S F2): B about 10 % narrower shoulders and
/// 8 % wider hips than A with a waist, a slimmer neck, hands and feet at
/// 92 %, softer (thinner) upper arms; B-athletic narrower hips, more
/// muscle in the legs and shoulders; B-curvy wider hips, fuller thighs
/// and a stronger waist line; C in between A and B.
pub fn proportions(base: BaseBody) -> Proportions {
    match base {
        BaseBody::A => Proportions::A,
        BaseBody::B => Proportions {
            shoulders: 0.90,
            chest: 0.93,
            waist: 0.86,
            waist_depth: 0.94,
            hips: 1.08,
            seat_depth: 1.05,
            neck: 0.88,
            hands: 0.92,
            feet: 0.92,
            upper_arm: 0.90,
            forearm: 0.92,
            thigh: 1.04,
            shin: 0.97,
        },
        BaseBody::BAthletic => Proportions {
            shoulders: 0.94,
            chest: 0.95,
            waist: 0.89,
            waist_depth: 0.95,
            hips: 1.03,
            seat_depth: 1.04,
            neck: 0.91,
            hands: 0.93,
            feet: 0.93,
            upper_arm: 0.98,
            forearm: 0.96,
            thigh: 1.05,
            shin: 1.06,
        },
        BaseBody::BCurvy => Proportions {
            shoulders: 0.91,
            chest: 0.96,
            waist: 0.84,
            waist_depth: 0.95,
            hips: 1.14,
            seat_depth: 1.09,
            neck: 0.89,
            hands: 0.92,
            feet: 0.92,
            upper_arm: 0.94,
            forearm: 0.94,
            thigh: 1.05,
            shin: 1.0,
        },
        BaseBody::C => Proportions {
            shoulders: 0.95,
            chest: 0.97,
            waist: 0.94,
            waist_depth: 0.97,
            hips: 1.04,
            seat_depth: 1.02,
            neck: 0.94,
            hands: 0.96,
            feet: 0.96,
            upper_arm: 0.95,
            forearm: 0.96,
            thigh: 1.02,
            shin: 0.99,
        },
    }
}

/// Heights above the torso's pivot (m, rest pose) where the outline's
/// factors are given (the jersey's rings, `crate::rider::JERSEY_SHELL`):
/// the seat (and below), the hem, the iliac crest, the waist, the chest,
/// the shoulders, and the collar round the neck.
pub const KEY_HEIGHTS: [f32; 7] = [-0.11, -0.055, 0.03, 0.14, 0.30, 0.42, 0.52];

/// The outline's (width, depth) factors at the key heights for `f`.
pub fn key_factors(f: Figure) -> [(f32, f32); 7] {
    let p = proportions(f.base);
    let w = p.jersey_waist(f.women_cut);
    let wd = p.jersey_waist_depth(f.women_cut);
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    [
        (p.hips, p.seat_depth),
        (p.hips, lerp(p.seat_depth, 1.0, 0.5)),
        (lerp(p.hips, w, 0.4), lerp(1.0, wd, 0.5)),
        (w, wd),
        (p.chest, 1.0),
        (p.shoulders, 1.0),
        (lerp(p.shoulders, p.neck, 0.8), lerp(1.0, p.neck, 0.8)),
    ]
}

/// The outline's (width, depth) factors at height `h` above the torso's
/// pivot: piecewise linear between the key heights, constant beyond.
pub fn factors_at(f: Figure, h: f32) -> (f32, f32) {
    let k = key_factors(f);
    if h <= KEY_HEIGHTS[0] {
        return k[0];
    }
    for i in 1..KEY_HEIGHTS.len() {
        if h <= KEY_HEIGHTS[i] {
            let t = (h - KEY_HEIGHTS[i - 1]) / (KEY_HEIGHTS[i] - KEY_HEIGHTS[i - 1]);
            let (a, b) = (k[i - 1], k[i]);
            return (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
        }
    }
    k[KEY_HEIGHTS.len() - 1]
}

/// A point of the torso or pelvis (rest-pose model coordinates) moved to
/// figure `f`'s outline: x scaled about the body's middle, z about the
/// torso's pivot, by the outline's factors at its height (no chest).
pub fn outline(f: Figure, p: Vec3) -> Vec3 {
    let pivot = Vec3::from(crate::rider::body::TORSO_PIVOT);
    let (sx, sz) = factors_at(f, p.y - pivot.y);
    Vec3::new(p.x * sx, p.y, pivot.z + (p.z - pivot.z) * sz)
}

/// A point of the torso or pelvis (rest-pose model coordinates) moved to
/// figure `f`: its [`outline`], then pushed forward by the chest
/// ([`chest_offset`]).
pub fn warp(f: Figure, p: Vec3) -> Vec3 {
    let q = outline(f, p);
    q - Vec3::Z * chest_offset(f, q)
}

/// Model metres per metre of a 1.70 m rider: the chest's measures are
/// given for a 1.70 m rider (4S F2) and scale with the height; the model
/// is the 1.78 m rider.
pub const PER_170: f32 = 1.78 / 1.70;

/// The collarbone's height above the torso's pivot (m, rest pose): the
/// jersey's front at the base of the neck, level with the shoulder joints.
pub const COLLARBONE_H: f32 = 0.445;

/// Where the jersey's span below the chest ends (m above the torso's
/// pivot): 4 cm under the waist ring, so at the waist the jersey still
/// hangs a few millimetres away from the body.
pub const JERSEY_HANG_H: f32 = 0.10;

/// A base body's chest (4S F2 *The chest*, the user's plan of
/// 2026-12-13; model metres, heights above the torso's pivot in the rest
/// pose; the plan's numbers are for a 1.70 m rider, × [`PER_170`] here).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Chest {
    /// The depth beyond the ribs at the fullest point.
    pub depth: f32,
    /// The fullest point's distance from the middle, each side.
    pub apex_x: f32,
    /// The fullest point's height (about the 4th rib: halfway between
    /// the shoulder and the elbow with the arms hanging).
    pub apex_h: f32,
    /// Where the top edge starts, gently (the 2nd rib: about 5 cm below
    /// the sternal notch on the feminine bodies, 6 – 8 cm on C).
    pub top_h: f32,
    /// The body's lower edge (the 5th – 6th rib, a hand's width above
    /// the waist); the jersey does not follow it.
    pub under_h: f32,
    /// From the fullest point out to where the chest has wrapped round
    /// toward the armpit.
    pub outer: f32,
    /// The shallow dip in the middle (a share of the depth).
    pub dip: f32,
    /// Where the close-fitting jersey under the chest meets the ribs
    /// again (the 10th rib, 11.5 cm below the bust point on real women,
    /// ANSUR II 2012), the fabric spanning only [`Chest::tail`] of the
    /// depth further down to [`JERSEY_HANG_H`]; at [`JERSEY_HANG_H`]
    /// with no tail (C): one span from the fullest point down.
    pub tight_h: f32,
    /// The share of the depth the jersey still stands out at
    /// [`Chest::tight_h`] (0: one span, C).
    pub tail: f32,
}

/// The chest of `base` (none on A): B-athletic 2.25 cm (smaller, a
/// little higher, flatter), B 4 cm, B-curvy 6 cm (fuller, a wider base,
/// the fullest point a little lower), C 1.5 cm; the user judges the
/// depths from the pictures (4S F2).
///
/// On the feminine bodies (4S F2 *The chest's height*, decided
/// 2026-12-17): the bust point – the centre of the chest – at the height
/// of the middle of the upper arm (halfway between the shoulder and the
/// elbow joints, the arms hanging; B-athletic 3 mm above, B-curvy
/// 1.1 cm below – its 6 cm chest higher bends the jersey's mesh near the
/// armpit too sharply), the top edge at the 2nd rib (about 5 cm below
/// the sternal notch), the underside 5.5 cm below the bust point, and
/// the close-fitting jersey back on the ribs 11.5 cm below the bust point
/// (the 10th rib on real women, ANSUR II 2012) instead of hanging down to
/// the waist.
pub fn chest(base: BaseBody) -> Option<Chest> {
    let k = PER_170;
    let c = |depth_cm: f32, apex_x_cm: f32, apex_h, top_h, under_h, outer, dip| Chest {
        depth: depth_cm / 100.0 * k,
        apex_x: apex_x_cm / 100.0 * k,
        apex_h,
        top_h,
        under_h,
        outer,
        dip,
        tight_h: JERSEY_HANG_H,
        tail: 0.0,
    };
    // The jersey back on the ribs 11.5 cm (1.70 m rider) below the bust
    // point, about a fifth of the depth still out there (so at the waist
    // it hangs 2 – 8 mm away).
    let fitted = |c: Chest, tail| Chest {
        tight_h: c.apex_h - 0.115 * k,
        tail,
        ..c
    };
    match base {
        BaseBody::A => None,
        BaseBody::B => Some(fitted(c(4.0, 9.5, 0.3055, 0.395, 0.2475, 0.11, 0.2), 0.2)),
        BaseBody::BAthletic => Some(fitted(c(2.25, 9.25, 0.309, 0.397, 0.251, 0.10, 0.25), 0.25)),
        BaseBody::BCurvy => Some(fitted(c(6.0, 10.0, 0.294, 0.392, 0.237, 0.11, 0.15), 0.2)),
        BaseBody::C => Some(c(1.5, 9.5, 0.29, 0.38, 0.235, 0.10, 0.3)),
    }
}

/// From 1 at `t` = 0 to 0 at `t` = 1 with zero slope at both ends and
/// the least bend between (two parabolas): the chest's soft arcs.
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        1.0 - 2.0 * t * t
    } else {
        2.0 * (1.0 - t) * (1.0 - t)
    }
}

impl Chest {
    /// Across (0 … 1) at `x` from the middle: the shallow dip in the
    /// middle, full at the fullest point, wrapping round to nothing
    /// [`Chest::outer`] further out; smooth (C1) everywhere, also at the
    /// middle.
    pub fn across(&self, x: f32) -> f32 {
        let ax = x.abs();
        if ax <= self.apex_x {
            1.0 - self.dip * ease(ax / self.apex_x)
        } else {
            ease((ax - self.apex_x) / self.outer)
        }
    }

    /// Above the fullest point (0 … 1): a soft even arc from the top
    /// edge (no step: zero slope there).
    fn above(&self, h: f32) -> f32 {
        ease((h - self.apex_h) / (self.top_h - self.apex_h))
    }

    /// The jersey's profile up the body (0 … 1): above the fullest point
    /// the chest's arc; below it the fabric spans from the fullest point
    /// down to the ribs ([`Chest::tight_h`]) and on past the waist
    /// ([`JERSEY_HANG_H`]) with the small [`Chest::tail`], never following
    /// the underside.
    pub fn jersey_up(&self, h: f32) -> f32 {
        if h >= self.apex_h {
            return self.above(h);
        }
        let smooth = |t: f32| {
            let t = t.clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        if self.tail <= 0.0 {
            return smooth((h - JERSEY_HANG_H) / (self.apex_h - JERSEY_HANG_H));
        }
        // Close-fitting: down to the ribs at `tight_h`, then the small
        // tail to the waist (both pieces flat where they meet: C1).
        if h >= self.tight_h {
            self.tail
                + (1.0 - self.tail) * smooth((h - self.tight_h) / (self.apex_h - self.tight_h))
        } else {
            self.tail * smooth((h - JERSEY_HANG_H) / (self.tight_h - JERSEY_HANG_H))
        }
    }

    /// The body's profile up the torso (0 … 1): the jersey's above the
    /// fullest point, below it rounding in to the lower edge.
    pub fn body_up(&self, h: f32) -> f32 {
        if h >= self.apex_h {
            return self.above(h);
        }
        let t = (self.apex_h - h) / (self.apex_h - self.under_h);
        if t >= 1.0 {
            0.0
        } else {
            (std::f32::consts::FRAC_PI_2 * t).cos()
        }
    }
}

/// How far forward the jersey (every torso layer) stands out of the
/// ribs at `x` from the middle and height `h` above the torso's pivot
/// for base body `base` (m; 0 on A).
pub fn jersey_push(base: BaseBody, x: f32, h: f32) -> f32 {
    chest(base).map_or(0.0, |c| c.depth * c.across(x) * c.jersey_up(h))
}

/// How far forward the body's chest stands out of the ribs (m): the
/// jersey's field above the fullest point, the underside below.
pub fn body_push(base: BaseBody, x: f32, h: f32) -> f32 {
    chest(base).map_or(0.0, |c| c.depth * c.across(x) * c.body_up(h))
}

/// The share (0 … 1) of the chest's push a point gets by where it lies
/// round the torso: 1 on the front, fading out toward the sides, 0 on
/// the back (the pockets). `q` is on the figure's outline (rest pose).
pub fn front_share(f: Figure, q: Vec3) -> f32 {
    let pivot = Vec3::from(crate::rider::body::TORSO_PIVOT);
    let h = q.y - pivot.y;
    let rings = &crate::rider::JERSEY_SHELL;
    let at = |col: usize| {
        if h <= rings[0][0] {
            return rings[0][col];
        }
        for w in rings.windows(2) {
            if h <= w[1][0] {
                let t = (h - w[0][0]) / (w[1][0] - w[0][0]);
                return w[0][col] + (w[1][col] - w[0][col]) * t;
            }
        }
        rings[rings.len() - 1][col]
    };
    let (_, sz) = factors_at(f, h);
    let n = -(q.z - pivot.z - at(3) * sz) / (at(2) * sz);
    let t = ((n - 0.15) / 0.55).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The chest's forward push (m, along −z) of a point `q` on figure `f`'s
/// outline: [`jersey_push`] by its [`front_share`].
pub fn chest_offset(f: Figure, q: Vec3) -> f32 {
    let pivot = Vec3::from(crate::rider::body::TORSO_PIVOT);
    let push = jersey_push(f.base, q.x, q.y - pivot.y);
    if push <= 0.0 {
        return 0.0;
    }
    push * front_share(f, q)
}

/// Whether the meshes of the rig node `name` follow the torso's outline.
pub fn follows_outline(name: &str) -> bool {
    name == PELVIS || name == TORSO || name == KIT_BAND || name == KIT_SASH
}

/// `m` (the rider model, rest pose) with the meshes on the torso and the
/// pelvis moved to figure `f` ([`warp`]); every node, name, anchor and
/// transform as before. The plain figure returns `m` unchanged.
pub fn shaped(m: &Model, f: Figure) -> Model {
    let mut out = m.clone();
    for (i, prims) in shaped_nodes(m, f) {
        out.nodes[i].primitives = prims;
    }
    out
}

/// Only the nodes [`shaped`] changes for figure `f`: (node index, its
/// moved primitives), in node order; empty for the plain figure. Every
/// other node is `m`'s as it is – a figure costs these few meshes, not a
/// whole copy of the rider model (3.8 MB each; the iPhone in a room of 40
/// riders of every figure, spec 14 Phase 10, 10G *Other riders' memory*).
pub fn shaped_nodes(m: &Model, f: Figure) -> Vec<(usize, Vec<crate::model::Primitive>)> {
    let mut out = Vec::new();
    if f.is_plain() {
        return out;
    }
    for i in 0..m.nodes.len() {
        let Some(r) = crate::rider::rig_node(m, i) else {
            continue;
        };
        if !follows_outline(&m.nodes[r].name) || m.nodes[i].primitives.is_empty() {
            continue;
        }
        let w = m.world(i);
        let inv = w.inverse();
        let pivot = Vec3::from(crate::rider::body::TORSO_PIVOT);
        let mut prims = m.nodes[i].primitives.clone();
        for p in &mut prims {
            let mut pushed = Vec::with_capacity(p.positions.len());
            for (v, n) in p.positions.iter_mut().zip(p.normals.iter_mut()) {
                let at = w.transform_point3(Vec3::from(*v));
                let (sx, sz) = factors_at(f, at.y - pivot.y);
                let q = outline(f, at);
                let push = chest_offset(f, q);
                pushed.push(push > 0.0);
                *v = inv.transform_point3(q - Vec3::Z * push).to_array();
                // The normal under the scaling (its inverse transpose; the
                // factors change slowly with the height).
                let nw = w.transform_vector3(Vec3::from(*n));
                let nw = Vec3::new(nw.x / sx, nw.y, nw.z / sz).normalize_or_zero();
                *n = inv.transform_vector3(nw).normalize_or_zero().to_array();
            }
            // The chest bends. Recompute the normals where it pushes
            // the cloth, leaving the shared shoulder shading intact.
            if pushed.contains(&true) {
                smooth_normals_where(p, |i| pushed[i]);
            }
        }
        out.push((i, prims));
    }
    out
}

/// Area-weighted smooth vertex normals of `p` from its triangles
/// (`crate::mesh::Shape::add_smooth`'s rule); vertices of no triangle
/// keep theirs.
pub fn smooth_normals(p: &mut crate::model::Primitive) {
    smooth_normals_where(p, |_| true);
}

fn smooth_normals_where(p: &mut crate::model::Primitive, moved: impl Fn(usize) -> bool) {
    let mut acc = vec![Vec3::ZERO; p.positions.len()];
    for t in p.indices.chunks(3) {
        let [a, b, c] = [0, 1, 2].map(|k| Vec3::from(p.positions[t[k] as usize]));
        let n = (b - a).cross(c - a);
        for &i in t {
            acc[i as usize] += n;
        }
    }
    for (i, (n, a)) in p.normals.iter_mut().zip(acc).enumerate() {
        if moved(i) && a.length_squared() > 0.0 {
            *n = a.normalize().to_array();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The plain figure changes nothing; the outline is continuous, 1
    /// everywhere for A in the standard cut, and the stated measures
    /// hold (4S F2).
    #[test]
    fn the_figures_have_the_stated_proportions() {
        let a = Figure::default();
        assert!(a.is_plain());
        for h in [-0.3f32, -0.1, 0.0, 0.1, 0.2, 0.35, 0.45, 0.6] {
            assert_eq!(factors_at(a, h), (1.0, 1.0));
        }
        let b = proportions(BaseBody::B);
        assert!((b.shoulders - 0.90).abs() < 0.011, "about 10 % narrower");
        assert!((b.hips - 1.08).abs() < 0.011, "about 8 % wider");
        assert!((b.hands - 0.92).abs() < 0.011 && (b.feet - 0.92).abs() < 0.011);
        assert!(b.neck < 1.0 && b.upper_arm < 1.0 && b.waist < 0.9);
        let ath = proportions(BaseBody::BAthletic);
        let curvy = proportions(BaseBody::BCurvy);
        let c = proportions(BaseBody::C);
        // B-athletic: narrower hips, more muscle in legs and shoulders.
        assert!(ath.hips < b.hips && ath.thigh > b.thigh && ath.shin > b.shin);
        assert!(ath.shoulders > b.shoulders && ath.upper_arm > b.upper_arm);
        // B-curvy: wider hips, fuller thighs, a stronger waist line.
        assert!(curvy.hips > b.hips && curvy.thigh > b.thigh && curvy.waist < b.waist);
        // C between A and B.
        for (x, y) in [
            (c.shoulders, b.shoulders),
            (c.hips, b.hips),
            (c.waist, b.waist),
            (c.neck, b.neck),
            (c.hands, b.hands),
        ] {
            assert!((x - 1.0).abs() < (y - 1.0).abs() && (x - 1.0) * (y - 1.0) > 0.0);
        }
        // The women's cut follows the waist; the standard cut less.
        for base in BaseBody::ALL {
            let p = proportions(base);
            assert!(p.jersey_waist(true) <= p.jersey_waist(false));
        }
        // Continuous and positive.
        for f in Figure::all() {
            let mut last = factors_at(f, -0.5);
            for k in 0..=200 {
                let h = -0.5 + k as f32 * 0.006;
                let now = factors_at(f, h);
                assert!(now.0 > 0.7 && now.0 < 1.3 && now.1 > 0.8 && now.1 < 1.2);
                assert!((now.0 - last.0).abs() < 0.02, "{f:?} at {h}");
                last = now;
            }
        }
    }

    /// The default cut is the women's on the feminine bodies only.
    #[test]
    fn the_automatic_cut_follows_the_body() {
        for base in BaseBody::ALL {
            let mut l = RiderLook::default();
            l.character.base = base;
            assert_eq!(Figure::of(&l).women_cut, base.is_feminine());
            l.design.cut = KitCut::Standard;
            assert!(!Figure::of(&l).women_cut);
            l.design.cut = KitCut::Women;
            assert!(Figure::of(&l).women_cut);
        }
    }

    /// The rest-pose points of node `name`'s meshes in `m`.
    fn points(m: &Model, name: &str) -> Vec<Vec3> {
        let i = m.node(name).unwrap_or_else(|| panic!("{name}"));
        let w = m.world(i);
        m.nodes[i]
            .primitives
            .iter()
            .flat_map(|p| p.positions.iter())
            .map(|v| w.transform_point3(Vec3::from(*v)))
            .collect()
    }

    /// The widest |x| of `pts` within 1 cm of height `y`.
    fn half_width(pts: &[Vec3], y: f32) -> f32 {
        pts.iter()
            .filter(|p| (p.y - y).abs() < 0.01)
            .map(|p| p.x.abs())
            .fold(0.0, f32::max)
    }

    /// A figure's rider for the others' avatars and the photographers is
    /// the rider model with only the figure's changed nodes
    /// (`shipped::rider_primitives`): the same meshes as its whole model,
    /// and the changed nodes a small share of it – a phone in a room of
    /// every figure keeps those, not a 3.8 MB copy per figure (10G
    /// *Other riders' memory*).
    #[test]
    fn a_figure_costs_its_changed_nodes_not_a_model() {
        let bytes = |ps: &[crate::model::Primitive]| -> usize {
            ps.iter()
                .map(|p| p.positions.len() * 24 + p.indices.len() * 4 + p.uvs.len() * 8)
                .sum()
        };
        let plain = crate::shipped::rider_model();
        let whole: usize = plain.nodes.iter().map(|n| bytes(&n.primitives)).sum();
        assert!(crate::shipped::figure_nodes(Figure::default()).is_empty());
        for f in Figure::all().filter(|f| !f.is_plain()) {
            let nodes = crate::shipped::figure_nodes(f);
            assert!(!nodes.is_empty(), "{f:?}");
            let changed: usize = nodes.iter().map(|(_, p)| bytes(p)).sum();
            assert!(changed * 4 < whole, "{f:?}: {changed} of {whole} bytes");
            let m = crate::shipped::rider_model_for(f);
            for i in 0..plain.nodes.len() {
                assert_eq!(
                    crate::shipped::rider_primitives(f, i),
                    &m.nodes[i].primitives[..],
                    "{f:?} node {i}"
                );
            }
        }
    }

    /// Every figure keeps the rider model's nodes, names, transforms and
    /// triangles (the rig, the anchors and the limb lengths: the pose
    /// and the IK hold), body A in the standard cut is the shipped model
    /// itself, and the measures come out as stated (4S F2): printed for
    /// the record.
    #[test]
    fn the_figures_keep_the_rig_and_have_their_widths() {
        use ocw_core::Character;
        let plain = crate::shipped::rider_model();
        assert!(std::ptr::eq(
            crate::shipped::rider_model_for(Figure::default()),
            plain
        ));
        let pivot = Vec3::from(crate::rider::body::TORSO_PIVOT);
        let measure = |f: Figure| {
            let m = crate::shipped::rider_model_for(f);
            let c = Character {
                base: f.base,
                ..Character::default()
            };
            let arm = m.node(UPPER_ARM[1]).unwrap();
            let thigh = m.node(THIGH[1]).unwrap();
            let jersey = points(m, TORSO);
            let seat = points(m, PELVIS);
            (
                2.0 * crate::rider::node_translation(m, arm, &c).x,
                2.0 * half_width(&jersey, pivot.y + 0.42),
                2.0 * half_width(&jersey, pivot.y + 0.14),
                2.0 * half_width(&seat, -0.07),
                2.0 * crate::rider::node_translation(m, thigh, &c).x,
            )
        };
        let a = measure(Figure::default());
        for f in Figure::all() {
            let m = crate::shipped::rider_model_for(f);
            assert_eq!(m.nodes.len(), plain.nodes.len());
            assert_eq!(m.triangles(), plain.triangles(), "{f:?}");
            for (x, y) in m.nodes.iter().zip(&plain.nodes) {
                assert_eq!(x.name, y.name);
                assert_eq!(
                    (x.translation, x.rotation, x.scale),
                    (y.translation, y.rotation, y.scale)
                );
            }
            let k = measure(f);
            println!(
                "{:?} {}: shoulder joints {:.3} m ({:.0} %), jersey at the shoulders {:.3} m, waist {:.3} m ({:.0} %), seat {:.3} m ({:.0} %), hip joints {:.3} m",
                f.base,
                if f.women_cut {
                    "women's cut"
                } else {
                    "standard cut"
                },
                k.0,
                100.0 * k.0 / a.0,
                k.1,
                k.2,
                100.0 * k.2 / a.2,
                k.3,
                100.0 * k.3 / a.3,
                k.4
            );
            let p = proportions(f.base);
            assert!((k.0 / a.0 - p.shoulder_joints()).abs() < 1e-3, "{f:?}");
            assert!((k.1 / a.1 - p.shoulders).abs() < 0.02, "{f:?}");
            assert!((k.3 / a.3 - p.hips).abs() < 0.01, "{f:?}");
            assert!((k.4 / a.4 - p.hip_joints()).abs() < 1e-3, "{f:?}");
        }
        // B: about 10 % narrower shoulders, 8 % wider hips, a waist in the
        // women's cut.
        let b = measure(Figure {
            base: BaseBody::B,
            women_cut: true,
        });
        assert!((b.1 / a.1 - 0.90).abs() < 0.011 && (b.3 / a.3 - 1.08).abs() < 0.011);
        assert!(b.2 / a.2 < 0.9, "a visible waist");
    }

    /// The kit's cut on every body (4S F2): the women's jersey is
    /// narrower at the waist than the standard one, and the bib's seat
    /// stays inside the jersey's hem.
    #[test]
    fn the_cut_fits_every_body() {
        let pivot = Vec3::from(crate::rider::body::TORSO_PIVOT);
        let hem = pivot.y + crate::rider::JERSEY_SHELL[0][0];
        for base in BaseBody::ALL {
            let std = Figure {
                base,
                women_cut: false,
            };
            let women = Figure {
                base,
                women_cut: true,
            };
            let waist = |f: Figure| {
                half_width(
                    &points(crate::shipped::rider_model_for(f), TORSO),
                    pivot.y + 0.14,
                )
            };
            assert!(waist(women) < waist(std), "{base:?}");
            for f in [std, women] {
                let m = crate::shipped::rider_model_for(f);
                let jersey = points(m, TORSO);
                let hem_w = half_width(&jersey, hem + 0.003);
                let seat = points(m, PELVIS)
                    .into_iter()
                    .filter(|p| p.y > hem + 0.01)
                    .map(|p| p.x.abs())
                    .fold(0.0, f32::max);
                assert!(seat < hem_w, "{f:?}: seat {seat} hem {hem_w}");
            }
        }
    }

    /// The pose and the IK of body A are as before (4S F2): its rig for
    /// every build has the rest rig's shoulders and the build's hips; the
    /// other bodies bring the shoulders in and the hips out by their
    /// proportions; the limb lengths never change.
    #[test]
    fn body_a_keeps_its_rig() {
        use ocw_core::{BodyShape, Character};
        let rig = crate::shipped::rider_rig();
        for shape in BodyShape::ALL {
            let c = Character {
                shape,
                ..Character::default()
            };
            let g = crate::rider::girth_of(TORSO, &c);
            let r = rig.for_body(&c);
            assert_eq!(r.shoulders, rig.shoulders);
            for s in 0..2 {
                assert_eq!(r.hips[s].x, rig.hips[s].x * g.x);
            }
            for base in BaseBody::ALL {
                let p = proportions(base);
                let r = rig.for_body(&Character { base, ..c });
                assert!((r.shoulders[1].x - rig.shoulders[1].x * p.shoulder_joints()).abs() < 1e-6);
                assert!((r.hips[1].x - rig.hips[1].x * g.x * p.hip_joints()).abs() < 1e-6);
                assert_eq!(
                    (r.thigh, r.shin, r.upper_arm, r.forearm),
                    (rig.thigh, rig.shin, rig.upper_arm, rig.forearm)
                );
            }
        }
    }
    // --- The chest (4S F2 *The chest*, the plan of 2026-12-13) ---------

    /// The feminine bodies and C, in both cuts.
    fn chest_figures() -> Vec<Figure> {
        Figure::all().filter(|f| chest(f.base).is_some()).collect()
    }

    /// Metres of the model → centimetres of a 1.70 m rider.
    fn cm170(m: f32) -> f32 {
        m / PER_170 * 100.0
    }

    /// The torso's mesh vertices of figure `f` with each one's push out
    /// of the outline (m, forward): (position, push, primitive's
    /// material name).
    fn torso_pushes(f: Figure) -> Vec<(Vec3, f32, String)> {
        let plain = crate::shipped::rider_model();
        let m = crate::shipped::rider_model_for(f);
        let i = m.node(TORSO).unwrap();
        let w = m.world(i);
        let mut out = Vec::new();
        for (p, q) in m.nodes[i].primitives.iter().zip(&plain.nodes[i].primitives) {
            let name = m.materials[p.material].name.clone();
            for (a, b) in p.positions.iter().zip(&q.positions) {
                let now = w.transform_point3(Vec3::from(*a));
                let flat = outline(f, w.transform_point3(Vec3::from(*b)));
                out.push((now, flat.z - now.z, name.clone()));
            }
        }
        out
    }

    /// The plan's depths beyond the ribs at the fullest point, for a
    /// 1.70 m rider (cm): B-athletic 2.25, B 4, B-curvy 6 (C 1.5).
    fn planned_depth_cm(b: BaseBody) -> f32 {
        match b {
            BaseBody::BAthletic => 2.25,
            BaseBody::B => 4.0,
            BaseBody::BCurvy => 6.0,
            BaseBody::C => 1.5,
            BaseBody::A => 0.0,
        }
    }

    /// The chest's place and depth per body (4S F2), measured on the
    /// shaped model for a 1.70 m rider: the depth at the fullest point
    /// within 3 mm of the plan; the fullest points 18 – 20 cm apart; the
    /// top edge starting at the 2nd rib, 4 – 6 cm below the collarbone on
    /// the feminine bodies (6 – 8 cm on C); the body's lower
    /// edge a hand's width (8 – 10 cm; 8 – 11 cm on the feminine bodies)
    /// above the waist; the fullest point
    /// about halfway between the shoulder and the elbow with the arms
    /// hanging (the idle stance), within 2.5 cm; B-athletic smaller and
    /// higher, B-curvy fuller, wider and lower than B. Printed for the
    /// record.
    #[test]
    fn the_chest_has_its_planned_place_and_depth() {
        use ocw_core::Character;
        let pivot = Vec3::from(crate::rider::body::TORSO_PIVOT);
        assert!(chest(BaseBody::A).is_none());
        for f in Figure::all().filter(|f| f.base == BaseBody::A) {
            assert!(torso_pushes(f).iter().all(|(_, d, _)| d.abs() < 1e-6));
        }
        // The collarbone level with the shoulder joints.
        assert!((COLLARBONE_H - crate::rider::body::SHOULDER_HEIGHT).abs() < 0.01);
        for f in chest_figures() {
            let c = chest(f.base).unwrap();
            // The field: its fullest point (sampled finely).
            let (mut best, mut at) = (0.0f32, (0.0f32, 0.0f32));
            for i in 0..=400 {
                for j in 0..=300 {
                    let (x, h) = (i as f32 * 0.0005, 0.1 + j as f32 * 0.001);
                    let d = jersey_push(f.base, x, h);
                    if d > best {
                        (best, at) = (d, (x, h));
                    }
                }
            }
            let depth = cm170(best);
            let want = planned_depth_cm(f.base);
            assert!((depth - want).abs() < 0.3, "{f:?}: {depth} cm, plan {want}");
            let apart = 2.0 * cm170(at.0);
            assert!((18.0..=20.0).contains(&apart), "{f:?}: {apart} cm apart");
            // The top edge: the highest point still 1 mm out.
            let top = (0..2000)
                .map(|k| 0.30 + k as f32 * 0.0001)
                .filter(|h| jersey_push(f.base, at.0, *h) > 0.001 * PER_170)
                .fold(0.0, f32::max);
            let below_collar = cm170(COLLARBONE_H - top);
            let want_top = if f.base.is_feminine() {
                4.0..=6.0
            } else {
                6.0..=8.0
            };
            assert!(
                want_top.contains(&below_collar),
                "{f:?}: top {below_collar} cm below the collarbone"
            );
            // The body's lower edge, a hand's width above the waist.
            let under = (0..2000)
                .map(|k| 0.10 + k as f32 * 0.0001)
                .find(|h| body_push(f.base, at.0, *h) > 0.001 * PER_170)
                .unwrap();
            let above_waist = cm170(under - KEY_HEIGHTS[3]);
            // A hand's width (C), a little more since the feminine
            // chests sit at the middle of the upper arm (2026-12-17).
            let want_waist = if f.base.is_feminine() {
                8.0..=11.0
            } else {
                8.0..=10.0
            };
            assert!(
                want_waist.contains(&above_waist),
                "{f:?}: lower edge {above_waist} cm above the waist"
            );
            // The mesh: every torso vertex moved exactly by the field
            // (its share round the body), and the fullest vertex near the
            // field's depth (the rows are 4 cm apart).
            let pushes = torso_pushes(f);
            let most = pushes.iter().map(|(_, d, _)| *d).fold(0.0, f32::max);
            assert!(
                cm170(best - most) < 0.4 && most <= best + 1e-5,
                "{f:?}: mesh {most}"
            );
            // Halfway between shoulder and elbow, standing at ease.
            let ch = Character {
                base: f.base,
                height_cm: 170,
                ..Character::default()
            };
            let rig = crate::shipped::rider_rig().for_body(&ch);
            let pose = crate::pose::idle(&rig, 0.0);
            let m = posed(crate::shipped::rider_model_for(f), &ch, &pose);
            let y = |n: &str| m.world(m.node(n).unwrap()).translation.y;
            let mid = 0.5 * (y(UPPER_ARM[1]) + y(FOREARM[1]));
            let torso = m.world(m.node(TORSO).unwrap());
            let apex =
                torso.transform_point3(Vec3::new(at.0, pivot.y + at.1, pivot.z - 0.11) - pivot);
            let off = (apex.y - mid) / ch.scale() / PER_170 * 100.0;
            println!(
                "{f:?}: depth {depth:.2} cm (mesh {:.2}), fullest points {apart:.1} cm apart at {:.1} cm above the pivot, top edge {below_collar:.1} cm below the collarbone, lower edge {above_waist:.1} cm above the waist, {off:+.1} cm from halfway shoulder – elbow",
                cm170(most),
                cm170(at.1),
            );
            assert!(off.abs() < 2.5, "{f:?}: {off} cm off halfway");
            let _ = c;
        }
        // B-athletic smaller, a little higher, flatter; B-curvy fuller,
        // a wider base, the fullest point a little lower.
        let [b, ath, curvy] =
            [BaseBody::B, BaseBody::BAthletic, BaseBody::BCurvy].map(|b| chest(b).unwrap());
        assert!(ath.depth < b.depth && b.depth < curvy.depth);
        assert!(ath.apex_h > b.apex_h && curvy.apex_h < b.apex_h);
        assert!(ath.apex_x + ath.outer < b.apex_x + b.outer);
        assert!(curvy.apex_x + curvy.outer > b.apex_x + b.outer);
        assert!(curvy.under_h < b.under_h && ath.under_h > b.under_h);
    }

    /// One rounded mass with a shallow dip in the middle (4S F2): across
    /// at the fullest height the push rises from the middle to the
    /// fullest points without a step, the middle at 65 – 90 % of them;
    /// the side profile a soft arc: rising evenly from the top edge to
    /// the fullest point (no step, no second bump), and below it the
    /// jersey spanning down without a dent.
    #[test]
    fn the_chest_is_one_rounded_mass() {
        for f in chest_figures() {
            let c = chest(f.base).unwrap();
            let mid = jersey_push(f.base, 0.0, c.apex_h);
            let full = jersey_push(f.base, c.apex_x, c.apex_h);
            assert!(
                (0.65..=0.9).contains(&(mid / full)),
                "{f:?}: {mid} / {full}"
            );
            // Across: monotone up to the fullest point, then down, slopes
            // bounded (no step).
            let mut last = mid;
            for k in 1..=200 {
                let x = c.apex_x * 2.0 * k as f32 / 200.0;
                let d = jersey_push(f.base, x, c.apex_h);
                if x <= c.apex_x + 1e-4 {
                    assert!(d >= last - 1e-7, "{f:?} at {x}");
                } else {
                    assert!(d <= last + 1e-7, "{f:?} at {x}");
                }
                assert!((d - last).abs() < 0.04 * c.depth, "{f:?}: a step at {x}");
                last = d;
            }
            // Up the body at the fullest point: rising to the apex, then
            // falling to the top edge, no steps.
            let mut last = jersey_push(f.base, c.apex_x, 0.05);
            for k in 1..=400 {
                let h = 0.05 + k as f32 * 0.001;
                let d = jersey_push(f.base, c.apex_x, h);
                if h <= c.apex_h + 1e-4 {
                    assert!(d >= last - 1e-7, "{f:?} at {h}");
                } else {
                    assert!(d <= last + 1e-7, "{f:?} at {h}");
                }
                assert!((d - last).abs() < 0.04 * c.depth, "{f:?}: a step at {h}");
                last = d;
            }
            // The top edge starts gently: the slope near it far below the
            // slope halfway.
            let slope = |h: f32| {
                (jersey_push(f.base, c.apex_x, h) - jersey_push(f.base, c.apex_x, h + 0.001))
                    / 0.001
            };
            assert!(slope(c.top_h - 0.004) < 0.25 * slope(0.5 * (c.apex_h + c.top_h)));
        }
    }

    /// The jersey is never inside the body (4S F2): over the whole front
    /// the jersey's push is at least the body's (the fabric spans below
    /// the fullest point instead of following the underside), every
    /// vertex of the jersey's mesh is out by its share of it, and at the
    /// waist the jersey still hangs a few millimetres away from the body
    /// (2 – 8 mm for a 1.70 m rider).
    #[test]
    fn the_jersey_is_never_inside_the_body() {
        let pivot = Vec3::from(crate::rider::body::TORSO_PIVOT);
        for f in chest_figures() {
            let c = chest(f.base).unwrap();
            for i in 0..=200 {
                for j in 0..=400 {
                    let (x, h) = (-0.2 + i as f32 * 0.002, j as f32 * 0.001);
                    let (jp, bp) = (jersey_push(f.base, x, h), body_push(f.base, x, h));
                    assert!(jp >= bp - 1e-7, "{f:?} at {x}, {h}: jersey {jp} body {bp}");
                }
            }
            let gap = cm170(jersey_push(f.base, c.apex_x, KEY_HEIGHTS[3])) * 10.0;
            let want = if f.base.is_feminine() {
                2.0..=8.0
            } else {
                0.5..=8.0
            };
            assert!(want.contains(&gap), "{f:?}: {gap} mm at the waist");
            for (p, d, _) in torso_pushes(f) {
                let q = Vec3::new(p.x, p.y, p.z + d);
                let body = body_push(f.base, p.x, p.y - pivot.y) * front_share(f, q);
                assert!(d >= body - 1e-5, "{f:?}: {p} out {d}, body {body}");
            }
        }
    }

    /// The zip runs straight over the middle and follows the arc (4S
    /// F2): every point of it moves with the jersey's front at x = 0.
    #[test]
    fn the_zip_follows_the_chest() {
        let pivot = Vec3::from(crate::rider::body::TORSO_PIVOT);
        for f in chest_figures() {
            let pushes = torso_pushes(f);
            let zip: Vec<_> = pushes.iter().filter(|(_, _, m)| m == "accent").collect();
            assert!(
                zip.len() >= 2 * crate::rider::ZIP_ROWS.len(),
                "{}",
                zip.len()
            );
            for (p, d, _) in &zip {
                assert!(p.x.abs() < 0.01, "{f:?}: the zip off the middle at {p}");
                let h = p.y - pivot.y;
                let want = jersey_push(f.base, 0.0, h);
                assert!(
                    (d - want).abs() < 0.0015,
                    "{f:?}: zip at {h} moved {d}, front {want}"
                );
            }
        }
    }

    /// The chest is symmetric: every vertex of the torso's meshes has its
    /// mirror image across the middle (within 0.1 mm).
    #[test]
    fn the_chest_is_symmetric() {
        for f in chest_figures() {
            let pts: Vec<Vec3> = torso_pushes(f).into_iter().map(|(p, _, _)| p).collect();
            for p in &pts {
                let m = Vec3::new(-p.x, p.y, p.z);
                let near = pts.iter().map(|q| q.distance(m)).fold(f32::MAX, f32::min);
                assert!(near < 1e-4, "{f:?}: {p} has no mirror ({near})");
            }
        }
    }

    /// No hard edges on the chest (4S F2): on the jersey's shell over the
    /// chest (between the waist and the shoulders' ring, on the front)
    /// neighbouring faces meet at no more than 36° (body A's own twelve-
    /// sided shell: 23°; the old separate lobes cut into the jersey at
    /// right angles), and the vertex normals are smooth – shared by the
    /// faces round them, within 36° of each and at most 8° more than on
    /// body A's shell; printed for the record.
    #[test]
    fn the_chest_has_no_hard_edges() {
        let pivot = Vec3::from(crate::rider::body::TORSO_PIVOT);
        let worst = |m: &Model| {
            let i = m.node(TORSO).unwrap();
            let w = m.world(i);
            let p = m.nodes[i]
                .primitives
                .iter()
                .find(|p| m.materials[p.material].name == "jersey")
                .expect("the jersey");
            let at = |k: u32| w.transform_point3(Vec3::from(p.positions[k as usize]));
            let tris: Vec<[u32; 3]> = p.indices.chunks(3).map(|t| [t[0], t[1], t[2]]).collect();
            let normal =
                |t: &[u32; 3]| (at(t[1]) - at(t[0])).cross(at(t[2]) - at(t[0])).normalize();
            let region = |t: &[u32; 3]| {
                let c = (at(t[0]) + at(t[1]) + at(t[2])) / 3.0;
                let h = c.y - pivot.y;
                (0.15..0.41).contains(&h) && c.z < pivot.z - 0.04
            };
            let mut edges: std::collections::HashMap<(u32, u32), Vec<usize>> = Default::default();
            for (k, t) in tris.iter().enumerate() {
                for e in 0..3 {
                    let (a, b) = (t[e], t[(e + 1) % 3]);
                    edges.entry((a.min(b), a.max(b))).or_default().push(k);
                }
            }
            let mut edge = 0.0f32;
            for faces in edges.values() {
                if let [a, b] = faces[..]
                    && region(&tris[a])
                    && region(&tris[b])
                {
                    let ang = normal(&tris[a])
                        .angle_between(normal(&tris[b]))
                        .to_degrees();
                    edge = edge.max(ang);
                }
            }
            let mut vertex = 0.0f32;
            for t in tris.iter().filter(|t| region(t)) {
                let n = normal(t);
                for k in t {
                    let vn = w
                        .transform_vector3(Vec3::from(p.normals[*k as usize]))
                        .normalize();
                    vertex = vertex.max(vn.angle_between(n).to_degrees());
                }
            }
            (edge, vertex)
        };
        let (a_edge, a_vertex) = worst(crate::shipped::rider_model());
        for f in chest_figures() {
            let (edge, vertex) = worst(crate::shipped::rider_model_for(f));
            println!(
                "{f:?}: neighbouring faces ≤ {edge:.1}° (A {a_edge:.1}°), vertex normals ≤ {vertex:.1}° (A {a_vertex:.1}°)"
            );
            assert!(edge <= 36.0, "{f:?}: faces at {edge}°");
            assert!(
                vertex <= 36.0 && vertex <= a_vertex + 8.0,
                "{f:?}: a vertex normal {vertex}° off"
            );
        }
    }

    /// The rider model for `c` posed by `pose` (the renderer's way: the
    /// joints spread for the body, the pelvis placed, the rider scaled).
    fn posed(m: &Model, c: &ocw_core::Character, pose: &crate::pose::Pose) -> Model {
        let mut m = m.clone();
        for i in 0..m.nodes.len() {
            m.nodes[i].translation = crate::rider::node_translation(&m, i, c);
        }
        pose.apply(&mut m);
        let scale = c.scale();
        if let Some(i) = m.node(PELVIS) {
            m.nodes[i].translation = pose.pelvis.0 / scale;
        }
        if let Some(i) = m.node("rider") {
            m.nodes[i].scale = Vec3::splat(scale);
        }
        m
    }

    /// Node `name`'s vertices of `m` (posed) with the girth of `c`.
    fn world_points(m: &Model, name: &str, c: &ocw_core::Character) -> Vec<Vec3> {
        let i = m.node(name).unwrap_or_else(|| panic!("{name}"));
        let (g, t) = crate::rider::girth_transform(m, i, c);
        let w = m.world(i);
        m.nodes[i]
            .primitives
            .iter()
            .flat_map(|p| p.positions.iter())
            .map(|v| w.transform_point3(g * Vec3::from(*v) + t))
            .collect()
    }

    /// The arms pass beside the chest (4S F2): in every hand position –
    /// standing at ease, on the hoods, in the drops, on the tops (the
    /// wrap), on a mountain bike's flat bar, on a time-trial bike's aero
    /// bars, with the phone in the hand –
    /// for every feminine body at 1.52, 1.70 and 1.90 m and the slimmest,
    /// normal and fullest build, no vertex of the chest (the jersey's
    /// front where it is pushed) lies inside an upper arm (the capsule
    /// round the shoulder – elbow line with the arm mesh's radius).
    #[test]
    fn the_arms_pass_beside_the_chest() {
        use crate::pose::{BodyFit, PoseParams, pose};
        use ocw_core::{BodyShape, Character, ProfileId};
        let positions: [(&str, ProfileId, PoseParams); 6] = [
            ("hoods", ProfileId::Road, PoseParams::default()),
            (
                "drops",
                ProfileId::Road,
                PoseParams {
                    drops: 1.0,
                    tuck: 1.0,
                    ..Default::default()
                },
            ),
            (
                "tops (wrap)",
                ProfileId::Road,
                PoseParams {
                    tops: 1.0,
                    ..Default::default()
                },
            ),
            ("flat bar", ProfileId::Mountain, PoseParams::default()),
            (
                "aero bars (wrap)",
                ProfileId::TimeTrial,
                PoseParams::default(),
            ),
            (
                "phone",
                ProfileId::Road,
                PoseParams {
                    phone: 1.0,
                    ..Default::default()
                },
            ),
        ];
        let mut tightest = f32::MAX;
        for f in chest_figures().into_iter().filter(|f| f.base.is_feminine()) {
            let model = crate::shipped::rider_model_for(f);
            let pushes = torso_pushes(f);
            for shape in [BodyShape::SuperSkinny, BodyShape::Normal, BodyShape::Obese] {
                for height_cm in [152u16, 170, 190] {
                    let c = Character {
                        base: f.base,
                        shape,
                        height_cm,
                        ..Character::default()
                    };
                    let rig = crate::shipped::rider_rig().for_body(&c);
                    let mut poses = vec![("standing".to_string(), crate::pose::idle(&rig, 0.0))];
                    for (name, profile, params) in &positions {
                        let bike = crate::shipped::bike_rig(*profile);
                        let body = BodyFit::new(&rig, &bike, c.scale());
                        poses.push((
                            name.to_string(),
                            pose(&body.rider, &body.bike, &body.fit, params),
                        ));
                    }
                    for (name, p) in &poses {
                        let m = posed(model, &c, p);
                        // The chest's vertices: the jersey's, pushed.
                        let torso = m.node(TORSO).unwrap();
                        let (g, t) = crate::rider::girth_transform(&m, torso, &c);
                        let w = m.world(torso);
                        // From the rest pose into the torso's frame, then posed.
                        let rest = model.world(torso).inverse();
                        let chest_pts: Vec<Vec3> = pushes
                            .iter()
                            .filter(|(_, d, mat)| *d > 0.002 && mat == "jersey")
                            .map(|(q, _, _)| w.transform_point3(g * rest.transform_point3(*q) + t))
                            .collect();
                        for s in 0..2 {
                            let arm = world_points(&m, UPPER_ARM[s], &c);
                            let a = m.world(m.node(UPPER_ARM[s]).unwrap()).translation;
                            let b = m.world(m.node(FOREARM[s]).unwrap()).translation;
                            let ab = Vec3::from(b - a);
                            let a = Vec3::from(a);
                            let dist = |q: Vec3| {
                                let t = ((q - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0);
                                q.distance(a + ab * t)
                            };
                            // The arm's radius: its mesh's widest point
                            // from the line, away from the shoulder's
                            // ball (the middle 80 %).
                            let r = arm
                                .iter()
                                .filter(|q| {
                                    let t = (*q - a).dot(ab) / ab.length_squared();
                                    (0.1..0.9).contains(&t)
                                })
                                .map(|q| dist(*q))
                                .fold(0.0, f32::max);
                            for q in &chest_pts {
                                let gap = dist(*q) - r;
                                tightest = tightest.min(gap);
                                assert!(
                                    gap > 0.0,
                                    "{f:?} {shape:?} {height_cm} cm {name} side {s}: the chest {q} {gap} m inside the upper arm"
                                );
                            }
                        }
                    }
                }
            }
        }
        println!("the chest's closest approach to an upper arm: {tightest:.3} m");
    }

    /// The far model (4S F2): the same outline and a simpler chest – the
    /// far shell's chest ring pushed by the field, the triangles the far
    /// file's; body A's far model is the file's.
    #[test]
    fn the_far_model_has_the_chest_too() {
        let plain = crate::shipped::rider_low_model();
        assert!(std::ptr::eq(
            crate::shipped::rider_low_model_for(Figure::default()),
            plain
        ));
        let pivot = Vec3::from(crate::rider::body::TORSO_PIVOT);
        for f in chest_figures() {
            let m = crate::shipped::rider_low_model_for(f);
            assert_eq!(m.triangles(), plain.triangles());
            let front = |m: &Model| {
                points(m, TORSO)
                    .into_iter()
                    .filter(|p| (p.y - pivot.y - 0.30).abs() < 0.002 && p.x.abs() < 0.12)
                    .map(|p| p.z)
                    .fold(f32::MAX, f32::min)
            };
            let flat = outline(f, Vec3::new(0.0, 0.0, front(plain))).z;
            let out = flat - front(m);
            let c = chest(f.base).unwrap();
            assert!(
                out > 0.6 * c.depth && out <= c.depth + 1e-4,
                "{f:?}: far chest {out}"
            );
        }
    }

    /// The near jersey's added rows and columns lie on body A's faceted
    /// shell (A's shape unchanged) and every triangle faces outwards.
    #[test]
    fn the_jersey_rows_keep_body_a() {
        use crate::rider::{Detail, jersey_body};
        let pivot = Vec3::from(crate::rider::body::TORSO_PIVOT);
        for detail in [Detail::High, Detail::Low] {
            let (verts, tris) = jersey_body(detail);
            for p in &verts {
                if p.y < pivot.y + 0.13 {
                    continue; // the hem's tilted ring
                }
                let poly =
                    crate::clothing::shell_section(detail, p.y).expect("below the shoulders");
                let d = crate::clothing::inside_distance(&poly, glam::Vec2::new(p.x, p.z));
                assert!(d.abs() < 1e-4, "{detail:?}: {p} off the shell by {d}");
            }
            for t in &tris {
                let [a, b, c] = t.map(|k| verts[k as usize]);
                let n = (b - a).cross(c - a);
                let centre = (a + b + c) / 3.0;
                let out = centre - Vec3::new(0.0, centre.y, pivot.z);
                assert!(
                    n.dot(out) > 0.0,
                    "{detail:?}: a triangle facing in at {centre}"
                );
            }
        }
        let (_, near) = jersey_body(Detail::High);
        let (_, far) = jersey_body(Detail::Low);
        println!(
            "jersey shell: near {} triangles, far {}",
            near.len(),
            far.len()
        );
    }

    /// The bust point – the centre of the chest – sits at the height of
    /// the middle of the upper arm (4S F2 *The chest's height*, decided
    /// 2026-12-17): on each feminine body, standing at ease with the arms
    /// hanging (its own rig, a 1.70 m rider), within 1.5 cm of halfway
    /// between the shoulder and the elbow joints. The underside (the
    /// body's lower edge) 4 – 7 cm below the bust point and the jersey
    /// back on the ribs about 11.5 cm below it (ANSUR II 2012: bust point
    /// − 10th rib height 11.5 ± 2.3 cm); the mesh's fullest row near the
    /// field's. Printed for the record with the distance below the sternal
    /// notch.
    #[test]
    fn the_chest_centre_is_at_the_middle_of_the_upper_arm() {
        use ocw_core::Character;
        let pivot = Vec3::from(crate::rider::body::TORSO_PIVOT);
        for f in chest_figures().into_iter().filter(|f| f.base.is_feminine()) {
            let c = chest(f.base).unwrap();
            // The field's fullest height (finely).
            let apex = (0..3000)
                .map(|j| 0.1 + j as f32 * 0.0001)
                .max_by(|a, b| {
                    jersey_push(f.base, c.apex_x, *a).total_cmp(&jersey_push(f.base, c.apex_x, *b))
                })
                .unwrap();
            // Standing at ease, arms hanging, the body's own rig.
            let ch = Character {
                base: f.base,
                height_cm: 170,
                ..Character::default()
            };
            let rig = crate::shipped::rider_rig().for_body(&ch);
            let pose = crate::pose::idle(&rig, 0.0);
            let m = posed(crate::shipped::rider_model_for(f), &ch, &pose);
            let torso = m.world(m.node(TORSO).unwrap());
            let at = |h: f32| torso.transform_point3(Vec3::new(c.apex_x, h, -0.11)).y;
            let mut offs = Vec::new();
            for s in 0..2 {
                let y = |n: &str| m.world(m.node(n).unwrap()).translation.y;
                let mid = 0.5 * (y(UPPER_ARM[s]) + y(FOREARM[s]));
                offs.push((at(apex) - mid) / ch.scale() / PER_170 * 100.0);
            }
            let below = cm170(COLLARBONE_H - apex);
            // The mesh's fullest vertex on the front (most pushed).
            let pushes = torso_pushes(f);
            let (p, _, _) = pushes.iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
            let rows = cm170(COLLARBONE_H - (p.y - pivot.y));
            println!(
                "{f:?}: bust point {below:.1} cm below the sternal notch, {:+.1} / {:+.1} cm from the middle of the upper arms (mesh's fullest row {rows:.1} cm below the notch)",
                offs[0], offs[1],
            );
            for off in offs {
                assert!(
                    off.abs() <= 1.5,
                    "{f:?}: {off} cm from the middle of the upper arm"
                );
            }
            assert!((rows - below).abs() < 2.5, "{f:?}: mesh row {rows}");
            let under = (0..3000)
                .map(|k| 0.05 + k as f32 * 0.0001)
                .find(|h| body_push(f.base, c.apex_x, *h) > 0.001 * PER_170)
                .unwrap();
            let underside = cm170(apex - under);
            assert!(
                (4.0..=7.0).contains(&underside),
                "{f:?}: underside {underside} cm"
            );
            let ribs = cm170(apex - c.tight_h);
            assert!((9.2..=13.8).contains(&ribs), "{f:?}: ribs {ribs} cm");
        }
    }

    /// A and C keep their chests (4S F2): A none, C the one span down to
    /// the waist with the old place.
    #[test]
    fn a_and_c_keep_their_chests() {
        assert!(chest(BaseBody::A).is_none());
        let c = chest(BaseBody::C).unwrap();
        assert_eq!(c.tail, 0.0);
        assert_eq!(c.tight_h, JERSEY_HANG_H);
        assert_eq!((c.apex_h, c.top_h, c.under_h), (0.29, 0.38, 0.235));
    }
}
