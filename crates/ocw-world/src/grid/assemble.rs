//! The blocks of a grid zone joined into one streamed package's base
//! (spec 4.7.4 S-3a, migration step 3: "a world rides from the grid when
//! its version is there"): each `.ocwblock` decoded as a package without
//! tiles, their parts joined ([`StreamedPackage::absorb`]) and their
//! graphs joined at the cut ends ([`super::cut::join_blocks`]: the blocks
//! of a whole area give back exactly the graph they were cut from, so its
//! stored junctions and routes fit). The tiles then stream from their
//! `.ocwtile` files like a package's tile chunks – since spec 4.7.4 Q11
//! (a) each with its own details (`OCWBLK02` blocks hold none:
//! [`StreamedPackage::arrive_tile`]); a zone of `OCWBLK01` blocks gets the
//! details from its blocks, as before.

use std::sync::Arc;

use super::cut::{BlockGraph, join_blocks};
use super::files::{ZoneEntry, read_block};
use crate::geo::Projection;
use crate::package::{PackageHead, StreamedPackage};

/// A zone's base joined from its blocks.
pub struct Assembled {
    pub package: StreamedPackage,
    /// The blocks covered the whole graph they were cut from (its stored
    /// junctions and routes fit); `false`: a part, joined at the cut ends.
    pub whole_graph: bool,
    pub blocks: usize,
    /// The tiles carry their details (`OCWBLK02` blocks, spec 4.7.4 Q11
    /// (a)): the stream fetches each tile's record with its sections.
    pub details_in_tiles: bool,
}

/// Joins the zone's blocks (`blocks`: the `.ocwblock` files' bytes, each
/// already checked against its SHA-256 in the index).
pub fn assemble(zone: &ZoneEntry, blocks: &[Vec<u8>]) -> Result<Assembled, String> {
    assemble_with_part(zone, blocks, false).map(|(a, _)| a)
}

/// [`assemble`], also giving back the zone's graph part for `OCWBLK03`
/// blocks when `keep_part` (spec 4.7.5 E2: the game server drops the
/// blocks no rider is near from it).
pub fn assemble_with_part(
    zone: &ZoneEntry,
    blocks: &[Vec<u8>],
    keep_part: bool,
) -> Result<(Assembled, Option<super::part::GraphPart>), String> {
    let frame = zone.frame()?;
    if let Some(first) = blocks.first()
        && first.starts_with(super::files::BLOCK_MAGIC)
    {
        let (a, part) = assemble_keyed(zone, blocks)?;
        return Ok((a, part.filter(|_| keep_part)));
    }
    let mut parts: Vec<(StreamedPackage, BlockGraph)> = Vec::with_capacity(blocks.len());
    let mut kinds = (0usize, 0usize);
    for bytes in blocks {
        let f = read_block(bytes)?;
        if f.details {
            kinds.0 += 1;
        } else {
            kinds.1 += 1;
        }
        if f.block.zone != frame.zone {
            return Err(format!(
                "block {} is not of zone {}",
                f.block.name(),
                zone.zone
            ));
        }
        let sp = StreamedPackage::from_parts(f.header, f.sections)
            .map_err(|e| format!("block {}: {e}", f.block.name()))?;
        let graph = sp.base().graph.as_deref().cloned().unwrap_or_default();
        parts.push((sp, BlockGraph { graph, info: f.cut }));
    }
    let Some(first) = parts.first() else {
        return Err(format!("zone {}: no graph blocks", zone.zone));
    };
    if kinds.0 > 0 && kinds.1 > 0 {
        return Err(format!(
            "zone {}: {} graph blocks carry their tiles' details (OCWBLK01, cut before spec 4.7.4 Q11) and {} do not (OCWBLK02): cut the version again",
            zone.zone, kinds.0, kinds.1
        ));
    }
    let details_in_tiles = kinds.1 > 0;
    if details_in_tiles && let Some(t) = zone.tiles.iter().find(|t| t.stream.is_none()) {
        return Err(format!(
            "zone {}: tile {} has no stream part in the index (its blocks hold no details): cut the version again",
            zone.zone, t.name
        ));
    }
    let had_graph = first.0.base().graph.is_some();
    let graphs: Vec<&BlockGraph> = parts.iter().map(|(_, g)| g).collect();
    let healed = super::cut::heal(&graphs);
    let whole_graph = healed.is_some();
    let graph = match healed {
        Some(g) => Some(g),
        None => join_blocks(&graphs, Projection::Utm(frame)),
    };
    let order: Vec<u32> = parts
        .iter()
        .flat_map(|(_, g)| g.info.routes.iter().copied())
        .collect();
    let n = parts.len();
    let mut it = parts.into_iter().map(|(p, _)| p);
    let mut package = it.next().expect("one block");
    for p in it {
        package.absorb(p)?;
    }
    package.set_graph(graph.filter(|_| had_graph).map(Arc::new));
    let routes = package.routes_mut();
    if routes.len() == order.len() {
        let mut keyed: Vec<(u32, _)> = order.into_iter().zip(routes.drain(..)).collect();
        keyed.sort_by_key(|(i, _)| *i);
        routes.extend(keyed.into_iter().map(|(_, r)| r));
    }
    package.set_tile_details(details_in_tiles);
    package.set_head(PackageHead {
        version: 2,
        name: zone.name.clone(),
        origin: zone.origin,
        tile_size_m: zone.tile_size_m,
        samples: zone.samples,
        tile_count: zone.tiles.len() as u32,
    });
    Ok((
        Assembled {
            package,
            whole_graph,
            blocks: n,
            details_in_tiles,
        },
        None,
    ))
}

