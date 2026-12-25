//! Pictures of the base bodies without the app (spec 14 Phase 4, 4S F2): a
//! small software renderer with a neutral background and the same light in
//! every picture, for judging the bodies' shapes – the chest above all.
//!
//! `cargo run -p ocw-assets --example body-preview -- OUT_DIR` writes, for
//! a 1.70 m rider of each base body (A, B, B-athletic, B-curvy, C; made-up
//! looks, a different one per body):
//!
//! - `stand-<body>-<front|three-quarter|side>.png`: standing at ease in
//!   jersey and bib shorts, from the knees up;
//! - `bike-<body>-<side|three-quarter-front>.png` (the feminine bodies):
//!   on the road bike, hands on the hoods;
//! - `silhouette-<body>.png` (the feminine bodies): the side silhouette
//!   with body A's outline in orange over it and a 5 cm bar;
//! - `measure-<body>.png` (the feminine bodies): the side view standing
//!   with the measured lines – the sternal notch (blue), the middle of
//!   the upper arm (orange, halfway between the shoulder and the elbow
//!   joints), the bust point (red), the chest's lower edge (green) – over
//!   the band where the bust
//!   point lies on real women (ANSUR II 2012: 8.4 – 11.0 % of the
//!   stature below the sternal notch, mean ± 1 SD; light red), and a 5 cm
//!   bar; the numbers are printed (cm for the drawn rider).
//!
//! With `shoulders` as a second argument it writes the shoulders instead,
//! from the generator (no model files needed): `shoulder-<body>-<kit>-
//! <pose>-<view>.png` for every body, each in another jersey, standing at
//! ease, on the hoods, in the drops and out of the saddle, from behind,
//! from behind-above and three-quarter from behind; `-far` the far model.
//!
//! One picture per file. The renderer reads only the model API that the
//! commit before the chest's rework had too, so the same program draws the
//! before and the after pictures.

use glam::{Affine3A, Vec3};
use ocw_assets::figure::Figure;
use ocw_assets::model::Model;
use ocw_assets::pose::{self, PoseParams, nodes};
use ocw_assets::rider;
use ocw_core::{BaseBody, Character, ProfileId, Rgb};

/// A triangle in the scene: corners, normals, colour (linear).
struct Tri {
    p: [Vec3; 3],
    n: [Vec3; 3],
    c: Vec3,
}

fn linear(c: Rgb) -> Vec3 {
    let f = |v: u8| {
        let s = f32::from(v) / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    let [r, g, b] = c.channels();
    Vec3::new(f(r), f(g), f(b))
}

fn srgb(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0 + 0.5) as u8
}

/// A made-up look: the character and the kit's colours.
struct Look {
    id: &'static str,
    c: Character,
    jersey: Rgb,
    accent: Rgb,
}

fn looks() -> Vec<Look> {
    let make = |id, base, skin: u8, hair: &str, hair_colour: u32, jersey: u32, accent: u32| Look {
        id,
        c: Character {
            base,
            skin,
            height_cm: 170,
            hair: ocw_core::character::hair_parse(hair).unwrap_or(0),
            hair_colour: Rgb(hair_colour),
            ..Character::default()
        },
        jersey: Rgb(jersey),
        accent: Rgb(accent),
    };
    vec![
        make("a", BaseBody::A, 5, "short", 0x3E2723, 0x1E88E5, 0xFFFFFF),
        make(
            "b",
            BaseBody::B,
            9,
            "ponytail",
            0x8D3B1F,
            0x00897B,
            0xFFD54F,
        ),
        make(
            "b-athletic",
            BaseBody::BAthletic,
            13,
            "braid",
            0x15110F,
            0xD81B60,
            0xFFFFFF,
        ),
        make(
            "b-curvy",
            BaseBody::BCurvy,
            3,
            "bun",
            0xC8A165,
            0x5E35B1,
            0x80DEEA,
        ),
        make("c", BaseBody::C, 11, "pixie", 0x4E342E, 0xF4511E, 0x263238),
    ]
}

/// The rider model of `look` posed by `p`, as the renderer draws it: the
/// figure's shaped model, the joints spread for the body, the pelvis
/// placed and the rider scaled.
fn posed(look: &Look, p: &pose::Pose) -> Model {
    let f = Figure::new(look.c.base, ocw_core::KitCut::Auto);
    posed_model(ocw_assets::shipped::rider_model_for(f).clone(), look, p)
}

