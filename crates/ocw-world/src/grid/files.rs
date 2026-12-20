//! The files of a grid version (spec 4.7.4 S-3a): one `.ocwtile` per
//! tile, one `.ocwblock` per graph block and the version index
//! `grid.json` (before S-3c's signed root and block manifests: the list of
//! the version's files with their sizes and SHA-256).
//!
//! **`.ocwtile`** – everything a package holds for the tile, in the
//! package's own encodings, as parts a reader fetches on their own:
//!
//! ```text
//! magic "OCWTILE1"
//! tile name: u16 length + UTF-8 ("32N/456/5427")
//! tile size (m) f32, grid samples per side u32, package origin lat, lon f64 f64
//! part count u32, per part: tag [u8; 4], offset u64 (from the file's
//!   start), length u64, SHA-256 [u8; 32]
//! the parts:
//!   TILE  the tile record – the package's `tile X,Z` chunk, byte for byte
//!         (terrain heights, road strips; X,Z in the zone's frame)
//!   SECT  the tile's sections: count u32, per section tag, length u64,
//!         payload – every per-tile section of the package cut to the tile
//!         (land use, buildings and their tags and parts, bridges, roof
//!         colours, seasons, forest, vegetation, water lines, obstacles,
//!         the road surfaces, dress, lights and condition) and the
//!         projection (`PROJ`); section layouts are the package's and pass
//!         through unchanged – except the strip edges: not `RDGE` (graph
//!         indices under the whole graph's fingerprint, which change with any
//!         road edit anywhere) but `RDGI`, the stable edge id of each strip
//!         ([`STRIP_EDGE_IDS_TAG`]; spec 4.7.4 S-3d: a tile's file depends
//!         only on what is near it, so an unchanged tile keeps its hash)
//!   ORTC  the tile's orthophoto corridor (an `ORTC` payload with this tile
//!         only; optional) – with its own SHA-256, so a client can stream it
//!         tile by tile (S-2 could not: the package hashes the section whole)
//! ```
//!
//! **`.ocwblock`** – the graph block and its area's package-wide parts:
//!
//! ```text
//! magic "OCWBLK03" (spec 4.7.5 E1; "OCWBLK02" before, still read)
//! block name: u16 length + UTF-8 ("32N/448/5424/8"; "…/16" for OCWBLK02)
//! a package without tiles: header (tile count 0) and its sections – the
//!   graph block (`GRPH`, with the through-roads' profiles), its cut record
//!   (`GBLK`, [`super::cut::write_cut`]: for `OCWBLK03` the block's
//!   vertex keys and degrees and its key tables,
//!   [`super::keyed::write_keyed`]; for `OCWBLK02` the whole zone graph's
//!   numbering), routes, places, landmarks,
//!   junction rules (`JNCT`, `JMRB`), traffic, tunnel sections and the
//!   package constants (projection, time zone, palette, region) – nothing
//!   of a single tile: a tile's own details live only in its tile file
//!   (spec 4.7.4 Q11 (a)), and the stream decodes them when the tile comes
//! ```
//!
//! **`OCWBLK03`** (spec 4.7.5 E1): 8 × 8 km blocks; the block's graph,
//! junction rules (`JNCT`, `JMRB`) and cut record are in the block's own
//! numbering by vertex key and edge id ([`super::keyed`]), nothing names
//! the zone's whole graph – a block's bytes change only with its own
//! roads. **`OCWBLK02`** (16 × 16 km, whole numbering) is still read so
//! the grids served before E1 ride until they are replaced (4.7.5 Q1 (b));
//! a zone mixing the two is refused.
//!
//! `OCWBLK01` (S-3a's transition, before Q11) also carried the per-tile
//! sections of the block's tiles; such blocks are still read – their
//! zone's details come from the blocks, as before (a zone mixing both is
//! refused: [`super::assemble`]).
//!
//! Each tile's index entry lists `stream`: the tile record and its
//! sections part as one range (they lie side by side in the file) with
//! its SHA-256 – the chunk the stream fetches for a tile of a zone with
//! `OCWBLK02` blocks.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use serde::{Deserialize, Serialize};

use super::cut::{BlockPart, CUT_TAG, CutInfo, read_cut, tile_ortho, tile_package, write_cut};
use super::{GridBlock, GridTile};
use crate::geo::UtmFrame;
use crate::manifest::{Sha256Hash, sha256};
use crate::package::{Bytes, MAGIC, MAGIC_V2, TileKey, WorldPackage, package_layout};

