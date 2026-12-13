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
//! - **the chest and the shoulders' caps**: the part files
//!   `wear/body-chest-*.glb` and `wear/body-shoulders-*.glb`.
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
/// figure `f`: x scaled about the body's middle, z about the torso's
/// pivot, by the outline's factors at its height.
pub fn warp(f: Figure, p: Vec3) -> Vec3 {
    let pivot = Vec3::from(crate::rider::body::TORSO_PIVOT);
    let (sx, sz) = factors_at(f, p.y - pivot.y);
    Vec3::new(p.x * sx, p.y, pivot.z + (p.z - pivot.z) * sz)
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
        for p in &mut out.nodes[i].primitives {
            for (v, n) in p.positions.iter_mut().zip(p.normals.iter_mut()) {
                let at = w.transform_point3(Vec3::from(*v));
                let (sx, sz) = factors_at(f, at.y - pivot.y);
                *v = inv.transform_point3(warp(f, at)).to_array();
                // The normal under the scaling (its inverse transpose; the
                // factors change slowly with the height).
                let nw = w.transform_vector3(Vec3::from(*n));
                let nw = Vec3::new(nw.x / sx, nw.y, nw.z / sz).normalize_or_zero();
                *n = inv.transform_vector3(nw).normalize_or_zero().to_array();
            }
        }
    }
    out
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
    /// narrower at the waist than the standard one, the bib's seat stays
    /// inside the jersey's hem, and the chest stands out of the jersey's
    /// front, modestly (at most 4 cm), on every body but A.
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
                if let Some(chest) = crate::rider::chest_node(base) {
                    let front = |pts: &[Vec3]| {
                        pts.iter()
                            .filter(|p| (p.y - pivot.y - 0.28).abs() < 0.03 && p.x.abs() < 0.07)
                            .map(|p| p.z)
                            .fold(f32::MAX, f32::min)
                    };
                    let out = front(&jersey) - front(&points(m, chest));
                    assert!(out > 0.01 && out < 0.04, "{f:?}: the chest {out} m out");
                }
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
}