/// [`posed`] for the rider model `m`.
fn posed_model(mut m: Model, look: &Look, p: &pose::Pose) -> Model {
    let c = &look.c;
    for i in 0..m.nodes.len() {
        m.nodes[i].translation = rider::node_translation(&m, i, c);
    }
    p.apply(&mut m);
    let scale = c.scale();
    if let Some(i) = m.node(nodes::PELVIS) {
        m.nodes[i].translation = p.pelvis.0 / scale;
    }
    if let Some(i) = m.node("rider") {
        m.nodes[i].scale = Vec3::splat(scale);
    }
    m
}

/// The rider's triangles in `m` (posed) for `look`, hands in `hands`.
fn rider_tris(m: &Model, look: &Look, hands: [rider::hand::HandShape; 2], out: &mut Vec<Tri>) {
    rider_tris_in(m, look, &[], hands, out);
}

/// [`rider_tris`] wearing the kit `kit`.
fn rider_tris_in(
    m: &Model,
    look: &Look,
    kit: &[&str],
    hands: [rider::hand::HandShape; 2],
    out: &mut Vec<Tri>,
) {
    let shown = rider::visible(&look.c, kit);
    let optional = rider::optional();
    let hand_nodes = rider::hand::nodes();
    let wanted = [
        rider::hand::node(hands[0], 0),
        rider::hand::node(hands[1], 1),
    ];
    let hidden_node = |name: &str| {
        (optional.contains(&name) && !shown.contains(&name))
            || (hand_nodes.contains(&name) && !wanted.contains(&name))
    };
    for (i, node) in m.nodes.iter().enumerate() {
        let hidden = (0..m.nodes.len())
            .any(|j| (j == i || m.is_below(i, j)) && hidden_node(m.nodes[j].name.as_str()));
        if hidden || node.primitives.is_empty() {
            continue;
        }
        let (g, t) = rider::girth_transform(m, i, &look.c);
        let w = m.world(i);
        let local = Affine3A::from_scale_rotation_translation(g, glam::Quat::IDENTITY, t);
        let w = w * local;
        for p in &node.primitives {
            let mat = &m.materials[p.material];
            let paint = match mat.name.as_str() {
                "skin" => linear(look.c.skin_colour()),
                "hair" => linear(look.c.hair_shown()),
                "jersey" => linear(look.jersey),
                "accent" => linear(look.accent),
                "shorts" => linear(Rgb(0x1E1E22)),
                "skin_line" => linear(look.c.skin_line_colour()),
                "lips" => linear(look.c.lip_colour()),
                "iris" => linear(look.c.eye_colour()),
                _ => Vec3::new(mat.color[0], mat.color[1], mat.color[2]),
            };
            push(out, &w, p, paint);
        }
    }
}

fn push(out: &mut Vec<Tri>, w: &Affine3A, p: &ocw_assets::model::Primitive, paint: Vec3) {
    for t in p.indices.chunks(3) {
        let v = |k: usize| t[k] as usize;
        let shade = |k: usize| p.colors.get(v(k)).map_or(1.0, |c| c[0]);
        out.push(Tri {
            p: [0, 1, 2].map(|k| w.transform_point3(Vec3::from(p.positions[v(k)]))),
            n: [0, 1, 2].map(|k| {
                w.transform_vector3(Vec3::from(p.normals[v(k)]))
                    .normalize_or_zero()
            }),
            c: paint * ((shade(0) + shade(1) + shade(2)) / 3.0),
        });
    }
}

/// The bike of `profile` without its far model.
fn bike_tris(profile: ProfileId, out: &mut Vec<Tri>) {
    let m = ocw_assets::shipped::bike_model(profile);
    let far = m.node(pose::bike_nodes::LOD1);
    for (i, node) in m.nodes.iter().enumerate() {
        if far.is_some_and(|l| i == l || m.is_below(i, l)) {
            continue;
        }
        let w = m.world(i);
        for p in &node.primitives {
            let mat = &m.materials[p.material];
            push(
                out,
                &w,
                p,
                Vec3::new(mat.color[0], mat.color[1], mat.color[2]),
            );
        }
    }
}