pub const TILE_MAGIC: &[u8; 8] = b"OCWTILE1";
/// An 8 km graph block by vertex key (spec 4.7.5 E1).
pub const BLOCK_MAGIC: &[u8; 8] = b"OCWBLK03";
/// A 16 km graph block without the tiles' details in the whole zone
/// graph's numbering (spec 4.7.4 Q11 (a); read until the old grids go).
pub const BLOCK_MAGIC_V2: &[u8; 8] = b"OCWBLK02";
/// A graph block of S-3a's transition, with its tiles' details (read only).
pub const BLOCK_MAGIC_V1: &[u8; 8] = b"OCWBLK01";
pub const TILE_PART: &[u8; 4] = b"TILE";
pub const SECT_PART: &[u8; 4] = b"SECT";
pub const ORTHO_PART: &[u8; 4] = b"ORTC";
/// A tile file's strip edges by stable edge id (spec 4.7.4 S-3d): version
/// u8 (1), strip count u32, per strip its edge's id u64 ([`NO_EDGE_ID`]:
/// none). Readers without it match strips by geometry, as for `RDGE`.
pub const STRIP_EDGE_IDS_TAG: &[u8; 4] = b"RDGI";
/// A strip with no edge in [`STRIP_EDGE_IDS_TAG`].
pub const NO_EDGE_ID: u64 = u64::MAX;
const STRIP_EDGE_IDS_VERSION: u8 = 1;

/// The stable edge ids of tile `key`'s strips (from the package's `RDGE`
/// when it fits the package's graph).
pub fn strip_edge_ids(pkg: &WorldPackage, key: TileKey) -> Option<Vec<u64>> {
    strip_edge_ids_on(pkg, key, None)
}

/// [`strip_edge_ids`], an edge cut at an 8 km line named by its piece in
/// the tile's block (`table`: keyed blocks, spec 4.7.5 E1).
pub fn strip_edge_ids_on(
    pkg: &WorldPackage,
    key: TileKey,
    table: Option<(&super::keyed::PieceTable, &UtmFrame)>,
) -> Option<Vec<u64>> {
    let g = pkg.graph.as_ref()?;
    let s = pkg.junctions.as_ref()?.strip_edges_for(g)?;
    let idx = s.tiles.get(&key)?;
    let block = table
        .and_then(|(_, f)| GridTile::of_key(f, key))
        .map(|t| t.block());
    Some(
        idx.iter()
            .map(|&i| {
                let e = g
                    .edges
                    .get(i as usize)
                    .filter(|_| i != crate::junction::section::NO_EDGE);
                match (e, table, block) {
                    (Some(_), Some((t, _)), Some(b)) => {
                        t.id_in(i as usize, b).map_or(NO_EDGE_ID, |id| id.0)
                    }
                    (Some(e), _, _) => e.id.0,
                    (None, _, _) => NO_EDGE_ID,
                }
            })
            .collect(),
    )
}

/// A tile file's strip edge ids (`RDGI`), if it has them.
pub fn read_strip_edge_ids(bytes: &[u8]) -> Result<Option<Vec<u64>>, String> {
    let head = read_tile_head(bytes)?;
    let Some(sect) = tile_part(bytes, &head, SECT_PART)? else {
        return Ok(None);
    };
    strip_edge_ids_in_sections(sect)
}

/// The strip edge ids (`RDGI`) in a tile file's sections part, if there.
pub fn strip_edge_ids_in_sections(sect: &[u8]) -> Result<Option<Vec<u64>>, String> {
    let mut r = Bytes::new(sect);
    let n = r.u32()?;
    for _ in 0..n {
        let tag: [u8; 4] = r.arr()?;
        let len = r.u64()? as usize;
        let body = r.take(len)?;
        if &tag == STRIP_EDGE_IDS_TAG {
            let mut b = Bytes::new(body);
            if b.u8()? != STRIP_EDGE_IDS_VERSION {
                return Ok(None);
            }
            let m = b.u32()? as usize;
            let mut ids = Vec::with_capacity(m.min(body.len() / 8));
            for _ in 0..m {
                ids.push(b.u64()?);
            }
            b.finish("strip edge ids")?;
            return Ok(Some(ids));
        }
    }
    Ok(None)
}

