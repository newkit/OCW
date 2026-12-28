//! Several world packages ridden as one world (spec §2.2.2 region border,
//! §4.5, §4.7): the package the ride starts in (the *home* package) and
//! its installed neighbours.
//!
//! - **Frames:** each package keeps its own local metres. Everything at
//!   runtime (physics, the joined road graph, rendering) is in the home
//!   package's metres; a neighbour's metres map into them with a
//!   [`Frame`]. For the local projection of [`crate::geo`] this map is
//!   exactly affine (a scale along x and a shift), so the neighbour's
//!   tiles, its roads in the joined graph and its ground heights line up
//!   with the home package to floating-point precision. Packages built
//!   with a common projection origin (`world-builder package --origin`)
//!   map with the identity. UTM packages (spec 4.7.3 KP) of one zone map
//!   by a pure shift (whole kilometres); UTM packages of two zones (the
//!   global grid across a zone border, spec 4.7.4 S-3a) by a rotation by
//!   the difference of their grid convergences and a shift, fitted where
//!   their roads cross ([`Frame::between_zones`]); a set mixing the local
//!   rule and UTM is refused.
//! - **Road graph:** [`WorldSet::add_neighbour`] links the neighbour's
//!   boundary vertices to the joined graph ([`crate::border`]) and adds it
//!   when at least one road crosses; the joined graph is fixed for the
//!   ride (junction ids are its vertex indices, spec §6.5).
//! - **Ground ownership:** tiles of neighbouring packages overlap (each
//!   package has a margin of terrain-only tiles beyond its border). Every
//!   point belongs to the first *resident* package that has a tile there
//!   and whose region contains it, else to the first resident package
//!   (home first) that has a tile there ([`WorldSet::owner`]). The renderer draws a terrain cell, water,
//!   trees and buildings of a package only where that package owns the
//!   ground, so the seam has no double or missing terrain.
//! - **Residency:** the graph of every member stays loaded; the tiles
//!   (terrain, land use, buildings – the bulk of a package) of a neighbour
//!   are kept only while the rider is near it ([`WorldSet::plan_residency`],
//!   [`LOAD_DISTANCE_M`], [`UNLOAD_DISTANCE_M`],
//!   [`MAX_RESIDENT_NEIGHBOURS`]). Loading is the caller's job (file
//!   access is not allowed here, spec §3.5).
//!
//! Pure: no files, threads or clocks.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::border::{Placed, join_graphs, match_border};
use crate::geo::Projection;
use crate::graph::RoadGraph;
use crate::package::{TileKey, WorldPackage};
use crate::region::{PackageRegion, in_ring};

/// A neighbour's tiles are loaded when the rider comes this close to its
/// region (m).
pub const LOAD_DISTANCE_M: f64 = 3000.0;
/// … and dropped again beyond this distance (hysteresis).
pub const UNLOAD_DISTANCE_M: f64 = 5000.0;
/// Memory budget: at most this many neighbours have their tiles loaded
/// (the nearest ones). A package is about 30 MB in memory.
pub const MAX_RESIDENT_NEIGHBOURS: usize = 2;

/// Maps one package's local metres into another's: `x' = scale_x · x`
/// (the local rule's scale), then turned by `rotation` about the vertical
/// and shifted by `offset`: `x'' = cos·x' + sin·z + offset[0]`, `z'' =
/// −sin·x' + cos·z + offset[1]` – the order and sense of a Bevy
/// transform's scale, rotation about +y and translation. Exact for the
/// local rule and within one UTM zone (no rotation); between two zones a
/// rotation and a shift fitted at one point ([`Frame::between_zones`],
/// spec 4.7.4 S-3a).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub scale_x: f64,
    /// Rotation about the vertical (radians; positive turns +x towards
    /// −z, as `Quat::from_rotation_y`); 0 but between two UTM zones.
    pub rotation: f64,
    pub offset: [f64; 2],
}

impl Default for Frame {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Frame {
    pub const IDENTITY: Frame = Frame {
        scale_x: 1.0,
        rotation: 0.0,
        offset: [0.0, 0.0],
    };

    /// A pure shift.
    pub fn shift(offset: [f64; 2]) -> Self {
        Self {
            offset,
            ..Self::IDENTITY
        }
    }

    /// From the metres of projection `from` into those of `to`: the local
    /// rule around two origins, or UTM frames of one zone (exact); two
    /// zones fitted halfway between the two origins
    /// ([`Frame::between_projections_at`] fits at a given point); an error
    /// for the local rule mixed with UTM.
    pub fn between_projections(from: &Projection, to: &Projection) -> Result<Self, String> {
        let (a, b) = (from.origin(), to.origin());
        Self::between_projections_at(from, to, ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0))
    }

    /// [`Frame::between_projections`] with two UTM zones fitted at `at`
    /// (lat, lon): where the two areas meet (their roads' crossings).
    pub fn between_projections_at(
        from: &Projection,
        to: &Projection,
        at: (f64, f64),
    ) -> Result<Self, String> {
        if from == to {
            return Ok(Self::IDENTITY);
        }
        if let Some(offset) = from.utm_shift_to(to) {
            return Ok(Self::shift(offset));
        }
        match (from, to) {
            (Projection::Local(_), Projection::Local(_)) => {
                Ok(Self::between(from.origin(), to.origin()))
            }
            (Projection::Utm(_), Projection::Utm(_)) => Ok(Self::between_zones(from, to, at)),
            _ => Err(format!(
                "the packages are in different projections ({} and {}); rebuild them in one",
                from.describe(),
                to.describe()
            )),
        }
    }

    /// From the metres of `from` into those of `to` (UTM frames of two
    /// zones), fitted at `at` (lat, lon), spec 4.7.4 *Projection zones*:
    /// the rotation is the angle between the two grids' east directions
    /// there – the difference of the grid convergences, 2 × 2.2° across a
    /// zone border at 48 N – and the shift puts `at` exactly on itself.
    /// The two grids' scales differ by less than 3e-5 within the 2 km
    /// overlap band of a border (both zones' scale factors are equal on
    /// it) and are left out, as the spec's "a rotation and a shift" says.
    /// Away from `at` the fit drifts as the convergence changes along the
    /// border (about 0.35 m at 8 km, 1.4 m at 16 km at 48 N; measured in
    /// the tests), so a world set fits it where the roads cross.
    pub fn between_zones(from: &Projection, to: &Projection, at: (f64, f64)) -> Self {
        let pa = from.project(at.0, at.1);
        let pb = to.project(at.0, at.1);
        // A step of about 100 m east along the parallel, in both grids.
        let d = (100.0 / (crate::geo::prime_vertical_radius(at.0) * at.0.to_radians().cos()))
            .to_degrees();
        let qa = from.project(at.0, at.1 + d);
        let qb = to.project(at.0, at.1 + d);
        let ang_a = (qa[1] - pa[1]).atan2(qa[0] - pa[0]);
        let ang_b = (qb[1] - pb[1]).atan2(qb[0] - pb[0]);
        // The +y rotation turns +x towards −z: a direction at angle θ
        // (atan2 of z over x) goes to θ − rotation.
        let mut f = Self {
            scale_x: 1.0,
            rotation: ang_a - ang_b,
            offset: [0.0, 0.0],
        };
        let r = f.apply(pa);
        f.offset = [pb[0] - r[0], pb[1] - r[1]];
        f
    }

