//! The resident columns: whole tiles at 8 m around the rider and blocks of
//! 125 m at 1 m near them, each level a dense window, so a ray finds its
//! square without a search.

use std::sync::Arc;

use glam::Vec3;

use super::columns::{BLOCKS_PER_TILE, CELLS, CORNERS, Columns, Reader};
use crate::package::TileKey;

/// Rings of far tiles and near blocks around the rider's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reach {
    pub far: i32,
    pub near: i32,
}

impl Reach {
    /// 3 × 3 tiles at 8 m and 5 × 5 blocks at 1 m: the light grid's finest
    /// level (96 m wide) and its rays' first 200 m.
    pub const DESKTOP: Self = Self { far: 1, near: 2 };
    /// 3 × 3 tiles at 8 m and 3 × 3 blocks at 1 m.
    pub const BROWSER: Self = Self { far: 1, near: 1 };
}

/// The most the map may hold (bytes): a square takes 150 – 250 KB in real
/// tiles, 330 KB in an old town full of trees, and the map stays below
/// this even with nothing but such squares.
pub const DESKTOP_LIMIT: usize = 12 * 1024 * 1024;
/// As [`DESKTOP_LIMIT`], in the browser.
pub const BROWSER_LIMIT: usize = 6 * 1024 * 1024;

/// A block of near columns (125 m), counted over all tiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockKey {
    pub x: i32,
    pub z: i32,
}

impl BlockKey {
    /// The tile the block is in, and its place there (0 – 7).
    pub fn tile(self) -> (TileKey, [i32; 2]) {
        (
            TileKey {
                x: self.x.div_euclid(BLOCKS_PER_TILE),
                z: self.z.div_euclid(BLOCKS_PER_TILE),
            },
            [
                self.x.rem_euclid(BLOCKS_PER_TILE),
                self.z.rem_euclid(BLOCKS_PER_TILE),
            ],
        )
    }
}

/// One level: `w` × `w` squares from (x0, z0), counted from the map's
/// origin.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Window {
    pub side: f32,
    pub inv_side: f32,
    pub x0: i32,
    pub z0: i32,
    pub w: i32,
    pub slots: Vec<Option<Arc<Columns>>>,
}

impl Window {
    fn new(side: f32, ring: i32) -> Self {
        let w = 2 * ring + 1;
        Self {
            side,
            inv_side: 1.0 / side,
            x0: -ring,
            z0: -ring,
            w,
            slots: vec![None; (w * w) as usize],
        }
    }

    #[inline(always)]
    fn slot(&self, x: i32, z: i32) -> Option<usize> {
        let (a, b) = (x - self.x0, z - self.z0);
        // Outside is far off when negative (as unsigned).
        ((a as u32) < self.w as u32 && (b as u32) < self.w as u32)
            .then_some((b * self.w + a) as usize)
    }

    #[inline(always)]
    pub fn get(&self, x: i32, z: i32) -> Option<&Columns> {
        self.slots[self.slot(x, z)?].as_deref()
    }

    /// Moves the window's middle to (x, z), keeping what stays in it;
    /// whether it moved.
    fn centre(&mut self, x: i32, z: i32) -> bool {
        let r = self.w / 2;
        let (x0, z0) = (x - r, z - r);
        if (x0, z0) == (self.x0, self.z0) {
            return false;
        }
        let mut slots = vec![None; self.slots.len()];
        for b in 0..self.w {
            for a in 0..self.w {
                if let Some(s) = self.slot(x0 + a, z0 + b) {
                    slots[(b * self.w + a) as usize] = self.slots[s].take();
                }
            }
        }
        (self.x0, self.z0, self.slots) = (x0, z0, slots);
        true
    }

    /// The window's outline: from and to (x, z) in map metres.
    pub fn bounds(&self) -> ([f32; 2], [f32; 2]) {
        let at = |v: i32| v as f32 * self.side;
        (
            [at(self.x0), at(self.z0)],
            [at(self.x0 + self.w), at(self.z0 + self.w)],
        )
    }
}

/// The light's geometry around the rider.
#[derive(Debug, Clone, PartialEq)]
pub struct LightMap {
    /// The tile whose north-west corner is the map's (0, 0). Positions are
    /// `f32` metres from it: a new map after some 10 km keeps them exact.
    pub origin: TileKey,
    pub tile_m: f32,
    pub(crate) far: Window,
    pub(crate) near: Window,
    /// The highest thing in the map.
    pub(crate) top: f32,
    /// Colour of the land beyond the map (sRGB bytes): the mean of the far
    /// squares' ground.
    pub(crate) beyond: [u8; 3],
}

