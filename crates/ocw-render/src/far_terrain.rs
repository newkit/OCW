//! Far terrain of world packages (spec §4.5 "Far terrain"): every tile of
//! every resident package as a coarse mesh (100 m grid), drawn where the
//! streamed tiles of [`crate::package`] are not – out to the horizon, so
//! the Teide stands above Las Cañadas from 8 km and above the coast from
//! 40 km. A far tile is hidden while its full tile is loaded (no z-fight,
//! no coarse triangles poking through the near terrain); skirts hide the
//! cracks between the two grids along the border.
//!
//! With the far terrain the view reaches farther: the camera's far plane
//! is [`FAR_VIEW_M`], and the fog thins out with the distance to the end
//! of the package ([`package_fog`]). Packages with sea (islands, spec
//! §4.6) get a sea plane at 0 m out to the horizon, so the open sea
//! without tiles is water, not the sky.

use std::collections::HashMap;

use bevy::light::NotShadowCaster;
use bevy::pbr::{DistanceFog, FogFalloff};
use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task, futures::check_ready};
use ocw_world::WorldSet;
use ocw_world::landuse::LandClass;
use ocw_world::package::{Tile, TileKey, WorldPackage};

use bevy::asset::{AssetPath, embedded_asset, embedded_path};
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::render::render_resource::{AsBindGroup, ShaderType};
use bevy::shader::ShaderRef;

use crate::camera::FollowCamera;
use crate::materials::MaterialLibrary;
use crate::package::{
    Keep, MeshArrays, PackageMaterials, PackageWorld, TileId, TileLook, TileStreamer,
    frame_transform, land_colour, tile_landuse,
};

/// The far terrain's material: its vertex colours with the crowns of the
/// forests and the stones of the alpine ground (`far.wesl`, v6.58).
pub type FarMaterial = ExtendedMaterial<StandardMaterial, FarExtension>;

/// `far.wesl`'s parameters: x crown contrast, y stand contrast, z stone
/// contrast, w the backlit canopy's strength ([`FAR_BACKLIGHT`]); `sun`:
/// xyz the direction to the sun (or the moon, the key light), w the share
/// of it open ground takes ([`FAR_BACKLIGHT_OPEN`]).
#[derive(Clone, Copy, Debug, ShaderType, Reflect, PartialEq)]
pub struct FarLook {
    pub params: Vec4,
    pub sun: Vec4,
    /// The level's blend (spec 4.7.4 Q12, `crate::lod_blend`; a start
    /// below 0: off): xy the geomorph's band, zw the band it fades in over
    /// (the finer level's, where that is drawn over it).
    pub lod: Vec4,
    /// xy: the band it fades out over (its own, where the coarser level
    /// is under it).
    pub lod_out: Vec4,
    /// The loaded level-0 tiles it leaves the ground to, where its finer
    /// level is missing (`crate::lod_blend::GroundMask`): xy the first
    /// tile's corner, z a tile's side (0: off) …
    pub ground: Vec4,
    /// … and a bit per tile.
    pub ground_tiles: UVec4,
}

impl Default for FarLook {
    fn default() -> Self {
        Self {
            params: Vec4::new(0.35, 0.2, 0.3, FAR_BACKLIGHT),
            sun: Vec4::new(0.0, 1.0, 0.0, FAR_BACKLIGHT_OPEN),
            lod: Vec4::splat(-1.0),
            lod_out: Vec4::new(-1.0, -1.0, 0.0, 0.0),
            ground: Vec4::ZERO,
            ground_tiles: UVec4::ZERO,
        }
    }
}

/// How much of a far forest's lit colour is lost looking into a low sun
/// (spec 4.6.3, v6.72): from the sun's side a forest shows the shaded
/// sides of its crowns and the shadows between them – it reads dark, as
/// layers of hills do in the evening – but the far terrain's 100 m grid
/// was lit like a smooth surface, and its sunlit autumn canopy glowed like
/// sand looking into the setting sun (the Hornisgrinde at 18:15).
pub const FAR_BACKLIGHT: f32 = 0.6;
/// The share of [`FAR_BACKLIGHT`] on open ground (meadows, fields,
/// vineyards: shorter plants, their shaded sides too).
pub const FAR_BACKLIGHT_OPEN: f32 = 0.0;

/// The backlit canopy's strength and open-ground share now (`far.backlight`,
/// comparisons).
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct FarBacklight {
    pub strength: f32,
    pub open: f32,
}

impl Default for FarBacklight {
    fn default() -> Self {
        Self {
            strength: FAR_BACKLIGHT,
            open: FAR_BACKLIGHT_OPEN,
        }
    }
}

/// The factor on a far forest's colour (`far.wesl`'s `backlit`, 0 … 1):
/// `trees` its cover (0 … 1), `view` the direction from the eye to it,
/// `sun` the direction to the sun, `strength` [`FAR_BACKLIGHT`]. Full
/// where the sun is low (below 8°, none from 25°) and straight ahead in
/// the view, falling off as the square of the cosine of the angle between
/// them on the ground (none at 90° and behind the eye).
pub fn backlit_canopy(trees: f32, view: Vec3, sun: Vec3, strength: f32) -> f32 {
    let low = 1.0 - smoothstep(0.14, 0.42, sun.y);
    let (v, s) = (Vec2::new(view.x, view.z), Vec2::new(sun.x, sun.z));
    if v.length_squared() < 1e-8 || s.length_squared() < 1e-8 {
        return 1.0;
    }
    let towards = v.normalize().dot(s.normalize()).max(0.0);
    1.0 - trees.clamp(0.0, 1.0) * strength * towards * towards * low
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Hands the key light's direction to the far material (`FarLook::sun`).
fn sync_far_light(
    view: Option<Res<crate::RideView>>,
    backlight: Option<Res<FarBacklight>>,
    mut mats: ResMut<Assets<FarMaterial>>,
) {
    let b = backlight.as_deref().copied().unwrap_or_default();
    let Some(sky) = view.as_deref().and_then(|v| v.sky.as_ref()) else {
        return;
    };
    let s = &sky.sky;
    let grid = crate::sky::grid_rotation(view.as_deref().map_or(0.0, |v| v.grid_north_deg));
    let d = grid
        * if s.sun.elevation_deg > -4.0 || s.moon.elevation_deg <= 0.0 {
            crate::sky::sun_direction(s.sun.azimuth_deg, s.sun.elevation_deg)
        } else {
            crate::sky::sun_direction(s.moon.azimuth_deg, s.moon.elevation_deg)
        };
    let want = d.extend(b.open);
    let stale: Vec<_> = mats
        .iter()
        .filter(|(_, m)| {
            (m.extension.look.sun - want).length() > 1e-3 || m.extension.look.params.w != b.strength
        })
        .map(|(id, _)| id)
        .collect();
    for id in stale {
        if let Some(mut m) = mats.get_mut(id) {
            m.extension.look.sun = want;
            m.extension.look.params.w = b.strength;
        }
    }
}

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct FarExtension {
    #[uniform(100)]
    pub look: FarLook,
    /// The mountains' shadow (`terrain_shadow`, bindings 120 – 122).
    #[uniform(120)]
    pub terrain_shadow: crate::terrain_shadow::TerrainShadowUniform,
    #[texture(121)]
    #[sampler(122)]
    pub terrain_shadow_map: Option<Handle<Image>>,
}

impl MaterialExtension for FarExtension {
    /// The geomorph and the Earth's curvature (spec 4.7.4 Q12).
    fn vertex_shader() -> ShaderRef {
        crate::switches::shader_or_default(
            crate::switches::plain_other(),
            ShaderRef::Path(
                AssetPath::from_path_buf(embedded_path!("far.wesl")).with_source("embedded"),
            ),
        )
    }

    fn fragment_shader() -> ShaderRef {
        // The bisect switch (10G): Bevy's standard shader.
        crate::switches::shader_or_default(
            crate::switches::plain_other(),
            ShaderRef::Path(
                AssetPath::from_path_buf(embedded_path!("far.wesl")).with_source("embedded"),
            ),
        )
    }
}

/// The far terrain's specular reflectance (spec 4.6.3, v6.72): none. With
/// the PBR default (0.5, a smooth dielectric) the Fresnel term mirrored a
/// low sun in every far slope seen at a grazing angle – looking into the
/// evening sun the far hills glowed gold-white whatever their colour (the
/// Hornisgrinde at 18:15; a forest, a meadow and a field at the 100 m
/// grid's scale are rough, their crowns and blades shade each other).
/// Bevy's Fresnel goes to the f90 of the reflectance, 0 here.
pub const FAR_REFLECTANCE: f32 = 0.0;

/// The far material (double-sided: the skirts). No specular reflection
/// ([`FAR_REFLECTANCE`]).
pub fn far_material() -> FarMaterial {
    ExtendedMaterial {
        base: StandardMaterial {
            base_color: Color::WHITE, // vertex colours
            perceptual_roughness: 1.0,
            reflectance: FAR_REFLECTANCE,
            cull_mode: None,
            double_sided: true,
            ..default()
        },
        extension: FarExtension::default(),
    }
}

pub struct FarMaterialPlugin;

impl Plugin for FarMaterialPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "far.wesl");
        app.add_plugins(MaterialPlugin::<FarMaterial>::default())
            .init_resource::<FarBacklight>()
            .add_systems(Update, sync_far_light);
        register_backlight_command(app);
    }
}

/// Grid spacing of the far terrain (m): every 20th sample of the 5 m grid
/// (every 10th of the former 10 m grid; spec 4.3 *Resolution decision*).
pub const FAR_SPACING_M: f64 = 100.0;
/// The skirts along a far tile's border reach this far down (m).
pub const FAR_SKIRT_M: f32 = 40.0;
/// The render distance's *unlimited* (m; spec 4.7.4 Q12: 400 km, the far
/// view's reach).
pub const MAX_VIEW_M: f32 = 400_000.0;
/// The far plane is this many times the render distance (the fog has left
/// about 1 % there).
pub const FAR_PLANE_SHARE: f32 = 1.5;
/// Camera far plane with a world package at the render distance's
/// unlimited (m; Bevy's default is 1 km): 1.5 × 400 km.
pub const FAR_VIEW_M: f32 = FAR_PLANE_SHARE * MAX_VIEW_M;
/// Where the fog of a package world starts (m), as on the test routes.
pub const FOG_START_M: f32 = 250.0;
/// Fog end with nothing missing around (islands: the sea plane closes the
/// horizon) at the render distance's unlimited (m; spec 4.7.4 Q12: the fog
/// follows the render distance; before, 60 km).
pub const FOG_END_M: f32 = MAX_VIEW_M;
/// Fog end at least, however near the package's end (m): the old fog.
pub const FOG_END_MIN_M: f32 = 1_800.0;
/// The sea plane lies this far below the sea level (m): under the tiles'
/// water (0 m), above their carved sea floor (−2 m).
pub const SEA_PLANE_Y: f32 = -0.05;
/// Half-size of the sea plane beyond the package's tiles (m).
const SEA_MARGIN_M: f32 = 100_000.0;

