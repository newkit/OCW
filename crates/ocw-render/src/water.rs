//! Water surfaces (spec 4.6 *Water surfaces*, v6.58): the material of
//! lakes, rivers and the sea, and the ribbons of the rivers and streams
//! along their course (package section `WATR`).
//!
//! - **The material** (`water.wesl`): the standard PBR light on a rippled
//!   normal (directional waves moving with the wind, a noise layer; short
//!   waves fade out with the distance so nothing shimmers), the water's
//!   own colour by depth and kind (shallow water shows its bed, deep water
//!   dark blue-green; rivers greener, the sea bluer), the sky reflected by
//!   the Fresnel law (the fog's horizon colour turning bluer towards the
//!   zenith), a broken band of foam on the shallowest water and the
//!   surface fading out at the shore, so land and water meet softly.
//!   No textures: the same in WebGPU, WebGL 2 and the Quest.
//! - **Vertex data:** `uv = (depth m, kind)` ([`KIND_POND`], [`KIND_LAKE`],
//!   [`KIND_RIVER`], [`KIND_STREAM`], [`KIND_DRAPED`], [`KIND_SEA`]).
//!   This covers the grid water of the land use (lakes, riverbank
//!   areas, the sea: `package::water_arrays`) and the ribbons
//!   ([`ribbon_arrays`]). A tile with a current also has `uv_b` for
//!   downstream velocity in local m/s. All other water on
//!   the tile gets the zero vector.
//! - **Ribbons:** each river or stream of the tile as a strip of its width
//!   along its points: across it three vertices (bank, middle, bank), the
//!   depth 0 on the banks; a wide river lies flat at its level (its channel
//!   is carved below it by the world builder), a stream on the drawn ground
//!   ([`RIBBON_LIFT_M`] above it, its stored level lies below the ground).
//!   A stream is cut along the faces of the ground and lies on them
//!   (`drape`), so that no slope comes up through it.
//!   Where a river is also mapped as an area, the area is its water: spans
//!   whose centre lies on it are left out ([`AreaWater`]), or two surfaces
//!   would show through each other.

use bevy::asset::{AssetPath, embedded_asset, embedded_path};
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{
    ExtendedMaterial, MaterialExtension, MaterialExtensionKey, MaterialExtensionPipeline,
};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, RenderPipelineDescriptor, SpecializedMeshPipelineError,
};
use bevy::shader::ShaderRef;
use ocw_world::package::{TileKey, WorldPackage};

use crate::package::{Keep, MeshArrays};
use crate::world_globals::{WithGlobals, WorldGlobals};

mod crossings;
pub(crate) mod detail;
mod drape;
pub(crate) mod edges;
pub use crossings::under_roads;
pub(crate) use crossings::{fade_ends, fit_crossings};

/// The water's material: standard PBR with the water shader.
pub type WaterMaterial = ExtendedMaterial<StandardMaterial, WithGlobals<WaterExtension>>;

/// Kinds of water (`uv.y`).
pub const KIND_POND: f32 = -1.0;
pub const KIND_LAKE: f32 = 0.0;
pub const KIND_RIVER: f32 = 1.0;
/// A stream with a fitted bed. Both kinds of stream use the same
/// shallow-water material, inside the shader's river band (0.5 to 1.5).
pub const KIND_STREAM: f32 = 1.25;
/// A narrow stream following the ground. The last fitted row meets
/// this value exactly, including where the velocity is zero.
pub const KIND_DRAPED: f32 = 1.375;
pub const KIND_SEA: f32 = 2.0;

/// A ribbon lies this far above the drawn ground where the ground is above
/// its level (streams, the banks of a river).
pub const RIBBON_LIFT_M: f32 = 0.08;
/// The depth of a stream's water in the middle of its ribbon (m; the
/// colour and the softness of its banks).
pub const STREAM_DEPTH_M: f32 = 0.35;
/// The shader fades out completely at this depth.
const BANK_DEPTH_M: f32 = -0.02;

fn stream_depth(across: f32) -> f32 {
    BANK_DEPTH_M + (STREAM_DEPTH_M - BANK_DEPTH_M) * across
}

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct WaterExtension {
    /// The mountains' shadow (`terrain_shadow`, bindings 121 – 122; its
    /// transform is in [`crate::world_globals`]).
    #[texture(121)]
    #[sampler(122)]
    pub terrain_shadow_map: Option<Handle<Image>>,
}

