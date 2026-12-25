//! The shoulders, where the sleeve on the upper arm meets the jersey on the
//! torso (spec §14 Phase 4, 4S F2 *Round shoulders*).
//!
//! The rider is built of stiff pieces, one per joint: the arm turns in the
//! shoulder joint, the jersey's shell and the shoulder's cap stay on the
//! torso. The sleeve once was a tube cut open 2 cm above the joint, and its
//! rim stuck out beside the cap as a sharp tooth, on both sides, in every
//! pose (bug 2026-12-25). It ends in a ball round the joint now
//! (`crate::rider`); the tests here look at the mesh (no cut edge, no
//! pointed corner near the joint) and at the outline as a camera behind the
//! rider sees it, in the standing and the riding poses.

use crate::figure::Figure;
use crate::model::Model;
use crate::pose::nodes::{FOREARM, PELVIS, TORSO, UPPER_ARM};
use glam::{Affine3A, Quat, Vec2, Vec3};
use ocw_core::Character;
use std::collections::HashMap;

/// `m` posed for `c`, as the renderer does it.
fn posed(m: &Model, c: &Character, pose: &crate::pose::Pose) -> Model {
    let mut m = m.clone();
    for i in 0..m.nodes.len() {
        m.nodes[i].translation = crate::rider::node_translation(&m, i, c);
    }
    pose.apply(&mut m);
    let scale = c.scale();
    let pelvis = m.node(PELVIS).unwrap();
    m.nodes[pelvis].translation = pose.pelvis.0 / scale;
    let root = m.node("rider").unwrap();
    m.nodes[root].scale = Vec3::splat(scale);
    m
}

/// A piece of the shown rider: the rig node it hangs on, its material and
/// its triangles (world, posed).
struct Piece {
    rig: String,
    material: String,
    points: Vec<Vec3>,
    tris: Vec<[usize; 3]>,
}

/// The torso's and the arms' shown pieces of `m` for `c` in `kit`.
fn pieces(m: &Model, c: &Character, kit: &[&str]) -> Vec<Piece> {
    let shown = crate::rider::visible(c, kit);
    let optional = crate::rider::optional();
    let mut out = Vec::new();
    for (i, node) in m.nodes.iter().enumerate() {
        let hidden = (0..m.nodes.len()).any(|j| {
            let n = m.nodes[j].name.as_str();
            (j == i || m.is_below(i, j)) && optional.contains(&n) && !shown.contains(&n)
        });
        let Some(rig) = crate::rider::rig_node(m, i) else {
            continue;
        };
        let rig = m.nodes[rig].name.clone();
        let ours = rig == TORSO || UPPER_ARM.contains(&&*rig) || FOREARM.contains(&&*rig);
        if hidden || !ours {
            continue;
        }
        let (g, t) = crate::rider::girth_transform(m, i, c);
        let w = m.world(i) * Affine3A::from_scale_rotation_translation(g, Quat::IDENTITY, t);
        for p in &node.primitives {
            out.push(Piece {
                rig: rig.clone(),
                material: m.materials[p.material].name.clone(),
                points: p
                    .positions
                    .iter()
                    .map(|q| w.transform_point3(Vec3::from(*q)))
                    .collect(),
                tris: p
                    .indices
                    .chunks(3)
                    .map(|t| [0, 1, 2].map(|k| t[k] as usize))
                    .collect(),
            });
        }
    }
    out
}

/// How pointed the surface is at each corner of `p`: a full turn less the
/// faces' angles there (degrees; 0 flat, 180 on the straight rim of a cut
/// tube), corners at the same place taken together.
fn pointedness(p: &Piece) -> Vec<(Vec3, f32)> {
    let key = |q: Vec3| (q * 1e5).round().as_ivec3();
    let mut at: HashMap<_, (Vec3, f32)> = HashMap::new();
    for t in &p.tris {
        let q = t.map(|k| p.points[k]);
        for k in 0..3 {
            let (a, b) = (q[(k + 1) % 3] - q[k], q[(k + 2) % 3] - q[k]);
            at.entry(key(q[k])).or_insert((q[k], 360.0)).1 -= a.angle_between(b).to_degrees();
        }
    }
    at.into_values().collect()
}

/// The outline's cells (m).
const CELL: f32 = 0.002;
/// Half the outline's window round the joint, in cells.
const HALF: i32 = 70;
/// The radius of the disc that must fit into the outline, in cells.
const DISC: i32 = 6;

