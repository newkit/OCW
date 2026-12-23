//! The grid of a region built in pieces (spec 4.7.3 Q7 (C), pass 3): the
//! region's solved roads (`world-builder roads`) and its pieces (`package
//! --roads FILE --bbox PIECE`, each its own tiles plus a margin) cut into
//! the grid's files of one zone – the same files as the whole region's
//! package cut by [`super::files::grid_files`], while no process holds
//! more than one piece's tiles.
//!
//! - **Tiles:** each piece gives the tiles it owns (the caller's `own`,
//!   the tile's middle in the piece's box); its margin tiles are dropped. A
//!   tile owned twice is an error.
//! - **Graph blocks:** cut once from the roads file's graph, so they heal
//!   into exactly that graph in the client ([`super::cut::heal`]: one
//!   fingerprint); every piece must carry the same graph.
//! - **The package-wide parts** each come from the piece that owns them:
//!   places, landmarks, bus stops and car parks by the tile of their
//!   position; the traffic rules, signals and tunnel sections of an edge
//!   by the tile of its middle (the middle of its end vertices); the
//!   mini-roundabouts by their vertex. Something no piece owns (a road
//!   leaving the region's tiles) comes from the first piece that has it.
//!   The junction rules and places (`JNCT`), the roads' layers (`RLYR`),
//!   the region, projection and time zone come from the roads file; the
//!   routes, the bus lines and the aerodromes from the roads file when it
//!   has them, else from the first piece (bus lines then point at their
//!   stops by OSM node); the rest of the package constants (palette) from
//!   the first piece.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::GridTile;
use super::cut::{BlockFormat, cut_package_on, grid_frame};
use super::files::{
    GridFileList, TileEntry, ZoneEntry, block_entry, tile_entry, write_block, write_tile_on,
    zone_entry,
};
use crate::geo::UtmFrame;
use crate::graph::{EdgeId, RoadGraph};
use crate::junction::section::{JunctionData, MiniRoundabouts};
use crate::landmarks::Landmark;
use crate::package::{TileKey, WorldPackage};
use crate::places::{Place, Places};
use crate::traffic::{BusStop, EdgeRules, NodeControl, ParkingArea, TrafficData};
use crate::tunnels::{Section, TunnelSections};

/// A value with whether its owner gave it (`true`) or only the first piece
/// that had it.
type Owned<V> = (bool, V);

fn put<K: Ord, V>(m: &mut BTreeMap<K, Owned<V>>, k: K, own: bool, v: V) {
    match m.get(&k) {
        Some((true, _)) => {}
        Some((false, _)) if !own => {}
        _ => {
            m.insert(k, (own, v));
        }
    }
}

/// What the pieces gave so far, cut into the grid at [`PieceGrid::finish`].
pub struct PieceGrid {
    frame: UtmFrame,
    /// The roads file's package (graph, `JNCT`, `RLYR`, region,
    /// projection, time zone; perhaps routes, bus lines, aerodromes).
    roads: WorldPackage,
    name: String,
    fingerprint: u64,
    /// The first piece without its tiles: the header and package constants.
    first: Option<WorldPackage>,
    tiles: BTreeMap<TileKey, TileEntry>,
    places: Vec<Place>,
    landmarks: Vec<Landmark>,
    stops: Vec<BusStop>,
    parking: Vec<ParkingArea>,
    rules: BTreeMap<EdgeId, Owned<EdgeRules>>,
    controls: BTreeMap<EdgeId, Owned<Vec<NodeControl>>>,
    tunnels: BTreeMap<u64, Owned<Vec<Section>>>,
    roundabouts: BTreeMap<u32, bool>,
    /// Count of pieces given.
    pieces: usize,
    /// The roads' pieces in the 8 km blocks (the tiles' strip ids, spec
    /// 4.7.5 E1).
    table: super::keyed::PieceTable,
}

/// What one piece gave.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PieceReport {
    pub tiles: usize,
    pub own_tiles: usize,
    pub places: usize,
    pub landmarks: usize,
    pub stops: usize,
    pub parking: usize,
    pub edges: usize,
}

impl PieceGrid {
    /// A grid on the region's solved roads `roads` (a package without
    /// tiles, on the grid), its zone named `name` (default: the roads
    /// file's name).
    pub fn new(roads: WorldPackage, name: Option<String>) -> Result<Self, String> {
        let frame = grid_frame(&roads)?;
        let g = roads
            .graph
            .as_ref()
            .ok_or("the roads file has no road graph")?;
        let fingerprint = g.fingerprint();
        let table = super::keyed::PieceTable::of(g, &frame);
        Ok(Self {
            table,
            frame,
            name: name.unwrap_or_else(|| roads.name.clone()),
            fingerprint,
            roads,
            first: None,
            tiles: BTreeMap::new(),
            places: Vec::new(),
            landmarks: Vec::new(),
            stops: Vec::new(),
            parking: Vec::new(),
            rules: BTreeMap::new(),
            controls: BTreeMap::new(),
            tunnels: BTreeMap::new(),
            roundabouts: BTreeMap::new(),
            pieces: 0,
        })
    }