impl LightMap {
    pub fn new(origin: TileKey, tile_m: f32, reach: Reach) -> Self {
        let near = tile_m / BLOCKS_PER_TILE as f32;
        Self {
            origin,
            tile_m,
            far: Window::new(tile_m, reach.far),
            near: Window::new(near, reach.near),
            top: f32::NEG_INFINITY,
            beyond: [105, 110, 90],
        }
    }

    /// A package position (x, height, z) in the map's metres.
    pub fn local(&self, p: [f64; 3]) -> Vec3 {
        let size = f64::from(self.tile_m);
        let o = self.origin.origin(size);
        Vec3::new((p[0] - o[0]) as f32, p[1] as f32, (p[2] - o[1]) as f32)
    }

    /// Moves the windows so that `p` (map metres) is in their middle
    /// square; what leaves them is dropped.
    pub fn follow(&mut self, p: Vec3) {
        let mut moved = false;
        for w in [&mut self.far, &mut self.near] {
            let at = |v: f32| (v * w.inv_side).floor() as i32;
            moved |= w.centre(at(p.x), at(p.z));
        }
        if moved {
            self.sum_up();
        }
    }

    /// Counts the map's metres from the corner of tile `to`: nothing moves
    /// in the world. The new corner in the old metres, for
    /// [`super::LightGrid::rebase`].
    pub fn rebase(&mut self, to: TileKey) -> Vec3 {
        let (x, z) = (to.x - self.origin.x, to.z - self.origin.z);
        self.far.x0 -= x;
        self.far.z0 -= z;
        self.near.x0 -= x * BLOCKS_PER_TILE;
        self.near.z0 -= z * BLOCKS_PER_TILE;
        self.origin = to;
        Vec3::new(x as f32, 0.0, z as f32) * self.tile_m
    }

    /// The far tiles and near blocks the windows cover that are not there.
    pub fn missing(&self) -> (Vec<TileKey>, Vec<BlockKey>) {
        let open = |w: &Window| -> Vec<(i32, i32)> {
            (0..w.slots.len() as i32)
                .filter(|&i| w.slots[i as usize].is_none())
                .map(|i| (w.x0 + i % w.w, w.z0 + i / w.w))
                .collect()
        };
        (
            open(&self.far)
                .into_iter()
                .map(|(x, z)| TileKey {
                    x: x + self.origin.x,
                    z: z + self.origin.z,
                })
                .collect(),
            open(&self.near)
                .into_iter()
                .map(|(x, z)| BlockKey {
                    x: x + self.origin.x * BLOCKS_PER_TILE,
                    z: z + self.origin.z * BLOCKS_PER_TILE,
                })
                .collect(),
        )
    }

    /// Puts a tile's 8 m columns in; false outside the window.
    pub fn put_far(&mut self, key: TileKey, c: Arc<Columns>) -> bool {
        let s = self.far.slot(key.x - self.origin.x, key.z - self.origin.z);
        let Some(s) = s else { return false };
        self.far.slots[s] = Some(c);
        self.sum_up();
        true
    }

    /// Puts a block's 1 m columns in; false outside the window.
    pub fn put_near(&mut self, key: BlockKey, c: Arc<Columns>) -> bool {
        let s = self.near.slot(
            key.x - self.origin.x * BLOCKS_PER_TILE,
            key.z - self.origin.z * BLOCKS_PER_TILE,
        );
        let Some(s) = s else { return false };
        self.near.slots[s] = Some(c);
        self.sum_up();
        true
    }

    /// Takes from `from` (a wider map with the same origin) the squares this
    /// map's windows lack; how many (rides through a map file).
    pub fn fill(&mut self, from: &LightMap) -> usize {
        let mut n = 0;
        for (w, f) in [(&mut self.far, &from.far), (&mut self.near, &from.near)] {
            for i in 0..w.slots.len() {
                let (x, z) = (w.x0 + i as i32 % w.w, w.z0 + i as i32 / w.w);
                if w.slots[i].is_none()
                    && let Some(s) = f.slot(x, z)
                    && let Some(c) = &f.slots[s]
                {
                    w.slots[i] = Some(c.clone());
                    n += 1;
                }
            }
        }
        if n > 0 {
            self.sum_up();
        }
        n
    }

    fn sum_up(&mut self) {
        self.top = f32::NEG_INFINITY;
        for c in self.far.slots.iter().chain(&self.near.slots).flatten() {
            self.top = self.top.max(c.top());
        }
        let (mut sum, mut n) = ([0.0f32; 3], 0.0f32);
        for c in self.far.slots.iter().flatten() {
            // Every 25th cell is plenty for a mean.
            for k in (2..CELLS).step_by(5) {
                for i in (2..CELLS).step_by(5) {
                    let l = super::weather::linear(c.ground(i, k).0);
                    sum = std::array::from_fn(|j| sum[j] + l[j]);
                    n += 1.0;
                }
            }
        }
        if n > 0.0 {
            self.beyond = super::weather::bytes(sum.map(|v| v / n));
        }
    }