    /// From the metres around projection origin `from` into those around
    /// `to` (both (lat, lon), the local rule).
    pub fn between(from: (f64, f64), to: (f64, f64)) -> Self {
        if from == to {
            return Self::IDENTITY;
        }
        let target = Projection::local(to.0, to.1);
        Self {
            scale_x: to.0.to_radians().cos() / from.0.to_radians().cos(),
            rotation: 0.0,
            offset: target.project(from.0, from.1),
        }
    }

    pub fn apply(&self, p: [f64; 2]) -> [f64; 2] {
        let x = self.scale_x * p[0];
        if self.rotation == 0.0 {
            return [x + self.offset[0], p[1] + self.offset[1]];
        }
        let (s, c) = self.rotation.sin_cos();
        [
            c * x + s * p[1] + self.offset[0],
            -s * x + c * p[1] + self.offset[1],
        ]
    }

    pub fn invert(&self, p: [f64; 2]) -> [f64; 2] {
        let (x, z) = (p[0] - self.offset[0], p[1] - self.offset[1]);
        if self.rotation == 0.0 {
            return [x / self.scale_x, z];
        }
        let (s, c) = self.rotation.sin_cos();
        [(c * x - s * z) / self.scale_x, s * x + c * z]
    }

    /// The inverse map (from `to`'s metres into `from`'s), when there is
    /// no east–west scale (UTM frames).
    pub fn inverse(&self) -> Self {
        let mut f = Self {
            scale_x: 1.0 / self.scale_x,
            rotation: -self.rotation,
            offset: [0.0, 0.0],
        };
        let o = f.apply(self.offset);
        f.offset = [-o[0], -o[1]];
        f
    }

    pub fn is_identity(&self) -> bool {
        *self == Self::IDENTITY
    }

    /// `self` followed by `next` (`next ∘ self`): a point mapped by
    /// [`Frame::apply`] of the result lands where `next.apply(self.apply(p))`
    /// does. `next` must have no east–west scale (UTM frames, spec 4.7.5
    /// W1's rebase); `self` may have one.
    pub fn then(&self, next: &Frame) -> Frame {
        debug_assert!(
            next.scale_x == 1.0,
            "a frame with a scale cannot follow a rotation"
        );
        Frame {
            scale_x: self.scale_x,
            rotation: self.rotation + next.rotation,
            offset: next.apply(self.offset),
        }
    }

    /// A direction (x, z) turned by the frame's rotation (no shift, no
    /// scale): a heading, a wind or sun vector in the other frame.
    pub fn turn(&self, d: [f64; 2]) -> [f64; 2] {
        if self.rotation == 0.0 {
            return d;
        }
        let (s, c) = self.rotation.sin_cos();
        [c * d[0] + s * d[1], -s * d[0] + c * d[1]]
    }

    /// A point (x, y, z) mapped by the frame (the height kept).
    pub fn apply3(&self, p: [f64; 3]) -> [f64; 3] {
        let q = self.apply([p[0], p[2]]);
        [q[0], p[1], q[1]]
    }
}

/// A region in the home package's metres.
#[derive(Debug, Clone, PartialEq)]
struct MetricRegion {
    min: [f64; 2],
    max: [f64; 2],
    /// Rings as (z, x) so [`in_ring`] works on them unchanged.
    outer: Vec<Vec<(f64, f64)>>,
    holes: Vec<Vec<(f64, f64)>>,
}

impl MetricRegion {
    fn new(r: &PackageRegion, home: &Projection) -> Self {
        let a = home.project(r.north, r.west);
        let b = home.project(r.south, r.east);
        let ring = |ring: &Vec<(f64, f64)>| -> Vec<(f64, f64)> {
            ring.iter()
                .map(|&(lat, lon)| {
                    let p = home.project(lat, lon);
                    (p[1], p[0])
                })
                .collect()
        };
        Self {
            min: [a[0].min(b[0]), a[1].min(b[1])],
            max: [a[0].max(b[0]), a[1].max(b[1])],
            outer: r.outer.iter().map(ring).collect(),
            holes: r.holes.iter().map(ring).collect(),
        }
    }

    fn contains(&self, p: [f64; 2]) -> bool {
        (self.min[0]..=self.max[0]).contains(&p[0])
            && (self.min[1]..=self.max[1]).contains(&p[1])
            && (self.outer.is_empty()
                || (self.outer.iter().any(|r| in_ring(r, (p[1], p[0])))
                    && !self.holes.iter().any(|r| in_ring(r, (p[1], p[0])))))
    }

    /// Distance from `p` to the box (0 inside).
    fn box_distance(&self, p: [f64; 2]) -> f64 {
        let dx = (self.min[0] - p[0]).max(p[0] - self.max[0]).max(0.0);
        let dz = (self.min[1] - p[1]).max(p[1] - self.max[1]).max(0.0);
        dx.hypot(dz)
    }
}

/// One package of the set.
#[derive(Debug, Clone)]
pub struct Member {
    /// Package id (manifest id, or `local/<name>`), for logs.
    pub id: String,
    pub name: String,
    pub origin: (f64, f64),
    /// The package's projection.
    pub projection: Projection,
    /// This package's metres → the home package's metres.
    pub frame: Frame,
    /// Roads linked to the packages before it (0 for the home package).
    pub links: usize,
    /// Where they cross the border (home metres).
    pub crossings: Vec<[f64; 2]>,
    region: Option<MetricRegion>,
    /// The region on the globe (made metric again by a rebase).
    geo_region: Option<PackageRegion>,
    tile_size_m: f64,
    tile_keys: BTreeSet<TileKey>,
    /// Box of the tiles in home metres (the region when there is none).
    tiles_min: [f64; 2],
    tiles_max: [f64; 2],
    resident: Option<Arc<WorldPackage>>,
    /// The coarse far level of a streamed package (spec 4.7.4 S-1): every
    /// tile's heights at the far terrain's grid with the land use and look
    /// the far meshes read ([`crate::package::StreamedPackage::far_package`]);
    /// `None`: the far terrain is drawn from the resident tiles.
    far: Option<Arc<WorldPackage>>,
}

impl Member {
    /// The package with its tiles, while they are loaded.
    pub fn package(&self) -> Option<&Arc<WorldPackage>> {
        self.resident.as_ref()
    }

    pub fn is_resident(&self) -> bool {
        self.resident.is_some()
    }

    /// The coarse far level of a streamed package (spec 4.7.4 S-1).
    pub fn far(&self) -> Option<&Arc<WorldPackage>> {
        self.far.as_ref()
    }

    /// Terrain height at `q` (this package's metres): from the resident
    /// tile, else from the coarse far level.
    pub fn height(&self, q: [f64; 2]) -> Option<f64> {
        self.resident
            .as_ref()
            .and_then(|p| p.height(q[0], q[1]))
            .or_else(|| self.far.as_ref()?.height(q[0], q[1]))
    }

    /// The package has this tile (perhaps still to come, when streamed).
    pub fn has_tile(&self, key: &TileKey) -> bool {
        self.tile_keys.contains(key)
    }

    /// The package has a tile at `p` (home metres).
    pub fn has_tile_at(&self, p: [f64; 2]) -> bool {
        let q = self.frame.invert(p);
        self.tile_keys
            .contains(&TileKey::containing(q, self.tile_size_m))
    }

    /// `p` (home metres) lies in this package's region.
    pub fn region_contains(&self, p: [f64; 2]) -> bool {
        self.region.as_ref().is_some_and(|r| r.contains(p))
    }

