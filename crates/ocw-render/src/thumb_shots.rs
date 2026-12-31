//! What the small pictures of the bike's parts show (spec 14 Phase 4, 4T
//! stage 5): each part on its own, without the bike round it, laid out for
//! a picture 90 px wide – the pieces that tell two parts of a slot apart
//! large, everything whole, on a light ground that black parts stand out
//! from. Pure; [`crate::thumbs`] draws them.
//!
//! - *Wheels:* the front wheel, whole, and beside it a slice showing the
//!   depth of its rim. A disc: both wheels.
//! - *Tyres:* the same turned, the slice larger: width, tread, side.
//! - *Gears:* the cranks, the cassette and the rear derailleur moved
//!   together.
//! - *Handlebar, saddle, seatpost, pedal, frame:* the part alone.
//! - *Bottle cage, lights, computer, bag:* close to its place on the bike.

use std::f32::consts::FRAC_PI_2;

use bevy::math::{Quat, Vec3};
use bevy::prelude::{Color, Transform};
use ocw_assets::bikes::{self, Piece};
use ocw_assets::model::Model;
use ocw_assets::pose::bike_nodes;

use crate::thumbs::{FOV_Y, PartThumb, THUMB_ASPECT, fit_view};
use crate::workshop::{BikeModels, BuiltBike};

/// The slot of a frameset without wheels and parts (*Frame & paint*);
/// "frame" is the whole bike.
pub const FRAMESET: &str = "frameset";

/// The ground and the light of a picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stage {
    pub ground: Color,
    /// The key light on the subject (lux), from the upper left of the
    /// camera, and the one from behind that draws its edge.
    pub key: f32,
    pub edge: f32,
    pub ambient: f32,
}

/// The parts' stage: a light grey; almost every part is black or metal.
pub const PARTS: Stage = Stage {
    ground: Color::srgb(0.70, 0.72, 0.75),
    key: 2600.0,
    edge: 1600.0,
    ambient: 420.0,
};

/// One thing of a picture: geometry in bike coordinates and where it is
/// moved to.
pub struct Shown {
    pub model: Model,
    pub at: Transform,
}

/// A part's picture.
pub struct PartPicture {
    pub shown: Vec<Shown>,
    pub eye: Vec3,
    pub target: Vec3,
    pub stage: Stage,
}

/// Right and up in the picture of a camera at `dir` from its subject.
fn across(dir: Vec3) -> (Vec3, Vec3) {
    let right = (-dir).cross(Vec3::Y).normalize();
    (right, right.cross(-dir))
}

/// The vertices of `s` as placed that lie farthest out in many directions:
/// what of it a camera has to hold.
pub fn outline(s: &Shown) -> Vec<Vec3> {
    let dirs: Vec<Vec3> = (0..96)
        .map(|i| {
            // (Evenly over the sphere.)
            let y = 1.0 - 2.0 * (i as f32 + 0.5) / 96.0;
            let (sin, cos) = (i as f32 * 2.399_963).sin_cos();
            Vec3::new(cos, 0.0, sin) * (1.0 - y * y).sqrt() + Vec3::Y * y
        })
        .collect();
    let mut far = vec![(f32::MIN, Vec3::ZERO); dirs.len()];
    let mut any = false;
    for (i, n) in s.model.nodes.iter().enumerate() {
        let w = s.model.world(i);
        for p in &n.primitives {
            for v in &p.positions {
                let v = s.at.transform_point(w.transform_point3(Vec3::from(*v)));
                any = true;
                for (d, f) in dirs.iter().zip(&mut far) {
                    let k = v.dot(*d);
                    if k > f.0 {
                        *f = (k, v);
                    }
                }
            }
        }
    }
    if any {
        far.into_iter().map(|f| f.1).collect()
    } else {
        Vec::new()
    }
}

/// `m` with only the primitives `keep` accepts (node, material); without
/// the far level.
fn only(m: &Model, keep: impl Fn(&str, &str) -> bool) -> Model {
    let mut m = m.clone();
    let far = m.node(bike_nodes::LOD1);
    for i in 0..m.nodes.len() {
        let gone = far.is_some_and(|f| m.is_below(i, f));
        let (name, mats) = (m.nodes[i].name.clone(), &m.materials);
        let mut list = std::mem::take(&mut m.nodes[i].primitives);
        list.retain(|p| !gone && keep(&name, &mats[p.material].name));
        m.nodes[i].primitives = list;
    }
    m
}

