//! The far view from the global grid's L1 / L2 / L3 pyramid (spec 4.7.4
//! S-3b; L3 and the blended switches: Q12):
//! the land around the rider out to the far plane, drawn from the
//! pyramid's tiles ([`ocw_world::lod`]) whatever of the level-0 tiles is on
//! the device.
//!
//! - **Levels by distance:** an L1 tile (4 km, 100 m grid) is drawn while
//!   its square lies within [`FarView::l1_range_m`] (30 km) of the camera,
//!   an L2 tile (16 km, 400 m grid) beyond; inside 3 km the level-0 tiles
//!   the streamer has loaded. Each pyramid tile is drawn as 4 × 4
//!   sub-meshes: an L1's are its 1 km level-0 squares, an L2's its L1
//!   squares, so a level switch hides or shows whole sub-squares – **no
//!   hole**: an L1 sub-square is hidden only while its level-0 tile is
//!   drawn, an L2 sub-square only while its L1 tile is (where a level-0
//!   tile or an L1 tile has not come yet, the coarser level is drawn); **no
//!   crack**: every sub-mesh has skirts along its border, deeper than the
//!   finer neighbour's surface strays from its edge ([`ocw_world::lod::Level::skirt_m`]).
//! - **The same colours as the far terrain:** the meshes are built by
//!   `far_terrain::far_grid_arrays` from the tile's heights and the ground
//!   of its 4 × 4 points per vertex (class, measured forest, satellite
//!   colour), with the home package's look at the world date.
//! - **Beside the packages' far terrain:** a member on the pyramid's grid
//!   (UTM, the same zone, on the kilometre lines: a grid version, a UTM
//!   package) is drawn by the pyramid alone (`FarView::replaced`); a
//!   member built with the local rule keeps its own far terrain, and the
//!   pyramid leaves out the cells whose centre lies on one of its far
//!   tiles.
//!
//! - **Blended switches (Q12):** the render distance sets each level's
//!   reach ([`crate::lod_blend::LodBlend`]); a square of a level is drawn
//!   while any of it lies within its reach, fading out over the last 15 %
//!   of it where the coarser level is built under it, and fading in over
//!   the finer level's band where that one is built over it – per pixel
//!   and round by distance (`lod_blend.wesl`), with the vertices morphing
//!   to the coarser surface over the same band. So a square is hidden only
//!   where the finer level wholly covers it (nearer than its band) or the
//!   coarser one does (beyond its own reach). `far.blend off` keeps the
//!   hard switches by whole squares of before.
//! - **A coarse square never lies over the ground the rider stands on**
//!   (v-next): a square whose finer far level has not come yet is drawn in
//!   its place – but its 400 m grid passes metres above a road in a cut or
//!   a valley. So its pixels over the loaded level-0 tiles around the eye
//!   are left out ([`crate::lod_blend::GroundMask`]), tile by tile, with a
//!   dithered edge.
//!
//! The app fills [`FarView`] with the tiles around the rider (the loader in
//! `ocw_ui::far_view`); `far.view on|off` compares with today's far
//! terrain.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task, futures::check_ready};
use ocw_world::WorldSet;
use ocw_world::forest::ForestCell;
use ocw_world::geo::{Projection, UtmZone};
use ocw_world::landuse::LandClass;
use ocw_world::lod::{CELLS, Level, LodName, LodTile, N, NO_DATA, SUB};
use ocw_world::package::TileKey;

use crate::camera::FollowCamera;
use crate::far_terrain::{FarGrid, FarMaterial, FarPoint, far_grid_arrays, far_material};
use crate::materials::MaterialLibrary;
use crate::package::{MeshArrays, PackageMaterials, PackageWorld, TileId, TileLook, TileStreamer};

/// The pyramid's tiles the app has loaded around the rider, and the
/// switches of `far.view`.
#[derive(Resource, Debug)]
pub struct FarView {
    tiles: HashMap<LodName, Arc<LodTile>>,
    revision: u64,
    /// `far.view off`: today's far terrain only (comparisons).
    pub off: bool,
    /// Where L1 gives way to L2 (m; `far.l1-range`).
    pub l1_range_m: f64,
}

impl Default for FarView {
    fn default() -> Self {
        Self {
            tiles: HashMap::new(),
            revision: 0,
            off: false,
            l1_range_m: ocw_world::lod::L1_RANGE_M,
        }
    }
}

impl FarView {
    pub fn insert(&mut self, t: LodTile) {
        self.tiles.insert(t.name, Arc::new(t));
        self.revision += 1;
    }

    pub fn remove(&mut self, name: &LodName) -> bool {
        let r = self.tiles.remove(name).is_some();
        self.revision += u64::from(r);
        r
    }

    pub fn clear(&mut self) {
        self.tiles.clear();
        self.revision += 1;
    }

    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    pub fn contains(&self, name: &LodName) -> bool {
        self.tiles.contains_key(name)
    }

    pub fn get(&self, name: &LodName) -> Option<&Arc<LodTile>> {
        self.tiles.get(name)
    }

    pub fn names(&self) -> impl Iterator<Item = &LodName> {
        self.tiles.keys()
    }

