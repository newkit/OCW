//! Leaf and needle sheets: sprays put together from photographed twigs
//! and leaves, and the closed crown patterns made of many sprays.

use super::canvas::{A, Img, Rng, Sprite, Stamp, Texel, fbm, hash};
use crate::plants::SHEET_CELLS;

/// Texels of a sheet as it is put together (shrunk afterwards).
pub const SHEET_PX: usize = 2048;
/// Free share of a cell at its edge: the smaller sizes do not mix cells.
const MARGIN: f64 = 0.02;
/// Mean of the neutral pictures (linear): room for the bright leaves
/// above it, and fine enough steps below.
pub const NEUTRAL: f32 = crate::plants::PATTERN_LIGHT;
/// How much of the leaves' own colour differences stays in the neutral
/// picture: a brown twig is to stay darker, not to turn purple on an
/// autumn crown.
const NEUTRAL_SATURATION: f32 = 0.45;

/// The upright twigs on the fir picture: x, y, width, height and where
/// the stem starts, of 2048.
const TWIGS: [([usize; 4], f64); 7] = [
    ([1328, 76, 596, 684], 326.0),  // three shoots, wide
    ([380, 88, 504, 556], 368.0),   // three shoots, small
    ([620, 812, 704, 780], 368.0),  // a branchlet
    ([1292, 916, 672, 788], 494.0), // four shoots
    ([1096, 192, 116, 280], 46.0),  // one shoot
    ([1000, 524, 296, 300], 106.0), // a fork
    ([784, 584, 160, 204], 43.0),   // a small fork
];
/// Texels per metre of that picture at 2048 (spruce needles of 18 mm).
const TWIG_PX_PER_M: f64 = 4000.0;

pub struct Sprites {
    pub all: Vec<Sprite>,
    /// Their texels per metre.
    pub px_per_m: f64,
}

pub fn spruce_twigs(img: &Img) -> Result<Sprites, String> {
    if (img.w, img.h) != (2048, 2048) {
        return Err(format!("the twigs are {} × {}, not 2048²", img.w, img.h));
    }
    Ok(Sprites {
        all: TWIGS
            .iter()
            .map(|([x, y, w, h], foot)| {
                let mut twig = img.cut(*x, *y, *w, *h);
                largest_part(&mut twig);
                Sprite::new(twig, (*foot, *h as f64 - 8.0))
            })
            .collect(),
        px_per_m: TWIG_PX_PER_M,
    })
}

/// Leaves only the largest connected piece: a neighbour's needles reach
/// into the box of a twig.
fn largest_part(img: &mut Img) {
    let (w, h) = (img.w, img.h);
    let mut part = vec![0u32; w * h];
    let (mut best, mut parts) = ((0usize, 0u32), 0u32);
    for start in 0..w * h {
        if part[start] != 0 || img.px[start][A] < 0.08 {
            continue;
        }
        parts += 1;
        part[start] = parts;
        let (mut open, mut size) = (vec![start], 0);
        while let Some(i) = open.pop() {
            size += 1;
            let (x, y) = (i % w, i / w);
            for ny in y.saturating_sub(1)..(y + 2).min(h) {
                for nx in x.saturating_sub(1)..(x + 2).min(w) {
                    let j = ny * w + nx;
                    if part[j] == 0 && img.px[j][A] >= 0.08 {
                        part[j] = parts;
                        open.push(j);
                    }
                }
            }
        }
        best = best.max((size, parts));
    }
    for (t, p) in img.px.iter_mut().zip(&part) {
        if *p != best.1 {
            *t = [0.0; 8];
        }
    }
}