/// How far (m) teeth stick out of the outline of `pieces` within 8 cm of
/// `joint`, seen along `view`: the farthest point of the silhouette from
/// all places a disc of 1.2 cm radius fits into it. A round shoulder is
/// ≈ 0, a square corner 0.5 cm, a 50° spike 1.6 cm.
fn tooth(pieces: &[Piece], joint: Vec3, view: Vec3) -> f32 {
    let r = Vec3::Y.cross(view).normalize();
    let up = view.cross(r);
    let n = (2 * HALF + 1) as usize;
    let mut mask = vec![false; n * n];
    let flat = |q: Vec3| {
        let d = (q - joint) / CELL;
        Vec2::new(d.dot(r), d.dot(up)) + Vec2::splat(HALF as f32)
    };
    for p in pieces {
        for t in &p.tris {
            let [a, b, c] = t.map(|k| flat(p.points[k]));
            let area = (b - a).perp_dot(c - a);
            if area.abs() < 1e-6 {
                continue;
            }
            let lo = a.min(b).min(c).floor().max(Vec2::ZERO);
            let hi = a.max(b).max(c).ceil().min(Vec2::splat(n as f32 - 1.0));
            for y in lo.y as i32..=hi.y as i32 {
                for x in lo.x as i32..=hi.x as i32 {
                    let q = Vec2::new(x as f32, y as f32);
                    let inside = [(a, b), (b, c), (c, a)]
                        .iter()
                        .all(|(s, e)| (*e - *s).perp_dot(q - *s) / area >= -1e-4);
                    if inside {
                        mask[y as usize * n + x as usize] = true;
                    }
                }
            }
        }
    }
    // Outside the window counts as rider, so its border cuts no corners.
    let on = |x: i32, y: i32| {
        !(0..n as i32).contains(&x)
            || !(0..n as i32).contains(&y)
            || mask[(y * n as i32 + x) as usize]
    };
    let disc: Vec<(i32, i32)> = (-DISC..=DISC)
        .flat_map(|y| (-DISC..=DISC).map(move |x| (x, y)))
        .filter(|(x, y)| x * x + y * y <= DISC * DISC)
        .collect();
    let fits: Vec<(i32, i32)> = (-DISC..n as i32 + DISC)
        .flat_map(|y| (-DISC..n as i32 + DISC).map(move |x| (x, y)))
        .filter(|(x, y)| disc.iter().all(|(dx, dy)| on(x + dx, y + dy)))
        .collect();
    let mut covered = vec![false; n * n];
    for (x, y) in &fits {
        for (dx, dy) in &disc {
            let (x, y) = (x + dx, y + dy);
            if (0..n as i32).contains(&x) && (0..n as i32).contains(&y) {
                covered[(y * n as i32 + x) as usize] = true;
            }
        }
    }
    let near = (0.08 / CELL) as i32;
    let mut worst = 0.0f32;
    for y in 0..n as i32 {
        for x in 0..n as i32 {
            let k = (y * n as i32 + x) as usize;
            let (dx, dy) = (x - HALF, y - HALF);
            if !mask[k] || covered[k] || dx * dx + dy * dy > near * near {
                continue;
            }
            let d = fits
                .iter()
                .map(|(a, b)| (a - x).pow(2) + (b - y).pow(2))
                .min()
                .unwrap_or(0);
            worst = worst.max((d as f32).sqrt() - DISC as f32);
        }
    }
    worst * CELL
}

/// The jerseys: club (and the thermal's cut), long sleeves, aero, skinsuit.
const KITS: [&[&str]; 4] = [
    &[],
    &["jersey-long-sleeve"],
    &["jersey-aero"],
    &["skinsuit"],
];

/// The near and the far model of `f`.
fn models(f: Figure) -> [(&'static str, &'static Model); 2] {
    [
        ("near", crate::shipped::rider_model_for(f)),
        ("far", crate::shipped::rider_low_model_for(f)),
    ]
}