impl MaterialExtension for WaterExtension {
    fn specialize(
        _: &MaterialExtensionPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _: &MeshVertexBufferLayoutRef,
        _: MaterialExtensionKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        // Only water's UV1 represents a vector in the tile frame.
        descriptor.vertex.shader_defs.push("OCW_WATER".into());
        Ok(())
    }

    /// The Earth's curvature (spec 4.7.4 Q12).
    fn vertex_shader() -> ShaderRef {
        crate::lod_blend::curved_vertex(crate::switches::plain_other())
    }

    fn fragment_shader() -> ShaderRef {
        // The bisect switch (10G): Bevy's standard shader.
        crate::switches::shader_or_default(
            crate::switches::plain_other(),
            ShaderRef::Path(
                AssetPath::from_path_buf(embedded_path!("water.wesl")).with_source("embedded"),
            ),
        )
    }
}

/// The water material (blended: its shallow edge fades out).
pub fn water_material() -> WaterMaterial {
    ExtendedMaterial {
        base: StandardMaterial {
            base_color: Color::WHITE,
            perceptual_roughness: 0.06,
            reflectance: 0.35,
            alpha_mode: AlphaMode::Blend,
            ..default()
        },
        extension: Default::default(),
    }
}

/// The wind of the weather as the water's parameters: speed (m/s) and the
/// direction it blows to in the world's x / z (the meteorological
/// direction it comes from: degrees clockwise from north, −z).
pub fn wind_params(wind_mps: f32, wind_from_deg: f32) -> Vec4 {
    let to = (wind_from_deg + 180.0).to_radians();
    // North is −z, east +x: a heading θ points along (sin θ, −cos θ).
    let (x, z) = (to.sin(), -to.cos());
    Vec4::new(1.0, wind_mps.max(0.0), z.atan2(x), 1.0)
}

pub struct WaterPlugin;

impl Plugin for WaterPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "water.wesl");
        app.add_plugins(MaterialPlugin::<WaterMaterial>::default())
            .init_resource::<crate::world_globals::WorldGlobals>()
            .add_systems(Update, follow_wind);
    }
}

/// The ripples follow the weather's wind (in steps of a tenth of a m/s and
/// about a degree).
pub(crate) fn follow_wind(view: Option<Res<crate::RideView>>, mut globals: ResMut<WorldGlobals>) {
    let Some(view) = view else {
        return;
    };
    let Some(w) = view.weather.as_ref() else {
        return;
    };
    // The true bearing in the drawn grid (spec 4.7.5 E3 part 2).
    let want = wind_params(
        w.wind_mps,
        w.state.wind_from_deg + view.grid_north_deg as f32,
    );
    let now = globals.water;
    if (now.y - want.y).abs() > 0.1 || (now.z - want.z).abs() > 0.02 {
        globals.water = want;
    }
}

/// A half-ribbon in upward winding. Use the other diagonal if a bank
/// turns inwards and the usual split would leave a triangle outside.
/// At a clipped corner just one triangle has area.
fn ribbon_quad(m: &mut MeshArrays, [a, b, c, d]: [u32; 4]) {
    let area = |[i, j, k]: [u32; 3]| {
        let [a, b, c] = [i, j, k].map(|i| m.positions[i as usize]);
        (b[2] - a[2]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[2] - a[2])
    };
    let mut faces = [[a, b, d], [b, c, d]];
    if faces.iter().any(|&t| area(t) < 0.0) {
        faces = [[a, b, c], [a, c, d]];
    }
    for face in faces {
        if area(face) > 0.0 {
            m.indices.extend(face);
        }
    }
}

/// The water areas of a tile, to tell where a river already has its water.
struct AreaWater<'a> {
    levels: std::collections::HashMap<u32, f32>,
    heights: &'a [f32],
    samples: usize,
    spacing: f64,
    origin: [f64; 2],
    /// Cells of it that a fitted bed replaces are not drawn.
    detail: Option<&'a ocw_world::water_detail::WaterTile>,
}

/// The area's water is clearly visible from this depth on (m).
const AREA_SHOWS_M: f32 = 0.2;