    /// Box of the package's tiles in home metres (min, max of x, z).
    pub fn tile_bounds(&self) -> ([f64; 2], [f64; 2]) {
        (self.tiles_min, self.tiles_max)
    }

    /// Distance from `p` (home metres) to the package's area.
    pub fn distance(&self, p: [f64; 2]) -> f64 {
        match &self.region {
            Some(r) => r.box_distance(p),
            None => {
                let dx = (self.tiles_min[0] - p[0])
                    .max(p[0] - self.tiles_max[0])
                    .max(0.0);
                let dz = (self.tiles_min[1] - p[1])
                    .max(p[1] - self.tiles_max[1])
                    .max(0.0);
                dx.hypot(dz)
            }
        }
    }
}

/// A change of which neighbours have their tiles loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Residency {
    /// Load the tiles of member `i`.
    Load(usize),
    /// Drop the tiles of member `i`.
    Unload(usize),
}

/// The sidewalks of a world set in home metres ([`WorldSet::pavement`]).
#[derive(Debug, Clone, Default)]
pub struct WorldPavement {
    members: Vec<(Frame, crate::package::PavementIndex)>,
}

impl WorldPavement {
    /// One package's sidewalks, in its own metres (tests, single packages).
    pub fn from_index(ix: crate::package::PavementIndex) -> Self {
        Self {
            members: vec![(Frame::IDENTITY, ix)],
        }
    }

    /// Height of the sidewalk surface at `p` (home metres), if there is one.
    pub fn height(&self, p: [f64; 2]) -> Option<f64> {
        self.members.iter().find_map(|(f, ix)| {
            let q = f.invert(p);
            ix.height(q[0], q[1])
        })
    }
}

/// The home package and its neighbours (see the module docs).
#[derive(Debug, Clone)]
pub struct WorldSet {
    members: Vec<Member>,
    graph: Option<Arc<RoadGraph>>,
    /// The projection of the set's metres: the home package's, or after a
    /// rebase at a zone seam the member's whose metres the set is in now
    /// (spec 4.7.5 W1, [`WorldSet::rebase`]).
    projection: Projection,
    /// The member whose metres the set is in ([`WorldSet::frame_member`]).
    frame_member: usize,
    /// Counts changes of residency (renderers re-mesh seam tiles on it).
    generation: u64,
    /// Counts tiles streamed in or dropped ([`WorldSet::update_tiles`]).
    tiles_version: u64,
}

/// A member in the metres of `home`; its frame was checked before
/// ([`Frame::between_projections`]).
fn member(id: &str, pkg: &Arc<WorldPackage>, home: &Projection, links: usize) -> Member {
    let frame = Frame::between_projections(&pkg.projection(), home).unwrap_or(Frame::IDENTITY);
    member_in(id, pkg, home, links, frame)
}

/// A member mapped into home metres by `frame`.
fn member_in(
    id: &str,
    pkg: &Arc<WorldPackage>,
    home: &Projection,
    links: usize,
    frame: Frame,
) -> Member {
    let size = f64::from(pkg.tile_size_m);
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    for k in pkg.tiles.keys() {
        for corner in [
            k.origin(size),
            [k.origin(size)[0] + size, k.origin(size)[1] + size],
        ] {
            let c = frame.apply(corner);
            lo = [lo[0].min(c[0]), lo[1].min(c[1])];
            hi = [hi[0].max(c[0]), hi[1].max(c[1])];
        }
    }
    Member {
        id: id.into(),
        name: pkg.name.clone(),
        origin: pkg.origin,
        projection: pkg.projection(),
        frame,
        links,
        crossings: Vec::new(),
        region: pkg.region.as_ref().map(|r| MetricRegion::new(r, home)),
        geo_region: pkg.region.clone(),
        tile_size_m: size,
        tile_keys: pkg.tiles.keys().copied().collect(),
        tiles_min: lo,
        tiles_max: hi,
        resident: Some(pkg.clone()),
        far: None,
    }
}

/// `g` with its vertices and points mapped by `frame` (a neighbour's
/// roads in home metres; the profiles stay: lengths are kept).
pub(crate) fn map_graph(g: &RoadGraph, frame: &Frame) -> RoadGraph {
    let mut out = g.clone();
    for v in &mut out.vertices {
        *v = frame.apply(*v);
    }
    for e in &mut out.edges {
        for p in &mut e.points {
            *p = frame.apply(*p);
        }
    }
    out
}

/// Box of `keys` (tiles of `size` m) in home metres through `frame`.
fn keys_box(keys: &BTreeSet<TileKey>, size: f64, frame: &Frame) -> ([f64; 2], [f64; 2]) {
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    for k in keys {
        let o = k.origin(size);
        for corner in [o, [o[0] + size, o[1] + size]] {
            let c = frame.apply(corner);
            lo = [lo[0].min(c[0]), lo[1].min(c[1])];
            hi = [hi[0].max(c[0]), hi[1].max(c[1])];
        }
    }
    (lo, hi)
}

impl WorldSet {
    /// A set of one package (the ride starts in it).
    pub fn new(id: &str, home: Arc<WorldPackage>) -> Self {
        let graph = home.graph.clone();
        Self {
            members: vec![member(id, &home, &home.projection(), 0)],
            graph,
            projection: home.projection(),
            frame_member: 0,
            generation: 0,
            tiles_version: 0,
        }
    }

    /// Streaming (spec §4.5, §14 Phase 10 B2): member `i` gets the same
    /// package with other tiles loaded (some came, some were dropped).
    /// Unlike a change of residency this keeps the [`generation`]
    /// (the tiles already meshed stay); [`tiles_version`] counts it, for
    /// what is built from all tiles (the far terrain). The member's tile
    /// keys and box grow by the new tiles; dropped ones stay known.
    ///
    /// The road graph of a set that is this package's alone follows it: a
    /// grid world's grows and drops blocks as the rider goes on. Until
    /// 2026-12-23 the set kept the ride's first one for the whole ride (8 MB
    /// in the Black Forest, spec 10G *Where a phone's memory goes*) and the
    /// map drew its roads: none beyond the first blocks.
    ///
    /// [`generation`]: Self::generation
    /// [`tiles_version`]: Self::tiles_version
    pub fn update_tiles(&mut self, i: usize, pkg: Arc<WorldPackage>) {
        let home = self.projection;
        let Some(m) = self.members.get_mut(i) else {
            return;
        };
        let fresh = member_in(&m.id, &pkg, &home, m.links, m.frame);
        m.tile_keys.extend(fresh.tile_keys);
        m.tiles_min = [
            m.tiles_min[0].min(fresh.tiles_min[0]),
            m.tiles_min[1].min(fresh.tiles_min[1]),
        ];
        m.tiles_max = [
            m.tiles_max[0].max(fresh.tiles_max[0]),
            m.tiles_max[1].max(fresh.tiles_max[1]),
        ];
        let was = m.resident.replace(pkg);
        let own = |p: Option<&Arc<WorldPackage>>| p.and_then(|p| p.graph.clone());
        let (old, new) = (own(was.as_ref()), own(self.members[i].resident.as_ref()));
        if let (Some(set), Some(old), Some(new)) = (&self.graph, old, new)
            && Arc::ptr_eq(set, &old)
        {
            self.graph = Some(new);
        }
        self.tiles_version += 1;
    }