/// `m` cut at the plane through `at` that faces `out` (bike coordinates;
/// the rig's nodes are not turned).
fn cut(m: &Model, at: Vec3, out: Vec3) -> Model {
    let mut c = m.clone();
    for i in 0..c.nodes.len() {
        let w = m.world(i).inverse();
        for p in &mut c.nodes[i].primitives {
            *p = p.cut(w.transform_point3(at), w.transform_vector3(out).normalize());
        }
        c.nodes[i].primitives.retain(|p| !p.indices.is_empty());
    }
    c
}

/// Moved so that `from` lies at `to`, turned and enlarged about it.
fn moved(from: Vec3, to: Vec3, turn: Quat, scale: f32) -> Transform {
    Transform {
        translation: to - turn * (from * scale),
        rotation: turn,
        scale: Vec3::splat(scale),
    }
}

/// Half the angle of the slice of a wheel (rad).
const SLICE: f32 = 0.085;

/// A slice at the top of the front wheel and its uppermost point. For a
/// wheel choice show the rim from spoke bed to hooks. Including the valve
/// and the whole tyre masked the difference between 35 and 50 mm rims.
/// For a tyre choice keep the tread and sidewall too. The folding bike's
/// rim and spokes share a material, so cut by the wheel's dimensions.
fn slice(wheels: &Model, rim: bikes::wheel::Measures, tyres: bool) -> Option<(Model, Vec3)> {
    let at = wheels.position(bike_nodes::WHEEL_FRONT)?;
    let m = only(wheels, |node, _| node == bike_nodes::WHEEL_FRONT);
    let m = cut(&m, at + Vec3::Y * rim.rim_nose, Vec3::NEG_Y);
    let (s, c) = SLICE.sin_cos();
    let m = cut(&m, at, Vec3::new(0.0, -s, c));
    let mut m = cut(&m, at, Vec3::new(0.0, -s, -c));
    let top = at + Vec3::Y * if tyres { rim.radius } else { rim.rim_top };
    if !tyres {
        m = cut(&m, top, Vec3::Y);
    }
    for n in &mut m.nodes {
        for p in &mut n.primitives {
            *p = p.both_sides();
        }
    }
    (m.triangles() > 0).then_some((m, top))
}

/// The wheels, or the tyres on them.
fn wheels(m: Model, front: Vec3, rim: bikes::wheel::Measures, tyres: bool) -> (Vec<Shown>, Vec3) {
    let still = |model, at| Shown { model, at };
    if tyres {
        let dir = (Vec3::X + front * 0.35 + Vec3::Y * 0.12).normalize();
        let (right, up) = across(dir);
        let Some(((piece, top), hub)) =
            slice(&m, rim, true).zip(m.position(bike_nodes::WHEEL_FRONT))
        else {
            return (vec![still(m, Transform::IDENTITY)], dir);
        };
        let r = top.y - hub.y;
        let turned = moved(hub, hub, Quat::from_rotation_y(0.75), 1.0);
        let wheel = only(&m, |n, _| n == bike_nodes::WHEEL_FRONT);
        let k = 6.6;
        let to = hub + right * (r * 0.70 + SLICE * r * k + 0.04) + up * (r * 0.62);
        // Towards the camera and leaning forward: the tread and one side.
        let turn = Quat::from_axis_angle(right, 0.42) * Quat::from_rotation_y(0.62);
        return (
            vec![still(wheel, turned), still(piece, moved(top, to, turn, k))],
            dir,
        );
    }
    let dir = (Vec3::X + front * 0.24 + Vec3::Y * 0.06).normalize();
    let (right, up) = across(dir);
    let (Some(f), rear) = (
        m.position(bike_nodes::WHEEL_FRONT),
        m.position(bike_nodes::WHEEL_REAR),
    ) else {
        return (vec![still(m, Transform::IDENTITY)], dir);
    };
    if let Some(rear) = rear {
        // The disc behind, half beside the front wheel.
        let at = f - right * 0.40 - Vec3::X * 0.22;
        return (
            vec![
                still(
                    only(&m, |n, _| n == bike_nodes::WHEEL_FRONT),
                    Transform::IDENTITY,
                ),
                still(
                    only(&m, |n, _| n == bike_nodes::WHEEL_REAR),
                    moved(rear, at, Quat::IDENTITY, 1.0),
                ),
            ],
            dir,
        );
    }
    let Some((piece, top)) = slice(&m, rim, false) else {
        return (vec![still(m, Transform::IDENTITY)], dir);
    };
    let r = rim.radius;
    let k = 4.6;
    let to = f + right * (r + SLICE * r * k + 0.05) + up * (r * 0.93);
    let turn = Quat::from_rotation_y(0.45);
    (
        vec![
            still(m, Transform::IDENTITY),
            still(piece, moved(top, to, turn, k)),
        ],
        dir,
    )
}

