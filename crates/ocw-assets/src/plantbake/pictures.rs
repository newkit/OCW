//! Pictures of the plant pictures for review: every bark as a flat piece
//! and on a trunk with a 10 cm scale, the sheets and patterns in a crown's
//! colour; and the measure of a bark's scale (cracks per 10 cm).

use image::{Rgb, RgbImage};

use super::canvas::{A, Img, Texel};
use super::{Levels, levels};
use crate::convert::to_srgb;
use crate::plants::{Kind, Plant};
use crate::posters::{text_line, tiny_skia};
use crate::stable::Stable;

/// Pixels per metre of the bark pictures.
const PX_PER_M: f64 = 1000.0;
const GREY: [f32; 3] = [0.35, 0.36, 0.37];
/// Summer crowns (linear), for the sheets and patterns.
const LEAF: [f32; 3] = [0.095, 0.165, 0.030];
const NEEDLE: [f32; 3] = [0.030, 0.062, 0.024];

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn unit(v: [f32; 3]) -> [f32; 3] {
    let l = dot(v, v).sqrt().max(1e-6);
    v.map(|c| c / l)
}

fn put(out: &mut RgbImage, x: u32, y: u32, c: [f32; 3]) {
    if x < out.width() && y < out.height() {
        let q = c.map(|v| (to_srgb(v) * 255.0).round() as u8);
        out.put_pixel(x, y, Rgb(q));
    }
}

/// Daylight on a surface: a sun from the upper left, a blue-white sky.
fn lit(albedo: [f32; 3], n: [f32; 3]) -> [f32; 3] {
    let sun = unit([-0.55, 0.50, 0.67]);
    let d = dot(n, sun).max(0.0) * 1.25;
    let sky = 0.42 * (0.65 + 0.35 * n[1]);
    let light = [d * 1.05 + sky * 0.95, d + sky, d * 0.90 + sky * 1.08];
    std::array::from_fn(|c| albedo[c] * light[c])
}

/// A label, its middle at `x` and its baseline at `y`.
fn label(out: &mut RgbImage, font: &[u8], s: &str, x: f32, y: f32, size: f32) {
    let (w, h) = out.dimensions();
    let (Some(path), Some(mut pm)) = (
        text_line(font, s, x, y, size, w as f32),
        tiny_skia::Pixmap::new(w, h),
    ) else {
        return;
    };
    pm.fill_path(
        &path,
        &tiny_skia::Paint::default(),
        tiny_skia::FillRule::Winding,
        tiny_skia::Transform::identity(),
        None,
    );
    for (p, o) in pm.pixels().iter().zip(out.pixels_mut()) {
        let a = f32::from(p.alpha()) / 255.0;
        o.0 = o.0.map(|c| (f32::from(c) * (1.0 - a) + 255.0 * a) as u8);
    }
}

/// A black and white scale of 10 cm, 2 cm to a field.
fn scale_bar(out: &mut RgbImage, font: &[u8], x: u32, y: u32, px_per_m: f64) {
    let field = px_per_m * 0.02;
    for j in 0..14 {
        for i in 0..(field * 5.0) as u32 {
            let white = ((f64::from(i) / field) as u32).is_multiple_of(2);
            put(out, x + i, y + j, [if white { 1.0 } else { 0.0 }; 3]);
        }
    }
    let mid = x as f32 + (field * 2.5) as f32;
    label(out, font, "10 cm", mid, y as f32 - 8.0, 26.0);
}

fn tiled(img: &Img, u: f64, v: f64) -> &Texel {
    let at = |t: f64, n: usize| ((t.rem_euclid(1.0) * n as f64) as usize).min(n - 1);
    img.at(at(u, img.w), at(v, img.h))
}

/// The bark picture at about the resolution it is looked at.
fn at_scale(p: &Plant, img: &Img, px_per_m: f64) -> Img {
    let px = ((f64::from(p.size_m) * px_per_m) as usize).clamp(64, img.w.min(1024));
    img.shrunk(px, px)
}

/// What the picture is multiplied by to be drawn in the tree's colour.
fn tint(p: &Plant, img: &Img) -> [f32; 3] {
    let m = super::bark::mean(img);
    p.colour
        .map_or([1.0; 3], |c| std::array::from_fn(|i| c[i] / m[i].max(1e-3)))
}

/// A standing trunk, `d` m thick, its middle at `mid` (px).
#[allow(clippy::too_many_arguments)]
fn trunk(
    out: &mut RgbImage,
    p: &Plant,
    img: &Img,
    tint: [f32; 3],
    d: f64,
    mid: f64,
    rows: std::ops::Range<u32>,
    px_per_m: f64,
) {
    let r = d / 2.0 * px_per_m;
    for y in rows {
        for x in (mid - r).ceil() as u32..(mid + r) as u32 {
            let q = ((f64::from(x) + 0.5 - mid) / r).clamp(-1.0, 1.0);
            let nz = (1.0 - q * q).sqrt();
            let u = q.asin_st() * d / 2.0 / f64::from(p.size_m);
            let v = f64::from(y) / px_per_m / f64::from(p.size_m);
            let t = tiled(img, u, v);
            // Round the trunk, up, out of it.
            let (tx, tz) = (nz as f32, -q as f32);
            let n = unit([
                t[4] * tx + t[6] * q as f32,
                t[5],
                t[4] * tz + t[6] * nz as f32,
            ]);
            let c = std::array::from_fn(|i| t[i] * tint[i]);
            put(out, x, y, lit(c, n));
        }
    }
}