/// Strip edge ids as indices into `g` (`NO_EDGE` where the id is not in it).
pub fn strip_edges_in(ids: &[u64], g: &crate::graph::RoadGraph) -> Vec<u32> {
    let by_id: std::collections::HashMap<u64, u32> = g
        .edges
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id.0, i as u32))
        .collect();
    ids.iter()
        .map(|id| {
            by_id
                .get(id)
                .copied()
                .unwrap_or(crate::junction::section::NO_EDGE)
        })
        .collect()
}
/// The version index's file name.
pub const INDEX_FILE: &str = "grid.json";
pub const INDEX_FORMAT: u32 = 1;

/// One part of a tile file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub offset: u64,
    pub size: u64,
    pub sha256: Sha256Hash,
}

impl Part {
    pub fn range(&self) -> Range<u64> {
        self.offset..self.offset + self.size
    }
}

/// A tile file's head: what it is and where its parts lie.
#[derive(Debug, Clone, PartialEq)]
pub struct TileHead {
    pub tile: GridTile,
    pub tile_size_m: f32,
    pub samples: u32,
    pub origin: (f64, f64),
    pub parts: Vec<([u8; 4], Part)>,
}

impl TileHead {
    pub fn part(&self, tag: &[u8; 4]) -> Option<Part> {
        self.parts.iter().find(|(t, _)| t == tag).map(|(_, p)| *p)
    }
}

/// The header of a package with these fields and `tiles` tiles.
pub fn package_header(
    name: &str,
    origin: (f64, f64),
    tile_size_m: f32,
    samples: u32,
    tiles: u32,
) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(MAGIC_V2);
    b.extend((name.len() as u32).to_le_bytes());
    b.extend(name.as_bytes());
    b.extend(origin.0.to_le_bytes());
    b.extend(origin.1.to_le_bytes());
    b.extend(tile_size_m.to_le_bytes());
    b.extend(samples.to_le_bytes());
    b.extend(tiles.to_le_bytes());
    b
}

/// The sections part of an encoded package (count and sections; a count
/// of 0 for version 1).
/// Header range, tiles range and the sections' bytes.
type SectionsOf = (Range<usize>, Range<usize>, Vec<u8>);

fn sections_of(bytes: &[u8]) -> Result<SectionsOf, String> {
    let (header, tiles, sections) = package_layout(bytes)?;
    let s = if bytes[..8] == *MAGIC {
        0u32.to_le_bytes().to_vec()
    } else {
        bytes[sections].to_vec()
    };
    Ok((header, tiles, s))
}

/// Tile `key` of `pkg` as an `.ocwtile` (the package on the grid: its
/// frame's origin on whole kilometres).
pub fn write_tile(pkg: &WorldPackage, frame: &UtmFrame, key: TileKey) -> Result<Vec<u8>, String> {
    write_tile_on(pkg, frame, key, None)
}

/// [`write_tile`] for keyed blocks (`table`: the zone's [`PieceTable`],
/// spec 4.7.5 E1): a strip on an edge cut at an 8 km line names the piece
/// in the tile's block.
///
/// [`PieceTable`]: super::keyed::PieceTable
pub fn write_tile_on(
    pkg: &WorldPackage,
    frame: &UtmFrame,
    key: TileKey,
    table: Option<&super::keyed::PieceTable>,
) -> Result<Vec<u8>, String> {
    let tile = GridTile::of_key(frame, key).ok_or("the package is not on the grid")?;
    let mut one = tile_package(pkg, key);
    // The strip edges by stable id, not by the whole graph's indices.
    one.junctions = None;
    let ids = strip_edge_ids_on(pkg, key, table.map(|t| (t, frame)));
    let bytes = one.to_bytes();
    let (_, tiles, mut sect) = sections_of(&bytes)?;
    if let Some(ids) = ids {
        let count = u32::from_le_bytes(sect[..4].try_into().expect("4 bytes"));
        sect[..4].copy_from_slice(&(count + 1).to_le_bytes());
        let mut body = vec![STRIP_EDGE_IDS_VERSION];
        body.extend((ids.len() as u32).to_le_bytes());
        for id in ids {
            body.extend(id.to_le_bytes());
        }
        sect.extend_from_slice(STRIP_EDGE_IDS_TAG);
        sect.extend((body.len() as u64).to_le_bytes());
        sect.extend(body);
    }
    let mut parts: Vec<([u8; 4], Vec<u8>)> =
        vec![(*TILE_PART, bytes[tiles].to_vec()), (*SECT_PART, sect)];
    if let Some(o) = tile_ortho(pkg, key) {
        let mut b = Vec::new();
        crate::ortho::write_ortho(&o, &mut b);
        parts.push((*ORTHO_PART, b));
    }
    let name = tile.name();
    let mut head = Vec::new();
    head.extend_from_slice(TILE_MAGIC);
    head.extend((name.len() as u16).to_le_bytes());
    head.extend(name.as_bytes());
    head.extend(pkg.tile_size_m.to_le_bytes());
    head.extend(pkg.samples.to_le_bytes());
    head.extend(pkg.origin.0.to_le_bytes());
    head.extend(pkg.origin.1.to_le_bytes());
    head.extend((parts.len() as u32).to_le_bytes());
    let table = parts.len() * (4 + 8 + 8 + 32);
    let mut at = (head.len() + table) as u64;
    for (tag, p) in &parts {
        head.extend_from_slice(tag);
        head.extend(at.to_le_bytes());
        head.extend((p.len() as u64).to_le_bytes());
        head.extend(sha256(p).0);
        at += p.len() as u64;
    }
    for (_, p) in parts {
        head.extend(p);
    }
    Ok(head)
}

