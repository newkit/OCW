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
    let frame = zone.frame()?;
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
    Ok(Assembled {
        package,
        whole_graph,
        blocks: n,
        details_in_tiles,
    })
}
