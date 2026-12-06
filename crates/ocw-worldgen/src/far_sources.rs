//! The far view's sources outside the built areas (spec 4.7.4 S-3b): a DEM
//! (SRTM 1″ `.hgt` tiles, [`crate::dem`]) and ESA WorldCover's 10 m land
//! cover (GeoTIFF tiles of 3° × 3°, read chunk by chunk), as a
//! [`GroundSource`] for the pyramid's builder ([`ocw_world::lod::build`]).
//!
//! - **Heights** from the DEM; at sea (WorldCover's water where the DEM has
//!   no tile, or water at or below 1 m) the builder's carved sea floor,
//!   −2 m, so the renderer's sea plane covers it as on the level-0 tiles.
//! - **Land class** from WorldCover ([`class_of_worldcover`]); no forest
//!   density or broadleaf share (not measured: the renderer takes the
//!   class's default tree cover) and no seasonal tint maps.
//! - **Not covered** (`None`): land without a DEM tile, or no WorldCover
//!   tile at the point.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ocw_world::geo::UtmZone;
use ocw_world::landuse::LandClass;
use ocw_world::lod::build::GroundSource;
use ocw_world::lod::{Ground, NO_DATA, Sources};

use crate::dem::Dem;

/// The builder's sea floor (m): below the sea plane.
pub const SEA_FLOOR_M: f32 = -2.0;

/// WorldCover's class → the far terrain's land class (`None`: no data).
/// Bare ground above 1,500 m is rock (the Alps' and the Teide's), below
/// it bare (sand, quarries).
pub fn class_of_worldcover(code: u8, height_m: Option<f32>) -> Option<LandClass> {
    Some(match code {
        10 | 95 => LandClass::Forest,
        20 => LandClass::Scrub,
        30 | 100 => LandClass::Meadow,
        40 => LandClass::Farmland,
        50 => LandClass::Residential,
        60 => {
            if height_m.is_some_and(|h| h > 1500.0) {
                LandClass::Rock
            } else {
                LandClass::Bare
            }
        }
        70 => LandClass::Glacier,
        80 => LandClass::Water,
        90 => LandClass::Wetland,
        _ => return None,
    })
}

/// One WorldCover tile: `ESA_WorldCover_10m_2021_v200_N45E006_Map.tif`
/// covers 45 – 48 N, 6 – 9 E at 1/12,000° per pixel.
pub struct CoverTile {
    pub south: i32,
    pub west: i32,
    path: PathBuf,
}

/// Pixels per degree of WorldCover.
pub const COVER_PX_PER_DEG: f64 = 12_000.0;

impl CoverTile {
    /// The tile of a file named like WorldCover's (`…_N45E006_Map.tif`).
    pub fn from_path(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_str()?;
        // The `_N45E006_` part.
        let part = name
            .split('_')
            .find(|p| p.len() == 7 && crate::dem::parse_tile_name(p).is_some())?;
        let (south, west) = crate::dem::parse_tile_name(part)?;
        Some(Self {
            south,
            west,
            path: path.to_path_buf(),
        })
    }

    pub fn contains(&self, lat: f64, lon: f64) -> bool {
        lat >= f64::from(self.south)
            && lat < f64::from(self.south + 3)
            && lon >= f64::from(self.west)
            && lon < f64::from(self.west + 3)
    }
}

/// The WorldCover tiles of a folder.
pub fn cover_tiles(dir: &Path) -> Result<Vec<CoverTile>, String> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let p = e.map_err(|e| e.to_string())?.path();
        if p.extension().is_some_and(|x| x == "tif")
            && let Some(t) = CoverTile::from_path(&p)
        {
            out.push(t);
        }
    }
    out.sort_by_key(|t| (t.south, t.west));
    Ok(out)
}

/// An open WorldCover tile with its decoded chunks (kept up to a count).
/// The chunks are decoded here (Deflate or LZW, with or without the
/// horizontal predictor): WorldCover's files are palette images, which the
/// `tiff` crate does not decode.
struct OpenCover {
    file: File,
    width: u32,
    height: u32,
    /// Chunk width and height (tiles, or strips of rows).
    chunk: (u32, u32),
    offsets: Vec<u64>,
    counts: Vec<u64>,
    compression: u64,
    predictor: u64,
    chunks: HashMap<u32, Arc<Vec<u8>>>,
    order: Vec<u32>,
    warned: bool,
}