/// The leaves of a 3 × 3 leaf set `size_m` wide; the last row is eaten.
pub fn leaves(img: &Img, size_m: f64) -> Sprites {
    let c = img.w / 3;
    let all = (0..9)
        .map(|k| {
            let cell = img.cut((k % 3) * c, (k / 3) * c, c, c);
            // The box round the leaf, its stalk at the foot.
            let hit = |x: usize, y: usize| cell.at(x, y)[A] > 0.5;
            let rows: Vec<usize> = (0..c).filter(|y| (0..c).any(|x| hit(x, *y))).collect();
            let cols: Vec<usize> = (0..c).filter(|x| (0..c).any(|y| hit(*x, y))).collect();
            let (y0, y1) = (rows[0].saturating_sub(2), (rows[rows.len() - 1] + 3).min(c));
            let (x0, x1) = (cols[0].saturating_sub(2), (cols[cols.len() - 1] + 3).min(c));
            let leaf = cell.cut(x0, y0, x1 - x0, y1 - y0);
            let low = leaf.h - 6;
            let stalk: Vec<usize> = (0..leaf.w).filter(|x| leaf.at(*x, low)[A] > 0.3).collect();
            let foot = if stalk.is_empty() {
                leaf.w as f64 / 2.0
            } else {
                stalk.iter().sum::<usize>() as f64 / stalk.len() as f64
            };
            let h = leaf.h as f64;
            Sprite::new(leaf, (foot, h - 2.0))
        })
        .collect();
    Sprites {
        all,
        px_per_m: img.w as f64 / size_m,
    }
}

/// A cell of the sheet being drawn: metres from the spray's foot, y up.
struct Cell<'a> {
    img: &'a mut Img,
    px_per_m: f64,
}

impl Cell<'_> {
    fn px(&self, p: (f64, f64)) -> (f64, f64) {
        (
            self.img.w as f64 / 2.0 + p.0 * self.px_per_m,
            self.img.h as f64 * (1.0 - MARGIN) - p.1 * self.px_per_m,
        )
    }

    fn wood(&mut self, a: (f64, f64), b: (f64, f64), r_m: (f64, f64), rgb: [f32; 3]) {
        let (a, b) = (self.px(a), self.px(b));
        let r = (r_m.0 * self.px_per_m, r_m.1 * self.px_per_m);
        self.img.wood(a, b, r, rgb);
    }

    /// A sprite `len_m` long at `p`, turned clockwise from upright.
    fn put(&mut self, s: &Sprite, p: (f64, f64), turn: f64, len_m: f64, look: Look) {
        let (x, y) = self.px(p);
        self.img.stamp(
            s,
            &Stamp {
                x,
                y,
                turn,
                scale: len_m * self.px_per_m / s.height,
                narrow: look.narrow,
                lean: look.lean,
                tint: look.tint,
                shadow: look.shadow,
                drop: 0.006 * self.px_per_m,
                tiles: false,
            },
        );
    }
}

#[derive(Clone, Copy)]
struct Look {
    narrow: f64,
    lean: f64,
    tint: [f32; 3],
    shadow: f32,
}

/// Where one is after `len` from `p` in direction `turn`.
fn walk(p: (f64, f64), turn: f64, len: f64) -> (f64, f64) {
    (p.0 + len * turn.sin(), p.1 + len * turn.cos())
}

/// Puts the four sprays of a sheet `size_m` wide together.
fn sheet(size_m: f64, mut draw: impl FnMut(&mut Cell, usize)) -> Img {
    let n = SHEET_CELLS as usize;
    let c = SHEET_PX / n;
    let mut out = Img::new(SHEET_PX, SHEET_PX);
    for k in 0..n * n {
        let mut img = Img::new(c, c);
        draw(
            &mut Cell {
                img: &mut img,
                px_per_m: SHEET_PX as f64 / size_m,
            },
            k,
        );
        // Nothing in the margin, softly.
        let m = MARGIN * c as f64;
        let (x0, y0) = (k % n * c, k / n * c);
        for y in 0..c {
            for x in 0..c {
                let d = x.min(y).min(c - 1 - x).min(c - 1 - y) as f64;
                let keep = ((d - m * 0.5) / (m * 0.5)).clamp(0.0, 1.0) as f32;
                let t: Texel = img.at(x, y).map(|v| v * keep);
                out.px[(y0 + y) * SHEET_PX + x0 + x] = t;
            }
        }
    }
    neutral(&mut out);
    out
}

