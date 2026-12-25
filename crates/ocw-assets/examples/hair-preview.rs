//! Close-ups of every hair style without the app (spec 14 Phase 4, 4N
//! *Hair*): a small software renderer for shaping the hair – the near
//! model's head with one made-up look per style (skin tones, ages, hair
//! colours with grey), under the base road helmet and bare (the helmet
//! off, 4N Q28), from the front, three-quarter, the side and the back,
//! and each style under all four helmets from behind. The vertex colours
//! are used as `ocw-render`'s gear shader uses them (`gear.wesl`,
//! `KIND_HAIR`): the hair's density thinning into the skin, the shade,
//! the strands' flow coordinate and texture (hair v2), and the thinning
//! rank with the look's hairline (4N Q36).
//!
//! `… -- OUT_DIR hairline` instead writes the hairlines (4N Q36 (c)):
//! `hairline-<look>-<full|receding|thinning-crown|both>-<view>.jpg` for a
//! few made-up riders bare-headed, from the front, a high three-quarter
//! view and above.
//!
//! `… -- OUT_DIR helmets` writes the four helmets (4C) on three made-up
//! heads from the front, three quarters, the side, behind, above and
//! below: `helmet-<helmet>-<look>-<view>.jpg`.
//!
//! `cargo run --release -p ocw-assets --example hair-preview -- OUT_DIR`
//! writes `<style>-<helmet|bare>-<view>.jpg` and
//! `<style>-helmets-<helmet>.jpg` (one picture per file) and prints the
//! triangles of every hair node. Made-up looks only.

use glam::Vec3;
use ocw_assets::model::Model;
use ocw_assets::pose::nodes::{HEAD, NECK};
use ocw_assets::rider::{self, Detail};
use ocw_core::character::{Age, HAIR_STYLES, hair_id};
use ocw_core::{BaseBody, Character, Rgb};

const SIZE: usize = 440;
/// Supersampling per axis.
const SS: usize = 2;
/// Half the height of the picture (m).
const HALF: f32 = 0.18;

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

fn srgb(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    s * 255.0
}

fn hash3(i: [i32; 3]) -> f32 {
    let n = (i[0] as f32 * 127.1 + i[1] as f32 * 311.7 + i[2] as f32 * 74.7).sin() * 43_758.547;
    n - n.floor()
}