    /// The zone's frame.
    pub fn frame(&self) -> UtmFrame {
        self.frame
    }

    fn graph(&self) -> &RoadGraph {
        self.roads.graph.as_deref().expect("checked in new")
    }

    /// Takes one piece: the tile files of the tiles it owns (`own`), and
    /// its owned package-wide parts for [`Self::finish`].
    pub fn add_piece(
        &mut self,
        piece: &WorldPackage,
        own: &dyn Fn(TileKey) -> bool,
    ) -> Result<(GridFileList, PieceReport), String> {
        let pg = piece
            .graph
            .as_ref()
            .ok_or_else(|| format!("{}: no road graph", piece.name))?;
        if pg.fingerprint() != self.fingerprint {
            return Err(format!(
                "{}: its road graph {:016x} is not the roads file's {:016x} (build the piece with package --roads of this file)",
                piece.name,
                pg.fingerprint(),
                self.fingerprint
            ));
        }
        if grid_frame(piece)? != self.frame {
            return Err(format!("{}: another UTM frame", piece.name));
        }
        if let Some(f) = &self.first
            && (f.origin, f.tile_size_m, f.samples)
                != (piece.origin, piece.tile_size_m, piece.samples)
        {
            return Err(format!(
                "{}: another origin, tile size or samples than {}",
                piece.name, f.name
            ));
        }
        let size = f64::from(piece.tile_size_m);
        let owns = |p: [f64; 2]| own(TileKey::containing(p, size));
        let owns32 = |p: [f32; 2]| owns([f64::from(p[0]), f64::from(p[1])]);
        let mut report = PieceReport {
            tiles: piece.tiles.len(),
            ..Default::default()
        };
        // The own tiles.
        let mut files = Vec::new();
        for &key in piece.tiles.keys().filter(|k| own(**k)) {
            let t = GridTile::of_key(&self.frame, key).ok_or("not on the grid")?;
            if self.tiles.contains_key(&key) {
                return Err(format!(
                    "{}: tile {} is owned by an earlier piece too (overlapping boxes)",
                    piece.name,
                    t.name()
                ));
            }
            let bytes = write_tile_on(piece, &self.frame, key, Some(&self.table))?;
            self.tiles.insert(key, tile_entry(t, &bytes)?);
            files.push((t.path(), bytes));
            report.own_tiles += 1;
        }
        // Places, landmarks, stops and car parks by their position.
        if let Some(pl) = &piece.places {
            let n = (self.places.len(), self.landmarks.len());
            self.places
                .extend(pl.places.iter().filter(|x| owns32(x.pos)).cloned());
            self.landmarks
                .extend(pl.landmarks.iter().filter(|x| owns32(x.pos)).cloned());
            report.places = self.places.len() - n.0;
            report.landmarks = self.landmarks.len() - n.1;
        }
        // The edges by their middle.
        let g = self.graph();
        let mid = |e: &crate::graph::Edge| {
            let (a, b) = (g.vertices[e.from.0 as usize], g.vertices[e.to.0 as usize]);
            [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]
        };
        let owned: BTreeSet<EdgeId> = g
            .edges
            .iter()
            .filter(|e| owns(mid(e)))
            .map(|e| e.id)
            .collect();
        let own_vertex: Vec<bool> = g.vertices.iter().map(|&p| owns(p)).collect();
        report.edges = owned.len();
        if let Some(t) = piece.traffic.as_deref() {
            let n = (self.stops.len(), self.parking.len());
            self.stops
                .extend(t.stops.iter().filter(|s| owns32(s.pos)).cloned());
            self.parking
                .extend(t.parking.iter().filter(|s| owns32(s.pos)).cloned());
            report.stops = self.stops.len() - n.0;
            report.parking = self.parking.len() - n.1;
            for (id, r) in &t.edges {
                put(&mut self.rules, *id, owned.contains(id), *r);
            }
            let mut by_edge: BTreeMap<EdgeId, Vec<NodeControl>> = BTreeMap::new();
            for c in &t.controls {
                by_edge.entry(c.edge).or_default().push(*c);
            }
            for (id, v) in by_edge {
                put(&mut self.controls, id, owned.contains(&id), v);
            }
        }
        if let Some(tu) = &piece.look.tunnels {
            for (id, s) in &tu.edges {
                put(
                    &mut self.tunnels,
                    *id,
                    owned.contains(&EdgeId(*id)),
                    s.clone(),
                );
            }
        }
        if let Some(m) = piece
            .junctions
            .as_ref()
            .and_then(|j| j.mini_roundabouts.as_ref())
        {
            for &v in &m.vertices {
                let o = own_vertex.get(v as usize).copied().unwrap_or(false);
                let e = self.roundabouts.entry(v).or_insert(o);
                *e |= o;
            }
        }
        if self.first.is_none() {
            let mut f = piece.cut(&BTreeSet::new());
            super::cut::without_tile_details(&mut f);
            f.graph = None;
            self.first = Some(f);
        }
        self.pieces += 1;
        Ok((files, report))
    }

