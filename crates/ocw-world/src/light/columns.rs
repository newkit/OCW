//! The columns of one square of the world: 125 × 125 cells – a whole 1 km
//! tile at 8 m, or one of its 8 × 8 blocks at 1 m.
//!
//! Layout (one [`Columns`] is about 190 KB, less without trees):
//! - **ground**: the heights at the cells' *corners* (126², 1/64 m steps
//!   above a base), so the surface is continuous, slopes have no stairs and
//!   neighbouring squares agree on their shared edge;
//! - per cell the ground's **colour** (sRGB bytes) and what it is
//!   ([`GroundKind`]: snow lies on land, roads are cleared);
//! - per cell a number into the **solids** ([`Solid`]; 0: none), a chain of
//!   at most [`MAX_CHAIN`] spans;
//! - per cell the **crowns**: bottom and top above the ground, how dense
//!   they are and their colour;
//! - the highest thing per 8 × 8 cells, for the rays above it all.

use std::collections::HashMap;

/// Cells per side of a [`Columns`].
pub const CELLS: usize = 125;
/// Corners per side.
pub const CORNERS: usize = CELLS + 1;
/// Blocks of near columns per tile side.
pub const BLOCKS_PER_TILE: i32 = 8;
/// Cells per side of the squares the highest thing is kept for.
pub const SKIP: usize = 8;
/// Skip squares per side (the last one is smaller).
pub const SKIPS: usize = CELLS.div_ceil(SKIP);
/// Longest chain of solids in a cell.
pub const MAX_CHAIN: usize = 4;
/// Height steps of the ground (per metre).
pub const HEIGHT_STEPS: f32 = 64.0;
/// Height steps of the crowns' bottom and top above the ground (per metre).
pub const CROWN_STEPS: f32 = 4.0;
/// Steps of a crown's density (per 1/m).
pub const DENSITY_STEPS: f32 = 64.0;

/// What the ground of a cell is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum GroundKind {
    /// Land: meadows, fields, forest floor, rock.
    #[default]
    Land = 0,
    /// A road: darker when wet than the land, cleared of snow.
    Road = 1,
    /// Water: neither wet nor under snow.
    Water = 2,
}

impl GroundKind {
    pub(crate) fn of(code: u8) -> Self {
        match code {
            1 => Self::Road,
            2 => Self::Water,
            _ => Self::Land,
        }
    }
}

fn floor_code(f: Option<GroundKind>) -> u8 {
    f.map_or(0, |k| k as u8 + 1)
}

/// What a solid of a cell is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SolidKind {
    /// From the ground up to `hi`: a building, a pier, an abutment.
    Block = 0,
    /// From `lo` to `hi`, open below: a deck, a roof on posts.
    Slab = 1,
    /// Open between `lo` and `hi`, whatever else is there: a tunnel in the
    /// hill, a passage through a house, a cutting deeper than the terrain
    /// grid shows (`hi` far up).
    Void = 2,
}

/// One span of a column (heights absolute, m; colours sRGB bytes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Solid {
    pub kind: SolidKind,
    pub lo: f32,
    pub hi: f32,
    /// The upright faces: a house's walls, a deck's sides, a tunnel's
    /// lining.
    pub side: [u8; 3],
    /// What is seen from above: roof, deck; the floor of a void.
    pub top: [u8; 3],
    /// What is seen from below: a deck's underside; a void's ceiling.
    pub under: [u8; 3],
    /// What the top (a void's floor) is when it is no roof: a road on a
    /// deck, the water over its bed.
    pub floor: Option<GroundKind>,
    /// The next span of the cell (0: none).
    pub(crate) next: u16,
}

/// The crowns over a cell, as decoded: heights above the cell's ground (m),
/// optical depth per metre, colour (sRGB bytes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CrownCell {
    pub lo: f32,
    pub hi: f32,
    pub density: f32,
    pub colour: [u8; 3],
}

/// The columns of one square.
#[derive(Debug, Clone, PartialEq)]
pub struct Columns {
    /// Side of a cell (m).
    pub cell_m: f32,
    /// Which of the eight neighbour tiles' things were there when it was
    /// made (bits as [`super::raster::NEIGHBOURS`]): made again when one
    /// arrives and something of it reaches in.
    pub neighbours: u8,
    pub(crate) base: f32,
    pub(crate) step: f32,
    /// Corner heights, row-major along +z.
    pub(crate) corners: Vec<u16>,
    /// Ground colour and [`GroundKind`] per cell.
    pub(crate) ground: Vec<[u8; 4]>,
    /// First solid per cell (0: none); empty where there is no solid.
    pub(crate) solid: Vec<u16>,
    /// The solids; the first is a placeholder.
    pub(crate) solids: Vec<Solid>,
    /// Bottom, top, density, colour number per cell; empty without trees.
    pub(crate) crowns: Vec<[u8; 4]>,
    pub(crate) crown_colours: Vec<[u8; 3]>,
    /// The highest thing per skip square (crowns included), and of all.
    pub(crate) tops: Vec<f32>,
    pub(crate) top: f32,
}

