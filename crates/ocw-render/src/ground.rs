//! Terrain materials (spec §4.6, Phase 8 T2): the land classes of the
//! splat map drawn with the tiling materials of the library
//! ([`crate::materials`]) instead of flat colours.
//!
//! - **Splat weights:** every land class is a mix of the nine ground
//!   materials ([`class_weights`]). Per tile the weights are stored at the
//!   *corners* of the 5 m cells ([`splat_corners`], the mean of the four
//!   cells around each corner, neighbour tiles included), as two RGBA8
//!   textures of (cells + 1)² texels sampled bilinearly: borders between
//!   classes blend over a cell instead of showing the 5 m grid, and
//!   neighbouring tiles agree exactly on their shared edge.
//! - **In the shader** (`ground.wesl`, [`blend_weights`] is its CPU twin):
//!   the lookup is warped by noise (organic borders), the weights are
//!   sharpened by a per-material noise ("height blend", so a 50/50 mix is
//!   patches, not a smear), steep slopes turn to rock ([`rock_weight`],
//!   triplanar there), and each material is sampled at two scales (macro
//!   variation hides the tiling; with distance the coarse scale takes over).
//!   Beyond [`TerrainLook::fade`] the ground fades to the land-use colour
//!   map, whose class colours are the materials' mean colours
//!   ([`class_palette`]), so near and far agree.
//! - **Regional tint (T3 hook):** [`TerrainLook::material_tint`] (near) and
//!   the per-class `tint` of [`class_palette`] (far); neutral by default.
//!
//! The material is independent of the light setup: it fills the standard
//! PBR input and calls Bevy's own lighting.

use bevy::asset::{AssetPath, embedded_path};
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, ShaderType};
use bevy::shader::ShaderRef;
#[cfg(test)]
use ocw_world::landuse::LandClass;

use crate::tunnel_cut::{MAX_CUT_PIECES, TunnelCut};

/// The ground layers, the class mixes and their colours (pure, shared with
/// the light geometry).
pub use ocw_world::looks::ground::*;

/// The terrain's material: standard PBR with the ground materials and the
/// tunnel tubes cut out.
pub type TerrainMaterial =
    ExtendedMaterial<StandardMaterial, crate::world_globals::WithGlobals<GroundExtension>>;

/// The mix of a regional set: its class overrides (by name, see
/// `ocw_assets::materials::LAND_CLASS_NAMES`), the default elsewhere.
pub fn region_mix(region: &ocw_assets::materials::Region) -> ClassMix {
    let mut m = default_mix();
    for (i, name) in ocw_assets::materials::LAND_CLASS_NAMES.iter().enumerate() {
        if let Some(w) = region.class_mix(name) {
            m[i] = w;
        }
    }
    m
}

/// Look parameters of the terrain (uniform of `ground.wesl`).
#[derive(Debug, Clone, Copy, PartialEq, Reflect, ShaderType)]
pub struct TerrainLook {
    /// x: 1 = textured (library loaded); y: land-use cells per tile side;
    /// z, w: the textures fade to the colour map between these distances (m).
    pub mode: Vec4,
    /// Repeat size (m) of the nine layers, packed four per vector.
    pub sizes: [Vec4; 3],
    /// Near-texture tint per layer (rgb; the T3 hook, neutral = 1).
    pub material_tint: [Vec4; GROUND_LAYERS],
    /// x: normal-map strength; y: macro scale factor; z: noise contrast of
    /// the height blend; w: border warp (m).
    pub params: Vec4,
    /// x: tile size (m); y: canopy shade – the albedo factor where the
    /// splat says forest floor (the ground under the canopy gets less
    /// light than our low-poly trees' shadows give it); z: the terrain
    /// grid's samples per side (0: no slope texture, [`crate::ground_slopes`]).
    /// w: the untextured tile has crown cover in its colour map's alpha.
    pub tile: Vec4,
    /// The orthophoto corridor (spec §14 Phase 8 T7, [`crate::ortho`]):
    /// x: 1 = a corridor texture is bound; y: its pixel size (m); z, w: it
    /// fades out with the view distance between these (m).
    pub ortho: Vec4,
    /// x, y: the sharp photo replaces the blurred one in the materials'
    /// tint between these distances (m); z: its share there; w: the tint
    /// strength.
    pub ortho_blend: Vec4,
    /// The seasonal ground colours (linear;
    /// [`crate::season::palette_uniform`]).
    pub season_colours: [Vec4; 12],
    /// The switch to the far level (spec 4.7.4 Q12, [`crate::lod_blend`];
    /// a start below 0: off): xy the geomorph's band, zw the band the
    /// tile fades out over where the far level is under it.
    pub lod: Vec4,
    /// How much each layer shines, then the colour map
    /// ([`crate::sheen::ground`]): x, y dry reflectance and least
    /// roughness, z, w the wet ones.
    pub sheen: [Vec4; crate::sheen::GROUND_SHEENS],
    /// The colour's factor of each layer, then the colour map, when wet
    /// ([`crate::sheen::ground_wet_colour`], packed by four).
    pub wet_colour: [Vec4; 3],
}