    /// The zone's package-wide parts as one package without tiles (the
    /// whole region's package less its tiles and their details).
    pub fn package(&self) -> Result<WorldPackage, String> {
        let first = self.first.as_ref().ok_or("no pieces")?;
        let roads = &self.roads;
        let mut p = first.clone();
        p.name.clone_from(&self.name);
        p.graph.clone_from(&roads.graph);
        p.region.clone_from(&roads.region);
        p.time_zone.clone_from(&roads.time_zone);
        p.projection = roads.projection;
        p.look.road_layers.clone_from(&roads.look.road_layers);
        if !roads.routes.is_empty() {
            p.routes.clone_from(&roads.routes);
        }
        if roads.aero.is_some() {
            p.aero.clone_from(&roads.aero);
        }
        let mut places = self.places.clone();
        Places::normalise(&mut places);
        let mut landmarks = self.landmarks.clone();
        crate::landmarks::normalise(&mut landmarks);
        if p.places.is_some() || !places.is_empty() || !landmarks.is_empty() {
            p.places = Some(Places { places, landmarks });
        }
        // Junction rules and places from the roads file, the
        // mini-roundabouts by vertex.
        let index = roads
            .junctions
            .as_ref()
            .and_then(|j| j.index.clone())
            .or_else(|| first.junctions.as_ref().and_then(|j| j.index.clone()));
        let mini = first
            .junctions
            .as_ref()
            .and_then(|j| j.mini_roundabouts.as_ref())
            .map(|m| MiniRoundabouts {
                vertex_count: m.vertex_count,
                vertices: self.roundabouts.keys().copied().collect(),
            });
        p.junctions = (index.is_some() || mini.is_some()).then(|| {
            Arc::new(JunctionData {
                index,
                strip_edges: None,
                mini_roundabouts: mini,
                wire: None,
            })
        });
        if let Some(ft) = first.traffic.as_deref() {
            let mut t = TrafficData {
                country: ft.country,
                edges: self.rules.iter().map(|(k, (_, v))| (*k, *v)).collect(),
                controls: self
                    .controls
                    .values()
                    .flat_map(|(_, v)| v.iter().copied())
                    .collect(),
                stops: Vec::new(),
                bus_routes: Vec::new(),
                parking: self.parking.clone(),
                blocks: Default::default(),
            };
            // As the builder lists them: nodes in the extract's (id) order,
            // then the ways by id.
            t.parking
                .sort_by_key(|a| (a.osm_id < 0, a.osm_id.unsigned_abs()));
            match roads
                .traffic
                .as_deref()
                .filter(|r| !r.bus_routes.is_empty())
            {
                Some(r) => {
                    t.stops.clone_from(&r.stops);
                    t.bus_routes.clone_from(&r.bus_routes);
                }
                None => {
                    t.stops = self.stops.clone();
                    t.stops.sort_by_key(|s| s.osm_node);
                    // The first piece's lines, their stops found by OSM node.
                    let at: BTreeMap<i64, u32> = t
                        .stops
                        .iter()
                        .enumerate()
                        .map(|(i, s)| (s.osm_node, i as u32))
                        .collect();
                    t.bus_routes = ft
                        .bus_routes
                        .iter()
                        .map(|r| {
                            let mut r = r.clone();
                            r.stops = r
                                .stops
                                .iter()
                                .filter_map(|&i| ft.stops.get(i as usize))
                                .filter_map(|s| at.get(&s.osm_node).copied())
                                .collect();
                            r
                        })
                        .collect();
                }
            }
            t.sort();
            p.traffic = Some(Arc::new(t));
        }
        if first.look.tunnels.is_some() || !self.tunnels.is_empty() {
            p.look.tunnels = Some(TunnelSections {
                edges: self
                    .tunnels
                    .iter()
                    .map(|(k, (_, v))| (*k, v.clone()))
                    .collect(),
            });
        }
        Ok(p)
    }

    /// The graph blocks and the zone's index entry, after every piece.
    pub fn finish(self) -> Result<(ZoneEntry, GridFileList), String> {
        let pkg = self.package()?;
        let keys: BTreeSet<TileKey> = self.tiles.keys().copied().collect();
        let mut files = Vec::new();
        let mut blocks = Vec::new();
        for part in cut_package_on(&pkg, &keys, BlockFormat::V3Keyed)? {
            let bytes = write_block(&part)?;
            blocks.push(block_entry(&part, &bytes));
            files.push((part.block.path(), bytes));
        }
        let tiles = self.tiles.into_values().collect();
        Ok((
            zone_entry(&pkg, &self.frame, blocks, tiles, super::BLOCK_TILES),
            files,
        ))
    }

    /// How many items no piece owned and came from the first piece that
    /// had them: traffic rules, signal lists, tunnel sections,
    /// mini-roundabouts.
    pub fn unowned(&self) -> [usize; 4] {
        [
            self.rules.values().filter(|v| !v.0).count(),
            self.controls.values().filter(|v| !v.0).count(),
            self.tunnels.values().filter(|v| !v.0).count(),
            self.roundabouts.values().filter(|v| !**v).count(),
        ]
    }

    /// Pieces given so far.
    pub fn pieces(&self) -> usize {
        self.pieces
    }
}
