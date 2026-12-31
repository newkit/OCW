//! Junction surfaces in the road meshes (spec §4.8.8, stage J1): the
//! renderer's side of `ocw_world::junction`, on the current packages.
//!
//! Per tile, every road strip is matched to its graph edge (by geometry:
//! its points lie on the edge's polyline) and shaped by the pure junction
//! module: trimmed at the mouths, re-heighted along a side road's blend,
//! mitred at way splits ([`road_mesh::road_meshes_rows`] draws it along
//! its rows). The tile draws the patches of the vertices inside it, whole
//! (also where a junction reaches into the neighbouring tile, whose strips
//! are trimmed by the same function): the surface in the main road's
//! layer, colour and frame, the markings at the mouths (the §4.8.8 Q2
//! fallback: a through road's centre line continues, its edge lines break
//! on the sides where other roads leave, the side roads' lines end at
//! their mouths; no lines across other junctions), and the outline's lip,
//! shoulder, skirt or wall, with kerb and sidewalk where the roads have
//! them (§4.8.8 Q4 fallback). The terrain is lowered under the patches
//! (5 cm under the surface), whose corners reach beyond the strips'
//! settled ground.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use bevy::prelude::*;
use ocw_world::graph::RoadGraph;
use ocw_world::junction::place::PlaceSurface;
use ocw_world::junction::rank::Rank;
use ocw_world::junction::section::{StripEdges, checked_strips};
use ocw_world::junction::{JunctionSet, Patch};
use ocw_world::package::RoadStrip;
use ocw_world::road_dress::{CycleLane, MarkCode};
use ocw_world::{RoadDress, RoadSurface, TileKey, WorldPackage};

use crate::one_surface::Round;
use crate::package::MeshArrays;
use crate::road_mesh::{
    BAND_KERB_M, DressLook, Kind, RoadContext, RoadMeshes, STRETCH_MOST, SideDress, code_b,
    laid_flat, side_dress, stretched,
};

/// The terrain is kept this far under a patch's drawn surface (m).
pub const TERRAIN_UNDER_M: f32 = 0.05;

/// The junctions of a package and which edges reach into each tile.
pub struct PackageJunctions {
    pub set: JunctionSet,
    tile_edges: Arc<HashMap<TileKey, Vec<u32>>>,
    /// The tunnel edges near each tile (their open stretches are drawn).
    tunnel_tiles: Arc<HashMap<TileKey, Vec<u32>>>,
    /// The edge of every strip (section `RDGE`), if the package has it for
    /// its graph: no geometric matching then. A streamed package's tiles
    /// bring theirs as they come (spec 4.7.4 Q11 (a)): added here by
    /// [`package_junctions`] for the same graph, never a rebuild (the
    /// user's log of 2026-12-14: every arrived tile rebuilt the whole
    /// zone's junctions, the browser at 4 fps).
    strip_edges: Arc<std::sync::RwLock<Option<StripEdges>>>,
    /// The surface and condition of the loaded tiles' roads, by edge: a
    /// place's roads need not have a strip in the tile that draws it.
    surfaces: Arc<std::sync::RwLock<HashMap<u32, (RoadSurface, ocw_world::RoadCondition)>>>,
    /// The graph's fingerprint the strip edges must have (computed once).
    graph_fingerprint: Arc<std::sync::OnceLock<u64>>,
    /// The package's profiles are reconciled with the junction surfaces
    /// and its terrain is settled under them (section `JNCT`, J2): the
    /// renderer leaves the terrain as it is.
    pub settled: bool,
    /// The vertices with a mini-roundabout (section `JMRB`, J3; growing):
    /// a disc painted on their junction surface.
    pub mini_roundabouts: Vec<u32>,
    /// The paths along a road, by place (J7): drawn as a band of its side.
    pub bands: Arc<ocw_world::junction::alongside::SideBands>,
    /// The stored places (spec 4.8.10 W2c (2b-4)) by the tile that draws
    /// them (their centre's) …
    place_home: Arc<HashMap<TileKey, Vec<u32>>>,
    /// … and by every tile their outline reaches (the terrain under them).
    place_tiles: Arc<HashMap<TileKey, Vec<u32>>>,
    /// The ways near each tile, for those passing under its roads
    /// ([`crate::passages`]).
    pub passages: Arc<ocw_world::passages::PassageIndex>,
}

impl PackageJunctions {
    /// `None` for a package without a road graph.
    pub fn new(pkg: &WorldPackage) -> Option<Self> {
        let g = pkg.graph.as_ref()?;
        let mut pj = Self::of_graph(g, f64::from(pkg.tile_size_m));
        if let Some(j) = &pkg.junctions {
            // The graph's fingerprint once (it serialises the graph).
            let fp = g.fingerprint();
            let _ = pj.graph_fingerprint.set(fp);
            let index = j
                .index
                .clone()
                .filter(|i| i.vertex_count as usize == g.vertices.len() && i.fingerprint == fp);
            pj.settled = index.as_ref().is_some_and(|i| i.settled());
            pj.set = JunctionSet::with_index(g, index);
            *pj.strip_edges.write().unwrap_or_else(|e| e.into_inner()) = j
                .strip_edges
                .as_ref()
                .filter(|s| s.fingerprint == fp)
                .cloned();
            pj.mini_roundabouts = j
                .mini_roundabouts_for(g)
                .map(|m| m.vertices.clone())
                .unwrap_or_default();
            pj.index_places(f64::from(pkg.tile_size_m));
            if let Some(e) = j.strip_edges.as_ref().filter(|e| e.fingerprint == fp) {
                pj.note_surfaces(pkg, e.tiles.iter());
            }
        }
        pj.set.set_tunnels(g, pkg.look.tunnels.as_ref());
        Some(pj)
    }

    /// The junctions of a road graph in tiles of `size` metres with its
    /// junction rules `index` (section `JNCT`, with any places): a place
    /// built and drawn without a package (tests, tools).
    pub fn of_index(
        g: &RoadGraph,
        size: f64,
        index: Arc<ocw_world::junction::section::JunctionIndex>,
    ) -> Self {
        let mut pj = Self::of_graph(g, size);
        pj.set = JunctionSet::with_index(g, Some(index));
        pj.index_places(size);
        pj
    }

    /// The tiles of the stored places (W2c (2b-4)).
    pub(crate) fn index_places(&mut self, size: f64) {
        let mut home: HashMap<TileKey, Vec<u32>> = HashMap::new();
        let mut tiles: HashMap<TileKey, Vec<u32>> = HashMap::new();
        for i in 0..self.set.place_count() {
            let Some(p) = self.set.place_scan(i) else {
                continue;
            };
            home.entry(TileKey::containing(p.centre, size))
                .or_default()
                .push(i as u32);
            let (lo, hi) = (p.lo, p.hi);
            if !lo[0].is_finite() {
                continue;
            }
            let (k0, k1) = (TileKey::containing(lo, size), TileKey::containing(hi, size));
            for x in k0.x..=k1.x {
                for z in k0.z..=k1.z {
                    tiles.entry(TileKey { x, z }).or_default().push(i as u32);
                }
            }
        }
        self.place_home = Arc::new(home);
        self.place_tiles = Arc::new(tiles);
    }

    /// The stored places whose outline reaches into tile `key` (their
    /// indices).
    pub fn places_reaching(&self, key: TileKey) -> &[u32] {
        self.place_tiles.get(&key).map_or(&[], Vec::as_slice)
    }

    /// The drawn places whose surface may reach into tile `key`.
    pub fn place_surfaces_near(
        &self,
        g: &RoadGraph,
        key: TileKey,
    ) -> Vec<Arc<ocw_world::junction::place::PlaceSurface>> {
        self.place_tiles
            .get(&key)
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .filter_map(|&i| self.set.place_surface(g, i as usize))
            .collect()
    }

    /// The junctions of a road graph in tiles of `size` metres.
    pub fn of_graph(g: &RoadGraph, size: f64) -> Self {
        let set = JunctionSet::new(g);
        let bands = ocw_world::junction::alongside::SideBands::new(g, set.side_paths());
        Self {
            set,
            tile_edges: Arc::new(ocw_world::junction::section::tile_edges(g, size)),
            tunnel_tiles: Arc::new(ocw_world::junction::section::tunnel_tiles(g, size)),
            strip_edges: Default::default(),
            surfaces: Default::default(),
            graph_fingerprint: Default::default(),
            settled: false,
            mini_roundabouts: Vec::new(),
            bands: Arc::new(bands),
            place_home: Default::default(),
            place_tiles: Default::default(),
            passages: Arc::new(ocw_world::passages::PassageIndex::new(g, size)),
        }
    }

    /// The same junctions for one piece of work (a tile's meshes, its
    /// lamps): the rules and surfaces it makes go with it
    /// ([`JunctionSet::fresh`]); the lookups over the whole graph and the
    /// strip edges are shared.
    pub fn fresh(&self) -> Self {
        Self {
            set: self.set.fresh(),
            tile_edges: self.tile_edges.clone(),
            tunnel_tiles: self.tunnel_tiles.clone(),
            strip_edges: self.strip_edges.clone(),
            surfaces: self.surfaces.clone(),
            graph_fingerprint: self.graph_fingerprint.clone(),
            settled: self.settled,
            mini_roundabouts: self.mini_roundabouts.clone(),
            bands: self.bands.clone(),
            place_home: self.place_home.clone(),
            place_tiles: self.place_tiles.clone(),
            passages: self.passages.clone(),
        }
    }

    /// Edges that may have strips in the tile `key`.
    pub fn tile_edges(&self, key: TileKey) -> &[u32] {
        self.tile_edges.get(&key).map_or(&[], Vec::as_slice)
    }

    /// The edge of each of the `count` strips of tile `key`: stored
    /// (section `RDGE`; [`checked_strips`]), else matched by geometry.
    pub fn strip_edges(
        &self,
        g: &RoadGraph,
        key: TileKey,
        strips: &[RoadStrip],
    ) -> Vec<Option<usize>> {
        let stored = self
            .strip_edges
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|s| s.tile(key, strips.len()))
            .map(<[u32]>::to_vec);
        match stored {
            Some(stored) => checked_strips(g, self.tile_edges(key), strips, &stored),
            None => match_strips(g, self.tile_edges(key), strips),
        }
    }

    /// Keeps the surfaces of the roads of `tiles` (tile, its strips' edges).
    fn note_surfaces<'a>(
        &self,
        pkg: &WorldPackage,
        tiles: impl Iterator<Item = (&'a TileKey, &'a Vec<u32>)>,
    ) {
        let mut have = self.surfaces.write().unwrap_or_else(|e| e.into_inner());
        for (k, edges) in tiles {
            let Some(t) = pkg.tiles.get(k).filter(|t| t.roads.len() == edges.len()) else {
                continue;
            };
            for (s, &e) in t.roads.iter().zip(edges) {
                have.entry(e).or_insert((s.surface, s.condition));
            }
        }
    }

    /// The looks of edges `edges` in this tile: their strips' (`own`), else
    /// the road's surface where a loaded tile has it, else that of another
    /// of them of the same way or class – never first a guess from the
    /// class (a tarmac track read as gravel, R3).
    fn looks_of(
        &self,
        g: &RoadGraph,
        own: &HashMap<usize, ArmLook>,
        edges: &[usize],
        plain: impl Fn(usize) -> ArmLook,
    ) -> Vec<ArmLook> {
        let mut out: Vec<Option<ArmLook>> = edges.iter().map(|e| own.get(e).cloned()).collect();
        {
            let have = self.surfaces.read().unwrap_or_else(|e| e.into_inner());
            for (o, e) in out.iter_mut().zip(edges).filter(|(o, _)| o.is_none()) {
                *o = have.get(&(*e as u32)).map(|&(surface, condition)| ArmLook {
                    surface,
                    condition,
                    ..plain(*e)
                });
            }
        }
        let known = out.clone();
        let like = |e: usize, same: &dyn Fn(usize) -> bool| {
            edges
                .iter()
                .zip(&known)
                .find(|(x, k)| **x != e && k.is_some() && same(**x))
                .and_then(|(_, k)| k.clone())
        };
        for (o, &e) in out.iter_mut().zip(edges).filter(|(o, _)| o.is_none()) {
            let me = &g.edges[e];
            let from = like(e, &|x| g.edges[x].osm_way == me.osm_way)
                .or_else(|| like(e, &|x| g.edges[x].class == me.class));
            let mut look = plain(e);
            if let Some(k) = from {
                look.surface = k.surface;
                look.condition = k.condition;
            }
            *o = Some(look);
        }
        out.into_iter().flatten().collect()
    }

    /// Adds the strip edges of `pkg`'s tiles this one does not have
    /// (a streamed package's new tiles on the same graph; an edge of a
    /// tile never changes while the graph is the same).
    fn add_strip_edges(&self, g: &RoadGraph, pkg: &WorldPackage) {
        let Some(new) = pkg.junctions.as_ref().and_then(|j| j.strip_edges.as_ref()) else {
            return;
        };
        let fp = *self.graph_fingerprint.get_or_init(|| g.fingerprint());
        if new.fingerprint != fp {
            return;
        }
        let missing = {
            let have = self.strip_edges.read().unwrap_or_else(|e| e.into_inner());
            match have.as_ref() {
                Some(h) => new.tiles.keys().any(|k| !h.tiles.contains_key(k)),
                None => !new.tiles.is_empty(),
            }
        };
        if !missing {
            return;
        }
        let known: std::collections::HashSet<TileKey> = {
            let have = self.strip_edges.read().unwrap_or_else(|e| e.into_inner());
            have.as_ref()
                .map(|h| h.tiles.keys().copied().collect())
                .unwrap_or_default()
        };
        self.note_surfaces(pkg, new.tiles.iter().filter(|(k, _)| !known.contains(k)));
        let mut have = self.strip_edges.write().unwrap_or_else(|e| e.into_inner());
        let h = have.get_or_insert_with(|| StripEdges {
            fingerprint: fp,
            tiles: Default::default(),
        });
        for (k, v) in &new.tiles {
            h.tiles.entry(*k).or_insert_with(|| v.clone());
        }
    }
}
/// What a package's junctions are made of: its road graph, its stored
/// junction rules (section `JNCT`) and its tile size. The versions of a
/// streamed package share the graph and the rules (spec §14 Phase 10 B2),
/// so they share their junctions too; their tiles' strip edges (`RDGE`,
/// which change with every arrived tile) are added to them
/// ([`PackageJunctions::add_strip_edges`]).
struct CacheEntry {
    graph: Weak<RoadGraph>,
    index: Option<Weak<ocw_world::junction::section::JunctionIndex>>,
    mini_roundabouts: usize,
    tile_size_m: f32,
    /// Made by the first task that asks, outside the cache's lock: only
    /// those of the same package wait for it (seconds for a big graph).
    junctions: Arc<OnceLock<Option<Arc<PackageJunctions>>>>,
}

