//! Streams a world package (spec §4.5): the 5 × 5 tiles around the local
//! rider, meshed on background threads, uploaded one per frame; far tiles
//! are dropped. Terrain, all road strips, water surfaces, trees and
//! buildings merged per tile (spike decision, spec §3.1.1).
//!
//! With land use (package section `LUSE`, spec §4.6) the terrain gets a
//! colour map per tile (one texel per land-use cell, mipmapped), trees
//! stand where the land use says (dense in forests, scattered on meadows,
//! never on roads, water or buildings) and water is drawn flat at its
//! level. Packages without land use keep plain grass and placeholder tree
//! patches.
//!
//! **Neighbouring packages** (spec §2.2.2): the resource holds a
//! [`WorldSet`] – the home package and its installed neighbours. Tiles of
//! every package with loaded tiles are streamed around the rider, each
//! placed with its package's [`ocw_world::Frame`] (a shift and an x scale
//! into the home metres). Where packages overlap, a package draws only the
//! terrain cells, water, trees and buildings on ground it owns
//! ([`WorldSet::draws`]), so the border has no double terrain. A
//! neighbour's tiles are loaded when the rider comes near it and dropped
//! again far away ([`WorldSet::plan_residency`]); the loading itself (file
//! access, signature check) is the app's [`PackageLoader`], run on a
//! background task.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::light::NotShadowCaster;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::render::render_resource::{
    Extent3d, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
};
use bevy::tasks::{AsyncComputeTaskPool, Task, block_on, futures::check_ready};
#[cfg(test)]
use ocw_world::RoadSurface;
use ocw_world::buildings::Building;
#[cfg(test)]
use ocw_world::graph::RoadClass;
use ocw_world::landuse::{LandClass, LandUseTile};
use ocw_world::package::{RoadStrip, Tile, TileKey, WorldPackage};
use ocw_world::world_set::Residency;
use ocw_world::{Frame, WorldSet};

use crate::RideView;
use crate::building_material::{BuildingMaterial, HouseMaterial};
use crate::camera::{CameraInteraction, CameraObstacles, ObstacleLayer, SolidFootprints};
use crate::flight_world::{FlightObstacles, StreamFocus, TileDetail};
use crate::ground::{TerrainMaterial, terrain_material};
use crate::materials::MaterialLibrary;
use crate::road_material::{RoadMaterial, RoadMaterials};
use crate::see_through::{SeeThroughMaterial, see_through};
use crate::tunnel_cut::TunnelCut;
use crate::turns::{Turn, Turns};
use crate::water::edges;

/// Tiles kept around the rider (radius in tiles; 2 = 5 × 5).
pub const STREAM_RADIUS: i32 = 2;
/// The ring of near tiles meshed around a riding rider, set by the render
/// distance (spec §14 Phase 10, 10G: `ocw_render::quality::
/// stream_radius_for`; 1 below 2.5 km). Never more than
/// [`STREAM_RADIUS`]; flight keeps its own wider rings.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamRadius(pub i32);

impl Default for StreamRadius {
    fn default() -> Self {
        Self(STREAM_RADIUS)
    }
}

/// The most the ring of near tiles may be, whatever the render distance
/// (`None`: no cap): a phone's browser meshes 3 × 3 tiles (1) to stay in
/// its memory (spec 14 Phase 10 B2; `ocw_ui::view_distance::apply`).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StreamRadiusCap(pub Option<i32>);

impl StreamRadiusCap {
    /// `want` within the cap (at least 1).
    pub fn limit(&self, want: i32) -> i32 {
        self.0.map_or(want, |c| want.min(c.max(1)))
    }
}

impl StreamRadius {
    /// The ring for `focus` (riding: at most this one).
    pub fn cap(&self, focus: &mut crate::flight_world::StreamFocus, riding: bool) {
        if riding {
            focus.radius = focus.radius.min(self.0.clamp(1, STREAM_RADIUS));
        }
    }
}

/// The most the ring around a flying camera grows with its height (spec
/// 4.7.4 Q12: with the render distance – 7 × 7 tiles below 100 km, 13 × 13
/// from there; `ocw_ui::view_distance::apply`,
/// [`crate::flight_world::flight_radius_max`]).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlightRadiusMax(pub i32);

impl Default for FlightRadiusMax {
    fn default() -> Self {
        Self(crate::flight_world::MAX_FLIGHT_RADIUS)
    }
}

impl FlightRadiusMax {
    /// The flying ring of `focus` within this most.
    pub fn cap(&self, focus: &mut crate::flight_world::StreamFocus, riding: bool) {
        if !riding {
            focus.radius = focus.radius.min(self.0.max(STREAM_RADIUS));
        }
    }
}

/// How far from a riding rider the near tiles beyond the rider's own may
/// lie (m; `None`: the whole ring of [`StreamRadius`]): a phone in the
/// saver or minimal memory mode meshes only the neighbour tiles whose
/// ground comes within this distance of the rider, or that the rider's
/// road enters within [`REACH_AHEAD`] times it ahead (the route
/// corridor) – 1 to 3 of the 3 × 3 tiles instead of 9 – and the far
/// terrain shows the rest (spec 14 Phase 10, 10G *The first tiles' GPU
/// memory*). The rider's own tile is always meshed; a meshed tile is
/// dropped [`REACH_DROP_MARGIN_M`] beyond both.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Default)]
pub struct NearTileReach(pub Option<f64>);

/// The route corridor of [`NearTileReach`]: the road ahead this many
/// times the reach.
pub const REACH_AHEAD: f64 = 2.0;

/// The road ahead is sampled every this many metres.
pub const REACH_AHEAD_STEP_M: f64 = 25.0;

/// The points (home metres, x z) of the local rider's road from its
/// position to `ahead_m` ahead, every [`REACH_AHEAD_STEP_M`].
pub fn road_ahead(view: &RideView, ahead_m: f64) -> Vec<[f64; 2]> {
    let Some(l) = view.local() else {
        return Vec::new();
    };
    let track = view.track(l.id);
    let n = (ahead_m / REACH_AHEAD_STEP_M).ceil().max(0.0) as usize;
    (0..=n)
        .map(|i| {
            let p = track
                .sample(l.state.distance + (i as f64 * REACH_AHEAD_STEP_M).min(ahead_m))
                .position;
            [p[0], p[2]]
        })
        .collect()
}

/// A tile meshed for [`NearTileReach`] stays until the rider is this much
/// farther from it (m), so riding along a tile's edge does not rebuild it.
pub const REACH_DROP_MARGIN_M: f64 = 150.0;

/// The margin of a `reach` this short is the reach itself: the memory
/// guard's last step (the browser app's `memory::GuardStep::Core`) is there
/// to give the neighbour tiles' memory back.
pub const TIGHT_REACH_M: f64 = 50.0;

/// How much farther than `reach` a meshed tile stays (m).
pub fn drop_margin(reach: f64) -> f64 {
    if reach <= TIGHT_REACH_M {
        reach
    } else {
        REACH_DROP_MARGIN_M
    }
}

/// The distance (m, in the package's metres) from `p` (home metres) to
/// the ground of tile `id` (0 on it).
pub fn tile_distance(set: &WorldSet, id: TileId, p: [f64; 2]) -> f64 {
    let m = &set.members()[id.0];
    let Some(pkg) = m.package() else {
        return f64::INFINITY;
    };
    let size = f64::from(pkg.tile_size_m);
    let q = m.frame.invert(p);
    let o = id.1.origin(size);
    let dx = (o[0] - q[0]).max(q[0] - (o[0] + size)).max(0.0);
    let dz = (o[1] - q[1]).max(q[1] - (o[1] + size)).max(0.0);
    ocw_world::junction::len(dx, dz)
}

/// Whether tile `id` is within `reach` of `p` or holds one of the points
/// of the road `ahead`.
pub fn in_reach(set: &WorldSet, id: TileId, p: [f64; 2], ahead: &[[f64; 2]], reach: f64) -> bool {
    tile_distance(set, id, p) <= reach || ahead.iter().any(|&q| tile_distance(set, id, q) == 0.0)
}

/// The rings to mesh within `reach` of `p` or on the road `ahead` (the
/// rider's own tiles always; [`NearTileReach`]).
pub fn within_reach(
    set: &WorldSet,
    rings: &mut Vec<(i32, TileId)>,
    p: [f64; 2],
    ahead: &[[f64; 2]],
    reach: Option<f64>,
) {
    if let Some(r) = reach {
        rings.retain(|&(ring, id)| ring == 0 || in_reach(set, id, p, ahead, r));
    }
}

/// The rider moving farther than this between two frames is a jump
/// (teleport, start of a ride): the near tiles are then built and uploaded
/// at once ([`urgent_tiles`]).
pub const JUMP_M: f64 = 200.0;
/// After a jump, the tiles up to this ring around the rider (1 = 3 × 3)
/// are there in the next frame.
pub const URGENT_RING: i32 = 1;

/// How many tiles are built at once: the urgent ring after a jump and the
/// most pending beyond it. Each tile's meshes take 14 – 28 MB of heap until
/// they are uploaded, so the 3 × 3 urgent tiles of the start held ~200 MB
/// at once – and the browser's wasm memory never shrinks. A phone builds
/// only the rider's own tile at once and one more at a time
/// ([`TileBuildPace::PHONE`]; spec 14 Phase 10 B7, the iPhone's memory,
/// v5.42); the ground around comes tile by tile within a second.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileBuildPace {
    /// The ring built at once after a jump (0: the rider's tile only).
    pub urgent_ring: i32,
    /// Tiles being built or waiting for their upload beyond it.
    pub max_pending: usize,
    /// Rings beyond the wanted ones a meshed tile stays before it is
    /// dropped (1: 5 × 5 tiles stay meshed around a 3 × 3 ring; 0: only
    /// the wanted ones – a phone's 9 tiles' meshes instead of up to 25).
    pub keep_margin: i32,
    /// Frames after a tile's upload in which no tile beyond the urgent ring
    /// is started: its meshes are on the heap twice more until the GPU has
    /// taken them (as assets and as wgpu's staging copies, 40 MB in a town),
    /// and the next build's most came on top (spec 10G *Where a phone's
    /// memory goes*).
    pub settle_frames: u32,
    /// Tiles built for little memory ([`TileLook::lean`]).
    pub lean: bool,
    /// The tiles are built in slices between the frames, never in one
    /// (spec 14I *The start on a standalone headset*): the browser, whose
    /// one thread built the 3 × 3 tiles of the start in a single frame –
    /// 11.8 s on a Quest 3. Natively the urgent tiles are built on the
    /// pool's threads while the frame waits.
    pub between_frames: bool,
}

/// A slice of tile building while the ground around the rider is missing
/// ([`GroundMissing`]: the start, a teleport): long against the frame
/// between two slices, so most of the page's time builds the tiles, and
/// short enough that the page's progress moves and its loader goes on
/// (longer where the frames themselves are slow: [`Turns::grant_most`]) …
pub const URGENT_SLICE: Duration = Duration::from_millis(400);
/// … and while riding: one part of a tile a frame (a part is never cut,
/// so most take longer than this on a slow device).
pub const RIDE_SLICE: Duration = Duration::from_millis(4);

/// The first view of a ride and the road of its first seconds: the tiles
/// whose ground comes within this distance of the rider, and those the road
/// enters within [`FIRST_AHEAD_M`] ahead (m). At a tile's edge or corner
/// these are two to four; they are built before the others of their ring,
/// and the start cover waits for them on a phone too, which builds only the
/// rider's own tile at once ([`TileBuildPace::PHONE`]).
pub const FIRST_VIEW_M: f64 = 100.0;
/// The road ahead of [`FIRST_VIEW_M`] (about 15 s at 40 km/h).
pub const FIRST_AHEAD_M: f64 = 175.0;

/// The ground around the rider is missing after the start or a jump, or
/// the rider's own tile is, and comes before the frames
/// ([`TileBuildPace::between_frames`]; the start cover waits for it).
/// Not when a ride crosses a tile border: the tiles that come into the
/// ring then lie ahead of the rider and are built while riding.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GroundMissing(pub bool);

impl Default for TileBuildPace {
    fn default() -> Self {
        Self {
            urgent_ring: URGENT_RING,
            max_pending: MAX_PENDING_TILES,
            keep_margin: 1,
            settle_frames: 0,
            lean: false,
            between_frames: cfg!(target_arch = "wasm32"),
        }
    }
}

impl TileBuildPace {
    /// A phone's browser: one tile at a time, no meshed tiles beyond the
    /// wanted ones.
    pub const PHONE: Self = Self {
        urgent_ring: 0,
        max_pending: 1,
        keep_margin: 0,
        settle_frames: 4,
        lean: true,
        between_frames: cfg!(target_arch = "wasm32"),
    };
}

/// Loads the tiles of member `i` of the world set again (verified), for
/// neighbours that come into range. Runs on a background task.
pub type PackageLoader = Arc<dyn Fn(usize) -> Result<WorldPackage, String> + Send + Sync>;

/// The loaded world packages (inserted by the app with `--world`).
#[derive(Resource, Clone)]
pub struct PackageWorld {
    pub set: Arc<WorldSet>,
    /// Without one, neighbours keep the tiles they were added with.
    pub loader: Option<PackageLoader>,
}

impl PackageWorld {
    /// A single package.
    pub fn single(pkg: Arc<WorldPackage>) -> Self {
        Self {
            set: Arc::new(WorldSet::new("", pkg)),
            loader: None,
        }
    }

    pub fn home(&self) -> &Arc<WorldPackage> {
        self.set
            .home()
            .package()
            .expect("the home package stays loaded")
    }

    /// The terrain surface in home metres (camera and riders stand on it).
    pub fn ground(&self) -> crate::Ground {
        let set = self.set.clone();
        crate::Ground(Arc::new(move |x, z| set.surface_height([x, z])))
    }

    /// The sidewalks of the resident tiles (riders beside the road).
    pub fn pavement(&self) -> crate::Pavement {
        crate::Pavement(Arc::new(self.set.pavement()))
    }
}

pub struct PackagePlugin;

impl Plugin for PackagePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<GroundMissing>()
            .init_resource::<TileStreamer>()
            .init_resource::<NeighbourLoads>()
            // The streaming work's time budget a frame (spec 11.4.2 S4).
            .init_resource::<crate::stream_budget::FrameBudget>()
            .add_systems(First, crate::stream_budget::begin_frame)
            .init_resource::<crate::flight_world::FlightObstacles>()
            .init_resource::<crate::lazy_scan::ChunksCome>()
            .init_resource::<crate::far_terrain::FarTerrain>()
            .init_resource::<crate::far_terrain::FarCull>()
            .init_resource::<crate::world_globals::WorldGlobals>()
            .add_systems(Startup, setup_materials)
            .add_systems(
                Update,
                (
                    load_neighbours,
                    stream_tiles,
                    upload_tiles,
                    edges::finish,
                    crate::ground_slopes::mend_slopes,
                    crate::far_terrain::update_far_terrain,
                    crate::far_terrain::hide_far_under_near,
                    crate::far_view::update_far_view,
                    crate::far_view::far_view_visibility,
                    crate::lazy_houses::lazy_houses,
                    crate::vegetation::lazy_plants,
                    crate::close_plants::close_plants,
                    crate::ground_detail::lazy_ground,
                    crate::ground_plants::ground_plants,
                    crate::tile_swap::finish_swaps,
                )
                    .chain()
                    .run_if(resource_exists::<PackageWorld>),
            )
            .add_systems(
                Update,
                (
                    crate::far_terrain::package_view,
                    crate::lod_blend::update_lod_blend,
                )
                    .chain()
                    .after(crate::far_terrain::update_far_terrain)
                    .before(crate::far_terrain::hide_far_under_near),
            )
            .add_systems(
                Update,
                (
                    crate::lod_blend::sync_far_variants,
                    crate::lod_blend::sync_terrain_lod,
                )
                    .chain()
                    .after(crate::far_view::far_view_visibility),
            )
            .add_systems(Update, crate::flight_world::show_details);
        crate::far_terrain::register_commands(app);
        crate::lod_blend::plugin(app);
        crate::far_view::plugin(app);
        crate::ground_detail::register(app);
        crate::ground_plants::register(app);
        app.add_plugins(crate::tree_path::TreePathPlugin);
        app.init_resource::<crate::close_plants::ClosePlants>()
            .add_systems(
                PostUpdate,
                crate::close_plants::close_view.after(crate::drone_camera::drone_camera),
            );
        crate::close_plants::register_commands(app);
    }
}

/// Where a tile of a package is drawn: the package's frame as an entity
/// transform (y up stays; x scaled and shifted, z shifted).
pub fn frame_transform(f: &Frame) -> Transform {
    Transform {
        translation: Vec3::new(f.offset[0] as f32, 0.0, f.offset[1] as f32),
        // Between two UTM zones (spec 4.7.4 S-3a): Frame::apply's sense.
        rotation: Quat::from_rotation_y(f.rotation as f32),
        scale: Vec3::new(f.scale_x as f32, 1.0, 1.0),
    }
}

/// Which ground of a tile its package draws, in the package's metres
/// (`None` = all of it).
pub type Keep<'a> = Option<&'a (dyn Fn([f64; 2]) -> bool + Sync)>;

/// Mesh arrays of one tile (built off the main thread).
#[derive(Debug, Clone, Default)]
pub struct MeshArrays {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub colors: Vec<[f32; 4]>,
    /// Texture coordinates (terrain: across the tile; roads: across and
    /// along in metres; empty otherwise).
    pub uvs: Vec<[f32; 2]>,
    /// Second texture coordinates (roads: material layer, 1 on the edge
    /// faces. Terrain uses the offset to the far grid and a shore mask.
    /// Detailed streams use velocity in m/s).
    pub uvs_b: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    /// The mesh made of them already ([`Self::pack`]); they are empty then.
    pub(crate) packed: Option<Box<Mesh>>,
}

impl MeshArrays {
    /// Appends `other` (its indices shifted).
    pub fn append(&mut self, other: MeshArrays) {
        let base = self.positions.len() as u32;
        self.positions.extend(other.positions);
        self.normals.extend(other.normals);
        self.colors.extend(other.colors);
        self.uvs.extend(other.uvs);
        self.uvs_b.extend(other.uvs_b);
        self.indices
            .extend(other.indices.into_iter().map(|i| i + base));
    }

    /// The material layer of the first vertex (roads; tests).
    pub fn roads_layer(&self) -> Option<f32> {
        self.uvs_b
            .first()
            .map(|u| f32::from(crate::road_mesh::decode_b(u[0]).0))
    }

    /// Gives back the room the arrays grew by (up to as much again as they
    /// hold): the meshes of a tile wait finished while the rest of it is
    /// built (spec 10G *Where a phone's memory goes*).
    pub fn shrink_to_fit(&mut self) {
        self.positions.shrink_to_fit();
        self.normals.shrink_to_fit();
        self.colors.shrink_to_fit();
        self.uvs.shrink_to_fit();
        self.uvs_b.shrink_to_fit();
        self.indices.shrink_to_fit();
    }

    /// Nothing to draw.
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty() && self.packed.is_none()
    }

    /// Makes the mesh of the arrays now ([`Self::mesh`] gives it then): its
    /// vertices take 28 to 48 bytes instead of 48 to 64, so a finished part
    /// of a phone's tile waits for the rest, and for its upload, in fewer
    /// ([`TileLook::lean`]).
    pub fn pack(&mut self) {
        if !self.indices.is_empty() {
            self.shrink_to_fit();
            let m = std::mem::take(self).mesh();
            self.packed = Some(Box::new(m));
        }
    }

    /// [`Self::pack`] of a road's mesh ([`Self::road_mesh`]).
    pub(crate) fn pack_road(&mut self) {
        if !self.indices.is_empty() {
            self.shrink_to_fit();
            let m = std::mem::take(self).road_mesh();
            self.packed = Some(Box::new(m));
        }
    }

    /// The vertices' places, packed or not.
    pub fn places(&self) -> &[[f32; 3]] {
        match &self.packed {
            Some(m) => match m.attribute(Mesh::ATTRIBUTE_POSITION) {
                Some(bevy::mesh::VertexAttributeValues::Float32x3(p)) => p,
                _ => &[],
            },
            None => &self.positions,
        }
    }

    /// The bytes of the arrays' (or the packed mesh's) data.
    pub fn bytes(&self) -> usize {
        if let Some(m) = &self.packed {
            return m.get_vertex_buffer_size() + m.get_index_buffer_bytes().map_or(0, <[u8]>::len);
        }
        self.positions.len() * 12
            + self.normals.len() * 12
            + self.colors.len() * 16
            + (self.uvs.len() + self.uvs_b.len()) * 8
            + self.indices.len() * 4
    }

    /// [`Self::mesh`] of a road strip or overlay mesh: the colour's alpha
    /// (the road's half width in metres, `road.wesl`) divided by
    /// [`ROAD_HALF_SCALE`] so the colours pack into 16 bits (10G).
    pub(crate) fn road_mesh(mut self) -> Mesh {
        if let Some(m) = self.packed {
            return *m;
        }
        for c in &mut self.colors {
            c[3] = (c[3] / ROAD_HALF_SCALE).clamp(0.0, 1.0);
        }
        self.mesh()
    }

    /// Drops the colours when every one is white: a land-use terrain's
    /// (its colour map colours it), 8 – 16 bytes a vertex less on the GPU
    /// and the same picture (10G).
    pub fn drop_white(&mut self) {
        if self.colors.iter().all(|c| *c == [1.0; 4]) {
            self.colors = Vec::new();
        }
    }

    /// The mesh for the GPU only (`RenderAssetUsages::RENDER_WORLD`: no
    /// copy stays in the main world) in compact vertex formats (spec 14
    /// Phase 10, 10G *The first tiles' GPU memory*): the normals in 16-bit
    /// signed normalised components ([`ATTRIBUTE_NORMAL_PACKED`], 8 bytes
    /// instead of 12), colours within 0 – 1 in 16-bit unsigned normalised
    /// ones ([`ATTRIBUTE_COLOR_PACKED`], 8 instead of 16; others, such as
    /// the houses' material codes in the alpha, stay 32-bit floats), no
    /// colour at all when there is none ([`Self::drop_white`]). The shaders
    /// read them as the same `vec3<f32>` / `vec4<f32>`.
    pub fn mesh(self) -> Mesh {
        if let Some(m) = self.packed {
            return *m;
        }
        let mut m = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        );
        m.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions);
        m.insert_attribute(ATTRIBUTE_NORMAL_PACKED, pack_normals(&self.normals));
        if !self.colors.is_empty() {
            match pack_colors(&self.colors) {
                Some(c) => m.insert_attribute(ATTRIBUTE_COLOR_PACKED, c),
                None => m.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.colors),
            }
        }
        if !self.uvs.is_empty() {
            m.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs);
        }
        if !self.uvs_b.is_empty() {
            match pack_codes(&self.uvs_b) {
                Some(b) => m.insert_attribute(ATTRIBUTE_UV_1_CODES, b),
                None => m.insert_attribute(Mesh::ATTRIBUTE_UV_1, self.uvs_b),
            }
        }
        m.insert_indices(indices(self.indices, m.count_vertices()));
        m
    }
}

/// The vertex normal in 16-bit signed normalised components (the fourth
/// is 0; the shaders read the first three as their `vec3<f32>`): 8 bytes
/// a vertex instead of 12, an angle error under 0.01° (10G).
pub const ATTRIBUTE_NORMAL_PACKED: bevy::mesh::MeshVertexAttribute =
    bevy::mesh::MeshVertexAttribute::new(
        "Vertex_Normal",
        1,
        bevy::render::render_resource::VertexFormat::Snorm16x4,
    );

/// The vertex colour in 16-bit unsigned normalised components: 8 bytes a
/// vertex instead of 16, steps of 1 / 65,535 (10G).
pub const ATTRIBUTE_COLOR_PACKED: bevy::mesh::MeshVertexAttribute =
    bevy::mesh::MeshVertexAttribute::new(
        "Vertex_Color",
        5,
        bevy::render::render_resource::VertexFormat::Unorm16x4,
    );

/// The second texture coordinates as 16-bit floats when they are whole
/// codes (roads: layer, kind, lines; houses: materials and windows): 4
/// bytes a vertex instead of 8, the same numbers (10G).
pub const ATTRIBUTE_UV_1_CODES: bevy::mesh::MeshVertexAttribute =
    bevy::mesh::MeshVertexAttribute::new(
        "Vertex_Uv_1",
        3,
        bevy::render::render_resource::VertexFormat::Float16x2,
    );

/// A road mesh's colour alpha is its half width over this (m; `road.wesl`
/// multiplies it back): up to 64 m in steps of 1 mm.
pub const ROAD_HALF_SCALE: f32 = 64.0;

/// The codes as [`ATTRIBUTE_UV_1_CODES`] takes them (`None`: one is not a
/// whole number up to ±2048, which 16-bit floats hold exactly; they stay
/// 32-bit floats).
pub fn pack_codes(b: &[[f32; 2]]) -> Option<bevy::mesh::VertexAttributeValues> {
    if !b
        .iter()
        .flatten()
        .all(|v| v.fract() == 0.0 && v.abs() <= 2048.0)
    {
        return None;
    }
    Some(bevy::mesh::VertexAttributeValues::Float16x2(
        b.iter().map(|v| v.map(half::f16::from_f32)).collect(),
    ))
}

/// The normals as [`ATTRIBUTE_NORMAL_PACKED`] takes them.
pub fn pack_normals(n: &[[f32; 3]]) -> bevy::mesh::VertexAttributeValues {
    // On x86-64 the baseline target calls roundf for each component.
    // Keep the product in f32, then add half a unit away from zero
    // before truncating. Use f64 for the addition so that the f32
    // just below 0.5 does not round up to 1.0.
    let q = |v: f32| {
        let v = v.clamp(-1.0, 1.0) * 32767.0;
        if cfg!(target_arch = "x86_64") {
            let v = f64::from(v);
            (v + 0.5_f64.copysign(v)) as i16
        } else {
            v.round() as i16
        }
    };
    bevy::mesh::VertexAttributeValues::Snorm16x4(
        n.iter().map(|v| [q(v[0]), q(v[1]), q(v[2]), 0]).collect(),
    )
}

/// The colours as [`ATTRIBUTE_COLOR_PACKED`] takes them (`None`: one is
/// outside 0 – 1 – a code, not a colour – and they stay floats).
pub fn pack_colors(c: &[[f32; 4]]) -> Option<bevy::mesh::VertexAttributeValues> {
    if !c.iter().flatten().all(|v| (0.0..=1.0).contains(v)) {
        return None;
    }
    // As in pack_normals, with only nonnegative inputs here.
    let q = |v: f32| {
        let v = v * 65535.0;
        if cfg!(target_arch = "x86_64") {
            (f64::from(v) + 0.5) as u16
        } else {
            v.round() as u16
        }
    };
    Some(bevy::mesh::VertexAttributeValues::Unorm16x4(
        c.iter().map(|v| v.map(q)).collect(),
    ))
}

/// 16-bit indices where the vertices allow (spec §14 Phase 10 B2: half
/// the GPU memory of a tile's index buffers; almost every chunk mesh has
/// fewer than 65,536 vertices).
pub fn indices(i: Vec<u32>, vertices: usize) -> Indices {
    if vertices <= usize::from(u16::MAX) + 1 {
        // (By reference: collected in place, they kept the 32-bit room.)
        Indices::U16(i.iter().map(|&v| v as u16).collect())
    } else {
        Indices::U32(i)
    }
}

pub struct TileMeshes {
    pub key: TileKey,
    pub terrain: MeshArrays,
    /// Terrain colours from the land use (`None`: vertex colours only).
    pub colour_map: Option<ColourMap>,
    /// The ground's mean colours for the light it sends back
    /// ([`crate::hemisphere`]).
    pub ground_colours: Option<crate::hemisphere::GroundColours>,
    /// Splat weights at the cell corners (with a material library).
    pub splat: Option<Splat>,
    /// The slopes the terrain is lit with ([`crate::ground_slopes`]).
    pub slopes: Option<crate::ground_slopes::TileSlopes>,
    pub roads: MeshArrays,
    /// Crossings, stop and give-way lines over the roads (blended).
    pub overlays: MeshArrays,
    /// The roads as drawn from afar (spec 4.5 *Roads by distance*,
    /// [`crate::road_far`]).
    pub roads_far: MeshArrays,
    pub water: MeshArrays,
    /// The plants in chunks, near and far models (spec §14 Phase 8 T8,
    /// `vegetation`).
    pub plants: crate::vegetation::TilePlants,
    /// Houses in three levels of detail (`houses`, spec §14 Phase 8 T4).
    pub houses: crate::houses::HouseMeshes,
    /// Bridge structures (section `BRDG`, spec §4.8.6).
    pub bridges: MeshArrays,
    /// The walls beside the roads and under them, in stone and concrete
    /// ([`crate::road_walls`]).
    pub road_walls: MeshArrays,
    /// The buildings as camera-solid obstacles.
    pub solid: SolidFootprints,
    /// The tree crowns as obstacles of god mode's flight (spec §14 Phase
    /// 13B; not of the camera: trees are see-through).
    pub crowns: crate::flight_world::TreeCrowns,
    /// Near tint of the ground layers ([`TileLook::near_tint`]).
    pub near_tint: Option<[[f32; 3]; crate::ground::GROUND_LAYERS]>,
    /// Street lamps along lit roads (spec §14 Phase 9 S2).
    pub lamps: crate::street_lamps::TileLamps,
    /// Fences, walls, posts and road barriers (section `OBST`, spec §14
    /// Phase 12 K3).
    pub obstacles: crate::obstacles::TileObstacleMeshes,
    /// What the tile keeps to place its near-field ground detail when a
    /// camera comes close (spec §4.6.2, `ground_detail`).
    pub ground_detail: crate::ground_detail::TileGroundDetail,
}

impl TileMeshes {
    /// Finish the CPU side of the upload. A lean build has already
    /// packed the road strips, so `pack_road` leaves those meshes alone.
    fn pack(&mut self) {
        self.roads.pack_road();
        self.roads_far.pack_road();
        self.overlays.pack_road();
        self.terrain.drop_white();
        let houses = (self.houses.near.iter_mut())
            .chain(&mut self.houses.mid)
            .chain(&mut self.houses.far)
            .map(|p| &mut p.mesh);
        let lamps = (self.lamps.lod.iter_mut())
            .flat_map(|c| c.near.iter_mut().chain(&mut c.far))
            .chain([&mut self.lamps.poles, &mut self.lamps.heads]);
        // (The hedges' are looked through once more, `tree_path`.)
        let obstacles = (self.obstacles.chunks.iter_mut())
            .filter(|c| c.surface == crate::obstacles::Surface::Built)
            .map(|c| &mut c.mesh);
        [
            &mut self.terrain,
            &mut self.water,
            &mut self.bridges,
            &mut self.road_walls,
        ]
        .into_iter()
        .chain(houses)
        .chain(lamps)
        .chain(obstacles)
        .for_each(MeshArrays::pack);
    }
}

/// What the tile meshes are built for: with a material library, the far
/// colours are the materials' means and the terrain gets splat weights
/// (spec §4.6, Phase 8 T2); without, the flat land-use colours.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TileLook {
    /// Colour map colour per land class (sRGB), by `LandClass` code.
    pub palette: Option<Vec<[f32; 3]>>,
    /// Road colour per surface (linear), by `RoadSurface` code.
    pub road_colours: Option<Vec<[f32; 3]>>,
    /// The ground-layer mix of each land class (its regional set).
    pub mix: Option<Arc<crate::ground::ClassMix>>,
    /// Near tint per ground layer from the package's measured look and the
    /// world date (spec §14 Phase 8 T3; `None`: neutral).
    pub near_tint: Option<[[f32; 3]; crate::ground::GROUND_LAYERS]>,
    /// Blend weights of the package's seasonal tint maps at the world date
    /// (empty: no satellite colour in the far colour map).
    pub season_weights: Vec<(usize, f32)>,
    /// The colours of the building materials (spec §14 Phase 8 T4).
    pub house: crate::house_style::HouseLook,
    /// The season of the world date (spec §14 Phase 9, S8): trees, the
    /// colour maps' meadows and fields, the far terrain's canopy and snow
    /// (`None`: no world clock yet – summer without snow).
    pub season: Option<Arc<ocw_sky::season::SeasonDay>>,
    /// The snow ramp the far terrain bakes in (the shaders' near snow).
    pub snow: ocw_sky::season::Ramp,
    /// Every how many of the grid's trees one is drawn (0 or 1: all). A
    /// phone's browser draws every second ([`PlantThinning`]): the far
    /// models of the trees are half of a forested tile's GPU memory (11 of
    /// 21 MB on the northern Black Forest; spec 14 Phase 10 B7, v5.42).
    pub plant_thinning: u8,
    /// The lines of the ride's off-road parts (package metres x, z of
    /// this member): the fields' stands leave a lane free along them
    /// ([`crate::vegetation::LANE_CLEAR_M`]; 2.7, the rider rides on the
    /// ground, not through a cereal canopy).
    pub lanes: Arc<Vec<Vec<[f64; 2]>>>,
    /// The far plant meshes are built near the camera from the recipes
    /// (a limited tree range, [`crate::vegetation::LazyPlants::far`]): the
    /// tile's build leaves them out.
    pub lazy_far_plants: bool,
    /// Built for a phone's memory (spec 10G *Where a phone's memory goes*):
    /// the finished parts wait packed ([`MeshArrays::pack`]) and the near
    /// houses are made near a camera ([`crate::lazy_houses`]). The same
    /// meshes.
    pub lean: bool,
}

/// The renderer's [`TileLook::plant_thinning`] (the app sets it; 0 by
/// default: all trees).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PlantThinning(pub u8);

/// Whether the tree at `p` is drawn with `thinning` (every n-th by a hash
/// of its position, so a tile and its rebuilds keep the same trees).
pub fn tree_kept(p: Vec3, thinning: u8) -> bool {
    if thinning <= 1 {
        return true;
    }
    let h = (p.x.to_bits().wrapping_mul(0x9E37_79B1) ^ p.z.to_bits().wrapping_mul(0x85EB_CA77))
        .rotate_left(13)
        .wrapping_mul(0xC2B2_AE3D);
    (h >> 16).is_multiple_of(u32::from(thinning))
}

impl TileLook {
    /// With [`TileLook::plant_thinning`] set.
    pub fn with_plant_thinning(mut self, thinning: u8) -> Self {
        self.plant_thinning = thinning;
        self
    }

    /// With [`TileLook::lazy_far_plants`] set.
    pub fn with_lazy_far_plants(mut self, lazy: bool) -> Self {
        self.lazy_far_plants = lazy;
        self
    }

    /// With [`TileLook::lean`] set.
    pub fn with_lean(mut self, lean: bool) -> Self {
        self.lean = lean;
        self
    }

    pub fn textured(&self) -> bool {
        self.palette.is_some()
    }

    /// The look for a loaded material library and the ground set of a
    /// package's region (class tint neutral).
    pub fn of_library(lib: &MaterialLibrary, set: &crate::materials::GroundSet) -> Self {
        let palette = crate::ground::class_palette(&set.means, &set.mix, |_| [1.0; 3]);
        Self {
            palette: Some(palette.into_iter().map(|(_, c)| c).collect()),
            road_colours: Some(lib.road_means.to_vec()),
            mix: lib.splat_mix(set),
            near_tint: None,
            season_weights: Vec::new(),
            house: crate::house_style::HouseLook {
                means: lib.buildings.as_ref().map(|b| b.colours),
            },
            season: None,
            snow: ocw_sky::season::Ramp::default(),
            plant_thinning: 0,
            lanes: Arc::default(),
            lazy_far_plants: false,
            lean: false,
        }
    }

    /// The look with the ride's off-road `lanes` (this member's metres).
    pub fn with_lanes(mut self, lanes: Vec<Vec<[f64; 2]>>) -> Self {
        self.lanes = Arc::new(lanes);
        self
    }

    /// The look with the season of the world date (spec §14 Phase 9, S8).
    pub fn with_season(
        mut self,
        season: Option<Arc<ocw_sky::season::SeasonDay>>,
        snow: ocw_sky::season::Ramp,
    ) -> Self {
        self.season = season;
        self.snow = snow;
        self
    }

    /// The look of a package with its measured region look (spec §14
    /// Phase 8 T3) at `day_of_year`: the near layers and the far class
    /// colours tinted towards the measured palette and the season, the
    /// seasonal satellite maps blended by the date. `set` is the package's
    /// ground set (`None` without the material library: only the satellite
    /// colour applies).
    pub fn with_region(
        mut self,
        region: &ocw_world::look::RegionLook,
        set: Option<&crate::materials::GroundSet>,
        day_of_year: Option<f64>,
    ) -> Self {
        use crate::region_look as rl;
        if region.is_empty() {
            return self;
        }
        let weights = match (region.seasons.as_ref(), day_of_year) {
            (Some(s), Some(d)) => s.weights(d),
            _ => Vec::new(),
        };
        if let Some(set) = set {
            let tints = rl::near_tints(region, &set.means, &weights);
            let class = rl::class_tints(&set.mix, &set.means, &tints);
            let palette = crate::ground::class_palette(&set.means, &set.mix, |c| class[c as usize]);
            self.palette = Some(palette.into_iter().map(|(_, c)| c).collect());
            self.near_tint = Some(tints);
        }
        self.season_weights = weights;
        self
    }
}

/// Splat weights of a tile: two RGBA8 planes of `(cells + 1)²` corners
/// (side by side in one texture, [`Splat::image`]).
pub struct Splat {
    pub cells: u32,
    pub a: Vec<[u8; 4]>,
    pub b: Vec<[u8; 4]>,
}

/// The two weight images of a tile of `cells`² cells (bytes on the GPU).
pub fn splat_bytes(cells: u64) -> u64 {
    2 * 4 * (cells + 1).pow(2)
}