const ROCK: [f32; 3] = [0.5, 0.48, 0.44];
/// The tree crowns seen from afar (sRGB): the mean crown colour of
/// `package::tree_arrays`, shaded (their sides and shadows).
pub const CANOPY: [f32; 3] = [0.11, 0.25, 0.11];

/// How much of the ground the trees of a land class hide from afar
/// (their chance per cell, `package::tree_density`, seen at a slant).
pub fn tree_cover(class: LandClass) -> f32 {
    (crate::package::tree_density(class).0 * 1.1).min(0.95)
}

/// [`tree_cover`] where the package measured the tree cover density
/// (`density` 0 … 100 %, spec §14 Phase 8 T3): the chance of the near
/// trees there (`ocw_world::trees::chance_with_density`), seen the same.
pub fn measured_tree_cover(class: LandClass, density: Option<u8>) -> f32 {
    match density {
        Some(d) => {
            (ocw_world::trees::chance_with_density(class, crate::package::tree_density(class).0, d)
                * 1.1)
                .min(0.95)
        }
        None => tree_cover(class),
    }
}

/// Samples of the package grid per far grid step: the largest divisor of
/// the cells per side not above [`FAR_SPACING_M`] (so the far vertices are
/// package samples and the borders of neighbouring far tiles agree).
pub fn far_stride(pkg: &WorldPackage) -> usize {
    let cells = pkg.samples as usize - 1;
    let want = ((FAR_SPACING_M / pkg.spacing_m()).round() as usize).clamp(1, cells);
    (1..=want)
        .rev()
        .find(|d| cells.is_multiple_of(*d))
        .unwrap_or(1)
}

fn linear(c: [f32; 3]) -> [f32; 4] {
    let l = Color::srgb(c[0], c[1], c[2]).to_linear();
    [l.red, l.green, l.blue, 1.0]
}

/// One of the 4 × 4 points a far vertex's colour is averaged over: its land
/// class, the measured forest there and its satellite colour (sRGB bytes,
/// where the world has the seasonal maps).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FarPoint {
    pub class: LandClass,
    pub forest: Option<ocw_world::forest::ForestCell>,
    pub satellite: Option<[u8; 3]>,
}

/// What a far mesh is drawn from: a package's tile ([`far_tile_arrays`]) or
/// a sub-square of the far view's pyramid (`crate::far_view`, spec 4.7.4
/// S-3b) – the same colours from the same inputs.
pub struct FarGrid<'a> {
    /// Vertices per side.
    pub m: usize,
    /// Their spacing (m).
    pub s: f64,
    /// Height of vertex `(i, k)` (`i` along +x, `k` along +z; NaN: none,
    /// its cells are not drawn).
    pub height: &'a dyn Fn(usize, usize) -> f32,
    /// Where vertex `(i, k)` lies (x, z in the mesh's metres).
    pub position: &'a dyn Fn(usize, usize) -> [f64; 2],
    /// Point `(a, b)` of the 4 × 4 around vertex `(i, k)`; `None` without
    /// land use (the plain grass of a tile without it).
    pub point: &'a dyn Fn(usize, usize, usize, usize) -> Option<FarPoint>,
    /// The flora region (the conifers' green, the tree line).
    pub region: ocw_world::flora::FloraRegion,
    /// How deep the skirts reach (m).
    pub skirt: f32,
    /// Whether cell `(i, k)` (between vertices `i, i + 1` and `k, k + 1`)
    /// is drawn.
    pub keep: &'a dyn Fn(usize, usize) -> bool,
    /// The offset from vertex `(i, k)` to the next coarser level's surface
    /// (the geomorph, spec 4.7.4 Q12; `None`: none – no coarser level on
    /// this grid). Into the mesh's second texture coordinates.
    pub morph: Option<&'a dyn Fn(usize, usize) -> f32>,
}

/// Far mesh of a tile, in the package's metres: the heights of every
/// [`far_stride`]-th sample, vertex colours from the land use averaged
/// over the far cell around each vertex (the classes' colours of `look`,
/// turning to rock on steep slopes), and skirts [`FAR_SKIRT_M`] deep along
/// the border. Cells whose centre `keep` rejects are left out.
pub fn far_tile_arrays(pkg: &WorldPackage, tile: &Tile, look: &TileLook, keep: Keep) -> MeshArrays {
    let n = pkg.samples as usize;
    let stride = far_stride(pkg);
    let m = (n - 1) / stride + 1;
    let s = pkg.spacing_m() * stride as f64;
    let size = f64::from(pkg.tile_size_m);
    let o = tile.key.origin(size);
    let h =
        |i: usize, k: usize| tile.heights[(k * stride).min(n - 1) * n + (i * stride).min(n - 1)];
    let landuse = tile_landuse(pkg, tile.key);
    let forest = ocw_world::trees::tile_forest(pkg, tile.key);
    // The tile's seasonal satellite map, as on the near tiles' colour maps
    // (spec 14 Phase 8 T3; v6.58: the far ground looks like what is there).
    let satellite = crate::package::SatelliteMap::of_tile(pkg, tile.key, &look.season_weights);
    let point = |i: usize, k: usize, a: usize, b: usize| -> Option<FarPoint> {
        let (lu, cells) = landuse?;
        // The 4 × 4 points over the far cell.
        let (cells, cs) = (cells as usize, size / f64::from(cells));
        let x = (i as f64 + (a as f64 + 0.5) / 4.0 - 0.5) * s;
        let z = (k as f64 + (b as f64 + 0.5) / 4.0 - 0.5) * s;
        let c = ((x / cs).floor().max(0.0) as usize).min(cells - 1);
        let r = ((z / cs).floor().max(0.0) as usize).min(cells - 1);
        let class = lu.classes[r * cells + c];
        // The measured forest (spec §14 Phase 8 T3).
        let measured = forest.and_then(|(f, n)| f.at(tile.key, size, n, o[0] + x, o[1] + z));
        let (u, v) = ((x / size).clamp(0.0, 1.0), (z / size).clamp(0.0, 1.0));
        Some(FarPoint {
            class,
            forest: measured,
            satellite: satellite.as_ref().map(|sat| sat.at(u, v)),
        })
    };
    let position = |i: usize, k: usize| [o[0] + i as f64 * s, o[1] + k as f64 * s];
    let height = |i: usize, k: usize| h(i, k);
    let kept = |i: usize, k: usize| {
        keep.is_none_or(|f| f([o[0] + (i as f64 + 0.5) * s, o[1] + (k as f64 + 0.5) * s]))
    };
    far_grid_arrays(
        &FarGrid {
            m,
            s,
            height: &height,
            position: &position,
            point: &point,
            region: ocw_world::flora::FloraRegion::at(pkg.origin.0, pkg.origin.1),
            skirt: FAR_SKIRT_M,
            keep: &kept,
            // A package's far terrain has no coarser level on its grid (the
            // pyramid replaces a package on it).
            morph: None,
        },
        look,
    )
}