fn stored_index(pkg: &WorldPackage) -> Option<&Arc<ocw_world::junction::section::JunctionIndex>> {
    pkg.junctions.as_ref().and_then(|j| j.index.as_ref())
}

fn mini_count(pkg: &WorldPackage) -> usize {
    pkg.junctions
        .as_ref()
        .and_then(|j| j.mini_roundabouts.as_ref())
        .map_or(0, |m| m.vertices.len())
}

impl CacheEntry {
    fn live(&self) -> bool {
        self.graph.strong_count() > 0 && self.index.as_ref().is_none_or(|s| s.strong_count() > 0)
    }

    fn is_for(&self, graph: &Arc<RoadGraph>, pkg: &WorldPackage) -> bool {
        let index = match (&self.index, stored_index(pkg)) {
            (None, None) => true,
            (Some(w), Some(j)) => std::ptr::eq(w.as_ptr(), Arc::as_ptr(j)),
            _ => false,
        };
        std::ptr::eq(self.graph.as_ptr(), Arc::as_ptr(graph))
            && index
            && self.mini_roundabouts == mini_count(pkg)
            && self.tile_size_m == pkg.tile_size_m
    }
}

static CACHE: Mutex<Vec<CacheEntry>> = Mutex::new(Vec::new());

/// The junctions of a resident package, made once per road graph (the
/// tiles of one package are built in parallel tasks; the versions of a
/// streamed package share theirs).
pub fn package_junctions(pkg: &Arc<WorldPackage>) -> Option<Arc<PackageJunctions>> {
    // `OCW_JUNCTIONS=off`: the strips as the package has them (before /
    // after comparisons, frame-rate A/B on one binary).
    if std::env::var("OCW_JUNCTIONS").is_ok_and(|v| v == "off") {
        return None;
    }
    let graph = pkg.graph.as_ref()?;
    let cell = {
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        cache.retain(CacheEntry::live);
        match cache.iter().find(|e| e.is_for(graph, pkg)) {
            Some(e) => e.junctions.clone(),
            None => {
                let cell = Arc::new(OnceLock::new());
                cache.push(CacheEntry {
                    graph: Arc::downgrade(graph),
                    index: stored_index(pkg).map(Arc::downgrade),
                    mini_roundabouts: mini_count(pkg),
                    tile_size_m: pkg.tile_size_m,
                    junctions: cell.clone(),
                });
                cell
            }
        }
    };
    let mut made = false;
    let j = cell.get_or_init(|| {
        made = true;
        PackageJunctions::new(pkg).map(Arc::new)
    });
    // Made for an older version of the package: this one's strip edges.
    if !made && let Some(j) = j {
        j.add_strip_edges(graph, pkg);
    }
    j.clone()
}

/// [`package_junctions`] for one piece of work ([`PackageJunctions::fresh`]):
/// what building a tile needs. The surfaces of the tiles ever built stayed
/// in the shared set before: 95 MB after two minutes in the Black Forest
/// (spec 10G *Where a phone's memory goes*).
pub fn work_junctions(pkg: &Arc<WorldPackage>) -> Option<PackageJunctions> {
    package_junctions(pkg).map(|j| j.fresh())
}

/// Who a part of the road meshes belongs to (the analysis test).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Owner {
    /// The strips of a graph edge.
    Edge(usize),
    /// The junction surface of a vertex.
    Patch(u32),
    /// A strip matched to no edge.
    Strip(usize),
}

/// A tile's roads, shaped for their junctions.
pub struct ShapedTile<'a> {
    pub strips: Vec<RoadStrip>,
    pub rows: Vec<Option<Vec<[[f32; 3]; 2]>>>,
    /// Per strip and point: how far beyond its edges [left, right] the
    /// paths along it reach (J7: drawn as a band of its side; `None`:
    /// none).
    pub bands: Vec<Option<Vec<[f32; 2]>>>,
    pub owners: Vec<Owner>,
    /// The patches drawn in this tile, with the strips their arms take
    /// their look from (per arm).
    pub patches: Vec<(&'a Patch, Vec<ArmLook>)>,
    /// The mini-roundabouts on them (J3): the patch and the disc's centre.
    pub discs: Vec<(&'a Patch, [f64; 2])>,
    /// The graph (the places' members).
    pub graph: Option<&'a RoadGraph>,
    /// The places drawn in this tile (spec 4.8.10 W2c (2b-4)) …
    pub places: Vec<crate::place_mesh::PlaceDraw<'a>>,
    /// … and the crossings of this tile's strips that lie on a place, as
    /// painted (`place_mesh::settle_zebras`).
    pub crossings: Vec<crate::place_mesh::PlaceCrossing>,
    /// The next tiles' roads that lie lower beside this one's, near the
    /// border: the walls end at their edges too (spec 4.8.6).
    pub lower_round: Vec<Vec<[[f32; 3]; 2]>>,
    /// What the next tiles draw over or beside this one's ground (R3).
    pub round: Vec<Round>,
    /// The open and gallery stretches of the tunnels in this tile with
    /// their edges ([`Self::with_tunnels`]) …
    pub open: Vec<(usize, RoadStrip)>,
    /// … their rows where a wall beside them moves an edge in …
    pub open_rows: Vec<Option<Vec<[[f32; 3]; 2]>>>,
    /// … and the tile's strips they join.
    pub open_joins: Vec<RoadStrip>,
    /// The lanes of the tunnels under their roofs near this tile: the side
    /// dress of the open stretches ends at them too.
    pub roofed: Vec<Vec<[[f32; 3]; 2]>>,
}

impl ShapedTile<'_> {
    /// Adds the open and gallery stretches of the tunnels `tunnels` in this
    /// tile (of side `size`, its strips `roads`) and what the next tiles
    /// draw of them: road like any other (R3: until the review of
    /// 2026-12-26 they were drawn after the roads had been cut at each
    /// other, up to 100 m² over the road beside them, and the detectors did
    /// not know them).
    pub fn with_tunnels(
        mut self,
        pj: &PackageJunctions,
        key: TileKey,
        size: f64,
        roads: &[RoadStrip],
        tunnels: Option<&ocw_world::tunnels::TunnelSections>,
    ) -> Self {
        let (Some(g), Some(t)) = (self.graph, tunnels) else {
            return self;
        };
        let strips = |k: TileKey, roads: &[RoadStrip]| {
            let edges = pj.tunnel_tiles.get(&k).map_or(&[][..], Vec::as_slice);
            let edges = edges.iter().map(|&e| e as usize);
            ocw_world::tunnels::surface_strips_of(g, t, k, size, roads, edges)
                .into_iter()
                .map(move |(e, s)| (e, crate::one_surface::in_tile(&s, k, size).unwrap_or(s)))
                .filter(|(_, s)| s.points.len() >= 2)
                .map(|(e, mut s)| {
                    let moved = pj.set.narrowed(g, e, &s.points, s.width_m / 2.0);
                    let rows = moved.map(|sh| {
                        s.points = sh.points;
                        sh.rows
                    });
                    ((e, s), rows)
                })
        };
        (self.open, self.open_rows) = strips(key, roads).unzip();
        self.open_joins = crate::road_mesh::meeting(&self.open, roads);
        let lo = [f64::from(key.x) * size, f64::from(key.z) * size];
        let (lo, hi) = (
            lo.map(|v| (v - ROUND_M) as f32),
            lo.map(|v| (v + size + ROUND_M) as f32),
        );
        let mut tunnels: Vec<u32> = (around(key).chain([key]))
            .filter_map(|k| pj.tunnel_tiles.get(&k))
            .flatten()
            .copied()
            .collect();
        tunnels.sort_unstable();
        tunnels.dedup();
        let near = |r: &[[f32; 3]; 2]| {
            [(0, 0), (2, 1)]
                .iter()
                .all(|&(c, i)| r[0][c].max(r[1][c]) >= lo[i] && r[0][c].min(r[1][c]) <= hi[i])
        };
        for &e in tunnels.iter().filter(|_| !self.open.is_empty()) {
            let e = &g.edges[e as usize];
            let l = t.edges.get(&e.id.0).map_or(&[][..], Vec::as_slice);
            for lane in ocw_world::tunnels::roofed_lanes(e, l) {
                let lanes = lane.chunk_by(|a, b| near(a) && near(b));
                self.roofed
                    .extend(lanes.filter(|l| l.len() > 1).map(<[_]>::to_vec));
            }
        }
        for k in around(key) {
            for ((e, s), rows) in strips(k, &[]) {
                let (mut tris, _) = strip_tris(&s, rows.as_deref(), [s.dress.start_m, 1.0]);
                tris.retain(|(v, _)| {
                    [(0, 0), (2, 1)].iter().all(|&(c, i)| {
                        v.iter().any(|q| q[c] >= lo[i]) && v.iter().any(|q| q[c] <= hi[i])
                    })
                });
                if !tris.is_empty() {
                    self.round.push(Round {
                        rank: Rank::strip(g, e),
                        tris,
                    });
                }
            }
        }
        self
    }
}

/// The eight tiles round `key`.
fn around(key: TileKey) -> impl Iterator<Item = TileKey> {
    (-1..=1)
        .flat_map(|dz| (-1..=1).map(move |dx| (dx, dz)))
        .filter(|d| *d != (0, 0))
        .map(move |(dx, dz)| TileKey {
            x: key.x + dx,
            z: key.z + dz,
        })
}

/// A tile's road meshes with the owner of each triangle.
pub struct Drawn {
    pub meshes: RoadMeshes,
    /// Per triangle of `meshes.roads`: `0..` the strips, then the junction
    /// surfaces, then the places, then the tunnels' open stretches;
    /// [`crate::road_mesh::NO_STRIP`] for what lies between strips.
    pub own: Vec<u32>,
    /// The same for the first triangles of `meshes.overlays`: the strips'.
    pub overlay_own: Vec<u32>,
    /// The owner of the first junction surface, of the first place and of
    /// the first open stretch of a tunnel.
    pub first: [u32; 3],
    pub settled: crate::one_surface::Settled,
}

/// How far round a tile the next tiles' lower roads are looked at (m).
const LOWER_ROUND_M: f64 = 12.0;

/// A mini-roundabout's painted disc (J3): its radius, from the narrowest
/// road there (m).
pub fn mini_disc_radius(p: &Patch) -> f64 {
    let narrow = p
        .arms
        .iter()
        .map(|a| 2.0 * a.half)
        .fold(f64::INFINITY, f64::min);
    (0.3 * narrow).clamp(MINI_DISC_MIN_M, MINI_DISC_MAX_M)
}
pub const MINI_DISC_MIN_M: f64 = 1.0;
pub const MINI_DISC_MAX_M: f64 = 2.0;

/// What an arm of a patch looks like (from its strip).
#[derive(Debug, Clone)]
pub struct ArmLook {
    /// The strip runs against its edge (its left is the edge's right).
    pub reversed: bool,
    pub class: ocw_world::graph::RoadClass,
    pub surface: RoadSurface,
    pub dress: RoadDress,
    /// OSM smoothness, tracktype and surface value (the wear).
    pub condition: ocw_world::RoadCondition,
}

/// The edge of each strip of `tile` (`None`: unmatched), by geometry
/// (`ocw_world::junction::section::match_strips`).
pub use ocw_world::junction::section::match_strips;

/// Moves the strip's crossings with its cut start, and those that now lie
/// in a junction surface to its mouth (§4.8.8: stop and give-way lines at
/// the mouth line).
fn move_crossings(
    s: &mut RoadStrip,
    cut0: f32,
    ends: [bool; 2],
    style: &ocw_world::road_dress::MarkingStyle,
) {
    if s.dress.crossings.is_empty() {
        return;
    }
    let mut len = 0.0f32;
    for w in s.points.windows(2) {
        len += (Vec3::from(w[1]) - Vec3::from(w[0])).length();
    }
    for c in &mut s.dress.crossings {
        c.along_m -= cut0;
        let half = style.crossing_length_m(c.kind) / 2.0 + 0.3;
        if ends[0] && c.along_m < half {
            c.along_m = half;
        }
        if ends[1] && c.along_m > len - half {
            c.along_m = len - half;
        }
    }
    s.dress
        .crossings
        .retain(|c| c.along_m >= 0.0 && c.along_m <= len);
}