/// What a cell is made of before it is packed.
#[derive(Debug, Clone, Default)]
pub struct Cell {
    pub ground: [u8; 3],
    pub kind: GroundKind,
    /// Lowest first; a void before the solids it is cut out of.
    pub solids: Vec<Solid>,
    pub crown: Option<CrownCell>,
}

impl Default for Solid {
    fn default() -> Self {
        Self {
            kind: SolidKind::Block,
            lo: 0.0,
            hi: 0.0,
            side: [0; 3],
            top: [0; 3],
            under: [0; 3],
            floor: None,
            next: 0,
        }
    }
}

impl Solid {
    /// The span as a key: the same spans are stored once.
    fn key(&self) -> SolidId {
        let c: [u8; 9] = std::array::from_fn(|i| match i / 3 {
            0 => self.side[i % 3],
            1 => self.top[i % 3],
            _ => self.under[i % 3],
        });
        (
            self.kind as u8,
            self.lo.to_bits(),
            self.hi.to_bits(),
            c,
            floor_code(self.floor),
            self.next,
        )
    }
}

/// A solid by its bits, so equal ones are kept once.
type SolidId = (u8, u32, u32, [u8; 9], u8, u16);

/// Packs cells into [`Columns`].
pub struct Packer {
    out: Columns,
    known: HashMap<SolidId, u16>,
    colours: HashMap<[u8; 3], u8>,
}

impl Packer {
    /// For a square of `cell_m` cells with the ground heights `corners`
    /// ([`CORNERS`]², row-major along +z).
    pub fn new(cell_m: f32, corners: &[f32]) -> Self {
        assert_eq!(corners.len(), CORNERS * CORNERS);
        let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
        for &h in corners {
            lo = lo.min(h);
            hi = hi.max(h);
        }
        if !lo.is_finite() || !hi.is_finite() {
            (lo, hi) = (0.0, 0.0);
        }
        // Whole metres below, so every square rounds a height the same way.
        let base = lo.floor();
        let mut step = 1.0 / HEIGHT_STEPS;
        while (hi - base) / step > 65_000.0 {
            step *= 2.0;
        }
        Self {
            out: Columns {
                cell_m,
                neighbours: 0,
                base,
                step,
                corners: corners
                    .iter()
                    .map(|h| {
                        if h.is_finite() {
                            ((h - base) / step).round() as u16
                        } else {
                            0
                        }
                    })
                    .collect(),
                ground: vec![[0; 4]; CELLS * CELLS],
                solid: vec![0; CELLS * CELLS],
                solids: vec![Solid::default()],
                crowns: vec![[0; 4]; CELLS * CELLS],
                crown_colours: Vec::new(),
                tops: vec![f32::NEG_INFINITY; SKIPS * SKIPS],
                top: f32::NEG_INFINITY,
            },
            known: HashMap::new(),
            colours: HashMap::new(),
        }
    }

    /// The ground's height at the middle of cell (i, k).
    pub fn middle(&self, i: usize, k: usize) -> f32 {
        self.out.middle(i, k)
    }

    fn solid(&mut self, s: Solid) -> u16 {
        let key = s.key();
        if let Some(&i) = self.known.get(&key) {
            return i;
        }
        // Far more than a town has (a full table drops the odd span).
        if self.out.solids.len() >= usize::from(u16::MAX) {
            return s.next;
        }
        let i = self.out.solids.len() as u16;
        self.out.solids.push(s);
        self.known.insert(key, i);
        i
    }

    fn crown_colour(&mut self, c: [u8; 3]) -> u8 {
        // Steps of 3 of 255: finer than the eye, and few enough to share.
        let q = c.map(|v| ((u16::from(v) + 1) / 3 * 3).min(255) as u8);
        if let Some(&i) = self.colours.get(&q) {
            return i;
        }
        if self.out.crown_colours.len() < 256 {
            let i = self.out.crown_colours.len() as u8;
            self.out.crown_colours.push(q);
            self.colours.insert(q, i);
            return i;
        }
        let far = |p: &[u8; 3]| -> i32 {
            (0..3)
                .map(|k| (i32::from(p[k]) - i32::from(q[k])).pow(2))
                .sum()
        };
        let i = (0..256usize)
            .min_by_key(|&i| far(&self.out.crown_colours[i]))
            .unwrap_or(0) as u8;
        self.colours.insert(q, i);
        i
    }