/// The far mesh of a [`FarGrid`]: the far terrain's colours (see
/// [`far_tile_arrays`]) at every vertex with a height, the cells between
/// four of them that `keep` accepts, and skirts along the grid's border.
pub fn far_grid_arrays(g: &FarGrid, look: &TileLook) -> MeshArrays {
    let (m, s) = (g.m, g.s);
    let raw = |i: usize, k: usize| (g.height)(i, k);
    // A missing neighbour's height is the vertex's own (for the slope).
    let h = |i: usize, k: usize, own: f32| {
        let v = raw(i, k);
        if v.is_finite() { v } else { own }
    };
    let palette = look.palette.as_deref();
    let flat = |c: LandClass| {
        crate::region_look::stone_grey(
            c,
            palette
                .and_then(|p| p.get(c as usize).copied())
                .unwrap_or_else(|| land_colour(c)),
        )
    };
    // The conifers' green from afar by region (spec §14 Phase 8 T8): the
    // Canary pines lighter and more yellow than spruce and fir.
    let region = g.region;
    let conifers = crate::flora::far_conifers(region);
    let tree_line = region.tree_line_m();
    let mut out = MeshArrays::default();
    for k in 0..m {
        for i in 0..m {
            let own = raw(i, k);
            let hv = if own.is_finite() { own } else { 0.0 };
            let (il, ir) = (i.saturating_sub(1), (i + 1).min(m - 1));
            let (ku, kd) = (k.saturating_sub(1), (k + 1).min(m - 1));
            let dx = (h(ir, k, hv) - h(il, k, hv)) / ((ir - il) as f64 * s) as f32;
            let dz = (h(i, kd, hv) - h(i, ku, hv)) / ((kd - ku) as f64 * s) as f32;
            let p = (g.position)(i, k);
            out.positions.push([p[0] as f32, hv, p[1] as f32]);
            out.normals
                .push(Vec3::new(-dx, 1.0, -dz).normalize().to_array());
            let slope = (dx * dx + dz * dz).sqrt();
            let rock_t = |class: LandClass| match palette {
                Some(_) => crate::ground::rock_weight_under(
                    slope,
                    crate::ground::class_weights(class)[crate::ground::FOREST_FLOOR],
                ),
                None => ((slope - 0.6) / 0.4).clamp(0.0, 1.0),
            };
            let rock = palette.map_or(ROCK, |_| flat(LandClass::Rock));
            // The season at this vertex's altitude (spec §14 Phase 9, S8):
            // the meadows' and fields' colours, the canopy's (deciduous
            // woods bare or coloured), the climatological snow.
            let alt = f64::from(hv);
            let day = look.season.as_deref();
            let tones = day.map(|d| crate::season::CanopyTones::new(conifers, alt, d));
            let mut trees = 0.0f32;
            let alpine = crate::ground::alpine_share(alt, tree_line);
            let russet = day.map_or(0.0, |d| crate::season::russet_amount(d, alt, tree_line));
            let stone = crate::region_look::alpine_stone(flat);
            let colour = if (g.point)(i, k, 0, 0).is_some() {
                // The mean colour of 4 × 4 points over the far cell.
                let mut sum = [0.0f32; 3];
                for b in 0..4 {
                    for a in 0..4 {
                        let Some(pt) = (g.point)(i, k, a, b) else {
                            continue;
                        };
                        let class = pt.class;
                        // The measured forest (spec §14 Phase 8 T3): the
                        // density thins or fills the crowns, the broadleaf
                        // share colours them.
                        let measured = pt.forest;
                        let canopy = tones.map_or(CANOPY, |t| {
                            t.at(measured
                                .and_then(|m| m.broadleaf)
                                .map(|b| f32::from(b) / 100.0))
                        });
                        let mut col = flat(class);
                        if let Some(d) = day {
                            col = crate::season::ground_colour(class, col, alt, d, tree_line);
                        }
                        if crate::ground::turns_alpine(class) && alpine > 0.0 {
                            let k = alpine * crate::ground::ALPINE_STONE;
                            col = std::array::from_fn(|j| col[j] + (stone[j] - col[j]) * k);
                        }
                        if !matches!(class, LandClass::Water | LandClass::Glacier) {
                            let t = rock_t(class);
                            col = std::array::from_fn(|j| col[j] + (rock[j] - col[j]) * t);
                            // The far tiles have no trees: their crowns
                            // tint the ground (not on rock faces).
                            let w =
                                measured_tree_cover(class, measured.map(|m| m.density)) * (1.0 - t);
                            col = std::array::from_fn(|j| col[j] + (canopy[j] - col[j]) * w);
                            trees += w / 16.0;
                        }
                        if let Some(sat) = pt.satellite.filter(|_| class != LandClass::Water) {
                            let russet = match day {
                                Some(_) if crate::ground::turns_alpine(class) => russet,
                                _ => 0.0,
                            };
                            col = crate::region_look::far_colour_alpine(
                                col,
                                Some(sat),
                                alpine,
                                russet,
                            );
                        }
                        for (acc, c) in sum.iter_mut().zip(col) {
                            *acc += c / 16.0;
                        }
                    }
                }
                sum
            } else {
                let grass = [0.33, 0.52, 0.25];
                let t = rock_t(LandClass::Default);
                std::array::from_fn(|j| grass[j] + (ROCK[j] - grass[j]) * t)
            };
            let colour = crate::season::far_snow(colour, look.snow.at(alt), slope, trees);
            out.colors.push(linear(colour));
            // The far material's crowns and stones (`far.wesl`).
            out.uvs.push([trees, alpine]);
            if let Some(m) = g.morph {
                out.uvs_b.push([m(i, k), 0.0]);
            }
        }
    }
    let v = |i: usize, k: usize| (k * m + i) as u32;
    let kept = |i: usize, k: usize| {
        (g.keep)(i, k)
            && raw(i, k).is_finite()
            && raw(i + 1, k).is_finite()
            && raw(i, k + 1).is_finite()
            && raw(i + 1, k + 1).is_finite()
    };
    for k in 0..m - 1 {
        for i in 0..m - 1 {
            if kept(i, k) {
                let (a, b, c, d) = (v(i, k), v(i + 1, k), v(i, k + 1), v(i + 1, k + 1));
                out.indices.extend([a, c, b, b, c, d]);
            }
        }
    }
    // Skirts: the border vertices again, lower, joined to the border by
    // quads (both faces drawn: the far material is double-sided).
    let border: Vec<((usize, usize), (usize, usize))> = (0..m - 1)
        .flat_map(|j| {
            [
                ((j, 0), (j + 1, 0)),
                ((j, m - 1), (j + 1, m - 1)),
                ((0, j), (0, j + 1)),
                ((m - 1, j), (m - 1, j + 1)),
            ]
        })
        .collect();
    for ((i0, k0), (i1, k1)) in border {
        let cell = (i0.min(i1).min(m - 2), k0.min(k1).min(m - 2));
        if !kept(cell.0, cell.1) {
            continue;
        }
        let base = out.positions.len() as u32;
        for (i, k) in [(i0, k0), (i1, k1)] {
            let top = v(i, k) as usize;
            let mut p = out.positions[top];
            p[1] -= g.skirt;
            out.positions.push(p);
            out.normals.push(out.normals[top]);
            out.colors.push(out.colors[top]);
            out.uvs.push(out.uvs[top]);
            if !out.uvs_b.is_empty() {
                out.uvs_b.push(out.uvs_b[top]);
            }
        }
        let (a, b) = (v(i0, k0), v(i1, k1));
        out.indices.extend([a, base, b, b, base, base + 1]);
    }
    out
}

/// Whether a package has sea (spec §4.6): water vertices at exactly 0 m,
/// the level the builder gives the sea (lakes get their ground's level).
pub fn has_sea(pkg: &WorldPackage) -> bool {
    pkg.landuse.as_ref().is_some_and(|l| {
        l.tiles
            .values()
            .any(|t| t.water.iter().any(|&(_, level)| level == 0.0))
    })
}

/// The box of a package's tiles (min x, min z, max x, max z; its metres).
pub fn tile_bounds(pkg: &WorldPackage) -> Option<[f64; 4]> {
    let size = f64::from(pkg.tile_size_m);
    pkg.tiles.keys().fold(None, |b, k| {
        let o = k.origin(size);
        let t = [o[0], o[1], o[0] + size, o[1] + size];
        Some(union(b, t))
    })
}

/// Distance from `p` to the end of the terrain, the border of `extent`
/// (the box of all tiles, home metres); `None` without an end: a world
/// with sea (the sea plane goes on to the horizon) or without tiles.
pub fn edge_distance(extent: Option<[f64; 4]>, sea: bool, p: [f64; 2]) -> Option<f64> {
    if sea {
        return None;
    }
    let b = extent?;
    Some(
        (p[0] - b[0])
            .min(b[2] - p[0])
            .min(p[1] - b[1])
            .min(b[3] - p[1])
            .max(0.0),
    )
}

/// The union of two boxes.
pub(crate) fn union(a: Option<[f64; 4]>, b: [f64; 4]) -> [f64; 4] {
    a.map_or(b, |a| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    })
}

/// Fog of a package world: from [`FOG_START_M`] to the end of the
/// terrain around (`edge`, see [`edge_distance`]; at least
/// [`FOG_END_MIN_M`]), at most [`FOG_END_M`] – without an end (islands)
/// [`FOG_END_M`].
pub fn package_fog(edge: Option<f64>) -> FogFalloff {
    package_fog_to(edge, FOG_END_M)
}

/// [`package_fog`] with the render distance `view_m` as its farthest end
/// (spec 4.7.4 Q12: the fog follows the render distance).
pub fn package_fog_to(edge: Option<f64>, view_m: f32) -> FogFalloff {
    let most = view_m.max(FOG_END_MIN_M);
    let end = edge.map_or(most, |e| (e as f32).clamp(FOG_END_MIN_M, most));
    FogFalloff::Linear {
        start: FOG_START_M,
        end,
    }
}

/// The weather's fog over the distance fog `falloff` (spec §14 Phase 9,
/// S4): the weather's visibility `vis` when it is shorter than the distance
/// fog's reach, else the distance fog. Since 4.7.4 Q13 (b) a clear day's air
/// reaches 40 – 400 km (*clear* 150 km, *very clear* 300 km), so with a long
/// render distance the weather decides how far one sees, with a short one the
/// render distance. `clear_air_off` (`far.weather-fog clear`, scenes and
/// comparisons) leaves the clear air out – only a real haze, mist, rain or
/// snow fogs the view.
pub fn weather_falloff(falloff: FogFalloff, vis: Option<f32>, clear_air_off: bool) -> FogFalloff {
    match vis.filter(|v| !(clear_air_off && ocw_weather::state::is_clear_air(*v))) {
        Some(vis) if vis < 0.9 * fog_reach(&falloff) => FogFalloff::from_visibility(vis),
        _ => falloff,
    }
}

/// The atmospheric fog (spec 4.6.4) with `visibility_m` (5 % contrast
/// there for a rate of 1): Bevy's `from_visibility_colors`, its two colours
/// chosen so each channel hazes at the rate of `haze`.
pub fn atmospheric_falloff(visibility_m: f32, haze: &ocw_sky::haze::Haze) -> FogFalloff {
    // Bevy takes a colour's channel to the power of e as its rate (the
    // extinction colour counted down from 1): the rates as shares of the
    // largest, which the visibility is shortened by.
    let most = haze
        .extinction
        .iter()
        .chain(&haze.inscattering)
        .fold(1e-3_f32, |a, b| a.max(*b));
    let channel = |rate: f32| {
        (rate / most)
            .clamp(0.0, 1.0)
            .powf(std::f32::consts::E.recip())
    };
    let e = haze.extinction.map(|r| 1.0 - channel(r));
    let i = haze.inscattering.map(channel);
    FogFalloff::from_visibility_colors(
        visibility_m / most,
        Color::linear_rgb(e[0], e[1], e[2]),
        Color::linear_rgb(i[0], i[1], i[2]),
    )
}

/// The fog of [`ocw_sky::haze::air_falloff`] as Bevy's, with how far one
/// sees through it (m): the haze, or in very clear weather only the fade
/// before the end of the terrain.
pub fn air_fog_falloff(
    haze: &ocw_sky::haze::Haze,
    weather_vis_m: Option<f32>,
    reach_m: f32,
    under_atmosphere: bool,
) -> (f32, FogFalloff) {
    use ocw_sky::haze::AirFalloff;
    match ocw_sky::haze::air_falloff(haze, weather_vis_m, reach_m, under_atmosphere) {
        AirFalloff::Haze { visibility_m, haze } => {
            (visibility_m, atmospheric_falloff(visibility_m, &haze))
        }
        AirFalloff::Fade { start_m, end_m } => (
            end_m,
            FogFalloff::Linear {
                start: start_m,
                end: end_m,
            },
        ),
    }
}

/// The far tiles of the world set, built off the main thread.
#[derive(Resource, Default)]
pub(crate) struct FarTerrain {
    /// Tile entities by tile, and their parents (one per package).
    tiles: HashMap<TileId, Entity>,
    parents: Vec<Entity>,
    /// What they were built for: world set generation, streamed tiles
    /// ([`WorldSet::tiles_version`](ocw_world::WorldSet::tiles_version)), material library,
    /// season bucket of the world date (the region look, spec §14 Phase 8
    /// T3).
    built: Option<FarKey>,
    task: Option<(FarKey, Task<Vec<FarPackage>>)>,
    /// The box of all tiles of the built set (home metres) and whether a
    /// package of it has sea ([`edge_distance`]).
    extent: Option<[f64; 4]>,
    sea: bool,
}

impl FarTerrain {
    /// Whether a build is done but not yet spawned (tests).
    #[cfg(test)]
    pub(crate) fn built_unspawned(&self) -> bool {
        self.task.as_ref().is_some_and(|t| t.1.is_finished())
    }

    /// The far tiles spawned (tests).
    #[cfg(test)]
    pub(crate) fn tile_count(&self) -> usize {
        self.tiles.len()
    }

    /// Despawns everything (a ride switch).
    /// The box of its tiles (home metres) and whether it has a sea plane.
    pub(crate) fn extent(&self) -> (Option<[f64; 4]>, bool) {
        (self.extent, self.sea)
    }