/// The tile's strips shaped for their junctions, and the patches it draws.
pub fn shape_tile<'a>(
    g: &'a RoadGraph,
    pj: &'a PackageJunctions,
    key: TileKey,
    size: f64,
    strips: &[RoadStrip],
    style: &ocw_world::road_dress::MarkingStyle,
) -> ShapedTile<'a> {
    let edges = pj.tile_edges(key);
    let matched = pj.strip_edges(g, key, strips);
    // Each up to the tile's edge: the next tile draws the rest (R3).
    let strips: Vec<std::borrow::Cow<'_, RoadStrip>> = strips
        .iter()
        .map(|s| match crate::one_surface::in_tile(s, key, size) {
            Some(cut) => std::borrow::Cow::Owned(cut),
            None => std::borrow::Cow::Borrowed(s),
        })
        .collect();
    let mut out = ShapedTile {
        strips: Vec::with_capacity(strips.len()),
        rows: Vec::with_capacity(strips.len()),
        bands: Vec::with_capacity(strips.len()),
        owners: Vec::with_capacity(strips.len()),
        patches: Vec::new(),
        discs: Vec::new(),
        graph: Some(g),
        places: Vec::new(),
        crossings: Vec::new(),
        lower_round: {
            let lo = [f64::from(key.x) * size, f64::from(key.z) * size];
            let square = [lo, [lo[0] + size, lo[1] + size]];
            pj.set.lower_roads_round(g, edges, square, LOWER_ROUND_M)
        },
        round: Vec::new(),
        open: Vec::new(),
        open_rows: Vec::new(),
        open_joins: Vec::new(),
        roofed: Vec::new(),
    };
    let placed = pj.set.has_places();
    // The look of each edge from its strip here (the patches' arms).
    let mut looks: HashMap<usize, ArmLook> = HashMap::new();
    for (i, (s, ei)) in strips.iter().zip(&matched).enumerate() {
        let s: &RoadStrip = s;
        if s.points.len() < 2 {
            continue;
        }
        let Some(ei) = *ei else {
            out.strips.push(s.clone());
            out.rows.push(None);
            out.bands.push(None);
            out.owners.push(Owner::Strip(i));
            continue;
        };
        // A path along a road (J7): drawn as a band of the road's side.
        if pj.set.side_paths().get(ei).copied().unwrap_or(false) {
            continue;
        }
        looks.entry(ei).or_insert_with(|| ArmLook {
            reversed: ocw_world::junction::strip_reversed(&g.edges[ei], &s.points),
            class: s.class,
            surface: s.surface,
            // As drawn: no sidewalk of its own while sidewalks are off
            // (spec 4.8.10 W2d); the paths' bands widen it below.
            dress: s.dress.drawn(),
            condition: s.condition,
        });
        if placed {
            // A package with places (W2c (2b-4)): the strip in the pieces
            // outside the places' runs, its crossings with the piece they
            // lie on (or on the place).
            match pj.set.shape_strip_pieces(g, ei, &s.points, s.width_m / 2.0) {
                None => {
                    out.bands
                        .push(strip_bands(g, pj, &s.points, s.width_m / 2.0));
                    out.strips.push(s.clone());
                    out.rows.push(None);
                    out.owners.push(Owner::Edge(ei));
                }
                Some(pieces) => {
                    let parts = split_crossings(g, pj, ei, s, &pieces, style);
                    out.crossings.extend(parts.on_places);
                    for (sh, crossings) in pieces.into_iter().zip(parts.per_piece) {
                        if sh.points.len() < 2 {
                            continue;
                        }
                        let mut t = s.clone();
                        t.dress.crossings = crossings;
                        push_shaped(&mut out, g, pj, t, sh, style);
                        out.owners.push(Owner::Edge(ei));
                    }
                }
            }
            continue;
        }
        match pj.set.shape_strip(g, ei, &s.points, s.width_m / 2.0) {
            None => {
                out.bands
                    .push(strip_bands(g, pj, &s.points, s.width_m / 2.0));
                out.strips.push(s.clone());
                out.rows.push(None);
            }
            Some(sh) if sh.points.len() < 2 => continue,
            Some(sh) => push_shaped(&mut out, g, pj, s.clone(), sh, style),
        }
        out.owners.push(Owner::Edge(ei));
    }
    // The patches of the vertices in this tile.
    let mut seen = std::collections::HashSet::new();
    for &ei in edges {
        let e = &g.edges[ei as usize];
        for v in [e.from.0 as usize, e.to.0 as usize] {
            if !seen.insert(v) || TileKey::containing(g.vertices[v], size) != key {
                continue;
            }
            if let Some(p) = pj.set.own_patch(g, v) {
                // Taken in by a drawn place (W2c (2b-4)): the place draws it.
                if placed && pj.set.patch_place(p.vertex).is_some() {
                    continue;
                }
                for &m in &p.members {
                    if pj.mini_roundabouts.binary_search(&m).is_ok() {
                        out.discs.push((p, g.vertices[m as usize]));
                    }
                }
                let arms: Vec<usize> = p.arms.iter().map(|a| a.edge).collect();
                let arm_looks = p
                    .arms
                    .iter()
                    .zip(pj.looks_of(g, &looks, &arms, |e| crate::place_mesh::class_look(g, e)))
                    .map(|(a, mut look)| {
                        // The bands of the paths along it at its mouth (J7):
                        // the corner's sidewalk goes on from them.
                        if !pj.bands.is_empty() {
                            let r = pj.bands.reach(g, a.centre, a.t, a.half);
                            for (k, plus) in [(0, false), (1, true)] {
                                if r[k] > 0.0 {
                                    let si = usize::from((plus == a.at_from) != look.reversed);
                                    let w = &mut look.dress.sidewalk_m[si];
                                    *w = w.max(r[k] as f32);
                                    if look.dress.kerb_m <= 0.0 {
                                        look.dress.kerb_m = BAND_KERB_M;
                                    }
                                }
                            }
                        }
                        look
                    })
                    .collect();
                out.patches.push((p, arm_looks));
            }
        }
    }
    out.patches.sort_by_key(|(p, _)| p.vertex);
    // The zebras on places whole on their surface, twins as one, across
    // the whole arm (W2c (4)).
    if !out.crossings.is_empty() {
        let cs = std::mem::take(&mut out.crossings);
        out.crossings = crate::place_mesh::settle_zebras(g, &pj.set, cs, style);
    }
    // The places whose centre lies in this tile, whole (W2c (2b-4)).
    if placed {
        for &i in pj.place_home.get(&key).map_or(&[][..], Vec::as_slice) {
            let i = i as usize;
            // (Whole: where two overlap, `one_surface` gives the ground to one.)
            let (Some(surface), Some(rec)) = (pj.set.place_surface(g, i), pj.set.stored_place(i))
            else {
                continue;
            };
            let edges: Vec<usize> = rec.members.iter().map(|m| m.edge as usize).collect();
            let looks = pj.looks_of(g, &looks, &edges, |e| crate::place_mesh::class_look(g, e));
            out.places.push(crate::place_mesh::PlaceDraw {
                index: i,
                rec,
                surface,
                looks,
            });
        }
    }
    let mut mine: HashMap<usize, Vec<&RoadStrip>> = HashMap::new();
    for (s, e) in strips.iter().zip(&matched) {
        if let Some(e) = e.filter(|_| s.points.len() >= 2) {
            mine.entry(e).or_default().push(s);
        }
    }
    out.round = round_tile(g, pj, key, size, &out, &mine);
    out
}

/// How far a road's surface reaches past its points (m; half the widest, or
/// half a narrower one with its verge).
const ROUND_M: f64 = 10.0;

/// What the next tiles draw over or beside the ground tile `t` draws on
/// ([`crate::one_surface::settle`]): their strips within [`ROUND_M`] of the
/// tile (and of its places and junction surfaces that reach beyond it),
/// their junction surfaces and places – made from the graph as those tiles
/// make them, so both sides of the edge agree.
///
/// The graph does not know where exactly the builder cut a road into its
/// tiles: a road that a grid block's line cut has its points elsewhere than
/// the strips. So never where this tile has the road's own strip (`mine`):
/// that piece is drawn here, whatever the graph's points say
/// ([`beside_mine`]; a gravel track crossing a tile's corner lost 3.7 m
/// there, the review of 2026-12-26).
fn round_tile(
    g: &RoadGraph,
    pj: &PackageJunctions,
    key: TileKey,
    size: f64,
    t: &ShapedTile<'_>,
    mine: &HashMap<usize, Vec<&RoadStrip>>,
) -> Vec<Round> {
    let lo = [f64::from(key.x) * size, f64::from(key.z) * size];
    let mut boxes: Vec<[[f64; 2]; 2]> = vec![[lo, [lo[0] + size, lo[1] + size]]];
    let out_of =
        |b: &[[f64; 2]; 2]| (0..2).any(|k| b[0][k] < lo[k] - 0.01 || b[1][k] > lo[k] + size + 0.01);
    boxes.extend(t.patches.iter().map(|(p, _)| [p.min, p.max]).filter(out_of));
    boxes.extend(
        t.places
            .iter()
            .filter_map(|d| flat_box(&d.surface.vertices))
            .filter(out_of),
    );
    let reach = |a: [f64; 2], b: [f64; 2], m: f64| {
        boxes
            .iter()
            .any(|x| (0..2).all(|k| a[k] <= x[1][k] + m && b[k] >= x[0][k] - m))
    };
    let lift = Vec3::Y * crate::ROAD_SURFACE_LIFT_M;
    let mut out = Vec::new();
    let around: Vec<TileKey> = around(key).collect();
    let mesh = |v: &[[f64; 3]], tris: &[[u32; 3]]| -> Vec<([Vec3; 3], f32)> {
        tris.iter()
            .map(|t| {
                let mut q = t.map(|i| v3(v[i as usize]) + lift);
                if (q[1] - q[0]).xz().perp_dot((q[2] - q[0]).xz()) > 0.0 {
                    q.swap(1, 2);
                }
                (q, 0.0)
            })
            .collect()
    };
    // The tile's strips that end on its edge: one drawn past the point where
    // a grid block's line cut its road goes on along the next road there.
    let on_edge = |q: [f32; 3]| {
        [(0, 0), (2, 1)].iter().any(|&(c, k)| {
            let d = f64::from(q[c]) - lo[k];
            d.abs().min((d - size).abs()) < 0.05
        })
    };
    let over: Vec<(usize, &RoadStrip)> = mine
        .iter()
        .flat_map(|(&e, s)| s.iter().map(move |s| (e, *s)))
        .filter(|(_, s)| on_edge(s.points[0]) || on_edge(s.points[s.points.len() - 1]))
        .collect();
    let mut seen_edges = std::collections::HashSet::new();
    let mut seen = std::collections::HashSet::new();
    for k in &around {
        for &i in pj.place_home.get(k).map_or(&[][..], Vec::as_slice) {
            let i = i as usize;
            // Cheap first: its box, without decoding it. (The tile's verges
            // reach past its edge: one lay on a place that begins 0.6 m
            // behind it, Black Forest north at (-538, -12001), 2026-12-28.)
            if !pj
                .set
                .place_scan(i)
                .is_some_and(|p| reach(p.lo, p.hi, ROUND_M))
            {
                continue;
            }
            if let (Some(sf), Some(rec)) = (pj.set.place_surface(g, i), pj.set.stored_place(i)) {
                out.push(Round {
                    rank: Rank::place(g, rec),
                    tris: mesh(&sf.vertices, &sf.triangles),
                });
            }
        }
        for &ei in pj.tile_edges(*k) {
            if !seen_edges.insert(ei) {
                continue;
            }
            let ei = ei as usize;
            let e = &g.edges[ei];
            for v in [e.from.0 as usize, e.to.0 as usize] {
                let c = g.vertices[v];
                if !reach(c, c, NEAR_PATCH_M) || !seen.insert(v) {
                    continue;
                }
                let home = TileKey::containing(c, size);
                if home == key || !around.contains(&home) {
                    continue;
                }
                if let Some(p) = pj.set.own_patch(g, v)
                    && reach(p.min, p.max, ROUND_M)
                    && !(pj.set.has_places() && pj.set.patch_place(p.vertex).is_some())
                {
                    out.push(Round {
                        rank: Rank::patch(g, p),
                        tris: mesh(&p.vertices, &p.triangles),
                    });
                }
            }
            if e.tunnel
                || e.points.len() < 2
                || pj.set.side_paths().get(ei).copied().unwrap_or(false)
            {
                continue;
            }
            // Only where a segment outside the tile comes near.
            let near = |a: [f64; 2], b: [f64; 2]| {
                reach(
                    [a[0].min(b[0]), a[1].min(b[1])],
                    [a[0].max(b[0]), a[1].max(b[1])],
                    ROUND_M,
                )
            };
            if !e.points.windows(2).any(|w| {
                near(w[0], w[1])
                    && (TileKey::containing(w[0], size) != key
                        || TileKey::containing(w[1], size) != key)
            }) {
                continue;
            }
            let mut last: Option<[Vec3; 2]> = None;
            let own = mine.get(&ei).map_or(&[][..], Vec::as_slice);
            let own = own_pieces(e, own, over.iter().filter(|o| o.0 != ei).map(|o| o.1));
            let strips =
                ocw_world::junction::strips_of(g, ei, size, |p, q, k| k != key && near(p, q));
            for (s, along) in strips.into_iter().flat_map(|(k, mut s)| {
                crate::one_surface::whole_ends(&mut s, e, k, size);
                let s = crate::one_surface::in_tile(&s, k, size).unwrap_or(s);
                beside_mine(e, &own, s)
            }) {
                let (mut tris, ends) = strip_round(g, pj, ei, &s, along);
                if let (Some(a), Some([b, _])) = (last, ends) {
                    tris.extend(turn_between(a, b));
                }
                last = ends.map(|e| e[1]).or(last);
                if !tris.is_empty() {
                    out.push(Round {
                        rank: Rank::strip(g, ei),
                        tris,
                    });
                }
            }
        }
    }
    out
}

/// A junction surface reaches at most this far from its vertex (m).
const NEAR_PATCH_M: f64 = 60.0;

/// The box of a mesh's vertices in the plane.
fn flat_box(v: &[[f64; 3]]) -> Option<[[f64; 2]; 2]> {
    let first = v.first()?;
    Some(v.iter().fold(
        [[first[0], first[2]], [first[0], first[2]]],
        |[lo, hi], q| {
            [
                [lo[0].min(q[0]), lo[1].min(q[2])],
                [hi[0].max(q[0]), hi[1].max(q[2])],
            ]
        },
    ))
}