impl Splat {
    /// The weights as one texture: layers 0 – 3 in its left half, 4 – 7
    /// in its right one (two textures before v-next; the ground's slopes
    /// took the other's place, so the terrain binds no more textures than
    /// WebGL 2 has units for). The shader samples each half between its
    /// outermost texels' centres only, so neither bleeds into the other.
    pub fn image(self) -> Image {
        let size = self.cells + 1;
        let row = size as usize;
        let data: Vec<u8> = (self.a.chunks(row).zip(self.b.chunks(row)))
            .flat_map(|(a, b)| a.iter().chain(b).flatten().copied())
            .collect();
        Image {
            data: Some(data),
            texture_descriptor: TextureDescriptor {
                label: Some("splat weights"),
                size: Extent3d {
                    width: 2 * size,
                    height: size,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: TextureFormat::Rgba8Unorm,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                view_formats: &[],
            },
            sampler: ImageSampler::Descriptor(ImageSamplerDescriptor {
                address_mode_u: ImageAddressMode::ClampToEdge,
                address_mode_v: ImageAddressMode::ClampToEdge,
                mag_filter: ImageFilterMode::Linear,
                min_filter: ImageFilterMode::Linear,
                ..default()
            }),
            asset_usage: RenderAssetUsages::RENDER_WORLD,
            ..default()
        }
    }
}

/// The splat weights of a tile (cell corners, neighbour tiles' cells
/// included so tiles agree on their edges).
pub fn tile_splat(
    pkg: &WorldPackage,
    key: TileKey,
    cells: u32,
    mix: &crate::ground::ClassMix,
) -> Splat {
    tile_splat_on(pkg, key, cells, mix, None)
}

// Use the same ground classes for both the close material weights
// and the distant colour map. Only a multi-tile source can supply a
// neighbour here. A fitted bed always stops short of the border.
fn tile_splat_on(
    pkg: &WorldPackage,
    key: TileKey,
    cells: u32,
    mix: &crate::ground::ClassMix,
    ground: Option<&LandUseTile>,
) -> Splat {
    use ocw_world::looks::ground_map::ground_classes;
    use std::{borrow::Cow, cell::OnceCell};

    let n = i64::from(cells);
    // Only the edge of a neighbour can contribute. A dry edge never
    // needs a scan of all its lakes and rivers. Keep the results for
    // the other texels along a wet edge.
    let neighbours: [_; 9] = std::array::from_fn(|i| {
        let k = TileKey {
            x: key.x + (i % 3) as i32 - 1,
            z: key.z + (i / 3) as i32 - 1,
        };
        let (lu, _) = tile_landuse(pkg, k).filter(|x| x.1 == cells)?;
        let tile = pkg.tiles.get(&k)?;
        let lu = if k == key { ground.unwrap_or(lu) } else { lu };
        Some((tile, lu, OnceCell::new()))
    });
    let class = |c: i64, r: i64| {
        let (dx, dz) = (c.div_euclid(n), r.div_euclid(n));
        let (tile, lu, classes) = neighbours[((dz + 1) * 3 + dx + 1) as usize].as_ref()?;
        let i = (r.rem_euclid(n) * n + c.rem_euclid(n)) as usize;
        if lu.classes[i] != LandClass::Water {
            return Some(lu.classes[i]);
        }
        let of = classes.get_or_init(|| {
            if tile.key != key
                && ground.is_some()
                && let Some(banks) =
                    crate::water::detail::bank_colours(pkg, tile.key, None, lu, cells)
            {
                return Cow::Owned(ground_classes(pkg, tile, &banks, cells).into_owned());
            }
            ground_classes(pkg, tile, lu, cells)
        });
        Some(of[i])
    };
    // The alpine ground above the region's tree line (v6.58).
    let tree_line = ocw_world::flora::FloraRegion::at(pkg.origin.0, pkg.origin.1).tree_line_m();
    let size = f64::from(pkg.tile_size_m);
    let (o, cs) = (key.origin(size), size / f64::from(cells));
    let alpine = |c: i64, r: i64| {
        pkg.height(o[0] + c as f64 * cs, o[1] + r as f64 * cs)
            .map_or(0.0, |h| crate::ground::alpine_share(h, tree_line))
    };
    let (a, b) = crate::ground::splat_corners_alpine(cells as usize, mix, class, alpine);
    Splat { cells, a, b }
}

/// An sRGB RGBA colour map with its mip chain (level 0 first).
pub struct ColourMap {
    pub size: u32,
    pub levels: u32,
    pub data: Vec<u8>,
}

impl ColourMap {
    fn image(self) -> Image {
        Image {
            data: Some(self.data),
            texture_descriptor: TextureDescriptor {
                label: Some("land-use colour map"),
                size: Extent3d {
                    width: self.size,
                    height: self.size,
                    depth_or_array_layers: 1,
                },
                mip_level_count: self.levels,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: TextureFormat::Rgba8UnormSrgb,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                view_formats: &[],
            },
            sampler: ImageSampler::Descriptor(ImageSamplerDescriptor {
                address_mode_u: ImageAddressMode::ClampToEdge,
                address_mode_v: ImageAddressMode::ClampToEdge,
                mag_filter: ImageFilterMode::Linear,
                min_filter: ImageFilterMode::Linear,
                mipmap_filter: ImageFilterMode::Linear,
                anisotropy_clamp: 8,
                ..default()
            }),
            asset_usage: RenderAssetUsages::RENDER_WORLD,
            ..default()
        }
    }
}

fn lin(r: f32, g: f32, b: f32) -> [f32; 4] {
    let c = Color::srgb(r, g, b).to_linear();
    [c.red, c.green, c.blue, 1.0]
}

/// Terrain mesh of a tile, in world coordinates (local metres). With land
/// use the colours come from the colour map and the vertices stay white.
pub fn terrain_arrays(pkg: &WorldPackage, tile: &Tile) -> MeshArrays {
    terrain_arrays_kept(pkg, tile, None)
}

/// [`terrain_arrays`] with only the grid cells whose centre `keep` accepts.
pub fn terrain_arrays_kept(pkg: &WorldPackage, tile: &Tile, keep: Keep) -> MeshArrays {
    let textured = tile_landuse(pkg, tile.key).is_some();
    let n = pkg.samples as usize;
    let s = pkg.spacing_m() as f32;
    let o = tile.key.origin(f64::from(pkg.tile_size_m));
    let h = |i: usize, k: usize| tile.heights[k.min(n - 1) * n + i.min(n - 1)];
    let mut m = MeshArrays::default();
    let grass = lin(0.33, 0.52, 0.25);
    let rock = lin(0.5, 0.48, 0.44);
    for k in 0..n {
        for i in 0..n {
            let (il, ir) = (i.saturating_sub(1), (i + 1).min(n - 1));
            let (ku, kd) = (k.saturating_sub(1), (k + 1).min(n - 1));
            let dx = (h(ir, k) - h(il, k)) / ((ir - il) as f32 * s);
            let dz = (h(i, kd) - h(i, ku)) / ((kd - ku) as f32 * s);
            m.positions.push([
                o[0] as f32 + i as f32 * s,
                h(i, k),
                o[1] as f32 + k as f32 * s,
            ]);
            m.normals
                .push(Vec3::new(-dx, 1.0, -dz).normalize().to_array());
            m.uvs
                .push([i as f32 / (n - 1) as f32, k as f32 / (n - 1) as f32]);
            if textured {
                m.colors.push([1.0; 4]);
                continue;
            }
            let slope = (dx * dx + dz * dz).sqrt();
            let t = ((slope - 0.6) / 0.4).clamp(0.0, 1.0);
            m.colors
                .push(std::array::from_fn(|c| grass[c] + (rock[c] - grass[c]) * t));
        }
    }
    // The geomorph (spec 4.7.4 Q12): each vertex's offset to the far grid's
    // surface (every `far_stride`-th sample, the cells split like the
    // meshes), which the vertex moves to over the last 15 % of the ring's
    // reach.
    let stride = crate::far_terrain::far_stride(pkg);
    for k in 0..n {
        for i in 0..n {
            let d = ocw_world::lod::blend::coarse_delta(&|i, k| h(i, k), n - 1, stride, i, k);
            m.uvs_b.push([d, 0.0]);
        }
    }
    for k in 0..n - 1 {
        for i in 0..n - 1 {
            if !cell_kept(keep, o, f64::from(s), i, k) {
                continue;
            }
            let v = |i: usize, k: usize| (k * n + i) as u32;
            let (a, b, c, d) = (v(i, k), v(i + 1, k), v(i, k + 1), v(i + 1, k + 1));
            m.indices.extend([a, c, b, b, c, d]);
        }
    }
    m
}

/// Whether grid cell (i, k) of a tile at `o` with spacing `s` is drawn.
fn cell_kept(keep: Keep, o: [f64; 2], s: f64, i: usize, k: usize) -> bool {
    keep.is_none_or(|f| f([o[0] + (i as f64 + 0.5) * s, o[1] + (k as f64 + 0.5) * s]))
}

/// The ground as a tile draws it: the heights of its terrain mesh
/// ([`terrain_arrays_kept`]'s `n × n` grid, after the renderer changed it –
/// the terrain lowered under the junction surfaces), triangulated like the
/// mesh (cells split along (i+1, k)–(i, k+1)); outside the tile, or
/// without the mesh, the package's terrain triangulated the same way
/// ([`WorldPackage::surface_height`]). What lies on the ground – the
/// fields' stands – takes its heights from here, so it lies on the drawn
/// terrain rather than on the bilinear [`WorldPackage::height`], which
/// differs from it by up to the cell's twist (metres on terrace edges).
pub struct TileGround<'a> {
    pkg: &'a WorldPackage,
    /// The tile's terrain mesh (its grid's vertices) and its origin.
    mesh: Option<(&'a MeshArrays, [f64; 2])>,
    bed: Option<&'a ocw_world::water_detail::WaterTile>,
}

impl<'a> TileGround<'a> {
    /// The ground of tile `key` drawn as `mesh` (its vertices are the
    /// tile's terrain grid; `None`: the package's terrain).
    pub fn new(pkg: &'a WorldPackage, key: TileKey, mesh: Option<&'a MeshArrays>) -> Self {
        let n = pkg.samples as usize;
        let bed = mesh
            .filter(|m| m.positions.len() > n * n)
            .and_then(|_| ocw_world::water_detail::WaterTile::of(pkg, key));
        let mesh = mesh
            .filter(|m| n >= 2 && (m.positions.len() == n * n || bed.is_some()))
            .map(|m| (m, key.origin(f64::from(pkg.tile_size_m))));
        Self { pkg, mesh, bed }
    }

    /// Only add bank detail where the drawn terrain includes the new bed.
    pub(crate) fn banks(&self) -> Option<&'a ocw_world::water_detail::WaterTile> {
        self.bed.filter(|_| crate::water::detail::banks_enabled())
    }

    /// Whether detailed water stands within `r` metres of local (x, z).
    pub(crate) fn wet(&self, x: f64, z: f64, r: f32) -> bool {
        self.bed.zip(self.mesh).is_some_and(|(t, (_, o))| {
            t.wet(self.pkg.samples, (x - o[0]) as f32, (z - o[1]) as f32, r)
        })
    }

    /// The drawn ground's height at local (x, z).
    pub fn height(&self, x: f64, z: f64) -> Option<f64> {
        let Some((m, o)) = self.mesh else {
            return self.pkg.surface_height(x, z);
        };
        let n = self.pkg.samples as usize;
        let s = self.pkg.spacing_m();
        if let Some(v) = self
            .bed
            .and_then(|t| t.sample(n, (x - o[0]) as f32, (z - o[1]) as f32))
        {
            return Some(f64::from(v.bed));
        }
        let (fx, fz) = ((x - o[0]) / s, (z - o[1]) / s);
        let last = (n - 1) as f64;
        if !(0.0..=last).contains(&fx) || !(0.0..=last).contains(&fz) {
            return self.pkg.surface_height(x, z);
        }
        let (i, k) = ((fx as usize).min(n - 2), (fz as usize).min(n - 2));
        let (tx, tz) = (fx - i as f64, fz - k as f64);
        let h = |i: usize, k: usize| f64::from(m.positions[k * n + i][1]);
        let (h00, h10, h01, h11) = (h(i, k), h(i + 1, k), h(i, k + 1), h(i + 1, k + 1));
        Some(if tx + tz <= 1.0 {
            h00 + tx * (h10 - h00) + tz * (h01 - h00)
        } else {
            h11 + (1.0 - tx) * (h01 - h11) + (1.0 - tz) * (h10 - h11)
        })
    }

    /// The lowest drawn ground under a foot of radius `r` at local (x, z)
    /// (its centre and eight points round its rim): a trunk or a pole
    /// standing there with its base this low reaches the ground all round,
    /// also on a slope or a terrace edge.
    pub fn foot(&self, x: f64, z: f64, r: f64) -> Option<f64> {
        let mut low = self.height(x, z)?;
        for k in 0..8 {
            let a = f64::from(k) * std::f64::consts::FRAC_PI_4;
            if let Some(h) = self.height(x + r * a.cos(), z + r * a.sin()) {
                low = low.min(h);
            }
        }
        Some(low)
    }
}

/// Road surface strips with kerbs, sidewalks, shoulders and plain skirts
/// (no terrain), in world coordinates (spec §14 Phase 8 T5,
/// [`crate::road_mesh`]).
pub fn road_arrays(strips: &[RoadStrip]) -> MeshArrays {
    let style = ocw_world::road_dress::MarkingStyle::default();
    crate::road_mesh::road_meshes(
        strips,
        &crate::road_mesh::RoadContext {
            colours: None,
            ground: &|_, _| None,
            deck: &|_| false,
            style: &style,
            dead_ends: &[],
            clip: None,
            passages: None,
        },
    )
    .roads
}

/// The open and gallery stretches of the tunnels in a tile (spec 3.2) for a
/// world without junctions; with them they are part of the shaped tile
/// ([`crate::junction_mesh::ShapedTile::with_tunnels`]): road strips like
/// any other, the same meshes and materials as the road they continue (the
/// tunnel drawing adds only the gallery's structure).
fn tunnel_road_meshes(
    pkg: &WorldPackage,
    tile: &Tile,
    ctx: &crate::road_mesh::RoadContext<'_>,
) -> Option<crate::road_mesh::RoadMeshes> {
    let open = ocw_world::tunnels::surface_strips(
        pkg.graph.as_ref()?,
        pkg.look.tunnels.as_ref()?,
        tile.key,
        f64::from(pkg.tile_size_m),
        &tile.roads,
    );
    if open.is_empty() {
        return None;
    }
    let mut m = crate::road_mesh::road_meshes(&open, ctx);
    let open: Vec<(usize, RoadStrip)> = open.into_iter().map(|s| (0, s)).collect();
    let near = crate::road_mesh::meeting(&open, &tile.roads);
    let open: Vec<RoadStrip> = open.into_iter().map(|o| o.1).collect();
    crate::road_mesh::open_joints(&mut m.roads, &open, &near, ctx);
    Some(m)
}

/// The road meshes of a tile of `pkg`: the terrain beside the roads from
/// the package (the shoulders blend into it), no skirts on bridge decks;
/// with `junctions`, the junction surfaces of spec §4.8.8 (J1,
/// [`crate::junction_mesh`]), else the strips as the package has them.
pub fn tile_road_meshes(
    pkg: &WorldPackage,
    tile: &Tile,
    bridges: &[&ocw_world::bridges::Bridge],
    colours: Option<&[[f32; 3]]>,
    junctions: Option<&crate::junction_mesh::PackageJunctions>,
) -> crate::road_mesh::RoadMeshes {
    tile_road_meshes_as(pkg, tile, bridges, colours, junctions, true)
}

/// [`tile_road_meshes`]; without `settle` the near roads as if every maker
/// drew its own ground: what the measure of holes compares with
/// ([`crate::road_holes::PackageHoles::opened`]).
pub(crate) fn tile_road_meshes_as(
    pkg: &WorldPackage,
    tile: &Tile,
    bridges: &[&ocw_world::bridges::Bridge],
    colours: Option<&[[f32; 3]]>,
    junctions: Option<&crate::junction_mesh::PackageJunctions>,
    settle: bool,
) -> crate::road_mesh::RoadMeshes {
    let style = crate::road_style::style_for(pkg.time_zone.as_deref());
    let ground = |x: f32, z: f32| {
        pkg.surface_height(f64::from(x), f64::from(z))
            .map(|h| h as f32)
    };
    let deck = |p: [f32; 3]| crate::bridges::on_deck(bridges, p);
    // The dead ends the tile's strips may end at (spec 4.4 *Dead ends*).
    let dead_ends = pkg.graph.as_ref().map_or_else(Vec::new, |g| {
        crate::road_ends::tile_dead_ends(g, tile.key, f64::from(pkg.tile_size_m))
    });
    let passages =
        junctions.and_then(|pj| crate::passages::TilePassages::of_tile(pkg, pj, tile.key));
    let ctx = crate::road_mesh::RoadContext {
        colours,
        ground: &ground,
        deck: &deck,
        style,
        dead_ends: &dead_ends,
        clip: None,
        passages: passages.as_ref(),
    };
    match (junctions, pkg.graph.as_ref()) {
        (Some(pj), Some(g)) => {
            let shaped = crate::junction_mesh::shape_tile(
                g,
                pj,
                tile.key,
                f64::from(pkg.tile_size_m),
                &tile.roads,
                style,
            )
            .with_tunnels(
                pj,
                tile.key,
                f64::from(pkg.tile_size_m),
                &tile.roads,
                pkg.look.tunnels.as_ref(),
            );
            // (The far roads, too: what looks at every maker's own ground
            // looks near.)
            crate::junction_mesh::shaped_meshes_as(&shaped, &ctx, settle, settle)
        }
        _ => {
            let mut meshes = crate::road_mesh::road_meshes(&tile.roads, &ctx);
            if let Some(m) = tunnel_road_meshes(pkg, tile, &ctx) {
                meshes.append(m);
            }
            // Without junctions or a road graph nobody knows which way is
            // the bigger one: the near roads are not cut, and the far ones
            // stay what the near ones are.
            meshes.make_far(&[], &[]);
            meshes
        }
    }
}

use ocw_world::trees::hash;

pub use ocw_world::looks::ground_map::{COLOUR_MAP_CANOPY, SatelliteMap, land_colour};
pub use ocw_world::looks::surfaces::road_colour;

/// Crown of a package tree (scale 1): bottom, tip and radius in metres.
pub(crate) const CROWN: (f32, f32, f32) = (1.8, 9.0, 2.2);

/// Where a tree stands (foot of the trunk) and its scale.
pub type TreeSite = (Vec3, f32);

pub use ocw_world::trees::{TRUNK_RADIUS_M, blocked_cells, tile_landuse, tree_density};

/// Tree meshes (trunk and cone crown, crown shades varying per tree).
pub fn tree_arrays(sites: &[TreeSite]) -> MeshArrays {
    let classed: Vec<(TreeSite, Option<LandClass>)> = sites.iter().map(|&s| (s, None)).collect();
    seasonal_tree_arrays(None, &classed, None)
}

/// A ring-built tree part: rings of (height, radius) around `base`
/// (scale `s`), closed by apexes where the radius is 0; normals from the
/// part's centre at `centre_y` (squashed by `flat`: 1 a sphere, larger
/// a cone); uv.x the height above the foot (the sway).
#[allow(clippy::too_many_arguments)]
fn ring_part(
    m: &mut MeshArrays,
    base: Vec3,
    s: f32,
    rings: &[(f32, f32)],
    seg: u32,
    colour: [f32; 4],
    centre_y: f32,
    flat: f32,
    turn: f32,
) {
    let mut prev: Option<(u32, bool)> = None;
    for &(y, r) in rings {
        let b = m.positions.len() as u32;
        let apex = r <= 1e-4;
        let n = if apex { 1 } else { seg };
        for j in 0..n {
            let a = turn + j as f32 / seg as f32 * std::f32::consts::TAU;
            let (cx, cz) = if apex { (0.0, 0.0) } else { (a.cos(), a.sin()) };
            m.positions
                .push((base + Vec3::new(r * cx, y, r * cz) * s).to_array());
            m.uvs.push([y * s, 0.0]);
            let nrm = if apex {
                Vec3::new(0.0, (y - centre_y).signum(), 0.0)
            } else {
                Vec3::new(cx, (y - centre_y) * flat / r.max(0.3), cz).normalize_or(Vec3::Y)
            };
            m.normals.push(nrm.to_array());
            m.colors.push(colour);
        }
        if let Some((pb, papex)) = prev {
            match (papex, apex) {
                (true, true) => {}
                // The winding of the conifers' cones (ring, apex, next).
                (true, false) => {
                    for j in 0..seg {
                        m.indices.extend([pb, b + j, b + (j + 1) % seg]);
                    }
                }
                (false, true) => {
                    for j in 0..seg {
                        m.indices.extend([pb + j, b, pb + (j + 1) % seg]);
                    }
                }
                (false, false) => {
                    for j in 0..seg {
                        let (a0, a1) = (pb + j, pb + (j + 1) % seg);
                        let (b0, b1) = (b + j, b + (j + 1) % seg);
                        m.indices.extend([a0, b0, a1, a1, b0, b1]);
                    }
                }
            }
        }
        prev = Some((b, apex));
    }
}

/// A thin branch: a cone from `from` to `to` (package metres).
fn branch(m: &mut MeshArrays, from: Vec3, to: Vec3, radius: f32, foot_y: f32, colour: [f32; 4]) {
    let d = (to - from).normalize_or(Vec3::Y);
    let u = d.any_orthonormal_vector();
    let v = u.cross(d);
    let b = m.positions.len() as u32;
    let seg = 3u32;
    for j in 0..seg {
        let a = j as f32 / seg as f32 * std::f32::consts::TAU;
        let off = u * a.cos() + v * a.sin();
        m.positions.push((from + off * radius).to_array());
        m.uvs.push([from.y - foot_y, 0.0]);
        m.normals.push(off.to_array());
        m.colors.push(colour);
    }
    m.positions.push(to.to_array());
    m.uvs.push([to.y - foot_y, 0.0]);
    m.normals.push(d.to_array());
    m.colors.push(colour);
    for j in 0..seg {
        m.indices.extend([b + j, b + seg, b + (j + 1) % seg]);
    }
}

/// Tree meshes with the season (spec §14 Phase 9, S8): each tree's leaf
/// type – measured by the package (`ocw_world::trees::measured_leaf`, the
/// T3 hook) or the region's mix by land class and altitude – and its
/// leaves on the world date: conifers as green cones, deciduous trees with
/// round crowns that leaf out, green, colour and go bare (branches), larches
/// as light cones turning golden and bare. Without a season every tree is
/// a conifer, as before.
pub fn seasonal_tree_arrays(
    pkg: Option<&WorldPackage>,
    sites: &[(TreeSite, Option<LandClass>)],
    season: Option<&ocw_sky::season::SeasonDay>,
) -> MeshArrays {
    use ocw_sky::season::LeafType;
    let mut m = MeshArrays::default();
    let rgba = |c: [f32; 3]| [c[0], c[1], c[2], 1.0];
    let twig = rgba(crate::season::twig());
    let crowns = [
        lin(0.13, 0.33, 0.15),
        lin(0.11, 0.28, 0.13),
        lin(0.17, 0.36, 0.14),
        lin(0.20, 0.38, 0.17),
    ];
    let trunk = rgba(crate::flora::bark_colour(
        ocw_world::flora::Species::Unknown,
    ));
    for &((base, s), class) in sites {
        let bits = (i64::from(base.x.to_bits()), i64::from(base.z.to_bits()));
        let pick = hash(bits.0, bits.1, 11);
        let crown = crowns[((pick * crowns.len() as f32) as usize).min(crowns.len() - 1)];
        let alt = f64::from(base.y);
        let leaf = match season {
            Some(day) => day.climate.trees.leaf_type(
                crate::season::tree_setting(class),
                alt,
                crate::season::measured(pkg.and_then(|p| {
                    ocw_world::trees::measured_leaf(p, f64::from(base.x), f64::from(base.z))
                })),
                hash(bits.0, bits.1, 13),
            ),
            None => LeafType::Evergreen,
        };
        // The trunk and, for conifers, the cone crown (as before the
        // seasons).
        let conifer = leaf == LeafType::Evergreen || season.is_none();
        let trunk_top = if conifer { 2.2 } else { 2.6 };
        let mut parts = vec![(0.0, trunk_top, TRUNK_RADIUS_M as f32, trunk, 5u32)];
        if conifer {
            parts.push((CROWN.0, CROWN.1, CROWN.2, crown, 7));
        }
        for (y0, y1, r, colour, seg) in parts {
            let b = m.positions.len() as u32;
            for j in 0..seg {
                let a = j as f32 / seg as f32 * std::f32::consts::TAU;
                m.positions
                    .push((base + Vec3::new(r * a.cos(), y0, r * a.sin()) * s).to_array());
                // The height above the foot: the trees sway with it.
                m.uvs.push([y0 * s, 0.0]);
                m.normals.push(
                    Vec3::new(a.cos(), r / (y1 - y0), a.sin())
                        .normalize()
                        .to_array(),
                );
                m.colors.push(colour);
            }
            m.positions.push((base + Vec3::Y * y1 * s).to_array());
            m.uvs.push([y1 * s, 0.0]);
            m.normals.push([0.0, 1.0, 0.0]);
            m.colors.push(colour);
            for j in 0..seg {
                m.indices.extend([b + j, b + seg, b + (j + 1) % seg]);
            }
        }
        let Some(day) = season.filter(|_| !conifer) else {
            continue;
        };
        let jitter = hash(bits.0, bits.1, 14) * 2.0 - 1.0;
        let f = day.foliage(leaf, alt, jitter);
        let colour = rgba(crate::season::tree_colour(
            leaf,
            &f,
            pick,
            hash(bits.0, bits.1, 15),
        ));
        let turn = pick * std::f32::consts::TAU;
        if leaf == LeafType::Larch {
            // A slim light cone; bare: a thin twiggy one.
            let (k, c) = if f.leaves < 0.12 {
                (0.5, twig)
            } else {
                (0.6 + 0.4 * f.leaves, colour)
            };
            let (y0, y1) = (1.6, 9.6);
            let r = 1.9 * k;
            let b = m.positions.len() as u32;
            let seg = 7u32;
            for j in 0..seg {
                let a = turn + j as f32 / seg as f32 * std::f32::consts::TAU;
                m.positions
                    .push((base + Vec3::new(r * a.cos(), y0, r * a.sin()) * s).to_array());
                m.uvs.push([y0 * s, 0.0]);
                m.normals.push(
                    Vec3::new(a.cos(), r / (y1 - y0), a.sin())
                        .normalize()
                        .to_array(),
                );
                m.colors.push(c);
            }
            m.positions.push((base + Vec3::Y * y1 * s).to_array());
            m.uvs.push([y1 * s, 0.0]);
            m.normals.push([0.0, 1.0, 0.0]);
            m.colors.push(c);
            for j in 0..seg {
                m.indices.extend([b + j, b + seg, b + (j + 1) % seg]);
            }
            continue;
        }
        // A deciduous tree: a round crown that grows with the leaves;
        // bare (and while it is thin) its branches show.
        if f.leaves < 0.5 {
            let from = base + Vec3::Y * 2.3 * s;
            // Branches leaving the trunk at different heights, spreading
            // out and up (not a broom from one point).
            for k in 0..6 {
                let a = turn + k as f32 * 2.4;
                let h = 2.2 + 0.75 * k as f32;
                let reach = 2.2 - 0.22 * k as f32;
                let start = base + Vec3::Y * h * s;
                let to = base + Vec3::new(reach * a.cos(), h + 2.4, reach * a.sin()) * s;
                branch(
                    &mut m,
                    start,
                    to,
                    (0.12 - 0.012 * k as f32) * s,
                    base.y,
                    twig,
                );
            }
            branch(
                &mut m,
                from,
                base + Vec3::Y * 7.8 * s,
                0.13 * s,
                base.y,
                twig,
            );
        }
        if f.leaves >= 0.12 {
            let k = 0.55 + 0.45 * f.leaves;
            let c = DECIDUOUS_CENTRE;
            let rings: Vec<(f32, f32)> = DECIDUOUS_CROWN
                .iter()
                .map(|&(y, r)| (c + (y - c) * k, r * k))
                .collect();
            ring_part(&mut m, base, s, &rings, 7, colour, c, 1.0, turn);
        }
    }
    m
}

/// The round crown of a deciduous tree at scale 1 in full leaf: rings of
/// (height, radius) from the bottom apex to the top one (m).
pub(crate) const DECIDUOUS_CROWN: [(f32, f32); 6] = [
    (2.0, 0.0),
    (2.6, 1.9),
    (4.2, 2.7),
    (5.9, 2.5),
    (7.2, 1.5),
    (7.9, 0.0),
];
/// The crown's centre height (m): it shrinks towards it while the leaves
/// come or go.
pub(crate) const DECIDUOUS_CENTRE: f32 = 4.9;

/// Where the trees of a tile stand: from the land use if the package has
/// it, else provisional patches ([`ocw_world::trees::tree_sites`]).
pub fn tree_sites(pkg: &WorldPackage, tile: &Tile) -> Vec<TreeSite> {
    ocw_world::trees::tree_sites(pkg, tile)
        .into_iter()
        .map(|(p, s)| (Vec3::from_array(p), s))
        .collect()
}

/// Trees by land use ([`ocw_world::trees::landuse_tree_sites`]).
pub fn landuse_tree_sites(
    pkg: &WorldPackage,
    tile: &Tile,
    lu: &LandUseTile,
    cells: u32,
) -> Vec<TreeSite> {
    ocw_world::trees::landuse_tree_sites(pkg, tile, lu, cells)
        .into_iter()
        .map(|(p, s)| (Vec3::from_array(p), s))
        .collect()
}

/// Colour map of a tile: one texel per land-use cell, the class colour
/// turning to rock on steep slopes, with a little per-texel and per-patch
/// noise; plus its mip chain (box filtered).
pub fn colour_map(pkg: &WorldPackage, tile: &Tile, lu: &LandUseTile, cells: u32) -> ColourMap {
    colour_map_with(pkg, tile, lu, cells, None)
}

/// [`colour_map`] with the class colours of `palette` (sRGB by class code;
/// the materials' mean colours, so the far ground matches the near).
pub fn colour_map_with(
    pkg: &WorldPackage,
    tile: &Tile,
    lu: &LandUseTile,
    cells: u32,
    palette: Option<&[[f32; 3]]>,
) -> ColourMap {
    colour_map_seasonal(pkg, tile, lu, cells, palette, None, None)
}

/// [`colour_map_with`] with the tile's seasonal satellite colour laid over
/// the class colours ([`crate::region_look::far_colour`]), and the meadows
/// and fields in the colours of the `season` at each cell's altitude
/// (spec §14 Phase 9, S8; [`crate::season::ground_colour`]). The snow is
/// the terrain shader's (it lies on these tiles near and far).
pub fn colour_map_seasonal(
    pkg: &WorldPackage,
    tile: &Tile,
    lu: &LandUseTile,
    cells: u32,
    palette: Option<&[[f32; 3]]>,
    satellite: Option<&SatelliteMap>,
    season: Option<&ocw_sky::season::SeasonDay>,
) -> ColourMap {
    let colours = ocw_world::looks::ground_map::GroundColours::new(
        pkg, tile, lu, cells, palette, satellite, season,
    );
    terrain_map(tile, cells, colours, false)
}

// On the untextured path the shader never paints crops and there is no
// layer texture. Use the spare alpha for crown cover. No extra textures
// or vertex attributes, and keep the crop data for textured terrain.
fn terrain_map(
    tile: &Tile,
    cells: u32,
    mut colours: ocw_world::looks::ground_map::GroundColours<'_>,
    cover_alpha: bool,
) -> ColourMap {
    let n = cells as usize;
    let mut level0 = Vec::with_capacity(n * n * 4);
    for r in 0..n {
        for c in 0..n {
            let (colour, crop, trees) = colours.cell_with_cover(c, r);
            let alpha = if cover_alpha {
                (trees * 255.0).round() as u8
            } else {
                crop
            };
            let (gc, gr) = (
                i64::from(tile.key.x) * n as i64 + c as i64,
                i64::from(tile.key.z) * n as i64 + r as i64,
            );
            let shade = 0.93
                + 0.1 * hash(gc, gr, 21)
                + 0.08 * (hash(gc.div_euclid(6), gr.div_euclid(6), 22) - 0.5);
            for ch in colour {
                level0.push(((ch * shade).clamp(0.0, 1.0) * 255.0).round() as u8);
            }
            level0.push(alpha);
        }
    }
    let mut data = level0.clone();
    let (mut prev, mut w, mut levels) = (level0, n, 1);
    while w > 1 {
        let nw = (w / 2).max(1);
        let mut next = Vec::with_capacity(nw * nw * 4);
        for r in 0..nw {
            for c in 0..nw {
                for ch in 0..4 {
                    let at = |rr: usize, cc: usize| {
                        u32::from(prev[(rr.min(w - 1) * w + cc.min(w - 1)) * 4 + ch])
                    };
                    let sum = at(2 * r, 2 * c)
                        + at(2 * r, 2 * c + 1)
                        + at(2 * r + 1, 2 * c)
                        + at(2 * r + 1, 2 * c + 1);
                    next.push(((sum + 2) / 4) as u8);
                }
            }
        }
        data.extend_from_slice(&next);
        prev = next;
        w = nw;
        levels += 1;
    }
    ColourMap {
        size: cells,
        levels,
        data,
    }
}

/// Flat water surfaces: a quad over every terrain grid cell whose four
/// corners have a water level (the terrain is carved below it, and fitted
/// to the outline along the shore: the shore is where the drawn terrain
/// rises through the water). Each vertex carries the water's depth there
/// (below 0 where the land is above the water) and its kind, the sea where
/// the level is 0 m (or lowered from it under a road) (`water::KIND_*`, `uv`).
pub fn water_arrays(pkg: &WorldPackage, tile: &Tile, lu: &LandUseTile) -> MeshArrays {
    water_arrays_kept(pkg, tile, lu, None)
}

/// [`water_arrays`] on the cells `keep` accepts.
pub fn water_arrays_kept(
    pkg: &WorldPackage,
    tile: &Tile,
    lu: &LandUseTile,
    keep: Keep,
) -> MeshArrays {
    water_arrays_except(pkg, tile, lu, keep, None)
}

fn water_arrays_except(
    pkg: &WorldPackage,
    tile: &Tile,
    lu: &LandUseTile,
    keep: Keep,
    detail: Option<&ocw_world::water_detail::WaterTile>,
) -> MeshArrays {
    let mut m = MeshArrays::default();
    if lu.water.is_empty() {
        return m;
    }
    let n = pkg.samples as usize;
    let s = pkg.spacing_m() as f32;
    let o = tile.key.origin(f64::from(pkg.tile_size_m));
    let colour = ocw_world::looks::surfaces::water_colour();
    let mut vertex = vec![u32::MAX; n * n];
    // The sea lies at 0 m, and lower only where it gives way to a road
    // (spec 4.8.6 *Rule: nothing obstructs the road*).
    let sea = lu.water.iter().any(|w| w.1 == 0.0);
    for &(idx, level) in &lu.water {
        let (i, k) = (idx as usize % n, idx as usize / n);
        vertex[idx as usize] = m.positions.len() as u32;
        m.positions.push([
            o[0] as f32 + i as f32 * s,
            level,
            o[1] as f32 + k as f32 * s,
        ]);
        m.normals.push([0.0, 1.0, 0.0]);
        m.colors.push(colour);
        let depth = tile.heights.get(idx as usize).map_or(1.0, |h| level - h);
        let kind = if sea && level <= 0.0 {
            crate::water::KIND_SEA
        } else {
            crate::water::KIND_LAKE
        };
        m.uvs.push([depth, kind]);
    }
    for k in 0..n - 1 {
        for i in 0..n - 1 {
            let (a, b, c, d) = (
                vertex[k * n + i],
                vertex[k * n + i + 1],
                vertex[(k + 1) * n + i],
                vertex[(k + 1) * n + i + 1],
            );
            if [a, b, c, d].contains(&u32::MAX)
                || !cell_kept(keep, o, f64::from(s), i, k)
                || detail
                    .and_then(|w| w.cells.get(&((k * (n - 1) + i) as u32)))
                    .is_some_and(|c| c.replace_area)
            {
                continue;
            }
            m.indices.extend([a, c, b, b, c, d]);
        }
    }
    m
}

/// The buildings as camera-solid prisms: the footprint up to the top of
/// each house (ridge, spire or parapet, `houses`).
pub fn building_footprints(
    buildings: &[Building],
    specs: &crate::houses::TileSpecs,
) -> SolidFootprints {
    SolidFootprints::new(
        buildings
            .iter()
            .enumerate()
            .map(|(i, b)| (b.outline.clone(), specs.top(i))),
    )
}

/// The terrain mesh of a tile as drawn: J1 packages have it lowered under
/// the junction surfaces at load; a J2 package has it settled (section
/// `JNCT`, spec §4.8.8).
pub fn drawn_terrain(
    pkg: &WorldPackage,
    key: TileKey,
    tile: &Tile,
    keep: Keep,
    junctions: Option<&crate::junction_mesh::PackageJunctions>,
) -> MeshArrays {
    let mut terrain = terrain_arrays_kept(pkg, tile, keep);
    let grid = crate::junction_mesh::TerrainGrid {
        origin: key.origin(f64::from(pkg.tile_size_m)),
        spacing: pkg.spacing_m(),
        n: pkg.samples as usize,
    };
    if let (Some(pj), Some(g)) = (junctions.filter(|pj| !pj.settled), pkg.graph.as_ref()) {
        let patches = crate::junction_mesh::patches_near(g, pj, key);
        crate::junction_mesh::lower_terrain(&mut terrain, g, &patches, grid);
    }
    // Under the drawn places (W2c (2b-4)): their field, not settled in the
    // package.
    if let (Some(pj), Some(g)) = (junctions, pkg.graph.as_ref())
        && pj.set.has_places()
    {
        let places = pj.place_surfaces_near(g, key);
        crate::place_mesh::lower_terrain_places(&mut terrain, &places, grid);
    }
    terrain
}

/// Whether buildings are drawn on their sites (spec 4.8.11); the
/// environment variable `OCW_HOUSE_SITES=0` draws them as before (for
/// before / after pictures).
pub fn house_sites_on() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::env::var("OCW_HOUSE_SITES").map_or(true, |v| v != "0" && v != "off")
    });
    *ON
}

/// The looks of a tile's buildings on their sites (spec 4.8.11): the
/// ground as drawn (`ground`) and the nearest roads of the tile's road
/// space.
pub fn tile_house_specs(
    pkg: &WorldPackage,
    key: TileKey,
    buildings: &[Building],
    roofs: &[Option<ocw_world::look::RoofColour>],
    look: &crate::house_style::HouseLook,
    ground: &TileGround,
) -> crate::houses::TileSpecs {
    let space = ocw_world::road_clear::RoadSpace::for_tile(pkg, key);
    let height = |x: f32, z: f32| ground.height(f64::from(x), f64::from(z)).map(|h| h as f32);
    let road = |p: [f32; 2]| {
        space
            .nearest([f64::from(p[0]), f64::from(p[1])])
            .map(|(c, d)| ([c[0] as f32, c[1] as f32], d as f32))
    };
    let src = crate::house_site::SiteSource {
        ground: &height,
        road: &road,
    };
    crate::houses::house_specs_sited(pkg, buildings, roofs, look, Some(&src))
}

pub fn build_tile_meshes(pkg: &WorldPackage, key: TileKey) -> Option<TileMeshes> {
    build_tile_meshes_kept(pkg, key, None)
}

/// [`build_tile_meshes`] with only the ground `keep` accepts (package
/// metres): terrain and water cells by their centre, trees by their foot,
/// buildings by the centroid of their outline. Road strips are always
/// drawn (the builder cuts them at the package's border).
pub fn build_tile_meshes_kept(pkg: &WorldPackage, key: TileKey, keep: Keep) -> Option<TileMeshes> {
    build_tile_meshes_look(pkg, key, keep, &TileLook::default())
}