/// Makes the picture's mean a neutral grey ([`NEUTRAL`]): a crown's colour
/// comes from its species and the season, the picture gives the detail.
fn neutral(img: &mut Img) {
    let mut sum = [0.0f64; 4];
    for t in &img.px {
        (0..4).for_each(|c| sum[c] += f64::from(t[c]));
    }
    let k: [f32; 3] =
        std::array::from_fn(|c| (f64::from(NEUTRAL) * sum[A] / sum[c].max(1e-9)) as f32);
    for t in &mut img.px {
        let c: [f32; 3] = std::array::from_fn(|i| t[i] * k[i]);
        let l = (c[0] + c[1] + c[2]) / 3.0;
        (0..3).for_each(|i| t[i] = (l + (c[i] - l) * NEUTRAL_SATURATION).clamp(0.0, t[A]));
    }
}

/// Bark of the thin twigs in the sprays (linear).
const TWIG: [f32; 3] = [0.085, 0.055, 0.032];

/// Flat spruce branches: shoots to both sides of a stem, dense with
/// needles, the outer ones brighter.
pub fn spruce(twigs: &Sprites, size_m: f64, seed: u64) -> Img {
    // Length and half width (m) of the four, and how dense they are.
    const FORMS: [(f64, f64, f64); 4] = [
        (0.74, 0.30, 1.0),
        (0.68, 0.36, 1.0),
        (0.75, 0.20, 1.0),
        (0.72, 0.31, 0.72),
    ];
    let len_of = |k: usize| twigs.all[k].height / twigs.px_per_m;
    sheet(size_m, |cell, k| {
        let (long, half, dense) = FORMS[k];
        let mut rng = Rng::new(seed + k as u64);
        let bend = rng.range(-0.10, 0.10);
        // The stem, in steps of 1 cm.
        let mut stem = vec![((0.0, 0.0), 0.0)];
        while stem.len() < (long * 100.0) as usize - 10 {
            let (p, _) = stem[stem.len() - 1];
            let t = stem.len() as f64 / (long * 100.0);
            let turn = bend * (2.0 * t - 1.0);
            stem.push((walk(p, turn, 0.01), turn));
        }
        for w in stem.windows(2) {
            let r = 0.0035 * (1.0 - 0.7 * w[0].0.1 / long);
            cell.wood(w[0].0, w[1].0, (r, r), TWIG);
        }
        let look = |rng: &mut Rng, light: f64| {
            let mirror = if rng.f() < 0.5 { -1.0 } else { 1.0 };
            let l = light * rng.range(0.88, 1.12);
            let h = rng.range(-0.05, 0.05);
            Look {
                narrow: mirror * rng.range(0.8, 1.0),
                lean: 0.0,
                tint: [l * (1.0 + h), l, l * (1.0 - h)].map(|v| v as f32),
                shadow: 0.28,
            }
        };
        let step = 0.030 / dense;
        let count = ((long - 0.13) / step) as usize;
        for i in 0..count {
            let y = 0.03 + i as f64 * step + rng.range(-0.008, 0.008);
            let t = y / long;
            let (p, turn) = stem[((y * 100.0) as usize).min(stem.len() - 1)];
            let side = if i % 2 == 0 { 1.0 } else { -1.0 };
            let reach = half * (1.0 - t).powf(0.7) * (0.6 + 0.4 * (t / 0.2).min(1.0));
            let len = (reach * rng.range(0.82, 1.15)).max(0.07);
            let mut dir = turn + side * (1.12 - 0.35 * t + rng.range(-0.10, 0.10));
            // The shoot: side shoots along it, a tuft at its end.
            let tip = [0, 1, 3, 0][rng.pick(4)];
            let tuft = len_of(tip) * rng.range(0.72, 0.95);
            let mut q = p;
            let mut gone = 0.0;
            let mut n = 0;
            while gone < len - tuft * 0.8 {
                let light = 0.74 + 0.26 * (gone / half).min(1.0) + 0.10 * t;
                let next = walk(q, dir, 0.026);
                cell.wood(q, next, (0.0016, 0.0014), TWIG);
                for lean in [-0.22, 0.22] {
                    let along = look(&mut rng, light);
                    cell.put(&twigs.all[4], q, dir + lean, 0.062, along);
                }
                if n > 0 {
                    let s = if n % 2 == 0 { 1.0 } else { -1.0 };
                    let kind = [5, 0, 4, 1][rng.pick(4)];
                    let long = (len_of(kind) * rng.range(0.8, 1.1)).min(0.105);
                    let out = look(&mut rng, light);
                    let turn = dir + s * rng.range(0.65, 0.95);
                    cell.put(&twigs.all[kind], q, turn, long, out);
                }
                q = next;
                gone += 0.026;
                n += 1;
                // It bends forward.
                dir -= side * 0.035;
            }
            let end = look(&mut rng, 1.0 + 0.1 * t);
            cell.put(&twigs.all[tip], q, dir, tuft, end);
        }
        // Needles along the stem, and its top.
        for i in 0..((long - 0.16) / 0.035) as usize {
            let (p, turn) = stem[((i as f64 * 3.5) as usize).min(stem.len() - 1)];
            for lean in [-0.3, 0.3] {
                let l = look(&mut rng, 0.9);
                let turn = turn + lean + rng.range(-0.1, 0.1);
                cell.put(&twigs.all[4], p, turn, 0.066, l);
            }
        }
        let (p, turn) = stem[((long - 0.17) * 100.0) as usize];
        let l = look(&mut rng, 1.1);
        cell.put(&twigs.all[2], p, turn, 0.165, l);
    })
}