/// Chunks kept decoded per tile (WorldCover's are 1,024² bytes).
const KEEP_CHUNKS: usize = 96;

impl OpenCover {
    fn open(path: &Path) -> Result<Self, String> {
        use tiff::tags::Tag;
        let err = |e: tiff::TiffError| format!("{}: {e}", path.display());
        let f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut d = tiff::decoder::Decoder::new(BufReader::new(f))
            .map_err(err)?
            .with_limits(tiff::decoder::Limits::unlimited());
        let (width, height) = d.dimensions().map_err(err)?;
        let one = |d: &mut tiff::decoder::Decoder<BufReader<File>>, t: Tag| {
            d.get_tag_u64_vec(t).ok().and_then(|v| v.first().copied())
        };
        let bits = one(&mut d, Tag::BitsPerSample).unwrap_or(8);
        let spp = one(&mut d, Tag::SamplesPerPixel).unwrap_or(1);
        if bits != 8 || spp != 1 {
            return Err(format!(
                "{}: {bits}-bit, {spp} samples per pixel (WorldCover is 8-bit, one band)",
                path.display()
            ));
        }
        let compression = one(&mut d, Tag::Compression).unwrap_or(1);
        let predictor = one(&mut d, Tag::Predictor).unwrap_or(1);
        let (chunk, offsets, counts) =
            match (one(&mut d, Tag::TileWidth), one(&mut d, Tag::TileLength)) {
                (Some(w), Some(h)) => (
                    (w as u32, h as u32),
                    d.get_tag_u64_vec(Tag::TileOffsets).map_err(err)?,
                    d.get_tag_u64_vec(Tag::TileByteCounts).map_err(err)?,
                ),
                _ => {
                    let rows = one(&mut d, Tag::RowsPerStrip).unwrap_or(u64::from(height)) as u32;
                    (
                        (width, rows.min(height)),
                        d.get_tag_u64_vec(Tag::StripOffsets).map_err(err)?,
                        d.get_tag_u64_vec(Tag::StripByteCounts).map_err(err)?,
                    )
                }
            };
        if !matches!(compression, 1 | 5 | 8 | 32946) || !matches!(predictor, 1 | 2) {
            return Err(format!(
                "{}: compression {compression}, predictor {predictor} not read",
                path.display()
            ));
        }
        Ok(Self {
            file: File::open(path).map_err(|e| format!("{}: {e}", path.display()))?,
            width,
            height,
            chunk,
            offsets,
            counts,
            compression,
            predictor,
            chunks: HashMap::new(),
            order: Vec::new(),
            warned: false,
        })
    }

    /// Chunk `idx` decoded (`chunk.0 × chunk.1` bytes).
    fn decode(&mut self, idx: u32) -> Result<Vec<u8>, String> {
        use std::io::{Read, Seek, SeekFrom};
        let (off, n) = (
            *self.offsets.get(idx as usize).ok_or("no such chunk")?,
            *self.counts.get(idx as usize).ok_or("no such chunk")?,
        );
        let (w, h) = (self.chunk.0 as usize, self.chunk.1 as usize);
        if n == 0 {
            return Ok(vec![0; w * h]);
        }
        let mut raw = vec![0u8; n as usize];
        self.file
            .seek(SeekFrom::Start(off))
            .and_then(|_| self.file.read_exact(&mut raw))
            .map_err(|e| e.to_string())?;
        let mut plain = match self.compression {
            1 => raw,
            5 => {
                let mut out = Vec::new();
                let mut d = weezl::decode::Decoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8);
                let _ = d.into_vec(&mut out).decode_all(&raw);
                out
            }
            _ => miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&raw, w * h + 16)
                .map_err(|e| format!("inflate: {e:?}"))?,
        };
        plain.resize(w * h, 0);
        if self.predictor == 2 {
            for row in plain.chunks_mut(w) {
                for x in 1..row.len() {
                    row[x] = row[x].wrapping_add(row[x - 1]);
                }
            }
        }
        Ok(plain)
    }

    fn pixel(&mut self, x: u32, y: u32) -> Option<u8> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let across = self.width.div_ceil(self.chunk.0);
        let (cx, cy) = (x / self.chunk.0, y / self.chunk.1);
        let idx = cy * across + cx;
        let data = match self.chunks.get(&idx) {
            Some(d) => d.clone(),
            None => {
                let d = match self.decode(idx) {
                    Ok(v) => Arc::new(v),
                    Err(e) => {
                        if !self.warned {
                            self.warned = true;
                            eprintln!("warning: WorldCover chunk {idx}: {e}");
                        }
                        return None;
                    }
                };
                if self.order.len() >= KEEP_CHUNKS {
                    let old = self.order.remove(0);
                    self.chunks.remove(&old);
                }
                self.order.push(idx);
                self.chunks.insert(idx, d.clone());
                d
            }
        };
        let (lx, ly) = (x - cx * self.chunk.0, y - cy * self.chunk.1);
        data.get((ly * self.chunk.0 + lx) as usize).copied()
    }
}