/// Value noise in 0 … 1 (as the shader's `noise3`).
fn noise3(p: Vec3) -> f32 {
    let i = p.floor();
    let f = p - i;
    let u = f * f * (Vec3::splat(3.0) - 2.0 * f);
    let c = |dx: i32, dy: i32, dz: i32| hash3([i.x as i32 + dx, i.y as i32 + dy, i.z as i32 + dz]);
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let x00 = lerp(c(0, 0, 0), c(1, 0, 0), u.x);
    let x10 = lerp(c(0, 1, 0), c(1, 1, 0), u.x);
    let x01 = lerp(c(0, 0, 1), c(1, 0, 1), u.x);
    let x11 = lerp(c(0, 1, 1), c(1, 1, 1), u.x);
    lerp(lerp(x00, x10, u.y), lerp(x01, x11, u.y), u.z)
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The hair's albedo at rest point `p` with vertex colour `vc` (the
/// shader's `KIND_HAIR` branch, close up).
fn hair_albedo(paint: Vec3, skin: Vec3, vc: [f32; 4], p: Vec3, kept: f32) -> Vec3 {
    let flow = vc[3] < 0.995;
    let dens = vc[0].clamp(0.0, 1.0) * if flow { kept } else { 1.0 };
    let strand = if flow {
        let texture = ((1.0 - vc[3]) * 100.0).round() as u32;
        let s = vc[2] * 0.5;
        match texture {
            // Wavy, curly, coily.
            2 => noise3(Vec3::new(
                (s + 0.004 * (p.y * 180.0).sin()) * 1800.0,
                p.y * 25.0,
                p.z * 25.0,
            )),
            3 => {
                let c = noise3(p * 260.0);
                0.5 * noise3(Vec3::new(
                    (s + 0.006 * (p.y * 420.0 + p.x * 300.0).sin()) * 1500.0,
                    p.y * 60.0,
                    p.z * 60.0,
                )) + 0.5 * c
            }
            4 => {
                let c = noise3(p * 700.0);
                smoothstep(0.25, 0.75, c)
            }
            5 => noise3(p * 1600.0),
            _ => noise3(Vec3::new(s * 1800.0, p.y * 25.0 + p.x * 9.0, p.z * 25.0)),
        }
    } else {
        noise3(Vec3::new(p.x * 900.0, p.y * 110.0, p.z * 900.0))
    };
    let clump = if flow {
        noise3(Vec3::new(vc[2] * 0.5 * 160.0, p.y * 8.0, p.z * 8.0))
    } else {
        0.5
    };
    let shade = if flow { vc[1] } else { 1.0 };
    let hair = paint * (0.72 + 0.56 * strand) * (0.85 + 0.3 * clump) * shade;
    let cover = if flow {
        // (As gear.wesl's v2 hairline, close up.)
        let edge = smoothstep(0.16, 0.84, dens);
        let grain = noise3(p * 4200.0);
        let broken = smoothstep(0.0, 1.0, (edge * 1.25 - grain * 0.5) / 0.35);
        let w = ((1.0 - edge) * smoothstep(0.0, 0.15, edge) * 2.0).min(1.0);
        (edge + (broken - edge) * w).clamp(0.0, 1.0)
    } else {
        let dots = noise3(p * 1400.0) * 0.9;
        smoothstep(dots, dots + 0.4, dens * 1.3)
    };
    let under = skin * vc[1];
    under + (hair - under) * cover
}

struct Tri {
    p: [Vec3; 3],
    n: [Vec3; 3],
    c: [[f32; 4]; 3],
    /// The thinning rank (4N Q36; 0 without one).
    rank: [f32; 3],
    paint: Vec3,
    hair: bool,
    shade: bool,
    glossy: bool,
}

struct Look {
    style: u8,
    c: Character,
    what: String,
    /// The pictures' name after the style's id ("-fringe": the same
    /// rider with a fringe, 4S F4).
    tag: &'static str,
}

/// `l` with a fringe and hair tie `tie` (4S F4), its pictures tagged.
fn with_fringe(mut l: Look, tie: u8) -> Look {
    l.c.fringe = true;
    l.c.hair_tie = tie;
    l.what = format!(
        "{}, a fringe, hair tie {}",
        l.what,
        ocw_core::character::HAIR_TIES[tie as usize]
            .0
            .to_lowercase()
    );
    l.tag = "-fringe";
    l
}

/// `l` with hair tie `tie` (4S F4).
fn with_tie(mut l: Look, tie: u8) -> Look {
    l.c.hair_tie = tie;
    if tie != 0 {
        l.what = format!(
            "{}, hair tie {}",
            l.what,
            ocw_core::character::HAIR_TIES[tie as usize]
                .0
                .to_lowercase()
        );
    }
    l
}

fn look(name: &'static str, style: &str, age: Age, skin: u8, colour: u32, base: BaseBody) -> Look {
    let s = (0..HAIR_STYLES.len() as u8)
        .find(|i| hair_id(*i) == style)
        .unwrap_or_else(|| panic!("hair {style}"));
    let c = Character {
        base,
        age,
        skin,
        hair: s,
        hair_colour: Rgb(colour),
        glasses: 0,
        ..Default::default()
    };
    let colour = ocw_core::character::hair_colour_name(Rgb(colour)).unwrap_or("custom");
    let what = format!(
        "{name}: {}, age {}, skin {skin}, {} hair{}",
        HAIR_STYLES[s as usize],
        age.id(),
        colour.to_lowercase(),
        if c.grey_share() > 0.0 {
            format!(" ({:.0} % grey)", c.grey_share() * 100.0)
        } else {
            String::new()
        }
    );
    Look {
        style: s,
        c,
        what,
        tag: "",
    }
}

fn triangles(m: &Model, c: &Character, variants: &[&str]) -> Vec<Tri> {
    let head = m.node(HEAD).expect("head");
    let shown = rider::visible(c, variants);
    let optional = rider::optional();
    let skin = linear(c.skin_colour());
    let mut out = Vec::new();
    for (i, node) in m.nodes.iter().enumerate() {
        if !(i == head || m.is_below(i, head) || node.name == NECK) {
            continue;
        }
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
                "hair_tie" => linear(c.hair_tie_colour()),
                "iris" => linear(c.eye_colour()),
                "helmet" => Vec3::new(0.62, 0.05, 0.04),
                _ => Vec3::new(mat.color[0], mat.color[1], mat.color[2]),
            };
            let hair = matches!(mat.name.as_str(), "hair" | "facial_hair");
            let shade = matches!(mat.name.as_str(), "skin" | "lips" | "eye_white" | "iris");
            let glossy = matches!(
                mat.name.as_str(),
                "iris" | "eye_white" | "lens" | "eye_glint" | "helmet"
            );
            for t in p.indices.chunks(3) {
                let v = |k: usize| t[k] as usize;
                out.push(Tri {
                    p: [0, 1, 2].map(|k| w.transform_point3(Vec3::from(p.positions[v(k)]))),
                    n: [0, 1, 2]
                        .map(|k| w.transform_vector3(Vec3::from(p.normals[v(k)])).normalize()),
                    c: [0, 1, 2].map(|k| p.colors.get(v(k)).copied().unwrap_or([1.0; 4])),
                    rank: [0, 1, 2].map(|k| p.uvs.get(v(k)).map_or(0.0, |u| u[0])),
                    paint,
                    hair,
                    shade,
                    glossy,
                });
            }
        }
    }
    out
}

