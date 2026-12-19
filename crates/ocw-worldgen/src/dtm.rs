//! High-resolution DTM grids (spec §4.3, "Regional high-resolution open
//! elevation models"): tiles of a regular grid in a projected CRS, read
//! from GeoTIFF (swissALTI3D, our own 2 m imports) or XYZ text (LGL DGM1),
//! block-averaged to a coarser cell, and written as GeoTIFF. Pure Rust
//! (`tiff` crate, LZW / Deflate).
//!
//! **Layout:** a tile holds `nx × ny` heights (`f32`, NaN = no data), rows
//! from the north; the sample (i, j) is the cell centre at
//! `x0 + (i + ½)·cell`, `y0 − (j + ½)·cell` (GeoTIFF "pixel is area").
//! Tiles of a [`GridLayer`] share the CRS, cell and tile size and sit on
//! one lattice, so a sample has a global index and bilinear sampling
//! crosses tile edges seamlessly.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use crate::crs::Crs;
use crate::dem::DemError;

/// No-data value written into GeoTIFFs (`GDAL_NODATA`).
pub const NODATA: f32 = -9999.0;

/// Coarse coverage cells for the feathering (m).
const COVERAGE_CELL_M: f64 = 50.0;

/// One tile of a projected elevation grid (see the module docs).
#[derive(Debug, Clone, PartialEq)]
pub struct GridTile {
    pub crs: Crs,
    pub cell: f64,
    /// West edge of the first column, north edge of the first row.
    pub x0: f64,
    pub y0: f64,
    pub nx: usize,
    pub ny: usize,
    pub data: Vec<f32>,
}

fn format(msg: impl Into<String>) -> DemError {
    DemError::Format(msg.into())
}

impl GridTile {
    pub fn get(&self, i: usize, j: usize) -> Option<f32> {
        let v = self.data[j * self.nx + i];
        (!v.is_nan()).then_some(v)
    }

    /// (west, south, east, north) of the tile.
    pub fn bounds(&self) -> [f64; 4] {
        [
            self.x0,
            self.y0 - self.ny as f64 * self.cell,
            self.x0 + self.nx as f64 * self.cell,
            self.y0,
        ]
    }

    /// Share of samples with data.
    pub fn valid_fraction(&self) -> f64 {
        let n = self.data.iter().filter(|v| !v.is_nan()).count();
        n as f64 / self.data.len().max(1) as f64
    }

    /// Grown with voids to the enclosing box of whole `size` m tiles (a
    /// partial tile at the edge of a survey, e.g. LGL DGM1 at the Rhine,
    /// becomes a full one; the cell must divide `size`).
    pub fn padded_to(&self, size: f64) -> Self {
        let snap_lo = |v: f64| (v / size + 1e-9).floor() * size;
        let snap_hi = |v: f64| (v / size - 1e-9).ceil() * size;
        let [w, s, e, n] = self.bounds();
        let (x0, y0) = (snap_lo(w), snap_hi(n));
        let nx = ((snap_hi(e) - x0) / self.cell).round() as usize;
        let ny = ((y0 - snap_lo(s)) / self.cell).round() as usize;
        if (nx, ny) == (self.nx, self.ny) {
            return self.clone();
        }
        let (di, dj) = (
            ((self.x0 - x0) / self.cell).round() as usize,
            ((y0 - self.y0) / self.cell).round() as usize,
        );
        let mut data = vec![f32::NAN; nx * ny];
        for j in 0..self.ny {
            let row = &self.data[j * self.nx..(j + 1) * self.nx];
            data[(j + dj) * nx + di..(j + dj) * nx + di + self.nx].copy_from_slice(row);
        }
        Self {
            x0,
            y0,
            nx,
            ny,
            data,
            ..*self
        }
    }

    /// Moved onto the lattice of its cell size (corners at whole multiples
    /// of the cell) by bilinear interpolation, if it is off it. Grids
    /// whose cell *centres* lie on whole multiples (the IGN coverage API
    /// for MDT05: corners at x.5 cells) come out with the cells between
    /// their outer centres, one fewer in each direction. Voids are left
    /// out of the weights; a cell with only voids around it stays a void.
    pub fn on_lattice(&self) -> Self {
        let c = self.cell;
        let off = |v: f64| {
            let f = v / c;
            (f - f.round()).abs() > 1e-6
        };
        if !off(self.x0) && !off(self.y0) {
            return self.clone();
        }
        // The first sample centre (west, north) and the last.
        let (cx0, cy0) = (self.x0 + c / 2.0, self.y0 - c / 2.0);
        let (cx1, cy1) = (
            cx0 + (self.nx - 1) as f64 * c,
            cy0 - (self.ny - 1) as f64 * c,
        );
        let x0 = ((cx0 - c / 2.0) / c - 1e-9).ceil() * c;
        let y0 = ((cy0 + c / 2.0) / c + 1e-9).floor() * c;
        let nx = ((cx1 + c / 2.0 - x0) / c + 1e-9).floor().max(0.0) as usize;
        let ny = ((y0 - (cy1 - c / 2.0)) / c + 1e-9).floor().max(0.0) as usize;
        let mut data = Vec::with_capacity(nx * ny);
        for j in 0..ny {
            let fy = (cy0 - (y0 - (j as f64 + 0.5) * c)) / c;
            let r = (fy.floor().max(0.0) as usize).min(self.ny.saturating_sub(2));
            let ty = (fy - r as f64).clamp(0.0, 1.0);
            for i in 0..nx {
                let fx = (x0 + (i as f64 + 0.5) * c - cx0) / c;
                let q = (fx.floor().max(0.0) as usize).min(self.nx.saturating_sub(2));
                let tx = (fx - q as f64).clamp(0.0, 1.0);
                let (mut sum, mut w) = (0.0f64, 0.0f64);
                for (di, dj, wt) in [
                    (0, 0, (1.0 - tx) * (1.0 - ty)),
                    (1, 0, tx * (1.0 - ty)),
                    (0, 1, (1.0 - tx) * ty),
                    (1, 1, tx * ty),
                ] {
                    let (ii, jj) = ((q + di).min(self.nx - 1), (r + dj).min(self.ny - 1));
                    if let Some(v) = self.get(ii, jj)
                        && wt > 0.0
                    {
                        sum += f64::from(v) * wt;
                        w += wt;
                    }
                }
                data.push(if w > 1e-9 { (sum / w) as f32 } else { f32::NAN });
            }
        }
        Self {
            x0,
            y0,
            nx,
            ny,
            data,
            ..*self
        }
    }

    /// Averaged over `factor × factor` blocks (cell × factor); a block's
    /// voids are left out, a block without data is a void. The tile must
    /// divide evenly.
    pub fn resampled(&self, factor: usize) -> Result<Self, DemError> {
        if factor <= 1 {
            return Ok(self.clone());
        }
        if !self.nx.is_multiple_of(factor) || !self.ny.is_multiple_of(factor) {
            return Err(format(format!(
                "{} × {} samples do not divide into {factor} × {factor} blocks",
                self.nx, self.ny
            )));
        }
        let (nx, ny) = (self.nx / factor, self.ny / factor);
        let mut data = Vec::with_capacity(nx * ny);
        for bj in 0..ny {
            for bi in 0..nx {
                let (mut sum, mut n) = (0.0f64, 0u32);
                for j in bj * factor..(bj + 1) * factor {
                    for v in &self.data[j * self.nx + bi * factor..j * self.nx + (bi + 1) * factor]
                    {
                        if !v.is_nan() {
                            sum += f64::from(*v);
                            n += 1;
                        }
                    }
                }
                data.push(if n > 0 {
                    (sum / f64::from(n)) as f32
                } else {
                    f32::NAN
                });
            }
        }
        Ok(Self {
            cell: self.cell * factor as f64,
            nx,
            ny,
            data,
            ..*self
        })
    }