    /// The terrain height at `(lat, lon)` from the finest tile here that
    /// has it (bilinear between its vertices; `None`: no tile or no data).
    /// Used where the level-0 tiles are not loaded (`far.goto`).
    pub fn height_at(&self, lat: f64, lon: f64) -> Option<f32> {
        let mut zones: Vec<UtmZone> = self.tiles.keys().map(|n| n.zone).collect();
        zones.sort_by_key(|z| (z.number, z.south));
        zones.dedup();
        for level in Level::ALL {
            for &zone in &zones {
                let (e, n) = zone.forward(lat, lon);
                let name = LodName::containing(level, zone, e, n);
                let Some(t) = self.tiles.get(&name) else {
                    continue;
                };
                let [w, _, _, top] = name.rect_m();
                let sp = level.spacing_m();
                let (u, v) = ((e - w) / sp, (top - n) / sp);
                let last = (N - 1) as f64;
                let (u, v) = (u.clamp(0.0, last), v.clamp(0.0, last));
                let (i, k) = (
                    (u.floor() as usize).min(N - 2),
                    (v.floor() as usize).min(N - 2),
                );
                let (fu, fv) = ((u - i as f64) as f32, (v - k as f64) as f32);
                let h = |a: usize, b: usize| t.height(a, b);
                let y = (h(i, k) * (1.0 - fu) + h(i + 1, k) * fu) * (1.0 - fv)
                    + (h(i, k + 1) * (1.0 - fu) + h(i + 1, k + 1) * fu) * fv;
                if y.is_finite() {
                    return Some(y);
                }
            }
        }
        None
    }

    /// Drawn (on, with tiles).
    pub fn active(&self) -> bool {
        !self.off && !self.tiles.is_empty()
    }

    fn zones(&self) -> HashSet<UtmZone> {
        self.tiles.keys().map(|n| n.zone).collect()
    }

    /// Per member of `set`: whether the pyramid draws its far ground (its
    /// tiles lie on the pyramid's grid), so its own far terrain is not
    /// built.
    pub fn replaced(&self, set: &WorldSet) -> Vec<bool> {
        if !self.active() {
            return vec![false; set.len()];
        }
        let zones = self.zones();
        set.members()
            .iter()
            .map(|m| on_grid_zone(&m.projection).is_some_and(|z| zones.contains(&z)))
            .collect()
    }
}

/// The zone of a projection whose tiles are grid tiles.
fn on_grid_zone(p: &Projection) -> Option<UtmZone> {
    match p {
        Projection::Utm(u) if ocw_world::grid::on_grid(u) => Some(u.zone),
        _ => None,
    }
}

/// Easting / northing of a zone → home metres.
#[derive(Clone, Copy)]
pub struct ToHome {
    home: Option<Projection>,
}

impl ToHome {
    pub fn new(home: Projection) -> Self {
        Self { home: Some(home) }
    }

    /// The zone's own metres: x = easting, z = −northing (the globe maps
    /// them onto the sphere, [`globe_arrays`]).
    pub fn zone_metres() -> Self {
        Self { home: None }
    }

    pub fn apply(&self, zone: UtmZone, e: f64, n: f64) -> [f64; 2] {
        match self.home {
            None => [e, -n],
            Some(Projection::Utm(u)) if u.zone == zone => [e - u.easting0, u.northing0 - n],
            Some(p) => {
                let (lat, lon) = zone.inverse(e, n);
                p.project(lat, lon)
            }
        }
    }
}

/// A pyramid tile on the region picker's globe (spec 4.7.4 R-3, the near
/// 3D view): its 16 sub-meshes with the far terrain's colours, every
/// vertex on the sphere of `radius_km` at its latitude and longitude,
/// `lift_km + height × exaggeration` above it (km, the globe's units),
/// the normals turned into the globe's frame. Sea vertices stay below the
/// sphere's ocean.
pub fn globe_arrays(
    t: &LodTile,
    look: &TileLook,
    radius_km: f64,
    lift_km: f64,
    exaggeration: f64,
) -> MeshArrays {
    let to = ToHome::zone_metres();
    let mut out = MeshArrays::default();
    for sk in 0..4 {
        for sx in 0..4 {
            let mut a = lod_sub_arrays(t, sx, sk, look, &to, &|_| false);
            for (p, nrm) in a.positions.iter_mut().zip(a.normals.iter_mut()) {
                let (lat, lon) = t.name.zone.inverse(f64::from(p[0]), -f64::from(p[2]));
                let (fi, la) = (lat.to_radians(), lon.to_radians());
                // The globe's frame (`ocw_client::globe::geo::unit`):
                // x = cos φ sin λ, y = sin φ, z = cos φ cos λ.
                let up = [fi.cos() * la.sin(), fi.sin(), fi.cos() * la.cos()];
                let east = [la.cos(), 0.0, -la.sin()];
                let north = [-fi.sin() * la.sin(), fi.cos(), -fi.sin() * la.cos()];
                let h = f64::from(p[1]);
                let r = radius_km + lift_km + h * exaggeration / 1000.0;
                let n = [f64::from(nrm[0]), f64::from(nrm[1]), f64::from(nrm[2])];
                // Local x east, y up, z south.
                let g = [0, 1, 2].map(|q| east[q] * n[0] + up[q] * n[1] - north[q] * n[2]);
                *p = up.map(|v| (v * r) as f32);
                *nrm = g.map(|v| v as f32);
            }
            out.append(a);
        }
    }
    out
}