/// Renders `tris` seen from `yaw` (0: the front) and `pitch` (up: from
/// above) into a `SIZE` × `SIZE` RGB picture.
fn render(tris: &[Tri], skin: Vec3, yaw: f32, pitch: f32, thinning: (f32, f32)) -> Vec<u8> {
    let n = SIZE * SS;
    let centre = rider::skull_centre() + Vec3::new(0.0, -0.03, 0.0);
    let v = Vec3::new(
        yaw.sin() * pitch.cos(),
        pitch.sin(),
        -yaw.cos() * pitch.cos(),
    );
    let r = Vec3::Y.cross(v).normalize();
    let up = v.cross(r);
    let light = (v * 0.7 + up * 0.6 - r * 0.45).normalize();
    let fill = (v * 0.6 + r * 0.8).normalize();
    let mut depth = vec![f32::MIN; n * n];
    let mut col = vec![Vec3::new(0.32, 0.4, 0.5); n * n];
    let scale = n as f32 / (2.0 * HALF);
    for t in tris {
        let s = t.p.map(|p| {
            let q = p - centre;
            (
                n as f32 / 2.0 + q.dot(r) * scale,
                n as f32 / 2.0 - q.dot(up) * scale,
                q.dot(v),
            )
        });
        let area = (s[1].0 - s[0].0) * (s[2].1 - s[0].1) - (s[2].0 - s[0].0) * (s[1].1 - s[0].1);
        if area >= 0.0 {
            continue;
        }
        let lo = |k: fn(&(f32, f32, f32)) -> f32| {
            s.iter().map(k).fold(f32::MAX, f32::min).floor().max(0.0) as usize
        };
        let hi = |k: fn(&(f32, f32, f32)) -> f32| {
            s.iter()
                .map(k)
                .fold(f32::MIN, f32::max)
                .ceil()
                .min(n as f32 - 1.0) as usize
        };
        for y in lo(|p| p.1)..=hi(|p| p.1) {
            for x in lo(|p| p.0)..=hi(|p| p.0) {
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
                if z <= depth[y * n + x] {
                    continue;
                }
                depth[y * n + x] = z;
                let nn = (t.n[0] * w[0] + t.n[1] * w[1] + t.n[2] * w[2]).normalize();
                let at = t.p[0] * w[0] + t.p[1] * w[1] + t.p[2] * w[2];
                let mut vc = [0.0f32; 4];
                for (k, c) in vc.iter_mut().enumerate() {
                    *c = t.c[0][k] * w[0] + t.c[1][k] * w[1] + t.c[2][k] * w[2];
                }
                let rank = t.rank[0] * w[0] + t.rank[1] * w[1] + t.rank[2] * w[2];
                let albedo = if t.hair {
                    let kept = ocw_assets::hair::kept(rank, thinning);
                    hair_albedo(t.paint, skin, vc, at, kept)
                } else if t.shade {
                    t.paint * vc[0]
                } else {
                    t.paint
                };
                let lit = 0.25 + 0.95 * nn.dot(light).max(0.0) + 0.25 * nn.dot(fill).max(0.0);
                let half = (light + v).normalize();
                let spec = if t.glossy {
                    0.5 * nn.dot(half).max(0.0).powf(80.0)
                } else if t.hair {
                    0.06 * nn.dot(half).max(0.0).powf(12.0)
                } else {
                    0.0
                };
                col[y * n + x] = albedo * lit + Vec3::splat(spec);
            }
        }
    }
    let mut img = vec![0u8; SIZE * SIZE * 3];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let mut c = Vec3::ZERO;
            for dy in 0..SS {
                for dx in 0..SS {
                    c += col[(y * SS + dy) * n + x * SS + dx];
                }
            }
            c /= (SS * SS) as f32;
            let o = (y * SIZE + x) * 3;
            img[o] = srgb(c.x) as u8;
            img[o + 1] = srgb(c.y) as u8;
            img[o + 2] = srgb(c.z) as u8;
        }
    }
    img
}