/// The wedge a road turns over where one piece of it ends in the row `a`
/// and the next begins in `b` at the same point (a bend on a tile's edge).
fn turn_between(a: [Vec3; 2], b: [Vec3; 2]) -> Vec<([Vec3; 3], f32)> {
    let (p, q) = (0.5 * (a[0] + a[1]), 0.5 * (b[0] + b[1]));
    if p.distance(q) > 0.05 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for k in 0..2 {
        // Round, in the steps of `road_mesh::outer_fan`.
        let (va, vb) = ((a[k] - p).xz(), (b[k] - p).xz());
        let span = va.angle_to(vb);
        let n = (span.abs() / 15f32.to_radians()).ceil().max(1.0) as u32;
        let at = |i: u32| {
            let t = i as f32 / n as f32;
            let d = Vec2::from_angle(span * t).rotate(va.normalize_or_zero())
                * va.length().lerp(vb.length(), t);
            Vec3::new(p.x + d.x, a[k].y.lerp(b[k].y, t), p.z + d.y)
        };
        for i in 0..n {
            let mut t = [p, at(i), at(i + 1)];
            if (t[1] - p).xz().perp_dot((t[2] - p).xz()) > 0.0 {
                t.swap(1, 2);
            }
            out.push((t, 0.0));
        }
    }
    out
}

/// Where a tile's strips lie on edge `e`, each as `[[s, along]; 2]`: where
/// it begins and ends on the edge and how far along the road those are as
/// the strip counts (a cut road's strips count from the whole road's start,
/// its edge from the cut). `own`: the edge's strips; `others`: other roads'
/// strips whose end may run on along this one (a road that a grid block's
/// line cut inside a tile's corner: the strip belongs to the road before the
/// line and is drawn to the tile's edge, up to 11 m² past it).
fn own_pieces<'a>(
    e: &ocw_world::graph::Edge,
    own: &[&RoadStrip],
    others: impl Iterator<Item = &'a RoadStrip>,
) -> Vec<[[f64; 2]; 2]> {
    let mut out: Vec<[[f64; 2]; 2]> = Vec::new();
    let cum = ocw_world::junction::cumulative_lengths(&e.points);
    for o in own {
        let l = length(&o.points);
        let s0 = f64::from(o.dress.start_m);
        let (a, _) = station_of(e, &cum, &o.points, false);
        let (b, _) = station_of(e, &cum, &o.points, true);
        out.push([[a, s0], [b, s0 + l]]);
    }
    let on = |q: Vec3| {
        let (s, d) = ocw_world::junction::placed::station(e, &cum, flat(q));
        (d.abs() < 0.15).then_some(s)
    };
    for o in others {
        let l = length(&o.points);
        let s0 = f64::from(o.dress.start_m);
        for last in [false, true] {
            let mut p: Vec<Vec3> = o.points.iter().map(|q| Vec3::from(*q)).collect();
            if last {
                p.reverse();
            }
            let Some(s) = on(p[0]) else { continue };
            // From that end on as far as it lies on this road.
            let (mut to, mut gone) = ((s, 0.0f32), 0.0f32);
            'walk: for w in p.windows(2) {
                let long = w[0].distance(w[1]);
                let n = (long / 0.1).ceil().max(1.0) as u32;
                for k in 1..=n {
                    let t = k as f32 / n as f32;
                    let Some(s) = on(w[0].lerp(w[1], t)) else {
                        break 'walk;
                    };
                    to = (s, gone + t * long);
                }
                gone += long;
            }
            if (to.0 - s).abs() < 0.1 {
                continue;
            }
            let d = f64::from(to.1);
            let along = |d: f64| if last { s0 + l - d } else { s0 + d };
            out.push([[s, along(0.0)], [to.0, along(d)]]);
            if d > l - 0.05 {
                break; // All of it.
            }
        }
    }
    out
}

fn flat(q: Vec3) -> [f64; 2] {
    [f64::from(q.x), f64::from(q.z)]
}

/// The length of a strip's points (m).
fn length(p: &[[f32; 3]]) -> f64 {
    p.windows(2)
        .map(|w| f64::from(Vec3::from(w[0]).distance(Vec3::from(w[1]))))
        .sum()
}

/// Where the points' first point (`last`: the last) lies along edge `e` and
/// which way they run there (+1: as the edge). Read off the middle of the
/// segment beside it: a road that ends where it began has two places for
/// that point, and past the edge's end there is none.
fn station_of(
    e: &ocw_world::graph::Edge,
    cum: &[f64],
    points: &[[f32; 3]],
    last: bool,
) -> (f64, f64) {
    let n = points.len();
    let (q, i) = if last { (n - 1, n - 2) } else { (0, 1) };
    let (q, i) = (Vec3::from(points[q]), Vec3::from(points[i]));
    let at = |t: f32| ocw_world::junction::placed::station(e, cum, flat(q.lerp(i, t)));
    let long = q.xz().distance(i.xz());
    for t in [0.5, 0.75, 0.25, 0.9, 0.1] {
        let (a, b) = (at(t), at(t + 0.05));
        if a.1.abs().max(b.1.abs()) < 0.15 && (b.0 - a.0).abs() > 0.02 * f64::from(long) {
            let way = (b.0 - a.0).signum();
            let s = a.0 - way * f64::from(t * long);
            return (s, if last { -way } else { way });
        }
    }
    (at(0.0).0, 1.0)
}

/// Strip `s` of edge `e` as a next tile may draw it, without the pieces
/// this tile's strips lie on (`mine`, [`own_pieces`]); each with how far
/// along the road it begins and which way that runs, as those count it.
fn beside_mine(
    e: &ocw_world::graph::Edge,
    mine: &[[[f64; 2]; 2]],
    s: RoadStrip,
) -> Vec<(RoadStrip, [f32; 2])> {
    // A few millimetres between two cuts: no tile draws it, and its rows
    // point anywhere (it claimed the outside of a bend, a hole of 1.8 m²).
    if s.points.len() < 2 || length(&s.points) < 0.05 {
        return Vec::new();
    }
    if mine.is_empty() {
        let along = [s.dress.start_m, 1.0];
        return vec![(s, along)];
    }
    let cum = ocw_world::junction::cumulative_lengths(&e.points);
    // The strip's points by where they lie on the edge.
    let mut pts: Vec<(f64, [f32; 3])> = Vec::with_capacity(s.points.len());
    let mut t = station_of(e, &cum, &s.points, false).0;
    for (i, q) in s.points.iter().enumerate() {
        if i > 0 {
            let p = s.points[i - 1];
            t += f64::from((q[0] - p[0]).hypot(q[2] - p[2]));
        }
        pts.push((t, *q));
    }
    let mut keep = vec![[pts[0].0, t]];
    for [a, b] in mine {
        let (lo, hi) = (a[0].min(b[0]), a[0].max(b[0]));
        keep = keep
            .into_iter()
            .flat_map(|[f, t]| [[f, t.min(lo)], [f.max(hi), t]])
            .filter(|[f, t]| t - f > 0.02)
            .collect();
    }
    let point = |s: f64| -> [f32; 3] {
        let i = pts.partition_point(|q| q.0 < s).clamp(1, pts.len() - 1);
        let (a, b) = (pts[i - 1], pts[i]);
        let f = ((s - a.0) / (b.0 - a.0).max(1e-9)).clamp(0.0, 1.0) as f32;
        std::array::from_fn(|k| a.1[k] + (b.1[k] - a.1[k]) * f)
    };
    keep.into_iter()
        .map(|[f, t]| {
            let mut c = s.clone();
            c.points = std::iter::once(point(f))
                .chain(
                    pts.iter()
                        .filter(|q| q.0 > f + 0.01 && q.0 < t - 0.01)
                        .map(|q| q.1),
                )
                .chain([point(t)])
                .collect();
            // From the nearest end of mine on.
            let near = |e: &[f64; 2]| (e[0] - f).abs().min((e[0] - t).abs());
            let (e, way) = mine
                .iter()
                .flat_map(|[a, b]| {
                    let way = if b[0] >= a[0] { 1.0 } else { -1.0 };
                    [(*a, way), (*b, way)]
                })
                .min_by(|x, y| near(&x.0).total_cmp(&near(&y.0)))
                .expect("mine");
            (c, [(e[1] + way * (f - e[0])) as f32, way as f32])
        })
        .collect()
}

/// The carriageway triangles of the strip `s` drawn along `rows` (else
/// straight across) and its first and last row; `along`: where along its
/// road it begins (m) and which way that runs.
#[allow(clippy::type_complexity)]
fn strip_tris(
    s: &RoadStrip,
    rows: Option<&crate::road_mesh::Rows>,
    [mut along, way]: [f32; 2],
) -> (Vec<([Vec3; 3], f32)>, Option<[[Vec3; 2]; 2]>) {
    let edges = crate::road_mesh::strip_edges(s, rows);
    let ends = edges.first().zip(edges.last()).map(|(&a, &b)| [a, b]);
    let mut out = Vec::with_capacity(2 * edges.len());
    for (i, w) in edges.windows(2).enumerate() {
        let ([l0, r0], [l1, r1]) = (w[0], w[1]);
        let next = along + way * Vec3::from(s.points[i]).distance(Vec3::from(s.points[i + 1]));
        let from = along.min(next);
        out.push(([l0, r0, l1], from));
        out.push(([r0, r1, l1], from));
        along = next;
    }
    (out, ends)
}

/// The carriageway triangles of a strip of edge `ei` as its tile draws it,
/// and its first and last row (`along`: [`strip_tris`]).
#[allow(clippy::type_complexity)]
fn strip_round(
    g: &RoadGraph,
    pj: &PackageJunctions,
    ei: usize,
    s: &RoadStrip,
    along: [f32; 2],
) -> (Vec<([Vec3; 3], f32)>, Option<[[Vec3; 2]; 2]>) {
    let half = s.width_m / 2.0;
    let pieces = if pj.set.has_places() {
        pj.set.shape_strip_pieces(g, ei, &s.points, half)
    } else {
        pj.set.shape_strip(g, ei, &s.points, half).map(|x| vec![x])
    };
    let Some(pieces) = pieces else {
        return strip_tris(s, None, along);
    };
    let mut out = Vec::new();
    let mut ends: Option<[[Vec3; 2]; 2]> = None;
    for sh in pieces.into_iter().filter(|x| x.points.len() >= 2) {
        let mut t = s.clone();
        t.points = sh.points;
        let from = [along[0] + along[1] * sh.cut_m[0], along[1]];
        let (tris, e) = strip_tris(&t, Some(&sh.rows), from);
        out.extend(tris);
        if let Some([a, b]) = e {
            ends = Some([ends.map_or(a, |e| e[0]), b]);
        }
    }
    (out, ends)
}

/// A shaped strip (or a piece of one) into the tile.
fn push_shaped(
    out: &mut ShapedTile<'_>,
    g: &RoadGraph,
    pj: &PackageJunctions,
    mut t: RoadStrip,
    sh: ocw_world::junction::Shaped,
    style: &ocw_world::road_dress::MarkingStyle,
) {
    t.points = sh.points;
    t.dress.start_m += sh.cut_m[0];
    // At a junction surface: no junction zone (the verge at its
    // own width, as the corner's at the mouth; §4.8.8 Rule, J5).
    for (k, end) in sh.junction_end.iter().enumerate() {
        if *end {
            t.dress.junction_m[k] = 0.0;
        }
    }
    move_crossings(&mut t, sh.cut_m[0], sh.junction_end, style);
    out.bands
        .push(strip_bands(g, pj, &t.points, t.width_m / 2.0));
    out.strips.push(t);
    out.rows.push(Some(sh.rows));
}

/// A strip's crossings split over its pieces (W2c (2b-4)).
struct SplitCrossings {
    per_piece: Vec<Vec<ocw_world::road_dress::Crossing>>,
    on_places: Vec<crate::place_mesh::PlaceCrossing>,
}

/// Each crossing of strip `s` (edge `ei`) to the piece it lies on; one in
/// a place's run: a zebra onto the place's surface, any other kind to the
/// nearest piece's end (its mouth row: stop and give-way lines at the
/// mouth, §4.8.8).
fn split_crossings(
    g: &RoadGraph,
    pj: &PackageJunctions,
    ei: usize,
    s: &RoadStrip,
    pieces: &[ocw_world::junction::Shaped],
    style: &ocw_world::road_dress::MarkingStyle,
) -> SplitCrossings {
    let mut out = SplitCrossings {
        per_piece: vec![Vec::new(); pieces.len()],
        on_places: Vec::new(),
    };
    if s.dress.crossings.is_empty() {
        return out;
    }
    let len3 = |p: &[[f32; 3]]| -> f32 {
        p.windows(2)
            .map(|w| (Vec3::from(w[1]) - Vec3::from(w[0])).length())
            .sum()
    };
    let ranges: Vec<(f32, f32)> = pieces
        .iter()
        .map(|p| (p.cut_m[0], p.cut_m[0] + len3(&p.points)))
        .collect();
    let pts: Vec<Vec3> = s.points.iter().map(|q| Vec3::from(*q)).collect();
    let mut cum = vec![0.0f32; pts.len()];
    for i in 1..pts.len() {
        cum[i] = cum[i - 1] + (pts[i] - pts[i - 1]).length();
    }
    let e = &g.edges[ei];
    let ecum = ocw_world::junction::cumulative_lengths(&e.points);
    let runs = pj.set.place_runs(ei);
    for c in &s.dress.crossings {
        if let Some(k) = ranges
            .iter()
            .position(|r| c.along_m >= r.0 - 0.01 && c.along_m <= r.1 + 0.01)
        {
            out.per_piece[k].push(*c);
            continue;
        }
        // Where it lies.
        let k = cum
            .partition_point(|&x| x <= c.along_m)
            .clamp(1, pts.len().max(2) - 1);
        if pts.len() < 2 {
            continue;
        }
        let l = (cum[k] - cum[k - 1]).max(1e-6);
        let t = ((c.along_m - cum[k - 1]) / l).clamp(0.0, 1.0);
        let q = pts[k - 1].lerp(pts[k], t);
        let dir = (pts[k] - pts[k - 1]).with_y(0.0).normalize_or_zero();
        let at = [f64::from(q.x), f64::from(q.z)];
        let (se, _) = ocw_world::junction::placed::station(e, &ecum, at);
        let run = runs.iter().find(|r| se >= r.s0 - 0.01 && se <= r.s1 + 0.01);
        // A zebra on a place's run long enough to hold it whole (W2c (4)): drawn
        // on the place; on a shorter one it goes to the strip piece beside.
        let holds = |r: &&ocw_world::junction::placed::PlaceRun| {
            let clear =
                f64::from(crate::road_mesh::OVERLAY_MARGIN_M) + crate::place_mesh::ZEBRA_CLEAR_M;
            let need = f64::from(style.crossing_length_m(c.kind))
                + clear * f64::from(u8::from(r.open[0]) + u8::from(r.open[1]));
            r.s1 - r.s0 >= need
        };
        if let (Some(r), ocw_world::road_dress::CrossingKind::Zebra) = (run.filter(holds), c.kind)
            && let Some(surface) = pj.set.place_surface(g, r.place)
        {
            out.on_places.push(crate::place_mesh::PlaceCrossing {
                place: r.place,
                surface,
                edge: ei,
                class: e.class,
                at,
                dir: [f64::from(dir.x), f64::from(dir.z)],
                half: f64::from(s.width_m) / 2.0,
                kind: c.kind,
                side: c.half,
                merged: 1,
                s: se,
                run: [r.s0, r.s1],
                open: r.open,
                edges: vec![ei],
            });
            continue;
        }
        // The nearest piece's end.
        if let Some(k) = (0..ranges.len()).min_by(|&a, &b| {
            let d = |r: (f32, f32)| (c.along_m - r.0).abs().min((c.along_m - r.1).abs());
            d(ranges[a]).total_cmp(&d(ranges[b]))
        }) {
            out.per_piece[k].push(*c);
        }
    }
    out
}

