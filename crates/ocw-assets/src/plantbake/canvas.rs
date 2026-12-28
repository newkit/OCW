//! What the plant pictures are drawn on: an image with colour, coverage,
//! normal and roughness, sprites stamped onto it, and noise that tiles.
//!
//! Everything is computed in `f64` where a C library is asked, so that
//! machines agree ([`crate::stable`]).

/// Linear red, green, blue, coverage, normal x, y (up), z, roughness; all
/// but the coverage are multiplied by it.
pub type Texel = [f32; 8];

/// Coverage's place in a [`Texel`].
pub const A: usize = 3;

#[derive(Debug, Clone, PartialEq)]
pub struct Img {
    pub w: usize,
    pub h: usize,
    pub px: Vec<Texel>,
}

impl Img {
    pub fn new(w: usize, h: usize) -> Self {
        Self::filled(w, h, [0.0; 8])
    }

    pub fn filled(w: usize, h: usize, t: Texel) -> Self {
        Self {
            w,
            h,
            px: vec![t; w * h],
        }
    }

    pub fn at(&self, x: usize, y: usize) -> &Texel {
        &self.px[y * self.w + x]
    }

    /// Shrunk to `w × h`: each texel the mean of what it covers.
    pub fn shrunk(&self, w: usize, h: usize) -> Self {
        assert!(w <= self.w && h <= self.h, "only shrinks");
        if (w, h) == (self.w, self.h) {
            return self.clone();
        }
        // The source texels of each target texel with their shares.
        let spans = |from: usize, to: usize| -> Vec<Vec<(usize, f32)>> {
            let k = from as f64 / to as f64;
            (0..to)
                .map(|i| {
                    let (a, b) = (i as f64 * k, (i + 1) as f64 * k);
                    (a.floor() as usize..(b.ceil() as usize).min(from))
                        .map(|j| {
                            let part = b.min(j as f64 + 1.0) - a.max(j as f64);
                            (j, (part / k) as f32)
                        })
                        .filter(|s| s.1 > 1e-6)
                        .collect()
                })
                .collect()
        };
        let mix = |out: &mut Texel, t: &Texel, k: f32| {
            for (o, v) in out.iter_mut().zip(t) {
                *o += v * k;
            }
        };
        let (cols, rows) = (spans(self.w, w), spans(self.h, h));
        let mut mid = Img::new(w, self.h);
        for y in 0..self.h {
            for (x, span) in cols.iter().enumerate() {
                for (j, k) in span {
                    mix(&mut mid.px[y * w + x], self.at(*j, y), *k);
                }
            }
        }
        let mut out = Img::new(w, h);
        for (y, span) in rows.iter().enumerate() {
            for (j, k) in span {
                for x in 0..w {
                    mix(&mut out.px[y * w + x], mid.at(x, *j), *k);
                }
            }
        }
        out
    }

    /// The part at `x, y`, `w × h`.
    pub fn cut(&self, x: usize, y: usize, w: usize, h: usize) -> Self {
        let mut out = Img::new(w, h);
        for j in 0..h {
            out.px[j * w..(j + 1) * w]
                .copy_from_slice(&self.px[(y + j) * self.w + x..(y + j) * self.w + x + w]);
        }
        out
    }

    /// Bilinear at texel coordinates (a texel's middle at .5), empty
    /// outside.
    fn sample(&self, x: f64, y: f64) -> Texel {
        let (fx, fy) = (x - 0.5, y - 0.5);
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = ((fx - x0) as f32, (fy - y0) as f32);
        let mut out = [0.0; 8];
        for (dx, dy, k) in [
            (0, 0, (1.0 - tx) * (1.0 - ty)),
            (1, 0, tx * (1.0 - ty)),
            (0, 1, (1.0 - tx) * ty),
            (1, 1, tx * ty),
        ] {
            let (i, j) = (x0 as i64 + dx, y0 as i64 + dy);
            if i >= 0 && j >= 0 && i < self.w as i64 && j < self.h as i64 {
                for (o, v) in out.iter_mut().zip(self.at(i as usize, j as usize)) {
                    *o += v * k;
                }
            }
        }
        out
    }

    /// Lays `t` over the texel at `x, y`.
    fn over(&mut self, x: usize, y: usize, t: &Texel) {
        let below = &mut self.px[y * self.w + x];
        for (b, v) in below.iter_mut().zip(t) {
            *b = v + *b * (1.0 - t[A]);
        }
    }

    /// `x, y` on the image: wrapped if it tiles, else `None` outside.
    fn place(&self, x: i64, y: i64, tiles: bool) -> Option<(usize, usize)> {
        let (w, h) = (self.w as i64, self.h as i64);
        if tiles {
            Some((x.rem_euclid(w) as usize, y.rem_euclid(h) as usize))
        } else {
            (x >= 0 && y >= 0 && x < w && y < h).then_some((x as usize, y as usize))
        }
    }