/// [`build_tile_meshes_kept`] for a [`TileLook`] (the junction surfaces
/// made for this call; resident packages keep theirs,
/// [`build_tile_meshes_with`]).
pub fn build_tile_meshes_look(
    pkg: &WorldPackage,
    key: TileKey,
    keep: Keep,
    look: &TileLook,
) -> Option<TileMeshes> {
    let junctions = crate::junction_mesh::PackageJunctions::new(pkg);
    build_tile_meshes_with(pkg, key, keep, look, junctions.as_ref())
}

/// [`build_tile_meshes_look`] with the package's junction surfaces
/// (`None`: none, the strips as the package has them).
pub fn build_tile_meshes_with(
    pkg: &WorldPackage,
    key: TileKey,
    keep: Keep,
    look: &TileLook,
    junctions: Option<&crate::junction_mesh::PackageJunctions>,
) -> Option<TileMeshes> {
    build_with_water(pkg, key, keep, look, junctions, WaterPass::Ride(None))
}

enum WaterPass<'a> {
    Ride(Option<&'a mut Vec<edges::Edge>>),
    #[cfg(not(target_arch = "wasm32"))]
    Inspect,
}

/// Inspect the source crossing before the compatibility correction used
/// when riding older tiles. Otherwise a faulty build could pass the road
/// sweep solely because the renderer hid a stream below the pavement.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn build_tile_for_clearance(
    pkg: &WorldPackage,
    key: TileKey,
    junctions: Option<&crate::junction_mesh::PackageJunctions>,
) -> Option<TileMeshes> {
    build_with_water(
        pkg,
        key,
        None,
        &TileLook::default(),
        junctions,
        WaterPass::Inspect,
    )
}

fn build_with_water(
    pkg: &WorldPackage,
    key: TileKey,
    keep: Keep,
    look: &TileLook,
    junctions: Option<&crate::junction_mesh::PackageJunctions>,
    water: WaterPass<'_>,
) -> Option<TileMeshes> {
    crate::turns::at_once(async {
        let turn = Turn::none();
        let roads = tile_road_part(pkg, key, keep, look, junctions, &turn, water).await?;
        build_tile_on_roads(pkg, key, keep, look, roads, &turn).await
    })
}

/// What of a tile is made with the junction surfaces: its first half.
pub(crate) struct TileRoadPart {
    roads: crate::road_mesh::RoadMeshes,
    ribbons: MeshArrays,
    stream_joins: Vec<crate::water::Join>,
    detail: Option<std::sync::Arc<ocw_world::water_detail::WaterTile>>,
    walls: MeshArrays,
    terrain: MeshArrays,
    lamps: crate::street_lamps::TileLamps,
    bridges: MeshArrays,
}

/// A tile's roads and what fits itself to them (the ground, the lamps, the
/// bridges): all that asks for a junction surface. They are let go after
/// it, before the houses and plants are made ([`build_tile`]): in a town
/// both take as much as the tile itself (spec 10G *Where a phone's memory
/// goes*). Between two parts it may pause for the frames ([`crate::turns`];
/// the browser's one thread).
async fn tile_road_part(
    pkg: &WorldPackage,
    key: TileKey,
    keep: Keep<'_>,
    look: &TileLook,
    junctions: Option<&crate::junction_mesh::PackageJunctions>,
    turn: &Turn,
    water: WaterPass<'_>,
) -> Option<TileRoadPart> {
    let tile = pkg.tiles.get(&key)?;
    let near = crate::bridges::bridges_near(pkg, key);
    let own = crate::bridges::own_bridges(pkg, key, keep);
    let mut roads = tile_road_meshes(pkg, tile, &near, look.road_colours.as_deref(), junctions);
    turn.pause().await;
    // Fit to the actual pavement before the phone path packs its arrays.
    let terrain = drawn_terrain(pkg, key, tile, keep, junctions);
    turn.pause().await;
    let detail = crate::water::detail::active(pkg, key, keep, &terrain);
    let ground = |x: f64, z: f64| pkg.surface_height(x, z);
    let (ribbons, stream_joins) = match water {
        WaterPass::Ride(pending) => {
            let (mut m, joins) = crate::water::draped_with_joins(
                pkg,
                key,
                keep,
                &ground,
                detail.as_deref(),
                pending.map(|edges| (&roads.roads, edges)),
            );
            turn.pause().await;
            if !m.indices.is_empty() && !roads.roads.indices.is_empty() {
                crate::water::fit_crossings(&mut m, &roads.roads, Some(pkg));
                crate::water::fade_ends(&mut m, pkg, key);
                turn.pause().await;
            }
            (m, joins)
        }
        #[cfg(not(target_arch = "wasm32"))]
        WaterPass::Inspect => (
            crate::water::ribbon_arrays_except(pkg, key, keep, &ground, detail.as_deref()),
            Vec::new(),
        ),
    };
    let walls = {
        use ocw_world::looks::wall_look::{Stand, WallLooks};
        let looks = WallLooks::of_tile(pkg, key, &near);
        let at = |p: [f32; 3]| looks.at(p, Stand::Road);
        crate::road_walls::paint_far(&mut roads.far, &at);
        crate::road_walls::take(&mut roads.roads, &at)
    };
    for m in [&mut roads.roads, &mut roads.overlays, &mut roads.far] {
        m.shrink_to_fit();
        if look.lean {
            m.pack_road();
        }
    }
    turn.pause().await;
    // The lamps stand on the ground as drawn (spec 4.6.1).
    let ground = TileGround::new(pkg, key, Some(&terrain));
    let lamps = crate::street_lamps::tile_lamps(pkg, key, keep, &ground, junctions);
    turn.pause().await;
    // Each deck settled under the road surfaces drawn on it (no concrete
    // on a road, 2026-12-21).
    let bridges = crate::bridges::tile_bridge_arrays(pkg, junctions, key, &own);
    Some(TileRoadPart {
        roads,
        ribbons,
        stream_joins,
        detail,
        walls,
        terrain,
        lamps,
        bridges,
    })
}

/// The rest of a tile, on its roads and ground (with pauses like
/// [`tile_road_part`]).
async fn build_tile_on_roads(
    pkg: &WorldPackage,
    key: TileKey,
    keep: Keep<'_>,
    look: &TileLook,
    part: TileRoadPart,
    turn: &Turn,
) -> Option<TileMeshes> {
    let TileRoadPart {
        roads,
        mut ribbons,
        stream_joins,
        detail,
        walls,
        mut terrain,
        lamps,
        bridges,
    } = part;
    let tile = pkg.tiles.get(&key)?;
    let mut classed: Vec<(TreeSite, Option<LandClass>)> =
        ocw_world::trees::classed_tree_sites(pkg, tile)
            .into_iter()
            .map(|((p, s), c)| ((Vec3::from_array(p), s), c))
            .collect();
    if let Some(f) = keep {
        classed.retain(|((p, _), _)| f([f64::from(p.x), f64::from(p.z)]));
    }
    if look.plant_thinning > 1 {
        classed.retain(|((p, _), _)| tree_kept(*p, look.plant_thinning));
    }
    turn.pause().await;
    let lu = tile_landuse(pkg, key);
    // The kept buildings with their measured roof colours (section ROOF,
    // in the order of the tile's buildings).
    let (kept, roofs): (
        Option<Vec<Building>>,
        Vec<Option<ocw_world::look::RoofColour>>,
    ) = match pkg.buildings.as_ref().and_then(|b| b.get(&key)) {
        Some(b) => {
            let (bs, rs) = b
                .iter()
                .enumerate()
                .filter(|(_, b)| keep.is_none_or(|f| f(outline_centroid(&b.outline))))
                .map(|(i, b)| (b.clone(), pkg.look.roof(key, i)))
                .unzip();
            (Some(bs), rs)
        }
        None => (None, Vec::new()),
    };
    turn.pause().await;
    let satellite = SatelliteMap::of_tile(pkg, key, &look.season_weights);
    let slopes = crate::ground_slopes::TileSlopes::of_tile(pkg, key, tile, &terrain.positions);
    turn.pause().await;
    // The slope texture needs the regular grid. Everything standing on
    // the banks below must instead follow the finished bed.
    if let Some(patch) = &detail {
        crate::water::detail::apply(
            patch,
            pkg.samples as usize,
            &mut terrain,
            &mut ribbons,
            &stream_joins,
        );
        turn.pause().await;
    }
    // The plants, the fields' stands and the obstacles stand on the ground
    // as drawn, like the lamps (spec 4.6.1).
    let ground = TileGround::new(pkg, key, Some(&terrain));
    turn.pause().await;
    // Houses (spec §14 Phase 8 T4): the style of each on its site (the
    // drawn ground and the nearest road, spec 4.8.11), then its meshes in
    // three levels of detail.
    let specs = kept
        .as_deref()
        .map(|b| {
            if house_sites_on() {
                tile_house_specs(pkg, key, b, &roofs, &look.house, &ground)
            } else {
                crate::houses::house_specs(pkg, b, &roofs, &look.house)
            }
        })
        .unwrap_or_default();
    turn.pause().await;
    let solid = kept
        .as_deref()
        .map_or_else(SolidFootprints::default, |b| building_footprints(b, &specs));
    turn.pause().await;
    let houses = kept.map_or_else(Default::default, |b| {
        let o = key.origin(f64::from(pkg.tile_size_m));
        let (o, size) = ([o[0] as f32, o[1] as f32], pkg.tile_size_m);
        if look.lean {
            let rest = crate::houses::mid_and_far(&b, &specs, o, size);
            crate::houses::HouseMeshes {
                near_lazy: crate::houses::NearHouses::new(b, specs, o, size),
                ..rest
            }
        } else {
            crate::houses::tile_houses(&b, &specs, o, size)
        }
    });
    turn.pause().await;
    let mut plants = crate::vegetation::tile_plants_with(
        pkg,
        key,
        &classed,
        keep,
        look.season.as_deref(),
        &ground,
        &look.lanes,
        !look.lazy_far_plants,
    );
    plants.crowns.shrink_to_fit();
    turn.pause().await;
    let obstacles =
        crate::obstacles::tile_obstacle_meshes(pkg, key, keep, &ground, look.season.as_deref());
    turn.pause().await;
    let ground_detail =
        crate::ground_detail::tile_detail(pkg, key, keep, &terrain, &solid, look.season.clone());
    turn.pause().await;
    let banks = lu.and_then(|(lu, cells)| {
        crate::water::detail::bank_colours(pkg, key, detail.as_deref(), lu, cells)
    });
    let ground_classes = lu.map(|(lu, cells)| (banks.as_ref().unwrap_or(lu), cells));
    let colour_map = ground_classes.map(|(ground, cells)| {
        let colours = ocw_world::looks::ground_map::GroundColours::new(
            pkg,
            tile,
            ground,
            cells,
            look.palette.as_deref(),
            satellite.as_ref(),
            look.season.as_deref(),
        );
        terrain_map(tile, cells, colours, !look.textured())
    });
    turn.pause().await;
    let mut tile = TileMeshes {
        key,
        terrain,
        ground_colours: crate::hemisphere::GroundColours::of(
            pkg,
            tile,
            look.palette.as_deref(),
            satellite.as_ref(),
            look.season.as_deref(),
        ),
        colour_map,
        splat: ground_classes
            .filter(|_| look.textured())
            .map(|(ground, cells)| {
                let mix = look
                    .mix
                    .as_deref()
                    .copied()
                    .unwrap_or_else(crate::ground::default_mix);
                tile_splat_on(pkg, key, cells, &mix, Some(ground))
            }),
        slopes,
        roads: roads.roads,
        overlays: roads.overlays,
        roads_far: roads.far,
        water: {
            let mut w = lu.map_or_else(MeshArrays::default, |(lu, _)| {
                water_arrays_except(pkg, tile, lu, keep, detail.as_deref())
            });
            crate::water::append(&mut w, ribbons);
            w
        },
        crowns: crate::flight_world::TreeCrowns::from_crowns(plants.crowns.clone()),
        plants,
        houses,
        bridges,
        road_walls: walls,
        solid,
        near_tint: look.near_tint,
        lamps,
        obstacles,
        ground_detail,
    };
    if look.lean {
        tile.pack();
    }
    Some(tile)
}

fn outline_centroid(outline: &[[f32; 2]]) -> [f64; 2] {
    let n = outline.len().max(1) as f64;
    let (x, z) = outline.iter().fold((0.0, 0.0), |(x, z), p| {
        (x + f64::from(p[0]), z + f64::from(p[1]))
    });
    [x / n, z / n]
}

#[derive(Resource)]
pub(crate) struct PackageMaterials {
    /// Roads and buildings (camera-solid; the terrain has its own
    /// [`TerrainMaterial`] per tile).
    pub(crate) vertex_coloured: Handle<StandardMaterial>,
    /// Trees: the same, but see-through for the camera (they fade out where
    /// they block the view instead of moving it).
    pub(crate) trees: Handle<SeeThroughMaterial>,
    pub(crate) water: Handle<crate::water::WaterMaterial>,
}

pub(crate) fn setup_materials(
    mut commands: Commands,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut tree_materials: ResMut<Assets<SeeThroughMaterial>>,
    mut water: ResMut<Assets<crate::water::WaterMaterial>>,
    mut paths: ResMut<crate::tree_path::TreeMaterials>,
) {
    let trees = tree_materials.add(crate::see_through::with_crown_alpha(
        crate::see_through::swaying(see_through(crate::sheen::LEAVES.material()), None),
    ));
    paths.prepare(&mut tree_materials, &trees);
    commands.insert_resource(PackageMaterials {
        trees,
        vertex_coloured: materials.add(crate::sheen::STONE_AND_WOOD.material()),
        water: water.add(crate::water::water_material()),
    });
}

/// A tile of member `.0` of the world set.
pub(crate) type TileId = (usize, TileKey);

#[derive(Resource, Default)]
pub(crate) struct TileStreamer {
    pub(crate) loaded: HashMap<TileId, Entity>,
    /// A tile entered or left the drawn set during this streaming pass.
    /// Water at tile boundaries only needs new visibility when this changes.
    pub(crate) ground_changed: bool,
    /// The terrain material of each loaded tile (the orthophoto corridor
    /// is put on it, [`crate::ortho`]).
    pub(crate) terrain: HashMap<TileId, Handle<TerrainMaterial>>,
    /// The tiles built again whose old one is still drawn
    /// ([`crate::tile_swap`]; the new one is in `loaded`, hidden).
    pub(crate) swaps: HashMap<TileId, crate::tile_swap::Swap>,
    building: HashMap<TileId, Task<Option<BuiltTile>>>,
    /// Those of `building` in the order they were asked for.
    asked: Vec<TileId>,
    /// The builds' slices between the frames
    /// ([`TileBuildPace::between_frames`]).
    pub(crate) turns: Turns,
    /// The tiles lit without some of their neighbours
    /// ([`crate::ground_slopes::mend_slopes`]).
    pub(crate) open_borders: crate::ground_slopes::OpenBorders,
    /// Since the last jump (the start is one) the tiles around the rider
    /// were not all there yet ([`GroundMissing`]).
    arriving: bool,
    ready: VecDeque<(TileId, BuiltTile)>,
    /// World set generation the loaded tiles were clipped for.
    generation: u64,
    /// The rider's position in the last frame (jump detection).
    last_position: Option<[f64; 2]>,
    /// Tiles at the front of `ready` to upload in this frame (after a jump).
    urgent: usize,
    /// Whether the loaded tiles were built with the material library.
    textured: bool,
    /// The season bucket the loaded tiles were built for
    /// ([`crate::region_look::season_bucket`]).
    season: Option<u32>,
    /// Whether they were built with the seasons (spec §14 Phase 9, S8;
    /// console `season.fx`).
    seasons_on: bool,
    /// Loaded tiles to build again (the season or world set changed; the
    /// old meshes stay until the new ones are uploaded).
    stale: HashSet<TileId>,
    /// The look of each member package now (the light grid's colours,
    /// [`crate::light_grid`]).
    pub(crate) looks: Arc<Vec<TileLook>>,
    /// The ride's off-road lines the loaded tiles' stands keep free
    /// ([`ride_lanes`]; world metres x, z).
    lanes: Arc<Vec<Vec<[f64; 2]>>>,
    /// What a tile's build was measured to take (bytes, an exponential
    /// average of [`tile_bytes`]; admitted at least as
    /// [`DEFAULT_TILE_COST`]).
    tile_cost: u64,
    /// Frames until the next tile may start
    /// ([`TileBuildPace::settle_frames`]).
    settle: u32,
}

impl TileStreamer {
    /// Something was uploaded: the next tile waits for it to leave the heap
    /// ([`TileBuildPace::settle_frames`]).
    pub(crate) fn settle_again(&mut self, pace: TileBuildPace) {
        self.settle = pace.settle_frames;
    }
}

impl TileStreamer {
    /// Whether tiles are being built or wait for their upload.
    pub(crate) fn builds(&self) -> bool {
        !self.building.is_empty() || !self.ready.is_empty()
    }

    /// The tiles built and not uploaded ([`crate::tiles_ahead`]).
    pub(crate) fn built_ahead(&self) -> usize {
        self.ready.len()
    }

    /// Built ahead of a ride ([`crate::tiles_ahead`]): only what is done
    /// stays, and the ride's first frame is a jump to its start.
    pub(crate) fn keep_built(&mut self) {
        self.building.clear();
        self.last_position = None;
        self.urgent = 0;
    }
}

/// What a phone's memory guard leaves for new world content (bytes the
/// app may still add before the guard's budget; `None`: no limit, the
/// desktop; spec 14 Phase 10 B7 *A tile crossing on a phone*). The
/// browser app sets it every frame from the live heap and the GPU
/// (`memory::headroom`). A tile beyond the rider's own is started only
/// while it covers the tile's estimated build ([`admit_tiles`]); when it
/// does not, the meshed tiles no longer wanted – kept only by the drop
/// margin – go first, so the old ring is freed before the new one is
/// built. Before, on the iPhone of 2026-12-20, a crossing built and
/// meshed the next tiles while the old ones stayed, the guard looked
/// every 2 s and cut after the page had already taken 40 MB more.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MemoryHeadroom(pub Option<u64>);

/// A tile build's cost before one was measured (bytes; spec 14 Phase 10
/// B7: a tile's meshes take 14 – 28 MB of heap until they are uploaded).
pub const DEFAULT_TILE_COST: u64 = 20 << 20;

/// The bytes a built tile holds until it is uploaded: its mesh arrays,
/// plants (far meshes and near recipes), houses, lamps and obstacles.
pub fn tile_bytes(t: &TileMeshes) -> u64 {
    let houses: usize = t
        .houses
        .near
        .iter()
        .chain(t.houses.mid.iter())
        .chain(t.houses.far.iter())
        .map(|p| p.mesh.bytes())
        .sum();
    let lamps = t.lamps.poles.bytes()
        + t.lamps.heads.bytes()
        + t.lamps
            .lod
            .iter()
            .map(|c| {
                c.near
                    .iter()
                    .chain(c.far.iter())
                    .map(MeshArrays::bytes)
                    .sum::<usize>()
            })
            .sum::<usize>();
    let obstacles: usize = t.obstacles.chunks.iter().map(|c| c.mesh.bytes()).sum();
    (t.terrain.bytes()
        + t.slopes.as_ref().map_or(0, |s| s.bytes() + s.open_bytes())
        + t.roads.bytes()
        + t.overlays.bytes()
        + t.roads_far.bytes()
        + t.water.bytes()
        + t.bridges.bytes()
        + t.road_walls.bytes()
        + crate::vegetation::plant_bytes(&t.plants)
        + houses
        + lamps
        + obstacles) as u64
}

/// Of the tiles to start (`ids`, nearest first, with their ring), those
/// admitted under `headroom` ([`MemoryHeadroom`]): the rider's own tile
/// (ring 0) always, the others while what is left covers `cost` each
/// (taken off as they are admitted). Also whether one was refused.
pub fn admit_tiles(ids: &[(i32, TileId)], headroom: Option<u64>, cost: u64) -> (Vec<TileId>, bool) {
    let mut left = headroom;
    let mut out = Vec::new();
    let mut refused = false;
    for &(ring, id) in ids {
        match left {
            _ if ring <= 0 => {
                left = left.map(|l| l.saturating_sub(cost));
            }
            Some(l) if l < cost => {
                refused = true;
                continue;
            }
            Some(l) => left = Some(l - cost),
            None => {}
        }
        out.push(id);
    }
    (out, refused)
}

/// The bytes of the tile builds running (their estimated cost each; the
/// browser's memory guard counts them before they land, spec 14 Phase 10
/// B7 *A tile crossing on a phone*).
static TILE_BUILD_BYTES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// [`TILE_BUILD_BYTES`]: what the tile builds running will add.
pub fn tile_build_bytes() -> u64 {
    TILE_BUILD_BYTES.load(std::sync::atomic::Ordering::Relaxed)
}

/// The drawn world rebased by `f` (spec 4.7.5 E3 part 2): the loaded
/// tiles stay (their parents are moved with every root entity, their
/// meshes are in their package's own metres), the generation the rebase
/// bumped is taken as theirs, the focus and the lanes move with it.
pub(crate) fn rebased_streamer(world: &mut World, f: &Frame, old: u64, new: u64) {
    let Some(mut s) = world.get_resource_mut::<TileStreamer>() else {
        return;
    };
    if s.generation == old {
        s.generation = new;
    }
    s.last_position = s.last_position.map(|p| f.apply(p));
    let lanes: Vec<Vec<[f64; 2]>> = s
        .lanes
        .iter()
        .map(|l| l.iter().map(|&p| f.apply(p)).collect())
        .collect();
    s.lanes = Arc::new(lanes);
}

/// The lines of the off-road parts of the routes the riders ride (world
/// metres x, z; spec 2.7): the fields' stands leave a lane free along
/// them ([`crate::vegetation::LANE_CLEAR_M`]). Each route once.
pub fn ride_lanes(view: &RideView) -> Vec<Vec<[f64; 2]>> {
    let mut seen: Vec<*const ocw_world::RoutePlan> = Vec::new();
    let mut lanes = Vec::new();
    for path in view.paths.values() {
        let Some(plan) = path.plan() else {
            continue;
        };
        if seen.contains(&Arc::as_ptr(plan)) {
            continue;
        }
        seen.push(Arc::as_ptr(plan));
        for t in plan.route_tracks() {
            lanes.push(t.points.iter().map(|p| [p[0], p[2]]).collect());
        }
    }
    lanes
}

/// The loaded tiles of `set` a lane in `a` or `b` (world metres) runs
/// through or near: their stands are built again when the lanes change.
fn tiles_near_lanes(
    set: &ocw_world::world_set::WorldSet,
    loaded: impl Iterator<Item = TileId>,
    a: &[Vec<[f64; 2]>],
    b: &[Vec<[f64; 2]>],
) -> HashSet<TileId> {
    let margin = crate::vegetation::LANE_CLEAR_M + 10.0;
    loaded
        .filter(|&(m, key)| {
            let Some(member) = set.members().get(m) else {
                return false;
            };
            let size = member
                .package()
                .map_or(1000.0, |p| f64::from(p.tile_size_m));
            let o = key.origin(size);
            a.iter().chain(b).flatten().any(|&p| {
                let q = member.frame.invert(p);
                q[0] > o[0] - margin
                    && q[0] < o[0] + size + margin
                    && q[1] > o[1] - margin
                    && q[1] < o[1] + size + margin
            })
        })
        .collect()
}

/// Neighbour tiles being loaded.
#[derive(Resource, Default)]
struct NeighbourLoads {
    tasks: HashMap<usize, Task<Result<WorldPackage, String>>>,
}

/// Drops all streamed tiles and pending loads (a ride switch,
/// [`crate::rebuild_scene`]): the next frames stream the new world set.
pub(crate) fn reset_streaming(world: &mut World) {
    let loaded: Vec<Entity> = world
        .get_resource_mut::<TileStreamer>()
        .map(|mut s| {
            let s = std::mem::take(&mut *s);
            let old = s.swaps.into_values().map(|w| w.old);
            s.loaded.into_values().chain(old).collect()
        })
        .unwrap_or_default();
    for e in loaded {
        if let Ok(e) = world.get_entity_mut(e) {
            e.despawn();
        }
    }
    if let Some(mut l) = world.get_resource_mut::<NeighbourLoads>() {
        l.tasks.clear();
    }
    if let Some(mut m) = world.get_resource_mut::<GroundMissing>() {
        m.0 = false;
    }
    if let Some(mut far) = world.remove_resource::<crate::far_terrain::FarTerrain>() {
        far.clear(world);
        world.insert_resource(far);
    }
    if let Some(mut fv) = world.remove_resource::<crate::far_view::FarViewMeshes>() {
        fv.clear(world);
        world.insert_resource(fv);
    }
}

/// The local rider's position in home metres (in god mode the unicorn's).
pub(crate) fn rider_position(view: &RideView) -> Option<[f64; 2]> {
    crate::flight_world::stream_focus(view).map(|f| f.centre)
}

/// Riding: the tiles within [`STREAM_RADIUS`] of `p`.
fn riding_focus(p: [f64; 2]) -> StreamFocus {
    StreamFocus {
        centre: p,
        radius: STREAM_RADIUS,
        ahead: None,
    }
}

/// The tiles to show around `p` (home metres), nearest first: of every
/// package with loaded tiles, those within [`STREAM_RADIUS`].
pub fn wanted_tiles(set: &WorldSet, p: [f64; 2]) -> Vec<TileId> {
    wanted_tiles_for(set, &riding_focus(p))
}

/// The tiles to show for `focus` (god mode: wider with the height and
/// ahead of the flight, [`crate::flight_world::stream_focus`]), nearest to
/// its centre first.
pub fn wanted_tiles_for(set: &WorldSet, focus: &StreamFocus) -> Vec<TileId> {
    wanted_tile_rings(set, focus)
        .into_iter()
        .map(|(_, id)| id)
        .collect()
}

/// The tiles [`urgent_tiles`] builds at once after a jump: of the
/// [`wanted_tiles`], those up to [`URGENT_RING`], nearest first.
pub fn urgent_tiles(set: &WorldSet, p: [f64; 2]) -> Vec<TileId> {
    urgent_tiles_within(set, p, URGENT_RING)
}

/// [`urgent_tiles`] up to `ring`.
pub fn urgent_tiles_within(set: &WorldSet, p: [f64; 2], ring: i32) -> Vec<TileId> {
    wanted_tile_rings(set, &riding_focus(p))
        .into_iter()
        .filter(|&(r, _)| r <= ring)
        .map(|(_, id)| id)
        .collect()
}

/// Whether the rider moved from `last` to `p` by a jump ([`JUMP_M`]); the
/// first position (no `last`) is one too.
pub fn is_jump(last: Option<[f64; 2]>, p: [f64; 2]) -> bool {
    last.is_none_or(|q| ocw_world::junction::len(p[0] - q[0], p[1] - q[1]) > JUMP_M)
}

/// [`wanted_tiles_for`] with their ring around the focus' centre.
fn wanted_tile_rings(set: &WorldSet, focus: &StreamFocus) -> Vec<(i32, TileId)> {
    let mut out: Vec<(i32, TileId)> = Vec::new();
    for (i, m) in set.members().iter().enumerate() {
        let Some(pkg) = m.package() else {
            continue;
        };
        let size = f64::from(pkg.tile_size_m);
        let centre = TileKey::containing(m.frame.invert(focus.centre), size);
        let ahead = focus
            .ahead
            .map(|a| TileKey::containing(m.frame.invert(a), size));
        let mut add = |around: TileKey, radius: i32| {
            for dz in -radius..=radius {
                for dx in -radius..=radius {
                    let key = TileKey {
                        x: around.x + dx,
                        z: around.z + dz,
                    };
                    if pkg.tiles.contains_key(&key) && !out.iter().any(|(_, t)| *t == (i, key)) {
                        out.push((key.ring(centre), (i, key)));
                    }
                }
            }
        };
        add(centre, focus.radius);
        if let Some(a) = ahead {
            add(a, crate::flight_world::AHEAD_RADIUS);
        }
    }
    out.sort_by_key(|&(ring, (i, _))| (ring, i));
    out
}

/// Tiles to drop: of packages without loaded tiles, or too far away.
pub fn far_tiles<'a>(
    set: &WorldSet,
    p: [f64; 2],
    loaded: impl IntoIterator<Item = &'a TileId>,
) -> Vec<TileId> {
    far_tiles_for(set, &riding_focus(p), loaded, 1)
}

/// [`far_tiles`] for a [`StreamFocus`]: beyond `margin` rings more than
/// wanted around its centre and around the point ahead (1 as before; a
/// phone 0, [`TileBuildPace::keep_margin`]).
pub fn far_tiles_for<'a>(
    set: &WorldSet,
    focus: &StreamFocus,
    loaded: impl IntoIterator<Item = &'a TileId>,
    margin: i32,
) -> Vec<TileId> {
    loaded
        .into_iter()
        .filter(|(i, key)| {
            let m = &set.members()[*i];
            match m.package() {
                None => true,
                Some(pkg) => {
                    let size = f64::from(pkg.tile_size_m);
                    let centre = TileKey::containing(m.frame.invert(focus.centre), size);
                    let near_ahead = focus.ahead.is_some_and(|a| {
                        let a = TileKey::containing(m.frame.invert(a), size);
                        key.ring(a) <= crate::flight_world::AHEAD_RADIUS + margin
                    });
                    key.ring(centre) > focus.radius + margin && !near_ahead
                }
            }
        })
        .copied()
        .collect()
}

/// Junctions at a tile border can be needed by several of the first nine
/// road meshes. Each member of a single native jump gets its own scratch
/// set. Drop it with those builds, never keep its surfaces in the graph
/// cache or across a publication.
pub(crate) type JumpJunctions = Arc<OnceLock<Option<crate::junction_mesh::PackageJunctions>>>;

struct BuiltTile {
    meshes: TileMeshes,
    pending: Vec<edges::Edge>,
    /// Keep the build estimate used by the memory guard. A smaller
    /// upload still needs room for the original arrays during the build.
    build_bytes: u64,
}

/// A tile's meshes on the task pool; with `turns` (the browser) in slices
/// between the frames.
fn build_task(
    set: &Arc<WorldSet>,
    id: TileId,
    look: &TileLook,
    turns: Option<&Turns>,
    junctions: Option<JumpJunctions>,
) -> Task<Option<BuiltTile>> {
    let set = set.clone();
    let look = look.clone();
    let turn = turns.map_or_else(Turn::none, Turns::work);
    // Keep conversion of normals, colours, road widths and indices off
    // the render loop. The browser builds in timed slices on one thread.
    // Lean builds already pack each part as soon as it is ready.
    let pack_on_worker = !cfg!(target_arch = "wasm32") && turns.is_none() && !look.lean;
    AsyncComputeTaskPool::get().spawn(async move {
        let mut pending = Vec::new();
        let mut meshes =
            build_with_edges(&set, id, &look, &turn, junctions, Some(&mut pending)).await?;
        let build_bytes = tile_bytes(&meshes) + pending.iter().map(edges::Edge::bytes).sum::<u64>();
        if pack_on_worker {
            meshes.pack();
        }
        Some(BuiltTile {
            meshes,
            pending,
            build_bytes,
        })
    })
}

/// The meshes of a tile of the world set.
pub(crate) async fn build_tile(
    set: &WorldSet,
    id: TileId,
    look: &TileLook,
    turn: &Turn,
    batch: Option<JumpJunctions>,
) -> Option<TileMeshes> {
    build_with_edges(set, id, look, turn, batch, None).await
}

async fn build_with_edges(
    set: &WorldSet,
    (i, key): TileId,
    look: &TileLook,
    turn: &Turn,
    batch: Option<JumpJunctions>,
    pending: Option<&mut Vec<edges::Edge>>,
) -> Option<TileMeshes> {
    let pkg = set.members()[i].package()?.clone();
    turn.pause().await;
    let kept = |q: [f64; 2]| set.draws(i, q);
    let keep: Keep = set.has_seams().then_some(&kept);
    let roads = {
        let own = OnceLock::new();
        let junctions = batch
            .as_deref()
            .unwrap_or(&own)
            .get_or_init(|| crate::junction_mesh::work_junctions(&pkg));
        turn.pause().await;
        tile_road_part(
            &pkg,
            key,
            keep,
            look,
            junctions.as_ref(),
            turn,
            WaterPass::Ride(pending),
        )
        .await
    };
    // Drop each worker's reference before building its houses and plants.
    drop(batch);
    turn.pause().await;
    build_tile_on_roads(&pkg, key, keep, look, roads?, turn).await
}

/// The meshes of a tile, built on this thread at once (public for
/// `tests/tile_build_memory.rs`).
#[doc(hidden)]
pub fn build_now(set: &WorldSet, id: TileId, look: &TileLook) -> Option<TileMeshes> {
    crate::turns::at_once(build_tile(set, id, look, &Turn::none(), None))
}

