//! The OSM `layer` of the roads (section `RLYR`; the lamp check's levels,
//! spec 4.6 *Street lamps*, v9.10): which roads lie on another level than
//! the ground's – the one fact besides `bridge` and `tunnel` (flags of the
//! graph's edges) that tells two roads at one spot apart. The client has
//! no OSM tags, so the world builder stores the layer of every graph edge
//! whose way has one other than 0, by stable edge id. Optional,
//! package-wide and small (Tenerife: about 4400 layered ways); a package
//! without it reads every road as layer 0.
//!
//! ```text
//! layout version: u8 (1)
//! count: u32, then per edge (growing ids): stable edge id u64, layer i8
//! ```

use std::collections::BTreeMap;

use crate::graph::Edge;
use crate::package::Bytes;

/// Section tag of the roads' OSM layers.
pub const ROAD_LAYERS_TAG: &[u8; 4] = b"RLYR";
const ROAD_LAYERS_VERSION: u8 = 1;

/// The OSM `layer` of the graph's edges that have one other than 0.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RoadLayers {
    pub edges: BTreeMap<u64, i8>,
}

impl RoadLayers {
    /// The layer of `e` (0 where none is stored, also without a section).
    pub fn of(this: Option<&Self>, e: &Edge) -> i8 {
        this.and_then(|l| l.edges.get(&e.id.0).copied())
            .unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.edges.is_empty()
    }
}

/// Writes the section payload.
pub fn write_road_layers(l: &RoadLayers, b: &mut Vec<u8>) {
    b.push(ROAD_LAYERS_VERSION);
    b.extend((l.edges.len() as u32).to_le_bytes());
    for (&id, &layer) in &l.edges {
        b.extend(id.to_le_bytes());
        b.push(layer as u8);
    }
}

/// Reads the section payload (a newer layout: "not supported").
pub fn read_road_layers(bytes: &[u8]) -> Result<RoadLayers, String> {
    let mut r = Bytes::new(bytes);
    let version = r.u8()?;
    if version != ROAD_LAYERS_VERSION {
        return Err(format!("road layers layout {version} not supported"));
    }
    let n = r.u32()?;
    let mut edges = BTreeMap::new();
    for _ in 0..n {
        let id = r.u64()?;
        let layer = r.u8()? as i8;
        edges.insert(id, layer);
    }
    r.finish("road layers section")?;
    Ok(RoadLayers { edges })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn road_layers_round_trip() {
        let l = RoadLayers {
            edges: BTreeMap::from([(7, -1), (12, 2), (900, 1)]),
        };
        let mut b = Vec::new();
        write_road_layers(&l, &mut b);
        assert_eq!(read_road_layers(&b).unwrap(), l);
        let mut newer = b.clone();
        newer[0] = 9;
        assert!(
            read_road_layers(&newer)
                .unwrap_err()
                .contains("not supported")
        );
    }
}