    /// A streamed member (spec 4.7.4 S-1): every tile its package has
    /// (from the manifest's chunks), so the box, the ground's owner and
    /// god mode's area are the whole package's before its tiles arrive.
    pub fn set_tile_keys(&mut self, i: usize, keys: impl IntoIterator<Item = TileKey>) {
        let Some(m) = self.members.get_mut(i) else {
            return;
        };
        m.tile_keys.extend(keys);
        if !m.tile_keys.is_empty() {
            let (lo, hi) = keys_box(&m.tile_keys, m.tile_size_m, &m.frame);
            m.tiles_min = lo;
            m.tiles_max = hi;
        }
        self.generation += 1;
    }

    /// The coarse far level of member `i` (spec 4.7.4 S-1; `None`: drawn
    /// from the resident tiles again). A change of the world set: the far
    /// terrain is built again.
    pub fn set_far(&mut self, i: usize, far: Option<Arc<WorldPackage>>) {
        if let Some(m) = self.members.get_mut(i) {
            m.far = far;
            self.generation += 1;
        }
    }

    /// Whether every member that has tiles has a coarse far level: the far
    /// terrain need not be built again when tiles stream in or out.
    pub fn far_complete(&self) -> bool {
        self.members.iter().all(|m| m.far.is_some())
    }

    /// The streamed tiles of member `i` (spec 4.7.4 S-1, neighbours too):
    /// `Some` – the package with the tiles loaded now, as
    /// [`WorldSet::update_tiles`] (a neighbour that had none becomes
    /// resident: a change of residency); `None` – its tiles dropped (the
    /// rider moved away from it). The home package always stays.
    pub fn set_streamed(&mut self, i: usize, pkg: Option<Arc<WorldPackage>>) {
        let Some(m) = self.members.get(i) else {
            return;
        };
        let was = m.is_resident();
        match pkg {
            Some(p) => {
                self.update_tiles(i, p);
                if !was {
                    self.generation += 1;
                }
            }
            None if i > 0 && was => {
                self.members[i].resident = None;
                self.generation += 1;
                self.tiles_version += 1;
            }
            None => {}
        }
    }

    /// Counts [`update_tiles`](Self::update_tiles) calls.
    pub fn tiles_version(&self) -> u64 {
        self.tiles_version
    }

    /// Adds a neighbouring package: its roads are linked to the joined
    /// graph where they cross the border. Refused (nothing changes) when
    /// it has no region or no graph, covers the same area as a member
    /// (another build of the same region) or no road crosses to it.
    /// Returns the number of linked roads.
    pub fn add_neighbour(&mut self, id: &str, pkg: Arc<WorldPackage>) -> Result<usize, String> {
        if self.members.iter().any(|m| m.id == id) {
            return Err(format!("{id} is already part of the world"));
        }
        let Some(region) = &pkg.region else {
            return Err(format!(
                "{id}: no region section (REGN); rebuild it with a current world-builder"
            ));
        };
        let Some(nb_graph) = &pkg.graph else {
            return Err(format!("{id}: no road graph"));
        };
        let Some(joined) = &self.graph else {
            return Err("the home package has no road graph".into());
        };
        let home_proj = self.projection;
        Frame::between_projections(&pkg.projection(), &home_proj)
            .map_err(|e| format!("{id}: {e}"))?;
        let centre = region.centre();
        let centre = home_proj.project(centre.0, centre.1);
        for m in &self.members {
            let own = m.region.as_ref().map(|r| {
                home_proj.unproject([(r.min[0] + r.max[0]) / 2.0, (r.min[1] + r.max[1]) / 2.0])
            });
            if m.region_contains(centre) || own.is_some_and(|c| region.contains(c)) {
                return Err(format!("{id} covers the same area as {}", m.id));
            }
        }
        let a = Placed {
            graph: joined,
            projection: home_proj,
        };
        let b = Placed {
            graph: nb_graph,
            projection: pkg.projection(),
        };
        let links = match_border(a, b);
        if links.is_empty() {
            return Err(format!("{id}: no road crosses the border to it"));
        }
        let crossings: Vec<[f64; 2]> = links
            .iter()
            .map(|l| joined.vertices[l.here.0 as usize])
            .collect();
        // Two UTM zones (spec 4.7.4 S-3a): the frame with its rotation is
        // fitted at the middle of the crossings, and the neighbour's roads
        // join through it – the same map as its tiles, so roads and ground
        // agree; the linked ends meet exactly (`join_graphs`).
        let frame = match (pkg.projection(), home_proj) {
            (Projection::Utm(x), Projection::Utm(y)) if x.zone != y.zone => {
                let n = crossings.len() as f64;
                let mid = crossings
                    .iter()
                    .fold([0.0, 0.0], |a, c| [a[0] + c[0] / n, a[1] + c[1] / n]);
                Frame::between_zones(&pkg.projection(), &home_proj, home_proj.unproject(mid))
            }
            (from, to) => {
                Frame::between_projections(&from, &to).map_err(|e| format!("{id}: {e}"))?
            }
        };
        let graph = if frame.rotation != 0.0 {
            let mapped = map_graph(nb_graph, &frame);
            let b = Placed {
                graph: &mapped,
                projection: home_proj,
            };
            join_graphs(a, b, &links)
        } else {
            join_graphs(a, b, &links)
        };
        self.graph = Some(Arc::new(graph));
        let mut m = member_in(id, &pkg, &home_proj, links.len(), frame);
        m.crossings = crossings;
        self.members.push(m);
        self.generation += 1;
        Ok(links.len())
    }

    pub fn home(&self) -> &Member {
        &self.members[0]
    }

    /// The projection of the set's metres (spec 4.7.5 W1): the home
    /// package's until a rebase puts the set in another member's metres.
    pub fn projection(&self) -> Projection {
        self.projection
    }

    /// The member whose own metres the set's metres are (0, the home
    /// package, until a rebase).
    pub fn frame_member(&self) -> usize {
        self.frame_member
    }

    /// The ride frame's rebase at a zone seam (spec 4.7.5 W1, stage E3):
    /// the whole set – every member's frame, its region and tile box, the
    /// joined graph, the crossings – put into the own metres of member
    /// `to`, by one rigid rotation plus shift. Returns that map (the set's
    /// old metres → its new ones) for everything else that holds positions
    /// (paths, camera, entities); `None` (nothing changes) when the set is
    /// in `to`'s metres already, `to` is not a member, or a member has an
    /// east–west scale (the local rule: no zones, no seams).
    ///
    /// Lengths do not change (the map is rigid), vertex and edge indices
    /// neither; the member `to` gets the identity frame (to rounding), so
    /// its tiles, roads and far view are in their own zone's metres again.
    pub fn rebase(&mut self, to: usize) -> Option<Frame> {
        if to == self.frame_member || to >= self.members.len() {
            return None;
        }
        if self.members.iter().any(|m| m.frame.scale_x != 1.0) {
            return None;
        }
        let f = self.members[to].frame.inverse();
        let proj = self.members[to].projection;
        for (i, m) in self.members.iter_mut().enumerate() {
            m.frame = if i == to {
                Frame::IDENTITY
            } else {
                m.frame.then(&f)
            };
            m.region = m.geo_region.as_ref().map(|r| MetricRegion::new(r, &proj));
            if !m.tile_keys.is_empty() {
                let (lo, hi) = keys_box(&m.tile_keys, m.tile_size_m, &m.frame);
                m.tiles_min = lo;
                m.tiles_max = hi;
            }
            for c in &mut m.crossings {
                *c = f.apply(*c);
            }
        }
        if let Some(g) = &self.graph {
            self.graph = Some(Arc::new(map_graph(g, &f)));
        }
        self.projection = proj;
        self.frame_member = to;
        self.generation += 1;
        self.tiles_version += 1;
        Some(f)
    }