impl Default for TerrainLook {
    fn default() -> Self {
        let ortho = crate::ortho::OrthoLook::default().uniforms(false, 0.5);
        Self {
            mode: Vec4::new(0.0, 200.0, 90.0, 350.0),
            sizes: [Vec4::splat(2.0); 3],
            material_tint: [Vec4::ONE; GROUND_LAYERS],
            params: Vec4::new(0.8, 7.3, 0.35, 2.0),
            tile: Vec4::new(1000.0, CANOPY_SHADE, 0.0, 0.0),
            ortho: ortho.0,
            ortho_blend: ortho.1,
            season_colours: crate::season::palette_uniform(),
            lod: Vec4::splat(-1.0),
            sheen: crate::sheen::ground(&ocw_assets::materials::GROUND_IDS),
            wet_colour: crate::sheen::ground_wet_colour(&ocw_assets::materials::GROUND_IDS),
        }
    }
}

impl TerrainLook {
    pub fn textured(&self) -> bool {
        self.mode.x > 0.5
    }

    /// Fade distances (start, end).
    pub fn fade(&self) -> (f32, f32) {
        (self.mode.z, self.mode.w)
    }

    pub fn size(&self, layer: usize) -> f32 {
        self.sizes[layer / 4][layer % 4]
    }

    pub fn set_size(&mut self, layer: usize, m: f32) {
        self.sizes[layer / 4][layer % 4] = m;
    }
}

/// The terrain's material extension: the tunnel cut (binding 100), the
/// look (101), the tile's splat weights (102 – 103), its slopes (104), the ground
/// material arrays (105 – 107) and the tile's orthophoto corridor (108 –
/// 109, spec §14 Phase 8 T7).
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub struct GroundExtension {
    /// x: number of cut pieces; y: tube wall height; z: crown height (m).
    #[uniform(100)]
    pub cut_shape: Vec4,
    /// Two per piece, see [`TunnelCut`].
    #[uniform(100)]
    pub cut_pieces: [Vec4; 2 * MAX_CUT_PIECES],
    /// Two per piece, see [`TunnelCut`].
    #[uniform(100)]
    pub cut_corners: [Vec4; 2 * MAX_CUT_PIECES],
    #[uniform(101)]
    pub look: TerrainLook,
    #[texture(102)]
    #[sampler(103)]
    pub splat: Option<Handle<Image>>,
    /// The ground's slopes ([`crate::ground_slopes`], sampled with 103).
    #[texture(104)]
    pub slopes: Option<Handle<Image>>,
    #[texture(105, dimension = "2d_array")]
    #[sampler(106)]
    pub albedo: Option<Handle<Image>>,
    #[texture(107, dimension = "2d_array")]
    pub normal: Option<Handle<Image>>,
    /// The orthophoto corridor of the tile (sRGB, corridor weight in alpha;
    /// [`crate::ortho::tile_texture`]); only near the rider.
    #[texture(108)]
    #[sampler(109)]
    pub ortho: Option<Handle<Image>>,
    /// The mountains' shadow (`terrain_shadow`, bindings 121 – 122; its
    /// transform is in [`crate::world_globals`]).
    #[texture(121)]
    #[sampler(122)]
    pub terrain_shadow_map: Option<Handle<Image>>,
}