/// How far beyond a strip's edges [left, right] the paths along it reach,
/// per point (J7, `alongside::SideBands`); `None` where none do.
fn strip_bands(
    g: &RoadGraph,
    pj: &PackageJunctions,
    points: &[[f32; 3]],
    half: f32,
) -> Option<Vec<[f32; 2]>> {
    if pj.bands.is_empty() || points.len() < 2 {
        return None;
    }
    let n = points.len();
    let at = |i: usize| [f64::from(points[i][0]), f64::from(points[i][2])];
    let out: Vec<[f32; 2]> = (0..n)
        .map(|i| {
            let (a, b) = (at(i.saturating_sub(1)), at((i + 1).min(n - 1)));
            let d = [b[0] - a[0], b[1] - a[1]];
            let r = pj.bands.reach(g, at(i), d, f64::from(half));
            [r[0] as f32, r[1] as f32]
        })
        .collect();
    out.iter().any(|r| r[0] > 0.0 || r[1] > 0.0).then_some(out)
}

/// Every carriageway of a shaped tile – its strips, junction and place
/// surfaces, the tunnels' open stretches – for cutting back the side dress of the others (spec 4.8.3):
/// the index, the owner of the first patch and of the first place (the
/// strips are `0..`).
pub fn tile_carriageways(
    t: &ShapedTile<'_>,
    rows: &[Option<&crate::road_mesh::Rows>],
) -> (crate::carriageways::Carriageways, u32, u32) {
    let lift = crate::ROAD_SURFACE_LIFT_M;
    let surfaces = t
        .patches
        .iter()
        .map(|(p, _)| p.triangles.len())
        .sum::<usize>()
        + t.places
            .iter()
            .map(|d| d.surface.triangles.len())
            .sum::<usize>();
    let mut ways = crate::road_mesh::strip_carriageways(&t.strips, rows, surfaces);
    let first_patch = t.strips.len() as u32;
    for (k, (p, _)) in t.patches.iter().enumerate() {
        ways.add_mesh(&p.vertices, &p.triangles, lift, first_patch + k as u32);
    }
    let first_place = first_patch + t.patches.len() as u32;
    for (k, d) in t.places.iter().enumerate() {
        let sf = &d.surface;
        ways.add_mesh(&sf.vertices, &sf.triangles, lift, first_place + k as u32);
    }
    let first_open = first_place + t.places.len() as u32;
    for (k, ((_, s), rows)) in t.open.iter().zip(&t.open_rows).enumerate() {
        ways.add_edges(
            &crate::road_mesh::strip_edges(s, rows.as_deref()),
            first_open + k as u32,
        );
    }
    let first_round = first_open + t.open.len() as u32;
    for (k, rows) in t.lower_round.iter().enumerate() {
        let up = |q: [f32; 3]| Vec3::from(q) + Vec3::Y * lift;
        let edges: Vec<[Vec3; 2]> = rows.iter().map(|r| r.map(up)).collect();
        ways.add_edges(&edges, first_round + k as u32);
    }
    (ways, first_patch, first_place)
}

/// The road meshes of a shaped tile (all strips together, as the renderer
/// draws them, plus the patches).
pub fn shaped_meshes(t: &ShapedTile<'_>, ctx: &RoadContext<'_>) -> RoadMeshes {
    shaped_meshes_as(t, ctx, true, false)
}

/// [`shaped_meshes`]; without `settle` as if every maker drew its own
/// ground ([`drawn_tile`]); with `far` the roads as drawn from afar too
/// (`RoadMeshes::far`, `crate::road_far`), one surface like the near ones.
pub(crate) fn shaped_meshes_as(
    t: &ShapedTile<'_>,
    ctx: &RoadContext<'_>,
    settle: bool,
    far: bool,
) -> RoadMeshes {
    let mut openings = MeshArrays::default();
    let mut out = drawn(t, ctx, settle, far, Some(&mut openings)).meshes;
    if far {
        crate::road_seams::stitch(&mut out.far);
    }
    // The seams between the strips, the junction surfaces and the places
    // closed: the same vertices on both sides (no hairline cracks, bug
    // 2026-12-21, `road_seams`). They leave the openings as they are.
    crate::road_seams::stitch(&mut out.roads);
    out.roads.append(openings);
    out
}

/// The road meshes of a shaped tile before the seams are stitched, with who
/// drew what: one surface everywhere (`settle`: [`crate::one_surface`]; the
/// makers' own meshes without it, for the count before / after).
pub fn drawn_tile(t: &ShapedTile<'_>, ctx: &RoadContext<'_>, settle: bool) -> Drawn {
    drawn(t, ctx, settle, false, None)
}

/// [`drawn_tile`]; `openings`: gets the openings of the ways passing under
/// (spec 4.8.6), made here from the tile's carriageways.
fn drawn(
    t: &ShapedTile<'_>,
    ctx: &RoadContext<'_>,
    settle: bool,
    far: bool,
    openings: Option<&mut MeshArrays>,
) -> Drawn {
    let rows: Vec<Option<&crate::road_mesh::Rows>> = t.rows.iter().map(|r| r.as_deref()).collect();
    let bands: Vec<Option<&[[f32; 2]]>> = t.bands.iter().map(|b| b.as_deref()).collect();
    let (ways, first_patch, first_place) = tile_carriageways(t, &rows);
    let with = |own: u32| RoadContext {
        clip: Some(crate::road_mesh::Clip { ways: &ways, own }),
        ..*ctx
    };
    let (mut out, [mut own, overlay_own]) =
        crate::road_mesh::road_meshes_owned(&t.strips, &rows, &bands, &with(u32::MAX));
    for (k, (p, looks)) in t.patches.iter().enumerate() {
        let me = first_patch + k as u32;
        patch_mesh(&mut out.roads, p, looks, &with(me));
        own.resize(out.roads.indices.len() / 3, me);
    }
    for (p, c) in &t.discs {
        mini_disc(&mut out.overlays, p, *c, ctx);
    }
    for (p, _) in &t.patches {
        painted_islands(&mut out.overlays, p, ctx);
    }
    // The places (spec 4.8.10 W2c (2b-4)).
    if let Some(g) = t.graph {
        for (k, d) in t.places.iter().enumerate() {
            let me = first_place + k as u32;
            crate::place_mesh::place_mesh(&mut out.roads, g, d, ctx);
            crate::place_mesh::place_outline(&mut out.roads, g, d, &with(me));
            own.resize(out.roads.indices.len() / 3, me);
            crate::place_mesh::place_markings(&mut out.overlays, g, d, ctx);
            crate::place_mesh::place_painted(&mut out.overlays, d, ctx);
        }
    }
    let joints = place_joints(t);
    let gaps = place_gaps(t);
    if !joints[0].is_empty() || !gaps.is_empty() {
        crate::road_mesh::open_joints(&mut out.roads, &joints[0], &joints[1], &with(u32::MAX));
        for g in &gaps {
            let row = t.rows[g.strip].as_ref().expect("shaped")[g.row];
            let s = &t.strips[g.strip];
            crate::road_mesh::end_fill(&mut out.roads, s, g.row > 0, row, &g.far, ctx);
        }
        let no = crate::road_mesh::NO_STRIP;
        own.resize(out.roads.indices.len() / 3, no);
    }
    if !t.crossings.is_empty() {
        crate::place_mesh::place_crossings(&mut out.overlays, &t.crossings, ctx);
    }
    if let (Some(openings), Some(p)) = (openings, ctx.passages) {
        crate::passages::opening_mesh(openings, p, &ways, ctx);
    }
    // The tunnels' open stretches. (The tile's carriageways end with this,
    // before the tables of the surfaces and seams: they are the build's
    // largest moment.)
    let first_open = first_place + t.places.len() as u32;
    if t.open.is_empty() {
        drop(ways);
    } else {
        let strips: Vec<RoadStrip> = t.open.iter().map(|o| o.1.clone()).collect();
        let rows: Vec<_> = t.open_rows.iter().map(Option::as_deref).collect();
        // Their side dress ends at every road of the tile, not at each
        // other's only (a wall over the road beside an underpass, Andorra
        // 1069145054), and at the tunnels beside them in their tubes.
        let mut lanes = ways;
        let up = |q: [f32; 3]| Vec3::from(q) + Vec3::Y * crate::ROAD_SURFACE_LIFT_M;
        for (k, lane) in t.roofed.iter().enumerate() {
            let edges: Vec<[Vec3; 2]> = lane.iter().map(|r| r.map(up)).collect();
            lanes.add_edges(&edges, crate::carriageways::TUBES + k as u32);
        }
        let ctx = &RoadContext {
            clip: Some(crate::road_mesh::Clip {
                ways: &lanes,
                own: first_open,
            }),
            ..*ctx
        };
        let (mut m, [o, _]) = crate::road_mesh::road_meshes_owned(&strips, &rows, &[], ctx);
        crate::road_mesh::open_joints(&mut m.roads, &strips, &t.open_joins, ctx);
        let no = crate::road_mesh::NO_STRIP;
        own.extend(o.iter().map(|&k| if k == no { no } else { first_open + k }));
        out.append(m);
        own.resize(out.roads.indices.len() / 3, no);
    }
    // Where two of them lie on each other: one surface (R3) – near, and from
    // afar, made from the near one while its strips' rows are where they were
    // laid.
    let mut settled = Default::default();
    let ranks = if settle { tile_ranks(t) } else { Vec::new() };
    if far {
        let mut own = out.make_far(&own, &ranks);
        if settle {
            let round = crate::road_far::lifted(&t.round);
            crate::one_surface::settle(&mut out.far, &mut own, &ranks, &round, &[]);
        }
    }
    if settle {
        let passed = std::mem::take(&mut out.passed);
        settled = crate::one_surface::settle(&mut out.roads, &mut own, &ranks, &t.round, &passed);
    }
    Drawn {
        meshes: out,
        own,
        overlay_own,
        first: [first_patch, first_place, first_open],
        settled,
    }
}

/// Where a strip begins at the end of a road that is part of a place: a
/// short piece of that road and one of the strip. Where the way turns there –
/// a bridge begins at a bend and the road before it belongs to a square – the
/// square ends square to the one road and the strip to the other:
/// [`open_joints`](crate::road_mesh::open_joints) closes the wedge between
/// them, which showed the bridge's deck as a pale line across half the road
/// (Noflerstrasse, Liechtenstein, 2026-12-29). What of it lies on another
/// road goes with the rest (`one_surface`).
fn place_joints(t: &ShapedTile<'_>) -> [Vec<RoadStrip>; 2] {
    let mut out = [Vec::new(), Vec::new()];
    let Some(g) = t.graph else {
        return out;
    };
    // The ends of the places' roads: where, into the road, width and height.
    let mut ends = Vec::new();
    for m in t.places.iter().flat_map(|d| &d.rec.members) {
        let Some(e) = g.edges.get(m.edge as usize) else {
            continue;
        };
        let n = e.points.len();
        let mut end = |at: usize, inner: usize| {
            let (p, q) = (e.points[at], e.points[inner]);
            let d = [q[0] - p[0], q[1] - p[1]];
            let l = ocw_world::junction::len(d[0], d[1]);
            if l > 1e-3 {
                let y = e.height_at(if at == 0 { 0.0 } else { e.length_m() });
                ends.push((p, [d[0] / l, d[1] / l], e.width_m, y));
            }
        };
        if n >= 2 && f64::from(m.s0) < 0.05 {
            end(0, 1);
        }
        if n >= 2 && f64::from(m.s1) > e.length_m() - 0.05 {
            end(n - 1, n - 2);
        }
    }
    if ends.is_empty() {
        return out;
    }
    for (s, rows) in t.strips.iter().zip(&t.rows) {
        let n = s.points.len();
        if rows.is_some() || n < 2 {
            continue;
        }
        for [end, inner] in [[0, 1], [n - 1, n - 2]].map(|e| e.map(|i| s.points[i])) {
            let on = [inner[0] - end[0], inner[2] - end[2]].map(f64::from);
            let l = ocw_world::junction::len(on[0], on[1]).max(1e-9);
            // The one it goes on in: a turn of at most 60 degrees.
            let next = ends
                .iter()
                .filter(|(p, _, _, y)| {
                    let off = [f64::from(end[0]) - p[0], f64::from(end[2]) - p[1]];
                    ocw_world::junction::len(off[0], off[1]) < f64::from(crate::road_mesh::JOINT_M)
                        && y.is_none_or(|h| {
                            (f64::from(end[1]) - h).abs() < f64::from(crate::road_mesh::JOINT_DY_M)
                        })
                })
                .map(|(_, d, w, _)| ((on[0] * d[0] + on[1] * d[1]) / l, d, w))
                .filter(|(cos, ..)| *cos < -0.5)
                .min_by(|a, b| a.0.total_cmp(&b.0));
            let Some((_, d, wide)) = next else {
                continue;
            };
            let piece = |to: [f32; 3], width_m: f32| {
                let mut p = s.clone();
                p.dress.crossings.clear();
                p.points = vec![end, to];
                p.width_m = width_m;
                p
            };
            let into = [end[0] + d[0] as f32, end[1], end[2] + d[1] as f32];
            out[0].push(piece(into, *wide as f32));
            // (Half of its first stretch at most: the pieces of the two ends
            // of a bridge without a point between them must not meet – with
            // three ends at a joint it stayed open.)
            let t = (1.0 / l).min(0.5) as f32;
            let into = [0, 1, 2].map(|k| end[k] + (inner[k] - end[k]) * t);
            out[1].push(piece(into, s.width_m));
        }
    }
    out
}