/// The cranks, turned so that the drive side's arm points up ahead; the
/// other one is left out.
fn crank(m: &Model) -> Option<Shown> {
    let bb = m.position(bike_nodes::CRANK)?;
    let c = only(m, |n, _| n == bike_nodes::CRANK);
    Some(Shown {
        model: cut(&c, bb + Vec3::X * 0.02, Vec3::NEG_X),
        at: moved(bb, bb, Quat::from_rotation_x(-0.8), 1.0),
    })
}

/// The gear set: cassette and derailleur close behind the chainrings and
/// larger than they are, so that the motor or the cable shows.
fn gears(m: &Model, front: Vec3, folding: bool) -> (Vec<Shown>, Vec3) {
    let dir = (Vec3::X + front * 0.30 + Vec3::Y * 0.10).normalize();
    let Some((crank, (bb, hub))) = crank(m).zip(
        m.position(bike_nodes::CRANK)
            .zip(m.position(bike_nodes::WHEEL_REAR)),
    ) else {
        return (Vec::new(), dir);
    };
    let back = only(m, |n, _| n != bike_nodes::CRANK);
    let to = bb - front * 0.225 + Vec3::Y * 0.055;
    let mut shown = vec![crank];
    shown.push(Shown {
        model: back,
        // The folding bike has a single 16-tooth cog and no derailleur.
        at: moved(hub, to, Quat::IDENTITY, if folding { 2.0 } else { 1.45 }),
    });
    (shown, dir)
}

/// The bike's forward, in bike coordinates.
fn forward(m: &Model) -> Vec3 {
    let hubs = m
        .position(bike_nodes::WHEEL_FRONT)
        .zip(m.position(bike_nodes::WHEEL_REAR));
    match hubs {
        Some((f, r)) if (f - r).length() > 0.1 => (f - r).with_x(0.0).normalize(),
        _ => Vec3::NEG_Z,
    }
}

/// Whether a material is the frame's own.
fn of_the_frame(mat: &str) -> bool {
    mat == "frame" || mat == "decal" || mat == "flake" || mat.starts_with("livery_")
}

/// The picture of `p`.
pub fn part_picture(p: &PartThumb, models: &BikeModels) -> PartPicture {
    let mut variants = if p.model == "stock" {
        Vec::new()
    } else {
        vec![p.model.clone()]
    };
    // The "newk it" livery's paint shows the livery.
    if p.slot == "paint" {
        variants = ocw_assets::livery::with_paint(variants, Some(p.paint));
    }
    let ids: Vec<&str> = variants.iter().map(String::as_str).collect();
    let piece =
        |piece| bikes::build_piece(p.profile, ocw_assets::shipped::rider_model(), &ids, piece);
    let front = Vec3::NEG_Z;
    let one = |model| Shown {
        model,
        at: Transform::IDENTITY,
    };
    let dir =
        |x: f32, ahead: f32, up: f32| (Vec3::X * x + front * ahead + Vec3::Y * up).normalize();
    let (shown, dir) = match p.slot.as_str() {
        "wheels" | "tyres" => wheels(
            piece(Piece::Wheels),
            front,
            bikes::wheel_measures(p.profile, &ids),
            p.slot == "tyres",
        ),
        "groupset" | "chain" | "cassette" => gears(
            &piece(Piece::Gears),
            front,
            bikes::design(p.profile).folding,
        ),
        "crankset" => (
            crank(&piece(Piece::Crank)).into_iter().collect(),
            dir(1.0, 0.45, 0.15),
        ),
        "cockpit" => (vec![one(piece(Piece::Bar))], dir(0.62, 1.0, 0.62)),
        "bar_tape" => (vec![one(piece(Piece::Bar))], dir(1.0, 0.55, 0.30)),
        "saddle" | "seatpost" => {
            let m = piece(Piece::Saddle);
            let at = m.position(bike_nodes::SADDLE).unwrap_or_default();
            if p.slot == "saddle" {
                (
                    vec![one(cut(&m, at - Vec3::Y * 0.055, Vec3::NEG_Y))],
                    dir(0.62, 0.35, 0.80),
                )
            } else {
                // Lying across the picture: a post is long and thin.
                let d = dir(1.0, 0.25, 0.20);
                let m = cut(&m, at - Vec3::Y * 0.028, Vec3::Y);
                (
                    vec![Shown {
                        model: m,
                        at: moved(at, at, Quat::from_axis_angle(d, 0.65 * FRAC_PI_2), 1.0),
                    }],
                    d,
                )
            }
        }
        "pedals" => (vec![one(piece(Piece::Pedal))], dir(0.75, 0.55, 0.75)),
        _ => return on_the_bike(p, &models.get(p.profile, &variants)),
    };
    let points: Vec<Vec3> = shown.iter().flat_map(outline).collect();
    let (eye, target) = fit_view(&points, dir, 0.0, THUMB_ASPECT);
    PartPicture {
        shown,
        eye,
        target,
        stage: PARTS,
    }
}

