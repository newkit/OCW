//! The far view's level-of-detail pyramid (spec 4.7.4 *Streaming*, milestone
//! S-3b): coarse tiles on the global grid's kilometre lines that draw the
//! land from 3 km out to the far plane, whatever of the level-0 tiles is on
//! the device.
//!
//! - **L1** – 4 × 4 km on the 4 km lines of a UTM zone, a 100 m grid of
//!   41 × 41 heights; drawn from 3 km to 30 km ([`L1_RANGE_M`]).
//! - **L2** – 16 × 16 km on the 16 km lines (the graph blocks' squares), a
//!   400 m grid of 41 × 41 heights; drawn from L1's reach to 120 km
//!   ([`L2_RANGE_M`]).
//! - **L3** – 64 × 64 km on the 64 km lines (the block manifests'
//!   squares), a 1.6 km grid of 41 × 41 heights; drawn from 120 km out to
//!   the render distance, at most 400 km ([`L3_RANGE_M`]; spec 4.7.4 Q12).
//!
//! How far each level reaches follows the render distance ([`Reach`]).
//!
//! Each tile carries what the renderer's far terrain reads to colour a
//! vertex (`ocw-render::far_terrain`), so it draws the same far ground the
//! package's coarse level gives today, at any date: per vertex its height;
//! on a raster four times finer than the vertices (the 4 × 4 points of a
//! far cell the colour is averaged over – 25 m for L1, 100 m for L2) the
//! land class and the measured forest (tree cover density, broadleaf
//! share); per vertex and season the mean satellite colour of its points
//! (the seasonal tint maps, blended at the world date by the renderer).
//! Snow, the season's canopy and meadows, rock on steep slopes are
//! computed when drawn, from the height and slope (spec 4.7.4: "the snow
//! line's inputs").
//!
//! **Built** ([`build`]) from the level-0 tiles of the built areas (L1 from
//! the packages / grid tiles, L2 from 16 L1 tiles) and, outside them, from
//! a DEM and a land-cover map alone (SRTM / Copernicus GLO-30 and ESA
//! WorldCover: no roads, no buildings), so the far view beyond an area's
//! border shows the real mountains. Their files and the version's index
//! ([`index`]) sit beside the grid's own files (`lod/L1/32N/456_5424.ocwlod`,
//! `lod.json`) and do not depend on where a tile's other parts live (Q11).
//!
//! Pure: no files, threads or clocks (spec 3.5).

pub mod blend;
pub mod build;
pub mod index;

pub use blend::Reach;
#[cfg(test)]
mod tests;

use crate::geo::UtmZone;
use crate::grid::GridTile;

/// Vertices per side of a pyramid tile (40 cells).
pub const N: usize = 41;
/// Cells per side.
pub const CELLS: usize = N - 1;
/// Ground points per far cell side: the far colour is the mean over
/// 4 × 4 points of the cell around a vertex (`far_terrain`).
pub const SUB: usize = 4;
/// Ground raster cells per side: every vertex's 4 × 4 points, two of them
/// beyond each border ([`RASTER_OFF`]).
pub const RASTER: usize = SUB * N;
/// Raster cells beyond the west and north border.
pub const RASTER_OFF: usize = 2;
/// L1 is drawn from the near tiles out to this distance (m).
pub const L1_RANGE_M: f64 = 30_000.0;
/// L2 is drawn out to this distance (m); L3 beyond.
pub const L2_RANGE_M: f64 = 120_000.0;
/// L3 is drawn out to this distance at most (m): the render distance's
/// *unlimited*, the data's reach (spec 4.7.4 Q12).
pub const L3_RANGE_M: f64 = 400_000.0;
/// L1 reaches about this share of the render distance (Q12) …
pub const L1_SHARE: f64 = 0.25;
/// … at least this far beyond the level-0 ring (m) …
pub const L1_BEYOND_LEVEL0_M: f64 = 1_000.0;
/// The share of each finer level's reach over which it blends into the
/// next coarser one (Q12: geomorphing and the colour cross-fade over the
/// last ~15 %).
pub const BLEND_SHARE: f64 = 0.15;
/// No data in a raster plane (class, density, broadleaf).
pub const NO_DATA: u8 = 255;