/// Reads a tile file's head (the first bytes of the file are enough: up
/// to the end of the part table).
pub fn read_tile_head(bytes: &[u8]) -> Result<TileHead, String> {
    let mut r = Bytes::new(bytes);
    if r.take(8)? != TILE_MAGIC {
        return Err(if bytes.starts_with(b"OCWTILE") {
            super::format::NeedsUpdate::newer(format!(
                "tile file {}",
                String::from_utf8_lossy(&bytes[..8])
            ))
            .into()
        } else {
            "not an OCW tile file (OCWTILE1)".into()
        });
    }
    let len = usize::from(u16::from_le_bytes(r.arr()?));
    let name = String::from_utf8(r.take(len)?.to_vec()).map_err(|e| e.to_string())?;
    let tile = GridTile::parse(&name).ok_or_else(|| format!("{name}: not a tile name"))?;
    let tile_size_m = r.f32()?;
    let samples = r.u32()?;
    let origin = (r.f64()?, r.f64()?);
    let n = r.u32()? as usize;
    if n > 64 {
        return Err("tile file: too many parts".into());
    }
    let mut parts = Vec::with_capacity(n);
    for _ in 0..n {
        let tag: [u8; 4] = r.arr()?;
        let offset = r.u64()?;
        let size = r.u64()?;
        let sha = crate::manifest::Hex(r.arr()?);
        parts.push((
            tag,
            Part {
                offset,
                size,
                sha256: sha,
            },
        ));
    }
    Ok(TileHead {
        tile,
        tile_size_m,
        samples,
        origin,
        parts,
    })
}

/// A part of a whole tile file, checked against its SHA-256.
pub fn tile_part<'a>(
    bytes: &'a [u8],
    head: &TileHead,
    tag: &[u8; 4],
) -> Result<Option<&'a [u8]>, String> {
    let Some(p) = head.part(tag) else {
        return Ok(None);
    };
    let b = bytes
        .get(p.offset as usize..(p.offset + p.size) as usize)
        .ok_or("tile file truncated")?;
    if sha256(b) != p.sha256 {
        return Err(format!(
            "tile {}: part {} does not match its SHA-256",
            head.tile.name(),
            String::from_utf8_lossy(tag)
        ));
    }
    Ok(Some(b))
}

/// A whole tile file decoded: the one-tile package it holds (the tile with
/// every per-tile part, as [`WorldPackage::cut`] to the tile gives it) and
/// its orthophotos.
pub fn read_tile(bytes: &[u8]) -> Result<(TileHead, WorldPackage), String> {
    let head = read_tile_head(bytes)?;
    let record = tile_part(bytes, &head, TILE_PART)?.ok_or("tile file without its tile")?;
    let sect = tile_part(bytes, &head, SECT_PART)?.unwrap_or(&[0, 0, 0, 0]);
    let mut pkg_bytes = package_header("", head.origin, head.tile_size_m, head.samples, 1);
    pkg_bytes.extend_from_slice(record);
    pkg_bytes.extend_from_slice(sect);
    let mut pkg = WorldPackage::from_bytes(&pkg_bytes)?;
    if let Some(o) = tile_part(bytes, &head, ORTHO_PART)? {
        pkg.look.ortho = Some(crate::ortho::read_ortho(o)?);
    }
    Ok((head, pkg))
}

