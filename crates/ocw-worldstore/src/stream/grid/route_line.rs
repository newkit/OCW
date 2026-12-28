//! Where a stored route of a grid zone runs, read from the graph blocks it
//! crosses and no others (spec 3.2.8 stage 6): the line the globe draws of
//! a chosen route, and the places a ride on it opens its roads around.
//!
//! The list of maps says in which block a route starts; the route itself
//! is there, as roads by their stable ids. A road that is in none of the
//! blocks read is looked for in the block nearest to where the line got to.
//! Sans I/O over any [`RangeFetch`]; the blocks are kept as a ride's.

use std::collections::{BTreeSet, HashMap};

use ocw_world::geo::UtmFrame;
use ocw_world::graph::{Edge, EdgeId};
use ocw_world::graph_route::{GraphRoute, RouteStep};
use ocw_world::grid::GridBlock;
use ocw_world::grid::assemble::read_part_block;
use ocw_world::grid::cut::BlockGraph;
use ocw_world::grid::files::ZoneEntry;

use super::{GridVersion, fetch_block};
use crate::stream::{ChunkStore, RangeFetch};

/// A route that is still not whole after this many blocks is given up.
pub const MAX_ROUTE_BLOCKS: usize = 48;

/// A route on the map: (latitude, longitude, height m) points, the height
/// NaN where the road has no profile.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RouteLine {
    pub points: Vec<[f64; 3]>,
    /// The blocks read for it.
    pub blocks: Vec<String>,
}

impl RouteLine {
    /// Places every `step_m` along it, its two ends among them.
    pub fn every(&self, step_m: f64) -> Vec<(f64, f64)> {
        let mut out: Vec<(f64, f64)> = Vec::new();
        for p in &self.points {
            let at = (p[0], p[1]);
            let far = out
                .last()
                .is_none_or(|l| ocw_world::aero::distance_km(*l, at) * 1000.0 >= step_m);
            if far {
                out.push(at);
            }
        }
        if let Some(p) = self.points.last() {
            out.push((p[0], p[1]));
        }
        out
    }
}

/// The blocks read so far.
struct Blocks<'a> {
    zone: &'a ZoneEntry,
    frame: UtmFrame,
    /// Each block's place in the zone's list and its square.
    squares: Vec<(usize, [f64; 2], [f64; 2])>,
    read: BTreeSet<usize>,
    edges: HashMap<EdgeId, Edge>,
    routes: Vec<GraphRoute>,
}

impl<'a> Blocks<'a> {
    fn new(zone: &'a ZoneEntry) -> Result<Self, String> {
        let frame = zone.frame()?;
        let squares = zone
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(i, b)| {
                let (lo, hi) = GridBlock::parse(&b.name)?.rect_in(&frame);
                Some((i, lo, hi))
            })
            .collect();
        Ok(Self {
            zone,
            frame,
            squares,
            read: BTreeSet::new(),
            edges: HashMap::new(),
            routes: Vec::new(),
        })
    }

    async fn read<F: RangeFetch, S: ChunkStore>(
        &mut self,
        fetch: &F,
        v: &GridVersion,
        keep: Option<&S>,
        i: usize,
    ) -> Result<(), String> {
        let b = &self.zone.blocks[i];
        let (bytes, _) = fetch_block(fetch, &v.base_url, b, keep, v.root_sha256.is_some()).await?;
        let pb = read_part_block(self.zone, &bytes)?;
        self.routes.extend(pb.package.base().routes.iter().cloned());
        // (An older block, OCWBLK02, names a road cut at its border by the
        // whole road, which stands beside its pieces.)
        let BlockGraph { graph, info } = pb.graph;
        for e in graph.edges.into_iter().chain(info.whole.edges) {
            self.edges.insert(e.id, e);
        }
        self.read.insert(i);
        Ok(())
    }

    /// The unread block nearest `p`.
    fn next(&self, p: [f64; 2]) -> Option<usize> {
        let away = |lo: &[f64; 2], hi: &[f64; 2]| {
            let d = |k: usize| (lo[k] - p[k]).max(p[k] - hi[k]).max(0.0);
            d(0).hypot(d(1))
        };
        self.squares
            .iter()
            .filter(|(i, ..)| !self.read.contains(i))
            .min_by(|a, b| away(&a.1, &a.2).total_cmp(&away(&b.1, &b.2)))
            .map(|(i, ..)| *i)
    }
}