    /// Parses an XYZ text grid (`x y z` per line, cell centres, any order;
    /// e.g. LGL DGM1 `dgm1_32_E_N_1_bw_YEAR.xyz`). The cell size is the
    /// smallest spacing of the x values; missing points are voids.
    pub fn from_xyz(text: &str, crs: Crs) -> Result<Self, DemError> {
        let mut pts: Vec<[f64; 3]> = Vec::new();
        for (k, line) in text.lines().enumerate() {
            let mut it = line.split_ascii_whitespace();
            let (Some(x), Some(y), Some(z)) = (it.next(), it.next(), it.next()) else {
                if line.trim().is_empty() {
                    continue;
                }
                return Err(format(format!("line {}: expected x y z", k + 1)));
            };
            let num = |s: &str| {
                s.parse::<f64>()
                    .map_err(|e| format(format!("line {}: {s}: {e}", k + 1)))
            };
            pts.push([num(x)?, num(y)?, num(z)?]);
        }
        if pts.len() < 4 {
            return Err(format("an XYZ grid needs at least 4 points"));
        }
        let mut xs: Vec<f64> = pts.iter().map(|p| p[0]).collect();
        xs.sort_by(f64::total_cmp);
        xs.dedup();
        let cell = xs
            .windows(2)
            .map(|w| w[1] - w[0])
            .fold(f64::INFINITY, f64::min);
        if !cell.is_finite() || cell <= 0.0 {
            return Err(format("cannot tell the cell size (one column only)"));
        }
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for p in &pts {
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
        }
        let nx = ((hi[0] - lo[0]) / cell).round() as usize + 1;
        let ny = ((hi[1] - lo[1]) / cell).round() as usize + 1;
        let (x0, y0) = (lo[0] - cell / 2.0, hi[1] + cell / 2.0);
        let mut data = vec![f32::NAN; nx * ny];
        for p in &pts {
            let i = ((p[0] - lo[0]) / cell).round() as usize;
            let j = ((hi[1] - p[1]) / cell).round() as usize;
            data[j * nx + i] = p[2] as f32;
        }
        Ok(Self {
            crs,
            cell,
            x0,
            y0,
            nx,
            ny,
            data,
        })
    }

    pub fn read_xyz(path: &Path, crs: Crs) -> Result<Self, DemError> {
        Self::from_xyz(&std::fs::read_to_string(path)?, crs)
    }

    /// Reads a single-band GeoTIFF (striped or tiled, uncompressed, LZW
    /// or Deflate; integer or float samples) with its georeference:
    /// `ModelPixelScale`, `ModelTiepoint`, the EPSG code of
    /// `ProjectedCSTypeGeoKey` and `GDAL_NODATA`. `crs` overrides a
    /// missing or unknown EPSG code.
    ///
    /// Tiled float images whose strict decoding fails (cloud-optimised
    /// GeoTIFFs with empty "sparse" tiles or LZW tiles without an end code,
    /// e.g. some swissALTI3D 2026 tiles) are decoded tile by tile instead,
    /// missing data as voids, as GDAL does.
    pub fn read_geotiff(path: &Path, crs: Option<Crs>) -> Result<Self, DemError> {
        let bytes = std::fs::read(path)?;
        let mut header = GeoHeader::read(std::io::Cursor::new(&bytes[..]), crs)?;
        match header.read_data() {
            Ok(t) => Ok(t),
            Err(strict) => header
                .read_tiles_lenient(&bytes)
                .map_err(|e| format(format!("{strict}; tile by tile: {e}"))),
        }
    }

    /// Only the georeference of a GeoTIFF (no pixel data): to skip tiles
    /// outside the area being built.
    pub fn peek_geotiff(path: &Path, crs: Option<Crs>) -> Result<GridTile, DemError> {
        let file = std::io::BufReader::new(std::fs::File::open(path)?);
        Ok(GeoHeader::read(file, crs)?.tile)
    }