/// Whether a tile file's one-tile package (from [`read_tile`]) has the
/// ground grid of its zone (`samples` per side): the spacing is data (spec
/// 4.3 *Resolution decision*: 5 m grids beside the former 10 m ones), but
/// one zone is built on one grid – a tile of another grid is refused
/// rather than joined to tiles whose heights it would misread.
pub fn same_grid(tile: &WorldPackage, samples: u32) -> Result<(), String> {
    if tile.samples == samples {
        return Ok(());
    }
    Err(format!(
        "tile {}: {} ground samples per side, its zone has {samples} (another grid)",
        tile.tiles
            .keys()
            .next()
            .map_or_else(|| "?".into(), |k| format!("{},{}", k.x, k.z)),
        tile.samples
    ))
}

/// A block's part as an `.ocwblock` (its package without the tile
/// records, the cut record appended as a section).
pub fn write_block(part: &BlockPart) -> Result<Vec<u8>, String> {
    let bytes = part.package.to_bytes();
    let (header, _, sect) = sections_of(&bytes)?;
    let mut header = bytes[header].to_vec();
    header[..8].copy_from_slice(MAGIC_V2);
    let n = header.len();
    header[n - 4..].copy_from_slice(&0u32.to_le_bytes());
    let count = u32::from_le_bytes(sect[..4].try_into().expect("4 bytes"));
    let mut cut = Vec::new();
    write_cut(&part.info, &mut cut);
    let name = part.block.name();
    let mut out = Vec::with_capacity(bytes.len() + cut.len() + 64);
    out.extend_from_slice(match part.format {
        super::cut::BlockFormat::V1Details => BLOCK_MAGIC_V1,
        super::cut::BlockFormat::V2Whole => BLOCK_MAGIC_V2,
        super::cut::BlockFormat::V3Keyed => BLOCK_MAGIC,
    });
    out.extend((name.len() as u16).to_le_bytes());
    out.extend(name.as_bytes());
    out.extend(header);
    out.extend((count + 1).to_le_bytes());
    out.extend_from_slice(&sect[4..]);
    out.extend_from_slice(CUT_TAG);
    out.extend((cut.len() as u64).to_le_bytes());
    out.extend(cut);
    Ok(out)
}

/// A block file: its name, the package bytes (header, no tiles, sections)
/// and its cut record.
#[derive(Debug)]
pub struct BlockFile<'a> {
    pub block: GridBlock,
    /// An `OCWBLK01` block: it carries its tiles' details (before spec
    /// 4.7.4 Q11); `false`: the tiles carry them.
    pub details: bool,
    pub header: &'a [u8],
    pub sections: &'a [u8],
    pub cut: CutInfo,
}

/// Reads a block file.
pub fn read_block(bytes: &[u8]) -> Result<BlockFile<'_>, String> {
    let mut r = Bytes::new(bytes);
    let magic = r.take(8)?;
    let (details, keyed) = if magic == BLOCK_MAGIC {
        (false, true)
    } else if magic == BLOCK_MAGIC_V2 {
        (false, false)
    } else if magic == BLOCK_MAGIC_V1 {
        (true, false)
    } else {
        return Err(if bytes.starts_with(b"OCWBLK") && bytes.len() >= 8 {
            super::format::NeedsUpdate::newer(format!(
                "graph block {}",
                String::from_utf8_lossy(&bytes[..8])
            ))
            .into()
        } else {
            "not an OCW graph block (OCWBLK03)".into()
        });
    };
    let len = usize::from(u16::from_le_bytes(r.arr()?));
    let name = String::from_utf8(r.take(len)?.to_vec()).map_err(|e| e.to_string())?;
    let block = GridBlock::parse(&name).ok_or_else(|| format!("{name}: not a block name"))?;
    let at = r.position();
    let pkg = &bytes[at..];
    let (header, tiles, sections) = package_layout(pkg)?;
    if !tiles.is_empty() {
        return Err(format!("block {name}: holds tiles"));
    }
    let spans = crate::package::section_list(pkg)?;
    let cut = spans
        .iter()
        .find(|(t, _)| t == CUT_TAG)
        .ok_or_else(|| format!("block {name}: no cut record (GBLK)"))?;
    let cut = read_cut(&pkg[cut.1.clone()])?;
    if cut.keyed.is_some() != keyed {
        return Err(format!(
            "block {name}: its cut record does not fit its format"
        ));
    }
    if cut.block != block {
        return Err(format!(
            "block {name}: its cut record is of {}",
            cut.block.name()
        ));
    }
    Ok(BlockFile {
        block,
        details,
        header: &pkg[header],
        sections: &pkg[sections],
        cut,
    })
}

