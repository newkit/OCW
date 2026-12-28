//! Bark tiles: photographed ones evened out, and two drawn ones (birch,
//! date palm) for which no free picture was found.

use super::canvas::{A, Img, Rng, Texel, fbm, hash, noise, smooth, step};
use crate::convert::{AO_STRENGTH, SourceMaps};

/// A photographed bark's settings ([`crate::plants::Recipe::Photo`]).
pub struct Photo<'a> {
    pub saturation: f32,
    pub flatten: f32,
    pub contrast: f32,
    pub heal: &'a [[f32; 6]],
    pub cap: Option<f32>,
}

pub fn photo(maps: &SourceMaps, how: &Photo) -> Result<Img, String> {
    let a = &maps.albedo;
    let (w, h) = (a.width, a.height);
    let same = |p: &crate::convert::Plane| (p.width, p.height) == (w, h);
    if !(same(&maps.normal) && same(&maps.roughness) && maps.ao.as_ref().is_none_or(same)) {
        return Err("the source's maps differ in size".into());
    }
    let mut img = Img::new(w as usize, h as usize);
    for y in 0..h {
        for x in 0..w {
            let ao = maps.ao.as_ref().map_or(1.0, |p| p.at(x, y, 0));
            let k = 1.0 - AO_STRENGTH * (1.0 - ao);
            let c = [0, 1, 2].map(|c| linear(a.at(x, y, c)) * k);
            let n = [0, 1, 2].map(|c| maps.normal.at(x, y, c) * 2.0 - 1.0);
            let rough = maps.roughness.at(x, y, 0);
            img.px[(y * w + x) as usize] = [c[0], c[1], c[2], 1.0, n[0], n[1], n[2], rough];
        }
    }
    for h in how.heal {
        heal(&mut img, h);
    }
    img = square(img)?;
    if how.flatten > 0.0 {
        flatten(&mut img, how.flatten);
    }
    if let Some(cap) = how.cap {
        cap_brightness(&mut img, cap);
    }
    recolour(&mut img, how.saturation, how.contrast);
    Ok(img)
}

/// A picture twice as wide as high (or as high as wide) as a square of
/// two copies, the second moved along by half its long side and blended
/// in softly: the marks do not stand over each other.
fn square(img: Img) -> Result<Img, String> {
    let (w, h) = (img.w, img.h);
    if w == h {
        return Ok(img);
    }
    let n = w.max(h);
    let wide = w > h;
    if w.min(h) * 2 != n {
        return Err(format!("a picture of {w} × {h}, no square or two of them"));
    }
    let half = n / 2;
    let mut out = Img::new(n, n);
    for y in 0..n {
        for x in 0..n {
            let (long, short) = if wide { (x, y) } else { (y, x) };
            let at = |moved: usize| {
                let long = (long + moved) % n;
                if wide {
                    img.at(long, short % half)
                } else {
                    img.at(short % half, long)
                }
            };
            // The second copy lies on the second half, soft at both ends.
            let d = (short as f64 + 0.5) / half as f64;
            let edge = |at: f64| step(-0.09, 0.09, d - at);
            let second = if d < 0.5 {
                1.0 - edge(0.0)
            } else if d < 1.5 {
                edge(1.0)
            } else {
                1.0 - edge(2.0)
            } as f32;
            let (a, b) = (at(0), at(half));
            out.px[y * n + x] = std::array::from_fn(|c| a[c] + (b[c] - a[c]) * second);
        }
    }
    Ok(out)
}

/// sRGB → linear, the same on every machine.
pub fn linear(c: f32) -> f32 {
    let c = f64::from(c);
    if c <= 0.04045 {
        (c / 12.92) as f32
    } else {
        ((c + 0.055) / 1.055).powf(2.4) as f32
    }
}

