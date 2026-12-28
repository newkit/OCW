//! Pictures of the bikes without the app (the realism plan's bikes, spec
//! 14 Phase 15, 15T): a small software renderer with a sun, its shadow and
//! a sky that every paint mirrors a little, for judging the generated
//! shapes on a machine without a graphics card.
//!
//! `cargo run --release -p ocw-assets --example bike-preview -- OUT_DIR
//! [--bike STEM,…] [--view NAME,…] [--variants ID,…] [--level close|group|far]
//! [--at NODE:DX,DY,DZ:YAW,PITCH,DIST] [--size WxH]
//! [--rider hoods|handshake|tops|drops]`
//!
//! - `STEM`: a bike file's (`road-aero`, `tt`, `road-aero-newkit`, …);
//! - `NAME`: `side`, `front34`, `rear34`, `drivetrain`, `cockpit`,
//!   `frontwheel`, `saddle` – the realism plan's cameras;
//! - `--at`: a camera of one's own round a rig node (yaw 0: from in front,
//!   90: from the drive side, 180: from behind);
//! - `--rider`: the default rider sits on the bike, the hands there.
//!
//! A surface seen from its inside is drawn in magenta: a hole, or a part
//! turned inside out.

use glam::{Mat3, Vec2, Vec3};
use ocw_assets::model::{Model, is_close_level};
use ocw_assets::pose::{self, BikeRig, Fit, PoseParams, RiderRig};
use ocw_assets::{bikes, livery, rider};
use ocw_core::ProfileId;

struct Tri {
    p: [Vec3; 3],
    n: [Vec3; 3],
    c: Vec3,
    metal: f32,
    rough: f32,
}

const STEMS: [(&str, ProfileId, &[&str]); 8] = [
    ("road-aero", ProfileId::RoadAero, &[]),
    ("road-climbing", ProfileId::RoadClimbing, &[]),
    ("road-endurance", ProfileId::Road, &[]),
    ("tt", ProfileId::TimeTrial, &[]),
    ("gravel", ProfileId::Gravel, &[]),
    ("mtb-hardtail", ProfileId::Mountain, &[]),
    ("folding", ProfileId::Folding, &[]),
    (
        "road-aero-newkit",
        ProfileId::RoadAero,
        &[livery::FRAME_VARIANT],
    ),
];

/// The frame's colour per bike (made up, light enough to show the shapes).
fn paint(stem: &str) -> Vec3 {
    match stem {
        "road-aero" => Vec3::new(0.55, 0.03, 0.03),
        "road-climbing" => Vec3::new(0.02, 0.13, 0.50),
        "road-endurance" => Vec3::new(0.03, 0.20, 0.04),
        "tt" => Vec3::new(0.22, 0.30, 0.33),
        "gravel" => Vec3::new(0.34, 0.33, 0.03),
        "mtb-hardtail" => Vec3::new(0.80, 0.16, 0.01),
        "folding" => Vec3::new(0.30, 0.60, 0.80),
        _ => Vec3::new(0.02, 0.02, 0.03),
    }
}

fn triangles(m: &Model, level: &str, frame: Vec3) -> Vec<Tri> {
    let mut out = Vec::new();
    let replaced = |i: usize| {
        let close = ocw_assets::model::close_name(&m.nodes[i].name);
        m.nodes
            .iter()
            .any(|n| n.parent == Some(i) && n.name == close)
    };
    for (i, node) in m.nodes.iter().enumerate() {
        let far = m.under_named(i, |n| n == "lod1");
        let close = m.under_named(i, is_close_level);
        let shown = match level {
            "far" => far,
            "group" => !far && !close,
            _ => !far && !replaced(i),
        };
        if !shown {
            continue;
        }
        let w = m.world(i);
        for p in &node.primitives {
            let mat = &m.materials[p.material];
            let c = if mat.name == "frame" {
                frame
            } else {
                Vec3::new(mat.color[0], mat.color[1], mat.color[2])
            };
            for t in p.indices.chunks(3) {
                out.push(Tri {
                    p: [0, 1, 2]
                        .map(|k| w.transform_point3(Vec3::from(p.positions[t[k] as usize]))),
                    n: [0, 1, 2].map(|k| w.transform_vector3(Vec3::from(p.normals[t[k] as usize]))),
                    c,
                    metal: mat.metallic,
                    rough: mat.roughness,
                });
            }
        }
    }
    out
}