/// A level of the pyramid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Level {
    L1,
    L2,
    L3,
}

impl Level {
    /// The tile's side (km).
    pub fn size_km(self) -> i32 {
        match self {
            Level::L1 => 4,
            Level::L2 => 16,
            Level::L3 => 64,
        }
    }

    /// The levels, finest first.
    pub const ALL: [Level; 3] = [Level::L1, Level::L2, Level::L3];

    /// The next finer level (L1: none – the level-0 tiles).
    pub fn finer(self) -> Option<Level> {
        match self {
            Level::L1 => None,
            Level::L2 => Some(Level::L1),
            Level::L3 => Some(Level::L2),
        }
    }

    /// The next coarser level (L3: none).
    pub fn coarser(self) -> Option<Level> {
        match self {
            Level::L1 => Some(Level::L2),
            Level::L2 => Some(Level::L3),
            Level::L3 => None,
        }
    }

    /// 0, 1, 2.
    pub fn index(self) -> usize {
        match self {
            Level::L1 => 0,
            Level::L2 => 1,
            Level::L3 => 2,
        }
    }

    /// The tile's side (m).
    pub fn size_m(self) -> f64 {
        f64::from(self.size_km()) * 1000.0
    }

    /// Vertex spacing (m).
    pub fn spacing_m(self) -> f64 {
        self.size_m() / CELLS as f64
    }

    /// Ground raster cell (m).
    pub fn cell_m(self) -> f64 {
        self.spacing_m() / SUB as f64
    }

    /// How deep the skirts along a sub-square's border reach (m): the 100 m
    /// grid's 40 m of the far terrain; the 400 m grid misses more of the
    /// finer surface beside it.
    pub fn skirt_m(self) -> f32 {
        match self {
            Level::L1 => 40.0,
            Level::L2 => 150.0,
            Level::L3 => 400.0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Level::L1 => "L1",
            Level::L2 => "L2",
            Level::L3 => "L3",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "L1" => Some(Level::L1),
            "L2" => Some(Level::L2),
            "L3" => Some(Level::L3),
            _ => None,
        }
    }

    /// The most it is drawn to (m; [`Reach`] for a render distance).
    pub fn range_m(self) -> f64 {
        match self {
            Level::L1 => L1_RANGE_M,
            Level::L2 => L2_RANGE_M,
            Level::L3 => L3_RANGE_M,
        }
    }
}

/// A tile of the pyramid: its level, zone and the kilometre of its
/// south-west corner (a multiple of its size).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LodName {
    pub level: Level,
    pub zone: UtmZone,
    pub e_km: i32,
    pub n_km: i32,
}

impl LodName {
    /// The tile of `level` holding easting / northing `(e, n)` (m).
    pub fn containing(level: Level, zone: UtmZone, e: f64, n: f64) -> Self {
        let s = level.size_m();
        let k = level.size_km();
        Self {
            level,
            zone,
            e_km: (e / s).floor() as i32 * k,
            n_km: (n / s).floor() as i32 * k,
        }
    }

    /// "L1/32N/456/5424".
    pub fn name(&self) -> String {
        format!(
            "{}/{}/{}/{}",
            self.level.label(),
            self.zone.label(),
            self.e_km,
            self.n_km
        )
    }

    /// Parses [`LodName::name`] (corners on the level's lines only).
    pub fn parse(s: &str) -> Option<Self> {
        let mut it = s.split('/');
        let level = Level::parse(it.next()?)?;
        let z = it.next()?;
        let zone = UtmZone::parse(z).filter(|zone| zone.label() == z)?;
        let e_km: i32 = it.next()?.parse().ok()?;
        let n_km: i32 = it.next()?.parse().ok()?;
        let k = level.size_km();
        (it.next().is_none() && e_km.rem_euclid(k) == 0 && n_km.rem_euclid(k) == 0).then_some(
            Self {
                level,
                zone,
                e_km,
                n_km,
            },
        )
    }