/// Flat beech branches: a zigzag stem, side twigs, leaves to both sides.
pub fn beech(leaves: &Sprites, size_m: f64, seed: u64) -> Img {
    // Length, side twigs' length (m), leaves per metre against the first.
    const FORMS: [(f64, f64, f64); 4] = [
        (0.56, 0.27, 1.0),
        (0.52, 0.31, 1.1),
        (0.57, 0.19, 1.0),
        (0.55, 0.26, 0.8),
    ];
    sheet(size_m, |cell, k| {
        let (long, side_len, dense) = FORMS[k];
        let mut rng = Rng::new(seed + k as u64);
        let node = 0.036 / dense;
        // Leaves are laid down after all wood: the twigs run below them.
        let mut laid: Vec<((f64, f64), f64, f64, f64)> = Vec::new();
        let twig = |cell: &mut Cell,
                    rng: &mut Rng,
                    from: (f64, f64),
                    turn: f64,
                    len: f64,
                    r: f64|
         -> Vec<((f64, f64), f64)> {
            let steps = (len / node).round().max(1.0) as usize;
            let (mut p, mut nodes) = (from, Vec::new());
            for i in 0..steps {
                let zig = if i % 2 == 0 { 0.13 } else { -0.13 };
                let q = walk(p, turn + zig + rng.range(-0.05, 0.05), node);
                let k = 1.0 - 0.65 * i as f64 / steps as f64;
                cell.wood(p, q, (r * k, r * k * 0.95), TWIG);
                p = q;
                nodes.push((p, turn));
            }
            nodes
        };
        let stem = twig(cell, &mut rng, (0.0, 0.0), 0.0, long - 0.075, 0.0028);
        let mut leafy = |rng: &mut Rng, nodes: &[((f64, f64), f64)], first: usize, light: f64| {
            for (i, (p, turn)) in nodes.iter().enumerate().skip(first) {
                let s = if i % 2 == 0 { 1.0 } else { -1.0 };
                let last = i + 1 == nodes.len();
                let out = if last { 0.0 } else { s * rng.range(0.75, 1.15) };
                let grow = 0.82 + 0.25 * (i as f64 / nodes.len() as f64);
                laid.push((*p, turn + out, rng.range(0.070, 0.095) * grow, light));
            }
        };
        for (i, (p, _)) in stem.iter().enumerate().skip(1) {
            let t = p.1 / long;
            let len = side_len * (1.0 - t).max(0.0).powf(0.6) * rng.range(0.8, 1.1);
            if i % 2 == 1 && len > 0.07 {
                let s = if i % 4 == 1 { 1.0 } else { -1.0 };
                let turn = s * (0.92 - 0.25 * t + rng.range(-0.08, 0.08));
                let nodes = twig(cell, &mut rng, *p, turn, len, 0.0014);
                leafy(&mut rng, &nodes, 0, 0.8 + 0.25 * t);
            }
        }
        leafy(&mut rng, &stem, 2, 1.0);
        for (p, turn, len, light) in laid {
            let kind = if rng.f() < 0.07 {
                6 + rng.pick(3)
            } else {
                rng.pick(6)
            };
            let l = light * rng.range(0.80, 1.15);
            let h = rng.range(-0.10, 0.10);
            let mirror = if rng.f() < 0.5 { -1.0 } else { 1.0 };
            let look = Look {
                narrow: mirror * rng.range(0.62, 1.0),
                lean: if rng.f() < 0.5 { -0.8 } else { 0.8 },
                tint: [l * (1.0 + h), l, l * (1.0 - 0.5 * h)].map(|v| v as f32),
                shadow: 0.40,
            };
            cell.put(&leaves.all[kind], p, turn, len, look);
        }
    })
}