/// The default rider on the bike `bike`, the hands in the `grip`.
fn seated(near: &Model, bike: &Model, grip: &str) -> Model {
    let bike = BikeRig::from_model(bike).expect("a bike rig");
    let rig = RiderRig::from_model(near).expect("a rider rig");
    let on = |name: &str| if grip == name { 1.0 } else { 0.0 };
    let params = PoseParams {
        crank: 1.1,
        handshake: on("handshake"),
        tops: on("tops"),
        drops: on("drops"),
        ..Default::default()
    };
    let p = pose::pose(&rig, &bike, &Fit::new(&rig, &bike), &params);
    let mut m = near.clone();
    p.apply(&mut m);
    let shown = rider::base_visible();
    let hands: Vec<&str> = (0..2)
        .map(|s| rider::hand::node(p.hand_shapes[s], s))
        .collect();
    let hide: Vec<usize> = rider::optional()
        .into_iter()
        .filter(|n| !shown.contains(n))
        .chain(rider::hand::nodes())
        .filter(|n| !hands.contains(n))
        .filter_map(|n| m.node(n))
        .collect();
    for i in 0..m.nodes.len() {
        if hide.iter().any(|&h| m.is_below(i, h)) {
            m.nodes[i].primitives.clear();
        }
    }
    m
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

/// The sky and the ground a mirror sees in direction `d`.
fn world(d: Vec3) -> Vec3 {
    let sky = Vec3::new(0.42, 0.60, 0.88).lerp(Vec3::new(0.85, 0.90, 0.95), (1.0 - d.y).powi(3));
    let ground = Vec3::new(0.26, 0.23, 0.18);
    let t = ((d.y + 0.06) / 0.12).clamp(0.0, 1.0);
    ground.lerp(sky, t)
}

/// A camera: where it stands, right, up and forward.
struct Camera {
    eye: Vec3,
    m: Mat3,
    scale: f32,
    size: (usize, usize),
}

fn raster(tris: &[Tri], cam: &Camera, mut put: impl FnMut(usize, usize, f32, Vec3, &Tri, bool)) {
    let (w, h) = cam.size;
    for t in tris {
        let v = t.p.map(|p| {
            let q = p - cam.eye;
            let c = Vec3::new(
                q.dot(cam.m.x_axis),
                q.dot(cam.m.y_axis),
                q.dot(cam.m.z_axis),
            );
            Vec3::new(
                0.5 * w as f32 + cam.scale * c.x / c.z,
                0.5 * h as f32 - cam.scale * c.y / c.z,
                c.z,
            )
        });
        if v.iter().any(|v| v.z < 0.02) {
            continue;
        }
        let area = (v[1] - v[0]).truncate().perp_dot((v[2] - v[0]).truncate());
        if area.abs() < 1e-7 {
            continue;
        }
        let lo = v[0].min(v[1]).min(v[2]);
        let hi = v[0].max(v[1]).max(v[2]);
        if hi.x < 0.0 || hi.y < 0.0 || lo.x > w as f32 || lo.y > h as f32 {
            continue;
        }
        for j in lo.y.max(0.0) as usize..((hi.y + 1.0) as usize).min(h) {
            for i in lo.x.max(0.0) as usize..((hi.x + 1.0) as usize).min(w) {
                let q = Vec2::new(i as f32 + 0.5, j as f32 + 0.5);
                let e = |a: Vec3, b: Vec3| (b - a).truncate().perp_dot(q - a.truncate()) / area;
                let b = Vec3::new(e(v[1], v[2]), e(v[2], v[0]), e(v[0], v[1]));
                if b.min_element() < 0.0 {
                    continue;
                }
                let inv = b.x / v[0].z + b.y / v[1].z + b.z / v[2].z;
                let z = 1.0 / inv;
                let b = Vec3::new(b.x / v[0].z, b.y / v[1].z, b.z / v[2].z) * z;
                put(i, j, z, b, t, area > 0.0);
            }
        }
    }
}

fn render(
    tris: &[Tri],
    target: Vec3,
    yaw: f32,
    pitch: f32,
    dist: f32,
    size: (usize, usize),
) -> Vec<u8> {
    const S: usize = 2;
    let (y, p) = (yaw.to_radians(), pitch.to_radians());
    let off = Vec3::new(y.sin() * p.cos(), p.sin(), -y.cos() * p.cos());
    let look = |eye: Vec3, f: Vec3| {
        let r = f.cross(Vec3::Y).normalize();
        (eye, Mat3::from_cols(r, r.cross(f), f))
    };
    let (w, h) = (size.0 * S, size.1 * S);
    let (eye, m) = look(target + off * dist, -off);
    let cam = Camera {
        eye,
        m,
        scale: 0.5 * h as f32 / (0.35f32).tan(),
        size: (w, h),
    };
    // The sun: from the drive side, in front and above.
    let sun = Vec3::new(0.62, 0.70, -0.36).normalize();
    let n = 4096;
    let (seye, sm) = look(target + sun * 20.0, -sun);
    let scam = Camera {
        eye: seye,
        m: sm,
        scale: n as f32 * 20.0 / (dist * 1.6).min(2.4),
        size: (n, n),
    };
    let mut depth = vec![f32::MAX; n * n];
    raster(tris, &scam, |i, j, z, _, _, _| {
        let d = &mut depth[j * n + i];
        *d = d.min(z);
    });
    let lit = |p: Vec3| -> f32 {
        let q = p - scam.eye;
        let c = Vec3::new(q.dot(sm.x_axis), q.dot(sm.y_axis), q.dot(sm.z_axis));
        let (x, y) = (
            0.5 * n as f32 + scam.scale * c.x / c.z,
            0.5 * n as f32 - scam.scale * c.y / c.z,
        );
        let mut sum = 0.0;
        for (dx, dy) in [(-0.7, -0.7), (0.7, -0.7), (-0.7, 0.7), (0.7, 0.7)] {
            let (i, j) = ((x + dx) as i32, (y + dy) as i32);
            let outside = i < 0 || j < 0 || i >= n as i32 || j >= n as i32;
            if outside || depth[j as usize * n + i as usize] > c.z - 0.0012 {
                sum += 1.0;
            }
        }
        sum / 4.0
    };
    let mut buf: Vec<(f32, u32, Vec3, bool)> = vec![(f32::MAX, 0, Vec3::ZERO, false); w * h];
    let base = tris.as_ptr() as usize;
    raster(tris, &cam, |i, j, z, b, t, back| {
        let d = &mut buf[j * w + i];
        if z < d.0 {
            let k = (std::ptr::from_ref(t) as usize - base) / std::mem::size_of::<Tri>();
            *d = (z, k as u32, b, back);
        }
    });
    let shade = |i: usize, j: usize| -> Vec3 {
        let (z, k, b, back) = buf[j * w + i];
        let ray = {
            let x = (i as f32 + 0.5 - 0.5 * w as f32) / cam.scale;
            let y = (0.5 * h as f32 - j as f32 - 0.5) / cam.scale;
            m.x_axis * x + m.y_axis * y + m.z_axis
        };
        if z == f32::MAX {
            // The ground with the bike's shadow, or the sky.
            if ray.y < 0.0 {
                let p = eye - ray * (eye.y / ray.y);
                if p.distance(target) < 6.0 {
                    return Vec3::new(0.33, 0.30, 0.24) * (0.35 + 0.65 * lit(p));
                }
            }
            return Vec3::new(0.35, 0.56, 0.85);
        }
        if back {
            return Vec3::new(1.0, 0.0, 1.0);
        }
        let t = &tris[k as usize];
        let nrm = (t.n[0] * b.x + t.n[1] * b.y + t.n[2] * b.z).normalize_or(Vec3::Y);
        let p = eye + ray * z;
        let v = -ray.normalize();
        let shadow = lit(p + nrm * 0.0006);
        let diffuse = t.c * (1.0 - 0.85 * t.metal);
        let f0 = Vec3::splat(0.04).lerp(t.c, t.metal);
        let amb =
            Vec3::new(0.50, 0.50, 0.50).lerp(Vec3::new(0.85, 0.92, 1.0), 0.5 + 0.5 * nrm.y) * 0.55;
        let half = (sun + v).normalize();
        let gloss = 2.0 / (t.rough * t.rough * t.rough * t.rough).max(1e-3);
        let spec = nrm.dot(half).max(0.0).powf(gloss) * (gloss + 2.0) / 25.0;
        let f =
            f0 + (Vec3::ONE - f0) * (1.0 - nrm.dot(v).clamp(0.0, 1.0)).powi(5) * (1.0 - t.rough);
        let refl = 2.0 * nrm * nrm.dot(v) - v;
        let mirror = world(refl).lerp(Vec3::splat(0.45), (t.rough * 1.1).min(1.0));
        diffuse * (amb + Vec3::splat(2.0) * nrm.dot(sun).max(0.0) * shadow)
            + f * mirror
            + f0 * spec * shadow * nrm.dot(sun).max(0.0)
    };
    let mut rgb = Vec::with_capacity(size.0 * size.1 * 3);
    for j in 0..size.1 {
        for i in 0..size.0 {
            let mut c = Vec3::ZERO;
            for y in 0..S {
                for x in 0..S {
                    c += shade(i * S + x, j * S + y).min(Vec3::splat(1.5));
                }
            }
            let c = c / (S * S) as f32;
            rgb.extend([srgb(c.x), srgb(c.y), srgb(c.z)]);
        }
    }
    rgb
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut out = String::from("bike-preview");
    let (mut stems, mut views, mut variants) = (Vec::new(), Vec::new(), Vec::new());
    let (mut level, mut size) = (String::from("close"), (1600usize, 900usize));
    let mut at: Vec<String> = Vec::new();
    let mut on: Option<String> = None;
    let list = |s: &str| s.split(',').map(String::from).collect::<Vec<_>>();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut next = || it.next().expect("a value").as_str();
        match a.as_str() {
            "--bike" => stems = list(next()),
            "--view" => views = list(next()),
            "--variants" => variants = list(next()),
            "--level" => level = next().into(),
            "--at" => at.push(next().into()),
            "--rider" => on = Some(next().into()),
            "--size" => {
                let v = next();
                let (w, h) = v.split_once('x').expect("WxH");
                size = (w.parse().unwrap(), h.parse().unwrap());
            }
            other => out = other.into(),
        }
    }
    std::fs::create_dir_all(&out).expect("the folder");
    let near = rider::build(rider::Detail::High);
    let low = rider::build(rider::Detail::Low);
    let tail = variants.iter().map(|v| format!("-{v}")).collect::<String>();
    for (stem, profile, own) in STEMS {
        if !stems.is_empty() && !stems.iter().any(|s| s == stem) {
            continue;
        }
        let mut fitted: Vec<&str> = own.to_vec();
        fitted.extend(variants.iter().map(String::as_str));
        let m = bikes::build_file(profile, &near, &low, &fitted);
        let mut tris = triangles(&m, &level, paint(stem));
        println!("{stem}{tail} {level}: {} triangles", tris.len());
        if let Some(grip) = &on {
            tris.extend(triangles(&seated(&near, &m, grip), "group", Vec3::ONE));
        }
        let mine = |n: &&ocw_assets::model::Node| {
            !n.primitives.is_empty() && (level == "close") == n.name.starts_with("close_")
        };
        for n in m.nodes.iter().filter(mine) {
            let of = |p: &ocw_assets::model::Primitive| p.indices.len() / 3;
            let slots: Vec<String> = n
                .primitives
                .iter()
                .map(|p| format!("{} {}", m.materials[p.material].name, of(p)))
                .collect();
            let all: usize = n.primitives.iter().map(of).sum();
            println!("  {}: {all} ({})", n.name, slots.join(", "));
        }
        let node = |n: &str| m.position(n).unwrap_or_else(|| panic!("no node {n}"));
        let (crank, rear, front) = (node("crank"), node("wheel_rear"), node("wheel_front"));
        let (bar, saddle) = (node("handlebar"), node("saddle"));
        let mid = Vec3::new(0.0, 0.5 * (saddle.y + 0.05), 0.5 * (front.z + rear.z));
        let whole = ((rear.z - front.z + 2.0 * rear.y) * 1.13).max(1.9);
        let named = [
            ("side", mid, 90.0, 2.0, whole),
            ("front34", mid, 38.0, 12.0, whole),
            ("rear34", mid, 142.0, 12.0, whole),
            (
                "drivetrain",
                Vec3::new(
                    0.05,
                    0.5 * (crank.y + rear.y),
                    0.5 * (crank.z + rear.z) + 0.03,
                ),
                100.0,
                6.0,
                0.78,
            ),
            (
                "cockpit",
                bar + Vec3::new(0.0, -0.04, 0.02),
                42.0,
                18.0,
                0.8,
            ),
            ("frontwheel", front + Vec3::Y * 0.06, 62.0, 8.0, 0.80),
            ("saddle", saddle - Vec3::Y * 0.10, 128.0, 12.0, 0.62),
        ];
        let mut shots: Vec<(String, Vec3, f32, f32, f32)> = named
            .iter()
            .filter(|v| views.iter().any(|w| w == v.0) || (views.is_empty() && at.is_empty()))
            .map(|v| (v.0.to_string(), v.1, v.2, v.3, v.4))
            .collect();
        for (k, a) in at.iter().enumerate() {
            let parts: Vec<&str> = a.split(':').collect();
            let num = |s: &str| -> Vec<f32> { s.split(',').map(|v| v.parse().unwrap()).collect() };
            let (o, c) = (num(parts[1]), num(parts[2]));
            shots.push((
                format!("at{k}-{}", parts[0]),
                node(parts[0]) + Vec3::new(o[0], o[1], o[2]),
                c[0],
                c[1],
                c[2],
            ));
        }
        for (name, target, yaw, pitch, dist) in shots {
            let rgb = render(&tris, target, yaw, pitch, dist, size);
            let mut ppm = format!("P6 {} {} 255\n", size.0, size.1).into_bytes();
            ppm.extend(rgb);
            let tag = if level == "close" {
                String::new()
            } else {
                format!("-{level}")
            };
            std::fs::write(format!("{out}/{stem}{tail}-{name}{tag}.ppm"), ppm).expect("written");
        }
    }
}