    pub fn members(&self) -> &[Member] {
        &self.members
    }

    /// Box of all members' tiles in home metres (min, max of x, z): the
    /// area god mode flies over (spec §14 Phase 13B).
    pub fn bounds(&self) -> ([f64; 2], [f64; 2]) {
        self.members.iter().map(Member::tile_bounds).fold(
            ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]),
            |(lo, hi), (a, b)| {
                (
                    [lo[0].min(a[0]), lo[1].min(a[1])],
                    [hi[0].max(b[0]), hi[1].max(b[1])],
                )
            },
        )
    }

    pub fn len(&self) -> usize {
        self.members.len()
    }

    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }

    /// The joined road graph (home metres).
    pub fn graph(&self) -> Option<&RoadGraph> {
        self.graph.as_deref()
    }

    /// The joined road graph, shared (a cache made from it can tell
    /// whether it is still the same graph).
    pub fn graph_arc(&self) -> Option<&Arc<RoadGraph>> {
        self.graph.as_ref()
    }

    /// Name for the network and the session (`Home + Neighbour`).
    pub fn name(&self) -> String {
        self.members
            .iter()
            .map(|m| m.name.as_str())
            .collect::<Vec<_>>()
            .join(" + ")
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// More than one package has its tiles loaded (the renderer clips
    /// tiles only then).
    pub fn has_seams(&self) -> bool {
        self.members.iter().filter(|m| m.is_resident()).count() > 1
    }

    /// Which member draws the ground at `p` (home metres): the first
    /// resident one with a tile there whose region contains it, else the
    /// first resident one with a tile there.
    ///
    /// The region test (a point in the region's polygon, thousands of
    /// points for a grid zone) runs only when two or more members have a
    /// tile there: with one, it owns the ground either way (the photo
    /// planner asks this ~10⁵ times; spec 14 Phase 10, 10G *Draws by kind*).
    pub fn owner(&self, p: [f64; 2]) -> Option<usize> {
        let mut with_tile = self
            .members
            .iter()
            .enumerate()
            .filter(|(_, m)| m.is_resident() && m.has_tile_at(p));
        let first = with_tile.next()?;
        let Some(second) = with_tile.next() else {
            return Some(first.0);
        };
        [first, second]
            .into_iter()
            .chain(with_tile)
            .find(|(_, m)| m.region_contains(p))
            .unwrap_or(first)
            .0
            .into()
    }

    /// Height of the rendered terrain surface at `p` (home metres), from
    /// the package that owns the ground there.
    pub fn surface_height(&self, p: [f64; 2]) -> Option<f64> {
        let at = |i: usize| {
            let m = &self.members[i];
            let q = m.frame.invert(p);
            m.resident.as_ref()?.surface_height(q[0], q[1])
        };
        self.owner(p)
            .and_then(at)
            .or_else(|| (0..self.members.len()).find_map(at))
    }

    /// The sidewalks of the resident packages (spec §14 Phase 8 T5), for
    /// [`WorldPavement::height`]; rebuilt when tiles stream in or out.
    pub fn pavement(&self) -> WorldPavement {
        WorldPavement {
            members: self
                .members
                .iter()
                .filter_map(|m| {
                    let pkg = m.resident.as_ref()?;
                    let ix = crate::package::PavementIndex::new(pkg);
                    (!ix.is_empty()).then_some((m.frame, ix))
                })
                .collect(),
        }
    }

    /// Whether member `i` draws the ground at `q` (in *its own* metres).
    pub fn draws(&self, i: usize, q: [f64; 2]) -> bool {
        !self.has_seams() || self.owner(self.members[i].frame.apply(q)) == Some(i)
    }

    /// Which neighbours to load or drop for a rider at `p` (home metres):
    /// those within [`LOAD_DISTANCE_M`] (resident ones until
    /// [`UNLOAD_DISTANCE_M`]), at most [`MAX_RESIDENT_NEIGHBOURS`], nearest
    /// first. `loading` are the loads already under way.
    pub fn plan_residency(&self, p: [f64; 2], loading: &BTreeSet<usize>) -> Vec<Residency> {
        self.plan_residency_reach(p, 0.0, loading)
    }

    /// [`Self::plan_residency`] with both distances grown by `extra_m`: god
    /// mode's look-ahead (spec §14 Phase 13D: neighbours load within 3 km
    /// plus 10 s of flight).
    pub fn plan_residency_reach(
        &self,
        p: [f64; 2],
        extra_m: f64,
        loading: &BTreeSet<usize>,
    ) -> Vec<Residency> {
        let extra = extra_m.max(0.0);
        let mut near: Vec<(f64, usize)> = self
            .members
            .iter()
            .enumerate()
            .skip(1)
            .filter_map(|(i, m)| {
                let d = m.distance(p);
                let keep = m.is_resident() || loading.contains(&i);
                (d < LOAD_DISTANCE_M + extra || (keep && d < UNLOAD_DISTANCE_M + extra))
                    .then_some((d, i))
            })
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        let wanted: BTreeSet<usize> = near
            .iter()
            .take(MAX_RESIDENT_NEIGHBOURS)
            .map(|&(_, i)| i)
            .collect();
        let mut out = Vec::new();
        for (i, m) in self.members.iter().enumerate().skip(1) {
            let have = m.is_resident() || loading.contains(&i);
            match (have, wanted.contains(&i)) {
                (false, true) => out.push(Residency::Load(i)),
                (true, false) if m.is_resident() => out.push(Residency::Unload(i)),
                _ => {}
            }
        }
        out
    }

    /// Sets the loaded tiles of neighbour `i` (`None` drops them). The
    /// package must be the same one (same tiles); the home package always
    /// stays loaded.
    pub fn set_resident(&mut self, i: usize, pkg: Option<Arc<WorldPackage>>) {
        if i == 0 || i >= self.members.len() {
            return;
        }
        let m = &mut self.members[i];
        if let Some(p) = &pkg
            && p.tiles.keys().copied().collect::<BTreeSet<_>>() != m.tile_keys
        {
            return;
        }
        if m.resident.is_some() != pkg.is_some() {
            self.generation += 1;
        }
        m.resident = pkg;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::graph::{EdgeId, VertexId};
    use crate::network::RoadNetwork;
    use crate::network::tests::graph;
    use crate::package::Tile;
    use crate::path::{RidePath, TurnReason};

    const HOME: (f64, f64) = (47.1, 9.5);
    /// The regions reach this far north and south (m), inside the tiles.
    const HALF_Z: f64 = 800.0;

    /// Terrain at height `h` on tiles x0..=x1, z0..=z1, 3 samples.
    fn tiles(x0: i32, x1: i32, z0: i32, z1: i32, h: f32) -> BTreeMap<TileKey, Tile> {
        let mut t = BTreeMap::new();
        for x in x0..=x1 {
            for z in z0..=z1 {
                let key = TileKey { x, z };
                t.insert(
                    key,
                    Tile {
                        key,
                        heights: vec![h; 9],
                        roads: vec![],
                    },
                );
            }
        }
        t
    }

    fn pkg(
        name: &str,
        origin: (f64, f64),
        region: PackageRegion,
        graph: RoadGraph,
        tiles: BTreeMap<TileKey, Tile>,
    ) -> Arc<WorldPackage> {
        Arc::new(WorldPackage {
            name: name.into(),
            origin,
            tile_size_m: 1000.0,
            samples: 3,
            tiles,
            graph: Some(graph.into()),
            landuse: None,
            buildings: None,
            bridges: None,
            routes: vec![],
            region: Some(region),
            time_zone: None,
            look: Default::default(),
            obstacles: None,
            places: None,
            junctions: None,
            traffic: None,
            aero: None,
            projection: None,
        })
    }

    /// West package (home): a road along z = 0 from x = −1500 to the
    /// border at lon 9.5 (x = 0) with a side road; terrain at 100 m on
    /// tiles x −2..=0 (one margin tile beyond the border). East package:
    /// the road from the border on to x = +1500, its own origin
    /// `east_origin`, terrain at 200 m on tiles reaching 1 km back west.
    fn west_east(east_origin: (f64, f64)) -> (Arc<WorldPackage>, Arc<WorldPackage>) {
        west_east_in(
            Projection::local(HOME.0, HOME.1),
            Projection::local(east_origin.0, east_origin.1),
        )
    }

    /// [`west_east`] with the two packages in projections `home` and
    /// `east` (the border at `home`'s origin longitude).
    fn west_east_in(home: Projection, east: Projection) -> (Arc<WorldPackage>, Arc<WorldPackage>) {
        let home_origin = home.origin();
        let (n, s) = (
            home.unproject([0.0, -HALF_Z]).0,
            home.unproject([0.0, HALF_Z]).0,
        );
        let (w, e) = (
            home.unproject([-3000.0, 0.0]).1,
            home.unproject([3000.0, 0.0]).1,
        );
        let mut a = graph(
            &[[-1500.0, 0.0], [-700.0, 0.0], [0.0, 0.0], [-700.0, 500.0]],
            &[(0, 1), (1, 2), (1, 3)],
        );
        for (i, e) in a.edges.iter_mut().enumerate() {
            e.osm_way = 77 + i as i64;
            e.id = EdgeId(100 + i as u64);
        }
        a.edges[1].osm_way = 77;
        a.edges[1].boundary = true;
        a.boundary_vertices.insert(VertexId(2));
        let to_east = |x: f64, z: f64| {
            let (lat, lon) = home.unproject([x, z]);
            east.project(lat, lon)
        };
        let mut b = graph(
            &[to_east(0.0, 0.0), to_east(800.0, 0.0), to_east(1500.0, 0.0)],
            &[(0, 1), (1, 2)],
        );
        for (i, e) in b.edges.iter_mut().enumerate() {
            e.osm_way = 77;
            e.id = EdgeId(200 + i as u64);
        }
        b.edges[0].boundary = true;
        b.boundary_vertices.insert(VertexId(0));
        // Its east end is its own border (to a third package).
        b.edges[1].boundary = true;
        b.boundary_vertices.insert(VertexId(2));
        // East tiles in its own metres: from 1 km west of the border.
        let size = 1000.0;
        let x0 = (to_east(-1000.0, 0.0)[0] / size).floor() as i32;
        let x1 = (to_east(2000.0, 0.0)[0] / size).floor() as i32;
        let z0 = (to_east(0.0, -1000.0)[1] / size).floor() as i32;
        let z1 = (to_east(0.0, 999.0)[1] / size).floor() as i32;
        let place = |p: Arc<WorldPackage>, proj: Projection| {
            let mut p = Arc::unwrap_or_clone(p);
            p.set_projection(proj);
            Arc::new(p)
        };
        let west = pkg(
            "West",
            home_origin,
            PackageRegion::bbox(s, w, n, home_origin.1),
            a,
            tiles(-2, 0, -1, 0, 100.0),
        );
        let east_pkg = pkg(
            "East",
            east.origin(),
            PackageRegion::bbox(s, home_origin.1, n, e),
            b,
            tiles(x0, x1, z0, z1, 200.0),
        );
        (place(west, home), place(east_pkg, east))
    }

    #[test]
    fn frames_map_exactly_between_projections() {
        let from = (47.3, 9.62);
        let to = (47.1, 9.5);
        let f = Frame::between(from, to);
        let (pf, pt) = (
            Projection::local(from.0, from.1),
            Projection::local(to.0, to.1),
        );
        for p in [[0.0, 0.0], [12_345.0, -6_789.0], [-20_000.0, 15_000.0]] {
            let (lat, lon) = pf.unproject(p);
            let exact = pt.project(lat, lon);
            let q = f.apply(p);
            assert!((q[0] - exact[0]).abs() < 1e-6 && (q[1] - exact[1]).abs() < 1e-6);
            let back = f.invert(q);
            assert!((back[0] - p[0]).abs() < 1e-6 && (back[1] - p[1]).abs() < 1e-6);
        }
        assert!(Frame::between(to, to).is_identity());
        // Same latitude: a pure shift.
        assert_eq!(Frame::between((47.1, 9.6), to).scale_x, 1.0);
    }

    #[test]
    fn utm_neighbours_of_one_zone_join_by_a_shift_and_mixed_sets_are_refused() {
        // Spec 4.7.3 KP: two UTM 32N packages with false origins 3 km apart.
        let home = Projection::utm_around(HOME.0, HOME.1);
        let Projection::Utm(h) = home else {
            unreachable!()
        };
        let east = Projection::Utm(crate::geo::UtmFrame {
            easting0: h.easting0 + 3000.0,
            northing0: h.northing0 - 1000.0,
            ..h
        });
        let f = Frame::between_projections(&east, &home).unwrap();
        assert_eq!(f.scale_x, 1.0);
        assert_eq!(f.offset, [3000.0, 1000.0]);
        let (west_pkg, east_pkg) = west_east_in(home, east);
        let mut set = WorldSet::new("test/west", west_pkg.clone());
        assert_eq!(set.add_neighbour("test/east", east_pkg), Ok(1));
        assert_eq!(set.members()[1].frame, f);
        let g = set.graph().unwrap();
        assert_eq!(g.vertices.len(), 4 + 2, "the border vertex is shared");
        let far = g.boundary_vertices.iter().next().unwrap();
        let p = g.vertices[far.0 as usize];
        assert!((p[0] - 1500.0).abs() < 1e-6 && p[1].abs() < 1e-6, "{p:?}");
        // The local rule beside UTM: refused, nothing changes.
        let (_, local_east) = west_east(HOME);
        let mut set = WorldSet::new("test/west", west_pkg.clone());
        let err = set.add_neighbour("test/east", local_east).unwrap_err();
        assert!(err.contains("different projections"), "{err}");
        assert_eq!(set.len(), 1);
        // Another zone: a frame with a rotation (spec 4.7.4 S-3a).
        let other = Projection::Utm(crate::geo::UtmFrame {
            zone: crate::geo::UtmZone::new(33, false).unwrap(),
            ..h
        });
        let f = Frame::between_projections(&other, &home).unwrap();
        assert!(f.rotation.abs() > 0.01, "{f:?}");
    }

    /// Two UTM zones (spec 4.7.4 S-3a): a made-up road crossing a zone
    /// border, built in each zone, joins through a frame with the
    /// convergences' rotation; the joined road is continuous within 5 cm
    /// where it is mapped and a ride crosses without a U-turn – across the
    /// 31N / 32N border at 6 E and the 32N / 33N border at 12 E.
    #[test]
    fn two_zones_join_by_a_rotated_frame_and_the_ride_crosses() {
        use crate::geo::{UtmFrame, UtmZone};
        for (west_zone, lon) in [(31u8, 6.0), (32, 12.0)] {
            let wz = UtmZone::new(west_zone, false).unwrap();
            let ez = UtmZone::new(west_zone + 1, false).unwrap();
            let home = Projection::Utm(UtmFrame::around_in(wz, 47.5, lon));
            let east = Projection::Utm(UtmFrame::around_in(ez, 47.5, lon));
            let (west_pkg, east_pkg) = west_east_in(home, east);
            let mut set = WorldSet::new("test/west", west_pkg);
            assert_eq!(set.add_neighbour("test/east", east_pkg.clone()), Ok(1));
            let f = set.members()[1].frame;
            // 2 x 2.21 degrees at 47.5 N, the east zone's grid turned
            // against the west zone's.
            let deg = f.rotation.to_degrees();
            assert!((deg.abs() - 4.42).abs() < 0.05, "{deg}");
            // Every point of the east package lands within 5 cm of where
            // its latitude / longitude is in home metres.
            let g = set.graph().unwrap().clone();
            assert_eq!(g.vertices.len(), 4 + 2, "the border vertex is shared");
            for v in &east_pkg.graph.as_ref().unwrap().vertices {
                let (lat, lon) = east.unproject(*v);
                let exact = home.project(lat, lon);
                let q = f.apply(*v);
                let err = (q[0] - exact[0]).hypot(q[1] - exact[1]);
                assert!(err < 0.05, "{err} m at {v:?}");
                let back = f.invert(q);
                assert!((back[0] - v[0]).abs() < 1e-6 && (back[1] - v[1]).abs() < 1e-6);
            }
            // The joined road is continuous at the border (the linked ends
            // meet exactly) and ridden across without a U-turn.
            for e in &g.edges {
                assert_eq!(e.points[0], g.vertices[e.from.0 as usize]);
                assert_eq!(*e.points.last().unwrap(), g.vertices[e.to.0 as usize]);
            }
            let net = Arc::new(RoadNetwork::new(g));
            let mut p = RidePath::start(net, 0, 100.0, true, 0.0, 0);
            p.extend(0.0, &mut |j| j.default);
            p.extend(800.0, &mut |j| j.default);
            p.extend(1500.0, &mut |j| j.default);
            let (at, reason) = p.turnaround_ahead(0.0).unwrap();
            assert_eq!(reason, TurnReason::Boundary);
            assert!(at > 2500.0, "turns at the east end, not the border: {at}");
            // The tiles of the east zone map with the same frame.
            assert!(set.members()[1].tile_bounds().1[0] > 1000.0);
        }
    }

    /// How far the frame between two zones drifts from the exact
    /// projection along the border (spec 4.7.4 S-3a: the numbers in the
    /// spec): fitted at 47.5 N, 6 E.
    #[test]
    fn the_frame_between_zones_drifts_slowly_along_the_border() {
        use crate::geo::{UtmFrame, UtmZone};
        let a = Projection::Utm(UtmFrame::around_in(
            UtmZone::new(32, false).unwrap(),
            47.5,
            6.0,
        ));
        let b = Projection::Utm(UtmFrame::around_in(
            UtmZone::new(31, false).unwrap(),
            47.5,
            6.0,
        ));
        let f = Frame::between_zones(&a, &b, (47.5, 6.0));
        let err_at = |north_m: f64, east_m: f64| {
            let lat = 47.5 + north_m / 111_200.0;
            let lon = 6.0 + east_m / (111_200.0 * 47.5f64.to_radians().cos());
            let p = a.project(lat, lon);
            let exact = b.project(lat, lon);
            let q = f.apply(p);
            (q[0] - exact[0]).hypot(q[1] - exact[1])
        };
        assert!(err_at(0.0, 0.0) < 1e-6);
        // Within the 2 km band at the crossing: millimetres to centimetres.
        assert!(err_at(0.0, 2000.0) < 0.05, "{}", err_at(0.0, 2000.0));
        assert!(err_at(1000.0, 0.0) < 0.05, "{}", err_at(1000.0, 0.0));
        // Along the border it grows with the square of the distance.
        let (e8, e16) = (err_at(8000.0, 0.0), err_at(16_000.0, 0.0));
        eprintln!(
            "frame drift along the border: 8 km {e8:.3} m, 16 km {e16:.3} m, 2 km east {:.4} m",
            err_at(0.0, 2000.0)
        );
        assert!(e8 < 0.6 && e16 < 2.4 && e16 > 2.5 * e8, "{e8} {e16}");
        // The inverse frame maps back.
        let inv = f.inverse();
        let p = [1234.5, -678.9];
        let q = inv.apply(f.apply(p));
        assert!((q[0] - p[0]).abs() < 1e-9 && (q[1] - p[1]).abs() < 1e-9);
    }

    #[test]
    fn a_neighbour_joins_the_graph_and_the_ride_crosses() {
        for east_origin in [HOME, (47.12, 9.53)] {
            let (west, east) = west_east(east_origin);
            let mut set = WorldSet::new("test/west", west.clone());
            assert_eq!(set.add_neighbour("test/east", east.clone()), Ok(1));
            assert_eq!(set.members()[1].crossings, vec![[0.0, 0.0]]);
            assert_eq!(set.name(), "West + East");
            assert_eq!(set.len(), 2);
            let g = set.graph().unwrap().clone();
            assert_eq!(g.vertices.len(), 4 + 2, "the border vertex is shared");
            // The east end of the road is in home metres at x = 1500.
            let far = g.boundary_vertices.iter().next().unwrap();
            assert!((g.vertices[far.0 as usize][0] - 1500.0).abs() < 1e-3);
            let net = Arc::new(RoadNetwork::new(g));
            let mut p = RidePath::start(net, 0, 100.0, true, 0.0, 0);
            p.extend(0.0, &mut |j| j.default);
            p.extend(800.0, &mut |j| j.default);
            p.extend(1500.0, &mut |j| j.default);
            let (at, reason) = p.turnaround_ahead(0.0).unwrap();
            assert_eq!(reason, TurnReason::Boundary);
            assert!(at > 2500.0, "turns at the east end, not the border: {at}");
            // Adding it twice or adding the home package again is refused.
            assert!(set.add_neighbour("test/east", east.clone()).is_err());
            assert!(set.add_neighbour("test/west-copy", west.clone()).is_err());
        }
    }

    #[test]
    fn neighbours_without_a_crossing_road_or_region_are_refused() {
        let (west, east) = west_east(HOME);
        let mut set = WorldSet::new("w", west);
        let mut no_road = (*east).clone();
        for e in &mut Arc::make_mut(no_road.graph.as_mut().unwrap()).edges {
            e.osm_way = 999;
            e.id = EdgeId(999_000 + e.id.0);
        }
        assert!(set.add_neighbour("e1", Arc::new(no_road)).is_err());
        let mut no_region = (*east).clone();
        no_region.region = None;
        assert!(set.add_neighbour("e2", Arc::new(no_region)).is_err());
        assert_eq!(set.len(), 1);
        assert_eq!(set.generation(), 0);
    }

    /// Streaming (spec §14 Phase 10 B2): tiles come and go in the home
    /// package without a new generation; the known tiles and the box only
    /// grow.
    #[test]
    fn streamed_tiles_update_the_home_package() {
        let (west, _) = west_east(HOME);
        let mut few = (*west).clone();
        few.tiles = tiles(-1, -1, -1, -1, 100.0);
        let mut set = WorldSet::new("w", Arc::new(few.clone()));
        assert!(!set.home().has_tile_at([-1500.0, -500.0]));
        let mut more = few.clone();
        more.tiles = tiles(-2, -1, -1, -1, 100.0);
        set.update_tiles(0, Arc::new(more));
        assert_eq!(set.generation(), 0);
        assert_eq!(set.tiles_version(), 1);
        assert!(set.home().has_tile_at([-1500.0, -500.0]));
        assert_eq!(set.surface_height([-1500.0, -500.0]), Some(100.0));
        // Dropped again: the heights are gone, the tile stays known.
        set.update_tiles(0, Arc::new(few));
        assert_eq!(set.surface_height([-1500.0, -500.0]), None);
        assert!(set.home().has_tile_at([-1500.0, -500.0]));
        assert_eq!(set.bounds().0[0], -2000.0);
        assert_eq!(set.tiles_version(), 2);
        // An unknown member is ignored.
        set.update_tiles(5, west);
        assert_eq!(set.tiles_version(), 2);
    }

    /// A grid ride's road graph grows with its blocks (2026-12-23): the
    /// set's is the package's then, not the first one kept beside it. With
    /// a neighbour's roads joined to it, it stays.
    #[test]
    fn the_set_s_graph_follows_its_only_package_s() {
        let (west, east) = west_east(HOME);
        let grown = |p: &Arc<WorldPackage>| {
            let mut q = (**p).clone();
            let mut g = (**q.graph.as_ref().unwrap()).clone();
            g.vertices.push([-700.0, 900.0]);
            q.graph = Some(Arc::new(g));
            Arc::new(q)
        };
        let mut set = WorldSet::new("west", west.clone());
        let next = grown(&west);
        set.update_tiles(0, next.clone());
        assert!(Arc::ptr_eq(
            set.graph_arc().unwrap(),
            next.graph.as_ref().unwrap()
        ));
        let mut set = WorldSet::new("west", west.clone());
        set.add_neighbour("east", east).expect("linked");
        let joined = set.graph_arc().unwrap().clone();
        set.update_tiles(0, next);
        assert!(Arc::ptr_eq(set.graph_arc().unwrap(), &joined));
    }

    #[test]
    fn each_point_of_the_seam_is_drawn_by_one_package() {
        for east_origin in [HOME, (47.12, 9.53)] {
            let (west, east) = west_east(east_origin);
            let mut set = WorldSet::new("w", west);
            set.add_neighbour("e", east).unwrap();
            assert!(set.has_seams());
            // West of the border: home; east of it: the neighbour, also on
            // home's margin tile x 0..1000.
            assert_eq!(set.owner([-10.0, -100.0]), Some(0));
            assert_eq!(set.owner([10.0, -100.0]), Some(1));
            assert_eq!(set.owner([900.0, -100.0]), Some(1));
            // Heights come from the owner: 100 m west, 200 m east.
            assert_eq!(set.surface_height([-500.0, -500.0]), Some(100.0));
            assert_eq!(set.surface_height([500.0, -500.0]), Some(200.0));
            // Outside both regions (beyond the north edge) the first
            // package with a tile there draws.
            assert_eq!(set.owner([-500.0, -900.0]), Some(0));
            assert_eq!(set.owner([500.0, -900.0]), Some(0));
            assert_eq!(set.owner([-2500.0, -1100.0]), None);
            // In its own metres: the neighbour does not draw west of the
            // border, the home package not east of it.
            let e = &set.members()[1];
            assert!(!set.draws(1, e.frame.invert([-10.0, -100.0])));
            assert!(set.draws(1, e.frame.invert([10.0, -100.0])));
            assert!(set.draws(0, [-10.0, -100.0]));
            assert!(!set.draws(0, [10.0, -100.0]));
            // Without the neighbour's tiles home draws its margin again.
            let g = set.generation();
            set.set_resident(1, None);
            assert!(set.generation() > g);
            assert!(!set.has_seams());
            assert_eq!(set.owner([500.0, -100.0]), Some(0));
            assert!(set.draws(0, [10.0, -100.0]));
            assert_eq!(set.surface_height([500.0, -500.0]), Some(100.0));
        }
    }

    #[test]
    fn neighbour_tiles_load_near_the_border_and_unload_far_away() {
        let (west, east) = west_east(HOME);
        let mut set = WorldSet::new("w", west);
        set.add_neighbour("e", east.clone()).unwrap();
        let none = BTreeSet::new();
        // Starts resident (the graph was read from it): far away it goes.
        assert_eq!(
            set.plan_residency([-8000.0, 0.0], &none),
            vec![Residency::Unload(1)]
        );
        set.set_resident(1, None);
        // 4 km from the border: not yet (load at 3 km).
        assert!(set.plan_residency([-4000.0, 0.0], &none).is_empty());
        // God mode's look-ahead (spec §14 Phase 13D): 3 km + 10 s of a
        // 200 m/s flight reach it.
        assert_eq!(
            set.plan_residency_reach([-4000.0, 0.0], 2000.0, &none),
            vec![Residency::Load(1)]
        );
        assert_eq!(
            set.plan_residency([-2500.0, 0.0], &none),
            vec![Residency::Load(1)]
        );
        // A load under way is not asked for again.
        let loading: BTreeSet<usize> = [1].into();
        assert!(set.plan_residency([-2500.0, 0.0], &loading).is_empty());
        set.set_resident(1, Some(east.clone()));
        // Hysteresis: kept at 4 km, dropped beyond 5 km.
        assert!(set.plan_residency([-4000.0, 0.0], &none).is_empty());
        assert_eq!(
            set.plan_residency([-5500.0, 0.0], &none),
            vec![Residency::Unload(1)]
        );
        // Another package's tiles are not accepted as the neighbour's.
        set.set_resident(1, None);
        let mut other = (*east).clone();
        other.tiles.pop_first();
        set.set_resident(1, Some(Arc::new(other)));
        assert!(!set.members()[1].is_resident());
        // The home package always stays.
        set.set_resident(0, None);
        assert!(set.home().is_resident());
    }

    #[test]
    fn the_memory_budget_keeps_the_nearest_neighbours() {
        // Three neighbours north of home, at increasing distance: only
        // MAX_RESIDENT_NEIGHBOURS stay resident.
        let (west, _) = west_east(HOME);
        let mut set = WorldSet::new("w", west);
        let home = Projection::local(HOME.0, HOME.1);
        for (k, gap) in [(1, 0.0), (2, 500.0), (3, 1000.0)] {
            let (w, e) = (
                home.unproject([-3000.0 + 2000.0 * k as f64, 0.0]).1,
                home.unproject([-2000.0 + 2000.0 * k as f64, 0.0]).1,
            );
            let (n, s) = (
                home.unproject([0.0, -HALF_Z - gap - 1000.0]).0,
                home.unproject([0.0, -HALF_Z - gap]).0,
            );
            let m = member(
                &format!("n{k}"),
                &pkg(
                    "N",
                    HOME,
                    PackageRegion::bbox(s, w, n, e),
                    RoadGraph::default(),
                    tiles(0, 0, 0, 0, 1.0),
                ),
                &home,
                1,
            );
            set.members.push(m);
        }
        let plan = set.plan_residency([0.0, 0.0], &BTreeSet::new());
        assert_eq!(plan, vec![Residency::Unload(3)], "{plan:?}");
    }
}