/// The jersey is neither cut open nor pointed at the shoulder: within
/// 10 cm of the joint no corner of any jersey piece on the arm is sharper
/// than 75° (far away, where the ball is a roof of four faces, 125°; the
/// open rim's were 180° and more), for every body and cut, the slimmest, normal and fullest build, every
/// jersey, near and far.
#[test]
fn the_sleeve_is_closed_and_round_at_the_shoulder() {
    use ocw_core::BodyShape;
    let mut worst = 0.0f32;
    for f in Figure::all() {
        for shape in [BodyShape::SuperSkinny, BodyShape::Normal, BodyShape::Obese] {
            let c = Character {
                base: f.base,
                shape,
                ..Character::default()
            };
            let rig = crate::shipped::rider_rig().for_body(&c);
            let pose = crate::pose::idle(&rig, 0.0);
            for (lod, model) in models(f) {
                let m = posed(model, &c, &pose);
                for kit in KITS {
                    let all = pieces(&m, &c, kit);
                    for arm in UPPER_ARM {
                        let joint = Vec3::from(m.world(m.node(arm).unwrap()).translation);
                        for p in all
                            .iter()
                            .filter(|p| p.material == "jersey" && p.rig == arm)
                        {
                            for (q, sharp) in pointedness(p) {
                                if q.distance(joint) > 0.10 * c.scale() {
                                    continue;
                                }
                                worst = worst.max(sharp);
                                assert!(
                                    sharp < if lod == "near" { 75.0 } else { 125.0 },
                                    "{f:?} {shape:?} {lod} {kit:?} {arm}: a corner of {sharp:.0}° at {:.3} m from the joint",
                                    q.distance(joint)
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    println!("the sharpest corner of a sleeve at the shoulder: {worst:.0}°");
}

/// No tooth in the shoulders' outline: seen from behind, from
/// behind-above and three-quarter from behind, standing at ease, on the
/// hoods, in the drops, on the tops, out of the saddle, on a flat bar and
/// on the aero bars, nothing within 8 cm of the joint sticks more than
/// 2.3 mm (far away 4.8 mm) out of the places a disc of 1.2 cm radius fits
/// into – every body and level of detail, the jerseys in turn. The open
/// sleeve's rim stood out 2.4 – 6.4 mm near and up to 7 mm far, depending
/// on the pose; the ball 0.8 – 2.0 mm and up to 4.5 mm.
#[test]
fn no_tooth_stands_out_of_the_shoulders_outline() {
    use crate::pose::{BodyFit, PoseParams, pose};
    use ocw_core::ProfileId;
    let d = PoseParams::default;
    let riding = [
        ("hoods", ProfileId::Road, d()),
        (
            "drops",
            ProfileId::Road,
            PoseParams {
                drops: 1.0,
                tuck: 1.0,
                ..d()
            },
        ),
        ("tops", ProfileId::Road, PoseParams { tops: 1.0, ..d() }),
        (
            "out of the saddle",
            ProfileId::Road,
            PoseParams { stand: 1.0, ..d() },
        ),
        ("flat bar", ProfileId::Mountain, d()),
        ("aero bars", ProfileId::TimeTrial, d()),
    ];
    // From behind (the rider looks to −z), 35° above it, 40° beside it.
    let views = [(0.0f32, 0.0f32), (0.0, 35.0), (40.0, 12.0), (-40.0, 12.0)];
    let mut worst = (0.0f32, String::new());
    let mut table = std::collections::BTreeMap::new();
    let mut bad = Vec::new();
    for (k, f) in Figure::all().enumerate() {
        let c = Character {
            base: f.base,
            ..Character::default()
        };
        let rig = crate::shipped::rider_rig().for_body(&c);
        let mut poses = vec![("standing", crate::pose::idle(&rig, 0.0))];
        for (name, profile, params) in &riding {
            let bike = crate::shipped::bike_rig(*profile);
            let body = BodyFit::new(&rig, &bike, c.scale());
            poses.push((*name, pose(&body.rider, &body.bike, &body.fit, params)));
        }
        for (lod, model) in models(f) {
            for (j, (name, p)) in poses.iter().enumerate() {
                let m = posed(model, &c, p);
                // The jerseys differ below the elbow's half only: one per
                // body and pose, in turn.
                let kit = KITS[(k + j) % KITS.len()];
                let all = pieces(&m, &c, kit);
                for arm in UPPER_ARM {
                    let joint = Vec3::from(m.world(m.node(arm).unwrap()).translation);
                    for (yaw, pitch) in views {
                        let (y, e) = (yaw.to_radians(), pitch.to_radians());
                        let view = Vec3::new(y.sin() * e.cos(), e.sin(), y.cos() * e.cos());
                        let t = tooth(&all, joint, view);
                        let what = format!(
                            "{f:?} {lod} {name} {kit:?} {arm} from {yaw}°/{pitch}°: {:.1} mm",
                            t * 1e3
                        );
                        if t > if lod == "near" { 0.0023 } else { 0.0048 } {
                            bad.push(what.clone());
                        }
                        let e = table.entry((lod, *name)).or_insert(0.0f32);
                        *e = e.max(t);
                        if t > worst.0 {
                            worst = (t, what);
                        }
                    }
                }
            }
        }
    }
    for ((lod, pose), t) in &table {
        println!("{lod}, {pose}: teeth up to {:.1} mm", t * 1e3);
    }
    println!("the largest tooth: {}", worst.1);
    assert!(
        bad.is_empty(),
        "{} teeth, the largest {}; {:#?}",
        bad.len(),
        worst.1,
        &bad[..bad.len().min(12)]
    );
}