/// The far mesh of sub-square `(sx, sk)` of `t` (10 × 10 cells), in home
/// metres: the far terrain's colours with `look` from the tile's heights
/// and ground, skirts along its border; cells whose centre `drop` names
/// (another package's far terrain lies there) are left out.
pub fn lod_sub_arrays(
    t: &LodTile,
    sx: usize,
    sk: usize,
    look: &TileLook,
    to_home: &ToHome,
    drop: &dyn Fn([f64; 2]) -> bool,
) -> MeshArrays {
    let name = t.name;
    let step = CELLS / 4;
    let (i0, k0) = (sx * step, sk * step);
    let s = name.level.spacing_m();
    let height = |i: usize, k: usize| t.height(i0 + i, k0 + k);
    let position = |i: usize, k: usize| {
        let (e, n) = name.vertex_en(i0 + i, k0 + k);
        to_home.apply(name.zone, e, n)
    };
    let weights = &look.season_weights;
    let seasons = &t.seasons;
    let blend = |v: usize| -> Option<[u8; 3]> {
        if !t.satellite[v] || seasons.is_empty() || weights.is_empty() {
            return None;
        }
        let mut acc = [0.0f32; 3];
        for &(i, w) in weights {
            let c = seasons.get(i)?[v];
            for q in 0..3 {
                acc[q] += w * f32::from(c[q]);
            }
        }
        Some(acc.map(|x| x.round().clamp(0.0, 255.0) as u8))
    };
    let point = |i: usize, k: usize, a: usize, b: usize| -> Option<FarPoint> {
        let (vi, vk) = (i0 + i, k0 + k);
        let (c, r) = (SUB * vi + a, SUB * vk + b);
        let g = t.ground(c, r);
        let class = if g.class == NO_DATA {
            // A vertex without land use at all: the plain grass.
            let none = (0..SUB).all(|bb| {
                (0..SUB).all(|aa| t.ground(SUB * vi + aa, SUB * vk + bb).class == NO_DATA)
            });
            if none {
                return None;
            }
            LandClass::Default
        } else {
            LandClass::from_code(g.class).unwrap_or_default()
        };
        let forest = (g.density != NO_DATA).then(|| ForestCell {
            density: g.density,
            broadleaf: (g.broadleaf != NO_DATA).then_some(g.broadleaf),
        });
        Some(FarPoint {
            class,
            forest,
            satellite: blend(vk * N + vi),
        })
    };
    let keep = |i: usize, k: usize| {
        let (e, n) = name.vertex_en(i0 + i, k0 + k);
        let c = to_home.apply(name.zone, e + s / 2.0, n - s / 2.0);
        !drop(c)
    };
    let (lat, lon) = {
        let r = name.rect_m();
        name.zone.inverse((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0)
    };
    // The geomorph to the next coarser level (Q12): its vertices are every
    // 4th of this tile's.
    let whole = |i: usize, k: usize| t.height(i, k);
    let morph =
        |i: usize, k: usize| ocw_world::lod::blend::coarse_delta(&whole, N - 1, 4, i0 + i, k0 + k);
    far_grid_arrays(
        &FarGrid {
            m: step + 1,
            s,
            height: &height,
            position: &position,
            point: &point,
            region: ocw_world::flora::FloraRegion::at(lat, lon),
            skirt: sub_skirt(t, sx, sk),
            keep: &keep,
            morph: (name.level != Level::L3).then_some(&morph),
        },
        look,
    )
}

/// How deep the skirts of sub-square `(sx, sk)` hang (m): the level's
/// depth, and deeper where the finer or coarser neighbour's edge strays
/// further (an L2's stored [`LodTile::skirts`], an L1's
/// [`ocw_world::lod::build::l1_rise`]).
pub fn sub_skirt(t: &LodTile, sx: usize, sk: usize) -> f32 {
    t.name.level.skirt_m()
        + match t.name.level {
            Level::L1 => ocw_world::lod::build::l1_rise(t, sx, sk),
            Level::L2 | Level::L3 => t.skirts.get(sk * 4 + sx).copied().map_or(0.0, f32::from),
        }
}

/// Which sub-squares are drawn (see the module docs): `l1_active` says
/// whether an L1 tile is drawn at all (loaded and within range),
/// `level0` whether a level-0 tile is drawn.
pub fn sub_visible(
    name: &LodName,
    sx: usize,
    sk: usize,
    l1_active: &dyn Fn(&LodName) -> bool,
    level0: &dyn Fn(&ocw_world::grid::GridTile) -> bool,
) -> bool {
    match name.level {
        Level::L1 => l1_active(name) && !level0(&name.grid_tile(sx, sk)),
        Level::L2 => !l1_active(&name.child(sx, sk)),
        Level::L3 => false,
    }
}

/// The square of sub-square `(sx, sk)` of `name` in home metres (min x,
/// min z, max x, max z).
pub fn sub_rect(name: &LodName, sx: usize, sk: usize, to_home: &ToHome) -> [f64; 4] {
    let [w, _, _, top] = name.rect_m();
    let q = name.level.size_m() / 4.0;
    let (e0, e1) = (w + sx as f64 * q, w + (sx + 1) as f64 * q);
    let (n0, n1) = (top - (sk + 1) as f64 * q, top - sk as f64 * q);
    let a = to_home.apply(name.zone, e0, n0);
    let b = to_home.apply(name.zone, e1, n1);
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[0].max(b[0]),
        a[1].max(b[1]),
    ]
}

/// The nearest and the farthest horizontal distance (m) from `(x, z)` to
/// the box `r` (min x, min z, max x, max z).
pub fn rect_span(r: [f64; 4], x: f64, z: f64) -> (f64, f64) {
    let near = (r[0] - x)
        .max(x - r[2])
        .max(0.0)
        .hypot((r[1] - z).max(z - r[3]).max(0.0));
    let far = (x - r[0])
        .abs()
        .max((x - r[2]).abs())
        .hypot((z - r[1]).abs().max((z - r[3]).abs()));
    (near, far)
}

/// What a far view's sub-square draws with the blended switches (spec
/// 4.7.4 Q12): `finer` – the finer level is there over it (level-0 tile
/// loaded, child tile built), `coarser` – the coarser level is built under
/// it (and drawn at this render distance); `near` / `far` its distances.
pub fn blended_sub(
    level: Level,
    reach: &ocw_world::lod::Reach,
    finer: bool,
    coarser: bool,
    near: f64,
    far: f64,
) -> ocw_world::lod::blend::SubState {
    use ocw_world::lod::Reach;
    let finer_end = match level {
        Level::L1 => reach.level0_m,
        Level::L2 => reach.l1_m,
        Level::L3 => reach.l2_m,
    };
    let own = reach.of(level);
    // L3 only while the render distance reaches beyond L2.
    if level == Level::L3 && reach.l3_m <= 0.0 {
        return Default::default();
    }
    ocw_world::lod::blend::sub_state(
        finer,
        coarser && own > 0.0,
        near,
        far,
        Reach::band(finer_end),
        Reach::band(own),
    )
}

