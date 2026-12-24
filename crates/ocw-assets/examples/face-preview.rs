//! Pictures of the generated rider's head without the app (spec 14 Phase
//! 4, 4N *Faces*): a small software renderer for shaping the face – the
//! near model's head with a look's hair, facial hair and glasses, from
//! the front, three-quarter and the side, in the look's colours, with the
//! vertex colours used as `ocw-render`'s gear shader uses them (a shade
//! on skin, eyes and lips; the hair's density on brows and beards).
//!
//! `cargo run -p ocw-assets --example face-preview -- OUT_DIR` writes
//! `face-<n>-<name>.png` per look and prints the triangles of the face's
//! nodes; `… -- OUT_DIR shapes` writes every face shape (4N Q35 (b)) with
//! a few looks – bare, bearded, with glasses, under a helmet, the eyes
//! closed by a blink (Q33 (b)) – one picture per view
//! (`shape-<id>-<look>-<front|three-quarter|side>.png`); `… -- OUT_DIR
//! glasses` the cycling glasses (4C), each on another face, with a road
//! helmet and bare; `… -- OUT_DIR fit` how far they are from the skin. Made-up looks only.

use glam::Vec3;
use ocw_assets::model::Model;
use ocw_assets::pose::nodes::{HEAD, NECK};
use ocw_assets::rider::{self, Detail};
use ocw_core::character::{Age, BEARDS, EYES, HAIR_STYLES, MOUSTACHES, hair_parse, list_parse};
use ocw_core::{BaseBody, Character, Rgb};

const SIZE: usize = 520;
/// Half the height of the picture (m).
const HALF: f32 = 0.165;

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

fn hash(p: Vec3) -> f32 {
    let q = (p * 1400.0).floor();
    let n = (q.x * 127.1 + q.y * 311.7 + q.z * 74.7).sin() * 43_758.547;
    n - n.floor()
}

struct Tri {
    p: [Vec3; 3],
    n: [Vec3; 3],
    c: [f32; 3],
    /// The skin's shade under facial hair (the vertex colour's green).
    g: [f32; 3],
    paint: Vec3,
    hair: bool,
    glossy: bool,
}

#[allow(clippy::too_many_arguments)] // one made-up look per line
fn look(
    name: &'static str,
    age: Age,
    skin: u8,
    hair: &str,
    hair_colour: u32,
    moustache: &str,
    beard: &str,
    eyes: &str,
    glasses: u8,
    helmet: bool,
) -> (&'static str, Character, bool) {
    let c = Character {
        base: BaseBody::A,
        age,
        skin,
        hair: hair_parse(hair).unwrap_or_else(|| panic!("hair {hair}: {HAIR_STYLES:?}")),
        hair_colour: Rgb(hair_colour),
        moustache: list_parse(&MOUSTACHES, moustache).expect("moustache"),
        beard: list_parse(&BEARDS, beard).expect("beard"),
        eyes: list_parse(&EYES, eyes).expect("eyes"),
        glasses,
        ..Default::default()
    };
    (name, c, helmet)
}

fn triangles(m: &Model, c: &Character, helmet: bool) -> Vec<Tri> {
    triangles_blink(m, c, helmet, 0.0)
}

/// The cycling glasses (4C) as worn kit; `Character::glasses` 10 + k
/// stands for pair k in this example.
fn pair_of(c: &Character) -> Option<&'static ocw_core::glasses::Pair> {
    ocw_core::glasses::PAIRS.get(usize::from(c.glasses).checked_sub(10)?)
}