impl GroundExtension {
    /// Untextured (flat colours), cut by `cut`.
    pub fn new(cut: &TunnelCut) -> Self {
        Self {
            cut_shape: cut.shape,
            cut_pieces: cut.pieces,
            cut_corners: cut.corners,
            look: TerrainLook::default(),
            splat: None,
            slopes: None,
            albedo: None,
            normal: None,
            ortho: None,
            terrain_shadow_map: None,
        }
    }

    pub fn cut(&self) -> TunnelCut {
        TunnelCut {
            shape: self.cut_shape,
            pieces: self.cut_pieces,
            corners: self.cut_corners,
        }
    }

    pub fn set_cut(&mut self, cut: &TunnelCut) {
        self.cut_shape = cut.shape;
        self.cut_pieces = cut.pieces;
        self.cut_corners = cut.corners;
    }
}

impl MaterialExtension for GroundExtension {
    /// The geomorph and the Earth's curvature (spec 4.7.4 Q12).
    fn vertex_shader() -> ShaderRef {
        crate::switches::shader_or_default(
            crate::switches::plain_arrays(),
            ShaderRef::Path(
                AssetPath::from_path_buf(embedded_path!("ground.wesl")).with_source("embedded"),
            ),
        )
    }

    fn fragment_shader() -> ShaderRef {
        // The bisect switch (10G): Bevy's standard shader.
        crate::switches::shader_or_default(
            crate::switches::plain_arrays(),
            ShaderRef::Path(
                AssetPath::from_path_buf(embedded_path!("ground.wesl")).with_source("embedded"),
            ),
        )
    }
}

/// The near ground's standard material under the extension: the land-use
/// colour map, matt like the far terrain it meets ([`crate::sheen`]; the
/// layers' own sheen is in [`TerrainLook::sheen`]).
pub fn terrain_base(colour_map: Option<Handle<Image>>) -> StandardMaterial {
    StandardMaterial {
        base_color_texture: colour_map,
        ..crate::sheen::COLOUR_MAP.material()
    }
}

/// A terrain material on top of `base`, cut by `cut`.
pub fn terrain_material(base: StandardMaterial, cut: &TunnelCut) -> TerrainMaterial {
    ExtendedMaterial {
        base,
        extension: GroundExtension::new(cut).into(),
    }
}