    pub(crate) fn clear(&mut self, world: &mut World) {
        for e in std::mem::take(&mut self.parents) {
            if let Ok(e) = world.get_entity_mut(e) {
                e.despawn();
            }
        }
        *self = Self::default();
    }
}

/// What the far terrain is built for (see [`FarTerrain::built`]).
/// The last field: the members the far view's pyramid draws instead
/// (spec 4.7.4 S-3b, a bit per member).
type FarKey = (u64, u64, bool, Option<u32>, u64);

/// The far meshes of one package.
struct FarPackage {
    member: usize,
    tiles: Vec<(TileKey, MeshArrays)>,
    /// The box of its tiles (its metres).
    bounds: Option<[f64; 4]>,
    /// The sea plane's box (its metres), if the package has sea.
    sea: Option<[f64; 4]>,
}

fn build_far(set: &WorldSet, looks: &[TileLook], replaced: &[bool]) -> Vec<FarPackage> {
    let mut out = Vec::new();
    for (i, m) in set.members().iter().enumerate() {
        // Drawn by the far view's pyramid (spec 4.7.4 S-3b): its tiles lie
        // on the pyramid's grid.
        if replaced.get(i).copied().unwrap_or(false) {
            continue;
        }
        // A streamed package's coarse far level (spec 4.7.4 S-1): every
        // tile, whatever is resident; else the resident tiles.
        let Some(pkg) = m.far().or(m.package()) else {
            continue;
        };
        let look = looks.get(i).cloned().unwrap_or_default();
        let keep = |q: [f64; 2]| set.draws(i, q);
        let keep: Keep = if set.has_seams() { Some(&keep) } else { None };
        let tiles = pkg
            .tiles
            .values()
            .filter(|t| !t.heights.is_empty())
            .map(|t| (t.key, far_tile_arrays(pkg, t, &look, keep)))
            .collect();
        let bounds = tile_bounds(pkg);
        let sea = bounds.filter(|_| has_sea(pkg));
        out.push(FarPackage {
            member: i,
            tiles,
            bounds,
            sea,
        });
    }
    out
}

/// The far look of each member of `set`: the class colours of the streamed
/// tiles (the region look tinted by the season), so near and far agree.
pub(crate) fn far_looks(
    set: &WorldSet,
    library: Option<&MaterialLibrary>,
    season: Option<u32>,
    season_day: Option<std::sync::Arc<ocw_sky::season::SeasonDay>>,
    snow: ocw_sky::season::Ramp,
) -> Vec<TileLook> {
    let day = season.map(crate::region_look::bucket_day);
    set.members()
        .iter()
        .map(|m| {
            let tz = m.package().or(m.far()).and_then(|p| p.time_zone.as_deref());
            let ground = library.map(|lib| lib.set_for(tz));
            let base = match (library, ground) {
                (Some(lib), Some(g)) => TileLook::of_library(lib, g),
                _ => TileLook::default(),
            };
            match m.package().or(m.far()) {
                Some(p) => base.with_region(&p.look, ground, day),
                None => base,
            }
            .with_season(season_day.clone(), snow)
        })
        .collect()
}

/// Builds the far terrain when the world set (or the look) changes and
/// spawns it when built; the old far terrain stays until then.
#[allow(clippy::too_many_arguments)] // a Bevy system
pub(crate) fn update_far_terrain(
    mut commands: Commands,
    world: Res<PackageWorld>,
    mut far: ResMut<FarTerrain>,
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
    far_view: Option<Res<crate::far_view::FarView>>,
) {
    let scene = crate::late::current(scene.as_deref());
    let set = world.set.clone();
    // The world date in buckets, as the streamed tiles take it.
    let season = view.as_deref().and_then(|v| v.sky.as_ref()).map(|s| {
        crate::region_look::season_bucket(ocw_world::look::day_of_year(
            s.sky.local.year,
            s.sky.local.month,
            s.sky.local.day,
        ))
    });
    // The seasons (spec §14 Phase 9, S8): the canopy, meadows, fields and
    // the climatological snow of the far terrain.
    let (season_day, snow) = match (seasons.as_deref_mut(), view.as_deref()) {
        (Some(c), Some(v)) => (c.day(v), c.snow(v)),
        _ => (None, ocw_sky::season::Ramp::default()),
    };
    // A streamed world with its coarse far level (spec 4.7.4 S-1), or one
    // the far view's pyramid draws (a grid zone), is not built again for
    // every tile that streams in or out.
    let replaced_now = far_view
        .as_deref()
        .map(|f| f.replaced(&set))
        .unwrap_or_default();
    let want: FarKey = (
        set.generation(),
        if crate::far_view::follows_streamed_tiles(&set, &replaced_now) {
            set.tiles_version()
        } else {
            0
        },
        library.is_some(),
        season.map(|b| b + if season_day.is_some() { 1000 } else { 0 }),
        far_view.as_deref().map_or(0, |f| {
            f.replaced(&set)
                .iter()
                .enumerate()
                .fold(0u64, |m, (i, &r)| m | (u64::from(r) << i.min(63)))
        }),
    );
    let pending = far.task.as_ref().map(|t| t.0);
    if far.built != Some(want) && pending != Some(want) {
        let looks = far_looks(&set, library.as_deref(), season, season_day.clone(), snow);
        let s = set.clone();
        let replaced = far_view
            .as_deref()
            .map(|f| f.replaced(&s))
            .unwrap_or_default();
        far.task = Some((
            want,
            AsyncComputeTaskPool::get().spawn(async move { build_far(&s, &looks, &replaced) }),
        ));
    }
    let Some(materials) = materials else { return };
    if hold.is_some() {
        return;
    }
    let Some((key, task)) = far.task.as_mut() else {
        return;
    };
    // Taken only when this frame's streaming budget allows it (spec
    // 11.4.2 S4); the finished task waits otherwise.
    if task.is_finished()
        && let Some(b) = budget.as_deref_mut()
        && !b.allows(crate::stream_budget::StreamKind::FarTerrain, false)
    {
        return;
    }
    let started = bevy::platform::time::Instant::now();
    let Some(built) = check_ready(task) else {
        return;
    };
    let done = *key;
    far.task = None;
    for e in std::mem::take(&mut far.parents) {
        commands.entity(e).try_despawn();
    }
    far.tiles.clear();
    far.built = Some(done);
    far.extent = None;
    far.sea = false;
    let mat = material
        .get_or_insert_with(|| far_materials.add(far_material()))
        .clone();
    for p in built {
        let Some(member) = set.members().get(p.member) else {
            continue;
        };
        far.sea |= p.sea.is_some();
        if let Some(t) = p.bounds {
            let (lo, hi) = (
                member.frame.apply([t[0], t[1]]),
                member.frame.apply([t[2], t[3]]),
            );
            far.extent = Some(union(far.extent, [lo[0], lo[1], hi[0], hi[1]]));
        }
        let mut ids = Vec::with_capacity(p.tiles.len());
        let parent = commands
            .spawn((
                frame_transform(&member.frame),
                Visibility::default(),
                Name::new(format!("far terrain of {}", member.id)),
            ))
            .with_children(|c| {
                for (key, arrays) in p.tiles {
                    // Its bounds from the start: Bevy adds them only in
                    // PostUpdate, and `hide_far_under_near` decides in this
                    // very update whether the tile stands in the band.
                    let bounds = local_bounds(&arrays.positions);
                    let e = c
                        .spawn((
                            FarTile,
                            bounds,
                            Mesh3d(crate::mesh_kind::add(
                                &mut meshes,
                                arrays.mesh(),
                                "far terrain",
                            )),
                            MeshMaterial3d(mat.clone()),
                            NotShadowCaster,
                            Visibility::Visible,
                        ))
                        .id();
                    ids.push(((p.member, key), e));
                }
                if let Some(b) = p.sea {
                    let m = f64::from(SEA_MARGIN_M);
                    let (min, max) = ([b[0] - m, b[1] - m], [b[2] + m, b[3] + m]);
                    c.spawn((
                        SeaPlane,
                        Mesh3d(meshes.add(sea_plane(min, max))),
                        MeshMaterial3d(materials.water.clone()),
                        NotShadowCaster,
                    ));
                }
            })
            .id();
        // Spawned when the commands are applied: gone again if a world
        // switch came in between (`late`).
        crate::late::despawn_if_stale(&mut commands, scene, "far terrain", parent);
        far.parents.push(parent);
        far.tiles.extend(ids);
    }
    if let Some(b) = budget.as_deref_mut() {
        b.spent(
            crate::stream_budget::StreamKind::FarTerrain,
            started.elapsed().as_secs_f32() * 1000.0,
            false,
        );
    }
}

/// A far tile (tests).
#[derive(Component)]
pub struct FarTile;