/// A bark: a flat piece, a trunk in the picture's own colour and one in
/// the tree's, 1 mm to a pixel.
pub fn bark(p: &Plant, img: &Img, font: &[u8]) -> RgbImage {
    let small = at_scale(p, img, PX_PER_M);
    let mut out = RgbImage::new(1700, 1000);
    out.pixels_mut()
        .for_each(|q| q.0 = GREY.map(|v| (to_srgb(v) * 255.0) as u8));
    let size = f64::from(p.size_m) * PX_PER_M;
    for y in 0..1000 {
        for x in 0..700 {
            let t = tiled(&small, f64::from(x) / size, f64::from(y) / size);
            let n = unit([t[4], t[5], t[6]]);
            put(&mut out, x, y, lit([t[0], t[1], t[2]], n));
        }
    }
    let own = [1.0; 3];
    trunk(&mut out, p, &small, own, 0.40, 960.0, 0..1000, PX_PER_M);
    let drawn = tint(p, img);
    trunk(&mut out, p, &small, drawn, 0.40, 1440.0, 0..1000, PX_PER_M);
    scale_bar(&mut out, font, 24, 960, PX_PER_M);
    label(&mut out, font, &p.name, 350.0, 44.0, 34.0);
    label(&mut out, font, "trunk 40 cm, picture", 960.0, 44.0, 28.0);
    label(&mut out, font, "in the tree's colour", 1440.0, 44.0, 28.0);
    out
}

/// Every bark on a trunk beside the others, in the tree's colour.
pub fn trunks(barks: &[(&Plant, &Img)], font: &[u8]) -> RgbImage {
    let (px_per_m, step) = (650.0, 290);
    let mut out = RgbImage::new(step * barks.len() as u32, 1000);
    out.pixels_mut()
        .for_each(|q| q.0 = GREY.map(|v| (to_srgb(v) * 255.0) as u8));
    for (i, (p, img)) in barks.iter().enumerate() {
        let small = at_scale(p, img, px_per_m);
        let mid = f64::from(step) * (i as f64 + 0.5);
        let t = tint(p, img);
        trunk(&mut out, p, &small, t, 0.36, mid, 60..1000, px_per_m);
        label(&mut out, font, &p.name, mid as f32, 40.0, 22.0);
    }
    scale_bar(&mut out, font, 6, 975, px_per_m);
    out
}

/// A sheet on grey in a summer crown's colour, or its coverage at a
/// smaller size as a leaf edge shows it (half or more is drawn).
pub fn sheet(p: &Plant, img: &Img, font: &[u8]) -> RgbImage {
    let l: Levels = levels(Kind::Sheet, img, 1024);
    let mean = l.mean;
    let crown = if p.id.contains("spruce") {
        NEEDLE
    } else {
        LEAF
    };
    let mut out = RgbImage::new(1024 + 3 * 512, 1024);
    out.pixels_mut()
        .for_each(|q| q.0 = GREY.map(|v| (to_srgb(v) * 255.0) as u8));
    let texel = |level: usize, x: usize, y: usize| {
        let (c, n) = (&l.colour[level], &l.normal[level]);
        let (x, y) = (x as u32, y as u32);
        let rgb = std::array::from_fn(|i| c.at(x, y, i) / mean[i] * crown[i]);
        let normal = [0, 1, 2].map(|i| n.at(x, y, i));
        (lit(rgb, unit(normal)), c.at(x, y, 3))
    };
    for y in 0..1024 {
        for x in 0..1024 {
            let (c, a) = texel(0, x, y);
            let c = std::array::from_fn(|i| c[i] * a + GREY[i] * (1.0 - a));
            put(&mut out, x as u32, y as u32, c);
        }
    }
    // Levels 1 to 6, all as large as a cell pair, cut at one half.
    for level in 1..=6usize {
        let (col, row) = ((level - 1) % 3, (level - 1) / 3);
        for y in 0..512 {
            for x in 0..512 {
                let n = l.colour[level].width as usize;
                let (c, a) = texel(level, x * n / 512, y * n / 512);
                if a >= 0.5 {
                    let (ox, oy) = (1024 + col * 512 + x, row * 512 + y);
                    put(&mut out, ox as u32, oy as u32, c);
                }
            }
        }
        let (x, y) = ((1024 + col * 512 + 256) as f32, (row * 512 + 40) as f32);
        label(&mut out, font, &format!("{} px", 1024 >> level), x, y, 26.0);
    }
    label(&mut out, font, &p.name, 512.0, 40.0, 30.0);
    scale_bar(&mut out, font, 20, 1000, 1024.0 / f64::from(p.size_m));
    out
}