/// A camera: yaw (degrees; 180 = in front of the rider, 90 = the right
/// side), pitch, the picture's centre and half height (m).
struct View {
    yaw: f32,
    pitch: f32,
    centre: Vec3,
    half: f32,
    w: usize,
    h: usize,
}

impl View {
    fn axes(&self) -> (Vec3, Vec3, Vec3) {
        let (yaw, pitch) = ((self.yaw - 180.0).to_radians(), self.pitch.to_radians());
        let v = Vec3::new(
            yaw.sin() * pitch.cos(),
            pitch.sin(),
            -yaw.cos() * pitch.cos(),
        );
        let r = Vec3::Y.cross(v).normalize();
        (v, r, v.cross(r))
    }

    fn project(&self, p: Vec3) -> (f32, f32, f32) {
        let (v, r, up) = self.axes();
        let s = self.h as f32 / (2.0 * self.half);
        let q = p - self.centre;
        (
            self.w as f32 / 2.0 + q.dot(r) * s,
            self.h as f32 / 2.0 - q.dot(up) * s,
            q.dot(v),
        )
    }
}

const BACKGROUND: [u8; 3] = [196, 198, 202];

/// Renders `tris`: colours into `img` (RGB) and coverage into `mask`.
fn render(tris: &[Tri], view: &View, img: &mut [u8], mask: &mut [bool]) {
    let (v, r, up) = view.axes();
    // The same light in every picture: a key from the upper left in
    // front, a soft fill from the right.
    let light = (v * 0.8 + up * 0.55 - r * 0.45).normalize();
    let fill = (v * 0.6 + r * 0.8).normalize();
    let (w, h) = (view.w, view.h);
    let mut depth = vec![f32::MIN; w * h];
    for t in tris {
        let s = t.p.map(|p| view.project(p));
        let area = (s[1].0 - s[0].0) * (s[2].1 - s[0].1) - (s[2].0 - s[0].0) * (s[1].1 - s[0].1);
        if area >= 0.0 {
            continue;
        }
        let lo = |k: fn(&(f32, f32, f32)) -> f32, n: usize| {
            s.iter()
                .map(k)
                .fold(f32::MAX, f32::min)
                .floor()
                .clamp(0.0, n as f32 - 1.0) as usize
        };
        let hi = |k: fn(&(f32, f32, f32)) -> f32, n: usize| {
            s.iter()
                .map(k)
                .fold(f32::MIN, f32::max)
                .ceil()
                .clamp(0.0, n as f32 - 1.0) as usize
        };
        let (x0, x1, y0, y1) = (
            lo(|p| p.0, w),
            hi(|p| p.0, w),
            lo(|p| p.1, h),
            hi(|p| p.1, h),
        );
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let e = |a: (f32, f32, f32), b: (f32, f32, f32)| {
                    (b.0 - a.0) * (py - a.1) - (b.1 - a.1) * (px - a.0)
                };
                let k = [
                    e(s[1], s[2]) / area,
                    e(s[2], s[0]) / area,
                    e(s[0], s[1]) / area,
                ];
                if k.iter().any(|q| *q < 0.0) {
                    continue;
                }
                let z = k[0] * s[0].2 + k[1] * s[1].2 + k[2] * s[2].2;
                if z <= depth[y * w + x] {
                    continue;
                }
                depth[y * w + x] = z;
                mask[y * w + x] = true;
                let n = (t.n[0] * k[0] + t.n[1] * k[1] + t.n[2] * k[2]).normalize_or_zero();
                let lit = 0.3 + 0.9 * n.dot(light).max(0.0) + 0.25 * n.dot(fill).max(0.0);
                let c = t.c * lit;
                let o = (y * w + x) * 3;
                img[o] = srgb(c.x);
                img[o + 1] = srgb(c.y);
                img[o + 2] = srgb(c.z);
            }
        }
    }
}

fn save(path: &str, img: &[u8], w: usize, h: usize) {
    image::save_buffer(
        path,
        img,
        w as u32,
        h as u32,
        image::ExtendedColorType::Rgb8,
    )
    .expect("the picture");
    println!("{path}");
}

fn canvas(w: usize, h: usize) -> (Vec<u8>, Vec<bool>) {
    (BACKGROUND.repeat(w * h), vec![false; w * h])
}