/// Covers a place with another part of the picture, softly at its edge.
fn heal(img: &mut Img, at: &[f32; 6]) {
    let from = img.clone();
    let (w, h) = (img.w as f64, img.h as f64);
    let [x, y, rw, rh, dx, dy] = at.map(f64::from);
    let (sx, sy) = ((dx * w).round() as i64, (dy * h).round() as i64);
    let (cx, cy) = ((x + rw / 2.0) * w, (y + rh / 2.0) * h);
    let (rx, ry) = (rw / 2.0 * w, rh / 2.0 * h);
    for j in (cy - ry) as i64..=(cy + ry) as i64 {
        for i in (cx - rx) as i64..=(cx + rx) as i64 {
            let (ex, ey) = ((i as f64 - cx) / rx, (j as f64 - cy) / ry);
            // A rounded box, its outer quarter soft and frayed.
            let d = (ex.powi(4) + ey.powi(4)).sqrt().sqrt();
            let fray = 0.12 * (noise(i as f64 / w, j as f64 / h, (48, 48), 5) - 0.5);
            let k = (1.0 - step(0.72, 0.98, d + fray)) as f32;
            let wrap = |v: i64, n: usize| v.rem_euclid(n as i64) as usize;
            let t = *from.at(wrap(i + sx, img.w), wrap(j + sy, img.h));
            let p = &mut img.px[wrap(j, from.h) * from.w + wrap(i, from.w)];
            for (a, b) in p.iter_mut().zip(t) {
                *a += (b - *a) * k;
            }
        }
    }
}

/// Takes the slow changes of colour across the picture away (`k` of
/// them): what is wider than about an eighth of it.
pub fn flatten(img: &mut Img, k: f32) {
    const N: usize = 32;
    let mut slow = img.shrunk(N, N).px;
    // Three rounds of a 1-2-1 blur, wrapping: the picture tiles.
    for _ in 0..3 {
        for (dx, dy) in [(1, 0), (0, 1)] {
            let was = slow.clone();
            let at = |x: usize, y: usize| was[(y % N) * N + x % N];
            for y in 0..N {
                for x in 0..N {
                    let (a, b) = (at(x + N - dx, y + N - dy), at(x + dx, y + dy));
                    let m = at(x, y);
                    slow[y * N + x] = std::array::from_fn(|c| (a[c] + 2.0 * m[c] + b[c]) / 4.0);
                }
            }
        }
    }
    let mean = mean(img);
    let (w, h) = (img.w, img.h);
    for y in 0..h {
        for x in 0..w {
            let u = (x as f32 + 0.5) / w as f32 * N as f32 - 0.5 + N as f32;
            let v = (y as f32 + 0.5) / h as f32 * N as f32 - 0.5 + N as f32;
            let (i, j) = (u as usize, v as usize);
            let (tx, ty) = (u.fract(), v.fract());
            let at = |i: usize, j: usize, c: usize| slow[(j % N) * N + i % N][c];
            let t = &mut img.px[y * w + x];
            for c in 0..3 {
                let top = at(i, j, c) * (1.0 - tx) + at(i + 1, j, c) * tx;
                let low = at(i, j + 1, c) * (1.0 - tx) + at(i + 1, j + 1, c) * tx;
                let s = (top * (1.0 - ty) + low * ty).max(1e-3);
                t[c] *= 1.0 + k * (mean[c] / s - 1.0);
            }
        }
    }
}

/// Brings every channel under `cap` times its mean, softly from three
/// quarters of it on.
fn cap_brightness(img: &mut Img, cap: f32) {
    let m = mean(img);
    let (knee, room) = (0.75 * cap, 0.25 * cap);
    for t in &mut img.px {
        for c in 0..3 {
            let over = t[c] / m[c].max(1e-4) - knee;
            if over > 0.0 {
                t[c] = m[c] * (knee + room * over / (over + room));
            }
        }
    }
}