/// [`assemble`] of a zone of `OCWBLK03` blocks (spec 4.7.5 E1).
fn assemble_keyed(
    zone: &ZoneEntry,
    blocks: &[Vec<u8>],
) -> Result<(Assembled, Option<super::part::GraphPart>), String> {
    let mut z = KeyedZone::new(zone, true)?;
    for bytes in blocks {
        z.push(bytes)?;
    }
    let (a, part) = z.finish()?;
    Ok((a, Some(part)))
}

/// A zone of `OCWBLK03` blocks joined one block at a time (spec 4.7.5 E1):
/// by vertex key in the index's order, like a part holding every block
/// ([`super::part::GraphPart`]) – the game server and every client name a
/// junction by its key and the zone by [`super::keyed::blocks_identity`];
/// the traffic rules stay (by edge id). A loader pushes each block as it
/// comes and lets its bytes go (spec 10G *Where a phone's memory goes*:
/// Tenerife's 64 files at once are 136 MB).
pub struct KeyedZone<'z> {
    zone: &'z ZoneEntry,
    frame: crate::geo::UtmFrame,
    part: super::part::GraphPart,
    package: Option<StreamedPackage>,
    had_graph: bool,
    blocks: usize,
    /// Read the blocks' road traffic data (`TRFC`).
    traffic: bool,
}

impl<'z> KeyedZone<'z> {
    /// `traffic`: with the blocks' road traffic data.
    pub fn new(zone: &'z ZoneEntry, traffic: bool) -> Result<Self, String> {
        let frame = zone.frame()?;
        // Keyed blocks hold no tile details: the tiles must bring them.
        if let Some(t) = zone.tiles.iter().find(|t| t.stream.is_none()) {
            return Err(format!(
                "zone {}: tile {} has no stream part in the index (its blocks hold no details): cut the version again",
                zone.zone, t.name
            ));
        }
        Ok(Self {
            zone,
            frame,
            part: super::part::GraphPart::new(),
            package: None,
            had_graph: false,
            blocks: 0,
            traffic,
        })
    }