    /// Lays a sprite over the image, its foot at `s.x, s.y`.
    pub fn stamp(&mut self, sprite: &Sprite, s: &Stamp) {
        let (sin, cos) = s.turn.sin_cos();
        // The level of the sprite that is drawn about texel for texel.
        let mut level = 0;
        let mut k = s.scale;
        while k < 0.6 && level + 1 < sprite.levels.len() {
            k *= 2.0;
            level += 1;
        }
        let img = &sprite.levels[level];
        let size = (1u64 << level) as f64;
        let foot = (sprite.foot.0 / size, sprite.foot.1 / size);
        let narrow = k * s.narrow;
        let reach = 2.0 + s.drop.abs().max(1.0) * 2.0;
        // Its corners on the image.
        let corners = [
            (0.0, 0.0),
            (img.w as f64, 0.0),
            (0.0, img.h as f64),
            (img.w as f64, img.h as f64),
        ]
        .map(|(x, y)| {
            let (dx, dy) = ((x - foot.0) * narrow, (y - foot.1) * k);
            (s.x + dx * cos - dy * sin, s.y + dx * sin + dy * cos)
        });
        let min = |f: &dyn Fn(&(f64, f64)) -> f64| corners.iter().map(f).fold(f64::MAX, f64::min);
        let max = |f: &dyn Fn(&(f64, f64)) -> f64| corners.iter().map(f).fold(f64::MIN, f64::max);
        let (x0, x1) = (min(&|c| c.0) - reach, max(&|c| c.0) + reach);
        let (y0, y1) = (min(&|c| c.1) - reach, max(&|c| c.1) + reach);
        // Where a point of the image lies on the sprite.
        let back = |x: f64, y: f64| {
            let (dx, dy) = (x - s.x, y - s.y);
            (
                (dx * cos + dy * sin) / narrow + foot.0,
                (-dx * sin + dy * cos) / k + foot.1,
            )
        };
        let soft = &sprite.levels[(level + 2).min(sprite.levels.len() - 1)];
        let soft_size = (img.w as f64 / soft.w as f64, img.h as f64 / soft.h as f64);
        for y in y0.floor() as i64..=y1.ceil() as i64 {
            for x in x0.floor() as i64..=x1.ceil() as i64 {
                let Some((px, py)) = self.place(x, y, s.tiles) else {
                    continue;
                };
                let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
                if s.shadow > 0.0 {
                    // The light comes from above: the shade falls below.
                    let (u, v) = back(cx, cy - s.drop);
                    let a = soft.sample(u / soft_size.0, v / soft_size.1)[A] * s.shadow;
                    if a > 0.0 {
                        let t = &mut self.px[py * self.w + px];
                        (0..3).for_each(|c| t[c] *= 1.0 - a);
                    }
                }
                let (u, v) = back(cx, cy);
                let mut t = img.sample(u, v);
                if t[A] <= 0.0 {
                    continue;
                }
                let mirror = if s.narrow < 0.0 { -1.0 } else { 1.0 };
                let (nx, ny) = (f64::from(t[4]) * mirror, f64::from(t[5]));
                t[4] = (nx * cos + ny * sin) as f32;
                t[5] = (-nx * sin + ny * cos) as f32;
                // A leaf seen narrower is turned about its length.
                let lean = f64::from(t[6]) * (1.0 - s.narrow * s.narrow).max(0.0).sqrt() * s.lean;
                t[4] += (lean * cos) as f32;
                t[5] -= (lean * sin) as f32;
                (0..3).for_each(|c| t[c] = (t[c] * s.tint[c]).min(t[A]));
                self.over(px, py, &t);
            }
        }
    }

    /// Draws a piece of wood from `a` to `b` (radius at each end), round
    /// in its normals.
    pub fn wood(&mut self, a: (f64, f64), b: (f64, f64), r: (f64, f64), rgb: [f32; 3]) {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len2 = (dx * dx + dy * dy).max(1e-9);
        let len = len2.sqrt();
        let m = r.0.max(r.1) + 1.5;
        for y in (a.1.min(b.1) - m).floor() as i64..=(a.1.max(b.1) + m).ceil() as i64 {
            for x in (a.0.min(b.0) - m).floor() as i64..=(a.0.max(b.0) + m).ceil() as i64 {
                let Some((px, py)) = self.place(x, y, false) else {
                    continue;
                };
                let (cx, cy) = (x as f64 + 0.5 - a.0, y as f64 + 0.5 - a.1);
                let t = ((cx * dx + cy * dy) / len2).clamp(0.0, 1.0);
                let side = (cx * dy - cy * dx) / len;
                let (ex, ey) = (cx - dx * t, cy - dy * t);
                let d = (ex * ex + ey * ey).sqrt();
                let rr = r.0 + (r.1 - r.0) * t;
                let cover = (rr + 0.5 - d).clamp(0.0, 1.0) as f32;
                if cover <= 0.0 {
                    continue;
                }
                let q = (side / rr.max(0.5)).clamp(-0.95, 0.95);
                let nz = (1.0 - q * q).sqrt();
                // The side's direction on the image, y up.
                let (nx, ny) = (q * dy / len, q * dx / len);
                let c = rgb.map(|v| v * (0.55 + 0.45 * nz as f32) * cover);
                let t = [
                    c[0],
                    c[1],
                    c[2],
                    cover,
                    nx as f32 * cover,
                    ny as f32 * cover,
                    nz as f32 * cover,
                    0.9 * cover,
                ];
                self.over(px, py, &t);
            }
        }
    }
}