/// The box around a far tile's vertices (its own metres).
fn local_bounds(positions: &[[f32; 3]]) -> bevy::camera::primitives::Aabb {
    let (lo, hi) = positions.iter().fold(
        (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
        |(lo, hi), &p| (lo.min(Vec3::from(p)), hi.max(Vec3::from(p))),
    );
    if positions.is_empty() {
        bevy::camera::primitives::Aabb::from_min_max(Vec3::ZERO, Vec3::ZERO)
    } else {
        bevy::camera::primitives::Aabb::from_min_max(lo, hi)
    }
}

/// The sea plane of a package with sea (tests).
#[derive(Component)]
pub struct SeaPlane;

/// The sea plane's cells are at most this large (m): the Earth's
/// curvature bends it per vertex (spec 4.7.4 Q12; the drop between two
/// vertices 4 km apart is within 0.3 m of the curve).
pub const SEA_CELL_M: f64 = 4_000.0;

pub(crate) fn sea_plane(min: [f64; 2], max: [f64; 2]) -> Mesh {
    sea_plane_arrays(min, max).mesh()
}

/// The sea plane's grid from `min` to `max` (x, z), cells of at most
/// [`SEA_CELL_M`] (at most 256 a side).
pub fn sea_plane_arrays(min: [f64; 2], max: [f64; 2]) -> MeshArrays {
    let y = SEA_PLANE_Y;
    let cells = |a: f64, b: f64| (((b - a) / SEA_CELL_M).ceil() as usize).clamp(1, 256);
    let (nx, nz) = (cells(min[0], max[0]), cells(min[1], max[1]));
    let mut m = MeshArrays::default();
    for k in 0..=nz {
        for i in 0..=nx {
            let x = min[0] + (max[0] - min[0]) * i as f64 / nx as f64;
            let z = min[1] + (max[1] - min[1]) * k as f64 / nz as f64;
            m.positions.push([x as f32, y, z as f32]);
            m.normals.push([0.0, 1.0, 0.0]);
            // The colour of the tiles' water (`package::water_arrays`);
            // deep sea for the water material.
            m.colors.push(linear([0.16, 0.30, 0.37]));
            m.uvs.push([50.0, crate::water::KIND_SEA]);
        }
    }
    let v = |i: usize, k: usize| (k * (nx + 1) + i) as u32;
    for k in 0..nz {
        for i in 0..nx {
            let (a, b, c, d) = (v(i, k), v(i + 1, k), v(i, k + 1), v(i + 1, k + 1));
            m.indices.extend([a, c, b, b, c, d]);
        }
    }
    m
}

/// How far the camera sees (m) when the render distance (spec §14 Phase
/// 10, 10G) or a quality preset limits the view, and whether far tiles
/// wholly beyond it are hidden (the far plane alone culls nothing – the
/// projection has no far clip) – only tiles that rise above the eye (see
/// `hide_far_under_near`); `off`: never (`far.cull off`, comparisons).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Default)]
pub struct FarCull {
    pub limit: Option<f32>,
    pub off: bool,
    /// Far tiles hidden beyond the limit in the last frame, and those
    /// beyond it that stay because they lie below the eye (`far.cull`).
    pub hidden: usize,
    pub below_eye: usize,
}

/// `far.cull [on|off]`.
pub fn register_commands(app: &mut App) {
    use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};
    app.console_command(ConsoleCommand::new(
        Permission::User,
        clap::Command::new("far.cull")
            .about("With the new fog (sky.fog new): hide far terrain wholly beyond 2 × a limited view distance and rising above the eye: on (default) or off (comparisons); the legacy fog (the default) hides nothing")
            .arg(clap::Arg::new("state").value_parser(["on", "off"])),
        |world, m| {
            let mut c = world.get_resource_or_insert_with(FarCull::default);
            if let Some(s) = m.get_one::<String>("state") {
                c.off = s == "off";
            }
            Ok(format!(
                "far cull {}{}, {} far tiles hidden, {} beyond it kept below the eye",
                if c.off { "off" } else { "on" },
                match c.limit {
                    Some(l) => format!(" (beyond {:.1} km)", l / 1000.0),
                    None => " (no limit now)".into(),
                },
                c.hidden,
                c.below_eye
            ))
        },
    ));
}

/// `far.backlight [K] [OPEN]` (registered with the far material).
fn register_backlight_command(app: &mut App) {
    use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};
    app.console_command(ConsoleCommand::new(
        Permission::User,
        clap::Command::new("far.backlight")
            .about("Far forests looking into a low sun: how much of their lit colour they lose (0 – 1, default 0.6; 0 the look before v6.72) and the share of it on open ground; without arguments: what runs")
            .arg(clap::Arg::new("k").value_parser(clap::value_parser!(f32)))
            .arg(clap::Arg::new("open").value_parser(clap::value_parser!(f32))),
        |world, m| {
            let mut b = world.get_resource_or_insert_with(FarBacklight::default);
            if let Some(k) = m.get_one::<f32>("k") {
                b.strength = k.clamp(0.0, 1.0);
            }
            if let Some(o) = m.get_one::<f32>("open") {
                b.open = o.clamp(0.0, 1.0);
            }
            Ok(format!("far backlight {:.2}, open ground {:.2}", b.strength, b.open))
        },
    ));
}

/// Far tiles are hidden beyond this share of a limited far plane (the far
/// plane is 1.5 × the view distance: 2 × it, where its fog leaves e^-6).
pub const CULL_SHARE: f32 = 4.0 / 3.0;

/// The distance from `p` to the box around `centre` with half sizes
/// `half` (0 inside).
pub fn box_distance(p: Vec3, centre: Vec3, half: Vec3) -> f32 {
    ((p - centre).abs() - half).max(Vec3::ZERO).length()
}

/// A far tile is hidden while its full tile is loaded, and when it lies
/// wholly beyond the view's limit ([`FarCull`]).
#[allow(clippy::type_complexity, clippy::too_many_arguments)] // a Bevy system
pub(crate) fn hide_far_under_near(
    far: Res<FarTerrain>,
    streamer: Res<TileStreamer>,
    cull: Option<ResMut<FarCull>>,
    sky: Option<Res<crate::sky::SkySettings>>,
    cameras: Query<&GlobalTransform, With<FollowCamera>>,
    mut tiles: Query<
        (
            &mut Visibility,
            Option<&bevy::camera::primitives::Aabb>,
            &Transform,
            Option<&ChildOf>,
            &mut MeshMaterial3d<FarMaterial>,
        ),
        With<FarTile>,
    >,
    parents: Query<&Transform, Without<FarTile>>,
    (blend, mut variants, mut far_materials, mut coarse): (
        Option<Res<crate::lod_blend::LodBlend>>,
        Option<ResMut<crate::lod_blend::FarVariants>>,
        Option<ResMut<Assets<FarMaterial>>>,
        Option<ResMut<crate::lod_blend::CoarseUnder>>,
    ),
) {
    let blend = blend.as_deref().copied().unwrap_or_default();
    let mut under = std::collections::HashSet::new();
    let eye = cameras.iter().next().map(|g| g.translation());
    // The hiding belongs to the new fog (`sky.fog new`); the legacy fog,
    // the default, keeps every far tile as before 10G.
    let new_fog = sky.is_some_and(|s| !s.legacy_fog);
    let limit = cull
        .as_deref()
        .filter(|c| !c.off && new_fog)
        .and_then(|c| c.limit);
    let mut hidden = 0;
    let mut below_eye = 0;
    for (id, &e) in &far.tiles {
        let Ok((mut v, aabb, local, parent, mut mat)) = tiles.get_mut(e) else {
            continue;
        };
        // The tile's box in drawn metres, from its parent's frame (a root:
        // its transform is set when it is spawned, and moved at a rebase),
        // not from the `GlobalTransform`, which Bevy fills only in
        // PostUpdate – a far tile spawned in this update has none yet.
        let placed = aabb.map(|b| {
            let a = parent
                .and_then(|p| parents.get(p.parent()).ok())
                .map_or(bevy::math::Affine3A::IDENTITY, Transform::compute_affine)
                * local.compute_affine();
            let m = a.matrix3;
            let half = b.half_extents;
            let h = Vec3::new(
                m.row(0).abs().dot(half),
                m.row(1).abs().dot(half),
                m.row(2).abs().dot(half),
            );
            (a.transform_point3(Vec3::from(b.center)), h)
        });
        // The blended switch from the level-0 tile (spec 4.7.4 Q12): the
        // far tile under a loaded one fades in over the ring's band and is
        // hidden only nearer than it.
        let loaded = streamer.loaded.contains_key(id);
        let span = match (eye, placed) {
            (Some(eye), Some((c, h))) => Some(crate::far_view::rect_span(
                [
                    f64::from(c.x - h.x),
                    f64::from(c.z - h.z),
                    f64::from(c.x + h.x),
                    f64::from(c.z + h.z),
                ],
                f64::from(eye.x),
                f64::from(eye.z),
            )),
            _ => None,
        };
        let covered = if blend.off {
            loaded
        } else {
            let (start, _) = ocw_world::lod::Reach::band(blend.reach.level0_m);
            // A tile whose reach is not known is never taken as covered:
            // the level-0 tile above it fades out over the band
            // (`CoarseUnder`), and hiding the far one too left neither
            // surface there for a frame at every far swap ("plants flash",
            // 2026-12-18). Without a camera nothing is drawn.
            loaded
                && match (eye, span) {
                    (None, _) => true,
                    (Some(_), Some((_, far))) => far < start,
                    (Some(_), None) => false,
                }
        };
        if loaded && !blend.off {
            under.insert(*id);
        }
        if let (Some(variants), Some(assets)) =
            (variants.as_deref_mut(), far_materials.as_deref_mut())
        {
            let want = variants.get(
                assets,
                crate::lod_blend::FarVariant {
                    kind: crate::lod_blend::FarKind::Package,
                    inner: loaded,
                    outer: false,
                    ground: false,
                },
                &blend,
            );
            if mat.0 != want {
                mat.0 = want;
            }
        }
        let beyond = match (limit, eye, placed) {
            (Some(limit), Some(eye), Some((c, h))) => {
                // The box in world space (the tile's frame scales x).
                // Only tiles that rise above the eye: they would stand against
                // the sky; lower ones lie on the ground below the horizon,
                // and hiding them would open holes onto the atmosphere's
                // ground haze (a pale band like a lake, seen from a summit).
                let far_enough = box_distance(eye, c, h) > limit;
                below_eye += usize::from(far_enough && c.y + h.y <= eye.y);
                far_enough && c.y + h.y > eye.y
            }
            _ => false,
        };
        hidden += usize::from(beyond);
        let want = if covered || beyond {
            Visibility::Hidden
        } else {
            Visibility::Visible
        };
        if *v != want {
            *v = want;
        }
    }
    if let Some(c) = coarse.as_deref_mut()
        && c.far != under
    {
        c.far = under;
    }
    if let Some(mut c) = cull
        && (c.hidden, c.below_eye) != (hidden, below_eye)
    {
        c.hidden = hidden;
        c.below_eye = below_eye;
    }
}