    /// Writes the tile as a Deflate-compressed float GeoTIFF (pixel is
    /// area, `GDAL_NODATA` −9999), readable by GDAL / QGIS.
    pub fn write_geotiff(&self, path: &Path) -> Result<(), DemError> {
        use tiff::encoder::{Compression, DeflateLevel, TiffEncoder, colortype::Gray32Float};
        use tiff::tags::Tag;
        let err = |e: tiff::TiffError| format(format!("{}: {e}", path.display()));
        let tmp = path.with_extension("tif.part");
        let file = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        let mut enc = TiffEncoder::new(file)
            .map_err(err)?
            .with_compression(Compression::Deflate(DeflateLevel::Balanced));
        let mut img = enc
            .new_image::<Gray32Float>(self.nx as u32, self.ny as u32)
            .map_err(err)?;
        let epsg = u16::try_from(self.crs.epsg()).map_err(|_| format("EPSG code > 65535"))?;
        let e = img.encoder();
        e.write_tag(Tag::ModelPixelScaleTag, &[self.cell, self.cell, 0.0][..])
            .map_err(err)?;
        e.write_tag(
            Tag::ModelTiepointTag,
            &[0.0, 0.0, 0.0, self.x0, self.y0, 0.0][..],
        )
        .map_err(err)?;
        // Version 1.1.0, 3 keys: model type projected, raster type pixel is
        // area, projected CRS = EPSG code.
        e.write_tag(
            Tag::GeoKeyDirectoryTag,
            &[
                1u16, 1, 0, 3, 1024, 0, 1, 1, 1025, 0, 1, 1, 3072, 0, 1, epsg,
            ][..],
        )
        .map_err(err)?;
        e.write_tag(Tag::GdalNodata, "-9999").map_err(err)?;
        let data: Vec<f32> = self
            .data
            .iter()
            .map(|v| if v.is_nan() { NODATA } else { *v })
            .collect();
        img.write_data(&data).map_err(err)?;
        drop(enc);
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

/// A GeoTIFF's georeference, read before the pixel data.
struct GeoHeader<R: std::io::Read + std::io::Seek> {
    decoder: tiff::decoder::Decoder<R>,
    tile: GridTile,
    nodata: Option<f64>,
}

impl<R: std::io::Read + std::io::Seek> GeoHeader<R> {
    fn read(reader: R, crs: Option<Crs>) -> Result<Self, DemError> {
        use tiff::tags::Tag;
        let err = |e: tiff::TiffError| format(format!("GeoTIFF: {e}"));
        let mut d = tiff::decoder::Decoder::new(reader)
            .map_err(err)?
            .with_limits(tiff::decoder::Limits::unlimited());
        let (w, h) = d.dimensions().map_err(err)?;
        let scale = d
            .get_tag_f64_vec(Tag::ModelPixelScaleTag)
            .map_err(|_| format("GeoTIFF without ModelPixelScale"))?;
        let tie = d
            .get_tag_f64_vec(Tag::ModelTiepointTag)
            .map_err(|_| format("GeoTIFF without ModelTiepoint"))?;
        if scale.len() < 2 || tie.len() < 6 {
            return Err(format("GeoTIFF: short ModelPixelScale / ModelTiepoint"));
        }
        if (scale[0] - scale[1]).abs() > 1e-9 * scale[0] {
            return Err(format(format!(
                "GeoTIFF: cells are not square ({} × {})",
                scale[0], scale[1]
            )));
        }
        let keys = d
            .get_tag_u16_vec(Tag::GeoKeyDirectoryTag)
            .unwrap_or_default();
        let key = |id: u16| {
            keys.get(4..)?
                .as_chunks::<4>()
                .0
                .iter()
                .find(|k| k[0] == id && k[1] == 0)
                .map(|k| k[3])
        };
        // A named projected CRS (3072), else a user-defined one (32767)
        // with a known projection (3074, e.g. UTM 28N from the IGN API).
        let named = key(3072)
            .and_then(|c| Crs::from_epsg(u32::from(c)))
            .or_else(|| key(3074).and_then(|c| Crs::from_projection_code(u32::from(c))));
        let crs = match named {
            Some(c) => crs.unwrap_or(c),
            None => crs.ok_or_else(|| {
                format(format!(
                    "GeoTIFF: unsupported or missing projected CRS (EPSG {:?}); give the CRS",
                    key(3072)
                ))
            })?,
        };
        let point = key(1025) == Some(2);
        let cell = scale[0];
        let mut x0 = tie[3] - tie[0] * cell;
        let mut y0 = tie[4] + tie[1] * cell;
        if point {
            x0 -= cell / 2.0;
            y0 += cell / 2.0;
        }
        let nodata = d
            .get_tag_ascii_string(Tag::GdalNodata)
            .ok()
            .and_then(|s| s.trim_matches(char::from(0)).trim().parse::<f64>().ok());
        Ok(Self {
            decoder: d,
            tile: GridTile {
                crs,
                cell,
                x0,
                y0,
                nx: w as usize,
                ny: h as usize,
                data: Vec::new(),
            },
            nodata,
        })
    }

    /// Decodes a tiled single-band `f32` image tile by tile (uncompressed
    /// or LZW, no predictor): empty tiles and short tiles are voids.
    fn read_tiles_lenient(&mut self, bytes: &[u8]) -> Result<GridTile, DemError> {
        use tiff::tags::Tag;
        let d = &mut self.decoder;
        let tag = |d: &mut tiff::decoder::Decoder<R>, t: Tag| d.get_tag_u64_vec(t).ok();
        let one = |v: Option<Vec<u64>>| v.and_then(|v| v.first().copied());
        let compression = one(tag(d, Tag::Compression)).unwrap_or(1);
        let predictor = one(tag(d, Tag::Predictor)).unwrap_or(1);
        let bits = one(tag(d, Tag::BitsPerSample)).unwrap_or(0);
        let format_ = one(tag(d, Tag::SampleFormat)).unwrap_or(1);
        let (Some(tw), Some(th)) = (one(tag(d, Tag::TileWidth)), one(tag(d, Tag::TileLength)))
        else {
            return Err(format("not a tiled image"));
        };
        let offsets = tag(d, Tag::TileOffsets).ok_or_else(|| format("no TileOffsets"))?;
        let counts = tag(d, Tag::TileByteCounts).ok_or_else(|| format("no TileByteCounts"))?;
        if bits != 32 || format_ != 3 || predictor != 1 || !matches!(compression, 1 | 5) {
            return Err(format(format!(
                "only f32 tiles, uncompressed or LZW without predictor (have {bits} bit, format {format_}, compression {compression}, predictor {predictor})"
            )));
        }
        let little = bytes.starts_with(b"II");
        let (tw, th) = (tw as usize, th as usize);
        let mut t = self.tile.clone();
        let across = t.nx.div_ceil(tw);
        t.data = vec![f32::NAN; t.nx * t.ny];
        for (k, (&off, &n)) in offsets.iter().zip(&counts).enumerate() {
            let (ox, oy) = ((k % across) * tw, (k / across) * th);
            if n == 0 || oy >= t.ny {
                continue; // sparse tile: no data
            }
            let raw = bytes
                .get(off as usize..(off + n) as usize)
                .ok_or_else(|| format("tile beyond the end of the file"))?;
            let plain = if compression == 5 {
                lzw_lenient(raw)
            } else {
                raw.to_vec()
            };
            for (i, b) in plain.as_chunks::<4>().0.iter().take(tw * th).enumerate() {
                let (x, y) = (ox + i % tw, oy + i / tw);
                if x < t.nx && y < t.ny {
                    t.data[y * t.nx + x] = if little {
                        f32::from_le_bytes(*b)
                    } else {
                        f32::from_be_bytes(*b)
                    };
                }
            }
        }
        let nodata = self.nodata;
        for v in &mut t.data {
            if nodata.is_some_and(|n| (f64::from(*v) - n).abs() < 1e-6) {
                *v = f32::NAN;
            }
        }
        Ok(t)
    }

    fn read_data(&mut self) -> Result<GridTile, DemError> {
        use tiff::decoder::DecodingResult as D;
        let img = self
            .decoder
            .read_image()
            .map_err(|e| format(format!("GeoTIFF: {e}")))?;
        let raw: Vec<f64> = match img {
            D::F32(v) => v.into_iter().map(f64::from).collect(),
            D::F64(v) => v,
            D::I16(v) => v.into_iter().map(f64::from).collect(),
            D::U16(v) => v.into_iter().map(f64::from).collect(),
            D::I32(v) => v.into_iter().map(f64::from).collect(),
            D::U32(v) => v.into_iter().map(f64::from).collect(),
            _ => return Err(format("GeoTIFF: unsupported sample type")),
        };
        let mut t = self.tile.clone();
        if raw.len() != t.nx * t.ny {
            return Err(format("GeoTIFF: more than one band"));
        }
        let nodata = self.nodata;
        t.data = raw
            .into_iter()
            .map(|v| {
                if v.is_nan() || nodata.is_some_and(|n| (v - n).abs() < 1e-6) {
                    f32::NAN
                } else {
                    v as f32
                }
            })
            .collect();
        Ok(t)
    }
}

/// TIFF LZW (MSB first, early change) that keeps what it decoded when the
/// stream ends without an end code or breaks off.
fn lzw_lenient(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut d = weezl::decode::Decoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8);
    let _ = d.into_vec(&mut out).decode_all(data);
    out
}

/// Tiles of one grid on one lattice (see the module docs), with their
/// coverage for the feathering.
#[derive(Debug, Clone, Default)]
pub struct GridLayer {
    pub crs: Option<Crs>,
    pub cell: f64,
    pub nx: usize,
    pub ny: usize,
    tiles: HashMap<(i64, i64), GridTile>,
    /// Coarse cells per coverage cell side, and the feather width in them.
    block: i64,
    feather: u8,
    /// Distance (coarse cells) to the edge of the coverage, for coarse
    /// cells closer than `feather`; others in a tile count as `feather`.
    edge: HashMap<(i64, i64), u8>,
    finished: bool,
    /// The heights parked on disk (see [`GridLayer::spill_to`]); the tiles
    /// keep only their place then.
    spill: Option<Arc<Spill>>,
    /// The scratch file the tiles go to as they are added, while the
    /// layer is parked from its first tile ([`GridLayer::park_from_start`]).
    parking: Option<Arc<Mutex<SpillWriter>>>,
}

/// The scratch file of a layer parked while its tiles are read: each tile's
/// heights written as it comes, then read back like [`GridLayer::spill_to`]'s.
#[derive(Debug)]
struct SpillWriter {
    file: std::fs::File,
    path: Option<PathBuf>,
    offsets: HashMap<(i64, i64), u64>,
    next: u64,
    uid: u64,
}

/// Opens a scratch file in `dir` for a layer's heights: on Unix without a
/// name from the start (the space is freed with the handle).
fn spill_file(dir: &Path) -> std::io::Result<(std::fs::File, Option<PathBuf>, u64)> {
    let uid = SPILL_UID.fetch_add(1, Ordering::Relaxed);
    let path = dir.join(format!(".ocw-dem-spill-{}-{uid}", std::process::id()));
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)?;
    #[cfg(unix)]
    let path = std::fs::remove_file(&path).map_or(Some(path), |()| None);
    #[cfg(not(unix))]
    let path = Some(path);
    Ok((file, path, uid))
}