impl<'a> AreaWater<'a> {
    fn of(
        pkg: &'a WorldPackage,
        key: TileKey,
        detail: Option<&'a ocw_world::water_detail::WaterTile>,
    ) -> Option<Self> {
        let (lu, _) = crate::package::tile_landuse(pkg, key)?;
        let tile = pkg.tiles.get(&key)?;
        (!lu.water.is_empty()).then(|| Self {
            levels: lu.water.iter().copied().collect(),
            heights: &tile.heights,
            samples: pkg.samples as usize,
            spacing: pkg.spacing_m(),
            origin: key.origin(f64::from(pkg.tile_size_m)),
            detail,
        })
    }

    /// Whether the area's water shows at (x, z); `None` outside the tile.
    fn shows(&self, x: f32, z: f32) -> Option<bool> {
        let cells = (self.samples - 1) as f64;
        let u = (f64::from(x) - self.origin[0]) / self.spacing;
        let v = (f64::from(z) - self.origin[1]) / self.spacing;
        if !(0.0..=cells).contains(&u) || !(0.0..=cells).contains(&v) {
            return None;
        }
        let (i, k) = (u.min(cells - 1.0) as usize, v.min(cells - 1.0) as usize);
        let cell = (k * (self.samples - 1) + i) as u32;
        if self
            .detail
            .and_then(|t| t.cells.get(&cell))
            .is_some_and(|c| c.replace_area)
        {
            return Some(false);
        }
        let (fu, fv) = ((u - i as f64) as f32, (v - k as f64) as f32);
        let depth = |i: usize, k: usize| {
            let at = k * self.samples + i;
            Some(self.levels.get(&(at as u32))? - self.heights.get(at)?)
        };
        // A cell is drawn only with a level at all four corners.
        let mean = || {
            let near = depth(i, k)? * (1.0 - fu) + depth(i + 1, k)? * fu;
            let far = depth(i, k + 1)? * (1.0 - fu) + depth(i + 1, k + 1)? * fu;
            Some(near * (1.0 - fv) + far * fv)
        };
        Some(mean().is_some_and(|d: f32| d >= AREA_SHOWS_M))
    }

    /// Whether the centre line from `a` to `b` runs on the area's water
    /// (its part in this tile, for a span over the border).
    fn carries(&self, a: [f32; 4], b: [f32; 4]) -> bool {
        let mut any = false;
        for t in [0.1, 0.3, 0.5, 0.7, 0.9] {
            match self.shows(a[0] + (b[0] - a[0]) * t, a[2] + (b[2] - a[2]) * t) {
                Some(false) => return false,
                Some(true) => any = true,
                None => {}
            }
        }
        any
    }
}

/// The ribbons of the rivers and streams of tile `key` (section `WATR`),
/// on the cells `keep` accepts; `ground` is the drawn ground at (x, z).
pub fn ribbon_arrays(
    pkg: &WorldPackage,
    key: TileKey,
    keep: Keep,
    ground: &dyn Fn(f64, f64) -> Option<f64>,
) -> MeshArrays {
    ribbon_arrays_except(pkg, key, keep, ground, None)
}

/// [`ribbon_arrays`] with the streams on the drawn ground between their
/// points too, as the apps draw them ([`under_roads`] comes next).
pub fn draped_arrays(
    pkg: &WorldPackage,
    key: TileKey,
    keep: Keep,
    ground: &dyn Fn(f64, f64) -> Option<f64>,
    detail: Option<&ocw_world::water_detail::WaterTile>,
) -> MeshArrays {
    draped_with_joins(pkg, key, keep, ground, detail, None).0
}

/// The ends of a fitted reach must match the neighbouring ribbon even
/// after clipping to terrain faces. Keep the cross sections only until
/// both meshes are built. Positions use the same frame as the ribbon.
pub(crate) struct Join {
    row: u32,
    centre: Vec2,
    half: f32,
    velocity: Vec2,
}

#[derive(Default)]
struct Ribbons {
    wide: MeshArrays,
    streams: MeshArrays,
    joins: Vec<Join>,
    // First row of the first and last spans of each stream.
    borders: Vec<u32>,
    // The part normally supplied by a neighbouring tile.
    halves: Vec<edges::HalfSpan>,
}