/// [`triangles`] with the blink lids closed by `closed` (0 … 1).
fn triangles_blink(m: &Model, c: &Character, helmet: bool, closed: f32) -> Vec<Tri> {
    let mut m = m.clone();
    for f in rider::all_face_nodes() {
        for lid in f.lids {
            if let Some(i) = m.node(lid) {
                m.nodes[i].rotation = rider::blink_lid_rotation(closed);
            }
        }
    }
    let m = &m;
    let head = m.node(HEAD).expect("head");
    let mut variants: Vec<&str> = if helmet {
        Vec::new()
    } else {
        vec![rider::HELMET_OFF]
    };
    let pair = pair_of(c);
    variants.extend(pair.map(|p| p.model));
    let shown = rider::visible(c, &variants);
    let optional = rider::optional();
    let skin = linear(c.skin_colour());
    let mut out = Vec::new();
    for (i, node) in m.nodes.iter().enumerate() {
        // The head and everything on it, and the neck's own skin (the
        // jaw's seam into it).
        if !(i == head || m.is_below(i, head) || node.name == NECK) {
            continue;
        }
        // An optional node, or one below it, shows only with the look.
        let hidden = (0..m.nodes.len()).any(|j| {
            (j == i || m.is_below(i, j))
                && optional.contains(&m.nodes[j].name.as_str())
                && !shown.contains(&m.nodes[j].name.as_str())
        });
        if hidden {
            continue;
        }
        let w = m.world(i);
        for p in &node.primitives {
            let mat = &m.materials[p.material];
            let paint = match mat.name.as_str() {
                "skin" => skin,
                "hair" => linear(c.hair_shown()),
                "facial_hair" => linear(c.facial_hair_shown()),
                "skin_line" => linear(c.skin_line_colour()),
                "lips" => linear(c.lip_colour()),
                "iris" => linear(c.eye_colour()),
                "glasses_frame" => linear(pair.map_or(Rgb(0x1B1D21), |p| p.frame)),
                "lens" if pair.is_some() && node.name.starts_with("glasses") => {
                    linear(pair.expect("a pair").lens)
                }
                _ => Vec3::new(mat.color[0], mat.color[1], mat.color[2]),
            };
            let hair = matches!(mat.name.as_str(), "hair" | "facial_hair");
            let glossy = matches!(
                mat.name.as_str(),
                "iris" | "eye_white" | "lens" | "eye_glint"
            );
            for t in p.indices.chunks(3) {
                let v = |k: usize| t[k] as usize;
                out.push(Tri {
                    p: [0, 1, 2].map(|k| w.transform_point3(Vec3::from(p.positions[v(k)]))),
                    n: [0, 1, 2]
                        .map(|k| w.transform_vector3(Vec3::from(p.normals[v(k)])).normalize()),
                    c: [0, 1, 2].map(|k| p.colors.get(v(k)).map_or(1.0, |c| c[0])),
                    g: [0, 1, 2].map(|k| p.colors.get(v(k)).map_or(1.0, |c| c[1])),
                    paint,
                    hair,
                    glossy,
                });
            }
        }
    }
    out
}

fn render(tris: &[Tri], skin: Vec3, yaw: f32, pitch: f32, img: &mut [u8], x0: usize, width: usize) {
    let centre = rider::skull_centre() + Vec3::new(0.0, -0.035, 0.0);
    let v = Vec3::new(
        yaw.sin() * pitch.cos(),
        pitch.sin(),
        -yaw.cos() * pitch.cos(),
    );
    let r = Vec3::Y.cross(v).normalize();
    let up = v.cross(r);
    let light = (v * 0.8 + up * 0.55 - r * 0.45).normalize();
    let fill = (v * 0.6 + r * 0.8).normalize();
    let mut depth = vec![f32::MIN; SIZE * SIZE];
    let scale = SIZE as f32 / (2.0 * HALF);
    for t in tris {
        let s = t.p.map(|p| {
            let q = p - centre;
            (
                SIZE as f32 / 2.0 + q.dot(r) * scale,
                SIZE as f32 / 2.0 - q.dot(up) * scale,
                q.dot(v),
            )
        });
        // Back faces are culled, as in the game (y grows downwards).
        let area = (s[1].0 - s[0].0) * (s[2].1 - s[0].1) - (s[2].0 - s[0].0) * (s[1].1 - s[0].1);
        if area >= 0.0 {
            continue;
        }
        let (min_x, max_x) = (
            s.iter()
                .map(|p| p.0)
                .fold(f32::MAX, f32::min)
                .floor()
                .max(0.0) as usize,
            s.iter()
                .map(|p| p.0)
                .fold(f32::MIN, f32::max)
                .ceil()
                .min(SIZE as f32 - 1.0) as usize,
        );
        let (min_y, max_y) = (
            s.iter()
                .map(|p| p.1)
                .fold(f32::MAX, f32::min)
                .floor()
                .max(0.0) as usize,
            s.iter()
                .map(|p| p.1)
                .fold(f32::MIN, f32::max)
                .ceil()
                .min(SIZE as f32 - 1.0) as usize,
        );
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let e = |a: (f32, f32, f32), b: (f32, f32, f32)| {
                    (b.0 - a.0) * (py - a.1) - (b.1 - a.1) * (px - a.0)
                };
                let w = [
                    e(s[1], s[2]) / area,
                    e(s[2], s[0]) / area,
                    e(s[0], s[1]) / area,
                ];
                if w.iter().any(|k| *k < 0.0) {
                    continue;
                }
                let z = w[0] * s[0].2 + w[1] * s[1].2 + w[2] * s[2].2;
                if z <= depth[y * SIZE + x] {
                    continue;
                }
                depth[y * SIZE + x] = z;
                let n = (t.n[0] * w[0] + t.n[1] * w[1] + t.n[2] * w[2]).normalize();
                let at = t.p[0] * w[0] + t.p[1] * w[1] + t.p[2] * w[2];
                let shade = t.c[0] * w[0] + t.c[1] * w[1] + t.c[2] * w[2];
                let albedo = if t.hair {
                    let dots = hash(at) * 0.9;
                    let cover = ((shade * 1.15 - dots) / 0.25).clamp(0.0, 1.0);
                    let under = skin * (t.g[0] * w[0] + t.g[1] * w[1] + t.g[2] * w[2]);
                    under + (t.paint - under) * cover
                } else {
                    t.paint * shade
                };
                let lit = 0.28 + 0.95 * n.dot(light).max(0.0) + 0.25 * n.dot(fill).max(0.0);
                let half = (light + v).normalize();
                let spec = if t.glossy {
                    0.6 * n.dot(half).max(0.0).powf(120.0)
                } else {
                    0.0
                };
                let c = albedo * lit + Vec3::splat(spec);
                let o = (y * width + x0 + x) * 3;
                img[o] = srgb(c.x);
                img[o + 1] = srgb(c.y);
                img[o + 2] = srgb(c.z);
            }
        }
    }
}