/// The pictures that need the bike: it whole, its frameset, and the small
/// things in their places.
fn on_the_bike(p: &PartThumb, bike: &BuiltBike) -> PartPicture {
    let front = forward(&bike.model);
    let dir =
        |x: f32, ahead: f32, up: f32| (Vec3::X * x + front * ahead + Vec3::Y * up).normalize();
    // How much of the bike round a small part shows (half the height, m).
    let (dir, half) = match p.slot.as_str() {
        "bottle_cages" => (dir(1.0, 0.45, 0.25), Some(0.15)),
        "lights" => (dir(0.62, 1.0, 0.35), Some(0.12)),
        "computer" => (dir(0.45, -0.75, 1.0), Some(0.11)),
        "bag" => (dir(1.0, 0.40, 0.45), Some(0.16)),
        "paint" | FRAMESET => (dir(1.0, 0.18, 0.12), None),
        _ => (dir(1.0, 0.14, 0.08), None),
    };
    let frame = matches!(p.slot.as_str(), "paint" | FRAMESET);
    let shown = Shown {
        model: only(&bike.model, |n, mat| {
            !frame || (n == bike_nodes::ROOT && of_the_frame(mat))
        }),
        at: Transform::IDENTITY,
    };
    let anchor = (bike.anchors.iter())
        .find(|(s, _)| *s == p.slot)
        .map_or((bike.bounds.0 + bike.bounds.1) * 0.5, |(_, p)| *p);
    let (eye, target) = match half {
        None => fit_view(&outline(&shown), dir, 0.0, THUMB_ASPECT),
        Some(h) => (anchor + dir * (h / (FOV_Y * 0.5).tan()), anchor),
    };
    PartPicture {
        shown: vec![shown],
        eye,
        target,
        stage: PARTS,
    }
}

/// Where the lights of a picture stand, seen from its subject: the key
/// light and the one for the edge (unit vectors).
pub fn lights(eye: Vec3, target: Vec3) -> [Vec3; 2] {
    let dir = (eye - target).normalize();
    let (right, up) = across(dir);
    [
        (dir * 0.8 + up * 0.75 - right * 0.65).normalize(),
        (-dir * 0.55 + up * 0.8 + right * 0.6).normalize(),
    ]
}

#[cfg(test)]
pub(crate) use tests::in_picture;

#[cfg(test)]
mod tests {
    use bevy::math::Vec2;

    use super::*;
    use ocw_core::{ProfileId, Rgb};

    /// Where `p` lands in the picture of the camera (eye, target): −1 … 1
    /// inside it, and its depth.
    pub(crate) fn in_picture(eye: Vec3, target: Vec3, p: Vec3) -> (Vec2, f32) {
        let dir = (eye - target).normalize();
        let (right, up) = across(dir);
        let v = p - eye;
        let z = -v.dot(dir);
        let t = (FOV_Y * 0.5).tan();
        let at = Vec2::new(v.dot(right) / (z * t * THUMB_ASPECT), v.dot(up) / (z * t));
        (at, z)
    }

    fn all() -> Vec<PartThumb> {
        let mut v = Vec::new();
        for profile in ProfileId::ALL {
            for slot in bikes::HOTSPOT_SLOTS.into_iter().chain([FRAMESET]) {
                let fits = bikes::VARIANTS
                    .iter()
                    .filter(|v| v.slot == slot && v.fits.contains(&profile.bike()));
                for model in std::iter::once("stock").chain(fits.map(|v| v.id)) {
                    v.push(PartThumb {
                        profile,
                        slot: slot.into(),
                        model: model.into(),
                        paint: Rgb(0x2a6fb0),
                    });
                }
            }
        }
        v
    }