fn save(path: &str, img: &[u8]) {
    image::save_buffer(
        path,
        img,
        SIZE as u32,
        SIZE as u32,
        image::ExtendedColorType::Rgb8,
    )
    .expect("the picture");
}

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let only = std::env::args().nth(2);
    std::fs::create_dir_all(&dir).expect("the output folder");
    let m = rider::build(Detail::High);
    let low = rider::build(Detail::Low);
    // (With the swinging locks' joints below the piece, 4S F4.)
    let tris = |m: &Model, name: &str| -> usize {
        m.node(name)
            .map(|i| {
                (0..m.nodes.len())
                    .filter(|j| *j == i || m.is_below(*j, i))
                    .flat_map(|j| m.nodes[j].primitives.iter())
                    .map(|p| p.triangles())
                    .sum()
            })
            .unwrap_or(0)
    };
    for i in 0..HAIR_STYLES.len() as u8 {
        let under: Vec<String> = rider::hair_nodes(i)
            .iter()
            .map(|n| format!("{n} {} (far {})", tris(&m, n), tris(&low, n)))
            .collect();
        let bare: Vec<String> = rider::hair_nodes_bare(i)
            .iter()
            .map(|n| format!("{n} {}", tris(&m, n)))
            .collect();
        println!(
            "{}: {} | bare {}",
            HAIR_STYLES[i as usize],
            under.join(", "),
            bare.join(", ")
        );
    }
    use BaseBody::{A, B, C};
    if only.as_deref() == Some("hairline") {
        hairlines(&dir, &m);
        return;
    }
    if only.as_deref() == Some("helmets") {
        helmets(&dir, &m);
        return;
    }
    let looks = [
        look("ada", "short", Age::Thirties, 4, 0x6B4426, A),
        look("bo", "buzz-cut", Age::Forties, 12, 0x15110F, A),
        look("cara", "long", Age::Twenties, 1, 0x7E3A24, B),
        look("dee", "ponytail", Age::Thirties, 8, 0x3B2A20, B),
        look("elin", "bun", Age::Fifties, 6, 0xD8B27A, B),
        look("fred", "bald", Age::Seventies, 5, 0x9C9A96, A),
        look("gil", "shaved", Age::Thirties, 15, 0x15110F, A),
        look("hugo", "crew-cut", Age::Sixties, 3, 0xA0703F, A),
        look("ivo", "short-textured", Age::Twenties, 9, 0x3B2A20, C),
        look("jon", "side-part", Age::Fifties, 2, 0x6B4426, C),
        look("kofi", "short-curly", Age::Thirties, 11, 0x15110F, C),
        look("lena", "afro", Age::Twenties, 14, 0x15110F, B),
        look("mia", "pixie", Age::Forties, 0, 0xB3482A, B),
        look("nora", "mid-length", Age::Twenties, 7, 0xD8B27A, B),
        look("oda", "long-curly", Age::Thirties, 13, 0x3B2A20, B),
        look("pia", "low-ponytail", Age::Sixties, 10, 0x15110F, B),
        look("quin", "single-braid", Age::Twenties, 3, 0xC0682E, B),
        look("rae", "two-braids", Age::Thirties, 15, 0x15110F, B),
        look("sol", "low-bun", Age::Seventies, 4, 0x6B4426, B),
        look("tam", "locs-tied-back", Age::Thirties, 14, 0x3B2A20, A),
        look("uli", "cornrows", Age::Twenties, 12, 0x15110F, A),
        // The women's styles (4S F4), varied riders and ties.
        with_tie(
            look("vera", "french-braid", Age::Thirties, 5, 0x7E3A24, B),
            4,
        ),
        with_tie(
            look("wen", "boxer-braids", Age::Twenties, 13, 0x15110F, B),
            3,
        ),
        look("xia", "messy-bun", Age::Forties, 2, 0xD8B27A, B),
        with_tie(
            look("yara", "braided-bun", Age::Thirties, 10, 0x3B2A20, B),
            5,
        ),
        look("zoe", "half-up", Age::Twenties, 1, 0xB3482A, B),
        look("ama", "bob", Age::Fifties, 8, 0x15110F, B),
        look("bea", "long-bob", Age::Thirties, 4, 0x6B4426, B),
        look("cleo", "long-wavy", Age::Twenties, 11, 0x3B2A20, B),
        // The fringe on a few styles (any style takes it).
        with_fringe(look("dora", "ponytail", Age::Twenties, 6, 0xC0682E, B), 6),
        with_fringe(look("eve", "long", Age::Thirties, 9, 0x15110F, B), 0),
        with_fringe(look("fay", "bob", Age::Forties, 3, 0xD8B27A, B), 0),
        with_fringe(look("gia", "two-braids", Age::Twenties, 14, 0x15110F, B), 2),
        with_fringe(look("hal", "short", Age::Thirties, 7, 0x6B4426, A), 0),
    ];
    let views = [
        ("front", 0f32, 4f32),
        ("threeq", 40.0, 6.0),
        ("side", 90.0, 4.0),
        ("back", 180.0, 14.0),
    ];
    let mut index = String::new();
    for l in &looks {
        let id = format!("{}{}", hair_id(l.style), l.tag);
        if only.as_deref().is_some_and(|o| !id.contains(o)) {
            continue;
        }
        let skin = linear(l.c.skin_colour());
        index.push_str(&format!("{id}: {}\n", l.what));
        for (state, variants) in [("helmet", &[][..]), ("bare", &[rider::HELMET_OFF][..])] {
            let t = triangles(&m, &l.c, variants);
            for (view, yaw, pitch) in views {
                let img = render(
                    &t,
                    skin,
                    yaw.to_radians(),
                    pitch.to_radians(),
                    l.c.hairline_shown().thinning(),
                );
                save(&format!("{dir}/{id}-{state}-{view}.jpg"), &img);
            }
        }
        for (h, variant) in [
            ("road", None),
            ("light", Some("helmet-light")),
            ("aero-road", Some("helmet-aero-road")),
            ("tt", Some("helmet-tt")),
        ] {
            let v: Vec<&str> = variant.into_iter().collect();
            let t = triangles(&m, &l.c, &v);
            let img = render(
                &t,
                skin,
                150f32.to_radians(),
                10f32.to_radians(),
                (0.0, 0.0),
            );
            save(&format!("{dir}/{id}-helmets-{h}.jpg"), &img);
        }
    }
    std::fs::write(format!("{dir}/looks.txt"), index).expect("looks.txt");
}