    /// The columns with the finest cells at (x, z), and the position in
    /// them.
    pub(crate) fn at(&self, x: f32, z: f32) -> Option<(&Columns, f32, f32)> {
        [&self.near, &self.far].into_iter().find_map(|w| {
            let (i, k) = (
                (x * w.inv_side).floor() as i32,
                (z * w.inv_side).floor() as i32,
            );
            let c = w.get(i, k)?;
            Some((c, x - i as f32 * w.side, z - k as f32 * w.side))
        })
    }

    /// The middle of the near window, on the ground.
    pub fn middle(&self) -> Vec3 {
        let ([x0, z0], [x1, z1]) = self.near.bounds();
        let (x, z) = ((x0 + x1) / 2.0, (z0 + z1) / 2.0);
        Vec3::new(x, self.ground(x, z).unwrap_or(0.0), z)
    }

    /// The ground's height at (x, z) (without decks, roofs, voids).
    pub fn ground(&self, x: f32, z: f32) -> Option<f32> {
        let (c, x, z) = self.at(x, z)?;
        Some(c.height(x, z))
    }

    /// Whether no square is there.
    pub fn is_empty(&self) -> bool {
        self.far
            .slots
            .iter()
            .chain(&self.near.slots)
            .flatten()
            .next()
            .is_none()
    }

    /// Bytes in memory.
    pub fn bytes(&self) -> usize {
        self.far
            .slots
            .iter()
            .chain(&self.near.slots)
            .flatten()
            .map(|c| c.bytes())
            .sum()
    }

    /// The map as bytes, deflated (the test places' fixtures).
    pub fn pack(&self) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend(self.origin.x.to_le_bytes());
        b.extend(self.origin.z.to_le_bytes());
        b.extend(self.tile_m.to_le_bytes());
        for w in [&self.far, &self.near] {
            b.extend(w.x0.to_le_bytes());
            b.extend(w.z0.to_le_bytes());
            b.extend(w.w.to_le_bytes());
            for s in &w.slots {
                b.push(u8::from(s.is_some()));
                if let Some(c) = s {
                    c.write(&mut b);
                }
            }
        }
        miniz_oxide::deflate::compress_to_vec(&b, 9)
    }

    /// Reads [`LightMap::pack`]'s bytes.
    pub fn unpack(b: &[u8]) -> Result<Self, String> {
        // A map of the test places is a few MB.
        let b = miniz_oxide::inflate::decompress_to_vec_with_limit(b, 64 << 20)
            .map_err(|e| format!("light map: {e}"))?;
        let mut r = Reader(&b);
        let origin = TileKey {
            x: r.i32()?,
            z: r.i32()?,
        };
        let tile_m = r.f32()?;
        let mut m = Self::new(origin, tile_m, Reach { far: 0, near: 0 });
        for near in [false, true] {
            let (x0, z0, w) = (r.i32()?, r.i32()?, r.i32()?);
            if !(1..=64).contains(&w) {
                return Err("light map: bad window".into());
            }
            let mut slots = Vec::new();
            for _ in 0..w * w {
                slots.push(if r.u8()? != 0 {
                    let (c, rest) = Columns::read(r.0)?;
                    r.0 = rest;
                    Some(Arc::new(c))
                } else {
                    None
                });
            }
            let o = if near { &mut m.near } else { &mut m.far };
            (o.x0, o.z0, o.w, o.slots) = (x0, z0, w, slots);
        }
        m.sum_up();
        Ok(m)
    }

    /// Drops the near blocks more than `near` metres from `p` and the far
    /// tiles more than `far` metres from it (the test places' files).
    pub fn crop(&mut self, p: Vec3, near: f32, far: f32) {
        for (w, reach) in [(&mut self.near, near), (&mut self.far, far)] {
            for i in 0..w.w * w.w {
                let gap = |v: f32, at: i32| {
                    let lo = at as f32 * w.side;
                    (lo - v).max(v - lo - w.side).max(0.0)
                };
                let d = gap(p.x, w.x0 + i % w.w).hypot(gap(p.z, w.z0 + i / w.w));
                if d > reach {
                    w.slots[i as usize] = None;
                }
            }
        }
        self.sum_up();
    }

    /// Changes every resident square (tests, what-if comparisons).
    pub fn edit(&mut self, mut f: impl FnMut(&mut Columns)) {
        let near = self.near.slots.iter_mut();
        for c in self.far.slots.iter_mut().chain(near).flatten() {
            f(Arc::make_mut(c));
        }
        self.sum_up();
    }
}

/// The corner heights of a flat square (tests, the simple boxes).
pub fn flat_corners(h: f32) -> Vec<f32> {
    vec![h; CORNERS * CORNERS]
}