    /// Joins the next block (its file's bytes, checked against its
    /// SHA-256).
    pub fn push(&mut self, bytes: &[u8]) -> Result<(), String> {
        let zone = self.zone;
        let f = read_block(bytes)?;
        if f.cut.keyed.is_none() {
            return Err(format!(
                "zone {}: block {} is OCWBLK02 beside OCWBLK03 blocks: cut the version again",
                zone.zone,
                f.block.name()
            ));
        }
        if f.block.zone != self.frame.zone {
            return Err(format!(
                "block {} is not of zone {}",
                f.block.name(),
                zone.zone
            ));
        }
        let mut sp = StreamedPackage::from_parts_without(
            f.header,
            f.sections,
            if self.traffic { &[] } else { NO_TRAFFIC },
        )
        .map_err(|e| format!("block {}: {e}", f.block.name()))?;
        self.had_graph |= sp.base().graph.is_some();
        let traffic = |sp: &StreamedPackage, g: &crate::graph::RoadGraph| {
            block_traffic(sp, &self.frame, &f.block, g, &f.cut)
        };
        let t = match sp.base().graph.as_deref() {
            Some(g) => traffic(&sp, g),
            None => traffic(&sp, &Default::default()),
        };
        if let Some(t) = t {
            sp.set_block_traffic(f.block, t);
        }
        let graph = own_graph(sp.base().graph.clone(), || sp.take_graph_parts());
        let (graph, junctions) = graph;
        self.part
            .add(f.block, &BlockGraph { graph, info: f.cut }, junctions)?;
        self.blocks += 1;
        match self.package.as_mut() {
            Some(p) => p.absorb(sp),
            None => {
                self.package = Some(sp);
                Ok(())
            }
        }
    }

    /// The zone's base and its graph part.
    pub fn finish(self) -> Result<(Assembled, super::part::GraphPart), String> {
        let (zone, mut part) = (self.zone, self.part);
        let mut package = self
            .package
            .ok_or_else(|| format!("zone {}: no graph blocks", zone.zone))?;
        part.set_identity(zone.road_identity());
        let whole_graph = part.is_whole();
        if self.had_graph {
            let g = part.graph();
            let fp = g.fingerprint();
            let junctions = part.junctions(&g, fp);
            package.set_part_graph(g, fp, junctions);
        }
        // Keyed blocks name no place in the zone's route list: by name.
        package.routes_mut().sort_by(|a, b| a.name.cmp(&b.name));
        package.set_tile_details(true);
        package.set_head(head_of(zone));
        Ok((
            Assembled {
                package,
                whole_graph,
                blocks: self.blocks,
                details_in_tiles: true,
            },
            part,
        ))
    }
}

/// The sections a ride without road traffic leaves undecoded.
const NO_TRAFFIC: &[[u8; 4]] = &[*b"TRFC"];

/// The head of a zone's base.
fn head_of(zone: &ZoneEntry) -> PackageHead {
    PackageHead {
        version: 2,
        name: zone.name.clone(),
        origin: zone.origin,
        tile_size_m: zone.tile_size_m,
        samples: zone.samples,
        tile_count: zone.tiles.len() as u32,
    }
}

/// The block's graph moved out of its package (`take`: the package gives
/// up its share), not copied.
fn own_graph<T>(
    graph: Option<Arc<crate::graph::RoadGraph>>,
    take: impl FnOnce() -> T,
) -> (crate::graph::RoadGraph, T) {
    let t = take();
    (graph.map(Arc::unwrap_or_clone).unwrap_or_default(), t)
}

/// One graph block read for a lean ride's [`super::part::GraphPart`]
/// (spec 4.7.4 *The browser's lean grid ride*): its package without the
/// road network parts (places, tunnels, regions … to absorb into the
/// part's base), its cut graph and its stored junction rules (whole
/// numbering).
pub struct PartBlock {
    pub block: super::GridBlock,
    pub package: StreamedPackage,
    pub graph: BlockGraph,
    pub junctions: Option<Arc<crate::junction::section::JunctionData>>,
    /// The block carries its tiles' details (`OCWBLK01`).
    pub details: bool,
}

/// The road traffic data of keyed block `block` for its own roads (`None`:
/// an older block, or a zone without `TRFC`).
fn block_traffic(
    package: &StreamedPackage,
    frame: &crate::geo::UtmFrame,
    block: &super::GridBlock,
    graph: &crate::graph::RoadGraph,
    cut: &super::cut::CutInfo,
) -> Option<crate::traffic::BlockTraffic> {
    let k = cut.keyed.as_ref()?;
    let t = package.traffic()?;
    Some(crate::traffic::BlockTraffic::of(
        block.rect_in(frame),
        graph,
        &k.pieces,
        t,
    ))
}