/// The road graph of a block alone (the Change world globe's roads, spec
/// 3.2.1 *Start point on the globe*): the block's name and its `GRPH`
/// section read; nothing else of the block is decoded. An empty graph
/// when the block holds no roads.
pub fn block_graph(bytes: &[u8]) -> Result<(GridBlock, crate::graph::RoadGraph), String> {
    let f = read_block(bytes)?;
    let at = 8 + 2 + f.block.name().len();
    let pkg = bytes.get(at..).ok_or("a block cut short")?;
    let spans = crate::package::section_list(pkg)?;
    let graph = match spans.iter().find(|(t, _)| t == crate::package::GRAPH_TAG) {
        Some((_, r)) => crate::package::read_graph(
            pkg.get(r.clone())
                .ok_or_else(|| format!("block {}: its road graph is cut short", f.block.name()))?,
        )?,
        None => crate::graph::RoadGraph::default(),
    };
    Ok((f.block, graph))
}

/// One block in the version index.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlockEntry {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub sha256: Sha256Hash,
    /// The block's tiles (names), for a client that wants the block's area.
    pub tiles: u32,
}

/// One tile in the version index.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TileEntry {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub sha256: Sha256Hash,
    /// The tile record (what the stream fetches and verifies).
    pub record: Part,
    /// The tile's sections.
    pub sections: Part,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ortho: Option<Part>,
    /// The record and the sections as one range (side by side in the
    /// file) with its SHA-256: what the stream fetches for a tile whose
    /// details are not in the graph blocks (spec 4.7.4 Q11 (a)); absent in
    /// versions cut before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<Part>,
    /// A tile of the overlap band beyond the zone's border.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub overlap: bool,
}

/// One zone of a grid version: its frame (the metres its tile keys and
/// graph blocks are in), the package fields and its files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZoneEntry {
    /// "32N".
    pub zone: String,
    /// The frame's false origin (whole kilometres).
    pub easting0: f64,
    pub northing0: f64,
    /// The package header's fields.
    pub name: String,
    pub origin: (f64, f64),
    pub tile_size_m: f32,
    pub samples: u32,
    pub blocks: Vec<BlockEntry>,
    pub tiles: Vec<TileEntry>,
    /// The zone's route list (spec 4.7.4 *The route list in the root*):
    /// the routes its graph blocks carry, named before any block is
    /// fetched. Empty in versions cut before it (v9.97).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<super::routes::ZoneRoute>,
}

impl ZoneEntry {
    pub fn frame(&self) -> Result<UtmFrame, String> {
        let zone = crate::geo::UtmZone::parse(&self.zone)
            .ok_or_else(|| format!("{}: not a UTM zone", self.zone))?;
        Ok(UtmFrame {
            zone,
            easting0: self.easting0,
            northing0: self.northing0,
        })
    }

    /// The side (km) of the zone's graph blocks (8 for `OCWBLK03`, 16 for
    /// a grid cut before spec 4.7.5 E1), from their names.
    pub fn block_km(&self) -> i32 {
        self.blocks
            .first()
            .and_then(|b| GridBlock::parse(&b.name))
            .map_or(super::BLOCK_TILES, |b| b.size)
    }

    /// The identity of the zone's road blocks
    /// ([`super::keyed::blocks_identity`]): what a ride on `OCWBLK03`
    /// blocks names in Hello and Welcome.
    pub fn road_identity(&self) -> u64 {
        super::keyed::blocks_identity(self.blocks.iter().map(|b| (b.name.as_str(), &b.sha256.0)))
    }

    /// The tiles by their key in the zone's frame.
    pub fn tile_keys(&self) -> Result<BTreeMap<TileKey, &TileEntry>, String> {
        let frame = self.frame()?;
        self.tiles
            .iter()
            .map(|t| {
                let g =
                    GridTile::parse(&t.name).ok_or_else(|| format!("{}: not a tile", t.name))?;
                let k = g
                    .key_in(&frame)
                    .ok_or_else(|| format!("{}: not in the zone's frame", t.name))?;
                Ok((k, t))
            })
            .collect()
    }
}