/// One view of `c` as its own picture.
fn picture(
    m: &Model,
    c: &Character,
    helmet: bool,
    closed: f32,
    (yaw, pitch): (f32, f32),
    path: &str,
) {
    let tris = triangles_blink(m, c, helmet, closed);
    let mut img = vec![0u8; SIZE * SIZE * 3];
    for px in img.chunks_mut(3) {
        px.copy_from_slice(&[150, 170, 190]);
    }
    render(
        &tris,
        linear(c.skin_colour()),
        (yaw - 180.0).to_radians(),
        pitch.to_radians(),
        &mut img,
        0,
        SIZE,
    );
    image::save_buffer(
        path,
        &img,
        SIZE as u32,
        SIZE as u32,
        image::ExtendedColorType::Rgb8,
    )
    .expect("the picture");
    println!("{path}");
}

/// Every face shape (4N Q35 (b)) with made-up looks of different skin
/// tones, ages, hair, facial hair, glasses and helmets, one picture per
/// view.
fn shapes(m: &Model, dir: &str) {
    use ocw_core::character::FACES;
    const FRONT: (f32, f32) = (180.0, 0.0);
    const THREE_QUARTER: (f32, f32) = (140.0, -4.0);
    const SIDE: (f32, f32) = (90.0, 0.0);
    for (k, name) in FACES.iter().enumerate() {
        let id = name.to_lowercase();
        let face = k as u8;
        // Skin tones light to dark, spread over the shapes.
        let light = [1u8, 3, 0, 2, 4][k];
        let dark = [13u8, 15, 11, 14, 12][k];
        let looks = [
            (
                "bare",
                look(
                    "bare",
                    Age::Thirties,
                    light,
                    "short-textured",
                    0x6B4426,
                    "none",
                    "none",
                    "hazel",
                    0,
                    false,
                ),
                0.0,
            ),
            (
                "bare-dark",
                look(
                    "bare-dark",
                    Age::Twenties,
                    dark,
                    "cornrows",
                    0x15110F,
                    "none",
                    "none",
                    "dark-brown",
                    0,
                    false,
                ),
                0.0,
            ),
            (
                "beard",
                look(
                    "beard",
                    Age::Fifties,
                    [6u8, 9, 5, 8, 10][k],
                    "side-part",
                    0x3B2A20,
                    "classic",
                    "full",
                    "blue",
                    0,
                    false,
                ),
                0.0,
            ),
            (
                "glasses",
                look(
                    "glasses",
                    Age::Sixties,
                    [2u8, 12, 7, 14, 4][k],
                    "mid-length",
                    0x9C9A96,
                    "none",
                    "none",
                    "green",
                    2,
                    false,
                ),
                0.0,
            ),
            (
                "helmet",
                look(
                    "helmet",
                    Age::Forties,
                    [10u8, 4, 15, 1, 13][k],
                    "crew-cut",
                    0x15110F,
                    "none",
                    "chin-strap",
                    "brown",
                    1,
                    true,
                ),
                0.0,
            ),
            (
                "blink",
                look(
                    "blink",
                    Age::Seventies,
                    [5u8, 14, 3, 11, 8][k],
                    "bald",
                    0xC4C2BE,
                    "pencil",
                    "goatee",
                    "grey",
                    0,
                    false,
                ),
                1.0,
            ),
        ];
        for (what, (_, c, helmet), closed) in looks {
            let c = Character { face, ..c };
            for (view, at) in [
                ("front", FRONT),
                ("three-quarter", THREE_QUARTER),
                ("side", SIDE),
            ] {
                if view == "side" && what != "helmet" && what != "bare" {
                    continue;
                }
                let path = format!("{dir}/shape-{id}-{what}-{view}.png");
                picture(m, &c, helmet, closed, at, &path);
            }
        }
    }
}