/// The part of `e` from `from_m` to `to_m` (metres from its first vertex),
/// in that direction: (x, z, height).
fn part(e: &Edge, from_m: f64, to_m: f64) -> Vec<[f64; 3]> {
    let (lo, hi) = (from_m.min(to_m), from_m.max(to_m));
    let mut out = Vec::new();
    let mut along = 0.0_f64;
    let at = |a: [f64; 2], b: [f64; 2], t: f64, m: f64| {
        let h = e.height_at(m).unwrap_or(f64::NAN);
        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, h]
    };
    for s in e.points.windows(2) {
        let len = (s[1][0] - s[0][0]).hypot(s[1][1] - s[0][1]);
        let (a, b) = (along.max(lo), (along + len).min(hi));
        if len > 0.0 && a < b {
            if out.is_empty() {
                out.push(at(s[0], s[1], (a - along) / len, a));
            }
            out.push(at(s[0], s[1], (b - along) / len, b));
        }
        along += len;
    }
    if from_m > to_m {
        out.reverse();
    }
    out
}

/// The line of the route `name` of `zone`, which starts in `start_block`
/// (empty: the zone's list says it).
pub async fn route_line<F: RangeFetch, S: ChunkStore>(
    fetch: &F,
    v: &GridVersion,
    zone: &ZoneEntry,
    name: &str,
    start_block: &str,
    keep: Option<&S>,
) -> Result<RouteLine, String> {
    let start_block = match start_block {
        "" => zone
            .routes
            .iter()
            .find(|r| r.name == name)
            .map(|r| r.start_block.as_str())
            .ok_or_else(|| format!("the map lists no route {name:?}"))?,
        b => b,
    };
    let first = zone
        .blocks
        .iter()
        .position(|b| b.name == start_block)
        .ok_or_else(|| format!("no graph block {start_block}"))?;
    let mut blocks = Blocks::new(zone)?;
    blocks.read(fetch, v, keep, first).await?;
    let route = blocks
        .routes
        .iter()
        .find(|r| r.name == name)
        .cloned()
        .ok_or_else(|| format!("no route {name:?} in block {start_block}"))?;
    let mut line: Vec<[f64; 3]> = Vec::new();
    for step in &route.steps {
        let more = match step {
            RouteStep::Turnaround => continue,
            RouteStep::Track(t) => t
                .points
                .iter()
                .map(|p| [p.x, p.z, p.y.unwrap_or(f64::NAN)])
                .collect(),
            RouteStep::Edge { id, from_m, to_m } => {
                while !blocks.edges.contains_key(id) {
                    let at = match line.last() {
                        Some(p) => [p[0], p[1]],
                        None => {
                            let s = blocks.squares.iter().find(|s| s.0 == first);
                            s.map_or([0.0; 2], |s| {
                                [(s.1[0] + s.2[0]) / 2.0, (s.1[1] + s.2[1]) / 2.0]
                            })
                        }
                    };
                    let next = blocks
                        .next(at)
                        .filter(|_| blocks.read.len() < MAX_ROUTE_BLOCKS)
                        .ok_or_else(|| format!("a road of the route {name:?} is not on the map"))?;
                    blocks.read(fetch, v, keep, next).await?;
                }
                part(&blocks.edges[id], *from_m, *to_m)
            }
        };
        line.extend(more);
    }
    Ok(RouteLine {
        points: line
            .into_iter()
            .map(|p| {
                let (lat, lon) = blocks.frame.unproject([p[0], p[1]]);
                [lat, lon, p[2]]
            })
            .collect(),
        blocks: blocks
            .read
            .iter()
            .map(|&i| zone.blocks[i].name.clone())
            .collect(),
    })
}