/// Standing at ease: the triangles and the framing's centre (knees to
/// above the head).
fn standing(look: &Look) -> (Vec<Tri>, Vec3) {
    let rig = ocw_assets::shipped::rider_rig().for_body(&look.c);
    let p = pose::idle(&rig, 0.0);
    let m = posed(look, &p);
    let mut tris = Vec::new();
    rider_tris(&m, look, p.hand_shapes, &mut tris);
    let y = |n: &str| m.world(m.node(n).unwrap()).translation.y;
    let centre = Vec3::new(0.0, 0.5 * (y(nodes::HEAD) + 0.12 + y(nodes::SHIN[1])), 0.0);
    (tris, centre)
}

/// The heights (world m, standing at ease) of the sternal notch, the bust
/// point and the chest's lower edge of `look`, its stature (the skin's
/// top to the soles), the soles' height and the middle of the upper arm.
fn landmarks(look: &Look) -> (f32, f32, f32, f32, f32, f32) {
    use ocw_assets::figure;
    let rig = ocw_assets::shipped::rider_rig().for_body(&look.c);
    let p = pose::idle(&rig, 0.0);
    let m = posed(look, &p);
    let (mut top, mut floor) = (f32::MIN, f32::MAX);
    for (i, node) in m.nodes.iter().enumerate() {
        let (g, t) = rider::girth_transform(&m, i, &look.c);
        let w = m.world(i);
        for q in &node.primitives {
            let skin = m.materials[q.material].name == "skin";
            for v in &q.positions {
                let y = w.transform_point3(g * Vec3::from(*v) + t).y;
                floor = floor.min(y);
                if skin {
                    top = top.max(y);
                }
            }
        }
    }
    let base = look.c.base;
    let (mut best, mut at) = (0.0f32, (0.0f32, 0.3f32));
    for i in 0..=200 {
        for j in 0..=300 {
            let (x, h) = (i as f32 * 0.001, 0.1 + j as f32 * 0.001);
            let d = figure::jersey_push(base, x, h);
            if d > best {
                (best, at) = (d, (x, h));
            }
        }
    }
    let under = (0..3000)
        .map(|k| 0.05 + k as f32 * 0.0001)
        .find(|h| figure::body_push(base, at.0, *h) > 0.001)
        .unwrap_or(at.1);
    // Heights above the torso's pivot → world (the torso node sits at
    // the pivot).
    let torso = m.world(m.node(nodes::TORSO).unwrap());
    let y = |h: f32| torso.transform_point3(Vec3::new(0.0, h, -0.1)).y;
    (
        y(figure::COLLARBONE_H),
        y(at.1),
        y(under),
        top - floor,
        floor,
        {
            let j = |n: &str| m.world(m.node(n).unwrap()).translation.y;
            0.5 * (j(nodes::UPPER_ARM[1]) + j(nodes::FOREARM[1]))
        },
    )
}

/// The shoulders of every body, each in another jersey, posed, near and
/// far (the generator's model).
fn shoulders(dir: &str, all: &[Look]) {
    use ocw_assets::rider::Detail;
    let kits: [&[&str]; 5] = [
        &[],
        &["jersey-long-sleeve"],
        &["jersey-aero"],
        &["skinsuit"],
        &["jersey-long-sleeve"],
    ];
    let profile = ProfileId::Road;
    let (w, h) = (640usize, 480usize);
    for (look, kit) in all.iter().zip(kits) {
        let rig = ocw_assets::shipped::rider_rig().for_body(&look.c);
        let bike = ocw_assets::shipped::bike_rig(profile);
        let body = pose::BodyFit::new(&rig, &bike, look.c.scale());
        let on = |p: PoseParams| pose::pose(&body.rider, &body.bike, &body.fit, &p);
        let poses = [
            ("standing", pose::idle(&rig, 0.0)),
            ("hoods", on(PoseParams::default())),
            (
                "drops",
                on(PoseParams {
                    drops: 1.0,
                    tuck: 1.0,
                    ..Default::default()
                }),
            ),
            (
                "out-of-saddle",
                on(PoseParams {
                    stand: 1.0,
                    ..Default::default()
                }),
            ),
        ];
        let kit_name = kit.first().map_or("club", |k| k);
        for (detail, tail) in [(Detail::High, ""), (Detail::Low, "-far")] {
            let f = Figure::new(look.c.base, ocw_core::KitCut::Auto);
            let model = ocw_assets::figure::shaped(&rider::build(detail), f);
            for (pose_name, p) in &poses {
                let m = posed_model(model.clone(), look, p);
                let mut tris = Vec::new();
                rider_tris_in(&m, look, kit, p.hand_shapes, &mut tris);
                let at = |s: usize| m.world(m.node(nodes::UPPER_ARM[s]).unwrap()).translation;
                let centre = Vec3::from(at(0) + at(1)) * 0.5 - Vec3::Y * 0.06;
                for (name, yaw, pitch) in [
                    ("behind", 0.0, 0.0),
                    ("behind-above", 0.0, 35.0),
                    ("three-quarter-behind", 40.0, 12.0),
                ] {
                    let view = View {
                        yaw,
                        pitch,
                        centre,
                        half: 0.24,
                        w,
                        h,
                    };
                    let (mut img, mut mask) = canvas(w, h);
                    render(&tris, &view, &mut img, &mut mask);
                    let path = format!(
                        "{dir}/shoulder-{}-{kit_name}-{pose_name}-{name}{tail}.png",
                        look.id
                    );
                    save(&path, &img, w, h);
                }
            }
        }
    }
}