pub(crate) fn draped_with_joins(
    pkg: &WorldPackage,
    key: TileKey,
    keep: Keep,
    ground: &dyn Fn(f64, f64) -> Option<f64>,
    detail: Option<&ocw_world::water_detail::WaterTile>,
    pending: Option<(&MeshArrays, &mut Vec<edges::Edge>)>,
) -> (MeshArrays, Vec<Join>) {
    let Ribbons {
        mut wide,
        streams,
        joins,
        borders,
        mut halves,
    } = ribbon_parts(pkg, key, keep, ground, detail, true);
    let grid = drape::Grid {
        origin: key.origin(f64::from(pkg.tile_size_m)),
        spacing: pkg.spacing_m(),
        cells: f64::from(pkg.samples - 1),
    };
    // The tile's last row belongs to its neighbour, which a streamed tile
    // does not know: its own ground reaches there as well.
    let end = f64::from(pkg.tile_size_m) - 1e-4;
    let own = |x: f64, z: f64| {
        ground(x, z).or_else(|| {
            let p = [
                x.clamp(grid.origin[0], grid.origin[0] + end),
                z.clamp(grid.origin[1], grid.origin[1] + end),
            ];
            ((p[0] - x).abs() < 0.01 && (p[1] - z).abs() < 0.01)
                .then(|| ground(p[0], p[1]))
                .flatten()
        })
    };
    let mut surface = drape::drape(&streams, grid, &own, &joins, &borders);
    halves.retain(|span| {
        let known = pkg.tiles.contains_key(&span.key);
        if !known && pending.is_some() {
            return true;
        }
        // A caller can supply ground separately from the line data.
        // If both lines are present they already meet at the midpoint.
        // Only a streamed mesh needs a spare half for a later unload.
        if span.repeated(pkg) {
            return pending.is_some();
        }
        let mut half = span.drape(&streams, grid, &own);
        if !known {
            span.keep_own_ground(&mut half, pkg);
        }
        append(&mut surface, half);
        false
    });
    if let Some((roads, pending)) = pending {
        edges::separate(pkg, key, &mut surface, pending);
        for span in halves {
            if let Some(edge) = span.wait(&streams, grid, &own) {
                pending.push(edge);
            }
        }
        for edge in pending {
            edge.prepare(pkg, roads);
        }
    }
    append(&mut wide, surface);
    (wide, joins)
}

pub(crate) fn ribbon_arrays_except(
    pkg: &WorldPackage,
    key: TileKey,
    keep: Keep,
    ground: &dyn Fn(f64, f64) -> Option<f64>,
    detail: Option<&ocw_world::water_detail::WaterTile>,
) -> MeshArrays {
    let Ribbons {
        mut wide, streams, ..
    } = ribbon_parts(pkg, key, keep, ground, detail, false);
    wide.append(streams);
    wide
}

/// WATR is ordered downstream, but the terrain can have been moved
/// since the line was made. Animate only a falling profile. Use the
/// same slope, width and speed limits as the fitted channel.
fn stream_current(points: &[[f32; 4]], row: usize) -> Vec2 {
    let a = points[row.saturating_sub(1)];
    let p = points[row];
    let b = points[(row + 1).min(points.len() - 1)];
    // Both adjoining legs must fall. An average across a dip can
    // otherwise animate against the slope on one of them.
    if (row > 0 && a[1] <= p[1]) || (row + 1 < points.len() && p[1] <= b[1]) {
        return Vec2::ZERO;
    }
    let incoming = Vec2::new(p[0] - a[0], p[2] - a[2]);
    let outgoing = Vec2::new(b[0] - p[0], b[2] - p[2]);
    let dir = incoming + outgoing;
    let len = dir.length();
    if len < 0.01 || incoming.dot(dir) < 0. || outgoing.dot(dir) < 0. {
        return Vec2::ZERO;
    }
    let slope = (a[1] - b[1]) / len;
    let half_width = 0.5 * p[3].max(0.);
    let speed = (0.12 + 3.5 * (slope * half_width).sqrt()).min(1.8);
    dir * (speed / len)
}