/// Every pair of the cycling glasses (4C) on another face, bare and
/// under a helmet.
fn glasses(m: &Model, dir: &str) {
    use ocw_core::character::FACES;
    for (k, p) in ocw_core::glasses::PAIRS.iter().enumerate() {
        for (what, helmet) in [("bare", false), ("helmet", true)] {
            let c = Character {
                face: (k % FACES.len()) as u8,
                glasses: 10 + k as u8,
                skin: (k * 2 + 1) as u8,
                ..Default::default()
            };
            for (view, at) in [
                ("front", (180.0, 0.0)),
                ("three-quarter", (140.0, -4.0)),
                ("side", (90.0, 0.0)),
            ] {
                let path = format!("{dir}/glasses-{}-{what}-{view}.png", p.kind);
                picture(m, &c, helmet, 0.0, at, &path);
            }
        }
    }
}

/// How far each pair of the cycling glasses is from the skin (mm), the
/// nearest over every face shape and both ends of its slider: the lens,
/// the frame, and the lens in front of the pupils.
fn fit(m: &Model) {
    let skull = rider::skull_centre();
    for p in &ocw_core::glasses::PAIRS {
        let i = m.node(p.node).expect("the pair's node");
        let w = m.world(i);
        let mut worst = [(f32::MAX, Vec3::ZERO, 0); 2];
        let mut pupil = (f32::MAX, 0.0f32);
        for k in 0..2 * ocw_assets::faces::SHAPES {
            let f = ocw_assets::faces::Face::of_end(k / 2, k % 2 == 1);
            let mut eye = f32::MAX;
            for prim in &m.nodes[i].primitives {
                let slot = m.materials[prim.material].name.as_str();
                if slot == ocw_assets::glasses::DARK {
                    continue;
                }
                let is_lens = usize::from(slot != ocw_assets::glasses::LENS);
                for t in prim.indices.chunks(3) {
                    let [a, b, c] = [0, 1, 2]
                        .map(|j| w.transform_point3(Vec3::from(prim.positions[t[j] as usize])));
                    for u in 0..=6 {
                        for v in 0..=(6 - u) {
                            let q = a + (b - a) * (u as f32 / 6.0) + (c - a) * (v as f32 / 6.0);
                            let over = f.over(q);
                            let rel = q - skull;
                            // (The temples lie along the head.)
                            if rel.z < -0.05 && over < worst[is_lens].0 {
                                worst[is_lens] = (over, rel, k);
                            }
                            let e = ocw_assets::faces::eye_centre(1) - skull;
                            if is_lens == 0 && (rel.x - e.x.abs()).hypot(rel.y - e.y) < 0.003 {
                                eye = eye.min(over);
                            }
                        }
                    }
                }
            }
            pupil = (pupil.0.min(eye), pupil.1.max(eye));
        }
        let mm = |v: Vec3| (v * 1e3).round();
        println!(
            "{}: lens {:.1} mm at {} (face {}), frame {:.1} mm at {} (face {}), before the pupil {:.1} to {:.1} mm",
            p.kind,
            worst[0].0 * 1e3,
            mm(worst[0].1),
            worst[0].2,
            worst[1].0 * 1e3,
            mm(worst[1].1),
            worst[1].2,
            pupil.0 * 1e3,
            pupil.1 * 1e3
        );
    }
}

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    std::fs::create_dir_all(&dir).expect("the output folder");
    let m = rider::build(Detail::High);
    for f in rider::all_face_nodes() {
        for name in [f.features, f.lips, f.lip_lower, f.jaw]
            .into_iter()
            .chain(f.lids)
            .chain(f.beards)
            .chain(f.moustaches)
            .chain(f.lines)
        {
            let i = m.node(name).expect("node");
            let tris: usize = m.nodes[i].primitives.iter().map(|p| p.triangles()).sum();
            println!("{name}: {tris} triangles");
        }
    }
    if std::env::args().nth(2).as_deref() == Some("shapes") {
        shapes(&m, &dir);
        return;
    }
    if std::env::args().nth(2).as_deref() == Some("fit") {
        fit(&m);
        return;
    }
    if std::env::args().nth(2).as_deref() == Some("glasses") {
        glasses(&m, &dir);
        return;
    }
    println!(
        "mouth (from the skull's centre): {}",
        ocw_assets::faces::mouth() - rider::skull_centre()
    );
    // How far the helmets' straps are from the face's skin (m).
    let f = ocw_assets::faces::Face::get();
    for h in ocw_assets::helmet::Helmet::ALL {
        let i = m.node(h.node()).expect("helmet");
        let w = m.world(i);
        let mut near: Vec<(i32, i32, f32)> = Vec::new();
        for p in &m.nodes[i].primitives {
            if m.materials[p.material].name != ocw_assets::helmet::DETAIL {
                continue;
            }
            for v in &p.positions {
                let q = w.transform_point3(Vec3::from(*v));
                let rel = q - rider::skull_centre();
                let az = rel.x.atan2(-(rel.z + 0.012)).to_degrees();
                if rel.y < 0.0 && az.abs() < 79.0 {
                    near.push((az.abs() as i32 / 10 * 10, (rel.y * 100.0) as i32, f.over(q)));
                }
            }
        }
        near.sort_by(|a, b| a.partial_cmp(b).expect("numbers"));
        near.dedup_by(|b, a| a.0 == b.0 && a.1 == b.1);
        println!("{h:?} straps (angle, height cm, mm over the skin):");
        for (a, y, over) in near {
            println!("  {a:3} {y:4} {:6.1}", over * 1e3);
        }
    }
    let looks = [
        look(
            "ada",
            Age::Twenties,
            1,
            "long",
            0x7E3A24,
            "none",
            "none",
            "green",
            0,
            false,
        ),
        look(
            "cyd",
            Age::Forties,
            11,
            "crew-cut",
            0x3B2A20,
            "none",
            "short-boxed",
            "dark-brown",
            0,
            false,
        ),
        look(
            "dag",
            Age::Seventies,
            5,
            "bald",
            0x9C9A96,
            "classic",
            "full",
            "blue",
            2,
            false,
        ),
        look(
            "eve",
            Age::Sixties,
            14,
            "low-bun",
            0x15110F,
            "none",
            "none",
            "dark-brown",
            2,
            false,
        ),
        look(
            "finn",
            Age::Thirties,
            8,
            "short-textured",
            0x6B4426,
            "none",
            "stubble",
            "hazel",
            0,
            false,
        ),
        look(
            "gus",
            Age::Fifties,
            3,
            "side-part",
            0xA0703F,
            "pencil",
            "chin-strap",
            "grey",
            1,
            true,
        ),
        look(
            "hal",
            Age::Thirties,
            9,
            "buzz-cut",
            0x15110F,
            "handlebar",
            "goatee",
            "brown",
            0,
            false,
        ),
        look(
            "ike",
            Age::Forties,
            6,
            "shaved",
            0xB3482A,
            "chevron",
            "long",
            "amber",
            0,
            false,
        ),
        look(
            "jo",
            Age::Twenties,
            15,
            "afro",
            0x15110F,
            "horseshoe",
            "short-stubble-beard",
            "dark-brown",
            0,
            true,
        ),
    ];
    let views = [(180f32, 0f32), (140.0, -4.0), (90.0, 0.0), (165.0, -28.0)];
    for (k, (name, c, helmet)) in looks.iter().enumerate() {
        let tris = triangles(&m, c, *helmet);
        let width = SIZE * views.len();
        let mut img = vec![0u8; width * SIZE * 3];
        for px in img.chunks_mut(3) {
            px.copy_from_slice(&[150, 170, 190]);
        }
        for (j, (yaw, pitch)) in views.iter().enumerate() {
            // 180° is the front, as `camera.closeup`'s yaw.
            render(
                &tris,
                linear(c.skin_colour()),
                (yaw - 180.0).to_radians(),
                pitch.to_radians(),
                &mut img,
                j * SIZE,
                width,
            );
        }
        let path = format!("{dir}/face-{}-{name}.png", k + 1);
        image::save_buffer(
            &path,
            &img,
            width as u32,
            SIZE as u32,
            image::ExtendedColorType::Rgb8,
        )
        .expect("the picture");
        println!("{path}: {} triangles", tris.len());
    }
}