/// Whether a far view's sub-square is drawn and with which material (spec
/// 4.7.4 Q12): `finer` – the finer level is there over it, `parent_built`
/// – its coarser tile has meshes (L3 counts only while the render distance
/// reaches beyond L2); `near` / `far` its distances from the eye;
/// `on_ground`: loaded level-0 tiles lie in the square – an L2 or L3
/// square whose finer level is missing leaves their ground to them.
pub fn blended_variant(
    level: Level,
    reach: &ocw_world::lod::Reach,
    finer: bool,
    parent_built: bool,
    near: f64,
    far: f64,
    on_ground: bool,
) -> (bool, crate::lod_blend::FarVariant) {
    let coarser = level != Level::L3 && parent_built && (level != Level::L2 || reach.l3_m > 0.0);
    let st = blended_sub(level, reach, finer, coarser, near, far);
    (
        st.visible,
        crate::lod_blend::FarVariant {
            kind: crate::lod_blend::FarKind::of(level),
            inner: st.inner,
            outer: st.outer,
            ground: level != Level::L1 && !finer && on_ground,
        },
    )
}

/// The loaded level-0 tiles around `eye` (home metres) of the `members` on
/// the grid ([`crate::lod_blend::GroundMask`]).
fn ground_mask(
    set: &WorldSet,
    members: &[(usize, ocw_world::geo::UtmFrame)],
    loaded: impl Iterator<Item = TileId>,
    eye: [f64; 2],
) -> crate::lod_blend::GroundMask {
    let size_of = |i: usize| {
        let pkg = set.members()[i].package();
        pkg.map(|p| f64::from(p.tile_size_m))
    };
    let Some(size) = members.iter().find_map(|(i, _)| size_of(*i)) else {
        return Default::default();
    };
    // (In a fixed order: the mask changes only with the tiles.)
    let mut ids: Vec<TileId> = loaded
        .filter(|(i, _)| members.iter().any(|(m, _)| m == i) && size_of(*i) == Some(size))
        .collect();
    ids.sort();
    let corners = ids
        .iter()
        .map(|(i, k)| set.members()[*i].frame.apply(k.origin(size)));
    crate::lod_blend::GroundMask::new(corners, size, eye)
}

/// One drawn sub-square.
struct Sub {
    entity: Entity,
    sq: (usize, usize),
}

/// One pyramid tile's meshes.
struct Built {
    parent: Entity,
    subs: Vec<Sub>,
    /// Its square in home metres (min x, min z, max x, max z).
    rect: [f64; 4],
    sea: bool,
}

/// The meshes of one tile, built off the main thread.
type TileMeshes = (LodName, Vec<((usize, usize), MeshArrays)>, [f64; 4], bool);

/// What the meshes were built for: the world set, its streamed tiles (a
/// local-rule member's far level still filling), the material library,
/// the season bucket.
type MeshKey = (u64, u64, bool, Option<u32>);

/// The far view's meshes and what they show.
#[derive(Resource, Default)]
pub struct FarViewMeshes {
    built: HashMap<LodName, Built>,
    key: Option<MeshKey>,
    revision: u64,
    task: Option<(MeshKey, Vec<LodName>, Task<Vec<TileMeshes>>)>,
    /// Tiles whose meshes were built for an older key: rebuilt batch by
    /// batch, each kept until its new meshes come.
    stale: HashSet<LodName>,
    /// Tile meshes built since the start (`far.view`: the churn's
    /// measure).
    pub rebuilt: u64,
    active_l1: HashSet<LodName>,
    extent: Option<[f64; 4]>,
    sea: Option<(Entity, [f64; 4])>,
    /// The last frame's counts (`far.view`).
    pub shown_l1: usize,
    pub shown_l2: usize,
    pub shown_l3: usize,
    pub under_level0: usize,
}

impl FarViewMeshes {
    /// The box of the pyramid's drawn tiles (home metres) and whether it
    /// has sea.
    pub fn extent(&self) -> (Option<[f64; 4]>, bool) {
        (
            self.extent,
            self.sea.is_some() || self.built.values().any(|b| b.sea),
        )
    }

    /// Tiles with meshes, by level (L1, L2 and L3 together).
    pub fn built(&self) -> (usize, usize) {
        let l1 = self.built.keys().filter(|n| n.level == Level::L1).count();
        (l1, self.built.len() - l1)
    }

    /// L3 tiles with meshes.
    pub fn built_l3(&self) -> usize {
        self.built.keys().filter(|n| n.level == Level::L3).count()
    }

    fn despawn_all(&mut self, commands: &mut Commands) {
        for (_, b) in self.built.drain() {
            commands.entity(b.parent).try_despawn();
        }
        if let Some((e, _)) = self.sea.take() {
            commands.entity(e).try_despawn();
        }
        self.extent = None;
        self.active_l1.clear();
        self.stale.clear();
    }

    /// Despawns everything (a ride switch).
    pub(crate) fn clear(&mut self, world: &mut World) {
        for (_, b) in self.built.drain() {
            if let Ok(e) = world.get_entity_mut(b.parent) {
                e.despawn();
            }
        }
        if let Some((e, _)) = self.sea.take()
            && let Ok(e) = world.get_entity_mut(e)
        {
            e.despawn();
        }
        *self = Self::default();
    }
}

/// A pyramid sub-mesh (tests).
#[derive(Component, Debug, Clone, Copy)]
pub struct FarViewSub {
    pub name: LodName,
    pub sq: (usize, usize),
}

/// Tiles built per background task.
const BATCH: usize = 48;