/// So far from a strip's end the surface of the place it joins may begin (m).
const PLACE_GAP_M: f32 = 0.8;
/// A smaller gap than this is closed by the seams (m).
const PLACE_GAP_FROM_M: f32 = 0.03;

/// What lies open between a strip's end row and the place it joins.
struct PlaceGap {
    strip: usize,
    row: usize,
    /// Where the place begins, from the row's left to its right.
    far: Vec<Vec3>,
}

/// The gaps between the strips' ends and the surfaces of the places they
/// join: a strip ends on the place's mouth row, but the place's outline was
/// cut a little off it on one side here and there – a wedge or a strip up to
/// [`PLACE_GAP_M`] wide across the road showed what lies under it (114 of
/// 12,626 such ends in Andorra; the bridge at 42.47464 N 1.49052 E, where
/// the deck was a pale line across the whole road).
fn place_gaps(t: &ShapedTile<'_>) -> Vec<PlaceGap> {
    const PLACES: usize = 9;
    const STEP: f32 = 0.02;
    let mut out = Vec::new();
    if t.places.is_empty() {
        return out;
    }
    for (strip, (s, rows)) in t.strips.iter().zip(&t.rows).enumerate() {
        let (Some(rows), Owner::Edge(edge)) = (rows, t.owners[strip]) else {
            continue;
        };
        let n = s.points.len();
        let joined: Vec<&PlaceSurface> = (t.places.iter())
            .filter(|d| d.rec.members.iter().any(|m| m.edge as usize == edge))
            .map(|d| &*d.surface)
            .collect();
        if n < 2 || rows.len() != n || joined.is_empty() {
            continue;
        }
        for (row, inner) in [(0, 1), (n - 1, n - 2)] {
            let [l, r] = rows[row].map(Vec3::from);
            let along = Vec3::from(s.points[row]) - Vec3::from(s.points[inner]);
            let on = along.with_y(0.0).normalize_or_zero();
            let height = |q: Vec3| {
                let h = |sf: &&PlaceSurface| sf.height_at([f64::from(q.x), f64::from(q.z)]);
                let mut all = joined.iter().filter_map(h).map(|h| h as f32);
                all.find(|h| (h - q.y).abs() < 0.3)
            };
            let begins = |t: f32| {
                let near = l.lerp(r, t.clamp(0.02, 0.98));
                let steps = 1..=(PLACE_GAP_M / STEP) as usize;
                let mut at = steps.map(|k| k as f32 * STEP);
                at.find_map(|d| Some((d, height(near + on * d)?)))
            };
            // (Most ends meet their place: looked at in five places first.)
            let quick = [0.0, 0.25, 0.5, 0.75, 1.0].map(begins);
            let met = quick.iter().flatten();
            if met.clone().count() < 3 || met.clone().all(|b| b.0 <= PLACE_GAP_FROM_M) {
                continue;
            }
            let far = (0..PLACES).map(|k| {
                let t = k as f32 / (PLACES - 1) as f32;
                let near = l.lerp(r, t);
                begins(t).map_or(near, |(d, h)| (near + on * d).with_y(h))
            });
            out.push(PlaceGap {
                strip,
                row,
                far: far.collect(),
            });
        }
    }
    out
}

/// The rank of every owner of a tile's triangles ([`Drawn::own`]).
fn tile_ranks(t: &ShapedTile<'_>) -> Vec<Rank> {
    let strips = t.owners.iter().zip(&t.strips).enumerate();
    let mut out: Vec<Rank> = strips
        .map(|(i, (o, s))| match (o, t.graph) {
            (Owner::Edge(e), Some(g)) => Rank::strip(g, *e),
            _ => Rank::loose(s.class, f64::from(s.width_m), i),
        })
        .collect();
    let g = t.graph;
    out.extend(
        t.patches
            .iter()
            .map(|(p, _)| g.map_or(Rank::LAST, |g| Rank::patch(g, p))),
    );
    out.extend(
        t.places
            .iter()
            .map(|d| g.map_or(Rank::LAST, |g| Rank::place(g, d.rec))),
    );
    out.extend(
        t.open
            .iter()
            .map(|(e, _)| g.map_or(Rank::LAST, |g| Rank::strip(g, *e))),
    );
    out
}

/// The overlay code of a painted island's hatching (spec 4.8.10 R11, W2c
/// (2)): bit 4 of an overlay's lines code (`road.wesl`: diagonal stripes
/// in the plane, uv the offset from the patch's centre).
pub const HATCH_CODE: f32 = 16.0;
/// A painted island's edge line is this wide (m).
pub const ISLAND_LINE_M: f64 = 0.12;

/// The texture coordinates of a triangle of a junction surface or place
/// where the frame of its nearest road's line (`arm`) stretches it: laid
/// down in its own plane, by the frame at its middle `c` (spec 4.6 *Texture
/// in bends*). `None`: the frame's own do. `at`: its corners from above.
pub(crate) fn laid_anew(
    frame: &ocw_world::junction::wear::WearFrame,
    arm: usize,
    c: [f64; 2],
    at: [[f64; 2]; 3],
    p: [Vec3; 3],
) -> Option<[[f32; 2]; 3]> {
    let uv = at.map(|q| frame.uv(arm, q).map(|x| x as f32));
    (stretched(p, uv)? > STRETCH_MOST)
        .then(|| laid_flat(p, frame.uv(arm, c), frame.along_dir(arm, c)))
}

/// Pushes triangle `t` (indices into `m`) facing up (as the road strips:
/// a negative cross product in (x, z)).
pub(crate) fn push_up(m: &mut MeshArrays, t: [u32; 3]) {
    let p = |i: u32| m.positions[i as usize];
    let (a, b, c) = (p(t[0]), p(t[1]), p(t[2]));
    let cross = (b[0] - a[0]) * (c[2] - a[2]) - (b[2] - a[2]) * (c[0] - a[0]);
    if cross < 0.0 {
        m.indices.extend(t);
    } else {
        m.indices.extend([t[0], t[2], t[1]]);
    }
}

/// A patch's painted islands (spec 4.8.10 R11, W2c (2)): islands narrower
/// than a metre are paved over (`Patch::painted`) and drawn as an overlay
/// on the surface – a solid edge line along their outline and diagonal
/// hatching inside, no kerb and no fill ([`paint_island`]).
pub fn painted_islands(m: &mut MeshArrays, p: &Patch, ctx: &RoadContext<'_>) {
    if p.painted.is_empty() {
        return;
    }
    let lift = crate::ROAD_SURFACE_LIFT_M + crate::road_mesh::OVERLAY_LIFT_M;
    let colour = ctx.style.line_colour;
    let c = [p.centre[0], p.centre[2]];
    let at = |q: [f64; 2]| {
        let h = p.height_at(q).unwrap_or_else(|| p.field(q));
        Some(Vec3::new(q[0] as f32, h as f32 + lift, q[1] as f32))
    };
    for l in &p.painted {
        paint_island(m, l, c, colour, &at);
    }
}

/// A gap between two carriageways narrower than this on average is no island
/// but where they do not quite touch (m): it is paved and nothing is painted
/// on it. Its edge lines, wider than the gap and a chain of short pieces with
/// it, were a torn white line between the carriageways (Andorra la Vella,
/// Avinguda de Tarragona, 2026-12-28).
pub const PAINTED_LEAST_M: f64 = 0.5;

/// The mean width of a closed line: its area over half its length (m).
fn mean_width(ring: &[[f64; 2]]) -> f64 {
    let n = ring.len();
    let (mut a, mut l) = (0.0, 0.0);
    for k in 0..n {
        let (p, q) = (ring[k], ring[(k + 1) % n]);
        a += p[0] * q[1] - q[0] * p[1];
        l += (q[0] - p[0]).hypot(q[1] - p[1]);
    }
    a.abs() / l.max(1e-9)
}

/// Paints one island (`ring`) of a junction surface or place on its surface
/// (`at`): the hatching, and a solid line along its edge that stays inside
/// it where it is narrow. `c`: the surface's centre, the hatching's origin.
pub(crate) fn paint_island(
    m: &mut MeshArrays,
    ring: &[[f64; 2]],
    c: [f64; 2],
    colour: [f32; 3],
    at: &dyn Fn([f64; 2]) -> Option<Vec3>,
) {
    if ring.len() < 3 || mean_width(ring) < PAINTED_LEAST_M {
        return;
    }
    // (The union's rings are counterclockwise; a stored one may not be.)
    let area: f64 = (0..ring.len())
        .map(|k| (ring[k], ring[(k + 1) % ring.len()]))
        .map(|(p, q)| p[0] * q[1] - q[0] * p[1])
        .sum();
    let mut l = ring.to_vec();
    if area < 0.0 {
        l.reverse();
    }
    let tris = ocw_world::junction::place::painted_triangles(&l);
    let mut put = |poly: &[[f64; 2]], hatch: bool| {
        let Some(ps) = poly.iter().map(|&q| at(q)).collect::<Option<Vec<Vec3>>>() else {
            return;
        };
        let base = m.positions.len() as u32;
        for (q, p) in poly.iter().zip(ps) {
            let (uv, code) = match hatch {
                true => ([(q[0] - c[0]) as f32, (q[1] - c[1]) as f32], HATCH_CODE),
                // Solid paint: a disc's code at its centre.
                false => ([0.0, 0.0], MINI_DISC_CODE),
            };
            let code = [code_b(0, Kind::Crossing, 0), code];
            vertex(m, p, colour, 1.0, uv, code);
        }
        for k in 1..poly.len() as u32 - 1 {
            push_up(m, [base, base + k, base + k + 1]);
        }
    };
    for t in &tris {
        put(t, true);
    }
    let v = |q: [f64; 2]| bevy::math::DVec2::from(q);
    for k in 0..l.len() {
        let (a, b) = (v(l[k]), v(l[(k + 1) % l.len()]));
        let len = a.distance(b);
        if len < 1e-4 {
            continue;
        }
        // Counterclockwise: the island lies on the left.
        let inward = (b - a).perp() / len * ISLAND_LINE_M;
        let line = [a, b, b + inward, a + inward];
        for t in &tris {
            // (`one_surface::common` walks its loop the other way round.)
            let mut t = t.map(v);
            if (t[1] - t[0]).perp_dot(t[2] - t[0]) > 0.0 {
                t.swap(1, 2);
            }
            if let Some(q) = crate::one_surface::common(&line, &t) {
                let q: Vec<[f64; 2]> = q.into_iter().map(|q| q.to_array()).collect();
                put(&q, false);
            }
        }
    }
}

/// A mini-roundabout's disc (J3, OSM `highway=mini_roundabout`): an
/// overlay on the junction surface round `c` (a grid 0.5 m apart, at the
/// patch's drawn heights), painted white by `road.wesl` within the radius
/// (crossing kind 3 with half code 3: uv the offset from the centre, the
/// colour's alpha the radius).
pub fn mini_disc(m: &mut MeshArrays, p: &Patch, c: [f64; 2], ctx: &RoadContext<'_>) {
    let r = mini_disc_radius(p);
    let reach = r + 0.3;
    let n = ((2.0 * reach) / 0.5).ceil() as usize;
    let lift = crate::ROAD_SURFACE_LIFT_M + crate::road_mesh::OVERLAY_LIFT_M;
    let base = m.positions.len() as u32;
    let colour = ctx.style.line_colour;
    for j in 0..=n {
        for i in 0..=n {
            let d = [
                -reach + 2.0 * reach * i as f64 / n as f64,
                -reach + 2.0 * reach * j as f64 / n as f64,
            ];
            let q = [c[0] + d[0], c[1] + d[1]];
            let h = p.height_at(q).unwrap_or_else(|| p.field(q));
            vertex(
                m,
                Vec3::new(q[0] as f32, h as f32 + lift, q[1] as f32),
                colour,
                r as f32,
                [d[0] as f32, d[1] as f32],
                [code_b(0, Kind::Crossing, 0), MINI_DISC_CODE],
            );
        }
    }
    let w = n as u32 + 1;
    for j in 0..n as u32 {
        for i in 0..n as u32 {
            let (a, b) = (base + j * w + i, base + j * w + i + 1);
            let (cc, d) = (a + w, b + w);
            // Facing up (as the road strips).
            m.indices.extend([a, cc, b, b, cc, d]);
        }
    }
}

/// The overlay code of a mini-roundabout's disc: kind 3 + 4 × half code 3.
pub const MINI_DISC_CODE: f32 = 15.0;