/// The wide rivers and the streams; with `levels` the streams at their
/// stored level instead of on the ground.
fn ribbon_parts(
    pkg: &WorldPackage,
    key: TileKey,
    keep: Keep,
    ground: &dyn Fn(f64, f64) -> Option<f64>,
    detail: Option<&ocw_world::water_detail::WaterTile>,
    levels: bool,
) -> Ribbons {
    let mut parts = Ribbons::default();
    let Some(lines) = pkg
        .look
        .water_lines
        .as_ref()
        .and_then(|w| w.tiles.get(&key))
    else {
        return parts;
    };
    let areas = AreaWater::of(pkg, key, detail);
    let mut through = Vec::new();
    let mut mouths = Vec::new();
    for (line, l) in lines.iter().enumerate() {
        let n = l.points.len();
        if n < 2 {
            continue;
        }
        let wide = f64::from(l.width_m) >= 8.0;
        let kind = if !wide && levels && detail::banks_enabled() {
            KIND_DRAPED
        } else {
            KIND_RIVER
        };
        let m = if wide {
            &mut parts.wide
        } else {
            &mut parts.streams
        };
        let base = m.positions.len() as u32;
        let current = kind == KIND_DRAPED && currents_enabled();
        let replaced = |j| detail.is_some_and(|t| t.replaced.contains(&[line as u32, j as u32]));
        let mut rows = ocw_world::water_lines::ribbon_rows(&l.points);
        let mut ends = if !wide && levels {
            let ends = edges::match_ends(&l.points, &mut rows, pkg, key, &replaced, base as usize);
            // An end can meet a late neighbour or touch a road. Keep
            // the terrain cuts there so the two sides agree on heights
            // and a short culvert fade cannot reach up a whole span.
            parts.borders.push(base / 3);
            if rows.len() > 2 {
                parts.borders.push(base / 3 + rows.len() as u32 - 2);
            }
            ends
        } else {
            edges::Ends::default()
        };
        let end = rows.len() - 1;
        for (j, row) in rows.into_iter().enumerate() {
            let velocity = if !current || (j == 0 && ends.quiet_start) {
                Vec2::ZERO
            } else if j == end
                && let Some(v) = ends.last_flow
            {
                v
            } else {
                stream_current(&l.points, j)
            };
            if !wide && levels && j > 0 && j + 1 < n && replaced(j - 1) != replaced(j) {
                let [a, centre, b] = row.map(|[x, _, z]| Vec2::new(x, z));
                parts.joins.push(Join {
                    row: base / 3 + j as u32,
                    centre,
                    half: (b - a).length() * 0.5,
                    velocity,
                });
            }
            for (i, [x, level, z]) in row.into_iter().enumerate() {
                let across = if i == 1 { 1.0 } else { 0.0 };
                let g = (wide || !levels)
                    .then(|| ground(f64::from(x), f64::from(z)))
                    .flatten()
                    .map(|g| g as f32);
                let y = g.map_or(level, |g| level.max(g + RIBBON_LIFT_M));
                let depth = if wide {
                    // The water over the channel; 0 on the banks.
                    g.map_or(1.0, |g| (level - g).max(0.0)) * across + BANK_DEPTH_M * (1.0 - across)
                } else {
                    stream_depth(across)
                };
                m.positions.push([x, y, z]);
                m.normals.push([0.0, 1.0, 0.0]);
                m.colors.push([1.0; 4]);
                m.uvs.push([depth, kind]);
                if current {
                    let speed = if i == 1 { velocity } else { velocity * 0.35 };
                    m.uvs_b.push(speed.to_array());
                }
            }
        }
        for j in 0..end {
            if replaced(j) {
                continue;
            }
            if areas
                .as_ref()
                .is_some_and(|a| a.carries(l.points[j], l.points[j + 1]))
            {
                continue;
            }
            let mid = [
                f64::from(l.points[j][0] + l.points[j + 1][0]) / 2.0,
                f64::from(l.points[j][2] + l.points[j + 1][2]) / 2.0,
            ];
            // The ride splits narrow spans between the two neighbours
            // in match_ends. A plain ribbon still needs one owner.
            if (wide || !levels) && TileKey::containing(mid, f64::from(pkg.tile_size_m)) != key {
                continue;
            }
            if keep.is_some_and(|f| !f(mid)) {
                continue;
            }
            if j == 0
                && let Some(head) = ends.start.take()
            {
                parts.halves.push(head);
            }
            if j + 1 == end
                && let Some(tail) = ends.end.take()
            {
                parts.halves.push(tail);
            }
            let r = base + 3 * j as u32;
            let q = r + 3;
            if kind == KIND_DRAPED && lines.len() > 1 {
                // A cut at the tile edge is a continuation, even on
                // the last segment of the line stored by this tile.
                if j + 1 == end && ends.last_flow.is_none() {
                    mouths.push((base, q));
                } else {
                    through.push((base, r));
                }
            }
            // The bank-to-centre direction comes first so the front
            // faces point up (+y), independent of the flow direction.
            ribbon_quad(m, [r, r + 1, q + 1, q]);
            ribbon_quad(m, [r + 1, r + 2, q + 2, q + 1]);
        }
    }
    edges::blend_mouths(&mut parts.streams, &through, &mut mouths);
    parts
}