fn luma(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// Mean colour.
pub fn mean(img: &Img) -> [f32; 3] {
    let mut s = [0.0f64; 3];
    for t in &img.px {
        (0..3).for_each(|c| s[c] += f64::from(t[c]));
    }
    s.map(|v| (v / img.px.len() as f64) as f32)
}

/// Pulls every texel's hue towards the mean's (`saturation` 0: only
/// light and dark are left) and spreads or narrows light and dark.
fn recolour(img: &mut Img, saturation: f32, contrast: f32) {
    let m = mean(img);
    let l = luma(m).max(1e-4);
    for t in &mut img.px {
        let c = [t[0], t[1], t[2]];
        let k = luma(c) / l;
        let k2 = (1.0 + (k - 1.0) * contrast).max(0.02);
        for i in 0..3 {
            let plain = m[i] * k;
            t[i] = ((plain + (c[i] - plain) * saturation) * k2 / k.max(1e-3)).clamp(0.0, 1.0);
        }
    }
}

/// Sets the normals from a height map (m) of a picture `size` m wide.
fn normals_of(img: &mut Img, height: &[f64], size: f64) {
    let (w, h) = (img.w, img.h);
    let px = size / w as f64;
    for y in 0..h {
        for x in 0..w {
            let at = |i: usize, j: usize| height[(j % h) * w + i % w];
            let dx = (at(x + 1, y) - at(x + w - 1, y)) / (2.0 * px);
            let up = (at(x, y + h - 1) - at(x, y + 1)) / (2.0 * px);
            let len = (dx * dx + up * up + 1.0).sqrt();
            let t = &mut img.px[y * w + x];
            t[4] = (-dx / len) as f32;
            t[5] = (-up / len) as f32;
            t[6] = (1.0 / len) as f32;
        }
    }
}

fn blend(c: &mut [f64; 3], to: [f64; 3], k: f64) {
    for i in 0..3 {
        c[i] += (to[i] - c[i]) * k;
    }
}

fn texel(c: [f64; 3], rough: f64) -> Texel {
    let mut t = [0.0; 8];
    (0..3).for_each(|i| t[i] = c[i].clamp(0.0, 1.0) as f32);
    t[A] = 1.0;
    t[7] = rough as f32;
    t
}

/// The shorter way from `b` to `a` on a picture that tiles.
fn near(a: f64, b: f64) -> f64 {
    let d = a - b;
    d - d.round()
}

/// Silver birch: white, papery, with fine cross streaks, lenticels,
/// peeling edges and the black moustaches over old branches.
pub fn birch(n: usize, size: f64, seed: u64) -> Img {
    let mut rng = Rng::new(seed);
    let m2 = size * size;
    // Lenticels: x, y, half length, half thickness (pictures), darkness.
    let lenticels: Vec<[f64; 5]> = (0..(620.0 * m2) as usize)
        .map(|_| {
            let long = rng.f().powi(2);
            [
                rng.f(),
                rng.f(),
                (0.002 + 0.017 * long) / size,
                (0.0006 + 0.0007 * rng.f()) / size,
                rng.range(0.15, 0.85),
            ]
        })
        .collect();
    // Peeling edges: x, y, half length, how far the sheet curls.
    let peels: Vec<[f64; 4]> = (0..(9.0 * m2) as usize)
        .map(|_| {
            [
                rng.f(),
                rng.f(),
                rng.range(0.05, 0.16) / size,
                rng.range(0.002, 0.006) / size,
            ]
        })
        .collect();
    // The black marks stand apart, round the trunk as well as up it: the
    // k-th of n is k / n up and k golden ratios round.
    let apart = |k: usize, n: usize, rng: &mut Rng| {
        let round = (k as f64 * 0.618_034 + 0.12 * rng.f()).fract();
        (round, (k as f64 + 0.6 * rng.f()) / n as f64)
    };
    // Branch scars: x, y, half width, thickness.
    let (scars, cracks) = ((2.8 * m2).round() as usize, (4.2 * m2).round() as usize);
    let marks = scars + cracks;
    let places: Vec<_> = (0..marks).map(|k| apart(k, marks, &mut rng)).collect();
    let (scar_places, crack_places): (Vec<_>, Vec<_>) = places
        .into_iter()
        .enumerate()
        .partition(|(k, _)| k * scars % marks < scars);
    let scars: Vec<[f64; 4]> = scar_places
        .into_iter()
        .map(|(_, (x, y))| {
            let big = rng.f().powi(2);
            [
                x,
                y,
                (0.022 + 0.070 * big) / size,
                (0.004 + 0.009 * big) / size,
            ]
        })
        .collect();
    // Rough dark cracks: x, y, half width, half height.
    let cracks: Vec<[f64; 4]> = crack_places
        .into_iter()
        .map(|(_, (x, y))| {
            let big = rng.f().powi(2);
            [
                x,
                y,
                (0.006 + 0.026 * big) / size,
                (0.008 + 0.055 * big * rng.range(0.5, 1.0)) / size,
            ]
        })
        .collect();
    let mut img = Img::new(n, n);
    let mut height = vec![0.0; n * n];
    for y in 0..n {
        let v = (y as f64 + 0.5) / n as f64;
        for x in 0..n {
            let u = (x as f64 + 0.5) / n as f64;
            let mut c = [0.60, 0.585, 0.545];
            let mut h = 0.0;
            let mut rough = 0.62;
            // Sheets of paper: rosy and grey patches wider than high.
            blend(
                &mut c,
                [0.55, 0.43, 0.34],
                0.55 * step(0.5, 0.75, fbm(u, v, (4, 9), seed)),
            );
            blend(
                &mut c,
                [0.36, 0.36, 0.34],
                0.65 * step(0.52, 0.8, fbm(u, v, (5, 7), seed + 9)),
            );
            // Fine cross streaks.
            let streak = noise(u, v, (10, 170), seed + 20) - 0.5;
            let fine = noise(u, v, (40, 420), seed + 21) - 0.5;
            let grain = noise(u, v, (300, 300), seed + 22) - 0.5;
            let k = 1.0 + 0.16 * streak + 0.12 * fine + 0.10 * grain;
            c = c.map(|q| q * k);
            h += 0.0002 * (streak + fine);
            for p in &peels {
                let (dx, dy) = (near(u, p[0]) / p[2], near(v, p[1]));
                if dx.abs() < 1.0 {
                    let edge = 0.010 / size * (noise(u, p[1], (14, 3), seed + 30) - 0.5);
                    let d = (dy - edge) / (p[3] * (1.0 - dx * dx).sqrt()).max(1e-6);
                    // The curl above, the darker layer it bares below.
                    if (-1.0..0.0).contains(&d) {
                        h += 0.0012 * (1.0 + d);
                        c = c.map(|q| q * 1.03);
                    } else if (0.0..1.6).contains(&d) {
                        let k = 1.0 - smooth(d / 1.6);
                        blend(&mut c, [0.30, 0.19, 0.12], 0.75 * k);
                    }
                }
            }
            for l in &lenticels {
                let (dx, dy) = (near(u, l[0]) / l[2], near(v, l[1]));
                if dx.abs() < 1.0 && dy.abs() < l[3] * 2.0 {
                    let wave = 0.0006 / size * (noise(u, l[1], (90, 7), seed + 31) - 0.5);
                    let d = (dy - wave).abs() / (l[3] * (1.0 - dx * dx).sqrt()).max(1e-6);
                    let k = 1.0 - step(0.6, 1.3, d);
                    blend(&mut c, [0.085, 0.062, 0.048], l[4] * k);
                    h += 0.0006 * k;
                    rough += 0.2 * k;
                }
            }
            // The black: 1 in the middle of a mark, 0 at its rim, then
            // frayed, most along the cross streaks.
            let mut mark = 0.0f64;
            for s in &scars {
                let (dx, dy) = (near(u, s[0]) / s[2], near(v, s[1]));
                if dx.abs() < 1.4 && dy.abs() < 0.10 / size {
                    // The moustache: from the middle down to both sides.
                    let arch = 0.42 * s[2] * dx.abs().powf(1.2);
                    let thick = s[3] * (1.5 - dx.abs()).max(0.1);
                    mark = mark.max(1.0 - (dy - arch).abs() / thick);
                    // The healed branch in the middle.
                    let (ex, ey) = (dx / 0.45, (dy - 0.5 * s[3]) / (1.9 * s[3]));
                    mark = mark.max(1.15 - (ex * ex + ey * ey).sqrt());
                }
            }
            for s in &cracks {
                let (dx, dy) = (near(u, s[0]) / s[2], near(v, s[1]) / s[3]);
                mark = mark.max(1.1 - (dx * dx + dy * dy).sqrt());
            }
            if mark > 0.0 {
                let coarse = fbm(u, v, (20, 34), seed + 40) - 0.5;
                let frayed = fbm(u, v, (45, 200), seed + 42) - 0.5;
                let dark = step(0.40, 0.62, mark + 1.5 * coarse + 1.3 * frayed);
                let r = fbm(u, v, (70, 110), seed + 41);
                blend(
                    &mut c,
                    [0.046, 0.040, 0.036].map(|q| q * (0.1 + 1.5 * r)),
                    0.95 * dark,
                );
                h += dark * (0.005 * r - 0.001);
                rough += 0.3 * dark;
            }
            img.px[y * n + x] = texel(c, rough.min(0.95));
            height[y * n + x] = h;
        }
    }
    normals_of(&mut img, &height, size);
    img
}

/// Canary Island date palm: rows of wide lozenges, each the scar of a cut
/// frond, with fibrous dark gaps between them.
pub fn date_palm(n: usize, size: f64, seed: u64) -> Img {
    // Lozenges round the tile, and rows of them (each row twice: the
    // second one between the first).
    let (cols, rows) = ((size / 0.24).round() as i64, (size / 0.12).round() as i64);
    let mut img = Img::new(n, n);
    let mut height = vec![0.0; n * n];
    for y in 0..n {
        let v = (y as f64 + 0.5) / n as f64;
        for x in 0..n {
            let u = (x as f64 + 0.5) / n as f64;
            let wu = u + 0.110 / size * (fbm(u, v, (6, 8), seed) - 0.5);
            let wv = v + 0.085 / size * (fbm(u, v, (6, 8), seed + 5) - 0.5);
            // The lozenge this point is in.
            let mut best = (f64::MAX, 0.0, 0.0, 0i64, 0i64);
            for k in 0..2 {
                let o = 0.5 * k as f64;
                let (a, b) = (wu * cols as f64 - o, wv * rows as f64 - o);
                let (i, j) = (a.round(), b.round());
                let (dx, dy) = ((a - i) * 2.0, (b - j) * 2.0);
                let d = dx.abs() + dy.abs();
                if d < best.0 {
                    best = (
                        d,
                        dx,
                        dy,
                        (i as i64).rem_euclid(cols),
                        (j as i64).rem_euclid(rows) * 2 + k,
                    );
                }
            }
            let (d, dx, dy, i, j) = best;
            let id = |s: u64| hash(i, j, seed + 100 + s);
            // The cut face: straw to grey, streaked, dotted with veins.
            let mut c = [0.215, 0.158, 0.105];
            blend(&mut c, [0.185, 0.165, 0.142], id(1));
            let shade = 0.80 + 0.36 * id(2);
            let grain = fbm(u, v, (110, 40), seed + 11) - 0.5;
            // The cut veins: a dot in every 7 mm, off its middle.
            let (du, dv) = (u * size / 0.007, v * size / 0.007);
            let dots = (size / 0.007).round() as i64;
            let (ci, cj) = (
                (du.floor() as i64).rem_euclid(dots),
                (dv.floor() as i64).rem_euclid(dots),
            );
            let ex = du.fract() - 0.3 - 0.4 * hash(ci, cj, seed + 20);
            let ey = dv.fract() - 0.3 - 0.4 * hash(ci, cj, seed + 21);
            let vein = 1.0 - step(0.10, 0.24, (ex * ex + ey * ey).sqrt());
            let blotch = fbm(u, v, (12, 16), seed + 13) - 0.5;
            let k = shade * (1.0 + 0.45 * grain + 0.7 * blotch);
            c = c.map(|q| q * k);
            blend(
                &mut c,
                [0.05, 0.036, 0.025],
                0.6 * vein * hash(ci, cj, seed + 22),
            );
            // It is weathered to a pale rim, then drops into the gap.
            let fibre = noise(u, v, (260, 34), seed + 14) - 0.5;
            let edge = d
                + 0.34 * (fbm(u, v, (22, 40), seed + 15) - 0.5)
                + 0.05 * fibre
                + 0.26 * (id(3) - 0.5);
            let rim = step(0.55, 0.78, edge) * (1.0 - step(0.80, 0.9, edge));
            blend(&mut c, [0.34, 0.285, 0.21], 0.40 * rim);
            let gap = step(0.80, 0.98, edge);
            let hair = 0.55 + 1.1 * (fibre + 0.5);
            blend(&mut c, [0.082, 0.052, 0.031].map(|q| q * hair), 0.94 * gap);
            // The stump leans out at its upper edge, dished in the middle.
            let face = 1.0 - smooth((edge - 0.6) / 0.4);
            let dish = 1.0 - (dx * dx + dy * dy).min(1.0);
            let h = face * (0.012 - 0.005 * dy) - 0.0035 * dish
                + 0.0016 * grain * face
                + 0.003 * fibre * gap
                + 0.003 * blotch;
            img.px[y * n + x] = texel(c, 0.9);
            height[y * n + x] = h;
        }
    }
    normals_of(&mut img, &height, size);
    img
}