/// The version index `grid.json` (spec 4.7.4 S-3a; S-3c replaces it with
/// the signed root and block manifests). Unknown fields are ignored here
/// and in its entries ([`ZoneEntry`], [`BlockEntry`], [`TileEntry`],
/// [`Part`] – the last three are the square manifests' entries too): each
/// file is checked by the size and SHA-256 its entry names, and a field
/// that changes what an entry means comes with `min_app` (spec 4.7.5 E4a,
/// [`super::format`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GridIndex {
    pub format: u32,
    /// The world version ("2026.12.06", a test build's label).
    pub version: String,
    /// What it was cut from (a package name, for logs).
    pub source: String,
    pub zones: Vec<ZoneEntry>,
}

impl GridIndex {
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.len() > 64 << 20 {
            return Err("grid index too large".into());
        }
        // A newer app's index says so first (spec 4.7.5 E4a: `min_app`,
        // honoured here though local builds do not write it).
        super::format::check_json_min_app(text, INDEX_FILE).map_err(String::from)?;
        let i: Self = serde_json::from_str(text).map_err(|e| format!("grid index: {e}"))?;
        if i.format != INDEX_FORMAT {
            return Err(super::format::NeedsUpdate::newer(format!(
                "{INDEX_FILE}: format {}",
                i.format
            ))
            .into());
        }
        Ok(i)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("serialisable")
    }

    pub fn zone(&self, label: &str) -> Option<&ZoneEntry> {
        self.zones.iter().find(|z| z.zone == label)
    }
}

/// Files by their path in the version, with their bytes.
pub type GridFileList = Vec<(String, Vec<u8>)>;

/// A block file's index entry.
pub fn block_entry(part: &BlockPart, bytes: &[u8]) -> BlockEntry {
    BlockEntry {
        name: part.block.name(),
        path: part.block.path(),
        size: bytes.len() as u64,
        sha256: sha256(bytes),
        tiles: part.tiles,
    }
}

/// A tile file's index entry.
pub fn tile_entry(t: GridTile, bytes: &[u8]) -> Result<TileEntry, String> {
    let head = read_tile_head(bytes)?;
    let record = head.part(TILE_PART).ok_or("no tile part")?;
    let sections = head.part(SECT_PART).ok_or("no sections part")?;
    Ok(TileEntry {
        name: t.name(),
        path: t.path(),
        size: bytes.len() as u64,
        sha256: sha256(bytes),
        record,
        sections,
        ortho: head.part(ORTHO_PART),
        stream: Some(stream_part(bytes, record, sections)?),
        overlap: t.is_overlap(),
    })
}

/// The record and the sections of a tile file as one part (they lie side
/// by side): the stream's chunk of the tile (spec 4.7.4 Q11 (a)).
pub fn stream_part(bytes: &[u8], record: Part, sections: Part) -> Result<Part, String> {
    if sections.offset != record.offset + record.size {
        return Err("tile file: the sections do not follow the record".into());
    }
    let range = record.offset as usize..(sections.offset + sections.size) as usize;
    let b = bytes.get(range).ok_or("tile file truncated")?;
    Ok(Part {
        offset: record.offset,
        size: record.size + sections.size,
        sha256: sha256(b),
    })
}

pub(crate) fn zone_entry(
    pkg: &WorldPackage,
    frame: &UtmFrame,
    blocks: Vec<BlockEntry>,
    tiles: Vec<TileEntry>,
    block_km: i32,
) -> ZoneEntry {
    ZoneEntry {
        zone: frame.zone.label(),
        easting0: frame.easting0,
        northing0: frame.northing0,
        name: pkg.name.clone(),
        origin: pkg.origin,
        tile_size_m: pkg.tile_size_m,
        samples: pkg.samples,
        blocks,
        tiles,
        routes: super::routes::package_routes(pkg, block_km).0,
    }
}

/// A package cut on the grid into its files: the zone's index entry and
/// the files (path, bytes) – what `world-builder grid` writes (`OCWBLK03`
/// blocks, spec 4.7.5 E1).
pub fn grid_files(pkg: &WorldPackage) -> Result<(ZoneEntry, GridFileList), String> {
    grid_files_as(pkg, super::cut::BlockFormat::V3Keyed)
}

/// [`grid_files`] with blocks of `format` (`OCWBLK02` for the tests of the
/// grids served before spec 4.7.5 E1).
pub fn grid_files_as(
    pkg: &WorldPackage,
    format: super::cut::BlockFormat,
) -> Result<(ZoneEntry, GridFileList), String> {
    let frame = super::cut::grid_frame(pkg)?;
    let parts = super::cut::cut_package_as(pkg, format)?;
    let table = piece_table(pkg, &frame, format);
    let mut files = Vec::new();
    let mut blocks = Vec::new();
    let mut tiles = Vec::new();
    for part in &parts {
        let bytes = write_block(part)?;
        blocks.push(block_entry(part, &bytes));
        files.push((part.block.path(), bytes));
    }
    for &key in pkg.tiles.keys() {
        let t = GridTile::of_key(&frame, key).expect("on the grid");
        let bytes = write_tile_on(pkg, &frame, key, table.as_ref())?;
        tiles.push(tile_entry(t, &bytes)?);
        files.push((t.path(), bytes));
    }
    Ok((
        zone_entry(pkg, &frame, blocks, tiles, format.block_km()),
        files,
    ))
}