/// Compare with no stream motion while retaining the same bed and
/// shoreline. Read once during tile construction, never per frame.
fn currents_enabled() -> bool {
    static ENABLED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        !matches!(std::env::var("OCW_WATER_FLOW").as_deref(), Ok("0" | "off"))
    });
    *ENABLED
}

/// Append two surfaces. The first moving stream adds a flow attribute
/// to the whole mesh, including any lake or old ribbon already present.
pub fn append(a: &mut MeshArrays, mut b: MeshArrays) {
    if !a.uvs_b.is_empty() || !b.uvs_b.is_empty() {
        a.uvs_b.resize(a.positions.len(), [0.; 2]);
        b.uvs_b.resize(b.positions.len(), [0.; 2]);
    }
    a.append(b);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::water_lines::{WaterLine, WaterLines};

    mod streams;

    /// One flat 100 m tile at 400 m with these rivers.
    fn package(lines: Vec<WaterLine>) -> WorldPackage {
        use ocw_world::package::Tile;
        let key = TileKey { x: 0, z: 0 };
        let mut p = WorldPackage {
            name: "t".into(),
            origin: (47.0, 9.0),
            tile_size_m: 100.0,
            samples: 11,
            tiles: [(
                key,
                Tile {
                    key,
                    heights: vec![400.0; 121],
                    roads: Vec::new(),
                },
            )]
            .into(),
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
        };
        p.look.water_lines = Some(WaterLines::from_lines(&lines, 100.0));
        p
    }

    #[test]
    fn only_a_current_needs_a_second_uv_set_and_other_water_gets_zero() {
        let water = |n, flow: Option<[f32; 2]>| {
            let mut m = MeshArrays::default();
            m.positions.resize(n, [0.; 3]);
            if let Some(v) = flow {
                m.uvs_b.resize(n, v);
            }
            m.indices = (0..n as u32).collect();
            m
        };
        let mut tile = water(2, None);
        append(&mut tile, water(1, None));
        assert!(tile.uvs_b.is_empty());
        append(&mut tile, water(2, Some([0.6, -0.5])));
        append(&mut tile, water(1, None));
        append(&mut tile, water(1, Some([-0.25, 0.3])));
        assert_eq!(
            tile.uvs_b,
            [
                [0.; 2],
                [0.; 2],
                [0.; 2],
                [0.6, -0.5],
                [0.6, -0.5],
                [0.; 2],
                [-0.25, 0.3]
            ]
        );
        assert_eq!(tile.positions.len(), tile.uvs_b.len());
        assert_eq!(tile.indices, (0..7).collect::<Vec<_>>());
    }

    #[test]
    fn a_wide_river_lies_flat_at_its_level_and_a_stream_on_the_ground() {
        let river = WaterLine {
            width_m: 12.0,
            points: vec![
                [10.0, 401.0, 50.0, 12.0],
                [50.0, 400.8, 52.0, 12.0],
                [90.0, 400.6, 50.0, 12.0],
            ],
        };
        let stream = WaterLine {
            width_m: 3.0,
            points: vec![[10.0, 395.0, 20.0, 3.0], [90.0, 395.0, 25.0, 3.0]],
        };
        let pkg = package(vec![river, stream]);
        // The ground: 400 m, the river's channel 2 m deeper within 4 m of z 50.
        let ground = |x: f64, z: f64| -> Option<f64> {
            let _ = x;
            Some(if (z - 51.0).abs() < 4.0 { 398.0 } else { 400.0 })
        };
        let m = ribbon_arrays(&pkg, TileKey { x: 0, z: 0 }, None, &ground);
        // 3 + 2 points, three vertices across each; two quads per segment.
        assert_eq!(m.positions.len(), 15);
        assert_eq!(m.indices.len(), (2 + 1) * 12);
        assert_eq!(m.uvs.len(), 15);
        // The river's middle lies at its level over the channel, its depth
        // there 2.x m; its banks on the ground (at the level or above).
        let mid = m.positions[1];
        assert!((mid[1] - 401.0).abs() < 1e-4, "{mid:?}");
        assert!(m.uvs[1][0] > 2.5 && m.uvs[1][1] == KIND_RIVER);
        assert!(m.uvs[0][0] <= 0.0 && m.uvs[2][0] <= 0.0);
        // The stream is draped: 8 cm over the ground, not at its level.
        let s = m.positions[10];
        assert!((s[1] - (400.0 + RIBBON_LIFT_M)).abs() < 1e-4, "{s:?}");
        assert!((m.uvs[10][0] - STREAM_DEPTH_M).abs() < 1e-6);
        // Banks are 12 m (river) and 3 m (stream) apart.
        let w = |a: [f32; 3], b: [f32; 3]| (a[0] - b[0]).hypot(a[2] - b[2]);
        assert!((w(m.positions[0], m.positions[2]) - 12.0).abs() < 0.01);
        assert!((w(m.positions[9], m.positions[11]) - 3.0).abs() < 0.01);
        // Cells the package does not draw here are left out.
        let none = |_: [f64; 2]| false;
        let cut = ribbon_arrays(&pkg, TileKey { x: 0, z: 0 }, Some(&none), &ground);
        assert!(cut.indices.is_empty());
    }

    /// A stream over a tile's border had a darker piece there: its segment
    /// was drawn by both tiles, one over the other (Liechtenstein,
    /// 2026-12-30).
    #[test]
    fn a_stream_is_drawn_once_over_a_tile_border() {
        for width in [3.0, 12.0] {
            for border in [98.0, 101.0, 103.0] {
                // Points every 5 m, one segment across x = 100.
                let points = (0..11).map(|i| [border - 25. + i as f32 * 5., 400.5, 50., width]);
                let pkg = package(vec![WaterLine {
                    width_m: width,
                    points: points.collect(),
                }]);
                let mut drawn: Vec<i32> = Vec::new();
                for x in [0, 1] {
                    let key = TileKey { x, z: 0 };
                    let m = ribbon_arrays(&pkg, key, None, &|_, _| Some(400.));
                    drawn.extend(m.indices.chunks(12).map(|q| {
                        let xs = q.iter().map(|&i| m.positions[i as usize][0]);
                        xs.fold(f32::INFINITY, f32::min).round() as i32
                    }));
                }
                let all: Vec<i32> = (0..10).map(|i| border as i32 - 25 + i * 5).collect();
                assert_eq!(drawn, all, "{width} {border}");
            }
        }
    }

    /// The canal beside the Rhine in Liechtenstein is an area and a line: its
    /// ribbon lay on the area's water, pale and full of dark splinters.
    #[test]
    fn a_river_mapped_as_an_area_too_has_one_surface() {
        use ocw_world::landuse::{LandClass, LandUse, LandUseTile};
        let key = TileKey { x: 0, z: 0 };
        let points = [10.0, 30.0, 50.0, 70.0, 90.0].map(|x| [x, 401.0, 50.0, 12.0]);
        let mut pkg = package(vec![WaterLine {
            width_m: 12.0,
            points: points.into(),
        }]);
        let ground = |_: f64, _: f64| Some(400.0);
        let spans = |pkg: &WorldPackage| ribbon_arrays(pkg, key, None, &ground).indices.len() / 12;
        assert_eq!(spans(&pkg), 4);
        // An area 1 m deep over x 0 – 50: the first two spans are its water.
        let water = |level: f32| -> Vec<(u32, f32)> {
            (3..=7u32)
                .flat_map(|k| (0..=5u32).map(move |i| (k * 11 + i, level)))
                .collect()
        };
        let mut area = |level: f32| {
            pkg.landuse = Some(LandUse {
                cells: 10,
                tiles: [(
                    key,
                    LandUseTile {
                        classes: vec![LandClass::Meadow; 100],
                        water: water(level),
                    },
                )]
                .into(),
            });
            spans(&pkg)
        };
        assert_eq!(area(401.0), 2);
        // An area under the ground shows no water: the ribbon stays.
        assert_eq!(area(399.0), 4);
    }

    fn assert_upward(mesh: &MeshArrays) {
        assert!(!mesh.indices.is_empty());
        for t in mesh.indices.as_chunks::<3>().0 {
            let [a, b, c] = t.map(|i| Vec3::from(mesh.positions[i as usize]));
            assert!((b - a).cross(c - a).y > 0.0, "{t:?} at {a}, {b}, {c}");
        }
    }

    #[test]
    fn both_halves_face_the_sky_in_either_direction_and_across_tiles() {
        // A steep descent, a width change and a border segment.
        let mut points = vec![
            [75., 440., 50., 2.],
            [95., 412., 50., 3.],
            [105., 411., 55., 4.],
            [120., 405., 60., 2.],
        ];
        for _ in 0..2 {
            let pkg = package(vec![WaterLine {
                width_m: 2.,
                points: points.clone(),
            }]);
            for x in 0..=1 {
                let key = TileKey { x, z: 0 };
                let mesh = ribbon_arrays(&pkg, key, None, &|_, _| None);
                assert_upward(&mesh);
                // Each piece may also carry one span owned by the
                // following tile. Clip to this tile's open interval.
                let keep = |p: [f64; 2]| p[0] != 100. && TileKey::containing(p, 100.) == key;
                let cut = ribbon_arrays(&pkg, key, Some(&keep), &|_, _| None);
                assert_eq!(cut.indices.len(), 12);
                assert_upward(&cut);
            }
            points.reverse();
        }
    }

    #[test]
    fn inside_banks_meet_at_a_short_bend_without_folding() {
        // The last 40 cm turn sharply on a 2 m stream. Its inner bank
        // would double back across the preceding section.
        for sign in [-1., 1.] {
            let pkg = package(vec![WaterLine {
                width_m: 2.,
                points: vec![
                    [10., 400., 10., 2.],
                    [15., 400., 10., 2.],
                    [15.25, 400., 10. + sign * 0.33, 2.],
                ],
            }]);
            let m = ribbon_arrays(&pkg, TileKey { x: 0, z: 0 }, None, &|_, _| Some(400.));
            let inner = if sign > 0. { 2 } else { 0 };
            assert_eq!(m.positions[3 + inner], m.positions[6 + inner]);
            assert_eq!(m.indices.len(), 7 * 3);
            assert_upward(&m);
        }
    }

    #[test]
    fn concave_bank_keeps_both_faces_and_repeated_points_add_no_faces() {
        for sign in [-1., 1.] {
            let pkg = package(vec![WaterLine {
                width_m: 2.,
                points: vec![
                    [10., 400., 10., 2.],
                    [10., 400., 10., 2.],
                    [15., 400., 10., 2.],
                    [15., 400., 10., 2.],
                    [15.4, 400., 10. + sign * 1.24, 2.],
                ],
            }]);
            let m = ribbon_arrays(&pkg, TileKey { x: 0, z: 0 }, None, &|_, _| None);
            assert_eq!(m.indices.len(), 8 * 3);
            assert_eq!(m.positions[6..9], m.positions[9..12]);
            assert_ne!(m.positions[6], m.positions[8]);
            assert_upward(&m);
        }
    }

    #[test]
    fn the_ripples_follow_the_wind() {
        // A west wind (from 270°) blows to the east: +x.
        let p = wind_params(6.0, 270.0);
        assert!((p.y - 6.0).abs() < 1e-6);
        assert!(p.z.cos() > 0.99 && p.z.sin().abs() < 0.01, "{p:?}");
        // From the north it blows to the south: +z.
        let s = wind_params(2.0, 0.0);
        assert!(s.z.sin() > 0.99, "{s:?}");
    }
}

crate::terrain_shadowed!(WaterExtension);