/// The four helmets (4C) on three made-up heads, one picture per view.
fn helmets(dir: &str, m: &Model) {
    use BaseBody::{A, B, C};
    let mut looks = [
        look("ada", "long", Age::Twenties, 2, 0x7E3A24, B),
        look("bo", "short", Age::Forties, 12, 0x15110F, A),
        look("cleo", "two-braids", Age::Thirties, 7, 0xD8B27A, C),
    ];
    looks[1].c.glasses = 1;
    let views = [
        ("front", 0f32, 0f32),
        ("threeq", 40.0, 4.0),
        ("side", 90.0, 0.0),
        ("back", 180.0, 8.0),
        ("back-threeq", 140.0, 15.0),
        ("top", 0.0, 80.0),
        ("below", 35.0, -30.0),
    ];
    for l in &looks {
        let skin = linear(l.c.skin_colour());
        let name = l.what.split(':').next().unwrap_or("rider");
        for (h, variant) in [
            ("road", None),
            ("light", Some("helmet-light")),
            ("aero-road", Some("helmet-aero-road")),
            ("tt", Some("helmet-tt")),
        ] {
            let v: Vec<&str> = variant.into_iter().collect();
            let t = triangles(m, &l.c, &v);
            for (view, yaw, pitch) in views {
                let img = render(&t, skin, yaw.to_radians(), pitch.to_radians(), (0.0, 0.0));
                save(&format!("{dir}/helmet-{h}-{name}-{view}.jpg"), &img);
            }
        }
    }
}