/// A closed crown's surface, `size_m` wide: sprays of a sheet (`from_m`
/// wide) hanging over each other, the deep ones dark.
pub fn crown(sprays: &Img, from_m: f64, size_m: f64, turn_deg: f64, seed: u64) -> Img {
    let n = SHEET_CELLS as usize;
    let c = sprays.w / n;
    let all: Vec<Sprite> = (0..n * n)
        .map(|k| {
            let cell = sprays.cut(k % n * c, k / n * c, c, c);
            Sprite::new(cell, (c as f64 / 2.0, c as f64 * (1.0 - MARGIN)))
        })
        .collect();
    let deep = NEUTRAL * 0.16;
    let mut out = Img::filled(
        SHEET_PX,
        SHEET_PX,
        [deep, deep, deep, 1.0, 0.0, 0.0, 1.0, 0.9],
    );
    let px = SHEET_PX as f64;
    let scale = from_m / size_m;
    let mut rng = Rng::new(seed);
    // How often each layer covers the tile, and how light it is.
    for (cover, light) in [(5.0, 0.42), (3.0, 0.60), (2.0, 0.80), (1.2, 0.98)] {
        let area = (from_m / f64::from(SHEET_CELLS) / size_m).powi(2);
        // Spread evenly: one spray to each cell of a grid, shifted.
        let side = (cover / area).sqrt().round().max(1.0) as usize;
        let mut spots: Vec<(usize, usize)> =
            (0..side * side).map(|i| (i % side, i / side)).collect();
        for i in (1..spots.len()).rev() {
            spots.swap(i, rng.pick(i + 1));
        }
        for (i, j) in spots {
            let at = |v: usize, r: f64| (v as f64 + 0.5 + r) / side as f64 * px;
            let l = light * rng.range(0.92, 1.08);
            let h = rng.range(-0.04, 0.04);
            let (x, y) = (at(i, rng.range(-0.45, 0.45)), at(j, rng.range(-0.45, 0.45)));
            let turn = std::f64::consts::PI + rng.range(-1.0, 1.0) * turn_deg.to_radians();
            // The foot above, the spray's middle on the spot.
            let up = 0.45 * c as f64 * scale;
            out.stamp(
                &all[rng.pick(all.len())],
                &Stamp {
                    x: x - turn.sin() * up,
                    y: y + turn.cos() * up,
                    turn,
                    scale: scale * rng.range(0.85, 1.15),
                    narrow: if rng.f() < 0.5 { -1.0 } else { 1.0 },
                    lean: 0.0,
                    tint: [l * (1.0 + h), l, l * (1.0 - h)].map(|v| v as f32),
                    shadow: 0.55,
                    drop: 0.022 / size_m * px,
                    tiles: true,
                },
            );
        }
    }
    // No bright and dark patches that show how it repeats.
    super::bark::flatten(&mut out, 0.9);
    neutral(&mut out);
    out
}

