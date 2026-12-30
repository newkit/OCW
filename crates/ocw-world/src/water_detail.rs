//! Optional WDET v1. A tile owns complete replacements for a sparse set of
//! terrain cells. Their water uses the same horizontal triangles. The
//! original terrain, area water and WATR remain intact for other readers.
//! Coordinates are metres from the corner of the tile, including when a
//! streamed tile is moved into the current drawing frame.
//!
//! Little endian: version u8, tile count u32. Each record starts with
//! key x,z (i32), payload bytes (u32), then one raw DEFLATE stream.
//! Unwanted records can be skipped without inflation. The output is
//! bounded independently of the size declared in the record header.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::package::{Bytes, TileKey, WorldPackage};

pub const TAG: &[u8; 4] = b"WDET";
pub(crate) const VERSION: u8 = 1;
/// Limit the decoded record, and allow for DEFLATE's overhead on an
/// incompressible input in the wire limit.
pub const MAX_BYTES: usize = 8 << 20;
pub(crate) const MAX_RECORD_BYTES: usize = MAX_BYTES + MAX_BYTES / 16;
pub type Details = BTreeMap<TileKey, Arc<WaterTile>>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vertex {
    /// Local x, bed elevation, local z.
    pub bed: [f32; 3],
    pub level: f32,
    /// Downstream velocity for the visual effect, in m/s.
    pub flow: [f32; 2],
    pub station_m: f32,
    /// Distance from shore, positive under water.
    pub shore_m: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Surface {
    Bank = 0,
    Pond = 1,
    Stream = 2,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Face {
    pub indices: [u32; 3],
    pub surface: Surface,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cell {
    /// Suppress the grid's old water here, including its shore apron.
    pub replace_area: bool,
    pub faces: Vec<Face>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WaterTile {
    pub size_m: f32,
    pub vertices: Vec<Vertex>,
    /// Ground cell number, z * (samples - 1) + x.
    pub cells: BTreeMap<u32, Cell>,
    /// (Line index in this tile, index of first point of the span).
    pub replaced: BTreeSet<[u32; 2]>,
}

/// A stream's bed, banks, stones, colour and current fade over this length
/// into the plain ribbon it goes on as (m).
pub const TAPER_M: f32 = 10.0;

/// The current of a last row whose stream goes on as a ribbon for a few
/// metres only, up to its next bed (m/s; [`WaterTile::run_on`]). Too slow to
/// be drawn as a current.
const RUN_ON_FLOW: f32 = 1e-3;

/// Where the detailed streams of a tile end: the points of their last rows,
/// which carry no current ([`WaterTile::ends`]).
#[derive(Clone, Debug, Default)]
pub struct Ends {
    at: Vec<[f32; 2]>,
    /// Those where the stream soon has a bed again.
    run_on: Vec<[f32; 2]>,
}

fn fade<'a>(at: impl Iterator<Item = &'a [f32; 2]>, x: f32, z: f32) -> f32 {
    let near = at
        .map(|p| (p[0] - x).powi(2) + (p[1] - z).powi(2))
        .fold(f32::INFINITY, f32::min);
    let t = (near.sqrt() / TAPER_M).min(1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Ends {
    /// How much of the banks and the current shows at (x, z): 0 at an end,
    /// 1 from [`TAPER_M`] on. A pond has no ends.
    pub fn shows(&self, x: f32, z: f32) -> f32 {
        fade(self.at.iter().chain(&self.run_on), x, z)
    }

    /// How much of the clear colour shows at (x, z): it fades out only where
    /// the stream stays plain, not before a short break.
    pub fn colour(&self, x: f32, z: f32) -> f32 {
        fade(self.at.iter(), x, z)
    }

    /// Whether the run that ends at (x, z) goes on in its colour.
    pub fn runs_on(&self, x: f32, z: f32) -> bool {
        self.run_on
            .iter()
            .any(|p| (p[0] - x).hypot(p[1] - z) < 0.05)
    }
}

/// A point on a complete replacement cell, in metres.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Sample {
    pub bed: f32,
    pub level: Option<f32>,
    pub replace_area: bool,
}

impl WaterTile {
    /// The points of the streams' last rows: every other point of their
    /// surface has a current, only the row that meets the plain ribbon rests.
    fn end_points(&self) -> BTreeSet<u32> {
        self.cells
            .values()
            .flat_map(|c| &c.faces)
            .filter(|f| f.surface == Surface::Stream)
            .flat_map(|f| f.indices)
            .filter(|&i| {
                let [x, z] = self.vertices[i as usize].flow;
                x.hypot(z) < 2.0 * RUN_ON_FLOW
            })
            .collect()
    }

    /// The ends of the detailed streams.
    pub fn ends(&self) -> Ends {
        let mut out = Ends::default();
        for i in self.end_points() {
            let v = &self.vertices[i as usize];
            let to = if v.flow == [0.0; 2] {
                &mut out.at
            } else {
                &mut out.run_on
            };
            to.push([v.bed[0], v.bed[2]]);
        }
        out
    }

    /// Marks the row that ends at local (x, z), `half` metres to each side:
    /// the stream has a bed again after a short break.
    pub fn run_on(&mut self, x: f32, z: f32, half: f32) {
        for i in self.end_points() {
            let v = &mut self.vertices[i as usize];
            if (v.bed[0] - x).hypot(v.bed[2] - z) <= half + 0.05 {
                v.flow = [RUN_ON_FLOW, 0.0];
            }
        }
    }

    /// Whether water lies at local (x, z) or within `r` metres of it (the
    /// foot of a trunk, the rim of a patch on the ground).
    pub fn wet(&self, samples: u32, x: f32, z: f32, r: f32) -> bool {
        let at = |x, z| {
            self.sample(samples as usize, x, z)
                .is_some_and(|s| s.level.is_some())
        };
        at(x, z)
            || (r > 0.0 && {
                // Rings half a metre apart: no brook slips in between.
                let rings = (r / 0.5).ceil();
                (1..=rings as u32).any(|ring| {
                    let r = r * ring as f32 / rings;
                    (0..8).any(|i| {
                        let (s, c) = (i as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
                        at(x + c * r, z + s * r)
                    })
                })
            })
    }

    /// Whether any water lies in the box from `lo` to `hi` (local x, z), by
    /// the boxes of its faces.
    pub fn wet_box(&self, samples: u32, lo: [f32; 2], hi: [f32; 2]) -> bool {
        let n = samples.saturating_sub(1).max(1);
        let step = self.size_m / n as f32;
        let cell = |v: f32| ((v / step).max(0.0) as u32).min(n - 1);
        (cell(lo[1])..=cell(hi[1])).any(|k| {
            (cell(lo[0])..=cell(hi[0]))
                .filter_map(|i| self.cells.get(&(k * n + i)))
                .flat_map(|c| &c.faces)
                .filter(|f| f.surface != Surface::Bank)
                .any(|f| {
                    let v = f.indices.map(|i| self.vertices[i as usize].bed);
                    [(0, 0), (2, 1)].iter().all(|&(axis, dim)| {
                        let v = v.map(|p| p[axis]);
                        v.iter().any(|&x| x > lo[dim]) && v.iter().any(|&x| x < hi[dim])
                    })
                })
        })
    }

    /// Interpolate exactly the faces used for drawing. Lighting, object
    /// placement and the builder's inspection use the same local bed.
    pub fn sample(&self, n: usize, x: f32, z: f32) -> Option<Sample> {
        let n = n.checked_sub(1)? as u32;
        let s = self.size_m / n as f32;
        if x < 0. || z < 0. || x >= self.size_m || z >= self.size_m {
            return None;
        }
        let cell = self.cells.get(&((z / s) as u32 * n + (x / s) as u32))?;
        let p = glam::DVec2::new(f64::from(x), f64::from(z));
        for face in &cell.faces {
            let v = face.indices.map(|i| self.vertices[i as usize]);
            let [a, b, c] = v.map(|v| glam::DVec2::new(f64::from(v.bed[0]), f64::from(v.bed[2])));
            let area = (b - a).perp_dot(c - a);
            let u = (p - a).perp_dot(c - a) / area;
            let w = (b - a).perp_dot(p - a) / area;
            if u.min(w).min(1. - u - w) >= -1e-8 {
                let at = |[a, b, c]: [f32; 3]| a + (b - a) * u as f32 + (c - a) * w as f32;
                return Some(Sample {
                    bed: at(v.map(|v| v.bed[1])),
                    level: (face.surface != Surface::Bank).then(|| at(v.map(|v| v.level))),
                    replace_area: cell.replace_area,
                });
            }
        }
        None
    }

    /// Approximate decoded size for the resident tile budget, including
    /// allocation capacity and an allowance for tree nodes.
    pub fn resident_bytes(&self) -> u64 {
        let n = size_of::<Self>()
            + self.vertices.capacity() * size_of::<Vertex>()
            + self
                .cells
                .values()
                .map(|c| size_of::<Cell>() + 24 + c.faces.capacity() * size_of::<Face>())
                .sum::<usize>()
            + self.replaced.len() * 24;
        n as u64
    }

    /// Exact uncompressed payload bytes, excluding the key and length.
    pub fn bytes(&self) -> usize {
        16 + 32 * self.vertices.len()
            + self.replaced.len() * 8
            + self
                .cells
                .values()
                .map(|c| 9 + 13 * c.faces.len())
                .sum::<usize>()
    }

    /// Check once at generation and decode. A broken replacement must not
    /// be capable of punching a hole in the fallback terrain.
    pub fn check(&self, samples: u32) -> Result<(), String> {
        let n = samples
            .checked_sub(1)
            .filter(|n| (1..=65535).contains(n))
            .ok_or("invalid WDET grid")?;
        if self.cells.is_empty()
            || self.bytes() > MAX_BYTES
            || !self.size_m.is_finite()
            || self.size_m <= 0.
        {
            return Err("invalid WDET tile".into());
        }
        let step = f64::from(self.size_m) / f64::from(n);
        for v in &self.vertices {
            if !v
                .bed
                .into_iter()
                .chain(v.flow)
                .chain([v.level, v.station_m, v.shore_m])
                .all(f32::is_finite)
                || v.flow[0].hypot(v.flow[1]) > 10.
                || v.bed[1].abs() > 12_000.
                || v.level.abs() > 12_000.
            {
                return Err("invalid WDET vertex".into());
            }
        }
        let mut wet = false;
        // Reuse one buffer for the whole tile. Neighbouring faces
        // normally give us pairs of opposite half-edges.
        let mut edges = Vec::new();
        for (&key, cell) in &self.cells {
            if key >= n * n || cell.faces.is_empty() {
                return Err("invalid WDET cell".into());
            }
            let x = f64::from(key % n) * step;
            let z = f64::from(key / n) * step;
            let mut area = 0.;
            edges.clear();
            for face in &cell.faces {
                let mut p = [[0.; 2]; 3];
                for (i, dst) in face.indices.iter().zip(&mut p) {
                    let v = self.vertices.get(*i as usize).ok_or("invalid WDET index")?;
                    let [dx, h, dz] = v.bed;
                    let a = f64::from(dx) - x;
                    let b = f64::from(dz) - z;
                    if a.min(b) < -0.0001 || a.max(b) > step + 0.0001 {
                        return Err("WDET vertex outside cell".into());
                    }
                    if face.surface != Surface::Bank {
                        wet = true;
                        if !(0.0..=3.0).contains(&(v.level - h)) {
                            return Err("invalid WDET depth".into());
                        }
                    }
                    *dst = [a, b];
                }
                let [a, b, c] = p;
                let twice = (b[1] - a[1]) * (c[0] - a[0]) - (c[1] - a[1]) * (b[0] - a[0]);
                if twice <= 0. {
                    return Err("invalid WDET winding".into());
                }
                area += 0.5 * twice;
                let [a, b, c] = face.indices;
                for (u, v) in [(a, b), (b, c), (c, a)] {
                    // Both indices were bounds checked above. A record
                    // fits at most MAX_BYTES / 32 vertices, so the low
                    // word has room for a direction bit as well.
                    let pair = (u64::from(u.min(v)) << 32) | (u64::from(u.max(v)) << 1);
                    edges.push(pair | u64::from(u > v));
                }
            }
            // In an oriented tiling every interior edge occurs once each
            // way. Area alone would accept a doubled half and a hole.
            edges.sort_unstable();
            for pair in edges.chunk_by(|a, b| a >> 1 == b >> 1) {
                let edge = match pair {
                    [a, b] if a != b => continue,
                    [one] => *one,
                    _ => return Err("duplicate WDET edge".into()),
                };
                let p = self.vertices[(edge >> 32) as usize].bed;
                let q = self.vertices[((edge as u32) >> 1) as usize].bed;
                let boundary = |dim: usize, base: f64| {
                    let v = f64::from(p[dim]) - base;
                    p[dim] == q[dim] && (v.abs() < 0.0001 || (v - step).abs() < 0.0001)
                };
                if !boundary(0, x) && !boundary(2, z) {
                    return Err("open WDET edge".into());
                }
            }
            if (area - step * step).abs() > 0.0001 * step * step {
                return Err("incomplete WDET cell".into());
            }
        }
        if !wet {
            return Err("empty WDET surface".into());
        }
        Ok(())
    }

    /// All dependent line spans must still exist on the same tile.
    pub fn of(pkg: &WorldPackage, key: TileKey) -> Option<&Self> {
        let w = pkg.look.water_detail.get(&key)?;
        let lines = pkg
            .look
            .water_lines
            .as_ref()
            .and_then(|l| l.tiles.get(&key));
        (w.size_m == pkg.tile_size_m
            && w.replaced.iter().all(|&[line, span]| {
                lines
                    .and_then(|l| l.get(line as usize))
                    .is_some_and(|l| (span as usize) < l.points.len().saturating_sub(1))
            }))
        .then_some(w)
    }

    fn write(&self, out: &mut Vec<u8>) {
        out.extend(self.size_m.to_le_bytes());
        out.extend((self.vertices.len() as u32).to_le_bytes());
        for v in &self.vertices {
            for x in v
                .bed
                .into_iter()
                .chain([v.level])
                .chain(v.flow)
                .chain([v.station_m, v.shore_m])
            {
                out.extend(x.to_le_bytes());
            }
        }
        out.extend((self.cells.len() as u32).to_le_bytes());
        for (k, c) in &self.cells {
            out.extend(k.to_le_bytes());
            out.push(u8::from(c.replace_area));
            out.extend((c.faces.len() as u32).to_le_bytes());
            for f in &c.faces {
                out.push(f.surface as u8);
                for i in f.indices {
                    out.extend(i.to_le_bytes());
                }
            }
        }
        out.extend((self.replaced.len() as u32).to_le_bytes());
        for [line, span] in &self.replaced {
            out.extend(line.to_le_bytes());
            out.extend(span.to_le_bytes());
        }
    }

    fn read(b: &[u8], samples: u32) -> Result<Self, String> {
        let mut r = Bytes::new(b);
        let mut tile = WaterTile {
            size_m: r.f32()?,
            ..Self::default()
        };
        let count = r.u32()? as usize;
        if count > (b.len() - r.position()) / 32 {
            return Err("invalid WDET vertex count".into());
        }
        tile.vertices.reserve_exact(count);
        for _ in 0..count {
            tile.vertices.push(Vertex {
                bed: [r.f32()?, r.f32()?, r.f32()?],
                level: r.f32()?,
                flow: [r.f32()?, r.f32()?],
                station_m: r.f32()?,
                shore_m: r.f32()?,
            });
        }
        for _ in 0..r.u32()? {
            let k = r.u32()?;
            let replace_area = match r.u8()? {
                0 => false,
                1 => true,
                _ => return Err("invalid WDET mask".into()),
            };
            let count = r.u32()? as usize;
            if count > (b.len() - r.position()) / 13 {
                return Err("invalid WDET face count".into());
            }
            let mut faces = Vec::with_capacity(count);
            for _ in 0..count {
                let surface = match r.u8()? {
                    0 => Surface::Bank,
                    1 => Surface::Pond,
                    2 => Surface::Stream,
                    _ => return Err("invalid WDET surface".into()),
                };
                faces.push(Face {
                    indices: [r.u32()?, r.u32()?, r.u32()?],
                    surface,
                });
            }
            if faces.is_empty()
                || tile
                    .cells
                    .insert(
                        k,
                        Cell {
                            replace_area,
                            faces,
                        },
                    )
                    .is_some()
            {
                return Err("invalid WDET cell record".into());
            }
        }
        for _ in 0..r.u32()? {
            if !tile.replaced.insert([r.u32()?, r.u32()?]) {
                return Err("duplicate WDET span".into());
            }
        }
        r.finish("WDET record")?;
        tile.check(samples)?;
        Ok(tile)
    }
}

pub(crate) fn write(tiles: &Details) -> Vec<u8> {
    let mut out = vec![VERSION];
    out.extend((tiles.len() as u32).to_le_bytes());
    for (key, tile) in tiles {
        out.extend(key.x.to_le_bytes());
        out.extend(key.z.to_le_bytes());
        let mut raw = Vec::with_capacity(tile.bytes());
        tile.write(&mut raw);
        debug_assert_eq!(raw.len(), tile.bytes());
        let compressed = miniz_oxide::deflate::compress_to_vec(&raw, 6);
        out.extend((compressed.len() as u32).to_le_bytes());
        out.extend(compressed);
    }
    out
}

pub(crate) fn read(b: &[u8], samples: u32) -> Result<Details, String> {
    let mut r = Bytes::new(b);
    let mut tiles = Details::new();
    if r.u8()? != VERSION {
        return Ok(tiles);
    }
    for _ in 0..r.u32()? {
        let key = TileKey {
            x: r.i32()?,
            z: r.i32()?,
        };
        let size = r.u32()? as usize;
        if size > MAX_RECORD_BYTES {
            return Err("oversized WDET record".into());
        }
        let raw = miniz_oxide::inflate::decompress_to_vec_with_limit(r.take(size)?, MAX_BYTES)
            .map_err(|_| "invalid or oversized WDET data")?;
        let tile = WaterTile::read(&raw, samples)?;
        if tiles.insert(key, Arc::new(tile)).is_some() {
            return Err("duplicate WDET tile".into());
        }
    }
    r.finish("WDET section")?;
    Ok(tiles)
}

#[cfg(test)]
pub(crate) fn fixture(size_m: f32, samples: u32) -> Arc<WaterTile> {
    let step = size_m / (samples - 1) as f32;
    let vertices = [[0., 0.], [step, 0.], [0., step], [step, step]]
        .map(|[x, z]| Vertex {
            bed: [x, 10., z],
            level: 10.25,
            flow: [0., 0.],
            station_m: 0.,
            shore_m: 0.5,
        })
        .to_vec();
    let faces = [[0, 2, 1], [1, 2, 3]]
        .map(|indices| Face {
            indices,
            surface: Surface::Pond,
        })
        .to_vec();
    Arc::new(WaterTile {
        size_m,
        vertices,
        cells: BTreeMap::from([(
            0,
            Cell {
                replace_area: true,
                faces,
            },
        )]),
        replaced: BTreeSet::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const KEY: TileKey = TileKey { x: 5, z: -2 };

    #[test]
    fn a_wide_patch_finds_a_narrow_brook_between_its_centre_and_its_rim() {
        // Half a metre of water at the corner of the tile.
        let tile = fixture(10., 21);
        assert!(tile.wet(21, 0.2, 0.2, 0.));
        assert!(!tile.wet(21, 2., 0.25, 0.));
        assert!(!tile.wet(21, 2., 0.25, 1.));
        assert!(tile.wet(21, 2., 0.25, 1.8));
        assert!(tile.wet(21, 2., 0.25, 3.5));
    }

    #[test]
    fn records_are_bounded_versioned_and_cut_on_whole_tiles() {
        let detail = fixture(1000., 201);
        let tiles = Details::from([
            (KEY, detail.clone()),
            (TileKey { x: 6, z: -2 }, detail.clone()),
        ]);
        let mut b = write(&tiles);
        assert!(b.len() < 5 + 2 * (12 + detail.bytes()));
        assert_eq!(read(&b, 201).unwrap(), tiles);
        for n in 0..b.len() {
            assert!(read(&b[..n], 201).is_err());
        }
        let mut filter = crate::package::TileRecordFilter::new(*TAG, BTreeSet::from([KEY]));
        for part in b.chunks(3) {
            filter.push(part).unwrap();
        }
        let cut = filter.finish().unwrap();
        assert_eq!(read(&cut, 201).unwrap(), Details::from([(KEY, detail)]));
        b[0] = 255;
        assert!(read(&b, 201).unwrap().is_empty());
        let mut filter = crate::package::TileRecordFilter::new(*TAG, BTreeSet::from([KEY]));
        filter.push(&[255, 0, 0]).unwrap();
        filter.push(&[1, 2, 3]).unwrap();
        assert!(read(&filter.finish().unwrap(), 201).unwrap().is_empty());
        b[0] = VERSION;
        b[13..17].copy_from_slice(&u32::MAX.to_le_bytes());
        let mut filter = crate::package::TileRecordFilter::new(*TAG, BTreeSet::new());
        assert!(filter.push(&b[..17]).is_err());
        assert!(read(&b, 201).is_err());
    }

    #[test]
    fn reject_invalid_or_oversized_deflate_before_reading_vertices() {
        let compressed = miniz_oxide::deflate::compress_to_vec(&vec![0; MAX_BYTES + 1], 1);
        for payload in [&[0xff][..], &compressed] {
            let mut section = vec![VERSION];
            section.extend(1u32.to_le_bytes());
            section.extend(KEY.x.to_le_bytes());
            section.extend(KEY.z.to_le_bytes());
            section.extend((payload.len() as u32).to_le_bytes());
            section.extend(payload);
            assert_eq!(
                read(&section, 201).unwrap_err(),
                "invalid or oversized WDET data"
            );
        }
    }

    #[test]
    fn only_a_single_opposite_pair_closes_an_interior_edge() {
        let mut tile = (*fixture(1000., 201)).clone();
        let faces = &mut tile.cells.get_mut(&0).unwrap().faces;
        faces.reverse();
        for f in faces {
            f.indices.rotate_left(1);
        }
        tile.check(201).unwrap();

        // Same coordinates and area, but a second index on one side
        // of the internal seam. The faces are no longer connected.
        let mut split = tile.clone();
        split.vertices.push(split.vertices[2]);
        split.cells.get_mut(&0).unwrap().faces[0].indices[0] = 4;
        assert_eq!(split.check(201).unwrap_err(), "open WDET edge");
        let faces = &mut tile.cells.get_mut(&0).unwrap().faces;
        faces.push(faces[0]);
        assert_eq!(tile.check(201).unwrap_err(), "duplicate WDET edge");
    }

    #[test]
    fn reject_oversized_counts_before_reserving_memory() {
        let tile = fixture(1000., 201);
        let mut raw = Vec::new();
        tile.write(&mut raw);
        let faces = 8 + tile.vertices.len() * 32 + 4 + 5;
        raw[faces..faces + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(
            WaterTile::read(&raw, 201).unwrap_err(),
            "invalid WDET face count"
        );
        raw[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(
            WaterTile::read(&raw, 201).unwrap_err(),
            "invalid WDET vertex count"
        );
    }

    #[test]
    fn invalid_beds_never_hide_the_original_terrain() {
        let check = |edit: fn(&mut WaterTile)| {
            let mut tile = (*fixture(1000., 201)).clone();
            edit(&mut tile);
            let b = write(&Details::from([(KEY, Arc::new(tile))]));
            assert!(read(&b, 201).is_err());
        };
        check(|t| t.vertices[0].level = f32::NAN);
        check(|t| t.vertices[2].bed[1] = 15.);
        check(|t| t.vertices[1].bed[0] = 5.2);
        check(|t| t.cells.get_mut(&0).unwrap().faces[0].indices.swap(0, 2));
        check(|t| t.cells.get_mut(&0).unwrap().faces[0].indices[1] = u32::MAX);
        check(|t| t.cells.get_mut(&0).unwrap().faces.truncate(1));
        check(|t| {
            let faces = &mut t.cells.get_mut(&0).unwrap().faces;
            faces[1] = faces[0];
        });
    }
}