/// Loads and drops neighbour tiles by the rider's distance (spec §2.2.2).
fn load_neighbours(
    mut commands: Commands,
    mut world: ResMut<PackageWorld>,
    view: Res<RideView>,
    mut loads: ResMut<NeighbourLoads>,
    scene: Option<Res<crate::late::SceneGeneration>>,
) {
    let scene = crate::late::current(scene.as_deref());
    if world.set.len() < 2 {
        return;
    }
    let Some(p) = rider_position(&view) else {
        return;
    };
    let mut changed = false;
    // Finished loads.
    let done: Vec<usize> = loads.tasks.keys().copied().collect();
    for i in done {
        let task = loads.tasks.get_mut(&i).expect("key exists");
        if let Some(result) = check_ready(task) {
            loads.tasks.remove(&i);
            match result {
                Ok(pkg) => {
                    info!("world: tiles of {} loaded", world.set.members()[i].id);
                    Arc::make_mut(&mut world.set).set_resident(i, Some(Arc::new(pkg)));
                    changed = true;
                }
                Err(e) => warn!("world: {e}"),
            }
        }
    }
    let loading: BTreeSet<usize> = loads.tasks.keys().copied().collect();
    let reach = crate::flight_world::neighbour_reach_m(&view);
    for r in world.set.plan_residency_reach(p, reach, &loading) {
        match r {
            Residency::Load(i) => {
                let Some(loader) = world.loader.clone() else {
                    continue;
                };
                info!("world: loading the tiles of {}", world.set.members()[i].id);
                loads.tasks.insert(
                    i,
                    AsyncComputeTaskPool::get().spawn(async move { loader(i) }),
                );
            }
            Residency::Unload(i) => {
                // Without a loader they could not come back.
                if world.loader.is_none() {
                    continue;
                }
                info!("world: dropping the tiles of {}", world.set.members()[i].id);
                Arc::make_mut(&mut world.set).set_resident(i, None);
                changed = true;
            }
        }
    }
    if changed {
        // The ground of this world set – not of the next one if a world
        // switch comes before the commands are applied (`late`).
        let (ground, pavement) = (world.ground(), world.pavement());
        crate::late::queue_if_current(&mut commands, scene, "neighbour tiles", move |w| {
            w.insert_resource(ground);
            w.insert_resource(pavement);
        });
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)] // a Bevy system
pub(crate) fn stream_tiles(
    mut commands: Commands,
    world: Res<PackageWorld>,
    view: Res<RideView>,
    (mut streamer, mut ground_missing): (ResMut<TileStreamer>, ResMut<GroundMissing>),
    mut obstacles: ResMut<CameraObstacles>,
    mut flight_obstacles: ResMut<crate::flight_world::FlightObstacles>,
    library: Option<Res<MaterialLibrary>>,
    mut seasons: Option<ResMut<crate::season::SeasonCache>>,
    radius: Option<Res<StreamRadius>>,
    pace: Option<Res<TileBuildPace>>,
    (thinning, reach, flight_max, headroom, quality): (
        Option<Res<PlantThinning>>,
        Option<Res<NearTileReach>>,
        Option<Res<FlightRadiusMax>>,
        Option<Res<MemoryHeadroom>>,
        Option<Res<crate::quality::RenderQuality>>,
    ),
) {
    streamer.ground_changed = false;
    // A limited tree range: the far plant meshes come from the recipes
    // near the camera, the tiles are built without them (as `upload_tile`
    // decides).
    let lazy_far = quality
        .as_deref()
        .and_then(|q| q.0.tree_view_m)
        .is_some_and(|m| m.is_finite() && m > 0.0);
    let pace = pace.as_deref().copied().unwrap_or_default();
    let thinning = thinning.as_deref().copied().unwrap_or_default().0;
    let set = &world.set;
    let Some(mut focus) = crate::flight_world::stream_focus(&view) else {
        return;
    };
    // The render distance's ring (10G): a short distance meshes fewer tiles.
    let riding = view.flight.is_none() && view.guided_camera.is_none();
    if let Some(r) = radius.as_deref() {
        r.cap(&mut focus, riding);
    }
    // The flying ring within the render distance's (Q12).
    flight_max
        .as_deref()
        .copied()
        .unwrap_or_default()
        .cap(&mut focus, riding);
    // A phone's reach (10G): only the neighbour tiles near the rider.
    let reach = reach.and_then(|r| r.0).filter(|_| riding);
    // The road ahead, a margin farther for the tiles already meshed.
    let ahead = reach.map_or_else(Vec::new, |r| {
        road_ahead(&view, r * REACH_AHEAD + drop_margin(r))
    });
    let ahead_n = reach.map_or(0, |r| {
        ((r * REACH_AHEAD / REACH_AHEAD_STEP_M).ceil() as usize + 1).min(ahead.len())
    });
    let p = focus.centre;
    // The world date (the sky's local date at the rider, spec §14 Phase 9),
    // in buckets of a few days: the seasonal look changes with it.
    let season = view.sky.as_ref().map(|s| {
        crate::region_look::season_bucket(ocw_world::look::day_of_year(
            s.sky.local.year,
            s.sky.local.month,
            s.sky.local.day,
        ))
    });
    let day = season.map(crate::region_look::bucket_day);
    // The season of the world date at the rider (spec §14 Phase 9, S8).
    let (seasons_on, season_day, snow) = match seasons.as_deref_mut() {
        Some(c) => (c.enabled, c.day(&view), c.snow(&view)),
        None => (false, None, ocw_sky::season::Ramp::default()),
    };
    // The lanes through the fields along the ride's off-road parts (2.7):
    // the tiles they touch are built again when they change.
    let lanes = ride_lanes(&view);
    if *streamer.lanes != lanes {
        let near = tiles_near_lanes(
            set,
            streamer.loaded.keys().copied(),
            &streamer.lanes,
            &lanes,
        );
        streamer.stale.extend(near);
        streamer.lanes = Arc::new(lanes.clone());
    }
    // The look of each member package: the ground set of its region, tinted
    // by its measured look (spec §14 Phase 8 T3).
    let looks: Vec<TileLook> = set
        .members()
        .iter()
        .map(|m| {
            let tz = m.package().and_then(|p| p.time_zone.as_deref());
            let ground = library.as_deref().map(|lib| lib.set_for(tz));
            let base = match (library.as_deref(), ground) {
                (Some(lib), Some(g)) => TileLook::of_library(lib, g),
                _ => TileLook::default(),
            };
            match m.package() {
                Some(p) => base.with_region(&p.look, ground, day),
                None => base,
            }
            .with_season(season_day.clone(), snow)
            .with_plant_thinning(thinning)
            .with_lazy_far_plants(lazy_far)
            .with_lean(pace.lean)
            .with_lanes(
                lanes
                    .iter()
                    .map(|l| l.iter().map(|&p| m.frame.invert(p)).collect())
                    .collect(),
            )
        })
        .collect();
    let looks = Arc::new(looks);
    streamer.looks = looks.clone();
    let look = move |i: usize| looks.get(i).cloned().unwrap_or_default();
    let textured = library.is_some();
    // Packages came or went, the material library arrived or the season
    // moved on: the tiles are built anew (the old meshes stay until the new
    // ones are uploaded). Tasks for the old set are discarded.
    if streamer.generation != set.generation()
        || streamer.textured != textured
        || streamer.season != season
        || streamer.seasons_on != seasons_on
    {
        streamer.generation = set.generation();
        streamer.textured = textured;
        streamer.season = season;
        streamer.seasons_on = seasons_on;
        streamer.building.clear();
        streamer.ready.clear();
        streamer.open_borders = default();
        // Rebuilt like new ones, a few at a time ([`tiles_to_build`]).
        let stale: HashSet<TileId> = streamer
            .loaded
            .keys()
            .copied()
            .filter(|id| set.members()[id.0].is_resident())
            .collect();
        streamer.stale = stale;
    }
    let jumped = is_jump(streamer.last_position, p);
    streamer.last_position = Some(p);
    let mut rings = wanted_tile_rings(set, &focus);
    within_reach(set, &mut rings, p, &ahead[..ahead_n], reach);
    // The tiles of the first view come first in their ring.
    let first_road = road_ahead(&view, FIRST_AHEAD_M);
    let first: HashSet<TileId> = rings
        .iter()
        .map(|&(_, id)| id)
        .filter(|&id| riding && in_reach(set, id, p, &first_road, FIRST_VIEW_M))
        .collect();
    rings.sort_by_key(|(ring, id)| (*ring, !first.contains(id)));
    let wanted: Vec<TileId> = rings.iter().map(|&(_, id)| id).collect();
    if jumped {
        // Work for the old place is dropped (its tiles go below); loaded
        // tiles whose rebuild is dropped stay stale.
        let dropped: Vec<TileId> = streamer
            .building
            .keys()
            .copied()
            .chain(streamer.ready.iter().map(|(id, _)| *id))
            .filter(|id| !wanted.contains(id) && streamer.loaded.contains_key(id))
            .collect();
        streamer.stale.extend(dropped);
        streamer.building.retain(|id, _| wanted.contains(id));
        streamer.ready.retain(|(id, _)| wanted.contains(id));
    }
    let pending: HashSet<TileId> = streamer
        .building
        .keys()
        .copied()
        .chain(streamer.ready.iter().map(|(id, _)| *id))
        .collect();
    // The last tile's upload still on the heap: only urgent ones start.
    let settling = streamer.settle > 0;
    streamer.settle = streamer.settle.saturating_sub(1);
    let start = tiles_to_build(
        &rings,
        |id| streamer.loaded.contains_key(&id),
        &streamer.stale,
        &pending,
        TileBuildPace {
            max_pending: if settling { 0 } else { pace.max_pending },
            ..pace
        },
    );
    // A phone's memory (B7 *A tile crossing on a phone*): beyond the
    // rider's own tile only what the guard's budget leaves room for.
    // (At least the default: a build's heap peaks above what the built
    // tile holds.)
    let cost = streamer.tile_cost.max(DEFAULT_TILE_COST);
    let with_rings: Vec<(i32, TileId)> = start
        .iter()
        .map(|id| {
            let ring = rings
                .iter()
                .find(|(_, w)| w == id)
                .map_or(i32::MAX, |r| r.0);
            (ring, *id)
        })
        .collect();
    let headroom = headroom.and_then(|h| h.0);
    // The builds running are on their way into the heap.
    let in_flight = cost * streamer.building.len() as u64;
    let (start, refused) = admit_tiles(
        &with_rings,
        headroom.map(|h| h.saturating_sub(in_flight)),
        cost,
    );
    // Without room for the next one only what is on its way is waited for,
    // else the cover would never go.
    let waited_for: HashSet<TileId> = first
        .into_iter()
        .filter(|id| !refused || start.contains(id) || pending.contains(id))
        .collect();
    let turns = streamer.turns.clone();
    let turns = pace.between_frames.then_some(&turns);
    let mut batch = HashMap::<usize, JumpJunctions>::new();
    for id in start {
        streamer.stale.remove(&id);
        streamer.asked.retain(|a| *a != id);
        streamer.asked.push(id);
        let junctions =
            (jumped && !pace.between_frames).then(|| batch.entry(id.0).or_default().clone());
        streamer
            .building
            .insert(id, build_task(set, id, &look(id.0), turns, junctions));
    }
    drop(batch);
    if pace.between_frames {
        // While the ground around the rider is missing after a jump (the
        // start, a teleport), or under the rider, the tiles come first,
        // then the frames ([`GroundMissing`]).
        let lacking = |ring| {
            let mut urgent = urgent_tiles_within(set, p, ring).into_iter();
            urgent.any(|id| !streamer.loaded.contains_key(&id) && wanted.contains(&id))
        };
        // The first tiles of a place may still be on their way.
        let placed = urgent_tiles_within(set, p, 0)
            .iter()
            .any(|id| streamer.loaded.contains_key(id));
        let first_view = || (waited_for.iter()).any(|id| !streamer.loaded.contains_key(id));
        let around = lacking(pace.urgent_ring) || first_view();
        let arriving = (jumped || streamer.arriving) && (around || !placed);
        let missing = around && (arriving || lacking(0));
        streamer.arriving = arriving;
        if ground_missing.0 != missing {
            ground_missing.0 = missing;
        }
        if missing {
            streamer.turns.grant_most(URGENT_SLICE);
        } else {
            streamer.turns.grant(RIDE_SLICE);
        }
    } else if jumped {
        let _wait = crate::frame_load::Work::start("wait for near tiles");
        // A teleport (or the start): the 3 × 3 tiles around the rider are
        // built now – their tasks run in parallel on the task pool, this
        // frame waits for them – and uploaded in this frame, so the ground
        // is there in the first frame at the new place instead of tile by
        // tile over half a second (spec §4.5).
        let urgent: Vec<TileId> = urgent_tiles_within(set, p, pace.urgent_ring)
            .into_iter()
            .filter(|id| !streamer.loaded.contains_key(id) && wanted.contains(id))
            .collect();
        // (Those of [`crate::tiles_ahead`] are done already.)
        let ahead = (streamer.ready.iter())
            .filter(|(id, _)| urgent.contains(id))
            .count();
        let mut done = Vec::new();
        for id in urgent {
            if let Some(task) = streamer.building.remove(&id)
                && let Some(built) = block_on(task)
            {
                done.push((id, built));
            }
        }
        streamer
            .ready
            .retain(|(id, _)| !done.iter().any(|(d, _)| d == id));
        streamer.urgent = done.len() + ahead;
        for t in done.into_iter().rev() {
            streamer.ready.push_front(t);
        }
    }
    // The nearest first: of those done in one frame the rider's own tile
    // is uploaded first. Between the frames they are built one after the
    // other as they were asked for (nearest first then): in that order, a
    // later one never before one whose task has not said yet that it is
    // done (test threads under load).
    let in_turn = pace.between_frames;
    let ids: Vec<TileId> = if in_turn {
        let TileStreamer {
            asked, building, ..
        } = &mut *streamer;
        asked.retain(|id| building.contains_key(id));
        asked.clone()
    } else {
        let mut ids: Vec<TileId> = streamer.building.keys().copied().collect();
        ids.sort_by_key(|id| wanted.iter().position(|w| w == id).unwrap_or(usize::MAX));
        ids
    };
    for id in ids {
        let task = streamer.building.get_mut(&id).expect("key exists");
        let Some(result) = check_ready(task) else {
            if in_turn {
                break;
            }
            continue;
        };
        streamer.building.remove(&id);
        if let Some(built) = result {
            let build_bytes = built.build_bytes;
            streamer.tile_cost = match streamer.tile_cost {
                0 => build_bytes,
                c => (c * 3 + build_bytes) / 4,
            };
            streamer.ready.push_back((id, built));
        }
    }
    TILE_BUILD_BYTES.store(
        cost * streamer.building.len() as u64,
        std::sync::atomic::Ordering::Relaxed,
    );
    let mut far = far_tiles_for(set, &focus, streamer.loaded.keys(), pace.keep_margin);
    if refused {
        // No room for the next tile: the meshed ones no longer wanted
        // (kept only by the drop margin) go now, not when the rider is
        // past the margin.
        far.extend(
            streamer
                .loaded
                .keys()
                .filter(|id| !wanted.contains(id) && !far.contains(id))
                .copied()
                .collect::<Vec<_>>(),
        );
    }
    if let Some(r) = reach {
        let beyond: Vec<TileId> =
            beyond_reach(set, streamer.loaded.keys(), p, &ahead, r + drop_margin(r))
                .filter(|id| !far.contains(id))
                .collect();
        far.extend(beyond);
    }
    for id in far {
        streamer.terrain.remove(&id);
        streamer.open_borders.gone(id);
        if let Some(e) = streamer.loaded.remove(&id) {
            streamer.ground_changed = true;
            commands.entity(e).try_despawn();
            obstacles.remove_tile(id.0 as u32, (id.1.x, id.1.z));
            flight_obstacles
                .0
                .remove_tile(id.0 as u32, (id.1.x, id.1.z));
        }
        if let Some(swap) = streamer.swaps.remove(&id) {
            commands.entity(swap.old).try_despawn();
        }
        streamer.building.remove(&id);
        streamer.ready.retain(|(r, _)| *r != id);
        streamer.stale.remove(&id);
    }
}

/// The `loaded` tiles beyond `keep` (the reach and its [`drop_margin`])
/// of `p` and off the road `ahead` (sampled that margin farther; the rider's own
/// tile is at 0: never; [`NearTileReach`]).
pub fn beyond_reach<'a>(
    set: &'a WorldSet,
    loaded: impl IntoIterator<Item = &'a TileId> + 'a,
    p: [f64; 2],
    ahead: &'a [[f64; 2]],
    keep: f64,
) -> impl Iterator<Item = TileId> + 'a {
    loaded
        .into_iter()
        .copied()
        .filter(move |&id| !in_reach(set, id, p, ahead, keep))
}

/// Tile builds running or waiting for their upload at a time, beyond the
/// urgent ring after a jump: a built tile keeps all its meshes until it is
/// uploaded (one a frame), and the browser's task pool runs every task at
/// once between two frames (spec §14 Phase 8 T8, the memory fix).
pub const MAX_PENDING_TILES: usize = 3;

/// The tiles to start building in this frame, nearest first: of the
/// `wanted` ones (with their ring), those not loaded (or loaded but
/// `stale`: built for another season or world set) and not `pending`
/// (being built or waiting for their upload) – the urgent ring always,
/// the others while fewer than [`MAX_PENDING_TILES`] are pending; then the
/// stale tiles no longer wanted (still loaded, until they are dropped).
/// `pace`: the urgent ring and the most pending ([`TileBuildPace`]).
pub(crate) fn tiles_to_build(
    wanted: &[(i32, TileId)],
    loaded: impl Fn(TileId) -> bool,
    stale: &HashSet<TileId>,
    pending: &HashSet<TileId>,
    pace: TileBuildPace,
) -> Vec<TileId> {
    let mut out = Vec::new();
    let mut busy = pending.len();
    let rest = {
        let mut r: Vec<TileId> = stale
            .iter()
            .copied()
            .filter(|id| !wanted.iter().any(|(_, w)| w == id))
            .collect();
        r.sort();
        r
    };
    let candidates = wanted
        .iter()
        .copied()
        .chain(rest.into_iter().map(|id| (i32::MAX, id)));
    for (ring, id) in candidates {
        if (loaded(id) && !stale.contains(&id)) || pending.contains(&id) || out.contains(&id) {
            continue;
        }
        if ring > pace.urgent_ring && busy >= pace.max_pending {
            continue;
        }
        busy += 1;
        out.push(id);
    }
    out
}

/// The road materials made so far, by marking style, and whether they
/// were made with the material library.
#[derive(Default)]
pub(crate) struct RoadMaterialCache {
    textured: bool,
    by_style: HashMap<usize, RoadMaterials>,
}

/// The material library and the road materials made from it.
type RoadParams<'w, 's> = (
    Option<Res<'w, MaterialLibrary>>,
    Option<ResMut<'w, Assets<RoadMaterial>>>,
    Local<'s, RoadMaterialCache>,
);

/// Tiles being built or waiting for their upload (as of the last frame).
static TILES_IN_FLIGHT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// How many tiles are being built or wait for their upload (the WebXR
/// page waits for them before VR, spec 14I *The headset level*).
pub fn tiles_in_flight() -> usize {
    TILES_IN_FLIGHT.load(std::sync::atomic::Ordering::Relaxed)
}