    /// Sets cell (i, k).
    pub fn put(&mut self, i: usize, k: usize, c: &Cell) {
        let at = k * CELLS + i;
        self.out.ground[at] = [c.ground[0], c.ground[1], c.ground[2], c.kind as u8];
        // Centimetres: spans of one roof share their entry.
        let cm = |v: f32| (v * 100.0).round() / 100.0;
        let mut next = 0;
        for s in c.solids.iter().take(MAX_CHAIN).rev() {
            next = self.solid(Solid {
                lo: cm(s.lo),
                hi: cm(s.hi),
                next,
                ..*s
            });
        }
        self.out.solid[at] = next;
        let mut high = self.out.highest_corner(i, k);
        for s in &c.solids {
            if s.kind != SolidKind::Void {
                high = high.max(cm(s.hi));
            }
        }
        if let Some(w) = c.crown {
            let q = |v: f32| (v * CROWN_STEPS).round().clamp(0.0, 255.0) as u8;
            let (lo, hi) = (q(w.lo), q(w.hi));
            // At least one step of density: a thin crown is not no crown.
            let d = (w.density * DENSITY_STEPS).round().clamp(1.0, 255.0) as u8;
            if hi > lo {
                self.out.crowns[at] = [lo, hi, d, self.crown_colour(w.colour)];
                high = high.max(self.out.middle(i, k) + f32::from(hi) / CROWN_STEPS);
            }
        }
        let t = &mut self.out.tops[(k / SKIP) * SKIPS + i / SKIP];
        *t = t.max(high);
        self.out.top = self.out.top.max(high);
    }

    pub fn finish(mut self) -> Columns {
        if self.out.solids.len() == 1 {
            self.out.solid = Vec::new();
        }
        if self.out.crown_colours.is_empty() {
            self.out.crowns = Vec::new();
        }
        self.out.solids.shrink_to_fit();
        self.out.crown_colours.shrink_to_fit();
        self.out
    }
}

impl Columns {
    /// Which of the [`SKIPS`]² skip squares (row by row) differ from those
    /// of `was`, the same square as it was before.
    pub fn changed(&self, was: &Self) -> Vec<bool> {
        let mut out = vec![false; SKIPS * SKIPS];
        if (self.cell_m, self.step) != (was.cell_m, was.step) {
            return vec![true; SKIPS * SKIPS];
        }
        // (The lowest corner may have moved the base.)
        let height = |c: &Self, at: usize| c.base + f32::from(c.corners[at]) * c.step;
        for k in 0..CELLS {
            for i in 0..CELLS {
                let at = k * CELLS + i;
                let corner = k * CORNERS + i;
                let same = self.ground[at] == was.ground[at]
                    && [0, 1, CORNERS, CORNERS + 1]
                        .iter()
                        .all(|c| height(self, corner + c) == height(was, corner + c))
                    && self
                        .solids(i, k)
                        .map(|s| Solid { next: 0, ..*s })
                        .eq(was.solids(i, k).map(|s| Solid { next: 0, ..*s }))
                    && self.crown(i, k) == was.crown(i, k);
                if !same {
                    out[k / SKIP * SKIPS + i / SKIP] = true;
                }
            }
        }
        out
    }

    /// Side of the square (m).
    pub fn side_m(&self) -> f32 {
        self.cell_m * CELLS as f32
    }

    #[inline(always)]
    pub(crate) fn corner(&self, i: usize, k: usize) -> f32 {
        self.base + f32::from(self.corners[k * CORNERS + i]) * self.step
    }

    fn highest_corner(&self, i: usize, k: usize) -> f32 {
        self.corner(i, k)
            .max(self.corner(i + 1, k))
            .max(self.corner(i, k + 1))
            .max(self.corner(i + 1, k + 1))
    }

    /// The ground's height at the middle of cell (i, k).
    #[inline(always)]
    pub fn middle(&self, i: usize, k: usize) -> f32 {
        // On the diagonal the cell is split at.
        (self.corner(i + 1, k) + self.corner(i, k + 1)) / 2.0
    }