    /// Its file in a version's folder: `lod/L1/32N/456_5424.ocwlod`.
    pub fn path(&self) -> String {
        format!(
            "lod/{}/{}/{}_{}.ocwlod",
            self.level.label(),
            self.zone.label(),
            self.e_km,
            self.n_km
        )
    }

    /// West, south, east, north edge (m).
    pub fn rect_m(&self) -> [f64; 4] {
        let s = self.level.size_m();
        let (w, so) = (f64::from(self.e_km) * 1000.0, f64::from(self.n_km) * 1000.0);
        [w, so, w + s, so + s]
    }

    /// Easting / northing of vertex `(i, k)`: `i` east from the west edge,
    /// `k` south from the north edge (rows along a package's +z).
    pub fn vertex_en(&self, i: usize, k: usize) -> (f64, f64) {
        let [w, _, _, n] = self.rect_m();
        let s = self.level.spacing_m();
        (w + i as f64 * s, n - k as f64 * s)
    }

    /// Easting / northing of the centre of ground raster cell `(c, r)`.
    pub fn raster_en(&self, c: usize, r: usize) -> (f64, f64) {
        let [w, _, _, n] = self.rect_m();
        let s = self.level.cell_m();
        (
            w + (c as f64 - RASTER_OFF as f64 + 0.5) * s,
            n - (r as f64 - RASTER_OFF as f64 + 0.5) * s,
        )
    }

    /// The tile of the next coarser level it lies in (an L1's L2, an L2's
    /// L3; itself for L3).
    pub fn parent(&self) -> Self {
        let level = self.level.coarser().unwrap_or(self.level);
        let k = level.size_km();
        Self {
            level,
            zone: self.zone,
            e_km: self.e_km.div_euclid(k) * k,
            n_km: self.n_km.div_euclid(k) * k,
        }
    }

    /// The 4 × 4 squares of a tile's sub-meshes, west to east, north to
    /// south (`(sx, sk)` with the square's south-west corner): an L1's
    /// level-0 tiles (1 km), an L2's L1 tiles (4 km).
    pub fn sub_squares(&self) -> Vec<((usize, usize), (i32, i32))> {
        let step = self.level.size_km() / 4;
        let mut out = Vec::with_capacity(16);
        for sk in 0..4 {
            for sx in 0..4 {
                out.push((
                    (sx, sk),
                    (
                        self.e_km + sx as i32 * step,
                        self.n_km + self.level.size_km() - (sk as i32 + 1) * step,
                    ),
                ));
            }
        }
        out
    }

    /// The level-0 tile of an L1's sub-square `(sx, sk)`.
    pub fn grid_tile(&self, sx: usize, sk: usize) -> GridTile {
        let step = self.level.size_km() / 4;
        GridTile {
            zone: self.zone,
            e_km: self.e_km + sx as i32 * step,
            n_km: self.n_km + self.level.size_km() - (sk as i32 + 1) * step,
        }
    }

    /// The finer tile of a sub-square `(sx, sk)`: an L2's L1 tile, an
    /// L3's L2 tile (an L1's: its own square, see [`LodName::grid_tile`]).
    pub fn child(&self, sx: usize, sk: usize) -> LodName {
        let level = self.level.finer().unwrap_or(self.level);
        let step = self.level.size_km() / 4;
        LodName {
            level,
            zone: self.zone,
            e_km: self.e_km + sx as i32 * step,
            n_km: self.n_km + self.level.size_km() - (sk as i32 + 1) * step,
        }
    }

    /// The distance from `(e, n)` to the tile's square (m; 0 inside).
    pub fn distance_m(&self, e: f64, n: f64) -> f64 {
        let [w, s, ea, no] = self.rect_m();
        let dx = (w - e).max(e - ea).max(0.0);
        let dy = (s - n).max(n - no).max(0.0);
        dx.hypot(dy)
    }
}