/// Builds the meshes of the far view's tiles (new ones in batches; all
/// again when the world set, the library or the season changes) and drops
/// those of tiles the app removed.
#[allow(clippy::too_many_arguments)] // a Bevy system
pub(crate) fn update_far_view(
    mut commands: Commands,
    world: Res<PackageWorld>,
    far_view: Option<Res<FarView>>,
    mut fv: ResMut<FarViewMeshes>,
    far: Res<crate::far_terrain::FarTerrain>,
    materials: Option<Res<PackageMaterials>>,
    library: Option<Res<MaterialLibrary>>,
    view: Option<Res<crate::RideView>>,
    mut seasons: Option<ResMut<crate::season::SeasonCache>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut far_materials: ResMut<Assets<FarMaterial>>,
    mut material: Local<Option<Handle<FarMaterial>>>,
    scene: Option<Res<crate::late::SceneGeneration>>,
    hold: Option<Res<crate::late::HoldResults>>,
    mut budget: Option<ResMut<crate::stream_budget::FrameBudget>>,
) {
    let Some(fvr) = far_view.as_deref().filter(|f| f.active()) else {
        if !fv.built.is_empty() || fv.sea.is_some() {
            fv.despawn_all(&mut commands);
            fv.key = None;
        }
        fv.task = None;
        return;
    };
    let scene = crate::late::current(scene.as_deref());
    let set = world.set.clone();
    let season = view.as_deref().and_then(|v| v.sky.as_ref()).map(|s| {
        crate::region_look::season_bucket(ocw_world::look::day_of_year(
            s.sky.local.year,
            s.sky.local.month,
            s.sky.local.day,
        ))
    });
    let (season_day, snow) = match (seasons.as_deref_mut(), view.as_deref()) {
        (Some(c), Some(v)) => (c.day(v), c.snow(v)),
        _ => (None, ocw_sky::season::Ramp::default()),
    };
    // The streamed level-0 tiles change the meshes only where a member
    // the pyramid does not replace draws them (see
    // [`follows_streamed_tiles`]): a grid zone's tiles streaming in and
    // out never rebuild the far view.
    let replaced = fvr.replaced(&set);
    let key: MeshKey = (
        set.generation(),
        if follows_streamed_tiles(&set, &replaced) {
            set.tiles_version()
        } else {
            0
        },
        library.is_some(),
        season.map(|b| b + if season_day.is_some() { 1000 } else { 0 }),
    );
    if fv.key != Some(key) {
        // Everything again, tile by tile: each old tile's meshes stay
        // until its new ones come (never all at once: ~8000 meshes
        // despawned and rebuilt in batches of 48 were seen as a stall
        // every few seconds).
        fv.key = Some(key);
        fv.stale = fv.built.keys().copied().collect();
        fv.task = None;
    }
    // Tiles the app dropped.
    let gone: Vec<LodName> = fv
        .built
        .keys()
        .filter(|n| !fvr.contains(n))
        .copied()
        .collect();
    for n in gone {
        if let Some(b) = fv.built.remove(&n) {
            commands.entity(b.parent).try_despawn();
        }
        fv.active_l1.remove(&n);
        fv.stale.remove(&n);
    }
    // Start a batch: tiles without meshes of this key.
    if fv.task.is_none()
        && (fv.revision != fvr.revision || fv.built.len() < fvr.len() || !fv.stale.is_empty())
    {
        let mut todo: Vec<LodName> = fvr
            .names()
            .filter(|n| fv.stale.contains(n) || !fv.built.contains_key(n))
            .copied()
            .collect();
        // Nearest the rider first, L2 before L1 at the same distance.
        let home = set.projection();
        let to_home = ToHome::new(home);
        let p = view
            .as_deref()
            .and_then(crate::package::rider_position)
            .unwrap_or([0.0, 0.0]);
        let dist = |n: &LodName| {
            let r = n.rect_m();
            let c = to_home.apply(n.zone, (r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0);
            (c[0] - p[0]).hypot(c[1] - p[1])
        };
        todo.sort_by(|a, b| dist(a).total_cmp(&dist(b)));
        if todo.is_empty() {
            fv.revision = fvr.revision;
        } else {
            todo.truncate(BATCH);
            let looks = crate::far_terrain::far_looks(
                &set,
                library.as_deref(),
                season,
                season_day.clone(),
                snow,
            );
            let look = looks.first().cloned().unwrap_or_default();
            let tiles: Vec<Arc<LodTile>> =
                todo.iter().filter_map(|n| fvr.get(n).cloned()).collect();
            let replaced = replaced.clone();
            let s = set.clone();
            let names = todo.clone();
            fv.task = Some((
                key,
                names,
                AsyncComputeTaskPool::get().spawn(async move {
                    build_meshes(&tiles, &look, &ToHome::new(home), &s, &replaced)
                }),
            ));
        }
    }
    let Some(materials) = materials else { return };
    if hold.is_some() {
        return;
    }
    let Some((tkey, _, task)) = fv.task.as_mut() else {
        return;
    };
    if task.is_finished()
        && let Some(b) = budget.as_deref_mut()
        && !b.allows(crate::stream_budget::StreamKind::FarTerrain, false)
    {
        return;
    }
    let started = bevy::platform::time::Instant::now();
    let tkey = *tkey;
    let Some(done) = check_ready(task) else {
        return;
    };
    fv.task = None;
    if Some(tkey) != fv.key {
        return;
    }

    let mat = material
        .get_or_insert_with(|| far_materials.add(far_material()))
        .clone();
    for (name, subs, rect, sea) in done {
        if !fvr.contains(&name) {
            continue;
        }
        if let Some(old) = fv.built.remove(&name) {
            commands.entity(old.parent).try_despawn();
        }
        fv.stale.remove(&name);
        fv.rebuilt += 1;
        let mut out = Vec::with_capacity(subs.len());
        let parent = commands
            .spawn((
                Transform::IDENTITY,
                Visibility::default(),
                Name::new(format!("far view {}", name.name())),
            ))
            .with_children(|c| {
                for (sq, arrays) in subs {
                    if arrays.indices.is_empty() {
                        continue;
                    }
                    let e = c
                        .spawn((
                            FarViewSub { name, sq },
                            Mesh3d(crate::mesh_kind::add(
                                &mut meshes,
                                arrays.mesh(),
                                "far view",
                            )),
                            MeshMaterial3d(mat.clone()),
                            NotShadowCaster,
                            Visibility::Hidden,
                        ))
                        .id();
                    out.push(Sub { entity: e, sq });
                }
            })
            .id();
        crate::late::despawn_if_stale(&mut commands, scene, "far view", parent);
        fv.extent = Some(crate::far_terrain::union(fv.extent, rect));
        fv.built.insert(
            name,
            Built {
                parent,
                subs: out,
                rect,
                sea,
            },
        );
    }
    if fv.built.len() >= fvr.len() && fv.stale.is_empty() {
        fv.revision = fvr.revision;
    }
    // The sea plane under the pyramid's sea, where no package has one.
    let (_, far_sea) = far.extent();
    let sea_box = fv
        .built
        .values()
        .filter(|b| b.sea)
        .fold(None, |a: Option<[f64; 4]>, b| {
            Some(crate::far_terrain::union(a, b.rect))
        });
    match (sea_box, far_sea) {
        (Some(b), false) if fv.sea.as_ref().is_none_or(|s| s.1 != b) => {
            if let Some((e, _)) = fv.sea.take() {
                commands.entity(e).try_despawn();
            }
            let e = commands
                .spawn((
                    crate::far_terrain::SeaPlane,
                    Mesh3d(meshes.add(crate::far_terrain::sea_plane(
                        [b[0] - 20_000.0, b[1] - 20_000.0],
                        [b[2] + 20_000.0, b[3] + 20_000.0],
                    ))),
                    MeshMaterial3d(materials.water.clone()),
                    NotShadowCaster,
                ))
                .id();
            crate::late::despawn_if_stale(&mut commands, scene, "far view sea", e);
            fv.sea = Some((e, b));
        }
        (None, _) | (_, true) => {
            if let Some((e, _)) = fv.sea.take() {
                commands.entity(e).try_despawn();
            }
        }
        _ => {}
    }
    if let Some(b) = budget.as_deref_mut() {
        b.spent(
            crate::stream_budget::StreamKind::FarTerrain,
            started.elapsed().as_secs_f32() * 1000.0,
            false,
        );
    }
}

/// Whether the far view's meshes (and the packages' far terrain) depend
/// on the streamed level-0 tiles: only where a member the pyramid does not
/// replace (`replaced`, [`FarView::replaced`]: a package built with the
/// local rule) has no coarse far level of its own, so its resident tiles
/// are drawn far (and the pyramid leaves out the cells on them). A grid
/// zone's member is drawn by the pyramid alone: its tiles streaming in and
/// out change nothing far (the user's log of 2026-12-14: every streamed
/// tile rebuilt all ~8000 far-view meshes of Black Forest north, and the
/// frame rate fell to 3 – 5 fps every 2 – 4 s).
pub fn follows_streamed_tiles(set: &WorldSet, replaced: &[bool]) -> bool {
    set.members()
        .iter()
        .enumerate()
        .any(|(i, m)| !replaced.get(i).copied().unwrap_or(false) && m.far().is_none())
}

/// The meshes of `tiles` (see [`lod_sub_arrays`]).
fn build_meshes(
    tiles: &[Arc<LodTile>],
    look: &TileLook,
    to_home: &ToHome,
    set: &WorldSet,
    replaced: &[bool],
) -> Vec<TileMeshes> {
    // Cells on another package's far terrain are left out.
    let drop = |p: [f64; 2]| {
        set.members().iter().enumerate().any(|(i, m)| {
            if replaced.get(i).copied().unwrap_or(false) {
                return false;
            }
            let Some(pkg) = m.far().or(m.package()) else {
                return false;
            };
            let q = m.frame.invert(p);
            let key = TileKey::containing(q, f64::from(pkg.tile_size_m));
            pkg.tiles.get(&key).is_some_and(|t| !t.heights.is_empty())
        })
    };
    tiles
        .iter()
        .map(|t| {
            let subs = (0..4)
                .flat_map(|sk| (0..4).map(move |sx| (sx, sk)))
                .map(|(sx, sk)| ((sx, sk), lod_sub_arrays(t, sx, sk, look, to_home, &drop)))
                .collect();
            let r = t.name.rect_m();
            let a = to_home.apply(t.name.zone, r[0], r[1]);
            let b = to_home.apply(t.name.zone, r[2], r[3]);
            let rect = [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[0].max(b[0]),
                a[1].max(b[1]),
            ];
            (t.name, subs, rect, t.sea)
        })
        .collect()
}

/// Hysteresis of the L1 range (m) with `far.blend off`: a tile turns on
/// inside the range minus this, off beyond the range plus it.
pub const L1_HYSTERESIS_M: f64 = 1000.0;

/// Shows the sub-squares of each level by the camera's distance and hands
/// each its blend material (see the module docs), and tells the level-0
/// tiles which of them an L1 square lies under.
#[allow(clippy::too_many_arguments)] // a Bevy system
pub(crate) fn far_view_visibility(
    far_view: Option<Res<FarView>>,
    mut fv: ResMut<FarViewMeshes>,
    world: Res<PackageWorld>,
    streamer: Res<TileStreamer>,
    cameras: Query<&GlobalTransform, With<FollowCamera>>,
    mut vis: Query<(&mut Visibility, &mut MeshMaterial3d<FarMaterial>), With<FarViewSub>>,
    mut lod_blend: Option<ResMut<crate::lod_blend::LodBlend>>,
    mut variants: Option<ResMut<crate::lod_blend::FarVariants>>,
    mut far_materials: Option<ResMut<Assets<FarMaterial>>>,
    mut coarse: Option<ResMut<crate::lod_blend::CoarseUnder>>,
    mut arrivals: Local<crate::lod_blend::FlightTiles>,
    mut globals: Option<ResMut<crate::world_globals::WorldGlobals>>,
    time: Option<Res<Time>>,
) {
    use crate::lod_blend::{FarKind, FarVariant};
    let Some(fvr) = far_view.as_deref().filter(|f| f.active()) else {
        if let Some(g) = globals.as_mut().filter(|g| g.flight_grid.z > 0.0) {
            arrivals.update(g, Default::default(), 0.0);
        }
        if let Some(c) = coarse.as_deref_mut()
            && !c.pyramid.is_empty()
        {
            c.pyramid.clear();
        }
        return;
    };
    let Some(eye) = cameras.iter().next().map(|g| g.translation()) else {
        return;
    };
    let mut blend = lod_blend.as_deref().copied().unwrap_or_default();
    let reach = blend.reach;
    let (ex, ez) = (f64::from(eye.x), f64::from(eye.z));
    // The level-0 tiles drawn, of the members on the grid.
    let set = &world.set;
    let replaced = fvr.replaced(set);
    let to_home = ToHome::new(set.projection());
    let grid_members: Vec<(usize, ocw_world::geo::UtmFrame)> = set
        .members()
        .iter()
        .enumerate()
        .filter(|(i, _)| replaced[*i])
        .filter_map(|(i, m)| match m.projection {
            Projection::Utm(u) => Some((i, u)),
            _ => None,
        })
        .collect();
    let level0_id = |t: &ocw_world::grid::GridTile| {
        grid_members.iter().find_map(|(i, u)| {
            t.key_in(u)
                .map(|k| (*i, k))
                .filter(|id| streamer.loaded.contains_key(id))
        })
    };
    let level0 = |t: &ocw_world::grid::GridTile| level0_id(t).is_some();
    let built = |n: &LodName| fv.built.get(n).is_some_and(|b| !b.subs.is_empty());
    let mut active = HashSet::new();
    let mut pyramid = HashSet::new();
    let (mut l1, mut l2, mut l3, mut under) = (0, 0, 0, 0);
    let mut changes: Vec<(Entity, bool, FarVariant)> = Vec::new();
    // The level-0 tiles that are there, only while a square over them lacks
    // its finer level (else none: the uniforms stay as they are).
    let loaded = streamer.loaded.keys().copied();
    let mask = ground_mask(set, &grid_members, loaded, [ex, ez]);
    // Only the flight needs time-varying detail at a streaming edge.
    // The mask uses a single lattice; leave a rotated zone seam to the
    // regular level transition rather than fading the other zone away.
    let mut flying = false;
    if let Some(g) = globals {
        flying = g.flight.x > 0.0
            && g.flight.w > 24.0
            && !blend.off
            && mask.size > 0.0
            && grid_members.windows(2).all(|p| p[0].1.zone == p[1].1.zone);
        if flying || g.flight_grid.z > 0.0 {
            let mask = if flying { mask } else { Default::default() };
            arrivals.update(
                g.into_inner(),
                mask,
                time.as_deref().map_or(0.0, Time::delta_secs),
            );
        }
    }
    let gap = |n: &LodName, b: &Built| {
        n.level != Level::L1
            && mask.touches(b.rect)
            && b.subs.iter().any(|s| {
                !built(&n.child(s.sq.0, s.sq.1))
                    && mask.touches(sub_rect(n, s.sq.0, s.sq.1, &to_home))
            })
    };
    let ground = if fv.built.iter().any(|(n, b)| gap(n, b)) {
        mask
    } else {
        Default::default()
    };
    if blend.ground != ground {
        blend.ground = ground;
        if let Some(b) = lod_blend.as_deref_mut() {
            b.ground = ground;
        }
    }
    if blend.off {
        // The hard switches of before: L1 tiles with meshes in range (with
        // hysteresis), or under a drawn level-0 tile; L2 squares where
        // their L1 tile is not drawn; L3 squares where their L2 tile is
        // not built or lies beyond L2's reach.
        let range = reach.l1_m;
        for (n, b) in &fv.built {
            if n.level != Level::L1 {
                continue;
            }
            let (d, _) = rect_span(b.rect, ex, ez);
            let was = fv.active_l1.contains(n);
            let near = b.subs.iter().any(|s| level0(&n.grid_tile(s.sq.0, s.sq.1)));
            if near || d < range - L1_HYSTERESIS_M || (was && d < range + L1_HYSTERESIS_M) {
                active.insert(*n);
            }
        }
        let l1_active = |n: &LodName| active.contains(n);
        let l2_active = |n: &LodName| {
            built(n)
                && (reach.l3_m <= 0.0
                    || fv
                        .built
                        .get(n)
                        .is_some_and(|b| rect_span(b.rect, ex, ez).0 < reach.l2_m))
        };
        for (n, b) in &fv.built {
            for s in &b.subs {
                let show = match n.level {
                    Level::L3 => reach.l3_m > 0.0 && !l2_active(&n.child(s.sq.0, s.sq.1)),
                    Level::L2 => l2_active(n) && !l1_active(&n.child(s.sq.0, s.sq.1)),
                    Level::L1 => sub_visible(n, s.sq.0, s.sq.1, &l1_active, &level0),
                };
                if n.level == Level::L1 {
                    under += usize::from(active.contains(n) && !show);
                }
                let v = FarVariant {
                    kind: FarKind::of(n.level),
                    inner: false,
                    outer: false,
                    ground: false,
                };
                changes.push((s.entity, show, v));
            }
        }
    } else {
        for (n, b) in &fv.built {
            let parent_built = n.level != Level::L3 && built(&n.parent());
            for s in &b.subs {
                let (sx, sk) = s.sq;
                let finer = match n.level {
                    Level::L1 => level0(&n.grid_tile(sx, sk)),
                    _ => built(&n.child(sx, sk)),
                };
                let rect = sub_rect(n, sx, sk, &to_home);
                let (near, far) = rect_span(rect, ex, ez);
                let over = !finer && n.level != Level::L1 && ground.touches(rect);
                let (mut visible, mut v) =
                    blended_variant(n.level, &reach, finer, parent_built, near, far, over);
                if n.level == Level::L1 {
                    // A loaded tile can still be fading in. Keep its coarse
                    // surface behind it until the shader hands over every pixel.
                    if flying && finer && near < reach.level0_m && arrivals.needs_backing(rect) {
                        visible = true;
                        v.inner = true;
                    }
                    if let Some(id) = level0_id(&n.grid_tile(sx, sk)) {
                        pyramid.insert(id);
                    }
                    if visible {
                        active.insert(*n);
                    }
                    under += usize::from(finer && !visible);
                }
                changes.push((s.entity, visible, v));
            }
        }
    }
    for (e, show, v) in changes {
        let Ok((mut vis, mut mat)) = vis.get_mut(e) else {
            continue;
        };
        let want = if show {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if *vis != want {
            *vis = want;
        }
        if !show {
            continue;
        }
        match v.kind {
            FarKind::L1 => l1 += 1,
            FarKind::L2 => l2 += 1,
            _ => l3 += 1,
        }
        if let (Some(variants), Some(assets)) =
            (variants.as_deref_mut(), far_materials.as_deref_mut())
        {
            let h = variants.get(assets, v, &blend);
            if mat.0 != h {
                mat.0 = h;
            }
        }
    }
    if let Some(c) = coarse.as_deref_mut()
        && c.pyramid != pyramid
    {
        c.pyramid = pyramid;
    }
    fv.active_l1 = active;
    fv.shown_l1 = l1;
    fv.shown_l2 = l2;
    fv.shown_l3 = l3;
    fv.under_level0 = under;
}

/// `far.view [on|off]`, `far.l1-range KM`.
pub fn register_commands(app: &mut App) {
    use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};
    app.console_command(ConsoleCommand::new(
        Permission::User,
        clap::Command::new("far.view")
            .about("The far view from the grid's L1 / L2 pyramid (spec 4.7.4 S-3b): on (default) or off (today's far terrain only, for comparisons); without an argument: what is loaded and drawn")
            .arg(clap::Arg::new("state").value_parser(["on", "off"])),
        |world, m| {
            let mut f = world.get_resource_or_insert_with(FarView::default);
            if let Some(s) = m.get_one::<String>("state") {
                f.off = s == "off";
            }
            let (off, n, range) = (f.off, f.len(), f.l1_range_m);
            let l1n = f.names().filter(|x| x.level == Level::L1).count();
            let l3n = f.names().filter(|x| x.level == Level::L3).count();
            let fv = world.get_resource::<FarViewMeshes>();
            let (b1, b23) = fv.map_or((0, 0), |v| v.built());
            let b3 = fv.map_or(0, |v| v.built_l3());
            let rebuilt = fv.map_or(0, |v| v.rebuilt);
            let (s1, s2, s3, u) = fv.map_or((0, 0, 0, 0), |v| {
                (v.shown_l1, v.shown_l2, v.shown_l3, v.under_level0)
            });
            let reach = world
                .get_resource::<crate::lod_blend::LodBlend>()
                .map(|b| b.reach);
            let (r1, r2, r3) = reach.map_or((range, 0.0, 0.0), |r| (r.l1_m, r.l2_m, r.l3_m));
            Ok(format!(
                "far view {}: {l1n} L1, {} L2 and {l3n} L3 tiles loaded ({b1} / {} / {b3} with meshes); drawn {s1} L1, {s2} L2 and {s3} L3 sub-squares, {u} L1 sub-squares under level-0 tiles; L1 to {:.1} km, L2 to {:.1} km, L3 to {:.0} km; {rebuilt} tile meshes built",
                if off { "off" } else { "on" },
                n - l1n - l3n,
                b23 - b3,
                r1 / 1000.0,
                r2 / 1000.0,
                r3 / 1000.0
            ))
        },
    ));
    app.console_command(ConsoleCommand::new(
        Permission::User,
        clap::Command::new("far.l1-range")
            .about("Where the far view's L1 tiles give way to L2 (km; default: a quarter of the render distance, at most 30; a short range shows the level switch near the camera; 0: back to the render distance's)")
            .arg(clap::Arg::new("km").value_parser(clap::value_parser!(f64)).required(true)),
        |world, m| {
            let mut f = world.get_resource_or_insert_with(FarView::default);
            let km = m.get_one::<f64>("km").copied().unwrap_or(0.0).clamp(0.0, 120.0);
            f.l1_range_m = if km > 0.0 { km * 1000.0 } else { ocw_world::lod::L1_RANGE_M };
            let mut b = world.get_resource_or_insert_with(crate::lod_blend::LodBlend::default);
            b.l1_override_m = (km > 0.0).then_some(km * 1000.0);
            Ok(if km > 0.0 {
                format!("far view: L1 to {km:.1} km")
            } else {
                "far view: L1 follows the render distance".into()
            })
        },
    ));
}

/// The far view's plugin part (added by the package plugin).
pub(crate) fn plugin(app: &mut App) {
    app.init_resource::<FarViewMeshes>();
    register_commands(app);
}

#[cfg(test)]
mod tests;