/// The zone's [`super::keyed::PieceTable`] for keyed blocks (`None` for
/// the older formats and a package without roads).
pub fn piece_table(
    pkg: &WorldPackage,
    frame: &UtmFrame,
    format: super::cut::BlockFormat,
) -> Option<super::keyed::PieceTable> {
    (format == super::cut::BlockFormat::V3Keyed)
        .then(|| {
            pkg.graph
                .as_deref()
                .map(|g| super::keyed::PieceTable::of(g, frame))
        })
        .flatten()
}

/// What [`grid_files_update`] gives: the zone's entry, the files cut
/// (path, bytes) and the paths kept from the previous version.
pub type GridUpdate = (ZoneEntry, GridFileList, Vec<String>);

/// A new version of a zone built incrementally (spec 4.7.4 S-3d): the
/// tiles in `tiles` are cut from `pkg` (and any tile `prev` does not
/// have); every other tile keeps `prev`'s entry, whose file the caller
/// copies unchanged. Every graph block is cut (`OCWBLK03`, spec 4.7.5 E1:
/// a block's bytes depend only on its own roads) and one whose bytes are
/// the previous version's keeps its entry and file – so a road changed in
/// one block changes that block alone. Tiles and blocks `pkg` no longer
/// has are left out.
pub fn grid_files_update(
    pkg: &WorldPackage,
    prev: &ZoneEntry,
    tiles: &BTreeSet<GridTile>,
) -> Result<GridUpdate, String> {
    let frame = super::cut::grid_frame(pkg)?;
    if prev.frame()? != frame
        || prev.name != pkg.name
        || prev.origin != pkg.origin
        || prev.samples != pkg.samples
        || prev.tile_size_m != pkg.tile_size_m
    {
        return Err(format!(
            "the previous version's zone {} has another frame or header: build it in full",
            prev.zone
        ));
    }
    let prev_blocks: BTreeMap<&str, &BlockEntry> =
        prev.blocks.iter().map(|b| (b.name.as_str(), b)).collect();
    let prev_tiles: BTreeMap<&str, &TileEntry> =
        prev.tiles.iter().map(|t| (t.name.as_str(), t)).collect();
    // A previous version cut before spec 4.7.4 Q11 (a) (its tile entries
    // without the stream part, its blocks with the tiles' details): every
    // block is cut again and every tile gets its entry anew – the tile
    // files themselves keep their bytes and hashes.
    let before_q11 = prev.tiles.iter().any(|t| t.stream.is_none());
    let parts = super::cut::cut_package(pkg)?;
    let table = piece_table(pkg, &frame, super::cut::BlockFormat::V3Keyed);
    let (mut files, mut kept) = (Vec::new(), Vec::new());
    let (mut block_list, mut tile_list) = (Vec::new(), Vec::new());
    for part in &parts {
        let bytes = write_block(part)?;
        match prev_blocks.get(part.block.name().as_str()) {
            Some(e) if e.sha256 == sha256(&bytes) && e.path == part.block.path() => {
                block_list.push((*e).clone());
                kept.push(e.path.clone());
            }
            _ => {
                block_list.push(block_entry(part, &bytes));
                files.push((part.block.path(), bytes));
            }
        }
    }
    for &key in pkg.tiles.keys() {
        let t = GridTile::of_key(&frame, key).expect("on the grid");
        match prev_tiles.get(t.name().as_str()) {
            Some(e) if !tiles.contains(&t) && !before_q11 => {
                tile_list.push((*e).clone());
                kept.push(e.path.clone());
            }
            _ => {
                let bytes = write_tile_on(pkg, &frame, key, table.as_ref())?;
                tile_list.push(tile_entry(t, &bytes)?);
                files.push((t.path(), bytes));
            }
        }
    }
    Ok((
        zone_entry(pkg, &frame, block_list, tile_list, super::BLOCK_TILES),
        files,
        kept,
    ))
}