/// Reads block `bytes` (already checked against its SHA-256) of `zone`.
pub fn read_part_block(zone: &ZoneEntry, bytes: &[u8]) -> Result<PartBlock, String> {
    read_part_block_with(zone, bytes, true)
}

/// [`read_part_block`], with or without its road traffic data (the
/// browser shows no road traffic, spec 14 Phase 18 Q9 (b)).
pub fn read_part_block_with(
    zone: &ZoneEntry,
    bytes: &[u8],
    traffic: bool,
) -> Result<PartBlock, String> {
    let frame = zone.frame()?;
    let f = read_block(bytes)?;
    if f.block.zone != frame.zone {
        return Err(format!(
            "block {} is not of zone {}",
            f.block.name(),
            zone.zone
        ));
    }
    let skip = if traffic { &[] } else { NO_TRAFFIC };
    let mut package = StreamedPackage::from_parts_without(f.header, f.sections, skip)
        .map_err(|e| format!("block {}: {e}", f.block.name()))?;
    let graph = package.base().graph.clone();
    let traffic = match graph.as_deref() {
        Some(g) => block_traffic(&package, &frame, &f.block, g, &f.cut),
        None => block_traffic(&package, &frame, &f.block, &Default::default(), &f.cut),
    };
    let (graph, junctions) = own_graph(graph, || package.take_road_parts());
    if let Some(t) = traffic {
        package.set_block_traffic(f.block, t);
    }
    Ok(PartBlock {
        block: f.block,
        package,
        graph: BlockGraph { graph, info: f.cut },
        junctions,
        details: f.details,
    })
}

/// A lean ride's base from the blocks of `part` (spec 4.7.4 *The
/// browser's lean grid ride*): `blocks` (read with [`read_part_block`])
/// added to the part and their packages absorbed into `base` (`None`: the
/// first blocks; the base is made from the first of them), then the
/// part's graph and remapped junction rules set. Returns the base and the
/// graph's [`crate::graph::RoadGraph::fingerprint`].
pub fn grow_part(
    zone: &ZoneEntry,
    part: &mut super::part::GraphPart,
    base: Option<StreamedPackage>,
    blocks: Vec<PartBlock>,
) -> Result<(StreamedPackage, u64), String> {
    let mut g = LeanBase {
        zone,
        part: std::mem::take(part),
        base,
    };
    for b in blocks {
        if let Err(e) = g.push(b) {
            *part = g.part;
            return Err(e);
        }
    }
    let (base, p, fp) = g.finish()?;
    *part = p;
    Ok((base, fp))
}

/// A lean ride's base growing block by block before the ride starts
/// ([`grow_part`]): each block is joined as it comes, the graph and the
/// junction rules are set once at the end.
pub struct LeanBase<'z> {
    zone: &'z ZoneEntry,
    part: super::part::GraphPart,
    base: Option<StreamedPackage>,
}

impl<'z> LeanBase<'z> {
    pub fn new(zone: &'z ZoneEntry) -> Self {
        Self {
            zone,
            part: super::part::GraphPart::new(),
            base: None,
        }
    }

    /// The roads so far.
    pub fn part(&self) -> &super::part::GraphPart {
        &self.part
    }

    /// The routes of the blocks so far.
    pub fn routes(&self) -> &[crate::GraphRoute] {
        self.base.as_ref().map_or(&[], |b| &b.base().routes)
    }

    /// Joins block `b`.
    pub fn push(&mut self, b: PartBlock) -> Result<(), String> {
        if b.details {
            return Err(format!(
                "block {}: carries its tiles' details (OCWBLK01, cut before spec 4.7.4 Q11): a lean ride needs OCWBLK02 blocks",
                b.block.name()
            ));
        }
        if !self.part.add(b.block, &b.graph, b.junctions)? {
            return Ok(());
        }
        self.part.set_identity(self.zone.road_identity());
        match self.base.as_mut() {
            Some(p) => p.absorb(b.package),
            None => {
                let mut p = b.package;
                p.set_tile_details(true);
                p.set_head(head_of(self.zone));
                self.base = Some(p);
                Ok(())
            }
        }
    }