fn v3(p: [f64; 3]) -> Vec3 {
    Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)
}

/// Pushes one road vertex (the road mesh format, `road_mesh`).
pub(crate) fn vertex(
    m: &mut MeshArrays,
    p: Vec3,
    colour: [f32; 3],
    half: f32,
    uv: [f32; 2],
    b: [f32; 2],
) {
    m.positions.push(p.to_array());
    m.normals.push([0.0, 1.0, 0.0]);
    m.colors.push([colour[0], colour[1], colour[2], half]);
    m.uvs.push(uv);
    m.uvs_b.push(b);
}

/// A junction surface's triangles by the road whose surface they have.
struct PatchMesh {
    vertices: Vec<[f64; 3]>,
    /// The main road's.
    main: Vec<[u32; 3]>,
    /// The unpaved arms' own (the triangle, the arm).
    arms: Vec<([u32; 3], usize)>,
}

impl PatchMesh {
    /// `hard`: per arm whether it is paved.
    fn new(p: &Patch, hard: &[bool]) -> Self {
        let roads: Vec<(bool, f64, Vec<[f64; 2]>)> = p
            .arms
            .iter()
            .zip(hard)
            .map(|(a, h)| {
                let line = if a.path.len() < 2 {
                    vec![[a.centre[0] - a.t[0], a.centre[1] - a.t[1]], a.centre]
                } else {
                    a.path.clone()
                };
                (*h, a.half, line)
            })
            .collect();
        let mut out = Self {
            vertices: p.vertices.clone(),
            main: Vec::new(),
            arms: Vec::new(),
        };
        let Some(ms) = crate::place_mesh::Materials::new(&roads) else {
            out.main = p.triangles.clone();
            return out;
        };
        let frame = p.wear_frame();
        for t in &p.triangles {
            let v = t.map(|i| p.vertices[i as usize]);
            let parts = ms.parts(&frame, v.map(|q| [q[0], q[2]]));
            if let [(q, arm)] = &parts[..]
                && q.len() == 3
            {
                if hard[*arm] {
                    out.main.push(*t);
                } else {
                    out.arms.push((*t, *arm));
                }
                continue;
            }
            for (q, arm) in parts {
                let base = out.vertices.len() as u32;
                out.vertices.extend(
                    q.iter()
                        .map(|c| [c.x, crate::place_mesh::plane_at(&v, [c.x, c.y]), c.y]),
                );
                // Walked as an up-facing triangle.
                for k in 1..q.len().max(2) as u32 - 1 {
                    let t = [base, base + k, base + k + 1];
                    if hard[arm] {
                        out.main.push(t);
                    } else {
                        out.arms.push((t, arm));
                    }
                }
            }
        }
        out
    }
}

/// A patch: its surface (two copies of the vertices where a through road's
/// edge line breaks on one side only) and its outline's dress.
pub fn patch_mesh(m: &mut MeshArrays, p: &Patch, looks: &[ArmLook], ctx: &RoadContext<'_>) {
    let lift = Vec3::Y * crate::ROAD_SURFACE_LIFT_M;
    // A paved road before an unpaved one (R3): its carriageway is whole,
    // the gravel begins at its edge.
    let hard = |a: usize| crate::place_mesh::paved(looks[a].surface);
    let main = match p.main_arm() {
        a if hard(a) => a,
        a => (0..p.arms.len())
            .filter(|&i| hard(i))
            .max_by(|&x, &y| p.arms[x].half.total_cmp(&p.arms[y].half))
            .unwrap_or(a),
    };
    let mesh = PatchMesh::new(p, &(0..p.arms.len()).map(hard).collect::<Vec<bool>>());
    let look = &looks[main];
    let half = p.arms[main].half as f32;
    let layer = look.surface.code();
    let far = ctx.colour(layer, {
        let c = crate::package::road_colour(look.class, look.surface);
        [c[0], c[1], c[2]]
    });
    let code = MarkCode::of(&look.dress, look.class, look.surface, &look.condition);
    // With lines: a through road's (its centre line runs on); without: the
    // side where other roads leave (no edge line, no cycle lane line).
    let plain = code.plain_extra_code();
    let (on, off) = if p.through.is_some() {
        let mut open = code;
        open.edge_lines = false;
        open.cycle = [CycleLane::None; 2];
        (
            (code.lines_code(), code.extra_code()),
            (open.lines_code(), open.extra_code()),
        )
    } else {
        ((0, plain), (0, plain))
    };
    let base = m.positions.len() as u32;
    let uvs: Vec<[f64; 2]> = mesh.vertices.iter().map(|q| p.uv([q[0], q[2]])).collect();
    let open = p.open_sides();
    let band = f64::from(half) - 1.2;
    let reaches_open = |t: &[u32; 3]| {
        t.iter().any(|&i| {
            let u = uvs[i as usize][0];
            (u < -band && open[0]) || (u > band && open[1])
        })
    };
    // A through road's painted lines run on in its frame across the
    // patch; everywhere else the wear follows each arm's own centre line
    // and fades out where the roads come together (spec 4.6 *Wear on
    // junction surfaces*, `ocw_world::junction::wear`).
    if p.through.is_some() && code.painted() {
        for (lines, extra) in [on, off] {
            for (q, uv) in mesh.vertices.iter().zip(&uvs) {
                vertex(
                    m,
                    v3(*q) + lift,
                    far,
                    half,
                    [uv[0] as f32, uv[1] as f32],
                    [code_b(layer, Kind::Surface, extra), lines as f32],
                );
            }
        }
        let nv = mesh.vertices.len() as u32;
        for t in &mesh.main {
            let copy = if reaches_open(t) { nv } else { 0 };
            m.indices.extend(t.map(|i| base + copy + i));
        }
    } else {
        let frame = p.wear_frame();
        let xz = |i: u32| {
            let q = mesh.vertices[i as usize];
            [q[0], q[2]]
        };
        // Each triangle in the frame of the arm nearest its centroid
        // (shared vertices once per arm: no across coordinate interpolated
        // between two roads' frames).
        let mut made: HashMap<(u32, bool, usize), u32> = HashMap::new();
        for t in &mesh.main {
            let c = t
                .iter()
                .map(|&i| xz(i))
                .fold([0.0; 2], |a, q| [a[0] + q[0] / 3.0, a[1] + q[1] / 3.0]);
            let arm = frame.nearest(c);
            let open_copy = reaches_open(t);
            let (lines, extra) = if open_copy { off } else { on };
            let at = t.map(|i| v3(mesh.vertices[i as usize]) + lift);
            if let Some(uv) = laid_anew(&frame, arm, c, t.map(xz), at) {
                let from = m.positions.len() as u32;
                for k in 0..3 {
                    let w = frame.weight_in(arm, xz(t[k])) as f32;
                    let fade = crate::road_mesh::WEAR_FADE_CODE * (1.0 - w);
                    let code = code_b(layer, Kind::Surface, extra) - fade;
                    vertex(m, at[k], far, half, uv[k], [code, lines as f32]);
                }
                m.indices.extend([from, from + 1, from + 2]);
                continue;
            }
            let tri = t.map(|i| {
                *made.entry((i, open_copy, arm)).or_insert_with(|| {
                    let uv = frame.uv(arm, xz(i));
                    // The wear this road keeps here (none where another
                    // road's line is nearer: the triangle reaches across).
                    let w = frame.weight_in(arm, xz(i)) as f32;
                    let k = m.positions.len() as u32;
                    vertex(
                        m,
                        v3(mesh.vertices[i as usize]) + lift,
                        far,
                        half,
                        [uv[0] as f32, uv[1] as f32],
                        [
                            code_b(layer, Kind::Surface, extra)
                                - crate::road_mesh::WEAR_FADE_CODE * (1.0 - w),
                            lines as f32,
                        ],
                    );
                    k
                })
            });
            m.indices.extend(tri);
        }
    }
    // The unpaved arms' own ground, up to the paved roads' edge.
    if !mesh.arms.is_empty() {
        let frame = p.wear_frame();
        for (t, arm) in &mesh.arms {
            let look = &looks[*arm];
            let layer = look.surface.code();
            let c = crate::package::road_colour(look.class, look.surface);
            let far = ctx.colour(layer, [c[0], c[1], c[2]]);
            let code = MarkCode::of(&look.dress, look.class, look.surface, &look.condition);
            let v = t.map(|i| mesh.vertices[i as usize]);
            let xz = v.map(|q| [q[0], q[2]]);
            let c = [0, 1].map(|k| (xz[0][k] + xz[1][k] + xz[2][k]) / 3.0);
            // (Laid down where the road's frame stretches it, as above.)
            let uv = laid_anew(&frame, *arm, c, xz, v.map(|q| v3(q) + lift))
                .unwrap_or_else(|| xz.map(|q| frame.uv(*arm, q).map(|x| x as f32)));
            for (q, uv) in v.into_iter().zip(uv) {
                let w = frame.weight_in(*arm, [q[0], q[2]]) as f32;
                m.indices.push(m.positions.len() as u32);
                vertex(
                    m,
                    v3(q) + lift,
                    far,
                    p.arms[*arm].half as f32,
                    uv,
                    [
                        code_b(layer, Kind::Surface, code.plain_extra_code())
                            - crate::road_mesh::WEAR_FADE_CODE * (1.0 - w),
                        0.0,
                    ],
                );
            }
        }
    }
    // The outline between the mouths.
    for c in &p.chains {
        let n = c.points.len();
        if n < 2 {
            continue;
        }
        let edge: Vec<Vec3> = c.points.iter().map(|q| v3(*q) + lift).collect();
        let (ai, aj) = (&p.arms[c.from_arm], &p.arms[c.to_arm]);
        let horiz = |a: Vec3, b: Vec3| (b - a).with_y(0.0).normalize_or_zero();
        let mouth_out = |arm: &ocw_world::junction::Arm, q: Vec3| {
            horiz(
                Vec3::new(arm.centre[0] as f32, q.y, arm.centre[1] as f32),
                q,
            )
        };
        let out: Vec<Vec3> = (0..n)
            .map(|k| {
                if k == 0 {
                    return mouth_out(ai, edge[0]);
                }
                if k == n - 1 {
                    return mouth_out(aj, edge[n - 1]);
                }
                let (d0, d1) = (horiz(edge[k - 1], edge[k]), horiz(edge[k], edge[k + 1]));
                let d = (d0 + d1).normalize_or_zero();
                Vec3::new(d.z, 0.0, -d.x)
            })
            .collect();
        let mut along = vec![0.0f32; n];
        for k in 1..n {
            along[k] = along[k - 1] + (edge[k] - edge[k - 1]).length();
        }
        let total = along[n - 1].max(1e-3);
        // Arm i's side facing the corner (its + side), arm j's (its −).
        let side_of = |arm: &ocw_world::junction::Arm, look: &ArmLook, plus: bool| -> usize {
            usize::from((plus == arm.at_from) != look.reversed)
        };
        let (li, lj) = (&looks[c.from_arm], &looks[c.to_arm]);
        let (si, sj) = (side_of(ai, li, true), side_of(aj, lj, false));
        // A surface of the road surface plan (spec 4.8.10 W2) runs its
        // outline along the arms' carriageways far out, with sharp notches
        // where they part: the sidewalks end at its mouths, no kerb runs
        // round it (a kerb band drawn along a notch crosses the road).
        let (wi, wj) = if p.by_plan {
            (0.0, 0.0)
        } else {
            (li.dress.sidewalk_m[si], lj.dress.sidewalk_m[sj])
        };
        // On a bridge deck no verge, skirt or sidewalk into the air: the
        // deck has its own sides (as a strip's points there; a junction
        // surface over a bridged ring, 2026-12-21).
        let flags: Vec<bool> = edge
            .iter()
            .map(|t| (ctx.deck)([t.x, t.y - lift.y, t.z]))
            .collect();
        let kerbs: Vec<(f32, f32)> = along
            .iter()
            .zip(&flags)
            .map(|(a, &on_deck)| {
                if on_deck {
                    return (0.0, 0.0);
                }
                let f = a / total;
                let w = wi + (wj - wi) * f;
                let used = ocw_world::road_dress::kerb_used;
                let ki = if wi > 0.0 { used(li.dress.kerb_m) } else { 0.0 };
                let kj = if wj > 0.0 { used(lj.dress.kerb_m) } else { 0.0 };
                (w, ki + (kj - ki) * f)
            })
            .collect();
        let strip = RoadStrip {
            class: li.class,
            width_m: 2.0 * half,
            points: Vec::new(),
            surface: li.surface,
            dress: RoadDress {
                sidewalk_asphalt: li.dress.sidewalk_asphalt,
                ..li.dress.clone()
            },
            lit: ocw_world::RoadLit::Unknown,
            condition: li.condition,
        };
        let dress_look = DressLook::of(&strip, ctx);
        // The verge round the corner as wide as the ground's drop asks,
        // as the arms' strips have it at their mouths (§4.8.8 Rule, J5):
        // it meets their verges there without a step or a hole; along the
        // corner smoothed into one even band and narrower where the corner
        // turns towards it (no fold; J4 kept it at its narrowest, a wall
        // where the ground lies low).
        let narrow = vec![0.0f32; n];
        side_dress(
            m,
            &SideDress {
                side: -1.0,
                half,
                sidewalk: kerbs.iter().any(|k| k.0 > 0.0),
                edge: &edge,
                out: &out,
                along: &along,
                kerbs: &kerbs,
                decks: &flags,
                narrow: &narrow,
                corner: true,
            },
            &dress_look,
            ctx,
        );
    }
}

/// A tile's terrain grid: `n × n` vertices from `origin`, `spacing` apart
/// (row-major along +z, as `package::terrain_arrays_kept` lays them out).
#[derive(Debug, Clone, Copy)]
pub struct TerrainGrid {
    pub origin: [f64; 2],
    pub spacing: f64,
    pub n: usize,
}