/// The DEM and WorldCover as a ground source (see the module docs). Not
/// `Sync`: each builder thread makes its own over the shared DEM.
pub struct DemGround<'a> {
    dem: &'a Dem,
    covers: &'a [CoverTile],
    open: RefCell<HashMap<usize, OpenCover>>,
}

impl<'a> DemGround<'a> {
    pub fn new(dem: &'a Dem, covers: &'a [CoverTile]) -> Self {
        Self {
            dem,
            covers,
            open: RefCell::new(HashMap::new()),
        }
    }

    /// WorldCover's code at (lat, lon); `None` without a tile there.
    pub fn cover(&self, lat: f64, lon: f64) -> Option<u8> {
        let i = self.covers.iter().position(|t| t.contains(lat, lon))?;
        let t = &self.covers[i];
        let mut open = self.open.borrow_mut();
        if let std::collections::hash_map::Entry::Vacant(v) = open.entry(i) {
            match OpenCover::open(&t.path) {
                Ok(o) => {
                    v.insert(o);
                }
                Err(e) => {
                    eprintln!("warning: {e}");
                    return None;
                }
            }
        }
        let o = open.get_mut(&i)?;
        let x = ((lon - f64::from(t.west)) * COVER_PX_PER_DEG).floor() as u32;
        let y = ((f64::from(t.south + 3) - lat) * COVER_PX_PER_DEG).floor() as u32;
        o.pixel(x, y)
    }

    fn at(&self, zone: UtmZone, e: f64, n: f64) -> (Option<f32>, Option<u8>) {
        let (lat, lon) = zone.inverse(e, n);
        let h = self.dem.elevation(lat, lon).map(|h| h as f32);
        (h, self.cover(lat, lon))
    }
}

/// Whether a point is sea: WorldCover's water (or no data inside a
/// tile) where the DEM has nothing, or water at or below 1 m.
fn is_sea(h: Option<f32>, cover: Option<u8>) -> bool {
    match (h, cover) {
        (None, Some(80) | Some(0)) => true,
        // The DEM's sea (its tiles over the ocean are 0 m or below).
        (Some(h), Some(80) | Some(0)) => h <= 1.0,
        _ => false,
    }
}

impl GroundSource for DemGround<'_> {
    fn height(&self, zone: UtmZone, e: f64, n: f64) -> Option<f32> {
        let (h, c) = self.at(zone, e, n);
        if is_sea(h, c) {
            return Some(SEA_FLOOR_M);
        }
        h
    }

    fn ground(&self, zone: UtmZone, e: f64, n: f64) -> Option<Ground> {
        let (h, c) = self.at(zone, e, n);
        let c = c?;
        let class = if is_sea(h, Some(c)) {
            LandClass::Water
        } else {
            h?;
            class_of_worldcover(c, h)?
        };
        Some(Ground {
            class: class as u8,
            density: NO_DATA,
            broadleaf: NO_DATA,
        })
    }

    fn kind(&self) -> Sources {
        Sources {
            level0: false,
            dem: true,
        }
    }
}