/// With a package the camera sees to [`FAR_VIEW_M`] and the fog ends at
/// the end of the terrain ([`package_fog`]); without one (a route world)
/// the far plane and the fog of [`crate::world::fog`].
#[allow(clippy::too_many_arguments, clippy::type_complexity)] // a Bevy system
pub(crate) fn package_view(
    world: Option<Res<PackageWorld>>,
    far: Res<FarTerrain>,
    view: Option<Res<crate::RideView>>,
    clouds: Option<Res<crate::weather::clouds::CloudState>>,
    mut cameras: Query<(&mut Projection, Option<&mut DistanceFog>), With<FollowCamera>>,
    quality: Option<Res<crate::quality::RenderQuality>>,
    time: Res<Time>,
    mut eased: Local<Option<Option<f32>>>,
    cull: Option<ResMut<FarCull>>,
    far_view: Option<Res<crate::far_view::FarViewMeshes>>,
    (mut shown_view, blend, air): (
        Option<ResMut<crate::lod_blend::ShownView>>,
        Option<Res<crate::lod_blend::LodBlend>>,
        Option<Res<crate::sky::AirFog>>,
    ),
) {
    // The render distance (spec 14 Phase 10 10G; Q12: it drives the far
    // plane, the fog and the far view's levels): eased over 2 s, so a step
    // of the dynamic mode never jumps; no quality: unlimited (400 km).
    let target = quality.as_deref().and_then(|q| q.0.view_m);
    let shown = match *eased {
        Some(shown) => {
            crate::quality::ease_view(shown, target, time.delta_secs().min(0.25), MAX_VIEW_M)
        }
        // The first frame: at once.
        None => target,
    };
    *eased = Some(shown);
    let view_m = shown.unwrap_or(MAX_VIEW_M).min(MAX_VIEW_M);
    let p = view.as_deref().and_then(|view| {
        let l = view.local()?;
        let q = view.track(l.id).sample(l.state.distance).position;
        Some([q[0], q[2]])
    });
    let (far_m, falloff) = if world.is_some() {
        // No rider (or no far terrain) yet: the near fog.
        let edge = match p {
            Some(p)
                if far.built.is_some()
                    || far_view.as_deref().is_some_and(|f| f.extent().0.is_some()) =>
            {
                // The far view's pyramid (spec 4.7.4 S-3b) goes on beyond.
                let (fx, fsea) = far_view.as_deref().map_or((None, false), |f| f.extent());
                let extent = match (far.extent, fx) {
                    (Some(a), Some(b)) => Some(union(Some(a), b)),
                    (a, b) => a.or(b),
                };
                edge_distance(extent, far.sea || fsea, p)
            }
            _ => Some(0.0),
        };
        (FAR_PLANE_SHARE * view_m, package_fog_to(edge, view_m))
    } else {
        (
            PerspectiveProjection::default().far,
            crate::world::fog().falloff,
        )
    };
    // The weather's fog (spec §14 Phase 9, S4; 4.7.4 Q13 (b)).
    let clear_air = blend.as_deref().is_some_and(|b| b.clear_air);
    let weather_vis = view
        .as_deref()
        .and_then(|v| crate::weather::fog_visibility(v, clouds.as_deref()));
    // The atmospheric fog (4.6.4), in package worlds: its own falloff over
    // the whole distance, ending where the terrain or the view does.
    let air = air
        .as_deref()
        .and_then(|a| a.0)
        .filter(|_| world.is_some())
        .map(|a| {
            let reach = match quality.as_deref() {
                Some(_) => crate::quality::limit_view_to(shown, far_m, falloff.clone()).1,
                None => falloff.clone(),
            };
            let vis = weather_vis.filter(|v| !(clear_air && ocw_weather::state::is_clear_air(*v)));
            air_fog_falloff(&a.haze, vis, fog_reach(&reach), a.under_atmosphere)
        });
    let falloff = weather_falloff(falloff, weather_vis, clear_air);
    // The quality preset's view distance (spec §14 Phase 10 B7; High:
    // none), or the render distance that replaces it (10G).
    let (far_m, falloff) = match quality.as_deref() {
        Some(_) => crate::quality::limit_view_to(shown, far_m, falloff),
        None => (far_m, falloff),
    };
    let (reach_m, falloff) = match air {
        Some((reach, air)) => (reach, air),
        None => (fog_reach(&falloff), falloff),
    };
    if let Some(sv) = shown_view.as_deref_mut() {
        let want = crate::lod_blend::ShownView {
            view_m: shown,
            far_m,
            fog_reach_m: reach_m,
        };
        if *sv != want {
            *sv = want;
        }
    }
    // Far tiles wholly beyond a limited view are hidden (10G): from
    // [`CULL_SHARE`] × the far plane on, where the fog has left 0.25 % of
    // them – no edge shows.
    let limit = (world.is_some() && far_m < FAR_VIEW_M).then_some(far_m * CULL_SHARE);
    if let Some(mut c) = cull
        && c.limit != limit
    {
        c.limit = limit;
    }
    for (mut projection, fog) in &mut cameras {
        if let Projection::Perspective(pp) = &mut *projection
            && pp.far != far_m
        {
            pp.far = far_m;
        }
        if let Some(mut fog) = fog
            && !same_falloff(&fog.falloff, &falloff)
        {
            fog.falloff = falloff.clone();
        }
    }
}

fn same_falloff(a: &FogFalloff, b: &FogFalloff) -> bool {
    match (a, b) {
        (FogFalloff::Linear { start: a, end: b }, FogFalloff::Linear { start: c, end: d }) => {
            a == c && (b - d).abs() < 1.0
        }
        (FogFalloff::Exponential { density: a }, FogFalloff::Exponential { density: b }) => {
            (a - b).abs() <= 0.002 * a.abs().max(b.abs())
        }
        (
            FogFalloff::Atmospheric {
                extinction: a,
                inscattering: b,
            },
            FogFalloff::Atmospheric {
                extinction: c,
                inscattering: d,
            },
        ) => {
            let near =
                |x: &Vec3, y: &Vec3| (*x - *y).abs().max_element() <= 0.002 * x.max_element();
            near(a, c) && near(b, d)
        }
        _ => false,
    }
}