#[allow(clippy::needless_range_loop)] // parallel weight arrays
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_class_is_a_full_mix_of_ground_materials() {
        for c in LandClass::ALL {
            let w = class_weights(c);
            let sum: f32 = w.iter().sum();
            assert!((sum - 1.0).abs() < 1e-6, "{c:?}");
            assert!(w.iter().all(|x| *x >= 0.0));
        }
        assert!(class_weights(LandClass::Forest)[FOREST_FLOOR] > 0.5);
        assert_eq!(class_weights(LandClass::Glacier)[SNOW], 1.0);
        assert_eq!(class_weights(LandClass::Rock)[ROCK], 1.0);
        assert!(class_weights(LandClass::Farmland)[FARMLAND] > 0.5);
    }

    /// A regional set changes the mix of its classes only (data-driven:
    /// `[[region]]` `classes` in the manifest).
    #[test]
    fn regional_class_mixes_override_the_default() {
        let m =
            ocw_assets::materials::MaterialManifest::parse(ocw_assets::materials::SHIPPED).unwrap();
        let canary = m.region_for(Some("Atlantic/Canary")).unwrap();
        let mix = region_mix(canary);
        let def = default_mix();
        let bare = LandClass::Bare as usize;
        assert!((mix[bare][SAND] - 0.5).abs() < 1e-6);
        assert!(mix[LandClass::Default as usize][GRAVEL] > 0.5);
        assert_eq!(
            mix[LandClass::Glacier as usize],
            def[LandClass::Glacier as usize]
        );
        // The names match the land classes.
        for c in LandClass::ALL {
            assert_eq!(
                ocw_assets::materials::LAND_CLASS_NAMES[c as usize],
                format!("{c:?}").to_lowercase()
            );
        }
        // The slot ids are the renderer's layers.
        assert_eq!(ocw_assets::materials::GROUND_IDS[ROCK], "rock");
        assert_eq!(ocw_assets::materials::GROUND_IDS[GRAVEL], "gravel");
    }

    #[test]
    fn steep_slopes_turn_to_rock() {
        assert_eq!(rock_weight(0.0), 0.0);
        assert_eq!(rock_weight(0.7), 0.0);
        assert_eq!(rock_weight(1.25), 1.0);
        let mid = rock_weight(0.975);
        assert!(mid > 0.3 && mid < 0.7, "{mid}");
        // Monotonic.
        let mut last = 0.0;
        for i in 0..200 {
            let r = rock_weight(i as f32 * 0.01);
            assert!(r >= last);
            last = r;
        }
        let meadow = class_weights(LandClass::Meadow);
        let flat = blend_weights(meadow, 0.1, [0.5; GROUND_LAYERS], 0.35);
        assert!((flat[MEADOW] - 1.0).abs() < 1e-6);
        let cliff = blend_weights(meadow, 1.5, [0.5; GROUND_LAYERS], 0.35);
        assert!((cliff[ROCK] - 1.0).abs() < 1e-6);
        // A steep forest stays mostly forest.
        let mut forest = [0.0; GROUND_LAYERS];
        forest[FOREST_FLOOR] = 1.0;
        assert!((rock_weight_under(1.5, 1.0) - (1.0 - FOREST_KEEPS)).abs() < 1e-6);
        let steep_forest = blend_weights(forest, 1.5, [0.5; GROUND_LAYERS], 0.35);
        assert!(steep_forest[FOREST_FLOOR] > 0.5, "{steep_forest:?}");
        let half = blend_weights(meadow, 0.95, [0.5; GROUND_LAYERS], 0.35);
        assert!(half[ROCK] > 0.0 && half[MEADOW] > 0.0);
        assert!((half.iter().sum::<f32>() - 1.0).abs() < 1e-5);
    }

    /// Height blend: a 55 / 45 mix becomes mostly one material where its
    /// noise is high, the other where the other's is – patches, not a smear.
    #[test]
    fn noise_turns_mixes_into_patches() {
        let farm = class_weights(LandClass::Farmland);
        let mut n = [0.5; GROUND_LAYERS];
        n[FARMLAND] = 1.0;
        n[MEADOW] = 0.0;
        let a = blend_weights(farm, 0.0, n, 0.35);
        assert!(a[FARMLAND] > 0.95, "{a:?}");
        n[FARMLAND] = 0.0;
        n[MEADOW] = 1.0;
        let b = blend_weights(farm, 0.0, n, 0.35);
        assert!(b[MEADOW] > 0.95, "{b:?}");
        // Equal noise keeps a soft mix.
        let c = blend_weights(farm, 0.0, [0.5; GROUND_LAYERS], 0.35);
        assert!(c[FARMLAND] > 0.5 && c[MEADOW] > 0.2, "{c:?}");
    }

    fn decode(a: &[u8; 4], b: &[u8; 4]) -> [f32; GROUND_LAYERS] {
        let mut w = [0.0; GROUND_LAYERS];
        for i in 0..4 {
            w[i] = f32::from(a[i]) / 255.0;
            w[i + 4] = f32::from(b[i]) / 255.0;
        }
        w[WETLAND] = (1.0 - w.iter().sum::<f32>()).max(0.0);
        w
    }

    /// Border smoothing: corners inside a class are pure, corners on a
    /// border are the mean of the cells around them; the weights at a
    /// tile's edge only depend on the cells on both sides, so the
    /// neighbouring tile has the same values there (no seam).
    #[test]
    fn splat_corners_smooth_borders_and_match_neighbours() {
        let cells = 8usize;
        // Global classes: forest for x < 4 cells (of the first tile),
        // meadow beyond; tile A covers columns 0..8, tile B 8..16.
        let global = |gc: i64, _gr: i64| {
            if gc < 4 {
                LandClass::Forest
            } else {
                LandClass::Meadow
            }
        };
        let tile = |x0: i64| {
            move |c: i64, r: i64| (r >= -1 && r <= cells as i64).then(|| global(x0 + c, r))
        };
        let mix = default_mix();
        let (a0, b0) = splat_corners(cells, &mix, tile(0));
        let (a1, b1) = splat_corners(cells, &mix, tile(cells as i64));
        let n = cells + 1;
        let w =
            |a: &[[u8; 4]], b: &[[u8; 4]], c: usize, r: usize| decode(&a[r * n + c], &b[r * n + c]);
        // Pure inside, a 50/50 corner on the border (column 4).
        assert!((w(&a0, &b0, 1, 3)[FOREST_FLOOR] - 0.6).abs() < 0.01);
        assert_eq!(w(&a0, &b0, 6, 3)[MEADOW], 1.0);
        let border = w(&a0, &b0, 4, 3);
        assert!((border[FOREST_FLOOR] - 0.3).abs() < 0.01, "{border:?}");
        assert!((border[MEADOW] - 0.5).abs() < 0.01);
        // Shared edge: column 8 of A = column 0 of B.
        for r in 0..n {
            assert_eq!(a0[r * n + cells], a1[r * n]);
            assert_eq!(b0[r * n + cells], b1[r * n]);
        }
        // Weights sum to 1 (wetland is the rest).
        for i in 0..a0.len() {
            let s: f32 = decode(&a0[i], &b0[i]).iter().sum();
            assert!((s - 1.0).abs() < 0.02);
        }
        // Without neighbours the edge repeats the tile's own cells.
        let (lone, _) = splat_corners(cells, &mix, |c, r| {
            (c >= 0 && r >= 0 && c < cells as i64 && r < cells as i64).then_some(LandClass::Rock)
        });
        assert_eq!(lone[0][ROCK], 255);
    }

    #[test]
    fn the_far_palette_is_the_material_mix_and_the_tint_hook_is_neutral() {
        let mut means = [[0.1, 0.1, 0.1]; GROUND_LAYERS];
        means[MEADOW] = [0.1, 0.3, 0.05];
        means[FARMLAND] = [0.3, 0.2, 0.1];
        let p = class_palette(&means, &default_mix(), |_| [1.0; 3]);
        assert_eq!(p.len(), 17);
        let meadow = p.iter().find(|(c, _)| *c == LandClass::Meadow).unwrap().1;
        let want = Color::linear_rgb(0.1, 0.3, 0.05).to_srgba();
        assert!((meadow[1] - want.green).abs() < 1e-5);
        let tinted = class_palette(&means, &default_mix(), |c| {
            if c == LandClass::Meadow {
                [0.5, 1.0, 1.0]
            } else {
                [1.0; 3]
            }
        });
        let m2 = tinted
            .iter()
            .find(|(c, _)| *c == LandClass::Meadow)
            .unwrap()
            .1;
        assert!(m2[0] < meadow[0] && (m2[1] - meadow[1]).abs() < 1e-6);
        // Forests are shaded.
        // Forest: the 0.1 grey of its materials, darkened by the canopy.
        let forest = p.iter().find(|(c, _)| *c == LandClass::Forest).unwrap().1;
        let plain = Color::linear_rgb(0.1, 0.1, 0.1).to_srgba().red;
        let shaded = Color::linear_rgb(
            0.1 * canopy_shade(class_weights(LandClass::Forest)[FOREST_FLOOR]),
            0.0,
            0.0,
        )
        .to_srgba()
        .red;
        assert!((forest[0] - shaded).abs() < 1e-4 && forest[0] < plain);
        assert!(canopy_shade(1.0) < 0.7 && canopy_shade(0.0) == 1.0);
        // Defaults: neutral tint, fade after the near tiles, untextured.
        let look = TerrainLook::default();
        assert!(!look.textured());
        assert!(look.material_tint.iter().all(|t| *t == Vec4::ONE));
        let (a, b) = look.fade();
        assert!(a > 50.0 && b > a && b < 1000.0);
        let mut l = look;
        l.set_size(5, 1.5);
        assert_eq!(l.size(5), 1.5);
    }
}

crate::terrain_shadowed!(GroundExtension);