/// The SRTM tiles of a folder (`N47E008.hgt`), read.
pub fn read_hgt_dir(dir: &Path) -> Result<Dem, String> {
    let mut tiles = Vec::new();
    for e in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let p = e.map_err(|e| e.to_string())?.path();
        if p.extension().is_some_and(|x| x == "hgt") {
            tiles.push(crate::dem::HgtTile::read(&p).map_err(|e| format!("{}: {e}", p.display()))?);
        }
    }
    if tiles.is_empty() {
        return Err(format!("{}: no .hgt tiles", dir.display()));
    }
    Ok(Dem::from_hgt(tiles))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worldcover_classes_and_the_sea() {
        assert_eq!(
            class_of_worldcover(10, Some(800.0)),
            Some(LandClass::Forest)
        );
        assert_eq!(class_of_worldcover(40, None), Some(LandClass::Farmland));
        assert_eq!(class_of_worldcover(60, Some(3000.0)), Some(LandClass::Rock));
        assert_eq!(class_of_worldcover(60, Some(200.0)), Some(LandClass::Bare));
        assert_eq!(
            class_of_worldcover(70, Some(3500.0)),
            Some(LandClass::Glacier)
        );
        assert_eq!(class_of_worldcover(80, Some(0.0)), Some(LandClass::Water));
        assert_eq!(class_of_worldcover(0, None), None);
        // The sea: water where the DEM has no tile, or at sea level.
        assert!(is_sea(None, Some(80)));
        assert!(is_sea(Some(0.0), Some(80)));
        assert!(!is_sea(Some(450.0), Some(80)), "a lake in the hills");
        assert!(!is_sea(None, None), "nothing known");
        assert!(!is_sea(Some(0.0), Some(40)));
        assert!(
            is_sea(Some(-30.0), Some(0)),
            "the DEM's ocean without land cover"
        );
    }

    #[test]
    fn worldcover_tiles_are_named_by_their_south_west_corner() {
        let t = CoverTile::from_path(Path::new("/x/ESA_WorldCover_10m_2021_v200_N27W018_Map.tif"))
            .unwrap();
        assert_eq!((t.south, t.west), (27, -18));
        assert!(t.contains(28.27, -16.64), "the Teide");
        assert!(!t.contains(30.0, -16.0));
        assert!(CoverTile::from_path(Path::new("/x/other.tif")).is_none());
    }

    /// A tiny tiled 8-bit GeoTIFF read chunk by chunk.
    #[test]
    fn a_tiled_cover_file_is_read_by_its_chunks() {
        use tiff::encoder::{TiffEncoder, colortype::Gray8};
        let dir = tempfile::tempdir().unwrap();
        let p = dir
            .path()
            .join("ESA_WorldCover_10m_2021_v200_N45E006_Map.tif");
        let (w, h) = (64u32, 48u32);
        let data: Vec<u8> = (0..w * h).map(|i| ((i % w) / 8 * 10 + 10) as u8).collect();
        {
            let f = std::fs::File::create(&p).unwrap();
            let mut enc = TiffEncoder::new(f).unwrap();
            enc.write_image::<Gray8>(w, h, &data).unwrap();
        }
        let mut o = OpenCover::open(&p).unwrap();
        for (x, y) in [(0, 0), (17, 3), (63, 47), (40, 20)] {
            assert_eq!(o.pixel(x, y), Some(data[(y * w + x) as usize]), "{x},{y}");
        }
        assert_eq!(o.pixel(64, 0), None);
        // Deflate with the horizontal predictor, as WorldCover's COGs.
        let q = dir
            .path()
            .join("ESA_WorldCover_10m_2021_v200_N48E006_Map.tif");
        {
            use tiff::encoder::Compression;
            use tiff::encoder::compression::DeflateLevel;
            use tiff::tags::Predictor;
            let f = std::fs::File::create(&q).unwrap();
            let mut enc = TiffEncoder::new(f)
                .unwrap()
                .with_compression(Compression::Deflate(DeflateLevel::Balanced))
                .with_predictor(Predictor::Horizontal);
            enc.write_image::<Gray8>(w, h, &data).unwrap();
        }
        let mut o = OpenCover::open(&q).unwrap();
        for (x, y) in [(0, 0), (17, 3), (63, 47), (40, 20), (5, 33)] {
            assert_eq!(o.pixel(x, y), Some(data[(y * w + x) as usize]), "{x},{y}");
        }
    }
}