/// Tiles of a layer parked from its first tile kept in memory until the
/// caller sets the budget ([`GridLayer::set_cache_tiles`]).
const PARKING_CACHE_TILES: usize = 16;

impl GridLayer {
    pub fn new(like: &GridTile) -> Self {
        Self {
            crs: Some(like.crs),
            cell: like.cell,
            nx: like.nx,
            ny: like.ny,
            ..Self::default()
        }
    }

    pub fn crs(&self) -> Crs {
        self.crs.expect("layer made from a tile")
    }

    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    /// Same CRS, cell and tile size.
    pub fn accepts(&self, t: &GridTile) -> bool {
        self.crs == Some(t.crs)
            && (self.cell - t.cell).abs() < 1e-9
            && self.nx == t.nx
            && self.ny == t.ny
    }

    /// Global index of a tile's first sample.
    fn origin_index(&self, t: &GridTile) -> Option<(i64, i64)> {
        let gi = t.x0 / self.cell;
        let gj = -t.y0 / self.cell;
        ((gi - gi.round()).abs() < 1e-6 && (gj - gj.round()).abs() < 1e-6)
            .then(|| (gi.round() as i64, gj.round() as i64))
    }

    /// Adds a tile (a later tile at the same place replaces the earlier).
    pub fn insert(&mut self, t: GridTile) -> Result<(), DemError> {
        if !self.accepts(&t) {
            return Err(format("tile does not belong to this layer"));
        }
        if self.spill.is_some() {
            return Err(format("tile added to a layer that is parked on disk"));
        }
        let (gi, gj) = self.origin_index(&t).ok_or_else(|| {
            format(format!(
                "tile at {},{} is not on the {} m lattice",
                t.x0, t.y0, self.cell
            ))
        })?;
        let (nx, ny) = (self.nx as i64, self.ny as i64);
        if gi.rem_euclid(nx) != 0 || gj.rem_euclid(ny) != 0 {
            return Err(format(format!(
                "tile at {},{} is not aligned to the {} × {} tile grid",
                t.x0, t.y0, self.nx, self.ny
            )));
        }
        let key = (gi / nx, gj.div_euclid(ny));
        let mut t = t;
        if let Some(w) = &self.parking {
            use std::io::Write;
            let mut w = w.lock().unwrap_or_else(|e| e.into_inner());
            let bytes: Vec<u8> = t
                .data
                .iter()
                .flat_map(|v| v.to_bits().to_le_bytes())
                .collect();
            (&w.file)
                .write_all(&bytes)
                .map_err(|e| format(format!("DEM spill file: {e}")))?;
            // A later tile at the same place replaces the earlier: its
            // heights are written anew, the old ones stay unread.
            let at = w.next;
            w.offsets.insert(key, at);
            w.next += bytes.len() as u64;
            t.data = Vec::new();
        }
        self.tiles.insert(key, t);
        self.finished = false;
        Ok(())
    }

    /// Parks the heights on disk from the first tile on (spec 4.7 *Build
    /// memory*): each tile added is written to a scratch file in `dir` at
    /// once and keeps only its place, so the whole layer never sits in
    /// memory. [`GridLayer::finish`] reads them back through the bounded
    /// cache; the heights are the same bits as in memory. Call on a layer
    /// without tiles.
    pub fn park_from_start(&mut self, dir: &Path) -> std::io::Result<()> {
        if self.parking.is_some() || self.spill.is_some() || !self.tiles.is_empty() {
            return Ok(());
        }
        let (file, path, uid) = spill_file(dir)?;
        self.parking = Some(Arc::new(Mutex::new(SpillWriter {
            file,
            path,
            offsets: HashMap::new(),
            next: 0,
            uid,
        })));
        Ok(())
    }

    /// Ends the writing of a layer parked from its first tile: from here on
    /// its heights are read back as a spilled layer's.
    fn seal_parking(&mut self) {
        let Some(w) = self.parking.take() else {
            return;
        };
        let w = match Arc::try_unwrap(w) {
            Ok(m) => m.into_inner().unwrap_or_else(|e| e.into_inner()),
            Err(_) => panic!("a parked layer shared while its tiles are added"),
        };
        self.spill = Some(Arc::new(Spill {
            file: Some(w.file),
            path: w.path,
            offsets: w.offsets,
            samples: self.nx * self.ny,
            budget: AtomicUsize::new(PARKING_CACHE_TILES),
            uid: w.uid,
            cache: Mutex::default(),
        }));
    }

    /// Keeps at most `cache_tiles` (at least 4) tiles of a parked layer in
    /// memory.
    pub fn set_cache_tiles(&mut self, cache_tiles: usize) {
        if let Some(s) = &self.spill {
            s.budget.store(cache_tiles.max(4), Ordering::Relaxed);
        }
    }

    /// Takes a parked layer's heights back into memory (the same bits).
    pub fn unpark(&mut self) {
        self.seal_parking();
        let Some(s) = self.spill.take() else {
            return;
        };
        for (k, t) in &mut self.tiles {
            t.data = s.tile(*k).to_vec();
        }
    }

    /// The heights of tile `key`: in memory, or read back.
    fn tile_heights(&self, key: (i64, i64), t: &GridTile) -> Arc<[f32]> {
        match &self.spill {
            None => Arc::from(t.data.as_slice()),
            Some(s) => s.tile(key),
        }
    }

    /// The sample with global index (gi, gj).
    pub fn value(&self, gi: i64, gj: i64) -> Option<f32> {
        let (nx, ny) = (self.nx as i64, self.ny as i64);
        let key = (gi.div_euclid(nx), gj.div_euclid(ny));
        let t = self.tiles.get(&key)?;
        let (i, j) = (gi.rem_euclid(nx) as usize, gj.rem_euclid(ny) as usize);
        match &self.spill {
            None => t.get(i, j),
            Some(s) => {
                let v = s.with_tile(key, |d| d[j * self.nx + i]);
                (!v.is_nan()).then_some(v)
            }
        }
    }

    /// Bytes of the heights, in memory or parked on disk.
    pub fn bytes(&self) -> usize {
        self.tiles.len() * self.nx * self.ny * 4
    }