/// How far one sees through a fog falloff (m): a linear fog's end, an
/// exponential fog's Koschmieder distance, an atmospheric fog's in green.
pub fn fog_reach(f: &FogFalloff) -> f32 {
    match f {
        FogFalloff::Linear { end, .. } => *end,
        FogFalloff::Exponential { density } | FogFalloff::ExponentialSquared { density } => {
            3.0 / density.max(1e-9)
        }
        FogFalloff::Atmospheric { inscattering, .. } => 3.0 / inscattering.y.max(1e-9),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use ocw_world::landuse::{LandUse, LandUseTile};

    use super::*;
    use crate::camera::CameraObstacles;

    /// Spec 4.6.4: each channel of the atmospheric fog hazes at the rate the
    /// haze asks for – 5 % contrast at the visibility for a rate of 1.
    #[test]
    fn the_atmospheric_fog_has_the_hazes_rates_at_the_visibility() {
        for (el, grey) in [(50.0, 0.0), (2.0, 0.0), (-20.0, 0.0), (30.0, 1.0)] {
            let haze = ocw_sky::haze::haze(el, grey);
            let FogFalloff::Atmospheric {
                extinction,
                inscattering,
            } = atmospheric_falloff(20_000.0, &haze)
            else {
                panic!("not atmospheric");
            };
            let beta = FogFalloff::koschmieder(20_000.0, 0.05);
            for c in 0..3 {
                let (e, i) = (extinction[c] / beta, inscattering[c] / beta);
                assert!((e - haze.extinction[c]).abs() < 0.01, "{el} {c}: {e}");
                assert!((i - haze.inscattering[c]).abs() < 0.01, "{el} {c}: {i}");
            }
        }
    }

    /// Spec 4.6.4: the *very clear* preset draws no haze, only the fade
    /// before the terrain's end; *clear* keeps the atmospheric fog.
    #[test]
    fn the_very_clear_preset_has_no_atmospheric_fog() {
        use ocw_weather::presets::preset;
        let noon = ocw_sky::haze::haze(50.0, 0.0);
        let fog = |name: &str| {
            let v = preset(name).unwrap().visibility_m();
            air_fog_falloff(&noon, Some(v), 30_000.0, true).1
        };
        assert!(matches!(fog("clear"), FogFalloff::Atmospheric { .. }));
        let FogFalloff::Linear { start, end } = fog("very-clear") else {
            panic!("still hazed: {:?}", fog("very-clear"));
        };
        assert!((start - 24_000.0).abs() < 1.0 && (end - 30_000.0).abs() < 1.0);
    }

    /// Spec 4.7.4 Q13 (b): with a 250 km render distance the weather's clear
    /// air decides how far the fog lets one see – *very clear* (300 km) the
    /// render distance, *clear* 150 km, *fair* 80 km, *cloudy* 50 km; with a
    /// 30 km render distance the render distance; `far.weather-fog clear`
    /// leaves the clear air out but not a haze.
    #[test]
    fn the_weather_fog_by_the_clear_air() {
        use ocw_weather::presets::preset;
        let far = package_fog_to(None, 250_000.0);
        let reach = |name: &str, off: bool, f: &FogFalloff| {
            let v = preset(name).unwrap().visibility_m();
            fog_reach(&weather_falloff(f.clone(), Some(v), off))
        };
        assert_eq!(reach("very-clear", false, &far), 250_000.0);
        let km = |n: &str| reach(n, false, &far) / 1000.0;
        // Exponential fog of the visibility: its reach (3 / density) is
        // the visibility (5 % contrast left there).
        let (clear, fair, cloudy) = (km("clear"), km("fair"), km("cloudy"));
        let near = |got: f32, vis: f32| (got / vis - 1.0).abs() < 0.05;
        assert!(near(clear, 150.0), "{clear}");
        assert!(near(fair, 80.0), "{fair}");
        assert!(near(cloudy, 50.0), "{cloudy}");
        assert!(clear > 1.8 * cloudy);
        assert!(km("rain") < 15.0);
        // A short render distance: its own fog.
        let short = package_fog_to(None, 30_000.0);
        assert_eq!(reach("clear", false, &short), 30_000.0);
        // The scenes' switch: clear air out, haze in.
        assert_eq!(reach("cloudy", true, &far), 250_000.0);
        assert!(reach("overcast", true, &far) < 30_000.0);
        // Before Q13: 40 km on every clear day.
        let old = fog_reach(&weather_falloff(far.clone(), Some(40_000.0), false));
        assert!(old < 50_000.0, "{old}");
    }

    /// The far tiles' cut-off (10G): the distance to a tile's box, 0
    /// inside it; a 1 km tile 5 km away is beyond a 3 km view, one that
    /// reaches into it is not.
    #[test]
    fn the_distance_to_a_far_tile() {
        let half = Vec3::new(500.0, 200.0, 500.0);
        assert_eq!(box_distance(Vec3::ZERO, Vec3::ZERO, half), 0.0);
        let far = box_distance(Vec3::ZERO, Vec3::new(5_500.0, 0.0, 0.0), half);
        assert!((far - 5_000.0).abs() < 1e-3, "{far}");
        assert!(far > 3_000.0);
        let near = box_distance(Vec3::ZERO, Vec3::new(3_300.0, 0.0, 0.0), half);
        assert!(near < 3_000.0, "{near}");
        // Diagonal and above.
        let d = box_distance(
            Vec3::new(0.0, 1_000.0, 0.0),
            Vec3::new(3_500.0, 0.0, 4_500.0),
            half,
        );
        let want = (3_000f32.powi(2) + 800f32.powi(2) + 4_000f32.powi(2)).sqrt();
        assert!((d - want).abs() < 1e-2, "{d} {want}");
    }
    use crate::ground::TerrainMaterial;
    use crate::package::PackagePlugin;
    use crate::see_through::SeeThroughMaterial;

    /// `count` tiles of 1 km in a row along x, 10 m grid, a cone of
    /// 3,700 m in tile 5 (like the Teide), 100 m elsewhere.
    fn package(count: i32) -> WorldPackage {
        let n = 101;
        let tiles = (0..count)
            .map(|x| {
                let key = TileKey { x, z: 0 };
                let heights = (0..n * n)
                    .map(|j| {
                        let (i, k) = ((j % n) as f64 * 10.0, (j / n) as f64 * 10.0);
                        let r = (f64::from(x) * 1000.0 + i - 5500.0).hypot(k - 500.0);
                        (100.0 + 3600.0 * (1.0 - r / 500.0).max(0.0)) as f32
                    })
                    .collect();
                (
                    key,
                    Tile {
                        key,
                        heights,
                        roads: Vec::new(),
                    },
                )
            })
            .collect();
        WorldPackage {
            name: "t".into(),
            origin: (28.29, -16.52),
            tile_size_m: 1000.0,
            samples: n as u32,
            tiles,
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
    fn the_far_grid_takes_every_tenth_sample_of_the_10_m_grid() {
        let mut p = package(1);
        assert_eq!(far_stride(&p), 10);
        p.samples = 51; // 20 m
        assert_eq!(far_stride(&p), 5);
        p.samples = 7; // 166 m: every sample
        assert_eq!(far_stride(&p), 1);
        p.samples = 61; // 16.7 m: 6 of the 60 cells
        assert_eq!(far_stride(&p), 6);
        // The 5 m grid of spec 4.3 (2026-12-18): every 20th sample, the
        // far grid stays at 100 m.
        p.samples = ocw_world::grid::GRID_SAMPLES;
        assert_eq!(far_stride(&p), 20);
        assert_eq!(p.spacing_m() * far_stride(&p) as f64, FAR_SPACING_M);
    }

    #[test]
    fn a_far_tile_has_the_package_heights_skirts_and_faces_up() {
        let p = package(6);
        let tile = &p.tiles[&TileKey { x: 5, z: 0 }];
        let m = far_tile_arrays(&p, tile, &TileLook::default(), None);
        // 11 × 11 vertices, 4 × 10 border edges with two skirt vertices each.
        assert_eq!(m.positions.len(), 121 + 80);
        assert_eq!(m.indices.len(), 100 * 6 + 40 * 6);
        // The summit (x 5500, z 500) is a vertex at its full height.
        assert_eq!(m.positions[5 * 11 + 5], [5500.0, 3700.0, 500.0]);
        for k in 0..11 {
            for i in 0..11 {
                let q = m.positions[k * 11 + i];
                assert_eq!(q[1], tile.heights[k * 10 * 101 + i * 10]);
            }
        }
        // The grid faces up; the skirts hang 40 m below the border.
        for tri in m.indices[..600].chunks(3) {
            let [a, b, c] = [0, 1, 2].map(|j| Vec3::from(m.positions[tri[j] as usize]));
            assert!((b - a).cross(c - a).y > 0.0);
        }
        let low = m.positions[121..]
            .iter()
            .map(|q| q[1])
            .fold(f32::MAX, f32::min);
        assert!((low - (100.0 - FAR_SKIRT_M)).abs() < 1e-3, "{low}");
        // Kept cells only (a seam): the western half, its border skirts
        // (5 + 5 along z, 10 along x).
        let keep = |q: [f64; 2]| q[0] < 5500.0;
        let half = far_tile_arrays(&p, tile, &TileLook::default(), Some(&keep));
        assert_eq!(half.indices.len(), 50 * 6 + (5 + 5 + 10) * 6);
    }

    /// Regression (2026-11-26, the hills towards the Rhine plain from the
    /// Hornisgrinde): a broadleaf wood far away in October came out as
    /// bright as a sand dune (its crowns' sunlit colour). Shaded like the
    /// conifers and with the satellite's colour laid over, it is dark and
    /// green-brown, and the far material knows its trees (the crowns'
    /// texture).
    #[test]
    /// Regression (spec 4.6.3, v6.72, the Hornisgrinde at 18:15 looking
    /// west): the far forests' sunlit canopy glowed like sand looking into
    /// the low sun. Their colour now loses most of its light there and only
    /// there: the noon view, the view away from the sun or across it and
    /// open ground keep theirs.
    fn far_forests_look_dark_looking_into_a_low_sun() {
        let sun = |el: f32| {
            let e = el.to_radians();
            Vec3::new(-e.cos(), e.sin(), 0.0) // in the west
        };
        let west = Vec3::new(-1.0, -0.05, 0.0);
        let k = |trees, view, el| backlit_canopy(trees, view, sun(el), FAR_BACKLIGHT);
        // Into the setting sun: a forest keeps at most 45 % of its colour.
        for el in [0.5, 3.0, 6.0] {
            assert!(k(1.0, west, el) <= 0.45, "{el}: {}", k(1.0, west, el));
        }
        // 30 degrees off the sun still darker; across the sun and away: as it was.
        let off = Vec3::new(-0.866, -0.05, 0.5);
        assert!(k(1.0, off, 3.0) < 0.7);
        assert_eq!(k(1.0, Vec3::new(0.0, -0.05, 1.0), 3.0), 1.0);
        assert_eq!(k(1.0, Vec3::new(1.0, -0.05, 0.0), 3.0), 1.0);
        // Noon (sun 30 degrees and higher) and open ground: unchanged.
        assert_eq!(k(1.0, west, 30.0), 1.0);
        assert_eq!(k(0.0, west, 3.0), 1.0);
        // Half cover: half the loss.
        assert!((k(0.5, west, 3.0) - (1.0 + k(1.0, west, 3.0)) / 2.0).abs() < 1e-5);
        // The material carries the strength, and mirrors no low sun in its
        // slopes (the gold-white glint at a grazing angle).
        assert_eq!(FarLook::default().params.w, FAR_BACKLIGHT);
        assert_eq!(far_material().base.reflectance, 0.0);
    }

    #[test]
    fn far_forests_are_dark_like_the_satellite_sees_them() {
        use ocw_world::look::{Season, SeasonInfo, SeasonalTints, encode_tint};
        let mut p = package(1);
        p.origin = (48.6, 8.15);
        let key = TileKey { x: 0, z: 0 };
        p.tiles.get_mut(&key).unwrap().heights.fill(600.0);
        let cells = 200usize;
        p.landuse = Some(LandUse {
            cells: cells as u32,
            tiles: BTreeMap::from([(
                key,
                LandUseTile {
                    classes: vec![LandClass::Forest; cells * cells],
                    water: Vec::new(),
                },
            )]),
        });
        let srgb = |c: [f32; 4]| {
            let s = Color::linear_rgb(c[0], c[1], c[2]).to_srgba();
            [s.red, s.green, s.blue]
        };
        let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        for doy in [100.0, 200.0, 287.0, 330.0] {
            let day = Arc::new(ocw_sky::season::SeasonModel::for_place(48.6, 8.15).day(doy));
            let look = TileLook::default().with_season(Some(day), Default::default());
            let m = far_tile_arrays(&p, &p.tiles[&key], &look, None);
            let c = srgb(m.colors[60]);
            assert!(
                luma(c) < 0.3 && !crate::region_look::is_sand(c),
                "day {doy}: {c:?}"
            );
            // The far material's crowns: full cover, no alpine ground.
            assert!(m.uvs[60][0] > 0.8 && m.uvs[60][1] == 0.0, "{:?}", m.uvs[60]);
        }
        // The satellite's dark green (the Black Forest's autumn composite).
        let day = Arc::new(ocw_sky::season::SeasonModel::for_place(48.6, 8.15).day(287.0));
        let mut look = TileLook::default().with_season(Some(day), Default::default());
        let plain = srgb(far_tile_arrays(&p, &p.tiles[&key], &look, None).colors[60]);
        p.look.seasons = Some(SeasonalTints {
            cells: 2,
            source: 0,
            seasons: vec![SeasonInfo {
                season: Season::Autumn,
                centre_doy: 290,
                first_doy: 260,
                last_doy: 320,
                scenes: 3,
            }],
            class_means: vec![Vec::new()],
            tiles: BTreeMap::from([(key, vec![encode_tint(&[[29, 37, 21]; 4], 2)])]),
        });
        look.season_weights = vec![(0, 1.0)];
        let sat = srgb(far_tile_arrays(&p, &p.tiles[&key], &look, None).colors[60]);
        let want = [29.0 / 255.0, 37.0 / 255.0, 21.0 / 255.0];
        let off = |c: [f32; 3]| (0..3).map(|j| (c[j] - want[j]).abs()).fold(0.0, f32::max);
        assert!(off(sat) < 0.5 * off(plain) + 1e-3, "{sat:?} vs {plain:?}");
    }

    #[test]
    fn far_colours_are_the_land_use_means() {
        let mut p = package(1);
        let key = TileKey { x: 0, z: 0 };
        let cells = 200usize;
        let classes = (0..cells * cells)
            .map(|j| {
                if j % cells < 100 {
                    LandClass::Forest
                } else {
                    LandClass::Water
                }
            })
            .collect();
        p.landuse = Some(LandUse {
            cells: cells as u32,
            tiles: BTreeMap::from([(
                key,
                LandUseTile {
                    classes,
                    water: vec![(5, 0.0)],
                },
            )]),
        });
        assert!(has_sea(&p));
        let m = far_tile_arrays(&p, &p.tiles[&key], &TileLook::default(), None);
        let water = linear(land_colour(LandClass::Water));
        let close = |a: [f32; 4], b: [f32; 4]| (0..3).all(|j| (a[j] - b[j]).abs() < 1e-3);
        // Vertex (2, 0) is in the forest, (8, 0) in the water, (5, 0) on the
        // border between them: half and half.
        // The forest far away: ground under the crowns.
        let w = tree_cover(LandClass::Forest);
        let forest = linear(std::array::from_fn(|j| {
            land_colour(LandClass::Forest)[j] * (1.0 - w) + CANOPY[j] * w
        }));
        assert!(w > 0.9);
        assert!(close(m.colors[2], forest));
        assert!(close(m.colors[8], water));
        assert!((0..3).all(|j| (m.colors[5][j] - (forest[j] + water[j]) / 2.0).abs() < 0.02));
        // A lake's level is not the sea.
        p.landuse
            .as_mut()
            .unwrap()
            .tiles
            .get_mut(&key)
            .unwrap()
            .water = vec![(5, 412.0)];
        assert!(!has_sea(&p));
    }

    /// The measured tree cover (spec §14 Phase 8 T3) thins the far canopy:
    /// the same forest outline with 20 % cover shows more ground than
    /// without the section (the land use's chance) or with 90 %.
    #[test]
    fn the_far_canopy_follows_the_measured_density() {
        use ocw_world::forest::{ForestCover, ForestTile};
        let mut p = package(1);
        let key = TileKey { x: 0, z: 0 };
        p.landuse = Some(LandUse {
            cells: 10,
            tiles: BTreeMap::from([(
                key,
                LandUseTile {
                    classes: vec![LandClass::Forest; 100],
                    water: Vec::new(),
                },
            )]),
        });
        let plain = far_tile_arrays(&p, &p.tiles[&key], &TileLook::default(), None);
        let with = |density: u8| {
            let mut q = p.clone();
            q.look.forest = Some(ForestCover {
                cells: 10,
                sources: Vec::new(),
                tiles: BTreeMap::from([(
                    key,
                    ForestTile {
                        density: vec![density; 100],
                        broadleaf: vec![0; 100],
                    },
                )]),
            });
            far_tile_arrays(&q, &q.tiles[&key], &TileLook::default(), None)
        };
        let (open, dense) = (with(20), with(90));
        // Vertex (3, 3): inside, flat.
        let v = 3 * 11 + 3;
        let under = |w: f32| {
            linear(std::array::from_fn(|j| {
                land_colour(LandClass::Forest)[j] * (1.0 - w) + CANOPY[j] * w
            }))
        };
        let close = |a: [f32; 4], b: [f32; 4]| (0..3).all(|j| (a[j] - b[j]).abs() < 1e-3);
        assert!(close(plain.colors[v], under(tree_cover(LandClass::Forest))));
        let w20 = measured_tree_cover(LandClass::Forest, Some(20));
        assert!(w20 < 0.3, "{w20}");
        assert!(close(open.colors[v], under(w20)));
        assert!(close(dense.colors[v], under(0.95)));
        assert_eq!(measured_tree_cover(LandClass::Water, Some(90)), 0.0);
        assert_eq!(
            measured_tree_cover(LandClass::Meadow, None),
            tree_cover(LandClass::Meadow)
        );
    }

    #[test]
    fn the_fog_ends_at_the_end_of_the_terrain_or_far_out_at_sea() {
        let b = Some([0.0, 0.0, 10_000.0, 4_000.0]);
        assert_eq!(edge_distance(b, false, [3_000.0, 1_000.0]), Some(1_000.0));
        assert_eq!(edge_distance(b, false, [-50.0, 1_000.0]), Some(0.0));
        assert_eq!(edge_distance(b, true, [3_000.0, 1_000.0]), None);
        assert_eq!(edge_distance(None, false, [0.0, 0.0]), None);
        let end = |e| match package_fog(e) {
            FogFalloff::Linear { start, end } => {
                assert_eq!(start, FOG_START_M);
                end
            }
            _ => panic!("linear"),
        };
        assert_eq!(end(None), FOG_END_M);
        assert_eq!(end(Some(0.0)), FOG_END_MIN_M);
        assert_eq!(end(Some(9_000.0)), 9_000.0);
        assert_eq!(end(Some(1e9)), FOG_END_M);
    }

    /// A ride on [`package`]`(10)` with the package plugins: the rider
    /// 50 m along the road at x 0 … 1000, z = 500 m.
    fn far_test_app() -> App {
        use ocw_core::RiderId;
        use ocw_world::Route;
        let pts = (0..=100)
            .map(|i| [f64::from(i) * 10.0, 100.0, 500.0])
            .collect();
        let route = Route::from_points("r", "R", pts, false, 6.0).unwrap();
        let mut view = crate::RideView::new(route);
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
            .init_asset::<FarMaterial>()
            .init_resource::<CameraObstacles>()
            .insert_resource(PackageWorld::single(Arc::new(package(10))))
            .insert_resource(view)
            .add_plugins(PackagePlugin);
        app
    }

    /// Regression (2026-11-13, Tenerife): only the 5 × 5 tiles around the
    /// rider were drawn and the camera saw 1 km, so the Teide 7 km ahead
    /// was missing even with its tiles in the package. Every tile now has a
    /// far mesh, hidden exactly where the full tile is loaded, and the
    /// camera sees to the horizon.
    #[test]
    fn far_tiles_cover_the_package_except_under_the_loaded_tiles() {
        let mut app = far_test_app();
        let camera = app
            .world_mut()
            .spawn((
                FollowCamera,
                Projection::Perspective(PerspectiveProjection::default()),
                crate::world::fog(),
            ))
            .id();
        for _ in 0..400 {
            app.update();
            if app.world().resource::<FarTerrain>().built.is_some()
                && app.world().resource::<TileStreamer>().loaded.len() == 3
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        app.update();
        let far = app.world().resource::<FarTerrain>();
        assert_eq!(far.tiles.len(), 10);
        let loaded = &app.world().resource::<TileStreamer>().loaded;
        let mut near: Vec<i32> = loaded.keys().map(|(_, k)| k.x).collect();
        near.sort();
        assert_eq!(near, vec![0, 1, 2]);
        for (id, &e) in &far.tiles {
            let v = *app.world().get::<Visibility>(e).unwrap();
            let want = if loaded.contains_key(id) {
                Visibility::Hidden
            } else {
                Visibility::Visible
            };
            assert_eq!(v, want, "{id:?}");
        }
        // The Teide's tile (5) is drawn by its far mesh, at its height.
        let e = far.tiles[&(0, TileKey { x: 5, z: 0 })];
        let mesh = app.world().get::<Mesh3d>(e).unwrap().0.clone();
        let meshes = app.world().resource::<Assets<Mesh>>();
        let top = meshes
            .get(&mesh)
            .unwrap()
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .and_then(|a| a.as_float3())
            .unwrap()
            .iter()
            .map(|p| p[1])
            .fold(f32::MIN, f32::max);
        assert!((top - 3700.0).abs() < 1e-3, "{top}");
        // The camera sees to the horizon; without sea the fog ends at the
        // end of the tiles (the rider 50 m in: the near minimum).
        let w = app.world_mut();
        let Projection::Perspective(pp) = w.get::<Projection>(camera).unwrap() else {
            panic!("perspective");
        };
        assert_eq!(pp.far, FAR_VIEW_M);
        let fog = w.get::<DistanceFog>(camera).unwrap();
        assert!(same_falloff(&fog.falloff, &package_fog(Some(0.0))));
        assert!(w.query::<&SeaPlane>().iter(w).next().is_none());
        // The atmospheric fog (4.6.4) takes its place, with the visibility
        // for that end of the terrain; switched off, the distance fog is
        // back.
        w.insert_resource(crate::sky::AirFog(Some(crate::sky::AirHaze {
            haze: ocw_sky::haze::haze(50.0, 0.0),
            under_atmosphere: true,
        })));
        app.update();
        let fog = app.world().get::<DistanceFog>(camera).unwrap();
        assert!(matches!(fog.falloff, FogFalloff::Atmospheric { .. }));
        let reach = fog_reach(&fog.falloff);
        let end = fog_reach(&package_fog(Some(0.0)));
        let vis = ocw_sky::haze::visibility_m(None, end, true);
        assert!((0.8 * vis..1.2 * vis).contains(&reach), "{reach} not {vis}");
        app.world_mut().insert_resource(crate::sky::AirFog(None));
        app.update();
        let fog = app.world().get::<DistanceFog>(camera).unwrap();
        assert!(same_falloff(&fog.falloff, &package_fog(Some(0.0))));
    }

    /// Regression (2026-12-18, test-li by Balzers): "plants flash" – every
    /// second, for one frame, the ground 2.5 – 3 km out turned pale and the
    /// plants and houses on it stood out. A streamed world without its own
    /// far level rebuilds its far terrain at each publish of changed tiles
    /// and spawns every far tile anew; in that update the new tiles had no
    /// bounds yet (Bevy adds them in PostUpdate), so the far tile under a
    /// loaded level-0 tile counted as covered and was hidden, while the
    /// level-0 tile above it kept fading out over the band (`CoarseUnder`):
    /// neither surface was there. Now, in the very update the new far tiles
    /// spawn, every one under a loaded tile that reaches into the band is
    /// drawn, and the ones wholly nearer than the band stay hidden.
    #[test]
    fn a_far_swap_leaves_no_gap_in_the_blend_band() {
        let mut app = far_test_app();
        app.world_mut().spawn((
            FollowCamera,
            Projection::Perspective(PerspectiveProjection::default()),
            crate::world::fog(),
            GlobalTransform::from_translation(Vec3::new(50.0, 102.0, 500.0)),
        ));
        for _ in 0..400 {
            app.update();
            if app.world().resource::<FarTerrain>().built.is_some()
                && app.world().resource::<TileStreamer>().loaded.len() == 3
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        app.update();
        // The tiles' reach from the eye, from their keys (1 km tiles at
        // x … x + 1 km, z 0 … 1 km).
        let reach = |k: TileKey| {
            crate::far_view::rect_span(
                [
                    f64::from(k.x) * 1000.0,
                    f64::from(k.z) * 1000.0,
                    f64::from(k.x + 1) * 1000.0,
                    f64::from(k.z + 1) * 1000.0,
                ],
                50.0,
                500.0,
            )
            .1
        };
        // Every far tile under a loaded tile: drawn where it reaches into
        // the band, hidden nearer. Returns (in the band, nearer).
        let check = |app: &App, when: &str| {
            let w = app.world();
            let far = w.resource::<FarTerrain>();
            let under = &w.resource::<crate::lod_blend::CoarseUnder>().far;
            let level0 = w.resource::<crate::lod_blend::LodBlend>().reach.level0_m;
            let (start, _) = ocw_world::lod::Reach::band(level0);
            let (mut band, mut nearer) = (0, 0);
            for id in under {
                let v = *w.get::<Visibility>(far.tiles[id]).unwrap();
                if reach(id.1) >= start {
                    band += 1;
                    assert_eq!(v, Visibility::Visible, "{when}: {id:?} in the band");
                } else {
                    nearer += 1;
                    assert_eq!(v, Visibility::Hidden, "{when}: {id:?} nearer");
                }
            }
            (band, nearer)
        };
        let (band, nearer) = check(&app, "first build");
        assert!(
            band > 0 && nearer > 0,
            "{band} in the band, {nearer} nearer"
        );
        // A publish of changed tiles (the same tiles again: a new tiles
        // version) rebuilds every far tile.
        let old: Vec<Entity> = app
            .world()
            .resource::<FarTerrain>()
            .tiles
            .values()
            .copied()
            .collect();
        {
            let mut pw = app.world_mut().resource_mut::<PackageWorld>();
            let mut set = (*pw.set).clone();
            let pkg = set.home().package().unwrap().clone();
            set.update_tiles(0, pkg);
            pw.set = Arc::new(set);
        }
        let mut swapped = false;
        for _ in 0..2000 {
            app.update();
            let far = app.world().resource::<FarTerrain>();
            if !far.tiles.is_empty() && far.tiles.values().all(|e| !old.contains(e)) {
                swapped = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(swapped, "the far terrain was not built again");
        // The update that spawned them: no gap.
        assert_eq!(check(&app, "swap"), (band, nearer));
    }
}

crate::terrain_shadowed!(FarExtension);