/// The hairlines (4N Q36 (c)): made-up riders bare-headed at their age's
/// proposal and every hairline, from the front, a high three-quarter view
/// and above (one picture per file).
fn hairlines(dir: &str, m: &Model) {
    use BaseBody::{A, B, C};
    use ocw_core::character::Hairline;
    let riders = [
        look("ada", "short", Age::Thirties, 3, 0x3B2A20, A),
        look("ben", "short", Age::Fifties, 13, 0x15110F, A),
        look("cleo", "side-part", Age::Seventies, 2, 0xB3482A, A),
        look("dag", "crew-cut", Age::Sixties, 10, 0x6B4426, C),
        look("eda", "mid-length", Age::Seventies, 6, 0x9C9A96, B),
        look("fin", "buzz-cut", Age::Fifties, 15, 0x15110F, A),
    ];
    let views = [
        ("front", 0f32, 4f32),
        ("threeq-top", 35.0, 38.0),
        ("top", 10.0, 80.0),
    ];
    let mut index = String::new();
    for l in &riders {
        let skin = linear(l.c.skin_colour());
        let t = triangles(m, &l.c, &[rider::HELMET_OFF]);
        let name = l.what.split(':').next().unwrap_or("rider");
        index.push_str(&format!(
            "{name}: {} – the age proposes {}\n",
            l.what,
            l.c.hairline_shown().name()
        ));
        for h in Hairline::ALL {
            for (view, yaw, pitch) in views {
                let img = render(&t, skin, yaw.to_radians(), pitch.to_radians(), h.thinning());
                save(
                    &format!("{dir}/hairline-{name}-{}-{view}.jpg", h.id()),
                    &img,
                );
            }
        }
    }
    std::fs::write(format!("{dir}/hairlines.txt"), index).expect("the index");
}