/// The tiles of `level` within `radius` (m) of `(e, n)` in `zone`, nearest
/// first.
pub fn tiles_within(level: Level, zone: UtmZone, e: f64, n: f64, radius: f64) -> Vec<LodName> {
    let s = level.size_m();
    let k = level.size_km();
    let (x0, x1) = (
        ((e - radius) / s).floor() as i32,
        ((e + radius) / s).floor() as i32,
    );
    let (y0, y1) = (
        ((n - radius) / s).floor() as i32,
        ((n + radius) / s).floor() as i32,
    );
    let mut out: Vec<(f64, LodName)> = Vec::new();
    for y in y0..=y1 {
        for x in x0..=x1 {
            let t = LodName {
                level,
                zone,
                e_km: x * k,
                n_km: y * k,
            };
            let d = t.distance_m(e, n);
            if d <= radius {
                out.push((d, t));
            }
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    out.into_iter().map(|(_, t)| t).collect()
}

/// Where a tile's data came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Sources {
    /// From level-0 tiles of a built area.
    pub level0: bool,
    /// From the DEM and land cover outside the built areas.
    pub dem: bool,
}

impl Sources {
    pub fn label(&self) -> &'static str {
        match (self.level0, self.dem) {
            (true, true) => "level0+dem",
            (true, false) => "level0",
            (false, true) => "dem",
            (false, false) => "none",
        }
    }
}

/// One tile of the pyramid (see the module docs).
#[derive(Debug, Clone, PartialEq)]
pub struct LodTile {
    pub name: LodName,
    pub sources: Sources,
    /// `N × N` heights (m), row-major along +z (south); NaN where nothing
    /// covers the vertex (its cells are not drawn).
    pub heights: Vec<f32>,
    /// `RASTER × RASTER` land classes (`LandClass` codes; [`NO_DATA`]:
    /// no land use – the far terrain's plain grass).
    pub classes: Vec<u8>,
    /// `RASTER × RASTER` tree cover density (0 … 100 %, [`NO_DATA`]: not
    /// measured).
    pub density: Vec<u8>,
    /// `RASTER × RASTER` broadleaf share (0 … 100 %, [`NO_DATA`]: none).
    pub broadleaf: Vec<u8>,
    /// Per season of the world's tint maps, `N × N` mean satellite colours
    /// (sRGB) of each vertex's non-water points; empty without maps.
    pub seasons: Vec<Vec<[u8; 3]>>,
    /// `N × N`: whether the vertex has a satellite colour.
    pub satellite: Vec<bool>,
    /// Sea in the tile (water at 0 m): the renderer lays its sea plane.
    pub sea: bool,
    /// Per sub-square (row-major, 4 × 4): how far the finer level's
    /// surface falls below this tile's edges there (m, rounded up; an L2's
    /// against its L1 tiles' 100 m vertices) – the renderer hangs the
    /// sub-mesh's skirts this much deeper, so no crack opens where it
    /// meets a finer square (spec 4.7.4 S-3b). L1: 0.
    pub skirts: [u16; 16],
}

/// The ground at one raster point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ground {
    pub class: u8,
    pub density: u8,
    pub broadleaf: u8,
}

impl Ground {
    pub const NONE: Ground = Ground {
        class: NO_DATA,
        density: NO_DATA,
        broadleaf: NO_DATA,
    };
}

pub const MAGIC: &[u8; 8] = b"OCWLOD01";

impl LodTile {
    /// An empty tile (every vertex without data).
    pub fn empty(name: LodName) -> Self {
        Self {
            name,
            sources: Sources::default(),
            heights: vec![f32::NAN; N * N],
            classes: vec![NO_DATA; RASTER * RASTER],
            density: vec![NO_DATA; RASTER * RASTER],
            broadleaf: vec![NO_DATA; RASTER * RASTER],
            seasons: Vec::new(),
            satellite: vec![false; N * N],
            sea: false,
            skirts: [0; 16],
        }
    }

    pub fn height(&self, i: usize, k: usize) -> f32 {
        self.heights[k * N + i]
    }