    /// The base with the part's graph and junction rules, the part, and
    /// the graph's fingerprint.
    pub fn finish(self) -> Result<(StreamedPackage, super::part::GraphPart, u64), String> {
        let zone = self.zone;
        let mut base = self
            .base
            .ok_or_else(|| format!("zone {}: no graph blocks", zone.zone))?;
        let g = self.part.graph();
        let fp = g.fingerprint();
        let junctions = self.part.junctions(&g, fp);
        base.set_part_graph(g, fp, junctions);
        Ok((base, self.part, fp))
    }
}

/// [`grow_part`] on a base that is already riding (a lean ride's next
/// graph blocks, spec 4.7.4 *The browser's lean grid ride*): the blocks
/// are absorbed into `base` (its resident tiles' parts stay), the part's
/// graph and junction rules replace the base's. Returns the part graph's
/// fingerprint and whether anything was added.
pub fn grow_part_into(
    part: &mut super::part::GraphPart,
    base: &mut StreamedPackage,
    blocks: Vec<PartBlock>,
) -> Result<(u64, bool), String> {
    let mut added = false;
    for b in blocks {
        if b.details {
            return Err(format!(
                "block {}: carries its tiles' details (OCWBLK01): a lean ride needs OCWBLK02 blocks",
                b.block.name()
            ));
        }
        let again = part.was_loaded(&b.block);
        if !part.add(b.block, &b.graph, b.junctions)? {
            continue;
        }
        // A block back after a drop (spec 4.7.5 E2): its region, look …
        // stayed in the base; its places and tunnels (taken out with the
        // drop, E2 part 2) come back.
        if again {
            if let Some(frame) = utm_frame_of(base) {
                base.restore_block_extras(&b.package, b.block.rect_in(&frame));
            }
        } else {
            base.absorb(b.package)?;
        }
        added = true;
    }
    if !added {
        return Ok((0, false));
    }
    let g = part.graph();
    let fp = g.fingerprint();
    let junctions = part.junctions(&g, fp);
    base.set_part_graph(g, fp, junctions);
    Ok((fp, true))
}

/// Blocks `drop` dropped from `part` on a base that is riding (spec 4.7.5
/// E2: the blocks behind a rider, [`super::part::GraphPart::drop_block`]):
/// the part's graph – the dropped roads now tombstones, every other index
/// the same – and its junction rules replace the base's. The places and
/// landmarks in the dropped blocks and the tunnel sections and road layers
/// of their roads leave the base too (spec 4.7.5 E2 part 2,
/// [`StreamedPackage::drop_block_extras`]); the region, the look and the
/// other small parts stay. Returns the part graph's fingerprint and
/// whether anything was dropped.
pub fn drop_part_blocks(
    part: &mut super::part::GraphPart,
    base: &mut StreamedPackage,
    drop: &[super::GridBlock],
) -> Result<(u64, bool), String> {
    let mut dropped = Vec::new();
    for b in drop {
        if part.drop_block(b)? {
            dropped.push(*b);
        }
    }
    if dropped.is_empty() {
        return Ok((0, false));
    }
    let g = part.graph();
    let fp = g.fingerprint();
    drop_extras_of(base, part, &dropped, &g);
    let junctions = part.junctions(&g, fp);
    base.set_part_graph(g, fp, junctions);
    Ok((fp, true))
}

/// The UTM frame of a grid base's metres (`None`: not a grid's).
pub fn utm_frame_of(base: &StreamedPackage) -> Option<crate::geo::UtmFrame> {
    match base.base().projection {
        Some(crate::geo::Projection::Utm(f)) => Some(f),
        _ => None,
    }
}

/// Takes the small parts of the blocks `dropped` (dropped from `part`, its
/// graph now `graph`) out of `base` (spec 4.7.5 E2 part 2).
pub fn drop_extras_of(
    base: &mut StreamedPackage,
    part: &super::part::GraphPart,
    dropped: &[super::GridBlock],
    graph: &crate::graph::RoadGraph,
) -> crate::package::ExtrasDropped {
    let Some(frame) = utm_frame_of(base) else {
        return Default::default();
    };
    let gone: Vec<_> = dropped.iter().map(|b| b.rect_in(&frame)).collect();
    let held: Vec<_> = part.blocks().iter().map(|b| b.rect_in(&frame)).collect();
    base.drop_block_extras(&gone, &held, graph)
}