    /// The box in the picture of what `s` shows.
    fn drawn(p: &PartPicture, s: &Shown) -> (Vec2, Vec2) {
        let (mut lo, mut hi) = (Vec2::MAX, Vec2::MIN);
        for (i, n) in s.model.nodes.iter().enumerate() {
            let w = s.model.world(i);
            for v in n.primitives.iter().flat_map(|p| &p.positions) {
                let v = s.at.transform_point(w.transform_point3(Vec3::from(*v)));
                let (at, z) = in_picture(p.eye, p.target, v);
                assert!(z > 0.02, "in front of the camera");
                (lo, hi) = (lo.min(at), hi.max(at));
            }
        }
        (lo, hi)
    }

    /// Regression (the workshop's pictures, 2026-12-29: *Fast 28* and
    /// *Carbon 45* cut off at the edge): every part of every bike is whole
    /// in its picture, in the middle, and fills it.
    #[test]
    fn every_part_is_whole_and_fills_its_picture() {
        let models = BikeModels::default();
        for t in all() {
            if ["bottle_cages", "lights", "computer", "bag"].contains(&t.slot.as_str()) {
                continue;
            }
            let p = part_picture(&t, &models);
            let what = format!("{} {} {}", t.profile.id(), t.slot, t.model);
            assert!(!p.shown.is_empty(), "{what}");
            let (mut lo, mut hi) = (Vec2::MAX, Vec2::MIN);
            for s in &p.shown {
                let b = drawn(&p, s);
                (lo, hi) = (lo.min(b.0), hi.max(b.1));
            }
            assert!(
                lo.min_element() > -1.0 && hi.max_element() < 1.0,
                "{what}: {lo} {hi}"
            );
            assert!((hi - lo).max_element() > 1.6, "{what}: fills it, {lo} {hi}");
            assert!((hi + lo).abs().max_element() < 0.2, "{what}: in the middle");
        }
    }

    /// The small things on the bike: their place in the middle, close.
    #[test]
    fn a_small_part_is_looked_at_closely() {
        let models = BikeModels::default();
        for t in all() {
            if !["bottle_cages", "lights", "computer", "bag"].contains(&t.slot.as_str()) {
                continue;
            }
            let p = part_picture(&t, &models);
            assert!((p.eye - p.target).length() < 0.7, "{t:?}");
        }
    }

    /// No two parts of a slot have the same picture, the parts of one model
    /// aside.
    #[test]
    fn two_parts_of_a_slot_never_look_alike() {
        let models = BikeModels::default();
        let mut seen: Vec<(PartThumb, Vec<u8>)> = Vec::new();
        for t in all().into_iter().filter(|t| {
            [
                "wheels", "tyres", "groupset", "crankset", "cockpit", "saddle",
            ]
            .contains(&t.slot.as_str())
        }) {
            let p = part_picture(&t, &models);
            let bytes: Vec<u8> = (p.shown.iter())
                .flat_map(|s| ocw_assets::glb::write(&s.model))
                .collect();
            for (o, b) in &seen {
                if (o.profile, &o.slot) == (t.profile, &t.slot) && o.model != "stock" {
                    assert!(*b != bytes, "{} {} is {}", t.profile.id(), t.model, o.model);
                }
            }
            seen.push((t, bytes));
        }
    }

    /// The wheels' slice shows the rim's depth: a deep rim's is higher.
    #[test]
    fn a_deep_rim_is_seen_in_the_wheels_picture() {
        let models = BikeModels::default();
        let high = |model: &str| {
            let p = part_picture(
                &PartThumb {
                    profile: ProfileId::Road,
                    slot: "wheels".into(),
                    model: model.into(),
                    paint: Rgb(0),
                },
                &models,
            );
            assert_eq!(p.shown.len(), 2, "{model}: the wheel and the slice");
            let (lo, hi) = drawn(&p, &p.shown[1]);
            hi.y - lo.y
        };
        let (low, deep) = (high("stock"), high("wheel-carbon-50"));
        assert!(deep > low * 1.3, "{low} {deep}");
    }

    /// The gear set's picture: chainrings, cassette and derailleur, each
    /// large.
    #[test]
    fn the_gears_picture_shows_both_ends() {
        let models = BikeModels::default();
        for profile in ProfileId::ALL {
            let p = part_picture(
                &PartThumb {
                    profile,
                    slot: "groupset".into(),
                    model: "stock".into(),
                    paint: Rgb(0),
                },
                &models,
            );
            assert_eq!(p.shown.len(), 2);
            for s in &p.shown {
                let (lo, hi) = drawn(&p, s);
                assert!((hi - lo).max_element() > 0.7, "{profile:?}: {lo} {hi}");
            }
        }
    }
}