fn main() {
    let dir = std::env::args().nth(1).expect("OUT_DIR");
    std::fs::create_dir_all(&dir).expect("OUT_DIR");
    let all = looks();
    if std::env::args().nth(2).as_deref() == Some("shoulders") {
        return shoulders(&dir, &all);
    }
    let (sw, sh) = (640usize, 900usize);
    for look in &all {
        let (tris, centre) = standing(look);
        for (name, yaw) in [("front", 180.0), ("three-quarter", 140.0), ("side", 90.0)] {
            let view = View {
                yaw,
                pitch: 0.0,
                centre,
                half: 0.62,
                w: sw,
                h: sh,
            };
            let (mut img, mut mask) = canvas(sw, sh);
            render(&tris, &view, &mut img, &mut mask);
            save(&format!("{dir}/stand-{}-{name}.png", look.id), &img, sw, sh);
        }
    }
    // Side silhouettes of the feminine bodies with body A's outline.
    let (a_tris, a_centre) = standing(&all[0]);
    for look in all.iter().filter(|l| l.c.base.is_feminine()) {
        let (tris, _) = standing(look);
        let view = View {
            yaw: 90.0,
            pitch: 0.0,
            centre: a_centre,
            half: 0.62,
            w: sw,
            h: sh,
        };
        let (mut img, mut mask) = canvas(sw, sh);
        let (mut scratch, mut a_mask) = canvas(sw, sh);
        render(&tris, &view, &mut img, &mut mask);
        render(&a_tris, &view, &mut scratch, &mut a_mask);
        for (k, on) in mask.iter().enumerate() {
            let c = if *on { [44, 48, 56] } else { [236, 236, 232] };
            img[k * 3..k * 3 + 3].copy_from_slice(&c);
        }
        // Body A's outline in orange.
        for y in 1..sh - 1 {
            for x in 1..sw - 1 {
                let k = y * sw + x;
                if a_mask[k]
                    && (!a_mask[k - 1] || !a_mask[k + 1] || !a_mask[k - sw] || !a_mask[k + sw])
                {
                    for d in [0, 1, sw, sw + 1] {
                        img[(k + d - 1) * 3..(k + d - 1) * 3 + 3].copy_from_slice(&[245, 124, 0]);
                    }
                }
            }
        }
        // A 5 cm bar (in the rider's own size) at the bottom left.
        let px = (0.05 * sh as f32 / (2.0 * view.half)).round() as usize;
        for y in sh - 40..sh - 34 {
            for x in 30..30 + px {
                img[(y * sw + x) * 3..(y * sw + x) * 3 + 3].copy_from_slice(&[20, 20, 20]);
            }
        }
        save(&format!("{dir}/silhouette-{}.png", look.id), &img, sw, sh);
    }
    // The measured lines over the real bodies' band (side, standing).
    for look in all.iter().filter(|l| l.c.base.is_feminine()) {
        let (tris, centre) = standing(look);
        let (notch, bust, under, measured, floor, mid_arm) = landmarks(look);
        // The rider's stature as set (the skin's top under the hair and
        // helmet reads a little low).
        let stature = f32::from(look.c.height_cm) / 100.0;
        let view = View {
            yaw: 90.0,
            pitch: 0.0,
            centre,
            half: 0.62,
            w: sw,
            h: sh,
        };
        let (mut img, mut mask) = canvas(sw, sh);
        render(&tris, &view, &mut img, &mut mask);
        let row = |y: f32| view.project(Vec3::new(0.0, y, 0.0)).1.round() as i64;
        // ANSUR II 2012 women: the bust point 9.7 % ± 1.3 % of the stature
        // below the sternal notch.
        let (b0, b1) = (row(notch - 0.084 * stature), row(notch - 0.110 * stature));
        for y in b0.max(0)..=b1.min(sh as i64 - 1) {
            for x in 0..sw {
                let o = (y as usize * sw + x) * 3;
                img[o] = ((u16::from(img[o]) + 255) / 2) as u8;
                img[o + 1] = (u16::from(img[o + 1]) * 3 / 4) as u8;
                img[o + 2] = (u16::from(img[o + 2]) * 3 / 4) as u8;
            }
        }
        for (y, c) in [
            (notch, [30u8, 90, 230]),
            (mid_arm, [245, 140, 0]),
            (bust, [220, 20, 20]),
            (under, [20, 160, 40]),
        ] {
            let r = row(y);
            for dy in 0..2 {
                let yy = (r + dy).clamp(0, sh as i64 - 1) as usize;
                for x in 0..sw {
                    img[(yy * sw + x) * 3..(yy * sw + x) * 3 + 3].copy_from_slice(&c);
                }
            }
        }
        let px = (0.05 * sh as f32 / (2.0 * view.half)).round() as usize;
        for y in sh - 40..sh - 34 {
            for x in 30..30 + px {
                img[(y * sw + x) * 3..(y * sw + x) * 3 + 3].copy_from_slice(&[20, 20, 20]);
            }
        }
        println!(
            "{}: stature {:.1} cm (skin top to soles {:.1} cm), sternal notch {:.1} cm ({:.3} of stature), bust point {:.1} cm ({:.3}), {:.1} cm below the notch ({:.3} of stature; ANSUR II women 0.097 ± 0.013), lower edge {:.1} cm ({:.1} cm below the bust point), middle of the upper arm {:.1} cm (the bust point {:+.1} cm from it)",
            look.id,
            stature * 100.0,
            measured * 100.0,
            (notch - floor) * 100.0,
            (notch - floor) / stature,
            (bust - floor) * 100.0,
            (bust - floor) / stature,
            (notch - bust) * 100.0,
            (notch - bust) / stature,
            (under - floor) * 100.0,
            (bust - under) * 100.0,
            (mid_arm - floor) * 100.0,
            (bust - mid_arm) * 100.0,
        );
        save(&format!("{dir}/measure-{}.png", look.id), &img, sw, sh);
    }
    // On the road bike, hands on the hoods.
    let profile = ProfileId::Road;
    let (bw, bh) = (1100usize, 800usize);
    for look in all.iter().filter(|l| l.c.base.is_feminine()) {
        let rig = ocw_assets::shipped::rider_rig().for_body(&look.c);
        let bike = ocw_assets::shipped::bike_rig(profile);
        let body = pose::BodyFit::sized(
            &rig,
            &bike,
            look.c.scale(),
            &ocw_assets::shipped::bike_sizing(profile),
        );
        let p = pose::pose(&body.rider, &body.bike, &body.fit, &PoseParams::default());
        let m = posed(look, &p);
        let mut tris = Vec::new();
        rider_tris(&m, look, p.hand_shapes, &mut tris);
        bike_tris(profile, &mut tris);
        let torso = m.world(m.node(nodes::TORSO).unwrap()).translation;
        for (name, yaw, pitch) in [("side", 90.0, 0.0), ("three-quarter-front", 140.0, 8.0)] {
            let view = View {
                yaw,
                pitch,
                centre: Vec3::new(0.0, Vec3::from(torso).y - 0.25, Vec3::from(torso).z - 0.1),
                half: 0.62,
                w: bw,
                h: bh,
            };
            let (mut img, mut mask) = canvas(bw, bh);
            render(&tris, &view, &mut img, &mut mask);
            save(&format!("{dir}/bike-{}-{name}.png", look.id), &img, bw, bh);
        }
    }
}
