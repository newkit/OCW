//! Which surface a point of the ground belongs to where two ways lie on
//! each other at one height (spec 4.8.10 R3 *One road surface*, v-next):
//! one of them, everywhere the same one – for the drawing of every tile,
//! the server and the rider's prediction. The bigger way keeps its surface
//! whole: the higher class, then the wider, then the older OSM way; the
//! smaller one ends at its edge. A junction surface or a place counts as
//! its biggest road.
//!
//! Only what the road graph knows decides (never an edge's number: it
//! differs between the server and a rider's blocks, and with the order the
//! blocks came in).

use super::place::StoredPlace;
use super::{JunctionSet, Patch};
use crate::graph::{RoadClass, RoadGraph};

/// Two surfaces within this height of each other are one (m). Farther
/// apart they are ways above each other: passages and walls (4.8.6).
pub const ONE_HEIGHT_M: f64 = 0.3;

/// What draws a surface: of the same road, a place before a junction
/// surface before the road's strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Piece {
    Place,
    Junction,
    Strip,
}

/// A surface's rank: the smaller one keeps the ground.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Rank {
    pub class: RoadClass,
    /// Minus the width (mm).
    pub narrow_mm: i32,
    pub osm_way: i64,
    pub piece: Piece,
    /// The strip's edge by its stable id, a junction's or place's centre
    /// (cm).
    pub at: [i64; 2],
}

impl Rank {
    /// Behind every road: the fans between strips.
    pub const LAST: Self = Self {
        class: RoadClass::Path,
        narrow_mm: i32::MAX,
        osm_way: i64::MAX,
        piece: Piece::Strip,
        at: [i64::MAX; 2],
    };

    /// A strip of no known road.
    pub fn loose(class: RoadClass, width_m: f64, n: usize) -> Self {
        Self {
            class,
            narrow_mm: -mm(width_m),
            osm_way: i64::MAX,
            piece: Piece::Strip,
            at: [n as i64, 0],
        }
    }

    /// The strips of edge `ei`.
    pub fn strip(g: &RoadGraph, ei: usize) -> Self {
        let e = &g.edges[ei];
        Self {
            class: e.class,
            narrow_mm: -mm(e.width_m),
            osm_way: e.osm_way,
            piece: Piece::Strip,
            at: [e.id.0 as i64, 0],
        }
    }

    fn surface(
        g: &RoadGraph,
        edges: impl Iterator<Item = usize>,
        piece: Piece,
        c: [f64; 2],
    ) -> Self {
        let best = edges
            .filter(|&e| e < g.edges.len())
            .map(|e| Self::strip(g, e))
            .min()
            .unwrap_or(Self::LAST);
        Self {
            piece,
            at: c.map(|v| (v * 100.0).round() as i64),
            ..best
        }
    }

    /// Junction surface `p`.
    pub fn patch(g: &RoadGraph, p: &Patch) -> Self {
        let edges = p.arms.iter().map(|a| a.edge).chain(p.inner.iter().copied());
        Self::surface(g, edges, Piece::Junction, [p.centre[0], p.centre[2]])
    }

    /// Place `p`.
    pub fn place(g: &RoadGraph, p: &StoredPlace) -> Self {
        let edges = p.members.iter().map(|m| m.edge as usize);
        Self::surface(g, edges, Piece::Place, p.centre)
    }
}

fn mm(v: f64) -> i32 {
    (v * 1000.0).round() as i32
}

impl JunctionSet {
    /// The rank of stored place `i`.
    pub fn place_rank(&self, g: &RoadGraph, i: usize) -> Rank {
        self.stored_places()
            .get(i)
            .map_or(Rank::LAST, |p| Rank::place(g, p))
    }
}