/// A pattern on a wall 6 m wide, and on round crowns seen from 60 and
/// 150 m at 1440p (enlarged three times).
pub fn pattern(p: &Plant, img: &Img, font: &[u8]) -> RgbImage {
    let crown = if p.id.contains("needle") {
        NEEDLE
    } else {
        LEAF
    };
    let l = levels(Kind::Pattern, img, 1024);
    let size = f64::from(p.size_m);
    let mut out = RgbImage::new(2000, 1000);
    out.pixels_mut()
        .for_each(|q| q.0 = GREY.map(|v| (to_srgb(v) * 255.0) as u8));
    let shade = |level: usize, u: f64, v: f64, turn: Option<[f32; 3]>| {
        let c = &l.colour[level];
        let n = f64::from(c.width);
        let (x, y) = (
            (u.rem_euclid(1.0) * n) as u32 % c.width,
            (v.rem_euclid(1.0) * n) as u32 % c.width,
        );
        let rgb = std::array::from_fn(|i| c.at(x, y, i) / l.mean[i] * crown[i]);
        let b = [0, 1, 2].map(|i| l.normal[level].at(x, y, i));
        let n = match turn {
            None => b,
            Some(g) => std::array::from_fn(|i| g[i] + [b[0], b[1], 0.0][i]),
        };
        lit(rgb, unit(n))
    };
    let level_for = |m_per_px: f64| {
        let texel = size / 1024.0;
        ((m_per_px / texel).max(1.0).log2().round() as usize).min(8)
    };
    for y in 0..1000 {
        for x in 0..1000 {
            let m = 0.006;
            let (u, v) = (f64::from(x) * m / size, f64::from(y) * m / size);
            put(&mut out, x, y, shade(level_for(m), u, v, None));
        }
    }
    // A crown 6 m wide: 0.65 mm a pixel and metre.
    for (k, away) in [60.0f64, 150.0].into_iter().enumerate() {
        let m = 0.000_65 * away;
        let r = 3.0 / m;
        let zoom = 3.0;
        let (cx, cy) = (1250.0 + 480.0 * k as f64, 500.0);
        for y in 0..1000u32 {
            for x in 1000..2000u32 {
                let (i, j) = (
                    ((f64::from(x) - cx) / zoom).floor(),
                    ((f64::from(y) - cy) / zoom).floor(),
                );
                let (a, b) = (i / r, j / r);
                let d = a * a + b * b;
                if d < 1.0 {
                    let g = [a as f32, -b as f32, (1.0 - d).sqrt() as f32];
                    let (u, v) = (i * m / size, j * m / size);
                    put(&mut out, x, y, shade(level_for(m), u, v, Some(g)));
                }
            }
        }
        let t = format!("crown at {away} m, x 3");
        label(&mut out, font, &t, cx as f32, 940.0, 26.0);
    }
    label(&mut out, font, &p.name, 500.0, 44.0, 32.0);
    scale_bar(&mut out, font, 24, 975, 1.0 / 0.006);
    out
}

/// Cracks per 10 cm across the grain and along it: how often a line over
/// the bark meets a dark dip narrower than about 5 cm.
pub fn cracks(p: &Plant, img: &Img) -> (f64, f64) {
    let size = f64::from(p.size_m);
    // 2 mm to a texel.
    let n = ((size / 0.002) as usize).min(img.w);
    let s = img.shrunk(n, n);
    let mm = size / n as f64;
    let light = |x: usize, y: usize| {
        let t = s.at(x % n, y % n);
        f64::from(0.2126 * t[0] + 0.7152 * t[1] + 0.0722 * t[2]) / f64::from(t[A])
    };
    let wide = ((0.05 / mm) as usize).max(3);
    let count = |line: &dyn Fn(usize) -> f64| {
        let v: Vec<f64> = (0..n).map(line).collect();
        // Against the mean around it.
        let d: Vec<f64> = (0..n)
            .map(|i| {
                let around: f64 = (0..wide).map(|k| v[(i + n + k - wide / 2) % n]).sum();
                v[i] * wide as f64 / around.max(1e-9) - 1.0
            })
            .collect();
        let sigma = (d.iter().map(|q| q * q).sum::<f64>() / n as f64).sqrt();
        // A crack begins below -0.8 sigma and ends above the mean.
        let (mut hits, mut inside) = (0u32, false);
        for q in &d {
            if !inside && *q < -0.8 * sigma {
                inside = true;
                hits += 1;
            } else if inside && *q > 0.0 {
                inside = false;
            }
        }
        f64::from(hits) / (size * 10.0)
    };
    let lines = 64;
    let mean = |f: &dyn Fn(usize) -> f64| (0..lines).map(f).sum::<f64>() / lines as f64;
    (
        mean(&|k| count(&|x| light(x, k * n / lines))),
        mean(&|k| count(&|y| light(k * n / lines, y))),
    )
}