/// Something to stamp, with its smaller sizes and the point it hangs on.
pub struct Sprite {
    levels: Vec<Img>,
    foot: (f64, f64),
    /// Texels of the full size from the foot to the top.
    pub height: f64,
}

impl Sprite {
    pub fn new(img: Img, foot: (f64, f64)) -> Self {
        let mut levels = vec![img];
        while let Some(l) = levels.last()
            && l.w >= 4
            && l.h >= 4
            && levels.len() < 6
        {
            // Even sizes: the levels stay aligned.
            let (w, h) = (l.w.div_ceil(2), l.h.div_ceil(2));
            let mut even = Img::new(w * 2, h * 2);
            for y in 0..l.h {
                even.px[y * w * 2..y * w * 2 + l.w].copy_from_slice(&l.px[y * l.w..(y + 1) * l.w]);
            }
            levels.push(even.shrunk(w, h));
        }
        Self {
            levels,
            foot,
            height: foot.1,
        }
    }
}

/// How a sprite is stamped.
#[derive(Debug, Clone, Copy)]
pub struct Stamp {
    pub x: f64,
    pub y: f64,
    /// Clockwise from upright (radians).
    pub turn: f64,
    pub scale: f64,
    /// Width against the sprite's own (a leaf seen from the side);
    /// negative: mirrored.
    pub narrow: f64,
    /// Which way a narrow leaf leans (−1 … 1).
    pub lean: f64,
    pub tint: [f32; 3],
    /// How dark its shade on what lies below (0 … 1), and how far down.
    pub shadow: f32,
    pub drop: f64,
    /// The image tiles.
    pub tiles: bool,
}

/// Random numbers from a seed (SplitMix64).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        mix(self.0)
    }

    /// 0 … 1.
    pub fn f(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn range(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.f()
    }

    pub fn pick(&mut self, n: usize) -> usize {
        ((self.f() * n as f64) as usize).min(n - 1)
    }
}

fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// A random number 0 … 1 of a lattice point.
pub fn hash(x: i64, y: i64, seed: u64) -> f64 {
    let z = (x as u64)
        .wrapping_mul(0x9e37_79b9_7f4a_7c15)
        .wrapping_add((y as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f))
        .wrapping_add(seed.wrapping_mul(0x1656_67b1_9e37_79f9));
    (mix(z) >> 11) as f64 / (1u64 << 53) as f64
}

pub fn smooth(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 0 below `a`, 1 above `b`, smooth between.
pub fn step(a: f64, b: f64, v: f64) -> f64 {
    smooth((v - a) / (b - a))
}

/// Noise 0 … 1 with `cells` cells to the picture; `u, v` in pictures. It
/// tiles.
pub fn noise(u: f64, v: f64, cells: (i64, i64), seed: u64) -> f64 {
    let (x, y) = (u * cells.0 as f64, v * cells.1 as f64);
    let (x0, y0) = (x.floor(), y.floor());
    let (tx, ty) = (smooth(x - x0), smooth(y - y0));
    let h = |dx: i64, dy: i64| {
        hash(
            (x0 as i64 + dx).rem_euclid(cells.0),
            (y0 as i64 + dy).rem_euclid(cells.1),
            seed,
        )
    };
    let top = h(0, 0) * (1.0 - tx) + h(1, 0) * tx;
    let bottom = h(0, 1) * (1.0 - tx) + h(1, 1) * tx;
    top * (1.0 - ty) + bottom * ty
}

/// Four octaves of [`noise`], 0 … 1.
pub fn fbm(u: f64, v: f64, cells: (i64, i64), seed: u64) -> f64 {
    let (mut sum, mut k, mut all, mut c) = (0.0, 1.0, 0.0, cells);
    for o in 0..4 {
        sum += k * noise(u, v, c, seed.wrapping_add(o));
        all += k;
        k *= 0.5;
        c = (c.0 * 2, c.1 * 2);
    }
    sum / all
}