    /// The height (m) at easting / northing `(e, n)` of the tile's zone,
    /// bilinear between its vertices; `None` outside the tile or where a
    /// vertex around the point has no data (the globe lays lines without
    /// heights onto its relief by this, spec 3.2.1).
    pub fn height_at(&self, e: f64, n: f64) -> Option<f32> {
        let [w, s, east, north] = self.name.rect_m();
        if !(e >= w && e <= east && n >= s && n <= north) {
            return None;
        }
        let step = self.name.level.spacing_m();
        let fi = ((e - w) / step).clamp(0.0, CELLS as f64);
        let fk = ((north - n) / step).clamp(0.0, CELLS as f64);
        let (i, k) = (
            (fi.floor() as usize).min(CELLS - 1),
            (fk.floor() as usize).min(CELLS - 1),
        );
        let (ti, tk) = ((fi - i as f64) as f32, (fk - k as f64) as f32);
        let h = [
            self.height(i, k),
            self.height(i + 1, k),
            self.height(i, k + 1),
            self.height(i + 1, k + 1),
        ];
        if h.iter().any(|v| v.is_nan()) {
            return None;
        }
        let top = h[0] + (h[1] - h[0]) * ti;
        let bottom = h[2] + (h[3] - h[2]) * ti;
        Some(top + (bottom - top) * tk)
    }

    /// The ground at raster cell `(c, r)`.
    pub fn ground(&self, c: usize, r: usize) -> Ground {
        let j = r * RASTER + c;
        Ground {
            class: self.classes[j],
            density: self.density[j],
            broadleaf: self.broadleaf[j],
        }
    }

    /// Whether any vertex has data.
    pub fn has_data(&self) -> bool {
        self.heights.iter().any(|h| h.is_finite())
    }