/// Lowers the terrain under the junction surfaces (J1; J2 settles it in
/// the package): under a patch to [`TERRAIN_UNDER_M`] under its drawn
/// surface (its corners reach beyond the ground the world builder settled
/// under the strips, §4.8.3), and where a patch or a side road's blend
/// lies below the road's own profile, by as much as the road was lowered
/// – fully within a grid spacing of the road's edge, fading out over the
/// next (the builder settled the ground to the old profile; a road lowered
/// by a metre would lie under it).
pub fn lower_terrain(
    terrain: &mut MeshArrays,
    g: &RoadGraph,
    patches: &[&Patch],
    grid: TerrainGrid,
) {
    if patches.is_empty() || terrain.positions.len() != grid.n * grid.n {
        return;
    }
    let orig: Vec<f32> = terrain.positions.iter().map(|q| q[1]).collect();
    let sp = grid.spacing.max(1e-3);
    for patch in patches {
        for (ai, arm) in patch.arms.iter().enumerate() {
            let reach = arm.half + 2.0 * sp;
            for (c, delta) in JunctionSet::sunk(g, patch, ai) {
                let lo = |x: f64, o: f64| (((x - reach - o) / sp).floor().max(0.0)) as usize;
                let hi = |x: f64, o: f64| {
                    ((((x + reach - o) / sp).ceil()).max(0.0) as usize).min(grid.n - 1)
                };
                for k in lo(c[1], grid.origin[1])..=hi(c[1], grid.origin[1]) {
                    for i in lo(c[0], grid.origin[0])..=hi(c[0], grid.origin[0]) {
                        let idx = k * grid.n + i;
                        let q = &mut terrain.positions[idx];
                        let d = ocw_world::junction::len(
                            f64::from(q[0]) - c[0],
                            f64::from(q[2]) - c[1],
                        );
                        let w = ((arm.half + 2.0 * sp - d) / sp).clamp(0.0, 1.0);
                        if w > 0.0 {
                            q[1] = q[1].min(orig[idx] + (delta * w) as f32);
                        }
                    }
                }
            }
        }
    }
    for q in &mut terrain.positions {
        let p = [f64::from(q[0]), f64::from(q[2])];
        for patch in patches {
            if p[0] < patch.min[0] - 1.0
                || p[1] < patch.min[1] - 1.0
                || p[0] > patch.max[0] + 1.0
                || p[1] > patch.max[1] + 1.0
            {
                continue;
            }
            if let Some(h) = patch.height_at(p) {
                let top = h as f32 + crate::ROAD_SURFACE_LIFT_M - TERRAIN_UNDER_M;
                q[1] = q[1].min(top);
            }
        }
    }
}

/// The patches whose surface may reach into tile `key` (its edges' end
/// vertices).
pub fn patches_near<'a>(g: &RoadGraph, pj: &'a PackageJunctions, key: TileKey) -> Vec<&'a Patch> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for &ei in pj.tile_edges(key) {
        let e = &g.edges[ei as usize];
        for v in [e.from.0 as usize, e.to.0 as usize] {
            if seen.insert(v)
                && let Some(p) = pj.set.patch(g, v)
                && !out.iter().any(|q: &&Patch| q.vertex == p.vertex)
            {
                out.push(p);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod joint_tests {
    use super::*;
    use ocw_world::graph::RoadClass;
    use ocw_world::junction::place::{PlaceMember, PlaceSurface, StoredPlace};

    fn at_place<'a>(s: RoadStrip, g: &'a RoadGraph, place: &'a StoredPlace) -> ShapedTile<'a> {
        ShapedTile {
            strips: vec![s],
            rows: vec![None],
            bands: vec![None],
            owners: vec![Owner::Edge(1)],
            patches: vec![],
            discs: vec![],
            graph: Some(g),
            places: vec![crate::place_mesh::PlaceDraw {
                index: 0,
                rec: place,
                surface: std::sync::Arc::new(PlaceSurface::of_triangles(vec![], vec![])),
                looks: vec![],
            }],
            crossings: vec![],
            lower_round: vec![],
            round: vec![],
            open: vec![],
            open_rows: vec![],
            open_joins: vec![],
            roofed: vec![],
        }
    }

    /// The end of the place's road can lie directly under the bridge.
    /// Coincident plan coordinates alone do not make a joint.
    #[test]
    fn only_a_place_at_deck_height_joins_the_strip() {
        use ocw_world::junction::fixtures::{Road, graph};
        let class = RoadClass::Secondary;
        let v = [[-4.0, 0.0], [0.0, 0.0], [0.0, 0.0], [10.0, 0.0]];
        let place = StoredPlace {
            members: vec![PlaceMember {
                edge: 0,
                s0: 0.0,
                s1: 4.0,
                inner: true,
                open: [false; 2],
            }],
            ..Default::default()
        };
        for reversed in [false, true] {
            for (y, joins) in [
                (1.0, false),
                (6.5, false),
                (6.501, true),
                (7.0, true),
                (7.5, false),
            ] {
                let (from, to) = if reversed { (1, 0) } else { (0, 1) };
                let g = graph(
                    &v,
                    vec![
                        // Only the endpoint at the strip should count.
                        Road::straight(&v, from, to, class, 5.0, move |s| {
                            if (s == 0.0) == reversed {
                                y
                            } else if joins {
                                1.0
                            } else {
                                7.0
                            }
                        }),
                        Road::straight(&v, 2, 3, class, 5.0, |_| 7.0),
                    ],
                );
                let strip = RoadStrip {
                    class,
                    width_m: 5.0,
                    points: vec![[0.0, 7.0, 0.0], [10.0, 7.0, 0.0]],
                    surface: RoadSurface::Asphalt,
                    dress: RoadDress::default(),
                    lit: ocw_world::RoadLit::Unknown,
                    condition: Default::default(),
                };
                let joints = place_joints(&at_place(strip, &g, &place));
                assert_eq!(
                    joints.map(|r| r.len()),
                    [usize::from(joins); 2],
                    "height {y}, reversed {reversed}"
                );
            }
        }
    }

    /// A bridge's strip along `way` (x, z), with a road before it from `v0`
    /// and, with `v3`, one behind it to there, both wholly part of a square:
    /// asserts that there is road round the outside of both bends.
    fn closed(
        class: RoadClass,
        width_m: f32,
        v0: [f64; 2],
        way: &[[f64; 2]],
        v3: Option<[f64; 2]>,
    ) {
        use ocw_world::junction::fixtures::{Road, graph};
        let last = way.len() - 1;
        let surface = RoadSurface::of_class(class);
        let s = RoadStrip {
            class,
            width_m,
            points: way
                .iter()
                .map(|p| [p[0] as f32, 1.0, p[1] as f32])
                .collect(),
            surface,
            dress: RoadDress::default(),
            lit: ocw_world::RoadLit::Unknown,
            condition: Default::default(),
        };
        let mut v = vec![v0, way[0], way[last]];
        v.extend(v3);
        let roads = (1..v.len())
            .map(|k| {
                Road::straight(
                    &v,
                    k as u32 - 1,
                    k as u32,
                    class,
                    f64::from(width_m),
                    |_| 1.0,
                )
            })
            .collect();
        let g = graph(&v, roads);
        let member = |edge: u32| PlaceMember {
            edge,
            s0: 0.0,
            s1: g.edges[edge as usize].length_m() as f32,
            inner: true,
            open: [false; 2],
        };
        let place = StoredPlace {
            arms: 2,
            members: [0, 2][..v.len() - 2].iter().map(|&e| member(e)).collect(),
            ..Default::default()
        };
        let t = at_place(s, &g, &place);
        let style = Default::default();
        let ctx = RoadContext {
            colours: None,
            ground: &|_, _| None,
            deck: &|_| false,
            style: &style,
            dead_ends: &[],
            clip: None,
            passages: None,
        };
        let d = drawn_tile(&t, &ctx, true);
        let m = &d.meshes.roads;
        let vec = |p: [f64; 2]| bevy::math::Vec2::new(p[0] as f32, p[1] as f32);
        let mut bends = vec![[v0, way[0], way[1]]];
        bends.extend(v3.map(|v| [way[last - 1], way[last], v]));
        for [a, at, b] in bends {
            // On the outside of the bend, between the two rows.
            let into = (vec(at) - vec(a)).normalize() - (vec(b) - vec(at)).normalize();
            let out = into.normalize();
            for share in [0.12, 0.25, 0.5, 0.75, 0.95] {
                let q = vec(at) + out * width_m / 2.0 * share;
                let on = m.indices.as_chunks::<3>().0.iter().any(|t| {
                    let v = t.map(|i| Vec3::from(m.positions[i as usize]).xz());
                    let c = [0, 1, 2].map(|k| (v[(k + 1) % 3] - v[k]).perp_dot(q - v[k]));
                    c.iter().all(|c| *c <= 1e-6)
                });
                assert!(
                    on,
                    "a gap at the joint {at:?}, {share} of the way to the edge"
                );
            }
        }
        assert_eq!(d.own.len(), m.indices.len() / 3);
    }

    /// Noflerstrasse, Liechtenstein (47.2454 N 9.5394 E, test build of
    /// 2026-12-29): the bridge begins at a bend of 1.6 degrees where the
    /// road before it is part of a square. The strip's end stood square to
    /// the bridge, the square's mouth to the road, and the deck showed
    /// between them as a pale line from the middle to the edge.
    #[test]
    fn a_strip_joins_a_place_at_a_bend_without_a_gap() {
        let way = [[0.0, 0.0], [-3.378, -1.532], [-7.2, -3.06]];
        closed(RoadClass::Secondary, 6.5, [4.0, 1.95], &way, None);
    }

    /// A strip that ends on the mouth row of a square whose surface was cut
    /// askew to it (Andorra, 42.47464 N 1.49052 E): road up to the square,
    /// and nothing drawn where the two meet.
    #[test]
    fn a_strip_goes_on_to_a_place_cut_askew() {
        use ocw_world::junction::fixtures::{Road, graph};
        let class = RoadClass::Residential;
        let v = [[-4.0, 0.0], [20.0, 0.0]];
        let g = graph(&v, vec![Road::straight(&v, 0, 1, class, 5.0, |_| 1.0)]);
        let place = StoredPlace {
            members: vec![PlaceMember {
                edge: 0,
                s0: 0.0,
                s1: 4.0,
                inner: false,
                open: [false, true],
            }],
            ..Default::default()
        };
        // The square's edge: `gap` off the strip's end on the left (−z), at
        // it on the right.
        let gaps = |gap: f64| {
            let surface = PlaceSurface::of_triangles(
                vec![
                    [-6.0, 1.0, -3.0],
                    [-gap, 1.0, -2.5],
                    [0.0, 1.0, 2.5],
                    [-6.0, 1.0, 3.0],
                ],
                vec![[0, 1, 2], [0, 2, 3]],
            );
            let t = ShapedTile {
                strips: vec![RoadStrip {
                    class,
                    width_m: 5.0,
                    points: vec![[0.0, 1.0, 0.0], [16.0, 1.0, 0.0]],
                    surface: RoadSurface::Asphalt,
                    dress: RoadDress::default(),
                    lit: ocw_world::RoadLit::Unknown,
                    condition: Default::default(),
                }],
                rows: vec![Some(vec![
                    [[0.0, 1.0, -2.5], [0.0, 1.0, 2.5]],
                    [[16.0, 1.0, -2.5], [16.0, 1.0, 2.5]],
                ])],
                bands: vec![None],
                owners: vec![Owner::Edge(0)],
                patches: vec![],
                discs: vec![],
                graph: Some(&g),
                places: vec![crate::place_mesh::PlaceDraw {
                    index: 0,
                    rec: &place,
                    surface: std::sync::Arc::new(surface),
                    looks: vec![],
                }],
                crossings: vec![],
                lower_round: vec![],
                round: vec![],
                open: vec![],
                open_rows: vec![],
                open_joins: vec![],
                roofed: vec![],
            };
            let style = Default::default();
            let ctx = RoadContext {
                colours: None,
                ground: &|_, _| None,
                deck: &|_| false,
                style: &style,
                dead_ends: &[],
                clip: None,
                passages: None,
            };
            let mut m = MeshArrays::default();
            for g in place_gaps(&t) {
                let row = t.rows[0].as_ref().unwrap()[g.row];
                assert_eq!(g.row, 0);
                crate::road_mesh::end_fill(&mut m, &t.strips[0], false, row, &g.far, &ctx);
            }
            m
        };
        let m = gaps(0.6);
        let on = |x: f32, z: f32| {
            let q = bevy::math::Vec2::new(x, z);
            m.indices.as_chunks::<3>().0.iter().any(|t| {
                let v = t.map(|i| Vec3::from(m.positions[i as usize]).xz());
                let c = [0, 1, 2].map(|k| (v[(k + 1) % 3] - v[k]).perp_dot(q - v[k]));
                c.iter().all(|c| *c <= 1e-6)
            })
        };
        for z in [-2.4f32, -1.5, -0.5, 0.5, 1.5] {
            let open = 0.6 * (2.5 - z) / 5.0;
            for share in [0.05, 0.5, 0.95] {
                assert!(on(-open * share, z), "open at {z}, {share} of {open}");
            }
            assert!(!on(-open - 0.05, z), "over the square at {z}");
        }
        assert!(gaps(0.0).indices.is_empty());
        // Farther off it is another place.
        assert!(gaps(4.0).indices.len() < 3 * 16);
    }

    /// A track's bridge of 2.7 m between two parts of one square, without a
    /// point between its ends (Liechtenstein, 47.11147 N 9.53304 E): the
    /// pieces for its two joints met each other, neither was closed, and
    /// grass showed from the edge to the middle of the track.
    #[test]
    fn both_ends_of_a_short_bridge_join_a_place_without_a_gap() {
        let way = [[-1559.34, 5311.75], [-1560.10, 5309.13]];
        let (v0, v3) = ([-1559.41, 5317.49], [-1562.0, 5304.5]);
        closed(RoadClass::Track, 3.0, v0, &way, Some(v3));
    }
}