    /// Parks the heights in a scratch file in `dir` and keeps at most
    /// `cache_tiles` tiles (at least 4) in memory, the least recently
    /// used dropped first (spec 4.7 *Build memory*). The heights read back
    /// are the same bits, so every sample stays the same. Call after
    /// [`GridLayer::finish`]; tiles cannot be added afterwards. The file
    /// is deleted when the layer goes (on Unix at once: it has no name).
    pub fn spill_to(&mut self, dir: &Path, cache_tiles: usize) -> std::io::Result<()> {
        use std::io::Write;
        if self.spill.is_some() || self.parking.is_some() || self.tiles.is_empty() {
            return Ok(());
        }
        let (file, path, uid) = spill_file(dir)?;
        let samples = self.nx * self.ny;
        let mut keys: Vec<(i64, i64)> = self.tiles.keys().copied().collect();
        keys.sort_unstable();
        let mut offsets = HashMap::with_capacity(keys.len());
        let mut w = std::io::BufWriter::with_capacity(1 << 20, &file);
        let mut bytes = Vec::with_capacity(samples * 4);
        for (n, k) in keys.iter().enumerate() {
            let t = &self.tiles[k];
            bytes.clear();
            bytes.extend(t.data.iter().flat_map(|v| v.to_bits().to_le_bytes()));
            w.write_all(&bytes)?;
            offsets.insert(*k, (n * samples * 4) as u64);
        }
        w.flush()?;
        drop(w);
        for t in self.tiles.values_mut() {
            t.data = Vec::new();
        }
        self.spill = Some(Arc::new(Spill {
            file: Some(file),
            path,
            offsets,
            samples,
            budget: AtomicUsize::new(cache_tiles.max(4)),
            uid,
            cache: Mutex::default(),
        }));
        Ok(())
    }

    /// Whether the heights are parked on disk.
    pub fn is_spilled(&self) -> bool {
        self.spill.is_some() || self.parking.is_some()
    }

    /// Tiles read back from the scratch file so far (0 when in memory).
    pub fn spill_reads(&self) -> u64 {
        self.spill.as_ref().map_or(0, |s| {
            s.cache.lock().unwrap_or_else(|e| e.into_inner()).reads
        })
    }

    /// Bilinear height at (x, y); voids are left out (their weight goes to
    /// the valid corners). `None` without any valid corner.
    pub fn sample(&self, x: f64, y: f64) -> Option<f64> {
        let fx = x / self.cell - 0.5;
        let fy = -y / self.cell - 0.5;
        let (i, j) = (fx.floor() as i64, fy.floor() as i64);
        let (tx, ty) = (fx - i as f64, fy - j as f64);
        let mut sum = 0.0;
        let mut weight = 0.0;
        let mut any = None;
        for (di, dj, w) in [
            (0, 0, (1.0 - tx) * (1.0 - ty)),
            (1, 0, tx * (1.0 - ty)),
            (0, 1, (1.0 - tx) * ty),
            (1, 1, tx * ty),
        ] {
            if let Some(v) = self.value(i + di, j + dj) {
                let v = f64::from(v);
                sum += v * w;
                weight += w;
                any.get_or_insert(v);
            }
        }
        if weight > 1e-12 {
            Some(sum / weight)
        } else {
            any
        }
    }

    fn coarse_of(&self, gi: i64, gj: i64) -> (i64, i64) {
        (gi.div_euclid(self.block), gj.div_euclid(self.block))
    }

    fn has_tile_for_coarse(&self, c: (i64, i64)) -> bool {
        let (gi, gj) = (c.0 * self.block, c.1 * self.block);
        let (nx, ny) = (self.nx as i64, self.ny as i64);
        self.tiles
            .contains_key(&(gi.div_euclid(nx), gj.div_euclid(ny)))
    }

    /// Computes the coverage distances: coarse cells (about 50 m) with a
    /// void, or next to a missing tile, are the edge.
    pub fn finish(&mut self, feather_m: f64) {
        // A layer parked from its first tile is read back from here on;
        // one spilled after finishing cannot be finished again.
        self.seal_parking();
        assert!(
            self.spill.is_none() || !self.finished,
            "finish a layer before spilling it"
        );
        self.block = ((COVERAGE_CELL_M / self.cell).round() as i64).max(1);
        self.feather = ((feather_m / (self.block as f64 * self.cell)).ceil() as u8).max(1);
        self.edge.clear();
        let b = self.block;
        let mut queue = VecDeque::new();
        // Coarse cells with a void.
        for (&(ti, tj), t) in &self.tiles {
            let data = self.tile_heights((ti, tj), t);
            let get = |i: usize, j: usize| {
                let v = data[j * self.nx + i];
                (!v.is_nan()).then_some(v)
            };
            let (gi0, gj0) = (ti * self.nx as i64, tj * self.ny as i64);
            let (ci0, cj0) = self.coarse_of(gi0, gj0);
            let (ci1, cj1) = self.coarse_of(gi0 + self.nx as i64 - 1, gj0 + self.ny as i64 - 1);
            for cj in cj0..=cj1 {
                for ci in ci0..=ci1 {
                    let void = (cj * b..(cj + 1) * b).any(|gj| {
                        (ci * b..(ci + 1) * b).any(|gi| {
                            let (li, lj) = (gi - gi0, gj - gj0);
                            if li < 0 || lj < 0 || li >= t.nx as i64 || lj >= t.ny as i64 {
                                // Belongs to the neighbouring tile.
                                return self.value(gi, gj).is_none();
                            }
                            get(li as usize, lj as usize).is_none()
                        })
                    });
                    if void && self.edge.insert((ci, cj), 0).is_none() {
                        queue.push_back((ci, cj));
                    }
                }
            }
        }
        // Coarse cells next to a missing tile: distance 1.
        let keys: Vec<(i64, i64)> = self.tiles.keys().copied().collect();
        for (ti, tj) in keys {
            let (gi0, gj0) = (ti * self.nx as i64, tj * self.ny as i64);
            let (ci0, cj0) = self.coarse_of(gi0, gj0);
            let (ci1, cj1) = self.coarse_of(gi0 + self.nx as i64 - 1, gj0 + self.ny as i64 - 1);
            for cj in cj0..=cj1 {
                for ci in ci0..=ci1 {
                    if self.edge.contains_key(&(ci, cj)) {
                        continue;
                    }
                    let outside = [(1, 0), (-1, 0), (0, 1), (0, -1)]
                        .iter()
                        .any(|(di, dj)| !self.has_tile_for_coarse((ci + di, cj + dj)));
                    if outside {
                        self.edge.insert((ci, cj), 1);
                        queue.push_back((ci, cj));
                    }
                }
            }
        }
        // Breadth-first inwards up to the feather width.
        while let Some(c) = queue.pop_front() {
            let d = self.edge[&c];
            if d + 1 >= self.feather {
                continue;
            }
            for (di, dj) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let n = (c.0 + di, c.1 + dj);
                if self.has_tile_for_coarse(n) && !self.edge.contains_key(&n) {
                    self.edge.insert(n, d + 1);
                    queue.push_back(n);
                }
            }
        }
        self.finished = true;
    }

    fn coarse_distance(&self, c: (i64, i64)) -> f64 {
        if !self.has_tile_for_coarse(c) {
            return 0.0;
        }
        f64::from(*self.edge.get(&c).unwrap_or(&self.feather))
    }

    /// How much this layer counts at (x, y): 1 inside its coverage, down
    /// to 0 at its edge over the feather width (smoothstep); without
    /// [`GridLayer::finish`] 1 wherever there is a tile.
    pub fn weight(&self, x: f64, y: f64) -> f64 {
        let gi = (x / self.cell).floor() as i64;
        let gj = (-y / self.cell).floor() as i64;
        if !self.finished {
            let (nx, ny) = (self.nx as i64, self.ny as i64);
            return f64::from(u8::from(
                self.tiles
                    .contains_key(&(gi.div_euclid(nx), gj.div_euclid(ny))),
            ));
        }
        // Bilinear over the coarse cell centres.
        let size = self.block as f64 * self.cell;
        let fx = x / size - 0.5;
        let fy = -y / size - 0.5;
        let (i, j) = (fx.floor() as i64, fy.floor() as i64);
        let (tx, ty) = (fx - i as f64, fy - j as f64);
        let d = self.coarse_distance((i, j)) * (1.0 - tx) * (1.0 - ty)
            + self.coarse_distance((i + 1, j)) * tx * (1.0 - ty)
            + self.coarse_distance((i, j + 1)) * (1.0 - tx) * ty
            + self.coarse_distance((i + 1, j + 1)) * tx * ty;
        let t = (d / f64::from(self.feather)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
}

/// Numbers the spill files, so the threads' recent tiles of one never
/// answer for another.
static SPILL_UID: AtomicU64 = AtomicU64::new(0);

/// Tiles each thread keeps at hand without taking the cache's lock (a
/// sample's four corners can lie in four tiles).
const RECENT: usize = 4;

type RecentTile = Option<(u64, (i64, i64), Arc<[f32]>)>;

thread_local! {
    static RECENT_TILES: RefCell<(usize, [RecentTile; RECENT])> =
        const { RefCell::new((0, [None, None, None, None])) };
}

/// The heights of a [`GridLayer`] in a scratch file, with a bounded cache
/// of the tiles read back (least recently used dropped first).
#[derive(Debug)]
struct Spill {
    file: Option<std::fs::File>,
    /// The file's name while it has one (not on Unix), deleted on drop.
    path: Option<PathBuf>,
    offsets: HashMap<(i64, i64), u64>,
    samples: usize,
    budget: AtomicUsize,
    uid: u64,
    cache: Mutex<SpillCache>,
}

/// A tile's heights read back, and when it was last used.
type CachedTile = (Arc<[f32]>, u64);

#[derive(Debug, Default)]
struct SpillCache {
    /// Tile → (heights, last use).
    tiles: HashMap<(i64, i64), CachedTile>,
    clock: u64,
    reads: u64,
}

impl Spill {
    /// `f` on the heights of tile `key` (which must be in the file).
    fn with_tile<R>(&self, key: (i64, i64), f: impl FnOnce(&[f32]) -> R) -> R {
        let recent = RECENT_TILES.with(|r| {
            r.borrow()
                .1
                .iter()
                .flatten()
                .find(|(u, k, _)| *u == self.uid && *k == key)
                .map(|(_, _, d)| Arc::clone(d))
        });
        let data = recent.unwrap_or_else(|| {
            let d = self.tile(key);
            RECENT_TILES.with(|r| {
                let mut r = r.borrow_mut();
                let n = r.0;
                r.1[n] = Some((self.uid, key, Arc::clone(&d)));
                r.0 = (n + 1) % RECENT;
            });
            d
        });
        f(&data)
    }

    /// The heights of tile `key`: from the cache, else read from the file.
    fn tile(&self, key: (i64, i64)) -> Arc<[f32]> {
        let lock = || self.cache.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut c = lock();
            c.clock += 1;
            let now = c.clock;
            if let Some((d, used)) = c.tiles.get_mut(&key) {
                *used = now;
                return Arc::clone(d);
            }
        }
        let mut bytes = vec![0u8; self.samples * 4];
        read_at(
            self.file.as_ref().expect("open"),
            &mut bytes,
            self.offsets[&key],
        )
        .expect("DEM spill file: read back");
        let data: Arc<[f32]> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_bits(u32::from_le_bytes(*b)))
            .collect();
        let mut c = lock();
        c.reads += 1;
        c.clock += 1;
        let now = c.clock;
        if let Some((d, used)) = c.tiles.get_mut(&key) {
            // Another thread read it meanwhile.
            *used = now;
            return Arc::clone(d);
        }
        while c.tiles.len() >= self.budget.load(Ordering::Relaxed) {
            let oldest = c
                .tiles
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(k, _)| *k)
                .expect("a full cache");
            c.tiles.remove(&oldest);
        }
        c.tiles.insert(key, (Arc::clone(&data), now));
        data
    }
}