/// Leaflets of a palm frond on each side of its rib and metre.
const LEAFLETS_PER_M: f64 = 28.0;

/// A palm frond from above, `size_m` wide: the rib up the middle, narrow
/// folded leaflets slanting forward on both sides, dark between them. It
/// tiles along the rib (and across, where a frond never gets).
pub fn palm_frond(px: usize, size_m: f64, seed: u64) -> Img {
    let count = (LEAFLETS_PER_M * size_m).round() as i64;
    let node = size_m / count as f64;
    let deep = f64::from(NEUTRAL) * 0.16;
    let mut out = Img::new(px, px);
    for py in 0..px {
        // Along the rib, towards the tip.
        let along = size_m - (py as f64 + 0.5) / px as f64 * size_m;
        for ix in 0..px {
            let x = (ix as f64 + 0.5) / px as f64 * size_m - size_m / 2.0;
            let (side, d) = (if x < 0.0 { 0i64 } else { 1 }, x.abs());
            let (mut light, mut n, mut rough) = (deep, [0.0f64; 2], 0.9f64);
            // The lower leaflets first, then the upper ones over them.
            for (layer, shade, wide) in [(0u64, 0.50, 0.021), (1, 1.0, 0.017)] {
                let id = |k: i64, s: u64| hash(k.rem_euclid(count), side, seed + 10 * layer + s);
                // The leaflet whose middle line is nearest.
                let mut best = (f64::MAX, 0i64, 0.0, 0.0);
                let first = ((along - 0.75 * d) / node).round() as i64;
                for k in first - 4..=first + 4 {
                    let slant = 0.75 + 0.22 * (id(k, 1) - 0.5);
                    let bend = 0.35 * (id(k, 2) - 0.5) * d * d / size_m;
                    let foot = (k as f64 + 0.5 * layer as f64 + 0.3 * (id(k, 3) - 0.5)) * node;
                    let off = along - foot - slant * d - bend;
                    // Across the leaflet, and its half width there: pointed.
                    let q = off / (1.0 + slant * slant).sqrt();
                    let long = 0.62 * size_m * (0.85 + 0.3 * id(k, 4));
                    let half = wide * 0.5 * (1.0 - (d / long).powi(3)).max(0.0);
                    let half = half * (0.45 + 0.55 * (d / 0.06).min(1.0));
                    if q.abs() < half && q.abs() / half < best.0 {
                        best = (q.abs() / half, k, q / half, slant);
                    }
                }
                let (edge, k, q, slant) = best;
                if edge > 1.0 {
                    // Shade of the leaflets above on what lies below.
                    if layer == 1 {
                        light *= 0.8;
                    }
                    continue;
                }
                let fine = fbm(ix as f64 / px as f64, along / size_m, (180, 24), seed + 40) - 0.5;
                let fold = 1.0 - 0.30 * f64::from(u8::from(q < 0.0));
                light = f64::from(NEUTRAL)
                    * shade
                    * (1.25 + 0.5 * (id(k, 5) - 0.5) + 0.5 * fine)
                    * fold
                    * (1.0 - 0.25 * edge.powi(4));
                // Folded along its middle: the halves lean apart.
                let lean = if q < 0.0 { -0.42 } else { 0.42 };
                let l = (1.0 + slant * slant).sqrt();
                let sign = if side == 0 { 1.0 } else { -1.0 };
                n = [sign * lean * slant / l, lean / l];
                rough = 0.72;
            }
            let rib = 0.011;
            if d < rib {
                let q = x / rib;
                light = f64::from(NEUTRAL) * 1.35 * (1.0 - 0.35 * q * q);
                n = [0.6 * q, 0.0];
                rough = 0.7;
            }
            let nz = (1.0 - n[0] * n[0] - n[1] * n[1]).max(0.0).sqrt();
            let l = light as f32;
            out.px[py * px + ix] = [
                l,
                l,
                l,
                1.0,
                n[0] as f32,
                n[1] as f32,
                nz as f32,
                rough as f32,
            ];
        }
    }
    super::bark::flatten(&mut out, 0.9);
    neutral(&mut out);
    out
}