/// Tiles with their meshes in the world (as of the last frame).
static TILES_MESHED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// How many tiles have their meshes in the world (`window.ocw.heap()`:
/// the browser test of a tile crossing, spec 14 Phase 10 B7).
pub fn tiles_meshed() -> usize {
    TILES_MESHED.load(std::sync::atomic::Ordering::Relaxed)
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)] // a Bevy system
pub(crate) fn upload_tiles(
    mut commands: Commands,
    world: Res<PackageWorld>,
    mut streamer: ResMut<TileStreamer>,
    materials: Res<PackageMaterials>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut images: ResMut<Assets<Image>>,
    mut terrain: ResMut<Assets<TerrainMaterial>>,
    (mut obstacles, mut flight_obstacles): (ResMut<CameraObstacles>, ResMut<FlightObstacles>),
    tunnels: Option<Res<crate::tunnel::Tunnels>>,
    (library, mut road_materials, mut road_cache): RoadParams,
    (house, lamps): (
        Option<Res<HouseMaterial>>,
        Option<Res<crate::street_lamps::LampMaterials>>,
    ),
    (scene, quality, headroom, pace): (
        Option<Res<crate::late::SceneGeneration>>,
        Option<Res<crate::quality::RenderQuality>>,
        Option<Res<MemoryHeadroom>>,
        Option<Res<TileBuildPace>>,
    ),
    mut budget: Option<ResMut<crate::stream_budget::FrameBudget>>,
) {
    TILES_IN_FLIGHT.store(
        streamer.building.len() + streamer.ready.len(),
        std::sync::atomic::Ordering::Relaxed,
    );
    TILES_MESHED.store(streamer.loaded.len(), std::sync::atomic::Ordering::Relaxed);
    let scene = crate::late::current(scene.as_deref());
    // A level without far plants (the standalone headsets'; their meshes
    // were most of the Quest 3's): the tiles make none.
    let no_far_plants = quality
        .as_deref()
        .is_some_and(|q| crate::quality::draws_no_far_plants(&q.0));
    let library = library.as_deref();
    // The road materials, one pair per marking style (made when first
    // needed, again when the library arrives).
    if road_cache.textured != library.is_some() {
        *road_cache = RoadMaterialCache {
            textured: library.is_some(),
            ..default()
        };
    }
    let no_cut = TunnelCut::default();
    let cut = tunnels.as_deref().map_or(&no_cut, |t| &t.cut);
    // One tile per frame, all urgent ones after a jump; with the frame
    // budget (spec 11.4.2 S4) a non-urgent tile also waits while other
    // streaming work used up this frame's milliseconds.
    let urgent = std::mem::take(&mut streamer.urgent);
    // A tile built again is shown when its plants and ground detail are
    // there too, the old one until then ([`crate::tile_swap`]): a few at a
    // time, the next ones wait here; where memory is short, at once.
    let both = crate::tile_swap::room_for_both(headroom.and_then(|h| h.0), streamer.tile_cost);
    let pace = pace.as_deref().copied().unwrap_or_default();
    let max_swaps = crate::tile_swap::MAX_SWAPS.min(pace.max_pending);
    for i in 0..urgent.max(1) {
        let is_urgent = i < urgent;
        let next = streamer.ready.iter().position(|(id, _)| {
            is_urgent
                || !streamer.loaded.contains_key(id)
                || !streamer.swaps.contains_key(id)
                    && (!both || streamer.swaps.len() < max_swaps.max(1))
        });
        let Some(next) = next else {
            return;
        };
        if let Some(b) = budget.as_deref_mut()
            && !b.allows(crate::stream_budget::StreamKind::Tile, is_urgent)
        {
            return;
        }
        let Some((id, built)) = streamer.ready.remove(next) else {
            return;
        };
        let mut t = built.meshes;
        if no_far_plants {
            for chunk in &mut t.plants.chunks {
                chunk.far = crate::tree_path::TreeArrays::default();
                chunk.far_plants = 0;
            }
        }
        let started = bevy::platform::time::Instant::now();
        let style = world
            .set
            .members()
            .get(id.0)
            .and_then(|m| m.package())
            .map_or(0, |p| {
                crate::road_style::style_index(p.time_zone.as_deref())
            });
        let roads = road_materials.as_deref_mut().map(|assets| {
            road_cache
                .by_style
                .entry(style)
                .or_insert_with(|| {
                    RoadMaterials::new(assets, library, &crate::road_style::styles()[style])
                })
                .clone()
        });
        upload_tile(
            &mut commands,
            &world,
            &mut streamer,
            &materials,
            (&mut meshes, &mut images, &mut terrain),
            (&mut obstacles, &mut flight_obstacles),
            cut,
            (library, roads.as_ref(), house.as_deref().map(|h| &h.handle)),
            lamps.as_deref().map(|l| &l.heads),
            quality.as_deref().map(|q| q.0).unwrap_or_default(),
            both,
            id,
            t,
        );
        streamer.settle = pace.settle_frames;
        // Spawned when the commands are applied: gone again if a world
        // switch came in between (`late`).
        if let Some(&e) = streamer.loaded.get(&id) {
            edges::attach(&mut commands, e, id.0, built.pending);
            crate::late::despawn_if_stale(&mut commands, scene, "tile", e);
        }
        if let Some(b) = budget.as_deref_mut() {
            b.spent(
                crate::stream_budget::StreamKind::Tile,
                started.elapsed().as_secs_f32() * 1000.0,
                is_urgent,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn upload_tile(
    commands: &mut Commands,
    world: &PackageWorld,
    streamer: &mut TileStreamer,
    materials: &PackageMaterials,
    (meshes, images, terrain): (
        &mut Assets<Mesh>,
        &mut Assets<Image>,
        &mut Assets<TerrainMaterial>,
    ),
    (obstacles, flight_obstacles): (&mut CameraObstacles, &mut FlightObstacles),
    cut: &TunnelCut,
    (library, roads, house): (
        Option<&MaterialLibrary>,
        Option<&RoadMaterials>,
        Option<&Handle<BuildingMaterial>>,
    ),
    lamp_heads: Option<&Handle<StandardMaterial>>,
    preset: crate::quality::QualityPreset,
    // Keep the tile it replaces until this one's lazy meshes are there.
    both: bool,
    id: TileId,
    mut t: TileMeshes,
) {
    use crate::quality::{RoadLod, road_range};
    let Some(member) = world.set.members().get(id.0) else {
        return;
    };
    let frame = member.frame;
    // A limited tree range: the far plant meshes are built from the
    // recipes near the camera (`vegetation::LazyPlants::far`), not uploaded
    // for every resident tile.
    let lazy_far_trees = preset.tree_view_m.filter(|m| m.is_finite() && *m > 0.0);
    // Buildings are camera-solid: the camera stays out of and above them
    // (the camera asks in home metres).
    let tile = (t.key.x, t.key.z);
    let package = id.0 as u32;
    obstacles.remove_tile(package, tile);
    flight_obstacles.0.remove_tile(package, tile);
    // The tree crowns: only the flight keeps clear of them.
    let crowns = std::mem::take(&mut t.crowns);
    if !crowns.is_empty() {
        flight_obstacles.0.insert(
            ObstacleLayer {
                kind: "trees",
                package,
                tile,
            },
            move |x, z| {
                let q = frame.invert([x, z]);
                crowns.top_at(q[0] as f32, q[1] as f32).map(f64::from)
            },
        );
    }
    let solid = std::mem::take(&mut t.solid);
    if !solid.is_empty() {
        obstacles.insert(
            ObstacleLayer {
                kind: "buildings",
                package,
                tile,
            },
            move |x, z| {
                let q = frame.invert([x, z]);
                solid.top_at(q[0], q[1])
            },
        );
    }
    let mat = materials.vertex_coloured.clone();
    // The tile's own terrain material with its land-use colour map (freed
    // with the tile's entities), with the tunnel tubes cut out
    // (`tunnel_cut`).
    let cover_alpha = t.colour_map.is_some() && t.splat.is_none();
    let mut terrain_mat = terrain_material(
        crate::ground::terrain_base(t.colour_map.take().map(|map| images.add(map.image()))),
        cut,
    );
    if cover_alpha {
        terrain_mat.extension.look.tile.w = 1.0;
    }
    // The ground materials, blended by the tile's splat weights (spec §4.6).
    if let (Some(lib), Some(splat)) = (library, t.splat.take()) {
        let e = &mut terrain_mat.extension;
        let ground = lib.set_for(member.package().and_then(|p| p.time_zone.as_deref()));
        e.look = ground.look_tinted(t.near_tint);
        e.look.mode.y = splat.cells as f32;
        e.look.tile.x = member.package().map_or(1000.0, |p| p.tile_size_m);
        e.splat = Some(images.add(splat.image()));
        // (Later ones: `materials::sync_maps`.)
        e.albedo = ground.maps.as_ref().map(|m| m.albedo.clone());
        e.normal = ground.maps.as_ref().map(|m| m.normal.clone());
    }
    // The slopes the ground is lit with (`ground_slopes`).
    if let Some(mut slopes) = t.slopes.take() {
        let open = slopes.open.take();
        (streamer.open_borders).drawn(id, open, |k| member.has_tile(k));
        let e = &mut terrain_mat.extension;
        e.look.tile.z = (slopes.size - 1) as f32;
        e.slopes = Some(images.add(slopes.image()));
    }
    let terrain_mat = terrain.add(terrain_mat);
    let old_terrain = streamer.terrain.insert(id, terrain_mat.clone());
    // The tile is drawn already and is only built again.
    let again = streamer.loaded.contains_key(&id);
    let lamps = std::mem::take(&mut t.lamps);
    let obstacles = std::mem::take(&mut t.obstacles);
    let ground_detail = std::mem::take(&mut t.ground_detail);
    let detail_pkg = member.package().cloned();
    let ground_colours = t.ground_colours.take();
    let parent = commands
        .spawn((
            frame_transform(&frame),
            Visibility::default(),
            Name::new(format!("tile {} {} of {}", t.key.x, t.key.z, member.id)),
            crate::street_lamps::LampSpots(lamps.spots.iter().map(|p| Vec3::from(*p)).collect()),
        ))
        .with_children(|c| {
            c.spawn((
                Mesh3d(crate::mesh_kind::add(
                    meshes,
                    {
                        t.terrain.drop_white();
                        std::mem::take(&mut t.terrain).mesh()
                    },
                    "terrain",
                )),
                MeshMaterial3d(terrain_mat),
                NotShadowCaster,
                CameraInteraction::Solid,
            ));
            if !t.water.is_empty() {
                c.spawn((
                    Mesh3d(crate::mesh_kind::add(meshes, t.water.mesh(), "water")),
                    MeshMaterial3d(materials.water.clone()),
                    NotShadowCaster,
                ));
            }
            // Houses in three levels of detail (spec §14 Phase 8 T4,
            // `houses`): near chunks, the tile's mid and far meshes.
            let houses = std::mem::take(&mut t.houses);
            let ranges = crate::houses::lod_ranges();
            // (The quality preset scales the ranges: `quality::HouseLod`.)
            let parts = houses
                .near
                .into_iter()
                .map(|p| (p, 0u8, true))
                .chain(houses.mid.map(|p| (p, 1, true)))
                .chain(houses.far.map(|p| (p, 2, false)));
            for (part, lod, shadows) in parts {
                let range = ranges[usize::from(lod)].clone();
                let kind = ["houses near", "houses mid", "houses far"][usize::from(lod)];
                let mesh = Mesh3d(crate::mesh_kind::add(meshes, part.mesh.mesh(), kind));
                let at = Transform::from_translation(Vec3::from(part.origin));
                let mut e = match house {
                    Some(h) => c.spawn((mesh, MeshMaterial3d(h.clone()))),
                    None => c.spawn((mesh, MeshMaterial3d(mat.clone()))),
                };
                e.insert((
                    at,
                    range,
                    CameraInteraction::Solid,
                    TileDetail,
                    crate::quality::HouseLod(lod),
                ));
                if !shadows {
                    e.insert(NotShadowCaster);
                }
            }
            // A phone's near chunks: their meshes come near a camera, for the
            // ones in range in this frame or right after it
            // ([`crate::lazy_houses`]).
            let lazy = houses.near_lazy.map(Arc::new);
            let wait = if again {
                0
            } else {
                crate::lazy_houses::AFTER_TILE_FRAMES + 1
            };
            for (chunk, houses) in lazy.iter().flat_map(|h| (0..h.len()).map(move |i| (i, h))) {
                c.spawn((
                    crate::lazy_houses::LazyHouses {
                        houses: houses.clone(),
                        chunk,
                        wait,
                        material: house.cloned().ok_or_else(|| mat.clone()),
                    },
                    Transform::from_translation(Vec3::from(houses.origin(chunk))),
                    Visibility::default(),
                    ranges[0].clone(),
                    CameraInteraction::Solid,
                    TileDetail,
                    crate::quality::HouseLod(0),
                ));
            }
            if !t.bridges.is_empty() {
                // With the houses' material (realism plan TX2b).
                let mesh = Mesh3d(crate::mesh_kind::add(meshes, t.bridges.mesh(), "bridges"));
                match house {
                    Some(h) => c.spawn((mesh, MeshMaterial3d(h.clone()))),
                    None => c.spawn((mesh, MeshMaterial3d(mat.clone()))),
                }
                .insert(CameraInteraction::Solid);
            }
            let walls = std::mem::take(&mut t.road_walls);
            // One box for the tile's road meshes: their ranges switch at the
            // same distance, to the same point.
            let road_bounds = crate::quality::RoadBounds::of([&t.roads, &t.roads_far, &t.overlays]);
            if !t.roads.is_empty() {
                let mesh = Mesh3d(crate::mesh_kind::add(
                    meshes,
                    std::mem::take(&mut t.roads).road_mesh(),
                    "roads",
                ));
                // Roads and their markings lie on the terrain: no shadows of
                // their own (spec 4.5). In full near the camera, simplified
                // beyond where the quality level says (*Roads by distance*,
                // `quality::road_range`).
                let near = (
                    RoadLod::Near,
                    road_range(&preset, RoadLod::Near),
                    road_bounds.clone(),
                );
                match roads {
                    Some(road) => c.spawn((
                        mesh,
                        MeshMaterial3d(road.strips.clone()),
                        crate::world::FlatOverlay,
                        CameraInteraction::Solid,
                        near,
                    )),
                    None => c.spawn((
                        mesh,
                        MeshMaterial3d(mat.clone()),
                        crate::world::FlatOverlay,
                        CameraInteraction::Solid,
                        near,
                    )),
                };
                // The walls beside them, with the houses' material
                // (`road_walls`): where the road is in full. No shadows, as
                // the road they were part of; the far mesh has its own.
                if !walls.is_empty() {
                    let mesh = Mesh3d(crate::mesh_kind::add(meshes, walls.mesh(), "road walls"));
                    match house {
                        Some(h) => c.spawn((mesh, MeshMaterial3d(h.clone()))),
                        None => c.spawn((mesh, MeshMaterial3d(mat.clone()))),
                    }
                    .insert((
                        NotShadowCaster,
                        CameraInteraction::Solid,
                        RoadLod::Near,
                        road_range(&preset, RoadLod::Near),
                        road_bounds.clone(),
                    ));
                }
                if !t.roads_far.is_empty() {
                    let mesh = Mesh3d(crate::mesh_kind::add(
                        meshes,
                        std::mem::take(&mut t.roads_far).road_mesh(),
                        "roads far",
                    ));
                    let far = (
                        RoadLod::Far,
                        road_range(&preset, RoadLod::Far),
                        road_bounds.clone(),
                    );
                    match roads {
                        Some(road) => c.spawn((
                            mesh,
                            MeshMaterial3d(road.strips.clone()),
                            crate::world::FlatOverlay,
                            far,
                        )),
                        None => {
                            c.spawn((mesh, MeshMaterial3d(mat), crate::world::FlatOverlay, far))
                        }
                    };
                }
            }
            // Crossings, stop and give-way lines: blended over the road; over
            // the far roads the same mesh as much higher as they lie.
            if let (Some(road), false) = (roads, t.overlays.is_empty()) {
                let mesh = crate::mesh_kind::add(
                    meshes,
                    std::mem::take(&mut t.overlays).road_mesh(),
                    "road overlays",
                );
                for (lod, up) in [
                    (RoadLod::Near, 0.0),
                    (RoadLod::FarOverlay, crate::road_far::FAR_OVERLAY_LIFT_M),
                ] {
                    c.spawn((
                        Mesh3d(mesh.clone()),
                        MeshMaterial3d(road.overlays.clone()),
                        Transform::from_xyz(0.0, up, 0.0),
                        crate::world::FlatOverlay,
                        lod,
                        road_range(&preset, lod),
                        road_bounds.clone(),
                    ));
                }
            }
            // The plants in chunks (spec §14 Phase 8 T8): the near models
            // up to `vegetation::NEAR_FADE_M`, the far ones beyond, as far as
            // the quality preset says, cross-faded. The near meshes are
            // built only near a camera (`vegetation::lazy_plants`).
            // Banana plants and vine rows: up close only.
            for chunk in std::mem::take(&mut t.plants.details) {
                c.spawn((
                    crate::render_counts::PlantInstances {
                        count: chunk.near.plants.len() as u32,
                        level: crate::render_counts::PlantLevel::Near,
                    },
                    crate::vegetation::LazyPlants::detail(chunk.near, materials.trees.clone()),
                    Transform::from_translation(Vec3::from(chunk.origin)),
                    Visibility::default(),
                    CameraInteraction::SeeThrough,
                    TileDetail,
                    crate::quality::detail_plant_range(),
                ));
            }
            for chunk in std::mem::take(&mut t.plants.chunks) {
                let at = Transform::from_translation(Vec3::from(chunk.origin));
                let near = std::sync::Arc::new(chunk.near);
                // Plant instances by level, for the render counters
                // (spec 11.4.2 *Render counters*).
                let near_count = crate::render_counts::PlantInstances {
                    count: near.plants.len() as u32,
                    level: crate::render_counts::PlantLevel::Near,
                };
                let far_count = crate::render_counts::PlantInstances {
                    count: chunk.far_plants as u32,
                    level: crate::render_counts::PlantLevel::Far,
                };
                if !near.is_empty() {
                    c.spawn((
                        near_count,
                        crate::vegetation::LazyPlants::near_shared(
                            near.clone(),
                            materials.trees.clone(),
                        ),
                        at,
                        Visibility::default(),
                        CameraInteraction::SeeThrough,
                        TileDetail,
                        crate::quality::near_tree_range(),
                    ));
                }
                // A limited tree range: the far mesh only near the camera,
                // built from the recipes (spec 14 Phase 10, 10G) – also when
                // the tile was built for one and the range is unlimited now
                // (its far mesh left out, B7).
                if (lazy_far_trees.is_some() || chunk.far.mesh.indices.is_empty())
                    && chunk.far_plants > 0
                    && !near.plants.is_empty()
                {
                    c.spawn((
                        far_count,
                        crate::tree_path::FarTrees,
                        crate::vegetation::LazyPlants::far(
                            near.clone(),
                            materials.trees.clone(),
                            lazy_far_trees.unwrap_or(f32::INFINITY),
                        ),
                        at,
                        Visibility::default(),
                        CameraInteraction::SeeThrough,
                        TileDetail,
                        crate::quality::far_tree_range(None),
                        crate::quality::TileTrees,
                    ));
                } else if !chunk.far.mesh.indices.is_empty() {
                    c.spawn((
                        far_count,
                        crate::tree_path::FarTrees,
                        chunk
                            .far
                            .components(meshes, materials.trees.clone(), "plants far"),
                        MeshMaterial3d(materials.trees.clone()),
                        at,
                        CameraInteraction::SeeThrough,
                        TileDetail,
                        crate::quality::far_tree_range(None),
                        crate::quality::TileTrees,
                    ));
                }
            }
            // Street lamps (spec §14 Phase 9 S2): poles in the vertex
            // colours, the heads glowing at night.
            if !lamps.poles.is_empty() {
                c.spawn((
                    Mesh3d(crate::mesh_kind::add(meshes, lamps.poles.mesh(), "lamps")),
                    MeshMaterial3d(materials.vertex_coloured.clone()),
                    TileDetail,
                ));
            }
            if let (Some(heads), false) = (lamp_heads, lamps.heads.is_empty()) {
                c.spawn((
                    Mesh3d(crate::mesh_kind::add(meshes, lamps.heads.mesh(), "lamps")),
                    MeshMaterial3d(heads.clone()),
                    NotShadowCaster,
                    TileDetail,
                ));
            }
            // Lamps with a `lod1` (spec 16H Q24 (a)): near and far by
            // cell, switched at 60 m like every prop.
            for cell in lamps.lod {
                let at = Transform::from_translation(Vec3::from(cell.origin));
                let near = crate::lod::PROP.near_range();
                let far = crate::lod::PROP.far_range(None);
                for (range, [poles, heads]) in [(near, cell.near), (far, cell.far)] {
                    if !poles.is_empty() {
                        c.spawn((
                            Mesh3d(crate::mesh_kind::add(meshes, poles.mesh(), "lamps")),
                            MeshMaterial3d(materials.vertex_coloured.clone()),
                            at,
                            range.clone(),
                            TileDetail,
                        ));
                    }
                    if let (Some(h), false) = (lamp_heads, heads.is_empty()) {
                        c.spawn((
                            Mesh3d(crate::mesh_kind::add(meshes, heads.mesh(), "lamps")),
                            MeshMaterial3d(h.clone()),
                            at,
                            range,
                            NotShadowCaster,
                            TileDetail,
                        ));
                    }
                }
            }
            // World objects (spec §14 Phase 12 K3): per chunk, up to
            // `obstacles::DRAW_M`; the road barriers only with
            // `display.road_barriers` (Q7).
            // Near-field ground detail (spec §4.6.2): chunks near the
            // roads, their meshes built near a camera
            // (`ground_detail::lazy_ground`).
            if let Some(pkg) = &detail_pkg {
                crate::ground_detail::spawn_chunks(c, pkg, id.0, ground_detail);
            }
            for chunk in obstacles.chunks {
                let range = chunk.range();
                let at = Transform::from_translation(Vec3::from(chunk.origin));
                if chunk.surface == crate::obstacles::Surface::Leaves {
                    // Hedges: leaves, see-through like the trees.
                    let trees = materials.trees.clone();
                    c.spawn((
                        crate::tree_path::TreeArrays::of(chunk.mesh).components(
                            meshes,
                            trees.clone(),
                            "obstacles",
                        ),
                        MeshMaterial3d(trees),
                        at,
                        range,
                        CameraInteraction::SeeThrough,
                        TileDetail,
                    ));
                    continue;
                }
                let mesh = Mesh3d(crate::mesh_kind::add(
                    meshes,
                    chunk.mesh.mesh(),
                    "obstacles",
                ));
                let mut e = match house {
                    Some(h) => c.spawn((mesh, MeshMaterial3d(h.clone()))),
                    None => {
                        let plain = materials.vertex_coloured.clone();
                        c.spawn((mesh, MeshMaterial3d(plain)))
                    }
                };
                e.insert((at, range));
                if chunk.road {
                    e.insert((Visibility::Hidden, crate::obstacles::RoadBarrierMesh));
                } else {
                    e.insert(TileDetail);
                }
            }
        })
        .id();
    if let Some(c) = ground_colours {
        commands.entity(parent).insert(c);
    }
    streamer.ground_changed = true;
    if let Some(old) = streamer.loaded.insert(id, parent) {
        if both {
            commands.entity(parent).insert((
                Visibility::Hidden,
                crate::tile_swap::IncomingTile { replaces: old },
            ));
            streamer
                .swaps
                .insert(id, crate::tile_swap::Swap::new(old, old_terrain));
        } else {
            commands.entity(old).try_despawn();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ocw_world::buildings::{BuildingKind, Roof};
    use ocw_world::geo::Projection;

    use super::*;

    mod swap;

    fn package() -> WorldPackage {
        let key = TileKey { x: 0, z: 0 };
        let n = 11;
        let tile = Tile {
            key,
            heights: (0..n * n).map(|i| (i % n) as f32).collect(), // rising 1 m per 10 m in x
            roads: vec![RoadStrip {
                class: RoadClass::Secondary,
                width_m: 6.0,
                points: (0..11).map(|i| [i as f32 * 10.0, 5.0, 50.0]).collect(),
                surface: ocw_world::RoadSurface::Asphalt,
                dress: ocw_world::RoadDress::of_class(RoadClass::Secondary, 6.0),
                lit: ocw_world::RoadLit::Unknown,
                condition: Default::default(),
            }],
        };
        WorldPackage {
            name: "t".into(),
            origin: (47.0, 9.0),
            tile_size_m: 100.0,
            samples: n as u32,
            tiles: BTreeMap::from([(key, tile)]),
            graph: None,
            landuse: None,
            buildings: None,
            bridges: None,
            routes: Vec::new(),
            region: None,
            time_zone: None,
            look: Default::default(),
            obstacles: None,
            places: None,
            junctions: None,
            traffic: None,
            aero: None,
            projection: None,
        }
    }

    #[test]
    fn a_stream_clears_the_road_even_when_the_road_mesh_is_packed_early() {
        use ocw_world::water_lines::{WaterLine, WaterLines};
        let mut pkg = package();
        let key = TileKey { x: 0, z: 0 };
        let line = WaterLine {
            width_m: 2.,
            points: [45., 50., 55.].map(|z| [50., 5.2, z, 2.]).into(),
        };
        pkg.look.water_lines = Some(WaterLines::from_lines(&[line], 100.));
        let normal = build_tile_meshes(&pkg, key).unwrap();
        let lean = build_tile_meshes_look(
            &pkg,
            key,
            None,
            &TileLook {
                lean: true,
                ..Default::default()
            },
        )
        .unwrap();
        let places = normal.water.places();
        // Banks and middle where the road's own centre line lies.
        let over: Vec<_> = places.iter().filter(|p| p[2] == 50.0).collect();
        assert!(over.len() >= 3);
        assert!(over.iter().all(|p| p[1] < 5.0), "{over:?}");
        assert_eq!(places, lean.water.places());
    }

    #[test]
    fn packed_attributes_match_round_at_every_half_step() {
        use bevy::mesh::VertexAttributeValues as V;

        fn samples(scale: u16) -> impl Iterator<Item = f32> {
            (0..scale).flat_map(move |i| {
                let v = (f32::from(i) + 0.5) / f32::from(scale);
                [v.next_down(), v, v.next_up()]
            })
        }
        let normals: Vec<_> = samples(32767)
            .chain([0.0, -0.0, 1.0, 1.1, f32::NAN, f32::INFINITY])
            .map(|x| [x, -x, 0.0])
            .collect();
        let V::Snorm16x4(n) = pack_normals(&normals) else {
            panic!("packed normals");
        };
        assert_eq!(n.len(), normals.len());
        for (v, packed) in normals.iter().zip(n) {
            let q = (v[0].clamp(-1.0, 1.0) * 32767.0).round() as i16;
            assert_eq!(packed, [q, -q, 0, 0], "{v:?}");
        }
        let colours: Vec<_> = samples(65535).map(|x| [x, 0.0, 0.5, 1.0]).collect();
        let Some(V::Unorm16x4(c)) = pack_colors(&colours) else {
            panic!("packed colours");
        };
        assert_eq!(c.len(), colours.len());
        for (v, packed) in colours.iter().zip(c) {
            assert_eq!(packed, v.map(|x| (x * 65535.0).round() as u16), "{v:?}");
        }
        for x in [-0.01, 1.01, f32::NAN, f32::INFINITY] {
            assert!(pack_colors(&[[x; 4]]).is_none());
        }
    }

    /// The memory per resident tile (spec §14 Phase 10 B2): meshes up to
    /// 65,536 vertices get 16-bit indices with the same values, larger
    /// ones keep 32 bits.
    /// The packed vertex formats (10G *The first tiles' GPU memory*): a
    /// terrain vertex of a land-use tile takes 28 bytes instead of 48, a
    /// house's 48 instead of 56 (its colours carry codes), a road's 44.
    #[test]
    fn tile_meshes_upload_in_packed_vertex_formats() {
        use bevy::mesh::VertexAttributeValues as V;
        let stride = |m: &Mesh| m.get_mesh_vertex_buffer_layout(&mut Default::default());
        let arrays = |colour: [f32; 4], uv_sets: usize| MeshArrays {
            positions: vec![[0.0; 3]; 3],
            normals: vec![[0.0, 1.0, 0.0], [0.6, 0.8, 0.0], [-1.0, 0.0, 0.0]],
            colors: vec![colour; 3],
            uvs: if uv_sets > 0 {
                vec![[0.5; 2]; 3]
            } else {
                Vec::new()
            },
            uvs_b: if uv_sets > 1 {
                vec![[3.0; 2]; 3]
            } else {
                Vec::new()
            },
            indices: vec![0, 1, 2],
            packed: None,
        };
        // A land-use terrain: white vertices, the colour map colours it.
        let mut terrain = arrays([1.0; 4], 1);
        terrain.drop_white();
        assert!(terrain.colors.is_empty());
        let m = terrain.mesh();
        assert!(m.attribute(Mesh::ATTRIBUTE_COLOR).is_none());
        assert_eq!(stride(&m).0.layout().array_stride, 28);
        // Normals in 16 bits, nearly unchanged.
        let Some(V::Snorm16x4(n)) = m.attribute(ATTRIBUTE_NORMAL_PACKED) else {
            panic!("packed normals");
        };
        assert_eq!(n[0], [0, 32767, 0, 0]);
        assert_eq!(n[1], [19660, 26214, 0, 0]);
        assert_eq!(n[2], [-32767, 0, 0, 0]);
        // Colours within 0 – 1 in 16 bits; a tinted terrain keeps them.
        let mut tinted = arrays([0.2, 0.5, 0.1, 1.0], 1);
        tinted.drop_white();
        let m = tinted.mesh();
        let Some(V::Unorm16x4(c)) = m.attribute(ATTRIBUTE_COLOR_PACKED) else {
            panic!("packed colours");
        };
        assert_eq!(c[0], [13107, 32768, 6554, 65535]);
        assert_eq!(stride(&m).0.layout().array_stride, 36);
        // A house's colours carry codes (alpha 3): floats, as before.
        let m = arrays([0.2, 0.5, 0.1, 3.0], 2).mesh();
        assert!(matches!(
            m.attribute(Mesh::ATTRIBUTE_COLOR),
            Some(V::Float32x4(_))
        ));
        // 12 + 8 + 16 + 8 + 4 (its codes in 16-bit floats).
        assert_eq!(stride(&m).0.layout().array_stride, 48);
        // A road: the half width over ROAD_HALF_SCALE, colours in 16 bits
        // (44 bytes instead of 56); the shader multiplies it back.
        let m = arrays([0.2, 0.5, 0.1, 3.75], 2).road_mesh();
        let Some(V::Unorm16x4(c)) = m.attribute(ATTRIBUTE_COLOR_PACKED) else {
            panic!("packed road colours");
        };
        assert!((f32::from(c[0][3]) / 65535.0 * ROAD_HALF_SCALE - 3.75).abs() < 0.001);
        assert!(
            include_str!("road.wesl").contains(&format!(
                "const ROAD_HALF_SCALE: f32 = {ROAD_HALF_SCALE:.1};"
            )),
            "road.wesl's scale"
        );
        // Whole codes up to 2048 in 16-bit floats (uv_b = 3.0 here): 40.
        assert!(matches!(
            m.attribute(ATTRIBUTE_UV_1_CODES),
            Some(V::Float16x2(b)) if b[0][0].to_f32() == 3.0
        ));
        assert_eq!(stride(&m).0.layout().array_stride, 40);
        // Codes beyond (a road's seed bits) or fractions stay floats.
        assert!(pack_codes(&[[2049.0, 0.0]]).is_none());
        assert!(pack_codes(&[[0.5, 0.0]]).is_none());
        assert!(pack_codes(&[[2048.0, -7.0]]).is_some());
        // The same attribute ids: the shaders' locations stay.
        assert_eq!(ATTRIBUTE_NORMAL_PACKED.id, Mesh::ATTRIBUTE_NORMAL.id);
        assert_eq!(ATTRIBUTE_COLOR_PACKED.id, Mesh::ATTRIBUTE_COLOR.id);
    }

    /// A phone's reach (10G): of the 3 × 3 tiles around the rider only
    /// those whose ground is within the reach are meshed; a meshed tile
    /// goes again only beyond the reach and a margin.
    #[test]
    fn a_phones_reach_meshes_only_the_near_neighbour_tiles() {
        let mut p = package();
        let t = p.tiles[&TileKey { x: 0, z: 0 }].clone();
        p.tiles = (-1..=1)
            .flat_map(|z| (-1..=1).map(move |x| TileKey { x, z }))
            .map(|key| (key, Tile { key, ..t.clone() }))
            .collect();
        let set = WorldSet::new("r", Arc::new(p));
        let at = [20.0, 50.0];
        let focus = riding_focus(at);
        let mut rings = wanted_tile_rings(&set, &focus);
        assert_eq!(rings.len(), 9);
        let id = |x, z| (0, TileKey { x, z });
        assert_eq!(tile_distance(&set, id(0, 0), at), 0.0);
        assert_eq!(tile_distance(&set, id(-1, 0), at), 20.0);
        assert!((tile_distance(&set, id(-1, -1), at) - 50f64.hypot(20.0)).abs() < 1e-9);
        let mut near = rings.clone();
        within_reach(&set, &mut near, at, &[], Some(30.0));
        let sorted = |r: &[(i32, TileId)]| {
            let mut k: Vec<TileId> = r.iter().map(|r| r.1).collect();
            k.sort();
            k
        };
        assert_eq!(sorted(&near), vec![id(-1, 0), id(0, 0)]);
        // The road ahead runs north into tile (0, 1): it is meshed too.
        let ahead = [[20.0, 60.0], [20.0, 90.0], [20.0, 110.0]];
        within_reach(&set, &mut rings, at, &ahead, Some(30.0));
        assert_eq!(sorted(&rings), vec![id(-1, 0), id(0, 0), id(0, 1)]);
        // Without a reach: all nine.
        let mut all = wanted_tile_rings(&set, &focus);
        within_reach(&set, &mut all, at, &[], None);
        assert_eq!(all.len(), 9);
        // Dropped beyond reach + margin and off the road only; the own tile
        // never.
        let loaded = [id(0, 0), id(-1, 0), id(1, 0), id(0, 1)];
        assert!(
            beyond_reach(&set, &loaded, at, &ahead, 30.0 + REACH_DROP_MARGIN_M)
                .next()
                .is_none()
        );
        let gone: Vec<TileId> = beyond_reach(&set, &loaded, at, &ahead, 10.0).collect();
        assert_eq!(gone, vec![id(-1, 0), id(1, 0)]);
        let gone: Vec<TileId> = beyond_reach(&set, &loaded, at, &[], 10.0).collect();
        assert_eq!(gone, vec![id(-1, 0), id(1, 0), id(0, 1)]);
        // The memory guard's last reach keeps a neighbour twice as far, not
        // 150 m farther.
        assert_eq!(drop_margin(200.0), REACH_DROP_MARGIN_M);
        assert_eq!(drop_margin(40.0), 40.0);
    }

    #[test]
    fn small_meshes_get_16_bit_indices() {
        let small = indices(vec![0, 1, 65_535], 65_536);
        assert!(matches!(&small, Indices::U16(v) if v == &[0, 1, 65_535]));
        let large = indices(vec![0, 65_536], 65_537);
        assert!(matches!(&large, Indices::U32(v) if v == &[0, 65_536]));
        let m = MeshArrays {
            positions: vec![[0.0; 3]; 3],
            normals: vec![[0.0, 1.0, 0.0]; 3],
            colors: vec![[1.0; 4]; 3],
            indices: vec![0, 1, 2],
            ..Default::default()
        }
        .mesh();
        assert!(matches!(m.indices(), Some(Indices::U16(v)) if v == &[0, 1, 2]));
    }

    #[test]
    fn terrain_mesh_matches_the_heights_and_faces_up() {
        let p = package();
        let m = terrain_arrays(&p, &p.tiles[&TileKey { x: 0, z: 0 }]);
        assert_eq!(m.positions.len(), 121);
        assert_eq!(m.indices.len(), 10 * 10 * 6);
        assert_eq!(m.positions[5], [50.0, 5.0, 0.0]);
        for tri in m.indices.chunks(3) {
            let [a, b, c] = [0, 1, 2].map(|j| Vec3::from(m.positions[tri[j] as usize]));
            assert!((b - a).cross(c - a).y > 0.0);
        }
        // 10 % slope in x: normal tilts towards -x.
        assert!(m.normals[60][0] < -0.05);
    }

    #[test]
    fn road_strips_have_surface_and_edges() {
        let p = package();
        let m = road_arrays(&p.tiles[&TileKey { x: 0, z: 0 }].roads);
        // Surface: 11 points × 2; per side the edge top, the lip, the
        // shoulder (outer and its own inner row), the skirt's wall-coded
        // copy of the outer row (no triangle mixes vertex codes) and the
        // skirt bottom.
        assert_eq!(m.positions.len(), 22 + 2 * 6 * 11);
        // Surface is 6 m wide (z 47 … 53), slightly above the centreline.
        assert!((m.positions[0][2] - 47.0).abs() < 1e-4 || (m.positions[0][2] - 53.0).abs() < 1e-4);
        assert!((m.positions[0][1] - 5.02).abs() < 1e-4);
        // Without terrain the skirts reach the plain depth down.
        let min_y = m
            .positions
            .iter()
            .map(|p| p[1])
            .fold(f32::INFINITY, f32::min);
        assert!(min_y < 5.0 - 1.5);
    }

    /// `p` with a concrete bridge of 40 m on its road.
    fn with_bridge(mut p: WorldPackage) -> WorldPackage {
        use ocw_world::bridges::{Bridge, BridgeMaterial, BridgeSource, BridgeStructure, Railing};
        let key = TileKey { x: 0, z: 0 };
        p.bridges = Some(BTreeMap::from([(
            key,
            vec![Bridge {
                edge: ocw_world::graph::EdgeId(1),
                osm_way: 1,
                structure: BridgeStructure::Beam,
                material: BridgeMaterial::Concrete,
                source: BridgeSource::Water,
                railing: Railing::Parapet,
                width_m: 6.0,
                deck_m: 0.6,
                points: vec![[30.0, 5.0, 50.0], [70.0, 5.0, 50.0]],
                abutment_foot_y: [3.0, 3.0],
                piers: vec![],
                arches: vec![],
                rails: None,
                sides: Default::default(),
            }],
        )]));
        p
    }

    /// Spec §4.8.6: a bridge of the `BRDG` section is drawn with its tile,
    /// and the road strip on its deck has no skirt or shoulder hanging
    /// below it; off the deck the road stands on a wall where the ground
    /// falls away, and a cutting gets a narrow verge (Phase 8 T5).
    #[test]
    fn bridges_are_drawn_and_their_strips_have_no_skirt() {
        let key = TileKey { x: 0, z: 0 };
        let t = build_tile_meshes(&with_bridge(package()), key).unwrap();
        assert!(!t.bridges.indices.is_empty());
        // Points 3 … 7 lie on the deck: nothing of the road hangs below it.
        let on_deck: Vec<f32> = t
            .roads
            .positions
            .iter()
            .filter(|q| (29.9..=70.1).contains(&q[0]))
            .map(|q| q[1])
            .collect();
        assert!(!on_deck.is_empty());
        assert!(on_deck.iter().all(|&y| y >= 5.02 - 1e-3), "{on_deck:?}");
        let mut walls = t.road_walls.positions.iter();
        assert!(!walls.any(|q| (30.1..69.9).contains(&q[0])));
        // At x = 0 the road is 5 m above the terrain: a wall reaches down
        // to 0.3 m below the ground there (not a floating slab).
        let lowest = t
            .roads
            .positions
            .iter()
            .chain(&t.road_walls.positions)
            .map(|q| q[1])
            .fold(f32::INFINITY, f32::min);
        assert!((lowest - (-0.3)).abs() < 0.05, "{lowest}");
        // Beyond the last tile (x = 100 is the next tile's edge here) there
        // is no terrain: the plain 2 m skirt, not a 40 m wall.
        let at_end: Vec<f32> = t
            .roads
            .positions
            .iter()
            .filter(|q| q[0] > 99.0)
            .map(|q| q[1])
            .collect();
        assert!(
            at_end
                .iter()
                .all(|&y| y >= 5.02 - crate::road_mesh::EDGE_DEPTH_M - 1e-3),
            "{at_end:?}"
        );
        // Without the section the package draws as before.
        assert!(
            build_tile_meshes(&package(), key)
                .unwrap()
                .bridges
                .indices
                .is_empty()
        );
    }

    #[test]
    fn trees_follow_the_season() {
        use ocw_sky::season::SeasonModel;
        // Orchard trees (all deciduous) and forest trees at 450 m in
        // Liechtenstein.
        let at = |x: f32| (Vec3::new(x, 450.0, 0.0), 1.0);
        let sites: Vec<(TreeSite, Option<LandClass>)> = (0..40)
            .map(|i| (at(i as f32 * 7.3), Some(LandClass::Orchard)))
            .collect();
        let m = SeasonModel::for_place(47.14, 9.52);
        let jan = seasonal_tree_arrays(None, &sites, Some(&m.day(15.0)));
        let jul = seasonal_tree_arrays(None, &sites, Some(&m.day(182.0)));
        let oct = seasonal_tree_arrays(None, &sites, Some(&m.day(300.0)));
        // Bare in January: branches only (twig coloured, fewer vertices
        // than the round crowns of July).
        assert!(jan.positions.len() < jul.positions.len());
        let twig = crate::season::twig();
        assert!(jan.colors.iter().any(|c| (c[0] - twig[0]).abs() < 1e-6));
        // Summer green, autumn red-gold crowns.
        let reddest = |a: &MeshArrays| {
            a.colors
                .iter()
                .map(|c| c[0] - c[1])
                .fold(f32::MIN, f32::max)
        };
        assert!(reddest(&oct) > reddest(&jul) + 0.1);
        assert_eq!(jul.uvs.len(), jul.positions.len());
        assert_eq!(jul.normals.len(), jul.positions.len());
        assert!(
            jul.indices
                .iter()
                .all(|&i| (i as usize) < jul.positions.len())
        );
        // Without a season: the conifers of old, the same as tree_arrays.
        let plain: Vec<TreeSite> = sites.iter().map(|(s, _)| *s).collect();
        assert_eq!(
            seasonal_tree_arrays(None, &sites, None).positions,
            tree_arrays(&plain).positions
        );
        // Deterministic.
        assert_eq!(
            seasonal_tree_arrays(None, &sites, Some(&m.day(300.0))).colors,
            oct.colors
        );
    }

    #[test]
    fn trees_avoid_roads_and_are_deterministic() {
        let p = package();
        let tile = &p.tiles[&TileKey { x: 0, z: 0 }];
        let a = tree_arrays(&tree_sites(&p, tile));
        assert_eq!(a.positions, tree_arrays(&tree_sites(&p, tile)).positions);
        // Each tree has 14 vertices (trunk 5 + tip, crown 7 + tip); its
        // first vertex lies on the trunk ring at angle 0, i.e. at the base's z.
        assert!(!a.positions.is_empty());
        assert_eq!(a.positions.len() % 14, 0);
        for tree in a.positions.chunks(14) {
            // Corridor: half width 3 m + 5 m clearance.
            assert!(
                (tree[0][2] - 50.0).abs() >= 8.0 - 1e-3,
                "tree at z {}",
                tree[0][2]
            );
        }
        assert!(build_tile_meshes(&p, TileKey { x: 5, z: 5 }).is_none());
        // Without land use: vertex colours, no colour map, no water.
        let m = build_tile_meshes(&p, TileKey { x: 0, z: 0 }).unwrap();
        assert!(m.colour_map.is_none() && m.water.indices.is_empty());
        assert_ne!(m.terrain.colors[0], [1.0; 4]);
    }

    /// The test tile (100 m, 5 m land-use cells): forest for x < 50, a
    /// pond at x 70…90, z 0…40 (water levels at its vertices), meadow
    /// elsewhere; a building in the forest.
    /// Regression (2026-11-26, the Port d'Envalira): the bare high slopes
    /// came out sand-yellow – lowland meadow in dormant straw under the
    /// satellite's beige, the rock texture tinted towards the measured
    /// "rock" colour. Above the tree line the grass is turf between scree
    /// and rock (the splat's stony layers), the far colours are grey-brown,
    /// and the rock layer keeps its grey.
    #[test]
    fn bare_high_ground_is_turf_and_stone_not_sand() {
        let mut p = package();
        p.origin = (42.54, 1.60);
        let key = *p.tiles.keys().next().unwrap();
        p.tiles.get_mut(&key).unwrap().heights.fill(2400.0);
        let cells = 30usize;
        let classes: Vec<LandClass> = (0..cells * cells)
            .map(|j| match (j % cells) / 10 {
                0 => LandClass::Meadow,
                1 => LandClass::Rock,
                _ => LandClass::Scree,
            })
            .collect();
        let lu = LandUseTile {
            classes,
            water: Vec::new(),
        };
        p.landuse = Some(ocw_world::landuse::LandUse {
            cells: cells as u32,
            tiles: BTreeMap::from([(key, lu.clone())]),
        });
        // Andorra's measured palette and the satellite's beige there.
        let mut palette: Vec<[f32; 3]> = LandClass::ALL.iter().map(|c| land_colour(*c)).collect();
        let rgb = |c: [u8; 3]| c.map(|v| f32::from(v) / 255.0);
        palette[LandClass::Default as usize] = rgb([74, 78, 47]);
        palette[LandClass::Meadow as usize] = rgb([72, 76, 44]);
        palette[LandClass::Rock as usize] = rgb([120, 115, 81]);
        palette[LandClass::Scree as usize] = rgb([142, 130, 98]);
        let sat = SatelliteMap {
            cells: 2,
            rgb: vec![[121, 107, 85]; 4],
        };
        for doy in [200.0, 281.0] {
            let day = ocw_sky::season::SeasonModel::for_place(42.54, 1.60).day(doy);
            let map = colour_map_seasonal(
                &p,
                &p.tiles[&key],
                &lu,
                cells as u32,
                Some(&palette),
                Some(&sat),
                Some(&day),
            );
            for t in map.data[..cells * cells * 4].chunks(4) {
                let c = [t[0], t[1], t[2]].map(|v| f32::from(v) / 255.0);
                // Russet dormant turf (v6.72; a hue under 30°, red-brown)
                // is not sand.
                let russet =
                    c[0] > c[1] && c[0] > c[2] && (c[1] - c[2]) / (c[0] - c[2]).max(1e-6) < 0.5;
                assert!(
                    !crate::region_look::is_sand(c) || russet,
                    "day {doy}: {c:?}"
                );
            }
        }
        // The near ground: the meadow's corners have scree and rock.
        let s = tile_splat(&p, key, cells as u32, &crate::ground::default_mix());
        let w = |i: usize| {
            let (a, b) = (s.a[i], s.b[i]);
            [a[0], a[1], a[2], a[3], b[0], b[1], b[2], b[3]].map(|v| f32::from(v) / 255.0)
        };
        let meadow = w(5 * (cells + 1) + 5);
        assert!(
            meadow[crate::ground::SCREE] + meadow[crate::ground::ROCK] > 0.3,
            "{meadow:?}"
        );
        // Down in the valley a meadow stays a meadow.
        p.tiles.get_mut(&key).unwrap().heights.fill(1000.0);
        let s = tile_splat(&p, key, cells as u32, &crate::ground::default_mix());
        assert_eq!(s.a[5 * (cells + 1) + 5][crate::ground::MEADOW], 255);
        // The rock layer's tint keeps it grey.
        let pal = ocw_world::look::Palette {
            sources: Vec::new(),
            entries: vec![ocw_world::look::PaletteEntry {
                key: ocw_world::look::PaletteKey::Land(LandClass::Rock),
                rgb: [120, 115, 81],
                samples: 100,
                source: 0,
            }],
        };
        let means = [[0.2, 0.2, 0.2]; crate::ground::GROUND_LAYERS];
        let t = crate::region_look::layer_tints(&pal, &means)[crate::ground::ROCK];
        let tinted = Color::linear_rgb(0.2 * t[0], 0.2 * t[1], 0.2 * t[2]).to_srgba();
        assert!(!crate::region_look::is_sand([
            tinted.red,
            tinted.green,
            tinted.blue
        ]));
        assert!(t[0] / t[2] < 1.3, "{t:?}");
    }

    #[test]
    fn flights_keep_the_forest_mask_without_a_material_library() {
        let mut p = landuse_package();
        let key = TileKey { x: 0, z: 0 };
        // This fixture normally has a dry pond (meadow). Flood its
        // surveyed cells so this also exercises the water exclusion.
        for (_, surface) in &mut p
            .landuse
            .as_mut()
            .unwrap()
            .tiles
            .get_mut(&key)
            .unwrap()
            .water
        {
            *surface = 100.0;
        }
        let tile = &p.tiles[&key];
        let (lu, cells) = tile_landuse(&p, key).unwrap();
        let colours = || {
            ocw_world::looks::ground_map::GroundColours::new(&p, tile, lu, cells, None, None, None)
        };
        let flat = terrain_map(tile, cells, colours(), true);
        let textured = terrain_map(tile, cells, colours(), false);
        assert_eq!(flat.data.len(), textured.data.len());
        // The entire mip chain keeps the same daylight colour.
        let (pixels, rem) = flat.data.as_chunks::<4>();
        assert!(rem.is_empty());
        for (a, b) in pixels.iter().zip(textured.data.as_chunks::<4>().0) {
            assert_eq!(a[..3], b[..3]);
            assert_eq!(b[3], 255, "no crop survey");
        }
        let alpha = |x: usize, z: usize| flat.data[(z * 20 + x) * 4 + 3];
        assert!(alpha(2, 16) > alpha(19, 19) + 32, "wood vs meadow");
        assert_eq!(alpha(16, 3), 0, "water");
        let tile = build_tile_meshes(&p, key).unwrap();
        assert!(tile.splat.is_none());
        assert_eq!(tile.colour_map.unwrap().data, flat.data);
    }

    fn landuse_package() -> WorldPackage {
        let mut p = package();
        let key = TileKey { x: 0, z: 0 };
        let cells = 20u32;
        let classes = (0..400)
            .map(|j| {
                let (c, r) = (j % 20, j / 20);
                if (14..18).contains(&c) && r < 8 {
                    LandClass::Water
                } else if c < 10 {
                    LandClass::Forest
                } else {
                    LandClass::Meadow
                }
            })
            .collect();
        let mut water = Vec::new();
        for k in 0..=4u32 {
            for i in 6..=10u32 {
                water.push((k * 11 + i, 3.0));
            }
        }
        p.landuse = Some(ocw_world::landuse::LandUse {
            cells,
            tiles: BTreeMap::from([(key, LandUseTile { classes, water })]),
        });
        p.buildings = Some(BTreeMap::from([(
            key,
            vec![Building {
                kind: BuildingKind::House,
                outline: vec![[10.0, 70.0], [22.0, 70.0], [22.0, 78.0], [10.0, 78.0]],
                holes: vec![],
                base_y: 0.5,
                eave_y: 7.5,
                roof: Roof::Gabled { height_m: 3.0 },
                tags: Default::default(),
                parts: Default::default(),
            }],
        )]));
        p
    }

    #[test]
    fn stream_water_does_not_paint_a_strip_between_textured_tiles() {
        use ocw_world::water_lines::{WaterLine, WaterLines};
        let mut p = package();
        let keys = [0, 1].map(|x| TileKey { x, z: 0 });
        for key in keys {
            p.tiles.insert(
                key,
                Tile {
                    key,
                    heights: vec![400.; 121],
                    roads: vec![],
                },
            );
        }
        let mut lu = LandUseTile {
            classes: vec![LandClass::Meadow; 400],
            water: vec![],
        };
        lu.classes[80..120].fill(LandClass::Water);
        p.landuse = Some(ocw_world::landuse::LandUse {
            cells: 20,
            tiles: keys.map(|k| (k, lu.clone())).into(),
        });
        let line = WaterLine {
            width_m: 2.,
            points: [5., 97., 103., 195.].map(|x| [x, 395., 25., 2.]).into(),
        };
        p.look.water_lines = Some(WaterLines::from_lines(&[line], 100.));
        let look = TileLook {
            palette: Some(LandClass::ALL.iter().map(|&c| land_colour(c)).collect()),
            ..default()
        };
        let [west, east] = keys.map(|k| build_tile_meshes_look(&p, k, None, &look).unwrap());
        let edge = |tile: &TileMeshes, c| tile.splat.as_ref().unwrap().a[5 * 21 + c];
        let west = edge(&west, 20usize);
        assert_eq!(west, edge(&east, 0));
        assert_eq!(
            west[crate::ground::MEADOW],
            if crate::water::detail::banks_enabled() {
                255
            } else {
                0
            }
        );
    }

    #[test]
    fn a_stream_beside_a_wider_mapped_river_keeps_the_river_and_pond() {
        use ocw_world::water_lines::{WaterLine, WaterLines};
        let key = TileKey { x: 0, z: 0 };
        let mut p = landuse_package();
        p.tiles.get_mut(&key).unwrap().heights.fill(1.);
        // Both lines are two metres wide. The first runs through a
        // mapped riverbed. The second just tints two rows of meadow.
        let lines = [20., 70.].map(|x| WaterLine {
            width_m: 2.,
            points: [50., 95.].map(|z| [x, -4., z, 2.]).into(),
        });
        p.look.water_lines = Some(WaterLines::from_lines(&lines, 100.));
        let lu = p.landuse.as_mut().unwrap().tiles.get_mut(&key).unwrap();
        for r in 10..19 {
            for c in (2..6).chain(13..15) {
                lu.classes[r * 20 + c] = LandClass::Water;
            }
        }
        let look = TileLook {
            palette: Some(LandClass::ALL.iter().map(|&c| land_colour(c)).collect()),
            ..default()
        };
        let m = build_tile_meshes_look(&p, key, None, &look).unwrap();
        let colours = m.colour_map.unwrap();
        let blue = |c: usize, r: usize| {
            let at = (r * 20 + c) * 4;
            let t = &colours.data[at..at + 3];
            t[2] > t[0].max(t[1])
        };
        assert!(blue(4, 15), "the wider river lost its bed");
        assert!(blue(15, 1), "the pond lost its levels");
        let s = m.splat.unwrap();
        let sand = |c: usize, r: usize| {
            let i = r * 21 + c;
            [s.a[i], s.b[i]].concat()[crate::ground::SAND]
        };
        assert!(sand(4, 15) > 100 && sand(16, 1) > 100);
        assert_eq!(sand(14, 15) == 0, crate::water::detail::banks_enabled());
    }

    #[test]
    fn a_stream_line_inside_a_diagonal_or_offset_river_keeps_the_whole_bed() {
        use ocw_world::water_lines::{WaterLine, WaterLines};
        let key = TileKey { x: 0, z: 0 };
        for diagonal in [false, true] {
            let mut p = landuse_package();
            // The line either hugs the east bank or follows a diagonal.
            // In both cases its middle can be two cells from the first
            // water cell outside the line's own rasterised width.
            let line = WaterLine {
                width_m: 2.,
                points: [5., 95.]
                    .map(|z| [if diagonal { z } else { 50. }, 1., z, 2.])
                    .into(),
            };
            p.look.water_lines = Some(WaterLines::from_lines(&[line], 100.));
            let lu = p.landuse.as_mut().unwrap().tiles.get_mut(&key).unwrap();
            lu.water.clear();
            lu.classes.fill(LandClass::Meadow);
            for r in 1..19 {
                for c in 1_usize..19 {
                    let bed = if diagonal {
                        c.abs_diff(r) <= 2
                    } else {
                        (7..=10).contains(&c)
                    };
                    if bed {
                        lu.classes[r * 20 + c] = LandClass::Water;
                    }
                }
            }
            let (lu, cells) = tile_landuse(&p, key).unwrap();
            let banks = crate::water::detail::bank_colours(&p, key, None, lu, cells);
            let classes = &banks.as_ref().unwrap_or(lu).classes;
            for r in 4..16 {
                let c = if diagonal { r } else { 10 };
                assert_eq!(
                    classes[r * 20 + c],
                    LandClass::Water,
                    "row {r}, diagonal {diagonal}"
                );
            }
        }
    }

    #[test]
    fn detailed_water_and_its_bed_replace_both_fallbacks_together() {
        use ocw_world::water_detail::{Cell, Face, Surface, Vertex, WaterTile};
        use ocw_world::water_lines::{WaterLine, WaterLines};
        let key = TileKey { x: 0, z: 0 };
        let mut p = landuse_package();
        let line = WaterLine {
            width_m: 2.,
            points: vec![[70., 3., 15., 2.], [80., 3., 15., 2.]],
        };
        p.look.water_lines = Some(WaterLines::from_lines(&[line], 100.));
        let old = build_tile_meshes(&p, key).unwrap();
        let vertices = [[70., 10.], [80., 10.], [70., 20.], [80., 20.], [75., 15.]]
            .map(|[x, z]| Vertex {
                bed: [x, if x == 75. { 2.7 } else { 3. }, z],
                level: 3.,
                flow: [0.5, 0.],
                station_m: x,
                shore_m: 1.,
            })
            .to_vec();
        let faces = [[0, 2, 4], [2, 3, 4], [3, 1, 4], [1, 0, 4]]
            .map(|indices| Face {
                indices,
                surface: Surface::Stream,
            })
            .to_vec();
        let patch = WaterTile {
            size_m: 100.,
            vertices,
            cells: BTreeMap::from([(
                17,
                Cell {
                    replace_area: true,
                    faces,
                },
            )]),
            replaced: [[0, 0]].into(),
        };
        patch.check(11).unwrap();
        p.look.water_detail.insert(key, Arc::new(patch));
        let m = build_tile_meshes(&p, key).unwrap();
        let tint = |mesh: &TileMeshes| {
            let rgba = &mesh.colour_map.as_ref().unwrap().data;
            rgba[..20 * 20 * 4].as_chunks::<4>().0.to_vec()
        };
        // One 10 m replacement covers four 5 m water cells.
        let (lu, cells) = tile_landuse(&p, key).unwrap();
        let patch = &p.look.water_detail[&key];
        let banks = crate::water::detail::bank_colours(&p, key, Some(patch), lu, cells);
        let classes = &banks.as_ref().unwrap_or(lu).classes;
        let before = tint(&old);
        let after = tint(&m);
        for i in 0..400 {
            let fitted = (14..16).contains(&(i % 20)) && (2..4).contains(&(i / 20));
            assert_eq!(
                classes[i] != lu.classes[i],
                fitted && crate::water::detail::banks_enabled()
            );
            // (The cells beside it lie at the shore now, not in open water.)
            let beside = (13..17).contains(&(i % 20)) && (1..5).contains(&(i / 20));
            assert!(beside || before[i] == after[i], "cell {i}");
        }
        // The rest of the tile's water is known still.
        assert!(banks.is_none_or(|b| b.water == lu.water));
        // One six-index grid cell and the ribbon out, four new triangles
        // in each mesh. The road strip stays unchanged.
        assert_eq!(m.terrain.indices.len(), old.terrain.indices.len() + 6);
        let ribbon_kind = if crate::water::detail::banks_enabled() {
            crate::water::KIND_DRAPED
        } else {
            crate::water::KIND_RIVER
        };
        let ribbon = (old.water.indices.iter())
            .filter(|&&i| old.water.uvs[i as usize][1] == ribbon_kind)
            .count();
        assert!(ribbon >= 12);
        assert_eq!(
            m.water.indices.len(),
            old.water.indices.len() - 6 - ribbon + 12
        );
        assert_eq!(m.roads.positions, old.roads.positions);
        assert_eq!(m.roads.indices, old.roads.indices);
        for arrays in [&m.terrain, &m.water] {
            let n = arrays.positions.len();
            assert_eq!(n, arrays.colors.len());
            assert_eq!(n, arrays.uvs.len());
            assert_eq!(n, arrays.normals.len());
            assert!(arrays.indices.iter().all(|&i| (i as usize) < n));
        }
        assert_eq!(m.terrain.positions.len(), m.terrain.uvs_b.len());
        assert!(old.water.uvs_b.is_empty());
        if matches!(std::env::var("OCW_WATER_FLOW").as_deref(), Ok("0" | "off")) {
            assert!(m.water.uvs_b.is_empty());
        } else {
            assert_eq!(m.water.positions.len(), m.water.uvs_b.len());
            assert_eq!(m.water.uvs_b.iter().filter(|&&v| v == [0.5, 0.]).count(), 5);
            let kind = if crate::water::detail::banks_enabled() {
                crate::water::KIND_STREAM
            } else {
                crate::water::KIND_RIVER
            };
            assert!(
                m.water
                    .uvs_b
                    .iter()
                    .zip(&m.water.uvs)
                    .all(|(&v, &uv)| uv[1] == kind || v == [0.; 2])
            );
        }
        let g = TileGround::new(&p, key, Some(&m.terrain));
        assert!((g.height(75., 15.).unwrap() - 2.7).abs() < 0.001);
        assert_eq!(g.height(55., 15.), Some(5.5));
        let lean = build_tile_meshes_look(
            &p,
            key,
            None,
            &TileLook {
                lean: true,
                ..default()
            },
        )
        .unwrap();
        assert_eq!(lean.water.places(), m.water.places());
        assert_eq!(lean.terrain.places(), m.terrain.places());
        let west = |q: [f64; 2]| q[0] < 65.;
        let cut = build_tile_meshes_kept(&p, key, Some(&west)).unwrap();
        assert_eq!(cut.terrain.positions.len(), old.terrain.positions.len());
        // A later client cut at a formerly dry corner must disable
        // the whole patch. The matching mesh still accepts it.
        let mut terrain = terrain_arrays(&p, &p.tiles[&key]);
        let corner = &mut terrain.positions[11 + 7];
        let saved = p.look.water_detail[&key].clone();
        let tile = Arc::make_mut(p.look.water_detail.get_mut(&key).unwrap());
        tile.vertices[0].shore_m = -10.;
        tile.vertices[0].bed[1] = corner[1];
        tile.vertices[0].level = corner[1];
        assert!(crate::water::detail::active(&p, key, None, &terrain).is_some());
        terrain.positions[11 + 7][1] -= 0.1;
        assert!(crate::water::detail::active(&p, key, None, &terrain).is_none());
        p.look.water_detail.insert(key, saved);
        // Missing dependencies keep the entire original terrain and area.
        p.look.water_lines = None;
        let without = build_tile_meshes(&p, key).unwrap();
        assert_eq!(without.terrain.indices, old.terrain.indices);
        // (Under the stream that is gone now the ground is land, and the
        // cells beside it lie at a shore.)
        for (i, (a, b)) in tint(&without).iter().zip(&before).enumerate() {
            assert!(a == b || ((13..17).contains(&(i % 20)) && (1..5).contains(&(i / 20))));
        }
        assert_eq!(
            without.water.indices.len(),
            old.water.indices.len() - ribbon
        );
    }

    #[test]
    fn a_package_draws_only_the_ground_it_owns() {
        // Keep the west half (x < 50 m) of the land-use tile.
        let p = landuse_package();
        let key = TileKey { x: 0, z: 0 };
        let full = build_tile_meshes(&p, key).unwrap();
        let west = |q: [f64; 2]| q[0] < 50.0;
        let half = build_tile_meshes_kept(&p, key, Some(&west)).unwrap();
        // Half of the 10 × 10 terrain cells, two triangles each.
        assert_eq!(full.terrain.indices.len(), 100 * 6);
        assert_eq!(half.terrain.indices.len(), 50 * 6);
        let used = |m: &MeshArrays| -> Vec<[f32; 3]> {
            m.indices.iter().map(|&i| m.positions[i as usize]).collect()
        };
        assert!(used(&half.terrain).iter().all(|v| v[0] <= 50.0));
        // The water (x 60 … 100) is east: gone. Trees only in the west.
        assert!(!full.water.indices.is_empty());
        assert!(half.water.indices.is_empty());
        // Every tree has the same number of vertices.
        let sites = tree_sites(&p, &p.tiles[&key]);
        let west_sites = sites.iter().filter(|(s, _)| s.x < 50.0).count();
        assert!(west_sites > 0);
        assert_eq!(half.plants.trees(), west_sites);
        assert_eq!(full.plants.trees(), sites.len());
        // The house (centroid x = 16) stays; the roads are always drawn.
        assert_eq!(half.houses.triangles(), full.houses.triangles());
        assert_eq!(half.roads.indices.len(), full.roads.indices.len());
        let east = |q: [f64; 2]| q[0] >= 50.0;
        let other = build_tile_meshes_kept(&p, key, Some(&east)).unwrap();
        assert!(other.houses.is_empty());
        assert!(other.solid.is_empty());
        assert_eq!(other.terrain.indices.len(), 50 * 6);
    }

    /// Two 100 m packages side by side: home tiles x −2..=0, a neighbour
    /// with its own origin 0.001° east (about 76 m) and tiles 0..=2.
    fn two_packages() -> WorldSet {
        let home = Projection::local(47.0, 9.0);
        let region = |w: f64, e: f64| {
            let (n, s) = (
                home.unproject([0.0, -100.0]).0,
                home.unproject([0.0, 200.0]).0,
            );
            ocw_world::region::PackageRegion::bbox(
                s,
                home.unproject([w, 0.0]).1,
                n,
                home.unproject([e, 0.0]).1,
            )
        };
        let mut graph = ocw_world::graph::RoadGraph {
            vertices: vec![[-150.0, 50.0], [0.0, 50.0]],
            ..Default::default()
        };
        let edge = |id: u64, pts: Vec<[f64; 2]>| ocw_world::graph::Edge {
            id: ocw_world::graph::EdgeId(id),
            from: ocw_world::graph::VertexId(0),
            to: ocw_world::graph::VertexId(1),
            points: pts,
            class: RoadClass::Residential,
            name: None,
            width_m: 5.0,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: true,
            oneway: ocw_world::graph::Oneway::No,
            bike: Default::default(),
            osm_way: 5,
            profile: vec![],
        };
        graph.edges = vec![edge(1, vec![[-150.0, 50.0], [0.0, 50.0]])];
        graph
            .boundary_vertices
            .insert(ocw_world::graph::VertexId(1));
        let mut a = package();
        a.tiles = (-2..=0)
            .map(|x| {
                let key = TileKey { x, z: 0 };
                (
                    key,
                    Tile {
                        key,
                        ..package().tiles[&TileKey { x: 0, z: 0 }].clone()
                    },
                )
            })
            .collect();
        a.graph = Some(graph.clone().into());
        a.region = Some(region(-300.0, 0.0));
        let mut b = a.clone();
        b.name = "b".into();
        b.origin = (47.0, 9.001);
        let shift = Projection::local(47.0, 9.001).project(47.0, 9.0)[0];
        b.tiles = (0..=2)
            .map(|x| {
                let key = TileKey { x, z: 0 };
                (
                    key,
                    Tile {
                        key,
                        ..package().tiles[&TileKey { x: 0, z: 0 }].clone()
                    },
                )
            })
            .collect();
        let mut g = graph;
        g.vertices = vec![[150.0 + shift, 50.0], [shift, 50.0]];
        g.edges = vec![edge(2, vec![[150.0 + shift, 50.0], [shift, 50.0]])];
        b.graph = Some(g.into());
        b.region = Some(region(0.0, 300.0));
        let mut set = WorldSet::new("a", Arc::new(a));
        set.add_neighbour("b", Arc::new(b)).unwrap();
        set
    }

    #[test]
    fn tiles_of_both_packages_stream_around_the_rider() {
        let set = two_packages();
        let f = set.members()[1].frame;
        assert!(f.offset[0] > 70.0, "{f:?}");
        // At the border: home tiles −2..=0 and neighbour tiles 0..=2.
        let wanted = wanted_tiles(&set, [0.0, 50.0]);
        let of =
            |i: usize| -> Vec<i32> { wanted.iter().filter(|w| w.0 == i).map(|w| w.1.x).collect() };
        let mut home = of(0);
        home.sort();
        assert_eq!(home, vec![-2, -1, 0]);
        // The neighbour's metres are shifted by about 76 m: its tile 2 is
        // more than two tiles away.
        let mut nb = of(1);
        nb.sort();
        assert_eq!(nb, vec![0, 1]);
        // Nearest first.
        assert_eq!(wanted[0].1.ring(TileKey { x: 0, z: 0 }), 0);
        // Far west: the neighbour's tiles go first.
        let loaded: Vec<TileId> = wanted.clone();
        let far = far_tiles(&set, [-250.0, 50.0], &loaded);
        assert!(far.iter().all(|t| t.0 == 1));
        assert!(far.contains(&(1, TileKey { x: 1, z: 0 })));
        // Without its tiles, all of the neighbour's go.
        let mut set = set;
        set.set_resident(1, None);
        assert!(wanted_tiles(&set, [0.0, 50.0]).iter().all(|w| w.0 == 0));
        assert_eq!(
            far_tiles(&set, [0.0, 50.0], &loaded).len(),
            loaded.iter().filter(|t| t.0 == 1).count()
        );
        // A phone's margin of 0 (the iPhone's memory, v5.42): a tile two
        // rings out of a 3 × 3 ring goes at once; with the margin of 1 it
        // stays.
        let focus = crate::flight_world::StreamFocus {
            centre: [0.0, 50.0],
            radius: 1,
            ahead: None,
        };
        let two_out = (0usize, TileKey { x: -2, z: 0 });
        assert!(loaded.contains(&two_out), "{loaded:?}");
        assert!(!far_tiles_for(&set, &focus, &loaded, 1).contains(&two_out));
        assert!(far_tiles_for(&set, &focus, &loaded, 0).contains(&two_out));
    }

    /// The render distance's ring (spec §14 Phase 10, 10G) caps the riding
    /// ring, never widens it and leaves flight alone.
    #[test]
    fn the_render_distance_caps_the_riding_ring() {
        let focus = |radius| crate::flight_world::StreamFocus {
            centre: [0.0, 0.0],
            radius,
            ahead: None,
        };
        let mut f = focus(STREAM_RADIUS);
        StreamRadius(1).cap(&mut f, true);
        assert_eq!(f.radius, 1);
        let mut f = focus(STREAM_RADIUS);
        StreamRadius(9).cap(&mut f, true);
        assert_eq!(f.radius, STREAM_RADIUS);
        let mut f = focus(3);
        StreamRadius(1).cap(&mut f, false);
        assert_eq!(f.radius, 3, "flight keeps its ring");
        let mut f = focus(STREAM_RADIUS);
        StreamRadius(0).cap(&mut f, true);
        assert_eq!(f.radius, 1, "at least the 3 × 3 tiles");
        assert_eq!(StreamRadius::default().0, STREAM_RADIUS);
    }

    #[test]
    fn jumps_and_urgent_tiles() {
        assert!(is_jump(None, [0.0, 0.0]));
        assert!(!is_jump(Some([0.0, 0.0]), [3.0, 4.0]));
        assert!(is_jump(Some([0.0, 0.0]), [0.0, JUMP_M + 1.0]));
        let set = two_packages();
        let urgent = urgent_tiles(&set, [-150.0, 50.0]);
        // Around home tile −2: tiles −2 and −1, nearest first (the
        // neighbour's tiles are farther).
        assert_eq!(
            urgent,
            vec![(0, TileKey { x: -2, z: 0 }), (0, TileKey { x: -1, z: 0 })]
        );
        let wanted = wanted_tiles(&set, [-150.0, 50.0]);
        assert!(urgent.iter().all(|u| wanted.contains(u)));
    }

    /// Regression: for about half a second after a teleport the ground
    /// was missing (only the sky and the route's road): the tiles around
    /// the new place were built on background tasks and uploaded one per
    /// frame. Now the 3 × 3 tiles around the rider are there in the first
    /// frame after the jump.
    #[test]
    fn after_a_teleport_the_near_tiles_are_there_in_the_next_frame() {
        use ocw_core::RiderId;
        use ocw_world::Route;
        let mut pkg = package();
        let tile = pkg.tiles[&TileKey { x: 0, z: 0 }].clone();
        pkg.tiles = (0..10)
            .map(|x| {
                let key = TileKey { x, z: 0 };
                (
                    key,
                    Tile {
                        key,
                        ..tile.clone()
                    },
                )
            })
            .collect();
        let pts = (0..=100)
            .map(|i| [f64::from(i) * 10.0, 5.0, 50.0])
            .collect();
        let route = Route::from_points("r", "R", pts, false, 6.0).unwrap();
        let mut view = RideView::new(route);
        view.riders.push(crate::RiderView {
            id: RiderId(1),
            name: "me".into(),
            state: ocw_sim::RiderState {
                distance: 50.0,
                ..default()
            },
            power_w: 0.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: true,
            bike: Default::default(),
            look: None,
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        });
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<Image>()
            .init_asset::<StandardMaterial>()
            .init_asset::<SeeThroughMaterial>()
            .init_asset::<TerrainMaterial>()
            .init_asset::<crate::water::WaterMaterial>()
            .init_asset::<crate::far_terrain::FarMaterial>()
            .init_resource::<CameraObstacles>()
            .insert_resource(PackageWorld::single(Arc::new(pkg)))
            .insert_resource(view)
            .add_plugins(PackagePlugin);
        let loaded = |app: &App| -> Vec<i32> {
            let mut x: Vec<i32> = app
                .world()
                .resource::<TileStreamer>()
                .loaded
                .keys()
                .map(|(_, k)| k.x)
                .collect();
            x.sort();
            x
        };
        // The start is a jump too: tiles 0 and 1 at once.
        app.update();
        assert_eq!(loaded(&app), vec![0, 1]);
        // Teleport to 850 m (tile 8): its ring is there after one frame.
        app.world_mut().resource_mut::<RideView>().riders[0]
            .state
            .distance = 850.0;
        app.update();
        let now = loaded(&app);
        for x in 7..=9 {
            assert!(now.contains(&x), "{now:?}");
        }
        assert!(!now.contains(&0) && !now.contains(&1), "{now:?}");
        // With their meshes.
        let streamer = app.world().resource::<TileStreamer>();
        let e = streamer.loaded[&(0, TileKey { x: 8, z: 0 })];
        let children = app.world().get::<Children>(e).expect("tile meshes");
        assert!(!children.is_empty());
    }

    /// The slope texture on tile (`x`, 0)'s terrain material and the
    /// material's samples per side.
    fn drawn_slopes(app: &App, x: i32) -> (Option<Vec<u8>>, f32) {
        let id = (0, TileKey { x, z: 0 });
        let handle = &app.world().resource::<TileStreamer>().terrain[&id];
        let materials = app.world().resource::<Assets<TerrainMaterial>>();
        let e = &materials.get(handle).expect("the material").extension;
        let images = app.world().resource::<Assets<Image>>();
        let image = e.slopes.as_ref().and_then(|h| images.get(h));
        (image.and_then(|i| i.data.clone()), e.look.tile.z)
    }

    /// A row of tiles at `xs` with uneven ground.
    fn bumpy_row(xs: std::ops::Range<i32>) -> WorldPackage {
        let mut pkg = package();
        let tile = pkg.tiles[&TileKey { x: 0, z: 0 }].clone();
        let row = xs.map(|x| {
            let key = TileKey { x, z: 0 };
            let height = |j: i32| {
                let (i, k) = (j % 11 + x * 10, j / 11);
                ((i * 7 + k * 13) % 11) as f32 * 0.3
            };
            let heights = (0..121).map(height).collect();
            let tile = tile.clone();
            (
                key,
                Tile {
                    key,
                    heights,
                    ..tile
                },
            )
        });
        pkg.tiles = row.collect();
        pkg
    }

    fn slopes_of(pkg: &WorldPackage, x: i32) -> Vec<u8> {
        let m = build_tile_meshes(pkg, TileKey { x, z: 0 }).expect("a tile");
        let image = m.slopes.expect("slopes").image();
        image.data.expect("texels")
    }

    /// The saw-teeth along terraces (2026-12-27) stay away only while the
    /// ground drawn has its slopes: every tile in the world has the
    /// texture on its material, and the size the shader asks for.
    #[test]
    fn the_ground_in_the_world_is_lit_with_its_slopes() {
        let pkg = bumpy_row(0..2);
        let mut app = stream_app(pkg.clone());
        until(&mut app, "both tiles", |app| {
            app.world().resource::<TileStreamer>().loaded.len() == 2
        });
        for x in 0..2 {
            let (texels, samples) = drawn_slopes(&app, x);
            assert_eq!(samples, 11.0);
            assert_eq!(texels, Some(slopes_of(&pkg, x)), "tile {x}");
        }
    }

    /// A tile built before its neighbour arrived is lit again when it
    /// does: else a line stays in the light along their border (24 tiles
    /// of a few jumps, the review of 2026-12-27).
    #[test]
    fn a_neighbour_that_comes_later_mends_the_light_at_the_border() {
        let (alone, both) = (bumpy_row(0..1), bumpy_row(0..2));
        let mut app = stream_app(alone.clone());
        {
            // As a streamed package: the world knows the tile to come.
            let mut world = app.world_mut().resource_mut::<PackageWorld>();
            let set = Arc::make_mut(&mut world.set);
            set.set_tile_keys(0, both.tiles.keys().copied());
        }
        until(&mut app, "the first tile", |app| {
            app.world().resource::<TileStreamer>().loaded.len() == 1
        });
        assert_eq!(drawn_slopes(&app, 0).0, Some(slopes_of(&alone, 0)));
        assert_ne!(slopes_of(&alone, 0), slopes_of(&both, 0));
        let tile =
            |app: &App| app.world().resource::<TileStreamer>().loaded[&(0, TileKey { x: 0, z: 0 })];
        let before = tile(&app);
        {
            let mut world = app.world_mut().resource_mut::<PackageWorld>();
            Arc::make_mut(&mut world.set).update_tiles(0, Arc::new(both.clone()));
        }
        until(&mut app, "the light of both tiles", |app| {
            (app.world().resource::<TileStreamer>().loaded.len() == 2)
                && drawn_slopes(app, 0).0 == Some(slopes_of(&both, 0))
        });
        assert_eq!(drawn_slopes(&app, 1).0, Some(slopes_of(&both, 1)));
        assert_eq!(tile(&app), before, "only its texture is new");
    }

    #[test]
    fn a_stream_finishes_on_late_ground_without_rebuilding_its_tile() {
        use ocw_world::water_lines::{WaterLine, WaterLines};
        let [west, east] = [0, 1].map(|x| TileKey { x, z: 0 });
        let mut both = bumpy_row(0..2);
        // The west tile draws through the midpoint of the repeated span.
        let points = [91., 97., 102., 107., 112.].map(|x| [x, -3. - x * 0.01, 32., 2.]);
        both.look.water_lines = Some(WaterLines::from_lines(
            &[WaterLine {
                width_m: 2.,
                points: points.into(),
            }],
            100.,
        ));
        let mut first = both.clone();
        first.tiles.remove(&east);
        first.look.water_lines.as_mut().unwrap().tiles.remove(&east);
        let mut app = stream_app(first);
        until(&mut app, "west tile", |app| {
            app.world().resource::<TileStreamer>().loaded.len() == 1
        });
        let west_tile = |app: &App| app.world().resource::<TileStreamer>().loaded[&(0, west)];
        let before = west_tile(&app);
        let pending = app
            .world()
            .get::<Children>(before)
            .unwrap()
            .iter()
            .find(|&e| app.world().get::<edges::Waiting>(e).is_some())
            .expect("the part on the missing ground");
        assert!(app.world().get::<Mesh3d>(pending).is_none());
        let both = Arc::new(both);
        {
            let mut world = app.world_mut().resource_mut::<PackageWorld>();
            Arc::make_mut(&mut world.set).update_tiles(0, both.clone());
        }
        // The data for the adjacent tile can arrive several frames
        // before its surface is drawn. Keep the rider's reach short
        // to make this ordering independent of the worker pool.
        app.insert_resource(NearTileReach(Some(1.0)));
        for _ in 0..3 {
            app.update();
            assert!(
                !app.world()
                    .resource::<TileStreamer>()
                    .loaded
                    .contains_key(&(0, east))
            );
            assert_eq!(
                app.world().get::<Visibility>(pending),
                Some(&Visibility::Hidden)
            );
        }
        app.world_mut().remove_resource::<NearTileReach>();
        until(&mut app, "the late ground", |app| {
            app.world()
                .resource::<TileStreamer>()
                .loaded
                .contains_key(&(0, east))
        });
        assert_eq!(
            app.world().get::<Visibility>(pending),
            Some(&Visibility::Inherited)
        );
        assert_eq!(west_tile(&app), before);
        assert!(app.world().get::<edges::Waiting>(pending).is_none());
        let mesh = app.world().get::<Mesh3d>(pending).unwrap();
        let meshes = app.world().resource::<Assets<Mesh>>();
        let m = meshes.get(&mesh.0).unwrap();
        let p = m
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap();
        assert!(p.iter().any(|p| p[0] == 104.5));
        for &[x, y, z] in p {
            assert!((100.0..=104.5).contains(&x));
            let h = both.surface_height(x.into(), z.into()).unwrap() as f32;
            assert!(
                (y - h - crate::water::RIBBON_LIFT_M).abs() < 0.001,
                "{x} {y} {z} above {h}"
            );
        }
        let id = mesh.0.id();
        for present in [false, true] {
            app.insert_resource(NearTileReach((!present).then_some(1.0)));
            until(&mut app, "neighbour in or out of reach", |app| {
                app.world()
                    .resource::<TileStreamer>()
                    .loaded
                    .contains_key(&(0, east))
                    == present
            });
            assert_eq!(
                app.world().get::<Visibility>(pending),
                Some(&if present {
                    Visibility::Inherited
                } else {
                    Visibility::Hidden
                })
            );
            assert!(app.world().resource::<TileStreamer>().ground_changed);
            // The camera is still tracked every frame. This alone must
            // not re-fit a spare half or scan the fitted pieces again.
            app.update();
            assert!(!app.world().resource::<TileStreamer>().ground_changed);
            assert_eq!(app.world().get::<Mesh3d>(pending).unwrap().0.id(), id);
            assert_eq!(west_tile(&app), before);
        }
    }

    fn drawn_water(app: &mut App) -> Vec<[f32; 3]> {
        let world = app.world_mut();
        let mut water = world.query_filtered::<
            (&Mesh3d, Option<&Visibility>),
            With<MeshMaterial3d<crate::water::WaterMaterial>>,
        >();
        let meshes = world.resource::<Assets<Mesh>>();
        let mut points = Vec::new();
        for (handle, visibility) in water.iter(world) {
            if visibility == Some(&Visibility::Hidden) {
                continue;
            }
            let mesh = meshes.get(&handle.0).unwrap();
            let p = mesh
                .attribute(Mesh::ATTRIBUTE_POSITION)
                .unwrap()
                .as_float3()
                .unwrap();
            points.extend(mesh.indices().unwrap().iter().map(|i| p[i]));
        }
        points
    }

    #[test]
    fn a_stream_from_a_spring_across_the_border_only_covers_drawn_ground() {
        use ocw_world::water_lines::{WaterLine, WaterLines};

        // x=102 is the spring. The whole 5 m span belongs to the west
        // tile by its midpoint, including 2 m on the east tile.
        let east = TileKey { x: 1, z: 0 };
        let mut both = bumpy_row(0..2);
        both.look.water_lines = Some(WaterLines::from_lines(
            &[WaterLine {
                width_m: 2.,
                points: [102., 97.].map(|x| [x, -3. + x * 0.01, 32., 2.]).into(),
            }],
            100.,
        ));
        let extent = |app: &mut App| {
            drawn_water(app)
                .into_iter()
                .fold([f32::INFINITY, f32::NEG_INFINITY], |[lo, hi], [x, _, _]| {
                    [lo.min(x), hi.max(x)]
                })
        };
        for late in [false, true] {
            let mut first = both.clone();
            if late {
                first.tiles.remove(&east);
            }
            let mut app = stream_app(first);
            app.insert_resource(NearTileReach(Some(1.0)));
            until(&mut app, "only the west tile", |app| {
                app.world().resource::<TileStreamer>().loaded.len() == 1
            });
            assert_eq!(extent(&mut app), [97., 100.]);
            if late {
                let mut world = app.world_mut().resource_mut::<PackageWorld>();
                Arc::make_mut(&mut world.set).update_tiles(0, Arc::new(both.clone()));
            }
            for present in [false, true, false, true] {
                app.insert_resource(NearTileReach((!present).then_some(1.0)));
                until(&mut app, "spring in or out of reach", |app| {
                    app.world()
                        .resource::<TileStreamer>()
                        .loaded
                        .contains_key(&(0, east))
                        == present
                });
                assert_eq!(extent(&mut app), [97., if present { 102. } else { 100. }]);
            }
        }
    }

    #[test]
    fn a_stream_crossing_a_corner_uses_the_ground_under_each_face() {
        use ocw_world::water_lines::{WaterLine, WaterLines};

        let mut pkg = bumpy_row(0..2);
        let height = |x: f32, z: f32| 40. + 0.07 * x + 0.12 * z;
        for (k, t) in &mut pkg.tiles {
            t.roads.clear();
            t.heights = (0..121)
                .map(|i| height((100 * k.x + 10 * (i % 11)) as f32, (10 * (i / 11)) as f32))
                .collect();
        }
        // The spring is on a third tile. Its first span, owned by
        // the east tile, reaches onto all four tiles. Before the
        // fourth arrived the far bank used to sit 147 mm too high.
        let points =
            [[98., 101.], [102., 98.], [106., 95.]].map(|[x, z]| [x, height(x, z) - 5., z, 7.]);
        pkg.look.water_lines = Some(WaterLines::from_lines(
            &[WaterLine {
                width_m: 7.,
                points: points.into(),
            }],
            100.,
        ));
        let mut app = stream_app(pkg.clone());
        until(&mut app, "first row of ground", |app| {
            app.world().resource::<TileStreamer>().loaded.len() == 2
        });
        for x in 0..2 {
            let mut tile = pkg.tiles[&TileKey { x, z: 0 }].clone();
            tile.key.z = 1;
            for h in &mut tile.heights {
                *h += 12.;
            }
            pkg.tiles.insert(tile.key, tile);
            {
                let mut world = app.world_mut().resource_mut::<PackageWorld>();
                Arc::make_mut(&mut world.set).update_tiles(0, Arc::new(pkg.clone()));
            }
            until(&mut app, "the next corner tile", |app| {
                app.world().resource::<TileStreamer>().loaded.len() == 3 + x as usize
            });
            let wet = drawn_water(&mut app);
            assert!(wet.iter().any(|p| p[2] > 100.));
            assert_eq!(wet.iter().any(|p| p[0] > 100. && p[2] > 100.), x == 1);
            for [x, y, z] in wet {
                assert!(
                    (y - height(x, z) - crate::water::RIBBON_LIFT_M).abs() < 0.001,
                    "{x} {y} {z}"
                );
            }
        }
    }

    #[test]
    fn a_stream_starting_on_its_own_side_stays_visible_until_the_neighbour_is_drawn() {
        use ocw_world::water_lines::{WaterLine, WaterLines};
        let [west, east] = [0, 1].map(|x| TileKey { x, z: 0 });
        for repeated in [false, true] {
            let mut both = bumpy_row(0..2);
            // The stream starts at x=99 or comes from the east over
            // the same point. Before the east arrives they look alike.
            let points = [104., 99., 94., 89.].map(|x| [x, -3. + x * 0.01, 32., 2.]);
            both.look.water_lines = Some(WaterLines::from_lines(
                &[WaterLine {
                    width_m: 2.,
                    points: points[usize::from(!repeated)..].to_vec(),
                }],
                100.,
            ));
            let mut first = both.clone();
            first.tiles.remove(&east);
            first.look.water_lines.as_mut().unwrap().tiles.remove(&east);
            let mut app = stream_app(first);
            until(&mut app, "west tile", |app| {
                app.world()
                    .resource::<TileStreamer>()
                    .loaded
                    .contains_key(&(0, west))
            });
            let parent = app.world().resource::<TileStreamer>().loaded[&(0, west)];
            let spring = app
                .world()
                .get::<Children>(parent)
                .unwrap()
                .iter()
                .find(|&e| app.world().get::<edges::Waiting>(e).is_some())
                .unwrap();
            assert!(app.world().get::<Mesh3d>(spring).is_some());
            {
                let mut world = app.world_mut().resource_mut::<PackageWorld>();
                Arc::make_mut(&mut world.set).update_tiles(0, Arc::new(both));
            }
            until(&mut app, "both halves of the stream", |app| {
                let east_drawn = app
                    .world()
                    .resource::<TileStreamer>()
                    .loaded
                    .contains_key(&(0, east));
                if !east_drawn {
                    assert!(app.world().get::<Mesh3d>(spring).is_some());
                }
                east_drawn
            });
            app.update();
            assert_eq!(app.world().get::<Mesh3d>(spring).is_none(), repeated);
            assert_eq!(
                app.world().get::<edges::Waiting>(spring).is_some(),
                repeated
            );
        }
    }

    #[test]
    fn a_stream_keeps_the_first_span_when_the_previous_tile_goes_and_returns() {
        use ocw_world::water_lines::{WaterLine, WaterLines};
        let [west, east] = [0, 1].map(|x| (0, TileKey { x, z: 0 }));
        for x in [99.9, 100.1] {
            // The first point on the east tile can be on either side
            // of x = 100. The west tile normally supplies the first
            // half, even the part on the east side of the border.
            let mut pkg = bumpy_row(0..3);
            let points = [-5., 0., 5., 10.].map(|d| [x + d, -3. - d * 0.01, 32., 2.]);
            pkg.look.water_lines = Some(WaterLines::from_lines(
                &[WaterLine {
                    width_m: 2.,
                    points: points.into(),
                }],
                100.,
            ));
            let mut app = stream_app(pkg);
            app.insert_resource(StreamRadius(1))
                .insert_resource(TileBuildPace {
                    keep_margin: 0,
                    ..default()
                });
            ride_to(&mut app, 150.);
            let loaded = |app: &App, id| {
                app.world()
                    .resource::<TileStreamer>()
                    .loaded
                    .get(&id)
                    .copied()
            };
            until(&mut app, "both tiles", |app| {
                loaded(app, west).is_some() && loaded(app, east).is_some()
            });
            let parent = loaded(&app, east).unwrap();
            let half = app
                .world()
                .get::<Children>(parent)
                .unwrap()
                .iter()
                .find(|&e| app.world().get::<edges::Waiting>(e).is_some())
                .unwrap();
            assert!(app.world().get::<Mesh3d>(half).is_none());
            for visible in [true, false, true, false] {
                ride_to(&mut app, if visible { 250. } else { 150. });
                until(&mut app, "west tile changes", |app| {
                    loaded(app, west).is_none() == visible
                });
                assert_eq!(loaded(&app, east), Some(parent));
                let mesh = app.world().get::<Mesh3d>(half);
                assert_eq!(mesh.is_some(), visible);
                if let Some(mesh) = mesh {
                    let meshes = app.world().resource::<Assets<Mesh>>();
                    let m = meshes.get(&mesh.0).unwrap();
                    let p = m
                        .attribute(Mesh::ATTRIBUTE_POSITION)
                        .unwrap()
                        .as_float3()
                        .unwrap();
                    let xs = || m.indices().unwrap().iter().map(|j| p[j][0]);
                    assert!(xs().all(|v| (100. ..=x + 2.501).contains(&v)));
                    assert!(xs().any(|v| (v - x.max(100.)).abs() < 0.001));
                    assert!(xs().any(|v| (v - (x + 2.5)).abs() < 0.001));
                }
            }
        }
    }

    /// A phone builds only the rider's own tile at once; at a tile's edge or
    /// corner the ground beside the rider and the first metres of the road
    /// are other tiles': the cover hears of the missing ground until those
    /// are there too, and a tile the memory guard refuses is not waited for
    /// (the cover would never go).
    #[test]
    fn on_a_phone_the_ground_is_missing_until_the_first_view_is_there() {
        let mut pkg = package();
        let tile = pkg.tiles[&TileKey { x: 0, z: 0 }].clone();
        pkg.tiles = (0..8)
            .map(|x| TileKey { x, z: 0 })
            .map(|key| {
                (
                    key,
                    Tile {
                        key,
                        ..tile.clone()
                    },
                )
            })
            .collect();
        for room in [true, false] {
            let mut app = stream_app(pkg.clone());
            app.world_mut().resource_mut::<RideView>().riders[0]
                .state
                .distance = 390.0;
            app.insert_resource(TileBuildPace {
                between_frames: true,
                ..TileBuildPace::PHONE
            })
            .insert_resource(MemoryHeadroom((!room).then_some(0)));
            let loaded = |app: &App| -> Vec<i32> {
                let s = app.world().resource::<TileStreamer>();
                let mut v: Vec<i32> = s.loaded.keys().map(|(_, k)| k.x).collect();
                v.sort_unstable();
                v
            };
            let start = std::time::Instant::now();
            loop {
                app.update();
                if !app.world().resource::<GroundMissing>().0 {
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(120), "never there");
                std::thread::sleep(Duration::from_millis(1));
            }
            let now = loaded(&app);
            if room {
                // Its own (3), those within 100 m and the next 175 m of
                // the road.
                assert!([2, 3, 4, 5].iter().all(|x| now.contains(x)), "{now:?}");
            } else {
                assert_eq!(now, [3], "no room: the rider's own alone");
            }
        }
    }

    /// Regression (a Quest 3's page log, 2026-12-26: one frame of 11.8 s
    /// as the ride's first 49 tiles arrived): the browser built the 3 × 3
    /// tiles around the rider in one frame on its one thread. Between the
    /// frames no frame builds a tile, at most one comes a frame, the
    /// rider's own first, and the cover hears of the missing ground until
    /// they are there ([`GroundMissing`]).
    #[test]
    fn in_the_browser_no_frame_builds_the_first_tiles() {
        let mut pkg = package();
        let tile = pkg.tiles[&TileKey { x: 0, z: 0 }].clone();
        pkg.tiles = (0..3)
            .map(|x| TileKey { x, z: 0 })
            .map(|key| {
                (
                    key,
                    Tile {
                        key,
                        ..tile.clone()
                    },
                )
            })
            .collect();
        let mut app = stream_app(pkg);
        // The rider on the middle tile.
        app.world_mut().resource_mut::<RideView>().riders[0]
            .state
            .distance = 150.0;
        app.insert_resource(TileBuildPace {
            between_frames: true,
            ..default()
        });
        let loaded = |app: &App| -> Vec<i32> {
            let s = app.world().resource::<TileStreamer>();
            s.loaded.keys().map(|(_, k)| k.x).collect()
        };
        let ground_missing = |app: &App| app.world().resource::<GroundMissing>().0;
        // Here the tiles are built on the pool's threads beside the frames,
        // not between them as on the browser's one: a thread held up at the
        // end of the rider's tile let the next one be done before it (this
        // test failed in 14 of 200 runs). So the builds go on only between
        // the frames here too: this first place in the row holds them back
        // in the first frame.
        let turns = app.world().resource::<TileStreamer>().turns.clone();
        let hold = turns.work();
        app.update();
        assert!(loaded(&app).is_empty(), "built within the first frame");
        assert!(ground_missing(&app));
        assert_eq!(turns.waiting(), 4, "the three builds wait for a slice");
        let built = |app: &App| -> Vec<i32> {
            let s = app.world().resource::<TileStreamer>();
            let done = s.building.iter().filter(|(_, t)| t.is_finished());
            done.map(|((_, k), _)| k.x).collect()
        };
        let wait = |what: &str, done: &mut dyn FnMut() -> bool| {
            let start = std::time::Instant::now();
            while !done() {
                assert!(start.elapsed() < Duration::from_secs(120), "{what}");
                std::thread::sleep(Duration::from_micros(200));
            }
        };
        // Short slices until the first tile in the row is done: the
        // rider's own.
        turns.grant(Duration::ZERO);
        drop(hold);
        wait("a tile built", &mut || {
            if turns.waiting() == 3 {
                turns.grant(Duration::from_micros(20));
            }
            turns.waiting() < 3
        });
        wait("the rider's own tile is built first", &mut || {
            built(&app).contains(&1)
        });
        // All three are there before the next frame: one comes a frame, the
        // rider's own first.
        turns.grant(Duration::from_secs(600));
        wait("all tiles built", &mut || built(&app).len() == 3);
        for n in 1..=3 {
            app.update();
            let now = loaded(&app);
            assert_eq!(now.len(), n, "one tile a frame: {now:?}");
            assert!(now.contains(&1), "the rider's own tile first: {now:?}");
            assert!(ground_missing(&app), "until all are there");
        }
        app.update();
        assert!(!ground_missing(&app));
    }

    /// Regression (the review of the slices, 2026-12-26): with 3 × 3 tiles
    /// (a 1 km view, the headset level) each tile border brings tiles that
    /// were missing around the rider, and every frame until they were
    /// built gave them a long slice, 0.4 s and more, in the middle of the
    /// ride. They lie ahead: they get the ride's slices, and are there
    /// before the rider. A teleport still gets the long ones, also when
    /// its tiles come only later, and so does a rider without ground.
    #[test]
    fn a_ride_over_a_tile_border_keeps_the_rides_slices() {
        let mut pkg = package();
        let tile = pkg.tiles[&TileKey { x: 0, z: 0 }].clone();
        let row = |keys: std::ops::Range<i32>| {
            keys.map(|x| TileKey { x, z: 0 })
                .map(|key| {
                    let tile = tile.clone();
                    (key, Tile { key, ..tile })
                })
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        let mut set = |app: &mut App, keys| {
            pkg.tiles = row(keys).into_iter().collect();
            app.insert_resource(PackageWorld::single(Arc::new(pkg.clone())));
        };
        let mut app = stream_app(package());
        set(&mut app, 0..6);
        app.insert_resource(TileBuildPace {
            between_frames: true,
            ..default()
        });
        app.insert_resource(StreamRadius(1));
        let place = |app: &mut App, m: f64| {
            let mut view = app.world_mut().resource_mut::<RideView>();
            view.riders[0].state.distance = m;
        };
        let missing = |app: &App| app.world().resource::<GroundMissing>().0;
        let slice = |app: &App| app.world().resource::<TileStreamer>().turns.last_slice();
        let loaded = |app: &App, x: i32| {
            let s = app.world().resource::<TileStreamer>();
            s.loaded.contains_key(&(0, TileKey { x, z: 0 }))
        };
        place(&mut app, 150.0);
        app.update();
        assert!(missing(&app) && slice(&app) >= URGENT_SLICE, "the start");
        until(&mut app, "the start's tiles", |app| {
            !missing(app) && (0..3).all(|x| loaded(app, x))
        });
        // 1 m a frame over the borders at 200 and 300 m.
        for m in 151..=350 {
            place(&mut app, f64::from(m));
            app.update();
            assert!(!missing(&app), "at {m} m");
            assert_eq!(slice(&app), RIDE_SLICE, "at {m} m");
            std::thread::sleep(Duration::from_millis(1));
        }
        until(&mut app, "the tiles ahead", |app| {
            assert_eq!(slice(app), RIDE_SLICE);
            loaded(app, 3) && loaded(app, 4)
        });
        // Ridden onto a tile that is not there (the package ends at
        // 600 m): it comes first once it is.
        for m in (360..=610).step_by(10) {
            place(&mut app, f64::from(m));
            app.update();
        }
        assert!(!missing(&app), "nothing to build yet");
        set(&mut app, 0..8);
        app.update();
        assert!(missing(&app) && slice(&app) >= URGENT_SLICE);
        until(&mut app, "the tile under the rider", |app| loaded(app, 6));
        app.update();
        assert_eq!(slice(&app), RIDE_SLICE);
        // A teleport whose tiles are not there yet: long slices once they
        // come, for all of them.
        place(&mut app, 850.0);
        app.update();
        app.update();
        set(&mut app, 0..10);
        app.update();
        assert!(missing(&app) && slice(&app) >= URGENT_SLICE);
        until(&mut app, "the tiles of the new place", |app| {
            let all = (7..10).all(|x| loaded(app, x));
            assert!(all || missing(app));
            all
        });
        app.update();
        assert_eq!(slice(&app), RIDE_SLICE);
    }

    #[test]
    fn the_frame_transform_places_tiles_like_the_frame() {
        let set = two_packages();
        let f = set.members()[1].frame;
        let t = frame_transform(&f);
        let q = [123.0, -45.0];
        let p = f.apply(q);
        let v = t.transform_point(Vec3::new(q[0] as f32, 7.0, q[1] as f32));
        assert!((f64::from(v.x) - p[0]).abs() < 1e-3 && (f64::from(v.z) - p[1]).abs() < 1e-3);
        assert_eq!(v.y, 7.0);
        assert_eq!(frame_transform(&Frame::IDENTITY), Transform::default());
        // The ground is the owner's: the home package's west of the
        // border, the neighbour's east of it (both slope 1 m per 10 m in
        // their own metres).
        let world = PackageWorld {
            set: Arc::new(set),
            loader: None,
        };
        let ground = world.ground();
        let west = (ground.0)(-50.0, 50.0).unwrap();
        assert!((west - 5.0).abs() < 1e-6, "{west}");
        let east = (ground.0)(150.0, 50.0).unwrap();
        let local = f.invert([150.0, 50.0])[0].rem_euclid(100.0) / 10.0;
        assert!((east - local).abs() < 1e-6, "{east} vs {local}");
        // In the neighbour's region but outside its tiles: the home
        // package's margin tile draws (no hole).
        let margin = (ground.0)(50.0, 50.0).unwrap();
        assert!((margin - 5.0).abs() < 1e-6, "{margin}");
    }

    #[test]
    fn land_use_places_trees_colours_the_terrain_and_draws_water() {
        let p = landuse_package();
        let key = TileKey { x: 0, z: 0 };
        let tile = &p.tiles[&key];
        let sites = tree_sites(&p, tile);
        let class = |x: f32, z: f32| {
            p.landuse
                .as_ref()
                .unwrap()
                .class_at(100.0, f64::from(x), f64::from(z))
                .unwrap()
        };
        let forest = sites
            .iter()
            .filter(|(b, _)| class(b.x, b.z) == LandClass::Forest)
            .count();
        let other = sites.len() - forest;
        assert!(forest > 20, "{forest} forest trees");
        assert!(other <= 3, "{other} trees outside the forest");
        for (b, _) in &sites {
            assert_ne!(class(b.x, b.z), LandClass::Water);
            assert!((b.z - 50.0).abs() >= 6.0, "tree on the road at {b}");
            let in_house = (8.5..23.5).contains(&b.x) && (68.5..79.5).contains(&b.z);
            assert!(!in_house, "tree in the building at {b}");
        }
        let m = build_tile_meshes(&p, key).unwrap();
        assert_eq!(m.plants.trees(), sites.len());
        // The building is camera-solid, the forest is not.
        assert_eq!(m.solid.len(), 1);
        let roof = m.solid.top_at(16.0, 74.0).expect("solid building");
        // The ridge 10 m above the ground floor, which stands at the
        // ground in front of the wall facing the road (spec 4.8.11 Q1 (a),
        // Q2 (a)): a little above the footprint's mean on this slope.
        assert!((10.5..11.0).contains(&roof), "ridge height {roof}");
        let (tree, _) = sites[0];
        assert_eq!(m.solid.top_at(f64::from(tree.x), f64::from(tree.z)), None);
        // Textured terrain: white vertices with texture coordinates.
        assert!(m.terrain.colors.iter().all(|c| *c == [1.0; 4]));
        assert_eq!(m.terrain.uvs.len(), m.terrain.positions.len());
        assert_eq!(m.terrain.uvs[120], [1.0, 1.0]);
        // The light the ground sends back: the forest's under trees, with
        // the floor's colour and not the dark canopy's of the colour map;
        // the meadow's green.
        let light = m.ground_colours.as_ref().unwrap();
        let wood = light.around([10.0, 80.0]).unwrap();
        let open = light.around([95.0, 95.0]).unwrap();
        assert!(wood.trees > open.trees + 0.1, "{wood:?} {open:?}");
        assert!(
            open.albedo.y > open.albedo.z && open.albedo.y < 0.4,
            "{open:?}"
        );
        let map = m.colour_map.as_ref().unwrap();
        let canopy = ocw_world::light::weather::linear([map.data[(16 * 20 + 2) * 4]; 3])[0];
        assert!(wood.albedo.x > 1.5 * canopy, "{wood:?} {canopy}");
        assert_eq!(light.around([900.0, 50.0]), None);
        // The slopes the terrain is lit with, of the terrain as drawn.
        let slopes = m.slopes.expect("slopes");
        assert_eq!(slopes.size, 12);
        let q = &m.terrain.positions;
        let rise = |a: usize, b: usize| (q[b][1] - q[a][1]) / 10.0;
        let mean = (rise(4 * 11 + 5, 4 * 11 + 6)
            + 4.0 * rise(5 * 11 + 5, 5 * 11 + 6)
            + rise(6 * 11 + 5, 6 * 11 + 6))
            / 6.0;
        assert!((slopes.data[5 * 12 + 6][0] - mean).abs() < 1e-5);
        // Colour map: 20 × 20 with mips 10, 5, 2, 1.
        let map = m.colour_map.unwrap();
        assert_eq!((map.size, map.levels), (20, 5));
        assert_eq!(map.data.len(), (400 + 100 + 25 + 4 + 1) * 4);
        let texel = |c: usize, r: usize| &map.data[(r * 20 + c) * 4..(r * 20 + c) * 4 + 3];
        // Forest is darker than meadow; the pond lies under the ground
        // here: its cells are meadow.
        let sum = |t: &[u8]| t.iter().map(|&v| u32::from(v)).sum::<u32>();
        assert!(sum(texel(2, 15)) < sum(texel(12, 15)));
        let pond = texel(15, 2);
        assert!(pond[1] > pond[0] && pond[0] > pond[2], "{pond:?}");
        // Water: 4 × 4 grid cells, flat at 3 m.
        assert_eq!(m.water.indices.len(), 16 * 6);
        assert!(m.water.positions.iter().all(|q| q[1] == 3.0));
        for tri in m.water.indices.chunks(3) {
            let [a, b, c] = [0, 1, 2].map(|j| Vec3::from(m.water.positions[tri[j] as usize]));
            assert!((b - a).cross(c - a).y > 0.0);
        }
        assert!(!m.houses.is_empty());
    }

    /// A river mapped wider than its ribbon keeps its colour to its banks
    /// where its bed lies little higher than the ribbon, also where the ground
    /// lies over the river's stored level (the Gran Valira in Andorra turned
    /// to sand, 2026-12-29); its banks are land.
    #[test]
    fn a_wide_river_keeps_its_colour() {
        let key = TileKey { x: 0, z: 0 };
        let mut p = landuse_package();
        // The west bank rises: 20 m wide river from x = 10 to 30, its level
        // at 3 m, the ground at 4.2 m, west of x = 16 at 6 m.
        let t = p.tiles.get_mut(&key).unwrap();
        for (i, h) in t.heights.iter_mut().enumerate() {
            *h = if i % 11 < 2 { 6.0 } else { 4.2 };
        }
        let lu = p.landuse.as_mut().unwrap().tiles.get_mut(&key).unwrap();
        for r in 10..20 {
            for c in 2..6 {
                lu.classes[r * 20 + c] = LandClass::Water;
            }
        }
        let river = ocw_world::water_lines::WaterLine {
            width_m: 4.0,
            points: vec![[22.0, 3.0, 50.0, 4.0], [22.0, 3.0, 100.0, 4.0]],
        };
        let lines = ocw_world::water_lines::WaterLines::from_lines(&[river], 100.0);
        p.look.water_lines = Some(lines);
        let (lu, cells) = tile_landuse(&p, key).unwrap();
        let classes = ocw_world::looks::ground_map::ground_classes(&p, &p.tiles[&key], lu, cells);
        let map = build_tile_meshes_with(&p, key, None, &TileLook::default(), None)
            .unwrap()
            .colour_map
            .unwrap();
        let blue = |c: usize, r: usize| {
            let t = &map.data[(r * 20 + c) * 4..(r * 20 + c) * 4 + 3];
            t[2] > t[0].max(t[1])
        };
        for r in 11..19 {
            assert!(blue(4, r), "row {r}");
            assert!((0..20).all(|c| c == 4 || !blue(c, r)), "row {r}");
            let water = |c: usize| classes[r * 20 + c] == LandClass::Water;
            assert!(water(3) && water(5) && !water(2), "row {r}");
        }
    }

    /// Dry ground was painted blue where a pond had dried up, on a canal's
    /// banks and round every shore (Tenerife 15438,-12318; Liechtenstein's
    /// canal; the Valira, 2026-12-28): the map calls those cells water.
    #[test]
    fn no_ground_is_blue() {
        let key = TileKey { x: 0, z: 0 };
        let mut p = landuse_package();
        // The north half of the pond (z under 20 m) has a bed, the south
        // half's rises through it; and a canal runs through the west, 2 m
        // under its banks, its mapped area wider than its water.
        let t = p.tiles.get_mut(&key).unwrap();
        for (i, h) in t.heights.iter_mut().enumerate() {
            *h = match i {
                _ if i / 11 < 2 => 1.0,
                _ if i % 11 == 2 => 3.0,
                _ => 5.0,
            };
        }
        let lu = p.landuse.as_mut().unwrap().tiles.get_mut(&key).unwrap();
        for r in 10..20 {
            for c in 2..6 {
                lu.classes[r * 20 + c] = LandClass::Water;
            }
        }
        let river = ocw_world::water_lines::WaterLine {
            width_m: 6.0,
            points: vec![[20.0, 3.2, 50.0, 6.0], [20.0, 3.2, 100.0, 6.0]],
        };
        p.look.water_lines = Some(ocw_world::water_lines::WaterLines::from_lines(
            &[river],
            100.0,
        ));
        for look in [TileLook::default(), {
            let means = [[0.2, 0.25, 0.1]; crate::ground::GROUND_LAYERS];
            let mix = crate::ground::default_mix();
            let palette = crate::ground::class_palette(&means, &mix, |_| [1.0; 3]);
            TileLook {
                palette: Some(palette.into_iter().map(|(_, c)| c).collect()),
                ..TileLook::default()
            }
        }] {
            let m = build_tile_meshes_with(&p, key, None, &look, None).unwrap();
            let map = m.colour_map.unwrap();
            // (Blue under open water alone: not in the last cell of it.)
            for (i, t) in map.data.chunks(4).take(20 * 20).enumerate() {
                let open = (15..17).contains(&(i % 20)) && i / 20 < 2;
                assert_eq!(t[2] > t[0].max(t[1]), open, "texel {i}: {t:?}");
            }
            // The dry half is meadow as the land beside it, the wet one a bed.
            let texel = |c: usize, r: usize| {
                let t = &map.data[(r * 20 + c) * 4..(r * 20 + c) * 4 + 3];
                [t[0], t[1], t[2]].map(i32::from)
            };
            let off = |a: [i32; 3], b: [i32; 3]| (0..3).map(|k| (a[k] - b[k]).abs()).max();
            assert!(off(texel(16, 6), texel(12, 6)) < Some(24));
            assert!(off(texel(15, 1), texel(12, 1)) > Some(24));
            // On the canal's banks: forest, as the land west of them.
            assert!(off(texel(2, 15), texel(1, 15)) < Some(24));
            // The materials say the same: no gravel and sand there.
            if let Some(s) = m.splat {
                let sand = |c: usize, r: usize| {
                    let i = r * 21 + c;
                    [s.a[i], s.b[i]].concat()[crate::ground::SAND]
                };
                assert!(sand(16, 1) > 100);
                assert_eq!(sand(16, 6), 0);
            }
        }
    }

    /// With a material library (spec §4.6, Phase 8 T2): splat weights at
    /// the cell corners, the colour map in the materials' mean colours,
    /// roads with their material layer; without, as before.
    #[test]
    fn a_textured_look_adds_splat_weights_and_material_colours() {
        let p = landuse_package();
        let key = TileKey { x: 0, z: 0 };
        let flat = build_tile_meshes(&p, key).unwrap();
        assert!(flat.splat.is_none());
        let mut means = [[0.5, 0.0, 0.0]; crate::ground::GROUND_LAYERS];
        means[crate::ground::FOREST_FLOOR] = [0.0, 0.0, 0.5];
        means[crate::ground::WETLAND] = [0.0, 0.0, 0.5];
        let mix = crate::ground::default_mix();
        let palette = crate::ground::class_palette(&means, &mix, |_| [1.0; 3]);
        let look = TileLook {
            palette: Some(palette.into_iter().map(|(_, c)| c).collect()),
            road_colours: Some(vec![[0.1, 0.2, 0.3]; 5]),
            mix: Some(std::sync::Arc::new(mix)),
            ..Default::default()
        };
        let m = build_tile_meshes_look(&p, key, None, &look).unwrap();
        let splat = m.splat.expect("splat weights");
        assert_eq!(splat.cells, 20);
        assert_eq!(splat.a.len(), 21 * 21);
        // Corner (2, 15) lies in the forest: its mix (forest floor 60 %).
        assert_eq!(splat.a[15 * 21 + 2][crate::ground::FOREST_FLOOR], 153);
        // One texture: layers 0 – 3 in the left half, 4 – 7 in the right.
        let (a, b) = (splat.a[15 * 21 + 2], splat.b[15 * 21 + 2]);
        let image = splat.image();
        assert_eq!((image.width(), image.height()), (42, 21));
        let data = image.data.expect("weights");
        let texel = |x: usize| &data[(15 * 42 + x) * 4..][..4];
        assert_eq!((texel(2), texel(21 + 2)), (&a[..], &b[..]));
        // The colour map takes the material means: the forest is blue now
        // (darkened by the canopy shade), under the green of the canopy
        // (v6.58: `COLOUR_MAP_CANOPY` of it).
        let map = m.colour_map.unwrap();
        let texel = |c: usize, r: usize, ch: usize| map.data[(r * 20 + c) * 4 + ch];
        assert!(texel(2, 15, 2) > 60, "{}", texel(2, 15, 2));
        assert!(texel(2, 15, 0) < 30 && texel(2, 15, 1) > texel(2, 15, 0));
        // Roads: layer and metres in the texture coordinates, colour from
        // the library.
        assert_eq!(m.roads.uvs.len(), m.roads.positions.len());
        assert_eq!(m.roads.uvs_b.len(), m.roads.positions.len());
        // The carriageway (kind 0) in the asphalt layer; the shoulders,
        // lips and skirts in their own layers.
        let surface = |u: &[f32; 2]| crate::road_mesh::decode_b(u[0]).1 == 0;
        let n = m.roads.uvs_b.iter().filter(|u| surface(u)).count();
        assert_eq!(n, 22);
        assert!(
            m.roads
                .uvs_b
                .iter()
                .filter(|u| surface(u))
                .all(|u| crate::road_mesh::decode_b(u[0]).0 == 0),
            "asphalt layer"
        );
        let along = m.roads.uvs.iter().map(|u| u[1]).fold(0.0f32, f32::max);
        assert!((along - 100.0).abs() < 0.5, "{along}");
        // Colour from the library; the alpha is the half width (shader).
        assert_eq!(m.roads.colors[0], [0.1, 0.2, 0.3, 3.0]);
        let c = road_colour(RoadClass::Secondary, RoadSurface::Asphalt);
        assert_eq!(flat.roads.colors[0], [c[0], c[1], c[2], 3.0]);
    }

    #[test]
    fn roads_keep_their_category_colour_unless_osm_says_otherwise() {
        assert_eq!(
            road_colour(RoadClass::Track, RoadSurface::Gravel),
            lin(0.55, 0.47, 0.36)
        );
        assert_ne!(
            road_colour(RoadClass::Residential, RoadSurface::Paving),
            road_colour(RoadClass::Residential, RoadSurface::Asphalt)
        );
        let strip = RoadStrip {
            class: RoadClass::Residential,
            width_m: 4.0,
            points: vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]],
            surface: RoadSurface::Dirt,
            dress: ocw_world::RoadDress::of_class(RoadClass::Residential, 4.0),
            lit: ocw_world::RoadLit::Unknown,
            condition: Default::default(),
        };
        let m = road_arrays(&[strip]);
        assert_eq!(m.roads_layer(), Some(4.0));
    }

    /// Houses (spec §14 Phase 8 T4): a tile's buildings in three levels
    /// of detail – near chunks with the overhanging roof, the merged mid
    /// mesh inside it, the far mesh without small buildings – and as
    /// camera-solid prisms up to their tops.
    /// The pipeline warm-up's specimens (10G *Pipelines under the
    /// cover*) have the vertex attributes of a tile's own houses (all
    /// three levels) and water: the same pipeline variants.
    #[test]
    fn the_warm_up_specimens_have_the_tiles_layouts() {
        use crate::warmup::{SPECIMENS, specimen_mesh, tests::attr_set};
        let spec = |name: &str| {
            attr_set(&specimen_mesh(
                SPECIMENS.iter().find(|s| s.name == name).expect(name),
            ))
        };
        let key = TileKey { x: 0, z: 0 };
        let mut m = build_tile_meshes(&landuse_package(), key).unwrap();
        assert!(!m.water.indices.is_empty() && !m.houses.is_empty());
        assert_eq!(
            attr_set(&std::mem::take(&mut m.water).mesh()),
            spec("water")
        );
        let houses = std::mem::take(&mut m.houses);
        for part in houses.near.into_iter().chain(houses.mid).chain(houses.far) {
            assert_eq!(attr_set(&part.mesh.mesh()), spec("houses"));
        }
        // The bridges, in their formats too: other than the houses'.
        let layout = |m: &Mesh| {
            m.attributes()
                .map(|(a, _)| (a.id, a.format))
                .collect::<Vec<_>>()
        };
        let bridges = build_tile_meshes(&with_bridge(package()), key)
            .unwrap()
            .bridges
            .mesh();
        let find =
            |name: &str| specimen_mesh(SPECIMENS.iter().find(|s| s.name == name).expect(name));
        assert_eq!(layout(&bridges), layout(&find("bridges")));
        assert_ne!(layout(&bridges), layout(&find("houses")));
        // The ride's first pipelines: the ground and the roads (the plants':
        // `tree_path::tests::the_warm_up_has_both_pipelines_for_every_tree_mesh`).
        // The ground as the ride draws it: without its white colours, with
        // a hill's offsets to the far level.
        m.terrain.drop_white();
        m.terrain.uvs_b[0][0] = 0.3;
        assert_eq!(layout(&m.terrain.mesh()), layout(&find("terrain")));
        let verges = layout(&find("roads with verges"));
        assert_eq!(layout(&m.roads.road_mesh()), verges);
        assert_eq!(layout(&m.roads_far.road_mesh()), verges);
        let street = MeshArrays {
            positions: vec![[0.0; 3]; 3],
            normals: vec![[0.0, 1.0, 0.0]; 3],
            colors: vec![[0.4, 0.4, 0.4, 3.0]; 3],
            uvs: vec![[0.0; 2]; 3],
            uvs_b: vec![[1.0, 5.0]; 3],
            indices: vec![0, 1, 2],
            packed: None,
        };
        let street = layout(&street.road_mesh());
        assert_eq!(street, layout(&find("roads")));
        if !m.overlays.indices.is_empty() {
            assert_eq!(layout(&m.overlays.road_mesh()), street);
        }
        assert_eq!(street, layout(&find("road overlays")));
    }

    /// The bridges are drawn with the houses' one material (realism plan
    /// TX2b): no material of their own, and their mesh is the same with and
    /// without the library's textures.
    #[test]
    fn bridges_are_drawn_with_the_house_material() {
        let mut app = stream_app(with_bridge(landuse_package()));
        app.init_asset::<BuildingMaterial>();
        let house = app
            .world_mut()
            .resource_mut::<Assets<BuildingMaterial>>()
            .add(BuildingMaterial {
                base: default(),
                extension: crate::building_material::BuildingExtension::new(
                    &crate::house_style::STYLES,
                    None,
                )
                .into(),
            });
        app.insert_resource(HouseMaterial {
            handle: house.clone(),
            textured: false,
            night: 0.0,
        });
        // A structure: the only meshes with this material that are neither
        // a house's level nor moved to their chunk.
        until(&mut app, "the bridge", |app| {
            let w = app.world_mut();
            w.query_filtered::<&MeshMaterial3d<BuildingMaterial>, Without<crate::quality::HouseLod>>()
                .iter(w)
                .any(|m| m.0 == house)
        });
        assert_eq!(app.world().resource::<Assets<BuildingMaterial>>().len(), 1);
    }

    #[test]
    fn tile_houses_come_in_three_levels_of_detail() {
        let key = TileKey { x: 0, z: 0 };
        let mut p = landuse_package();
        let house = p.buildings.as_ref().unwrap()[&key][0].clone();
        // A garden shed (12 m²): near and mid, not far.
        let shed = Building {
            kind: BuildingKind::Small,
            outline: vec![[40.0, 20.0], [44.0, 20.0], [44.0, 23.0], [40.0, 23.0]],
            roof: Roof::Gabled { height_m: 1.0 },
            ..house.clone()
        };
        p.buildings
            .as_mut()
            .unwrap()
            .get_mut(&key)
            .unwrap()
            .push(shed);
        let m = build_tile_meshes(&p, key).unwrap();
        let [near, mid, far] = m.houses.triangles();
        assert!(near > mid && mid > far && far > 0, "{near} {mid} {far}");
        // Both buildings lie in the first 250 m chunk of the 100 m tile.
        assert_eq!(m.houses.near.len(), 1);
        let n = &m.houses.near[0];
        assert_eq!(n.origin[0], 125.0);
        let mid_part = m.houses.mid.as_ref().unwrap();
        assert_eq!([mid_part.origin[0], mid_part.origin[2]], [50.0, 50.0]);
        // Positions are relative to the origins: the house spans x 10 … 22.
        let xs = |p: &crate::houses::HousePart| {
            p.mesh
                .positions
                .iter()
                .map(|q| q[0] + p.origin[0])
                .fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(x), b.max(x)))
        };
        let (lo, _) = xs(n);
        assert!(lo < 10.0 - 0.2, "the near roof overhangs: {lo}");
        let (lo, hi) = xs(mid_part);
        assert!(lo > 10.0 && hi < 44.0, "mid inside the walls: {lo} {hi}");
        // The ranges: near fades before mid, far starts before mid ends.
        let r = crate::houses::lod_ranges();
        assert!(r[0].end_margin.end < r[1].end_margin.start);
        assert!(r[2].start_margin.start < r[1].end_margin.start);
        // Camera-solid up to the ridge (or more: a steeper regional roof).
        let top = m.solid.top_at(16.0, 74.0).expect("solid house");
        assert!(top >= 7.5 + 3.0 * 0.5, "{top}");
    }

    use bevy::ecs::system::System;

    /// A streaming app as in a ride on `pkg` (the rider 50 m along the
    /// road at z = 50 m, a camera there).
    fn stream_app(pkg: WorldPackage) -> App {
        use ocw_core::RiderId;
        use ocw_world::Route;
        let pts = (0..=100)
            .map(|i| [f64::from(i) * 10.0, 5.0, 50.0])
            .collect();
        let route = Route::from_points("r", "R", pts, false, 6.0).unwrap();
        let mut view = RideView::new(route);
        view.riders.push(crate::RiderView {
            id: RiderId(1),
            name: "Ada Rider".into(),
            state: ocw_sim::RiderState {
                distance: 50.0,
                ..default()
            },
            power_w: 0.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: true,
            bike: Default::default(),
            look: None,
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        });
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<Image>()
            .init_asset::<StandardMaterial>()
            .init_asset::<SeeThroughMaterial>()
            .init_asset::<TerrainMaterial>()
            .init_asset::<crate::water::WaterMaterial>()
            .init_asset::<crate::far_terrain::FarMaterial>()
            .init_resource::<CameraObstacles>()
            .insert_resource(PackageWorld::single(Arc::new(pkg)))
            .insert_resource(view)
            .add_plugins(PackagePlugin);
        app.world_mut()
            .resource_mut::<crate::ground_detail::GroundDetailSettings>()
            .mode = crate::ground_detail::GroundDetailMode::Full;
        app.world_mut().spawn((
            Camera3d::default(),
            Camera::default(),
            GlobalTransform::from_translation(Vec3::new(50.0, 7.0, 50.0)),
        ));
        app
    }

    /// The streaming systems of [`PackagePlugin`], run by hand: a frame like
    /// the app's, or the race of 2026-11-27 – the systems run, then a ride
    /// switch ([`crate::rebuild_scene`], exclusive and unordered with them in
    /// the app) despawns the scene, then their commands are applied.
    struct Racer(Vec<Box<dyn System<In = (), Out = ()>>>);

    impl Racer {
        fn new(world: &mut World) -> Self {
            let mut v: Vec<Box<dyn System<In = (), Out = ()>>> = vec![
                Box::new(IntoSystem::into_system(load_neighbours)),
                Box::new(IntoSystem::into_system(stream_tiles)),
                Box::new(IntoSystem::into_system(upload_tiles)),
                Box::new(IntoSystem::into_system(
                    crate::far_terrain::update_far_terrain,
                )),
                Box::new(IntoSystem::into_system(crate::lazy_houses::lazy_houses)),
                Box::new(IntoSystem::into_system(crate::vegetation::lazy_plants)),
                Box::new(IntoSystem::into_system(crate::ground_detail::lazy_ground)),
            ];
            for s in &mut v {
                s.initialize(world);
            }
            Racer(v)
        }

        /// A frame like the app's (each system's commands applied after it).
        fn frame(&mut self, world: &mut World) {
            for s in &mut self.0 {
                s.run((), world).expect("runs");
            }
        }

        /// The systems, the switch, then their commands.
        fn switch(&mut self, world: &mut World) {
            for s in &mut self.0 {
                s.run_without_applying_deferred((), world).expect("runs");
            }
            crate::rebuild_scene(world);
            for s in &mut self.0 {
                s.apply_deferred(world);
            }
        }
    }

    /// The tile parents in the scene and those the streamer knows.
    fn tiles(app: &mut App) -> (usize, usize) {
        let w = app.world_mut();
        let drawn = w
            .query_filtered::<(), With<crate::street_lamps::LampSpots>>()
            .iter(w)
            .count();
        (drawn, w.resource::<TileStreamer>().loaded.len())
    }

    fn count<C: Component>(app: &mut App) -> usize {
        let w = app.world_mut();
        w.query_filtered::<(), With<C>>().iter(w).count()
    }

    /// Updates until `done` (the builds run on the task pool's threads).
    /// Bounded by wall time, not frames: on a loaded build machine the
    /// task pool's builds took longer than 3000 short frames (a flaky
    /// failure in a merge check, 2026-11-27).
    fn until(app: &mut App, what: &str, mut done: impl FnMut(&mut App) -> bool) {
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_secs(120) {
            if done(app) {
                return;
            }
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let state = (
            count::<crate::ground_detail::LazyGround>(app),
            count::<crate::ground_detail::GroundBuild>(app),
            count::<crate::vegetation::LazyPlants>(app),
            count::<crate::vegetation::LazyBuild>(app),
            tiles(app),
        );
        panic!(
            "{what}: not reached (ground chunks, builds, plant chunks, builds, tiles: {state:?})"
        );
    }

    /// Updates until a build of the task pool is done but not yet taken by
    /// its system (`done`), bounded by wall time like [`until`]: the
    /// systems hold the finished results while [`crate::late::HoldResults`]
    /// is in the world, so a build cannot be taken before it is seen
    /// (whatever the scheduling); the hold is lifted before it returns, so
    /// the next frame (the switch) takes the result. Without it a build that
    /// finished before its system polled it – a busy task pool, a long
    /// frame, the far terrain polled right after its spawn – was taken in
    /// that same update and never seen in flight, and with the one far
    /// terrain build it never came again (the flaky "… in flight: not
    /// reached" of `make check` under load, 2026-11-28/29).
    fn until_built(app: &mut App, what: &str, done: impl Fn(&mut App) -> bool) {
        app.world_mut().insert_resource(crate::late::HoldResults);
        until(app, what, done);
        app.world_mut()
            .remove_resource::<crate::late::HoldResults>();
    }

    /// Ground-detail and plant builds done on the task pool but not yet
    /// put on their chunks, and the far terrain built but not yet spawned.
    fn in_flight(app: &mut App) -> (bool, bool, bool) {
        let w = app.world_mut();
        let ground = w
            .query::<&crate::ground_detail::GroundBuild>()
            .iter(w)
            .any(crate::ground_detail::GroundBuild::is_finished);
        let plants = w
            .query::<&crate::vegetation::LazyBuild>()
            .iter(w)
            .any(crate::vegetation::LazyBuild::is_finished);
        let far = w
            .resource::<crate::far_terrain::FarTerrain>()
            .built_unspawned();
        (ground, plants, far)
    }

    /// A ride or world switch while tiles, ground detail, plants and the far
    /// terrain are still being built (the panic of 2026-11-27: a ground
    /// detail mesh inserted into a chunk the switch had despawned): no
    /// panic, the old results are dropped – nothing of the old scene is left
    /// – and the new scene's tiles and chunks get their own.
    /// [`landuse_package`]'s tile `n` times in a row along x.
    fn landuse_row(n: i32) -> WorldPackage {
        let mut pkg = landuse_package();
        let key0 = TileKey { x: 0, z: 0 };
        let tile = pkg.tiles[&key0].clone();
        let lu = pkg.landuse.as_ref().unwrap().tiles[&key0].clone();
        let keys: Vec<TileKey> = (0..n).map(|x| TileKey { x, z: 0 }).collect();
        pkg.tiles = keys
            .iter()
            .map(|&key| {
                (
                    key,
                    Tile {
                        key,
                        ..tile.clone()
                    },
                )
            })
            .collect();
        pkg.landuse.as_mut().unwrap().tiles = keys.iter().map(|&k| (k, lu.clone())).collect();
        pkg
    }

    /// Updates until the world around the camera is built (tiles, far
    /// terrain, every ground and plant mesh) and the dropped handles have
    /// left their stores; what the app holds then.
    ///
    /// Built means: nothing in flight for [`QUIET_FRAMES`] frames in a row.
    /// One such frame says little – chunks just spawned have no build yet
    /// (the first pass skips them, a later one starts them), and
    /// between two batches of builds there is none either. The wait
    /// mostly ended there, with none of the 748 ground chunks built (105
    /// meshes), and sometimes after all of them (417).
    fn settled(app: &mut App, what: &str) -> crate::memory::Census {
        let mut quiet = 0;
        until(app, what, |app| {
            let (drawn, known) = tiles(app);
            let w = app.world_mut();
            let building = w.resource::<TileStreamer>().building.len()
                + w.resource::<TileStreamer>().ready.len()
                + w.query::<&crate::ground_detail::GroundBuild>()
                    .iter(w)
                    .count()
                + w.query::<&crate::vegetation::LazyBuild>().iter(w).count();
            let built = known >= 3
                && drawn == known
                && building == 0
                && count::<crate::far_terrain::FarTile>(app) > 0;
            quiet = if built { quiet + 1 } else { 0 };
            quiet >= QUIET_FRAMES
        });
        crate::memory::census(app.world_mut())
    }

    /// Frames without a build after which none is to come: more than a new
    /// chunk waits for its first pass (skipped in the frame it comes in),
    /// and enough for the dropped handles.
    const QUIET_FRAMES: u32 = 12;

    /// The world-switch leak (spec 11.4.2 S9 *World switch frees the old
    /// world*; 8.6 GB RSS after a switch and back, v8.27): switching away
    /// drops every entity, mesh, image and material of the old world and
    /// the old world itself (its set and home package), so five round
    /// trips hold what the first visit held.
    #[test]
    fn a_world_switch_frees_the_old_world() {
        let mut app = stream_app(landuse_row(6));
        app.add_plugins(crate::memory::MemoryPlugin);
        app.update();
        let start = settled(&mut app, "world A");
        assert_eq!((start.world_sets, start.home_packages), (1, 1), "{start:?}");
        assert!(start.meshes.count > 10 && start.entities > 100, "{start:?}");
        // Rounds 1 and 2 set each world's bound (a switch also spawns the
        // ride's own scene: light, route terrain, arch; a build still
        // settling may add some), rounds 3 to 5 must stay within it.
        let mut bound: HashMap<&str, (usize, usize, usize, usize)> = HashMap::new();
        for round in 1..=5 {
            for (name, pkg) in [("B", landuse_row(4)), ("A", landuse_row(6))] {
                app.world_mut()
                    .insert_resource(PackageWorld::single(Arc::new(pkg)));
                crate::rebuild_scene(app.world_mut());
                let c = settled(&mut app, name);
                assert_eq!(
                    (c.world_sets, c.home_packages),
                    (1, 1),
                    "round {round}, in {name}: the old world is still alive: {c:?}"
                );
                let held = (c.entities, c.meshes.count, c.images.count, c.materials);
                let b = bound.entry(name).or_insert(held);
                if round <= 2 {
                    *b = (
                        b.0.max(held.0),
                        b.1.max(held.1),
                        b.2.max(held.2),
                        b.3.max(held.3),
                    );
                } else {
                    assert!(
                        held.0 <= b.0 && held.1 <= b.1 && held.2 <= b.2 && held.3 <= b.3,
                        "round {round}, in {name}: more than before (entities, meshes, images, materials) {held:?} > {b:?}"
                    );
                }
            }
        }
    }

    /// The browser's textures come while riding (realism plan E1): the
    /// tiles already drawn take them in place – not one is built again –
    /// and lose them, with their weights, when a phone runs short of
    /// memory; a tile built after that makes no weights.
    #[test]
    fn late_ground_textures_reach_the_drawn_tiles_without_a_rebuild() {
        use crate::materials::{Maps, MaterialLibrary, sync_maps};
        use ocw_assets::materials::{MaterialManifest, SHIPPED, UNKNOWN_MEAN};
        let manifest = MaterialManifest::parse(SHIPPED).unwrap();
        let lib =
            MaterialLibrary::look_only(&manifest, |m| m.mean.unwrap_or(UNKNOWN_MEAN)).unwrap();
        let mut app = stream_app(landuse_row(3));
        app.insert_resource(lib);
        app.add_systems(
            Update,
            sync_maps.run_if(resource_exists_and_changed::<MaterialLibrary>),
        );
        settled(&mut app, "flat");
        let drawn = |app: &App| {
            let w = app.world();
            let terrain = w.resource::<Assets<TerrainMaterial>>();
            let mut v: Vec<_> = w
                .resource::<TileStreamer>()
                .terrain
                .iter()
                .map(|(id, h)| {
                    let e = &terrain.get(h).unwrap().extension;
                    let maps = e.albedo.is_some() && e.normal.is_some();
                    (*id, h.id(), e.look.textured(), maps, e.splat.is_some())
                })
                .collect();
            v.sort_by_key(|t| t.0);
            v
        };
        let flat = drawn(&app);
        assert!(flat.len() >= 2, "{flat:?}");
        assert!(flat.iter().all(|t| (t.2, t.3, t.4) == (false, false, true)));

        let maps = {
            let mut images = app.world_mut().resource_mut::<Assets<Image>>();
            Maps {
                albedo: images.add(Image::default()),
                normal: images.add(Image::default()),
            }
        };
        let mut lib = app.world_mut().resource_mut::<MaterialLibrary>();
        *lib.maps_mut("ground-default").unwrap() = Some(maps);
        app.update();
        let textured = drawn(&app);
        assert!(
            textured
                .iter()
                .all(|t| (t.2, t.3, t.4) == (true, true, true))
        );
        let ids = |v: &[(TileId, AssetId<TerrainMaterial>, bool, bool, bool)]| {
            v.iter().map(|t| (t.0, t.1)).collect::<Vec<_>>()
        };
        assert_eq!(ids(&flat), ids(&textured), "a tile was built again");

        let mut lib = app.world_mut().resource_mut::<MaterialLibrary>();
        lib.drop_maps();
        lib.flat = true;
        app.update();
        let dropped = drawn(&app);
        assert!(
            dropped
                .iter()
                .all(|t| (t.2, t.3, t.4) == (false, false, false))
        );
        assert_eq!(ids(&flat), ids(&dropped), "a tile was built again");
        let lib = app.world().resource::<MaterialLibrary>();
        let set = lib.set_for(None);
        assert!(TileLook::of_library(lib, set).mix.is_none());
    }

    #[test]
    fn a_world_switch_drops_the_results_still_in_flight() {
        let mut app = stream_app(landuse_row(6));
        app.update();
        let mut racer = Racer::new(app.world_mut());
        // Its first frame sees every chunk as new (and skips it).
        racer.frame(app.world_mut());
        // 1. Ground detail (and plants) built, not yet on their chunks.
        until_built(&mut app, "ground detail in flight", |app| in_flight(app).0);
        racer.switch(app.world_mut());
        assert_eq!(tiles(&mut app), (0, 0), "tiles of the old scene left");
        assert_eq!(count::<crate::ground_detail::LazyGround>(&mut app), 0);
        assert_eq!(count::<crate::ground_detail::GroundPatches>(&mut app), 0);
        assert_eq!(count::<crate::vegetation::LazyPlants>(&mut app), 0);
        // 2. A teleport in the switch's frame: its tiles are built and
        // uploaded in that frame, spawned after the switch – and despawned
        // again.
        until(&mut app, "tiles again", |app| tiles(app).1 >= 2);
        app.world_mut().resource_mut::<RideView>().riders[0]
            .state
            .distance = 450.0;
        racer.switch(app.world_mut());
        assert_eq!(tiles(&mut app), (0, 0), "tiles of the old scene left");
        // 3. The far terrain built, not yet spawned: the same.
        until_built(&mut app, "far terrain in flight", |app| in_flight(app).2);
        racer.switch(app.world_mut());
        assert_eq!(tiles(&mut app), (0, 0), "tiles of the old scene left");
        assert_eq!(count::<crate::far_terrain::FarTile>(&mut app), 0);
        // 4. The new scene streams its own (back at the start, by the
        // camera): tiles, ground detail, plants and one far terrain (not
        // two).
        app.world_mut().resource_mut::<RideView>().riders[0]
            .state
            .distance = 50.0;
        until(&mut app, "new tiles", |app| tiles(app).1 >= 3);
        until(&mut app, "new ground detail", |app| {
            let w = app.world_mut();
            w.query::<&crate::ground_detail::LazyGround>()
                .iter(w)
                .any(|l| l.built.is_some())
        });
        // The chunks waiting for their meshes are bare placeholders: no
        // visibility for the per-frame visibility systems to walk (10G
        // *Draws by kind*: 17,600 of them were a tenth of the browser's
        // frame); a built one is drawn at the preset's range.
        {
            let w = app.world_mut();
            let rows: Vec<(bool, bool, bool)> = w
                .query::<(
                    &crate::ground_detail::LazyGround,
                    Has<Visibility>,
                    Has<bevy::camera::visibility::VisibilityRange>,
                )>()
                .iter(w)
                .map(|(l, v, r)| (l.built.is_some(), v, r))
                .collect();
            for (built, vis, range) in rows {
                assert_eq!((vis, range), (built, built), "built {built}");
            }
        }
        until(&mut app, "new plants", |app| {
            let w = app.world_mut();
            w.query_filtered::<(), (With<crate::vegetation::LazyPlants>, With<Mesh3d>)>()
                .iter(w)
                .next()
                .is_some()
        });
        until(&mut app, "new far terrain", |app| {
            count::<crate::far_terrain::FarTile>(app) > 0
        });
        let (drawn, known) = tiles(&mut app);
        assert_eq!(drawn, known, "every tile drawn is the streamer's");
        let far = app
            .world()
            .resource::<crate::far_terrain::FarTerrain>()
            .tile_count();
        assert_eq!(count::<crate::far_terrain::FarTile>(&mut app), far);
    }

    /// Ground detail costs no entity where no camera is near (7,487 of a
    /// Quest 3's 11,725 entities, 2026-12-26): a tile's chunks are one
    /// list, those near the camera get their entities and meshes, and give
    /// them back when it goes away.
    #[test]
    fn ground_detail_has_entities_only_near_the_camera() {
        use crate::ground_detail::{GroundChunks, LazyGround};
        let mut app = stream_app(landuse_package());
        let waiting = |app: &mut App| -> usize {
            let w = app.world_mut();
            let mut q = w.query::<&GroundChunks>();
            q.iter(w).map(GroundChunks::waiting).sum()
        };
        let look_from = |app: &mut App, x: f32| {
            let w = app.world_mut();
            let mut q = w.query_filtered::<&mut GlobalTransform, With<Camera3d>>();
            *q.single_mut(w).unwrap() = GlobalTransform::from_xyz(x, 7.0, 50.0);
        };
        look_from(&mut app, 90_000.0);
        until(&mut app, "the tile", |app| waiting(app) > 0);
        for _ in 0..20 {
            app.update();
        }
        let all = waiting(&mut app);
        assert_eq!(count::<LazyGround>(&mut app), 0, "no camera is near");
        look_from(&mut app, 50.0);
        until(&mut app, "ground detail near the camera", |app| {
            let w = app.world_mut();
            let mut q = w.query::<&LazyGround>();
            let mut near = q.iter(w).peekable();
            near.peek().is_some() && near.all(|l| l.built.is_some())
        });
        let near = count::<LazyGround>(&mut app);
        assert_eq!(waiting(&mut app) + near, all, "every chunk is one of both");
        look_from(&mut app, 90_000.0);
        until(&mut app, "the chunks back in the list", |app| {
            count::<LazyGround>(app) == 0
        });
        assert_eq!(waiting(&mut app), all);
        assert_eq!(count::<crate::ground_detail::GroundPatches>(&mut app), 0);
    }

    /// The far plant meshes on the GPU now: (meshes, vertices) and the
    /// lazy far chunks without a mesh.
    fn far_plants(app: &mut App) -> (usize, usize, usize) {
        let ids: Vec<AssetId<Mesh>> = {
            let w = app.world_mut();
            w.query_filtered::<&Mesh3d, With<crate::quality::TileTrees>>()
                .iter(w)
                .map(|m| m.0.id())
                .collect()
        };
        let meshes = app.world().resource::<Assets<Mesh>>();
        let n = ids.len();
        let v: usize = ids
            .iter()
            .map(|id| meshes.get(*id).map_or(0, |m| m.count_vertices()))
            .sum();
        let w = app.world_mut();
        let waiting = w
            .query_filtered::<&crate::vegetation::LazyPlants, Without<Mesh3d>>()
            .iter(w)
            .filter(|l| l.far)
            .count();
        (n, v, waiting)
    }

    /// The user's log of 2026-12-14 (Firefox, WebGL 2, quality low, Black
    /// Forest north): the far plant meshes of every resident tile grew to
    /// 292 MB of GPU memory (6.6 M vertices in 750 meshes for 49 – 81
    /// tiles) while the trees are drawn to 1.2 km only, and the page was
    /// killed. With a limited tree range a chunk's far mesh is built only
    /// near the camera and dropped behind it; unlimited (High) keeps the
    /// far meshes of every tile.
    #[test]
    fn far_plants_are_built_only_within_the_tree_range() {
        let mut pkg = landuse_package();
        let key0 = TileKey { x: 0, z: 0 };
        let tile = pkg.tiles[&key0].clone();
        let lu = pkg.landuse.as_ref().unwrap().tiles[&key0].clone();
        let keys: Vec<TileKey> = (0..4).map(|x| TileKey { x, z: 0 }).collect();
        pkg.tiles = keys
            .iter()
            .map(|&key| {
                (
                    key,
                    Tile {
                        key,
                        ..tile.clone()
                    },
                )
            })
            .collect();
        pkg.landuse.as_mut().unwrap().tiles = keys.iter().map(|&k| (k, lu.clone())).collect();
        let camera_at = |app: &mut App, x: f32| {
            let w = app.world_mut();
            let mut cams = w.query_filtered::<&mut GlobalTransform, With<Camera3d>>();
            for mut g in cams.iter_mut(w) {
                *g = GlobalTransform::from_translation(Vec3::new(x, 7.0, 50.0));
            }
        };
        let idle = |app: &mut App| {
            for _ in 0..60 {
                app.update();
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        };
        let start = |tree_m: Option<f32>| {
            let mut app = stream_app(pkg.clone());
            // The chunks' places (MinimalPlugins has no propagation).
            app.add_plugins(TransformPlugin);
            let preset = crate::quality::QualityPreset {
                tree_view_m: tree_m,
                ..Default::default()
            };
            app.insert_resource(crate::quality::RenderQuality(preset));
            app.insert_resource(StreamRadius(3));
            until(&mut app, "the tiles", |app| tiles(app).1 >= 3);
            app
        };
        // Unlimited (High): every chunk's far mesh with its tile.
        let mut all = start(None);
        until(&mut all, "far plants", |app| far_plants(app).0 > 0);
        idle(&mut all);
        let (n_all, v_all, lazy_all) = far_plants(&mut all);
        assert_eq!(lazy_all, 0, "unlimited: built with the tiles");
        // A tree range of 300 m with the camera 1.5 km from the forest
        // (the tiles resident, the trees out of range): no far mesh.
        let mut near = start(Some(300.0));
        camera_at(&mut near, 1_500.0);
        idle(&mut near);
        let (n, _, waiting) = far_plants(&mut near);
        assert_eq!(n, 0, "no far plants out of range");
        assert_eq!(waiting, n_all, "every chunk waits");
        // The camera comes to the forest: the far meshes within the range
        // and its margin, the same as the tile's own.
        camera_at(&mut near, 50.0);
        until(&mut near, "far plants near", |app| {
            let busy = {
                let w = app.world_mut();
                w.query::<&crate::vegetation::LazyBuild>().iter(w).count()
            };
            far_plants(app).0 > 0 && busy == 0
        });
        idle(&mut near);
        let (n, v, waiting) = far_plants(&mut near);
        assert_eq!((n, waiting), (n_all, 0), "the forest lies within 600 m");
        assert_eq!(v, v_all, "the same far models");
        // It rides away: the far meshes go again.
        camera_at(&mut near, 1_500.0);
        until(&mut near, "far plants dropped", |app| {
            far_plants(app).0 == 0
        });
    }

    /// A row of `n` 100 m tiles, each half forest (the far plants' test
    /// package).
    fn forest_row(n: i32) -> WorldPackage {
        let mut pkg = landuse_package();
        let key0 = TileKey { x: 0, z: 0 };
        let tile = pkg.tiles[&key0].clone();
        let lu = pkg.landuse.as_ref().unwrap().tiles[&key0].clone();
        let keys: Vec<TileKey> = (0..n).map(|x| TileKey { x, z: 0 }).collect();
        pkg.tiles = keys
            .iter()
            .map(|&key| {
                (
                    key,
                    Tile {
                        key,
                        ..tile.clone()
                    },
                )
            })
            .collect();
        pkg.landuse.as_mut().unwrap().tiles = keys.iter().map(|&k| (k, lu.clone())).collect();
        pkg
    }

    /// The rider and the camera at `x` m along the test route.
    fn ride_to(app: &mut App, x: f32) {
        app.world_mut().resource_mut::<RideView>().riders[0]
            .state
            .distance = f64::from(x);
        let w = app.world_mut();
        let mut cams = w.query_filtered::<&mut GlobalTransform, With<Camera3d>>();
        for mut g in cams.iter_mut(w) {
            *g = GlobalTransform::from_translation(Vec3::new(x, 7.0, 50.0));
        }
    }

    /// The plant chunks with a built mesh: (far, near).
    fn plant_meshes(app: &mut App) -> (usize, usize) {
        let w = app.world_mut();
        let mut q = w.query_filtered::<&crate::vegetation::LazyPlants, With<Mesh3d>>();
        q.iter(w).fold(
            (0, 0),
            |(f, n), l| if l.far { (f + 1, n) } else { (f, n + 1) },
        )
    }

    /// The iPhone of 2026-12-20 (Firefox on iOS, WebGL 2, Low, saver, 41
    /// others; spec 14 Phase 10 B7 *A tile crossing on a phone*): one tile
    /// crossing took the far plants from 50 to 93 meshes and the near ones
    /// up by 3 MB within a second – every chunk within its build distance
    /// of the newly meshed tiles got its mesh while the old tiles' stayed –
    /// and the page died. With a phone's [`crate::vegetation::PlantCap`]
    /// the plant meshes never pass the cap, during the crossing too, and
    /// the nearest chunks have theirs; without one (the desktop, and the
    /// phone before) the crossing adds them.
    #[test]
    fn a_tile_crossing_on_a_phone_keeps_the_plant_meshes_under_the_cap() {
        use crate::vegetation::PlantCap;
        let pkg = forest_row(6);
        let cross = |cap: Option<PlantCap>| {
            let mut app = stream_app(pkg.clone());
            app.add_plugins(TransformPlugin);
            app.insert_resource(crate::quality::RenderQuality(
                crate::quality::QualityPreset {
                    tree_view_m: Some(150.0),
                    ..Default::default()
                },
            ));
            app.insert_resource(StreamRadius(1));
            if let Some(c) = cap {
                app.insert_resource(c);
            }
            ride_to(&mut app, 50.0);
            let settle = |app: &mut App, what: &str| {
                until(app, what, |app| {
                    let busy = count::<crate::vegetation::LazyBuild>(app);
                    plant_meshes(app).0 > 0 && busy == 0
                });
                for _ in 0..30 {
                    app.update();
                }
            };
            until(&mut app, "the first tiles", |app| tiles(app).1 >= 2);
            settle(&mut app, "the first plants");
            let before = plant_meshes(&mut app);
            // Across two tile borders, the most at any frame.
            let mut most = before;
            for x in [120.0, 190.0, 260.0] {
                ride_to(&mut app, x);
                let start = std::time::Instant::now();
                while start.elapsed() < std::time::Duration::from_millis(400) {
                    app.update();
                    let (f, n) = plant_meshes(&mut app);
                    most = (most.0.max(f), most.1.max(n));
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
            until(&mut app, "the tiles after the crossing", |app| {
                app.world()
                    .resource::<TileStreamer>()
                    .loaded
                    .contains_key(&(0, TileKey { x: 3, z: 0 }))
            });
            settle(&mut app, "the plants after the crossing");
            let (f, n) = plant_meshes(&mut app);
            most = (most.0.max(f), most.1.max(n));
            // The nearest far chunk to the camera has its mesh.
            let nearest_built = {
                let w = app.world_mut();
                let mut q = w.query::<(
                    &crate::vegetation::LazyPlants,
                    &GlobalTransform,
                    Has<Mesh3d>,
                )>();
                q.iter(w)
                    .filter(|(l, _, _)| l.far)
                    .map(|(_, g, built)| {
                        (g.translation().distance(Vec3::new(260.0, 7.0, 50.0)), built)
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .is_some_and(|(_, built)| built)
            };
            (before, most, nearest_built)
        };
        let (before, most, _) = cross(None);
        assert!(
            most.0 > before.0 + 4,
            "uncapped, the crossing adds far meshes: {before:?} → {most:?}"
        );
        let cap = PlantCap {
            far: Some(8),
            near: Some(6),
        };
        let (before, most, nearest) = cross(Some(cap));
        assert!(before.0 > 0 && before.0 <= 8, "{before:?}");
        assert!(
            most.0 <= 8 && most.1 <= 6,
            "a crossing never passes the cap: {before:?} → {most:?}"
        );
        assert!(nearest, "the nearest far chunk keeps its mesh");
    }

    /// With a limited tree range the tile's build leaves the far plant
    /// meshes out (they come from the recipes near the camera; built with
    /// the tile they only raised the build's heap peak, B7 *A tile
    /// crossing on a phone*); the chunks still count their far plants.
    #[test]
    fn a_lazy_tree_range_builds_tiles_without_far_meshes() {
        let pkg = landuse_package();
        let key = TileKey { x: 0, z: 0 };
        let full = build_tile_meshes_look(&pkg, key, None, &TileLook::default()).unwrap();
        let lazy = build_tile_meshes_look(
            &pkg,
            key,
            None,
            &TileLook::default().with_lazy_far_plants(true),
        )
        .unwrap();
        let far = |t: &TileMeshes| t.plants.chunks.iter().map(|c| c.far.bytes()).sum::<usize>();
        let counted = |t: &TileMeshes| t.plants.chunks.iter().map(|c| c.far_plants).sum::<usize>();
        assert!(far(&full) > 0 && counted(&full) > 0);
        assert_eq!(far(&lazy), 0);
        assert_eq!(counted(&lazy), counted(&full));
        assert_eq!(lazy.plants.chunks.len(), full.plants.chunks.len());
        assert!(tile_bytes(&lazy) + far(&full) as u64 <= tile_bytes(&full) + 1);
    }

    /// The admission of a phone's tiles (B7 *A tile crossing on a phone*):
    /// the rider's own tile always, the others while the guard's room
    /// covers each one's estimated build.
    #[test]
    fn tiles_are_admitted_while_the_memory_guard_leaves_room() {
        let id = |x| (0usize, TileKey { x, z: 0 });
        let ids = [(0, id(0)), (1, id(1)), (1, id(2)), (2, id(3))];
        assert_eq!(
            admit_tiles(&ids, None, 10),
            (vec![id(0), id(1), id(2), id(3)], false)
        );
        assert_eq!(admit_tiles(&ids, Some(25), 10), (vec![id(0), id(1)], true));
        assert_eq!(admit_tiles(&ids, Some(0), 10), (vec![id(0)], true));
        assert_eq!(
            admit_tiles(&ids[1..], Some(30), 10),
            (vec![id(1), id(2), id(3)], false)
        );
    }

    /// The same in the app: without room only the rider's own tile is
    /// built when it crosses into the next one, and the meshed tile no
    /// longer wanted (kept by the drop margin) goes at once – the old ring
    /// is freed before the new one is built; with room again the next tile
    /// comes.
    #[test]
    fn without_room_a_crossing_builds_only_the_riders_tile_and_frees_the_old_ring() {
        let mut app = stream_app(forest_row(6));
        app.insert_resource(StreamRadius(1));
        ride_to(&mut app, 50.0);
        until(&mut app, "the first tiles", |app| tiles(app).1 >= 2);
        let loaded = |app: &App| {
            let mut v: Vec<i32> = app
                .world()
                .resource::<TileStreamer>()
                .loaded
                .keys()
                .map(|(_, k)| k.x)
                .collect();
            v.sort();
            v
        };
        assert_eq!(loaded(&app), vec![0, 1]);
        app.insert_resource(MemoryHeadroom(Some(0)));
        ride_to(&mut app, 250.0);
        until(&mut app, "the rider's tile", |app| loaded(app).contains(&2));
        for _ in 0..60 {
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(loaded(&app), vec![1, 2], "tile 0 freed, tile 3 not built");
        app.insert_resource(MemoryHeadroom(None));
        until(&mut app, "the next tile with room", |app| {
            loaded(app).contains(&3)
        });
    }

    /// A phone starts the next tile only when the last one's upload is off
    /// the heap, some frames later; a desktop at once.
    #[test]
    fn a_phone_lets_a_tile_s_upload_go_before_the_next_build() {
        for (pace, frames) in [(TileBuildPace::PHONE, 4), (TileBuildPace::default(), 0)] {
            let mut app = stream_app(forest_row(6));
            app.insert_resource(StreamRadius(1)).insert_resource(pace);
            ride_to(&mut app, 50.0);
            // The desktop's urgent ring has the neighbour at once.
            let mut quiet = 0;
            until(&mut app, "the second tile started", |app| {
                let s = app.world().resource::<TileStreamer>();
                let on_its_way = s.building.len() + s.ready.len();
                if s.loaded.len() == 1 && on_its_way == 0 {
                    quiet += 1;
                }
                s.loaded.len() + on_its_way >= 2
            });
            assert!(quiet >= frames && (frames > 0 || quiet == 0), "{quiet}");
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn native_tile_tasks_finish_the_same_meshes_before_upload() {
        AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::new);
        let set = Arc::new(WorldSet::new("test", Arc::new(landuse_package())));
        let id = (0, TileKey { x: 0, z: 0 });
        let look = TileLook::default();
        let direct = build_now(&set, id, &look).unwrap();
        let built = block_on(build_task(&set, id, &look, None, None)).unwrap();
        assert_eq!(built.build_bytes, tile_bytes(&direct));
        let worker = built.meshes;
        assert!(worker.terrain.packed.is_some());
        assert!(worker.roads.packed.is_some());
        assert!(worker.houses.near_lazy.is_none());
        assert!(!worker.houses.near.is_empty());
        assert!(worker.houses.near.iter().all(|p| p.mesh.packed.is_some()));
        assert!(tile_bytes(&worker) < tile_bytes(&direct));
        assert_same_tile_meshes(direct, worker);
    }

    /// A tile built for a phone is the same tile: every mesh of it equals
    /// the desktop's, the near houses made one by one too, and it waits for
    /// its upload in much less.
    #[test]
    fn a_lean_tile_has_the_same_meshes_in_less_memory() {
        let key = TileKey { x: 0, z: 0 };
        let mut pkg = landuse_package();
        let b = pkg.buildings.as_mut().unwrap().get_mut(&key).unwrap();
        for i in 0..40u8 {
            let mut h = b[0].clone();
            let d = [f32::from(i % 8) * 20.0, f32::from(i / 8) * 30.0 + 10.0];
            h.outline
                .iter_mut()
                .for_each(|p| *p = [p[0] + d[0], p[1] + d[1]]);
            b.push(h);
        }
        let make = |lean| {
            let look = TileLook::default().with_lean(lean);
            build_tile_meshes_look(&pkg, key, None, &look).unwrap()
        };
        let (full, lean) = (make(false), make(true));
        assert!(tile_bytes(&lean) * 10 < tile_bytes(&full) * 7, "in less");
        let lazy = lean.houses.near_lazy.as_ref().unwrap();
        assert!(lean.houses.near.is_empty() && !lean.houses.is_empty());
        assert_eq!(lazy.len(), full.houses.near.len());
        let near: Vec<_> = (0..lazy.len()).map(|i| lazy.part(i)).collect();
        for (i, (a, b)) in full.houses.near.iter().zip(&near).enumerate() {
            assert_eq!((a.origin, a.origin), (b.origin, lazy.origin(i)));
        }
        let mut lean = lean;
        lean.houses.near = near;
        assert_same_tile_meshes(full, lean);
    }

    fn assert_same_tile_meshes(full: TileMeshes, other: TileMeshes) {
        let bounds = |t: &TileMeshes| {
            crate::quality::RoadBounds::of([&t.roads, &t.roads_far, &t.overlays]).aabb()
        };
        assert_eq!(bounds(&full), bounds(&other));
        let all = |mut t: TileMeshes| -> Vec<Mesh> {
            t.terrain.drop_white();
            let houses = t
                .houses
                .near
                .into_iter()
                .chain(t.houses.mid)
                .chain(t.houses.far);
            let mut out: Vec<Mesh> = [t.roads, t.roads_far, t.overlays]
                .into_iter()
                .map(MeshArrays::road_mesh)
                .collect();
            out.extend([t.terrain, t.water, t.road_walls, t.bridges].map(MeshArrays::mesh));
            out.extend(houses.map(|p| p.mesh.mesh()));
            out.extend(t.obstacles.chunks.into_iter().map(|c| c.mesh.mesh()));
            out.extend([t.lamps.poles.mesh(), t.lamps.heads.mesh()]);
            for cell in t.lamps.lod {
                out.extend(cell.near.into_iter().chain(cell.far).map(MeshArrays::mesh));
            }
            out
        };
        let (full, other) = (all(full), all(other));
        assert_eq!(full.len(), other.len());
        for (i, (a, b)) in full.iter().zip(&other).enumerate() {
            let data = |m: &Mesh| (m.count_vertices(), m.create_packed_vertex_buffer_data());
            assert_eq!(data(a), data(b), "mesh {i}");
            let ix = |m: &Mesh| m.get_index_buffer_bytes().map(<[u8]>::to_vec);
            assert_eq!(ix(a), ix(b), "mesh {i}");
        }
    }

    /// A phone's houses: every chunk in range of the rider has its near
    /// mesh in every frame, from the first one of its tile, the ones out of
    /// range have none and lose it again; mid and far come with the tile. A
    /// desktop's tile has all.
    #[test]
    fn a_phone_has_the_near_houses_that_can_be_seen() {
        const N: usize = 5;
        let mut pkg = forest_row(N as i32);
        let size = 400.0;
        pkg.tile_size_m = size;
        let b = pkg.buildings.as_mut().unwrap();
        let house = b[&TileKey { x: 0, z: 0 }][0].clone();
        for x in 1..N as i32 {
            let mut h = house.clone();
            h.outline.iter_mut().for_each(|p| p[0] += x as f32 * size);
            b.insert(TileKey { x, z: 0 }, vec![h]);
        }
        // Per near chunk of the tiles that are not new: how far from the
        // rider, whether meshed.
        let near = |app: &mut App, x: f32| -> Vec<(f32, bool)> {
            let w = app.world_mut();
            let chunks: Vec<(u8, Option<AssetId<Mesh>>, Vec3)> = w
                .query::<(
                    &crate::quality::HouseLod,
                    Option<&Mesh3d>,
                    &Transform,
                    Option<&crate::lazy_houses::LazyHouses>,
                )>()
                .iter(w)
                .filter(|q| q.3.is_none_or(|l| l.wait == 0) || q.1.is_some())
                .map(|(l, m, t, _)| (l.0, m.map(|m| m.0.id()), t.translation))
                .collect();
            let meshes = w.resource::<Assets<Mesh>>();
            let has = |m: Option<AssetId<Mesh>>| m.is_some_and(|m| meshes.contains(m));
            assert!(chunks.iter().all(|c| c.0 == 0 || has(c.1)), "mid and far");
            let near = chunks.iter().filter(|c| c.0 == 0);
            near.map(|c| (c.2.distance(Vec3::new(x, 7.0, 50.0)), has(c.1)))
                .collect()
        };
        let end = crate::houses::NEAR_END_M[1];
        for (pace, all) in [
            (TileBuildPace::PHONE, false),
            (TileBuildPace::default(), true),
        ] {
            let mut app = stream_app(pkg.clone());
            app.insert_resource(pace);
            let check = |app: &mut App, x: f32| {
                let chunks = near(app, x);
                for &(d, meshed) in &chunks {
                    assert!(meshed || d > end, "{d} m at {x}: no houses");
                    if !all && d > end + crate::lazy_houses::DROP_M + 1.0 {
                        assert!(!meshed, "{d} m at {x}: kept");
                    }
                }
                chunks.len()
            };
            // (Two tiles to each side of the rider's; the last leg back at
            // the middle has all five.)
            for (x, tiles) in [(450.0, 4), (800.0, N), (620.0, 4), (990.0, N)] {
                ride_to(&mut app, x);
                app.update();
                until(&mut app, "the tiles", |app| check(app, x) >= tiles);
                for _ in 0..12 {
                    app.update();
                    check(&mut app, x);
                }
            }
            let meshed = near(&mut app, 990.0).iter().filter(|c| c.1).count();
            assert!(meshed >= 2 && (meshed == N) == all, "{meshed}");
            // Built again (another season), a tile never stands without its
            // houses: none of its chunks waits.
            let waits = |app: &mut App| {
                let w = app.world_mut();
                let mut q = w.query::<&crate::lazy_houses::LazyHouses>();
                q.iter(w).any(|l| l.wait > 0)
            };
            let old = {
                let mut s = app.world_mut().resource_mut::<TileStreamer>();
                s.stale = s.loaded.keys().copied().collect();
                s.loaded.clone()
            };
            until(&mut app, "the tiles again", |app| {
                assert!(!waits(app));
                check(app, 990.0);
                let s = app.world().resource::<TileStreamer>();
                s.loaded.iter().all(|(id, e)| old.get(id) != Some(e))
            });
        }
    }

    /// The late helpers on their own: an insert into a despawned entity, a
    /// spawn and a resource for an older scene are dropped; in the same
    /// scene they are applied.
    #[test]
    fn late_results_of_an_old_scene_are_dropped() {
        use crate::late::{LateCommands, SceneGeneration, despawn_if_stale, queue_if_current};
        #[derive(Component)]
        struct Built;
        #[derive(Resource)]
        struct Applied;
        fn build(mut commands: Commands, scene: Res<SceneGeneration>, target: Res<Target>) {
            let e = target.0;
            commands.entity(e).late_insert("test", Built);
            commands.entity(e).late("test", |mut ew| {
                ew.insert(Name::new("late"));
            });
            let spawned = commands.spawn(Built).id();
            despawn_if_stale(&mut commands, scene.0, "test", spawned);
            queue_if_current(&mut commands, scene.0, "test", |w| {
                w.insert_resource(Applied)
            });
        }
        #[derive(Resource)]
        struct Target(Entity);
        let mut world = World::new();
        world.init_resource::<SceneGeneration>();
        let e = world.spawn_empty().id();
        world.insert_resource(Target(e));
        let mut sys = IntoSystem::into_system(build);
        sys.initialize(&mut world);
        // A switch between the system and its commands.
        sys.run_without_applying_deferred((), &mut world).unwrap();
        world.despawn(e);
        world.resource_mut::<SceneGeneration>().0 += 1;
        sys.apply_deferred(&mut world);
        let mut built = world.query_filtered::<(), With<Built>>();
        assert_eq!(built.iter(&world).count(), 0);
        assert!(!world.contains_resource::<Applied>());
        // No switch: applied.
        let e = world.spawn_empty().id();
        world.insert_resource(Target(e));
        sys.run((), &mut world).unwrap();
        assert!(world.get::<Built>(e).is_some());
        assert!(world.get::<Name>(e).is_some());
        assert_eq!(built.iter(&world).count(), 2);
        assert!(world.contains_resource::<Applied>());
    }

    /// Tile meshing time on a real package (not run by default):
    /// `OCW_PACKAGE=data/pilot/liechtenstein-landuse.ocwpkg cargo test
    /// --release -p ocw-render tile_build_time -- --ignored --nocapture`
    #[test]
    #[ignore = "needs a world package"]
    fn tile_build_time() {
        let path = std::env::var("OCW_PACKAGE").expect("OCW_PACKAGE");
        let p = WorldPackage::from_bytes(&std::fs::read(path).unwrap()).unwrap();
        let mut keys: Vec<(usize, TileKey)> = p
            .tiles
            .keys()
            .map(|k| {
                let n = p
                    .buildings
                    .as_ref()
                    .and_then(|b| b.get(k))
                    .map_or(0, Vec::len);
                (n, *k)
            })
            .collect();
        keys.sort();
        let (mut worst, mut total, mut trees, mut verts) = (0.0f64, 0.0, 0, 0);
        for &(_, key) in keys.iter().rev().take(25) {
            let t = std::time::Instant::now();
            let m = build_tile_meshes(&p, key).unwrap();
            let s = t.elapsed().as_secs_f64();
            worst = worst.max(s);
            total += s;
            trees += m.plants.trees();
            verts += m
                .plants
                .chunks
                .iter()
                .map(|c| c.near.build().positions.len() + c.far.vertices())
                .sum::<usize>()
                + m.houses.mid.as_ref().map_or(0, |p| p.mesh.positions.len())
                + m.terrain.positions.len();
        }
        println!(
            "25 busiest tiles: {:.1} ms mean, {:.1} ms worst, {trees} trees, {verts} vertices",
            total / 25.0 * 1e3,
            worst * 1e3
        );
    }

    /// A phone's thinned trees (v5.42): every second about, always the
    /// same ones; 0 and 1 keep all.
    #[test]
    fn thinning_keeps_every_nth_tree_always_the_same() {
        let pts: Vec<Vec3> = (0..2000)
            .map(|i| {
                Vec3::new(
                    (i % 50) as f32 * 3.7 + 0.25,
                    0.0,
                    (i / 50) as f32 * 4.1 - 7.0,
                )
            })
            .collect();
        assert!(pts.iter().all(|&p| tree_kept(p, 0) && tree_kept(p, 1)));
        let half = pts.iter().filter(|&&p| tree_kept(p, 2)).count();
        assert!((800..1200).contains(&half), "{half} of 2000");
        let third = pts.iter().filter(|&&p| tree_kept(p, 3)).count();
        assert!((520..820).contains(&third), "{third} of 2000");
        assert!(pts.iter().all(|&p| tree_kept(p, 2) == tree_kept(p, 2)));
        assert_eq!(TileLook::default().plant_thinning, 0, "desktops: all trees");
    }

    /// Spec §14 Phase 8 T8 (the memory regression of v3.49): a tile
    /// waiting for its upload is not built again in every frame (the queue
    /// grew by all its tiles each frame, in the browser to gigabytes), at
    /// most [`MAX_PENDING_TILES`] are pending beyond the urgent ring, and
    /// stale tiles are rebuilt nearest first, the ones no longer wanted
    /// last.
    #[test]
    fn tile_builds_are_bounded_and_never_repeated() {
        let id = |x: i32, z: i32| (0usize, TileKey { x, z });
        let mut wanted: Vec<(i32, TileId)> = (-2i32..=2)
            .flat_map(|z| (-2i32..=2).map(move |x| (x.abs().max(z.abs()), id(x, z))))
            .collect();
        wanted.sort_by_key(|&(r, t)| (r, t));
        let none = HashSet::new();
        // The start: the urgent ring at once, nothing more while it is
        // pending.
        let pace = TileBuildPace::default();
        let first = tiles_to_build(&wanted, |_| false, &none, &none, pace);
        assert_eq!(first.len(), 9, "{first:?}");
        assert!(
            first
                .iter()
                .take(9)
                .all(|t| t.1.x.abs() <= 1 && t.1.z.abs() <= 1)
        );
        // The urgent ones were uploaded, three ring-2 tiles wait in the
        // queue: none of them is built again, nothing more is started.
        let loaded: HashSet<TileId> = first.iter().take(9).copied().collect();
        let queued: HashSet<TileId> = wanted
            .iter()
            .filter(|(r, _)| *r == 2)
            .take(MAX_PENDING_TILES)
            .map(|&(_, t)| t)
            .collect();
        let next = tiles_to_build(&wanted, |t| loaded.contains(&t), &none, &queued, pace);
        assert!(next.is_empty(), "{next:?}");
        // One uploaded: one more starts, never one of the queued.
        let mut queued = queued;
        let up = *queued.iter().next().unwrap();
        queued.remove(&up);
        let mut loaded = loaded;
        loaded.insert(up);
        let next = tiles_to_build(&wanted, |t| loaded.contains(&t), &none, &queued, pace);
        assert_eq!(next.len(), 1);
        assert!(!queued.contains(&next[0]) && !loaded.contains(&next[0]));
        // Stale (a new season): rebuilt nearest first, a few at a time, the
        // one no longer wanted last.
        let all: HashSet<TileId> = wanted.iter().map(|&(_, t)| t).collect();
        let mut stale = all.clone();
        stale.insert(id(3, 0));
        let next = tiles_to_build(
            &wanted,
            |t| all.contains(&t) || t == id(3, 0),
            &stale,
            &none,
            pace,
        );
        assert_eq!(next.len(), 9, "the urgent ring: {next:?}");
        assert_eq!(next[0], id(0, 0));
        assert!(!next.contains(&id(3, 0)));
        let fresh: HashSet<TileId> = all.clone();
        let only_far: HashSet<TileId> = [id(3, 0)].into();
        let next = tiles_to_build(
            &wanted,
            |t| fresh.contains(&t) || t == id(3, 0),
            &only_far,
            &none,
            pace,
        );
        assert_eq!(next, vec![id(3, 0)]);
        // A phone (the iPhone's memory, v5.42): the rider's tile at once,
        // then one at a time – never 9 tiles' meshes on the heap together.
        let phone = TileBuildPace::PHONE;
        let first = tiles_to_build(&wanted, |_| false, &none, &none, phone);
        assert_eq!(first, vec![id(0, 0)], "{first:?}");
        let pending: HashSet<TileId> = first.iter().copied().collect();
        let next = tiles_to_build(&wanted, |_| false, &none, &pending, phone);
        assert!(next.is_empty(), "one pending at a time: {next:?}");
        let loaded: HashSet<TileId> = first.iter().copied().collect();
        let next = tiles_to_build(&wanted, |t| loaded.contains(&t), &none, &none, phone);
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].1.x.abs().max(next[0].1.z.abs()), 1, "nearest first");
    }

    /// The plants' geometry per tile on a real package (not run by
    /// default; spec §14 Phase 8 T8, the memory budget): what a resident
    /// tile keeps (far meshes, near recipes), what all its near meshes
    /// would take if built at once (as before v3.54) and the largest near
    /// and detail chunk built.
    /// `OCW_PACKAGE=data/pilot/liechtenstein.ocwpkg cargo test --release
    /// -p ocw-render plant_geometry_report -- --ignored --nocapture`
    #[test]
    #[ignore = "needs a world package"]
    fn plant_geometry_report() {
        // The vertices of each species' near and far model.
        for sp in ocw_world::flora::Species::ALL {
            let at = crate::flora::PlantAt {
                base: Vec3::ZERO,
                scale: 1.0,
                turn: 0.3,
                shade: 0.5,
                hue: 0.5,
                pick: 0.5,
            };
            let look = crate::flora::PlantLook::SUMMER;
            let count = |d| {
                let mut m = MeshArrays::default();
                crate::flora::plant(&mut m, sp, &at, &look, d);
                m.positions.len()
            };
            println!(
                "{sp:?}: near {} far {} vertices",
                count(crate::flora::Detail::Near),
                count(crate::flora::Detail::Far)
            );
        }
        let path = std::env::var("OCW_PACKAGE").expect("OCW_PACKAGE");
        let p = WorldPackage::from_bytes(&std::fs::read(path).unwrap()).unwrap();
        let mut rows = Vec::new();
        let t = std::time::Instant::now();
        let limit: usize = std::env::var("OCW_TILES")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(usize::MAX);
        let mb = |b: usize| b as f64 / 1e6;
        for &key in p.tiles.keys().take(limit) {
            let Some(m) = build_tile_meshes(&p, key) else {
                continue;
            };
            let pl = &m.plants;
            let kept = crate::vegetation::plant_bytes(pl);
            let built = |cs: &[crate::vegetation::TreeChunk]| -> (usize, usize, usize) {
                cs.iter()
                    .map(|c| {
                        let a = c.near.build();
                        (a.positions.len(), a.bytes())
                    })
                    .fold((0, 0, 0), |s, x| (s.0 + x.0, s.1 + x.1, s.2.max(x.1)))
            };
            let (nv, nb, nmax) = built(&pl.chunks);
            let (dv, db, dmax) = built(&pl.details);
            let fv: usize = pl.chunks.iter().map(|c| c.far.vertices()).sum();
            rows.push((kept, key, [nv, fv, dv], nb + db, [nmax, dmax], pl.trees()));
        }
        rows.sort_by_key(|r| std::cmp::Reverse(r.0));
        let total: usize = rows.iter().map(|r| r.0).sum();
        let all_built: usize = rows.iter().map(|r| r.0 + r.3).sum();
        println!(
            "{} tiles in {:.1} s: kept {:.1} MB in all ({:.2} MB mean, {:.1} MB worst); with every near mesh built {:.1} MB ({:.2} MB mean); largest chunk built: near {:.1} MB, detail {:.1} MB",
            rows.len(),
            t.elapsed().as_secs_f64(),
            mb(total),
            mb(total) / rows.len().max(1) as f64,
            mb(rows.first().map_or(0, |r| r.0)),
            mb(all_built),
            mb(all_built) / rows.len().max(1) as f64,
            mb(rows.iter().map(|r| r.4[0]).max().unwrap_or(0)),
            mb(rows.iter().map(|r| r.4[1]).max().unwrap_or(0)),
        );
        let mut by_built: Vec<_> = rows.iter().collect();
        by_built.sort_by_key(|r| std::cmp::Reverse(r.0 + r.3));
        for r in rows.iter().take(8).chain(by_built.into_iter().take(8)) {
            println!(
                "tile {:>4},{:>4}: kept {:6.1} MB, all built {:6.1} MB; verts near {:>8} far {:>8} detail {:>8}; largest chunk near {:5.1} MB detail {:5.1} MB; trees {:>6}",
                r.1.x,
                r.1.z,
                mb(r.0),
                mb(r.0 + r.3),
                r.2[0],
                r.2[1],
                r.2[2],
                mb(r.4[0]),
                mb(r.4[1]),
                r.5,
            );
        }
    }

    /// Spec §14 Phase 8 T3: the measured roof colour reaches the building
    /// mesh, the seasonal satellite map the far colour map (by the date),
    /// and a package without a look is drawn as before.
    #[test]
    fn the_measured_look_colours_roofs_and_the_far_ground() {
        use ocw_world::look::{
            RegionLook, RoofColour, RoofOrigin, Season, SeasonInfo, SeasonalTints, encode_tint,
        };
        let key = TileKey { x: 0, z: 0 };
        let plain = landuse_package();
        let mut p = landuse_package();
        let info = |season, centre_doy| SeasonInfo {
            season,
            centre_doy,
            first_doy: 1,
            last_doy: 2,
            scenes: 3,
        };
        p.look = RegionLook {
            roofs: Some(BTreeMap::from([(
                key,
                vec![Some(RoofColour {
                    rgb: [51, 102, 153],
                    origin: RoofOrigin::Orthophoto,
                })],
            )])),
            seasons: Some(SeasonalTints {
                cells: 2,
                source: 0,
                seasons: vec![info(Season::Summer, 200), info(Season::Winter, 15)],
                class_means: vec![vec![], vec![]],
                tiles: BTreeMap::from([(
                    key,
                    vec![
                        encode_tint(&[[40, 120, 40]; 4], 2),
                        encode_tint(&[[240, 240, 245]; 4], 2),
                    ],
                )]),
            }),
            ..Default::default()
        };
        // Roofs: the sampled colour on the roof faces.
        let m = build_tile_meshes(&p, key).unwrap();
        let roof = lin(0.2, 0.4, 0.6);
        let close = |a: &[f32; 4]| (0..3).all(|k| (a[k] - roof[k]).abs() < 1e-3);
        let colours = |m: &TileMeshes| m.houses.mid.as_ref().unwrap().mesh.colors.clone();
        assert!(colours(&m).iter().any(close));
        let before = build_tile_meshes(&plain, key).unwrap();
        assert!(!colours(&before).iter().any(close));
        // Without a date the far map is as before; in winter it turns white,
        // in summer green.
        let map_at = |day: Option<f64>| {
            let look = TileLook::default().with_region(&p.look, None, day);
            let m = build_tile_meshes_look(&p, key, None, &look).unwrap();
            let map = m.colour_map.unwrap();
            // A meadow texel (east, away from the pond).
            let i = (2 * 20 + 18) * 4;
            [map.data[i], map.data[i + 1], map.data[i + 2]]
        };
        let none = map_at(None);
        let old = before.colour_map.unwrap();
        let i = (2 * 20 + 18) * 4;
        assert_eq!(none, [old.data[i], old.data[i + 1], old.data[i + 2]]);
        let winter = map_at(Some(15.0));
        let summer = map_at(Some(200.0));
        assert!(winter[2] > 160 && winter[0] > 160, "{winter:?}");
        assert!(summer[1] > summer[0] && summer[0] < 120, "{summer:?}");
        // Blended half-way in between (autumn has no composite here).
        let between = map_at(Some(290.0));
        assert!(
            between[0] > summer[0] && between[0] < winter[0],
            "{between:?}"
        );
    }

    /// The tiles built on the loading thread (`tiles_ahead`) are the ones
    /// the ride's first frame would have built: it takes them and builds
    /// none. Those of another world are left alone; a tile that is not in
    /// the package is no tile, ahead as in the ride.
    #[test]
    fn tiles_built_ahead_are_the_first_frames_tiles() {
        use crate::tiles_ahead::{Looks, build, give};
        let mut holed = bumpy_row(0..3);
        let last = *holed.tiles.keys().next_back().unwrap();
        holed.tiles.remove(&last);
        for (what, pkg) in [("whole", bumpy_row(0..3)), ("a tile missing", holed)] {
            let first_frame = |same: Option<bool>, thinned: bool| {
                let mut app = stream_app(pkg.clone());
                app.init_resource::<crate::season::SeasonCache>();
                app.finish();
                let w = app.world_mut();
                w.run_schedule(Startup);
                let mut ahead = 0;
                if let Some(same) = same {
                    let looks = Looks::of(w).expect("a renderer");
                    let world = if same {
                        w.resource::<PackageWorld>().clone()
                    } else {
                        PackageWorld::single(Arc::new(pkg.clone()))
                    };
                    let sky = ocw_sky::Sky::at(0, &ocw_sky::Zone::utc(), (47.0, 9.0), 0.0);
                    let t = build(&looks, &world, [100.0, 5.0, 50.0], sky);
                    ahead = t.len();
                    if thinned {
                        w.insert_resource(PlantThinning(2));
                    }
                    give(w, t);
                    let given = w.resource::<TileStreamer>().built_ahead();
                    let taken = same && !thinned;
                    assert_eq!(given, if taken { ahead } else { 0 }, "{what}");
                }
                let mut r = Racer::new(w);
                r.frame(w);
                (ahead, tiles(&mut app))
            };
            let (_, without) = first_frame(None, false);
            assert!(without.1 > 0, "{what}");
            let (ahead, with) = first_frame(Some(true), false);
            assert!(ahead > 0, "{what}: nothing built ahead");
            assert_eq!(with, without, "{what}");
            let other = first_frame(Some(false), false).1;
            assert_eq!(other, without, "{what}: another world");
            // (The settings changed meanwhile: built anew.)
            first_frame(Some(true), true);
        }
    }
}