impl Drop for Spill {
    fn drop(&mut self) {
        drop(self.file.take());
        if let Some(p) = &self.path {
            let _ = std::fs::remove_file(p);
        }
    }
}

#[cfg(unix)]
fn read_at(file: &std::fs::File, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buf, offset)
}

#[cfg(windows)]
fn read_at(file: &std::fs::File, mut buf: &mut [u8], mut offset: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        match file.seek_read(buf, offset)? {
            0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            n => {
                buf = &mut buf[n..];
                offset += n as u64;
            }
        }
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn read_at(file: &std::fs::File, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
    use std::io::{Read, Seek};
    let mut f = file;
    f.seek(std::io::SeekFrom::Start(offset))?;
    f.read_exact(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    const UTM: Crs = Crs::UtmNorth(32);

    /// A tile of the plane z = 0.01·x + 0.02·y − c (slope in both axes).
    fn plane(x0: f64, y0: f64, cell: f64, n: usize, c: f64) -> GridTile {
        let mut data = Vec::new();
        for j in 0..n {
            for i in 0..n {
                let x = x0 + (i as f64 + 0.5) * cell;
                let y = y0 - (j as f64 + 0.5) * cell;
                data.push((0.01 * x + 0.02 * y - c) as f32);
            }
        }
        GridTile {
            crs: UTM,
            cell,
            x0,
            y0,
            nx: n,
            ny: n,
            data,
        }
    }

    /// The IGN coverage API (MDT05, Canary Islands) delivers cell centres
    /// on whole multiples of 5 m, corners half a cell off: moved onto the
    /// lattice by bilinear interpolation (exact on a plane), one cell
    /// fewer each way; tiles on the lattice stay as they are.
    #[test]
    fn grids_off_the_lattice_are_moved_onto_it() {
        let t = plane(1000.0 - 2.5, 2000.0 + 2.5, 5.0, 5, 0.0);
        let l = t.on_lattice();
        assert_eq!(
            (l.x0, l.y0, l.nx, l.ny, l.cell),
            (1000.0, 2000.0, 4, 4, 5.0)
        );
        let want = plane(1000.0, 2000.0, 5.0, 4, 0.0);
        for (a, b) in l.data.iter().zip(&want.data) {
            assert!((a - b).abs() < 1e-4, "{a} vs {b}");
        }
        let on = plane(1000.0, 2000.0, 5.0, 4, 0.0);
        assert_eq!(on.on_lattice(), on);
        // Voids: their weight goes to the valid neighbours; a cell with
        // only voids around it stays a void.
        let mut v = t.clone();
        v.data[0] = f32::NAN;
        let lv = v.on_lattice();
        assert!(lv.data[0].is_finite() && lv.data[1..] == l.data[1..]);
        let mut all = t.clone();
        for k in [0, 1, 5, 6] {
            all.data[k] = f32::NAN;
        }
        assert!(all.on_lattice().data[0].is_nan());
        // 2 km of 401 centres (350000 … 352000) become 400 cells.
        let big = GridTile {
            crs: Crs::UtmNorth(28),
            cell: 5.0,
            x0: 349_997.5,
            y0: 3_132_002.5,
            nx: 401,
            ny: 401,
            data: vec![10.0; 401 * 401],
        };
        let b = big.on_lattice();
        assert_eq!((b.x0, b.y0, b.nx, b.ny), (350_000.0, 3_132_000.0, 400, 400));
        assert_eq!(b.bounds(), [350_000.0, 3_130_000.0, 352_000.0, 3_132_000.0]);
    }

    #[test]
    fn xyz_grids_are_read_like_lgl_dgm1() {
        // Rows from the north, x fastest, cell centres at .5, CRLF.
        let mut text = String::new();
        for y in [1001.5, 1000.5] {
            for x in [2000.5, 2001.5, 2002.5] {
                text += &format!("{x:.2} {y:.2} {:.2}\r\n", x - 2000.0 + 10.0 * (y - 1000.0));
            }
        }
        let t = GridTile::from_xyz(&text, UTM).unwrap();
        assert_eq!(
            (t.nx, t.ny, t.cell, t.x0, t.y0),
            (3, 2, 1.0, 2000.0, 1002.0)
        );
        assert_eq!(t.get(0, 0), Some(15.5));
        assert_eq!(t.get(2, 1), Some(7.5));
        assert!(GridTile::from_xyz("1 2\n", UTM).is_err());
        // A missing point is a void.
        let gap: String = text.lines().skip(1).map(|l| format!("{l}\n")).collect();
        let t = GridTile::from_xyz(&gap, UTM).unwrap();
        assert_eq!(t.get(0, 0), None);
        assert!((t.valid_fraction() - 5.0 / 6.0).abs() < 1e-9);
    }

    #[test]
    fn partial_tiles_are_padded_to_whole_tiles() {
        // Regression: DGM1 tiles at the Rhine hold 645 × 1000 points and
        // could not be averaged to 2 m (odd width) or joined to a layer.
        let mut text = String::new();
        for y in [5_347_999.5, 5_347_998.5] {
            for x in [402_355.5, 402_356.5, 402_357.5] {
                text += &format!("{x} {y} 140.0\n");
            }
        }
        let t = GridTile::from_xyz(&text, UTM).unwrap().padded_to(10.0);
        assert_eq!((t.x0, t.y0, t.nx, t.ny), (402_350.0, 5_348_000.0, 10, 10));
        assert_eq!(t.get(5, 0), Some(140.0));
        assert_eq!(t.get(0, 0), None);
        assert!(t.resampled(2).is_ok());
        let again = t.padded_to(10.0);
        assert_eq!(
            (again.x0, again.nx, again.ny),
            (t.x0, t.nx, t.ny),
            "already whole"
        );
    }

    #[test]
    fn block_means_keep_a_plane_and_skip_voids() {
        let t = plane(425_000.0, 5_303_000.0, 1.0, 8, 110_000.0);
        let r = t.resampled(2).unwrap();
        assert_eq!((r.nx, r.ny, r.cell), (4, 4, 2.0));
        // The mean of a plane is the plane at the block centre.
        let want = 0.01 * (425_000.0 + 1.0) + 0.02 * (5_303_000.0 - 1.0) - 110_000.0;
        assert!((f64::from(r.get(0, 0).unwrap()) - want).abs() < 1e-2);
        let mut v = t.clone();
        v.data[0] = f32::NAN;
        v.data[1] = f32::NAN;
        v.data[8] = f32::NAN;
        v.data[9] = f32::NAN;
        assert_eq!(v.resampled(2).unwrap().get(0, 0), None);
        assert!(t.resampled(3).is_err());
    }

    #[test]
    fn geotiffs_round_trip_with_their_georeference() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.tif");
        let mut t = plane(2_764_000.0, 1_218_000.0, 2.0, 16, 52_000.0);
        t.crs = Crs::Lv95;
        t.data[5] = f32::NAN;
        t.write_geotiff(&path).unwrap();
        let back = GridTile::read_geotiff(&path, None).unwrap();
        assert_eq!(
            (back.crs, back.cell, back.x0, back.y0, back.nx, back.ny),
            (Crs::Lv95, 2.0, 2_764_000.0, 1_218_000.0, 16, 16)
        );
        assert_eq!(back.get(5, 0), None);
        assert_eq!(back.data[6], t.data[6]);
        let peek = GridTile::peek_geotiff(&path, None).unwrap();
        assert!(peek.data.is_empty() && peek.nx == 16);
        assert_eq!(
            peek.bounds(),
            [2_764_000.0, 1_217_968.0, 2_764_032.0, 1_218_000.0]
        );
        // Not a TIFF.
        std::fs::write(&path, b"nope").unwrap();
        assert!(GridTile::read_geotiff(&path, None).is_err());
    }

    #[test]
    fn lzw_without_an_end_code_keeps_its_data() {
        // Regression: some swissALTI3D 2026 COG tiles ended without the LZW
        // end code ("no lzw end code found") and were skipped.
        let plain: Vec<u8> = (0..4000u32).map(|i| (i * 7 % 251) as u8).collect();
        let mut enc = weezl::encode::Encoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8);
        let full = enc.encode(&plain).unwrap();
        assert_eq!(lzw_lenient(&full), plain);
        // Cut off the end code (and the last code or two).
        let cut = lzw_lenient(&full[..full.len() - 3]);
        assert!(
            cut.len() > plain.len() - 40 && plain.starts_with(&cut),
            "{}",
            cut.len()
        );
    }

    #[test]
    fn layers_sample_bilinearly_across_tile_edges() {
        let c = 106_000.0;
        let mut l = GridLayer::new(&plane(0.0, 0.0, 2.0, 10, c));
        for (x0, y0) in [
            (1000.0, 5_300_020.0),
            (1020.0, 5_300_020.0),
            (1000.0, 5_300_000.0),
        ] {
            l.insert(plane(x0, y0, 2.0, 10, c)).unwrap();
        }
        assert_eq!(l.len(), 3);
        let f = |x: f64, y: f64| 0.01 * x + 0.02 * y - c;
        // Inside a tile, across the vertical and the horizontal tile edge.
        for (x, y) in [
            (1005.3, 5_300_013.7),
            (1020.4, 5_300_011.0),
            (1007.0, 5_300_000.2),
        ] {
            let v = l.sample(x, y).unwrap();
            assert!((v - f(x, y)).abs() < 0.05, "{x},{y}: {v} vs {}", f(x, y));
        }
        assert_eq!(l.sample(5000.0, 5_300_010.0), None);
        // Off the lattice or the tile grid: refused.
        assert!(l.insert(plane(1001.0, 5_300_020.0, 2.0, 10, c)).is_err());
        assert!(l.insert(plane(1010.0, 5_300_020.0, 2.0, 10, c)).is_err());
        assert!(l.insert(plane(1040.0, 5_300_020.0, 1.0, 20, c)).is_err());
    }

    #[test]
    fn the_weight_fades_out_towards_the_edge_of_the_coverage() {
        // 10 × 10 tiles of 100 m (cell 10 m), one hole in the middle tile.
        let mut l = GridLayer::new(&plane(0.0, 0.0, 10.0, 10, 0.0));
        for ti in 0..10 {
            for tj in 0..10 {
                let mut t = plane(f64::from(ti) * 100.0, -f64::from(tj) * 100.0, 10.0, 10, 0.0);
                if (ti, tj) == (5, 5) {
                    t.data[55] = f32::NAN;
                }
                l.insert(t).unwrap();
            }
        }
        l.finish(200.0);
        // Deep inside: full weight; at the outer edge: none; next to the
        // void: none; in between rising.
        assert_eq!(l.weight(250.0, -250.0), 1.0);
        assert!(l.weight(1.0, -500.0) < 0.1);
        assert!(l.weight(555.0, -555.0) < 0.15);
        let (a, b) = (l.weight(30.0, -500.0), l.weight(130.0, -500.0));
        assert!(0.0 < a && a < b && b <= 1.0, "{a} {b}");
        assert_eq!(l.weight(-50.0, -500.0), 0.0);
    }

    /// A layer of 6 × 5 tiles of 50 m (cell 5 m) with distinct heights
    /// and a few voids, finished.
    fn spill_layer() -> GridLayer {
        let mut l = GridLayer::new(&plane(0.0, 0.0, 5.0, 10, 0.0));
        for ti in 0..6i32 {
            for tj in 0..5i32 {
                let mut t = plane(f64::from(ti) * 50.0, -f64::from(tj) * 50.0, 5.0, 10, 0.0);
                for (k, v) in t.data.iter_mut().enumerate() {
                    *v += (k as f32 * 0.37 + (ti * 7 + tj) as f32).sin() * 3.1;
                }
                if (ti + tj) % 4 == 0 {
                    t.data[((ti * 13 + tj) % 100) as usize] = f32::NAN;
                }
                l.insert(t).unwrap();
            }
        }
        l.finish(20.0);
        l
    }

    /// Sample points over the layer and a bit beyond, in a scattered order.
    fn spill_points() -> Vec<(f64, f64)> {
        (0..4000u64)
            .map(|k| {
                let h = k.wrapping_mul(0x9E37_79B9_7F4A_7C15);
                let x = (h % 3200) as f64 * 0.1 - 10.0;
                let y = -(((h >> 20) % 2700) as f64 * 0.1 - 10.0);
                (x, y)
            })
            .collect()
    }

    #[test]
    fn spilled_layers_sample_the_same_bits_with_a_small_cache() {
        let mut l = spill_layer();
        let pts = spill_points();
        let want: Vec<(Option<u64>, u64)> = pts
            .iter()
            .map(|&(x, y)| (l.sample(x, y).map(f64::to_bits), l.weight(x, y).to_bits()))
            .collect();
        let dir = tempfile::tempdir().unwrap();
        // A cache of 4 of the 30 tiles: tiles are dropped and read again.
        l.spill_to(dir.path(), 4).unwrap();
        assert!(l.is_spilled());
        assert!(
            l.tiles.values().all(|t| t.data.is_empty()),
            "heights left memory"
        );
        let got: Vec<(Option<u64>, u64)> = pts
            .iter()
            .map(|&(x, y)| (l.sample(x, y).map(f64::to_bits), l.weight(x, y).to_bits()))
            .collect();
        assert_eq!(got, want);
        let reads = l.spill_reads();
        assert!(reads > 30, "tiles were evicted and read again: {reads}");
        {
            let c = l.spill.as_ref().unwrap().cache.lock().unwrap();
            assert!(c.tiles.len() <= 4, "the cache stays in its budget");
        }
        // From several threads at once: the same answers.
        std::thread::scope(|s| {
            for t in 0..4 {
                let (l, pts, want) = (&l, &pts, &want);
                s.spawn(move || {
                    for (k, &(x, y)) in pts.iter().enumerate().skip(t).step_by(3) {
                        assert_eq!(l.sample(x, y).map(f64::to_bits), want[k].0);
                    }
                });
            }
        });
        // No tiles can be added to a parked layer.
        assert!(l.insert(plane(300.0, 0.0, 5.0, 10, 0.0)).is_err());
        // The scratch file has no name on Unix and is gone with the layer.
        #[cfg(unix)]
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        drop(l);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    /// The tiles of [`spill_layer`], in the order it adds them.
    fn spill_tiles() -> Vec<GridTile> {
        let mut out = Vec::new();
        for ti in 0..6i32 {
            for tj in 0..5i32 {
                let mut t = plane(f64::from(ti) * 50.0, -f64::from(tj) * 50.0, 5.0, 10, 0.0);
                for (k, v) in t.data.iter_mut().enumerate() {
                    *v += (k as f32 * 0.37 + (ti * 7 + tj) as f32).sin() * 3.1;
                }
                if (ti + tj) % 4 == 0 {
                    t.data[((ti * 13 + tj) % 100) as usize] = f32::NAN;
                }
                out.push(t);
            }
        }
        out
    }

    /// A layer parked from its first tile (spec 4.7 *Build memory*: the
    /// box's heights never all in memory) samples and weighs the same bits
    /// as one kept in memory, a tile added twice included (the later one
    /// counts), and goes back into memory unchanged.
    #[test]
    fn layers_parked_while_read_sample_the_same_bits() {
        let mut want_layer = spill_layer();
        let mut doubled = plane(100.0, -50.0, 5.0, 10, 1.0);
        doubled.data[7] = f32::NAN;
        want_layer.insert(doubled.clone()).unwrap();
        want_layer.finish(20.0);
        let pts = spill_points();
        let bits = |l: &GridLayer| -> Vec<(Option<u64>, u64)> {
            pts.iter()
                .map(|&(x, y)| (l.sample(x, y).map(f64::to_bits), l.weight(x, y).to_bits()))
                .collect()
        };
        let want = bits(&want_layer);
        let dir = tempfile::tempdir().unwrap();
        let tiles = spill_tiles();
        let mut l = GridLayer::new(&tiles[0]);
        l.park_from_start(dir.path()).unwrap();
        for t in tiles {
            l.insert(t).unwrap();
        }
        l.insert(doubled).unwrap();
        assert!(l.is_spilled());
        assert!(
            l.tiles.values().all(|t| t.data.is_empty()),
            "no heights in memory"
        );
        l.finish(20.0);
        l.set_cache_tiles(4);
        assert_eq!(bits(&l), want);
        assert!(l.spill_reads() > 30, "read back through the small cache");
        // Back into memory: the same.
        l.unpark();
        assert!(!l.is_spilled());
        assert_eq!(bits(&l), want);
        #[cfg(unix)]
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    /// A DEM parked while read keeps its grids parked above the cache size
    /// and takes them back into memory below it.
    #[test]
    fn a_dem_parked_while_read_keeps_them_parked_only_above_the_cache_size() {
        use crate::dem::Dem;
        let dir = tempfile::tempdir().unwrap();
        for (cache, parked) in [(usize::MAX, false), (30 * 100 * 4 / 3, true)] {
            let mut dem = Dem::default();
            dem.park_while_reading(dir.path());
            for t in spill_tiles() {
                dem.add_grid(t).unwrap();
            }
            assert!(dem.grids[0].is_spilled());
            dem.finish();
            assert_eq!(dem.spill_grids(dir.path(), cache).unwrap(), parked);
            assert_eq!(dem.grids[0].is_spilled(), parked);
            let l = &dem.grids[0];
            assert_eq!(
                l.sample(123.4, -77.7).map(f64::to_bits),
                spill_layer().sample(123.4, -77.7).map(f64::to_bits)
            );
            if parked {
                assert_eq!(l.spill.as_ref().unwrap().budget.load(Ordering::Relaxed), 10);
            }
        }
    }

    #[test]
    fn a_dem_parks_its_grids_only_above_the_cache_size() {
        use crate::dem::Dem;
        let mut dem = Dem::default();
        dem.grids.push(spill_layer());
        let bytes = dem.grid_bytes();
        assert_eq!(bytes, 30 * 100 * 4);
        let dir = tempfile::tempdir().unwrap();
        assert!(!dem.spill_grids(dir.path(), bytes).unwrap(), "fits: stays");
        assert!(!dem.grids[0].is_spilled());
        assert!(dem.spill_grids(dir.path(), bytes / 3).unwrap());
        assert!(dem.grids[0].is_spilled());
        assert_eq!(
            dem.grids[0]
                .spill
                .as_ref()
                .unwrap()
                .budget
                .load(Ordering::Relaxed),
            10
        );
    }
}