    /// The ground's height at (x, z) metres from the square's corner.
    pub fn height(&self, x: f32, z: f32) -> f32 {
        let last = (CELLS - 1) as f32;
        let (u, v) = (x / self.cell_m, z / self.cell_m);
        let (fi, fk) = (u.floor().clamp(0.0, last), v.floor().clamp(0.0, last));
        let (i, k) = (fi as usize, fk as usize);
        let (a, b) = ((u - fi).clamp(0.0, 1.0), (v - fk).clamp(0.0, 1.0));
        let (h10, h01) = (self.corner(i + 1, k), self.corner(i, k + 1));
        if a + b <= 1.0 {
            let h = self.corner(i, k);
            h + a * (h10 - h) + b * (h01 - h)
        } else {
            let h = self.corner(i + 1, k + 1);
            h + (1.0 - a) * (h01 - h) + (1.0 - b) * (h10 - h)
        }
    }

    /// Colour (sRGB bytes) and kind of the ground of cell (i, k).
    pub fn ground(&self, i: usize, k: usize) -> ([u8; 3], GroundKind) {
        let g = self.ground[k * CELLS + i];
        ([g[0], g[1], g[2]], GroundKind::of(g[3]))
    }

    /// The solids of cell (i, k), lowest first.
    pub fn solids(&self, i: usize, k: usize) -> impl Iterator<Item = &Solid> {
        let mut at = self.solid.get(k * CELLS + i).copied().unwrap_or(0);
        std::iter::from_fn(move || {
            let s = (at != 0).then(|| &self.solids[usize::from(at)])?;
            at = s.next;
            Some(s)
        })
    }

    /// The crowns over cell (i, k).
    pub fn crown(&self, i: usize, k: usize) -> Option<CrownCell> {
        let c = *self.crowns.get(k * CELLS + i)?;
        (c[1] > 0).then(|| CrownCell {
            lo: f32::from(c[0]) / CROWN_STEPS,
            hi: f32::from(c[1]) / CROWN_STEPS,
            density: f32::from(c[2]) / DENSITY_STEPS,
            colour: self.crown_colours[usize::from(c[3])],
        })
    }

    /// The highest thing in the square (m).
    pub fn top(&self) -> f32 {
        self.top
    }

    /// Bytes in memory.
    pub fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.corners.capacity() * 2
            + self.ground.capacity() * 4
            + self.solid.capacity() * 2
            + self.solids.capacity() * std::mem::size_of::<Solid>()
            + self.crowns.capacity() * 4
            + self.crown_colours.capacity() * 3
            + self.tops.capacity() * 4
    }
}

// --- Bytes ------------------------------------------------------------------

/// Layout of [`Columns::write`].
const VERSION: u8 = 1;

/// Heights and colours beside each other differ little: the differences to
/// the entry before (per byte plane) deflate well.
fn planes(data: impl Iterator<Item = [u8; 4]> + Clone, n: usize, b: &mut Vec<u8>) {
    for p in 0..4 {
        let mut last = 0u8;
        b.extend(data.clone().take(n).map(|v| {
            let d = v[p].wrapping_sub(last);
            last = v[p];
            d
        }));
    }
}

fn unplanes(b: &[u8], n: usize) -> Vec<[u8; 4]> {
    let mut out = vec![[0u8; 4]; n];
    for p in 0..4 {
        let mut last = 0u8;
        for (o, d) in out.iter_mut().zip(&b[p * n..]) {
            last = last.wrapping_add(*d);
            o[p] = last;
        }
    }
    out
}

impl Columns {
    /// Appends the columns as bytes (the test places' maps; the same bytes
    /// on every platform).
    pub fn write(&self, b: &mut Vec<u8>) {
        b.push(VERSION);
        b.push(self.neighbours);
        for v in [self.cell_m, self.base, self.step] {
            b.extend(v.to_le_bytes());
        }
        b.extend((self.solids.len() as u32).to_le_bytes());
        b.extend((self.crown_colours.len() as u32).to_le_bytes());
        let mut last = 0u16;
        let deltas: Vec<u16> = self
            .corners
            .iter()
            .map(|&h| {
                let d = h.wrapping_sub(last) as i16;
                last = h;
                // Zigzag: small steps down have small numbers too.
                ((d << 1) ^ (d >> 15)) as u16
            })
            .collect();
        b.extend(deltas.iter().map(|d| d.to_le_bytes()[0]));
        b.extend(deltas.iter().map(|d| d.to_le_bytes()[1]));
        let n = CELLS * CELLS;
        planes(self.ground.iter().copied(), n, b);
        if self.solids.len() > 1 {
            b.extend(self.solid.iter().map(|s| s.to_le_bytes()[0]));
            b.extend(self.solid.iter().map(|s| s.to_le_bytes()[1]));
        }
        for s in &self.solids[1..] {
            b.push(s.kind as u8);
            b.push(floor_code(s.floor));
            b.extend(s.lo.to_le_bytes());
            b.extend(s.hi.to_le_bytes());
            b.extend(s.side);
            b.extend(s.top);
            b.extend(s.under);
            b.extend(s.next.to_le_bytes());
        }
        if !self.crown_colours.is_empty() {
            planes(self.crowns.iter().copied(), n, b);
            for c in &self.crown_colours {
                b.extend(c);
            }
        }
    }