    /// The file's bytes:
    ///
    /// ```text
    /// magic "OCWLOD01"
    /// name: u16 length + UTF-8 ("L1/32N/456/5424")
    /// flags u8 (1 level-0, 2 DEM, 4 sea), seasons u8, N u16, RASTER u16
    /// body length u32, then the body deflated:
    ///   heights: N² f32 bit patterns, each the wrapping difference to the
    ///     one before as a zigzag varint (exact; NaN where no data)
    ///   classes, density, broadleaf: RASTER² bytes each
    ///   satellite mask: N² bytes (0 / 1)
    ///   per season N² × 3 sRGB bytes
    /// ```
    pub fn encode(&self) -> Vec<u8> {
        let mut body = Vec::with_capacity(N * N * 3 + RASTER * RASTER * 3);
        let mut prev = 0u32;
        for h in &self.heights {
            let bits = if h.is_nan() {
                f32::NAN.to_bits()
            } else {
                h.to_bits()
            };
            let d = bits.wrapping_sub(prev) as i32;
            prev = bits;
            put_varint(&mut body, ((d << 1) ^ (d >> 31)) as u32);
        }
        body.extend_from_slice(&self.classes);
        body.extend_from_slice(&self.density);
        body.extend_from_slice(&self.broadleaf);
        body.extend(self.satellite.iter().map(|&b| u8::from(b)));
        for s in &self.seasons {
            for c in s {
                body.extend_from_slice(c);
            }
        }
        for d in self.skirts {
            body.extend(d.to_le_bytes());
        }
        let packed = miniz_oxide::deflate::compress_to_vec(&body, 9);
        let name = self.name.name();
        let mut out = Vec::with_capacity(packed.len() + 40);
        out.extend_from_slice(MAGIC);
        out.extend((name.len() as u16).to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.push(
            u8::from(self.sources.level0)
                | (u8::from(self.sources.dem) << 1)
                | (u8::from(self.sea) << 2),
        );
        out.push(self.seasons.len() as u8);
        out.extend((N as u16).to_le_bytes());
        out.extend((RASTER as u16).to_le_bytes());
        out.extend((packed.len() as u32).to_le_bytes());
        out.extend(packed);
        out
    }

    /// Reads [`LodTile::encode`]'s bytes.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        let err = |s: &str| format!("pyramid tile: {s}");
        if bytes.len() < 10 || &bytes[..8] != MAGIC {
            return Err(err("not an OCWLOD01 file"));
        }
        let mut p = 8usize;
        let take = |p: &mut usize, n: usize| -> Result<&[u8], String> {
            let s = bytes
                .get(*p..*p + n)
                .ok_or_else(|| "pyramid tile: cut short".to_string())?;
            *p += n;
            Ok(s)
        };
        let len = u16::from_le_bytes(take(&mut p, 2)?.try_into().unwrap()) as usize;
        let name = std::str::from_utf8(take(&mut p, len)?).map_err(|_| err("name not UTF-8"))?;
        let name = LodName::parse(name).ok_or_else(|| err(&format!("bad name {name:?}")))?;
        let flags = take(&mut p, 1)?[0];
        let seasons = take(&mut p, 1)?[0] as usize;
        let n = u16::from_le_bytes(take(&mut p, 2)?.try_into().unwrap()) as usize;
        let raster = u16::from_le_bytes(take(&mut p, 2)?.try_into().unwrap()) as usize;
        if n != N || raster != RASTER {
            return Err(err(&format!(
                "grid {n} / raster {raster}, not {N} / {RASTER}"
            )));
        }
        let blen = u32::from_le_bytes(take(&mut p, 4)?.try_into().unwrap()) as usize;
        let packed = take(&mut p, blen)?;
        if p != bytes.len() {
            return Err(err("trailing bytes"));
        }
        let want = 5 * N * N + 3 * RASTER * RASTER + seasons * N * N * 3 + 32;
        let body = miniz_oxide::inflate::decompress_to_vec_with_limit(packed, want + N * N * 5)
            .map_err(|e| err(&format!("inflate: {e:?}")))?;
        let mut q = 0usize;
        let mut heights = Vec::with_capacity(N * N);
        let mut prev = 0u32;
        for _ in 0..N * N {
            let z = get_varint(&body, &mut q).ok_or_else(|| err("heights cut short"))?;
            let d = ((z >> 1) as i32) ^ -((z & 1) as i32);
            prev = prev.wrapping_add(d as u32);
            heights.push(f32::from_bits(prev));
        }
        let plane = |q: &mut usize, len: usize| -> Result<Vec<u8>, String> {
            let s = body
                .get(*q..*q + len)
                .ok_or_else(|| "pyramid tile: body cut short".to_string())?;
            *q += len;
            Ok(s.to_vec())
        };
        let classes = plane(&mut q, RASTER * RASTER)?;
        let density = plane(&mut q, RASTER * RASTER)?;
        let broadleaf = plane(&mut q, RASTER * RASTER)?;
        let satellite = plane(&mut q, N * N)?.into_iter().map(|b| b != 0).collect();
        let mut maps = Vec::with_capacity(seasons);
        for _ in 0..seasons {
            let raw = plane(&mut q, N * N * 3)?;
            maps.push(raw.as_chunks::<3>().0.to_vec());
        }
        let mut skirts = [0u16; 16];
        for (d, b) in skirts.iter_mut().zip(plane(&mut q, 32)?.as_chunks::<2>().0) {
            *d = u16::from_le_bytes([b[0], b[1]]);
        }
        if q != body.len() {
            return Err(err("body longer than its planes"));
        }
        Ok(Self {
            name,
            sources: Sources {
                level0: flags & 1 != 0,
                dem: flags & 2 != 0,
            },
            heights,
            classes,
            density,
            broadleaf,
            seasons: maps,
            satellite,
            sea: flags & 4 != 0,
            skirts,
        })
    }
}

fn put_varint(out: &mut Vec<u8>, mut v: u32) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn get_varint(b: &[u8], p: &mut usize) -> Option<u32> {
    let mut v = 0u32;
    for shift in (0..35).step_by(7) {
        let byte = *b.get(*p)?;
        *p += 1;
        v |= u32::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(v);
        }
    }
    None
}