    /// Reads [`Columns::write`]'s bytes from the start of `b`; the rest.
    pub fn read(b: &[u8]) -> Result<(Self, &[u8]), String> {
        let mut r = Reader(b);
        if r.u8()? != VERSION {
            return Err("light columns of another layout".into());
        }
        let neighbours = r.u8()?;
        let (cell_m, base, step) = (r.f32()?, r.f32()?, r.f32()?);
        let (solids_n, colours_n) = (r.u32()? as usize, r.u32()? as usize);
        if solids_n == 0 || solids_n > usize::from(u16::MAX) || colours_n > 256 {
            return Err("light columns: bad counts".into());
        }
        let c = CORNERS * CORNERS;
        let (lo, hi) = (r.take(c)?, r.take(c)?);
        let mut last = 0u16;
        let corners = lo
            .iter()
            .zip(hi)
            .map(|(&a, &b)| {
                let z = u16::from_le_bytes([a, b]);
                let d = (z >> 1) ^ (z & 1).wrapping_neg();
                last = last.wrapping_add(d);
                last
            })
            .collect();
        let n = CELLS * CELLS;
        let ground = unplanes(r.take(4 * n)?, n);
        let solid: Vec<u16> = if solids_n > 1 {
            let (a, b) = (r.take(n)?, r.take(n)?);
            a.iter()
                .zip(b)
                .map(|(&a, &b)| u16::from_le_bytes([a, b]))
                .collect()
        } else {
            Vec::new()
        };
        let mut solids = vec![Solid::default()];
        for _ in 1..solids_n {
            solids.push(Solid {
                kind: match r.u8()? {
                    0 => SolidKind::Block,
                    1 => SolidKind::Slab,
                    2 => SolidKind::Void,
                    k => return Err(format!("light columns: solid of kind {k}")),
                },
                floor: match r.u8()? {
                    0 => None,
                    c => Some(GroundKind::of(c - 1)),
                },
                lo: r.f32()?,
                hi: r.f32()?,
                side: r.rgb()?,
                top: r.rgb()?,
                under: r.rgb()?,
                next: u16::from_le_bytes([r.u8()?, r.u8()?]),
            });
        }
        // A chain only leads back to earlier entries, so it ends.
        let ends = solids
            .iter()
            .enumerate()
            .all(|(i, s)| s.next == 0 || usize::from(s.next) < i);
        if !ends || solid.iter().any(|&s| usize::from(s) >= solids_n) {
            return Err("light columns: bad solids".into());
        }
        let (mut crowns, mut crown_colours) = (Vec::new(), Vec::new());
        if colours_n > 0 {
            crowns = unplanes(r.take(4 * n)?, n);
            for _ in 0..colours_n {
                crown_colours.push(r.rgb()?);
            }
            if crowns.iter().any(|c| usize::from(c[3]) >= colours_n) {
                return Err("light columns: bad crowns".into());
            }
        }
        let mut out = Self {
            cell_m,
            neighbours,
            base,
            step,
            corners,
            ground,
            solid,
            solids,
            crowns,
            crown_colours,
            tops: vec![f32::NEG_INFINITY; SKIPS * SKIPS],
            top: f32::NEG_INFINITY,
        };
        out.find_tops();
        Ok((out, r.0))
    }

    fn find_tops(&mut self) {
        for k in 0..CELLS {
            for i in 0..CELLS {
                let mut high = self.highest_corner(i, k);
                for s in self.solids(i, k) {
                    if s.kind != SolidKind::Void {
                        high = high.max(s.hi);
                    }
                }
                if let Some(c) = self.crown(i, k) {
                    high = high.max(self.middle(i, k) + c.hi);
                }
                let t = &mut self.tops[(k / SKIP) * SKIPS + i / SKIP];
                *t = t.max(high);
                self.top = self.top.max(high);
            }
        }
    }
}

/// Little-endian reading.
pub(crate) struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.0.len() < n {
            return Err("cut short".into());
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    pub fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    pub fn rgb(&mut self) -> Result<[u8; 3], String> {
        let t = self.take(3)?;
        Ok([t[0], t[1], t[2]])
    }
    pub fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().expect("4")))
    }
    pub fn i32(&mut self) -> Result<i32, String> {
        Ok(self.u32()? as i32)
    }
    pub fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_bits(self.u32()?))
    }
}
