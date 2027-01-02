//! The house material (spec §14 Phase 8 T4): one shared material for all
//! building meshes (`houses`) – the library's building layers as texture
//! arrays (when loaded), the window styles of `assets/building-styles.toml`
//! and the night factor that lights the windows (`building.wesl`).

use bevy::asset::{AssetPath, embedded_asset, embedded_path};
use bevy::pbr::{ExtendedMaterial, MaterialExtension, MaterialPlugin};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, ShaderType};
use bevy::shader::ShaderRef;

use ocw_assets::joinery::DOOR_BARE;

use crate::house_style::{BuildingStyles, LAYERS, Layer, MAX_WINDOW_STYLES};
use crate::materials::MaterialLibrary;
use crate::world_globals::WithGlobals;

pub type BuildingMaterial = ExtendedMaterial<StandardMaterial, WithGlobals<BuildingExtension>>;

/// Uniform of `building.wesl`.
#[derive(Debug, Clone, Copy, PartialEq, Reflect, ShaderType)]
pub struct BuildingLook {
    /// x: textured; y, z: texture fade start, end (m); w: normal strength.
    pub mode: Vec4,
    /// x, y: window fade start, end (m); z: night (0–1); w: lit window
    /// brightness.
    pub facade: Vec4,
    /// Repeat sizes (m) of the 16 layers.
    pub sizes: [Vec4; 4],
    /// Mean albedo per layer (linear).
    pub means: [Vec4; 16],
    /// Four vectors per window style.
    pub windows: [Vec4; 64],
    /// x: the layer of the shutters' sheet in the arrays, the doors' is the
    /// next; 0: no sheets, plain shutters and doors.
    pub joinery: Vec4,
    /// What glass and steel add to each door's mean colour
    /// (`ocw_assets::joinery::DOOR_BARE`).
    pub door_bare: [Vec4; 2],
}

/// Distances (m) over which the textures and the windows fade out.
pub const TEXTURE_FADE_M: [f32; 2] = [90.0, 320.0];
pub const WINDOW_FADE_M: [f32; 2] = [420.0, 900.0];
/// Emissive brightness of the brightest lit window (physical units, scaled
/// by the camera's exposure like the sky; [`window_light`] dims each
/// window below it). 60 with every window the same warm white read as
/// harsh white panes (spec §14 Phase 9, 9I-S2).
pub const LIT_WINDOW: f32 = 26.0;

fn pcg(v: u32) -> u32 {
    let s = v.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let w = ((s >> ((s >> 28) + 4)) ^ s).wrapping_mul(277_803_737);
    (w >> 22) ^ w
}

fn unit(v: u32) -> f32 {
    (v >> 8) as f32 / 16_777_216.0
}

/// The share of lit windows of the building with light seed `seed` at
/// night (`houses::Paint::light_seed`): about one in eight buildings is
/// dark, the others light 12–52 % of their windows.
pub fn lit_share(seed: u32) -> f32 {
    let b = unit(pcg(seed.wrapping_mul(3).wrapping_add(1)));
    if b < 0.12 {
        0.0
    } else {
        0.12 + 0.4 * (b - 0.12) / 0.88
    }
}

/// The light behind window `(cell, storey)` of the building with light
/// seed `seed` at night (the twin of `building.wesl`'s `window_light`,
/// the same integer hash): linear rgb × relative brightness (0.3–1 of
/// [`LIT_WINDOW`]), `None` when the room is dark. Mostly warm incandescent
/// light, some warm white, a few cool LED / TV rooms – never white.
pub fn window_light(seed: u32, cell: i32, storey: i32) -> Option<[f32; 3]> {
    let share = lit_share(seed);
    let key = pcg(seed
        ^ pcg(
            (cell as u32).wrapping_mul(2_654_435_761) ^ pcg((storey as u32).wrapping_add(40_503))
        ));
    if unit(key) >= share {
        return None;
    }
    let hue = unit(pcg(key ^ 0x9E37_79B9));
    let c = if hue >= 0.86 {
        [0.62, 0.74, 1.0]
    } else if hue >= 0.62 {
        [1.0, 0.74, 0.5]
    } else {
        [1.0, 0.56, 0.26]
    };
    let k = 0.3 + 0.7 * unit(pcg(key ^ 0x85EB_CA6B));
    Some(c.map(|v| v * k))
}

/// Whether the shutters of window `(cell, storey)` are closed (the twin of
/// `building.wesl`'s `shutters_closed`): on four houses of ten a few, about
/// one window in twenty in all. No light shows behind them.
pub fn shutters_closed(seed: u32, cell: i32, storey: i32) -> bool {
    let b = unit(pcg(seed.wrapping_mul(5).wrapping_add(3)));
    let key = pcg(seed
        ^ pcg((cell as u32).wrapping_mul(2_246_822_519) ^ pcg((storey as u32).wrapping_add(9973))));
    b < 0.4 && unit(key) < 0.05 + 0.3 * b
}

impl BuildingLook {
    /// The look without textures: the layers' fallback colours, the
    /// window styles of `styles`.
    pub fn new(styles: &BuildingStyles) -> Self {
        let mut means = [Vec4::ONE; 16];
        for l in Layer::TEXTURED.into_iter().chain([Layer::Glass]) {
            let c = l.fallback_colour();
            means[l as usize] = Vec4::new(c[0], c[1], c[2], 1.0);
        }
        let mut windows = [Vec4::ZERO; 64];
        for (i, w) in styles.windows.iter().take(MAX_WINDOW_STYLES).enumerate() {
            let flags = f32::from(u8::from(w.shutters.is_some()) | (u8::from(w.shopfront) << 1));
            let sh = w.shutters.unwrap_or(w.frame);
            windows[i * 4] = Vec4::new(w.bay_m, w.width_m, w.height_m, w.sill_m);
            windows[i * 4 + 1] = Vec4::new(w.frame[0], w.frame[1], w.frame[2], flags);
            windows[i * 4 + 2] = Vec4::new(sh[0], sh[1], sh[2], w.door_width_m);
            windows[i * 4 + 3] = Vec4::new(w.door[0], w.door[1], w.door[2], w.door_height_m);
        }
        Self {
            mode: Vec4::new(0.0, TEXTURE_FADE_M[0], TEXTURE_FADE_M[1], 0.8),
            facade: Vec4::new(WINDOW_FADE_M[0], WINDOW_FADE_M[1], 0.0, LIT_WINDOW),
            sizes: [Vec4::splat(2.0); 4],
            means,
            windows,
            joinery: Vec4::ZERO,
            door_bare: std::array::from_fn(|i| Vec4::from_slice(&DOOR_BARE[4 * i..4 * i + 4])),
        }
    }

    /// With the library's building layers: textured, their sizes and means.
    pub fn with_library(mut self, lib: &MaterialLibrary) -> Self {
        if let Some(b) = &lib.buildings {
            self.mode.x = if b.maps.is_some() { 1.0 } else { 0.0 };
            let sheets = b.maps.is_some() && b.sheets;
            self.joinery.x = if sheets { LAYERS as f32 } else { 0.0 };
            for i in 0..LAYERS {
                self.sizes[i / 4][i % 4] = b.sizes[i];
                let m = b.means[i];
                self.means[i] = Vec4::new(m[0], m[1], m[2], 1.0);
            }
        }
        self
    }

    pub fn set_night(&mut self, night: f32) {
        self.facade.z = night.clamp(0.0, 1.0);
    }
}

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub struct BuildingExtension {
    #[uniform(100)]
    pub look: BuildingLook,
    #[texture(101, dimension = "2d_array")]
    #[sampler(102)]
    pub albedo: Option<Handle<Image>>,
    #[texture(103, dimension = "2d_array")]
    pub normal: Option<Handle<Image>>,
    /// The mountains' shadow (`terrain_shadow`, bindings 121 – 122; its
    /// transform is in [`crate::world_globals`]).
    #[texture(121)]
    #[sampler(122)]
    pub terrain_shadow_map: Option<Handle<Image>>,
}

impl BuildingExtension {
    pub fn new(styles: &BuildingStyles, lib: Option<&MaterialLibrary>) -> Self {
        let mut ext = Self {
            look: BuildingLook::new(styles),
            albedo: None,
            normal: None,
            terrain_shadow_map: None,
        };
        if let Some(l) = lib {
            ext.set_library(l);
        }
        ext
    }

    /// Takes the library's layers and its textures as they are now; the
    /// weather, the season and the shadow stay.
    pub fn set_library(&mut self, lib: &MaterialLibrary) {
        self.look = self.look.with_library(lib);
        let maps = lib.buildings.as_ref().and_then(|b| b.maps.as_ref());
        self.albedo = maps.map(|m| m.albedo.clone());
        self.normal = maps.map(|m| m.normal.clone());
    }
}

impl MaterialExtension for BuildingExtension {
    /// The Earth's curvature (spec 4.7.4 Q12).
    fn vertex_shader() -> ShaderRef {
        crate::lod_blend::curved_vertex(crate::switches::plain_arrays())
    }

    fn fragment_shader() -> ShaderRef {
        // The bisect switch (10G): Bevy's standard shader.
        crate::switches::shader_or_default(
            crate::switches::plain_arrays(),
            ShaderRef::Path(
                AssetPath::from_path_buf(embedded_path!("building.wesl")).with_source("embedded"),
            ),
        )
    }
}

/// The shared house material and whether it has the library's textures.
#[derive(Resource)]
pub struct HouseMaterial {
    pub handle: Handle<BuildingMaterial>,
    pub textured: bool,
    pub night: f32,
}

/// The night factor that lights windows: 0 in daylight, 1 from the end of
/// civil twilight (sun 6° below the horizon), by the sun's elevation.
pub fn night_factor(sun_elevation_deg: f64) -> f32 {
    let t = ((2.0 - sun_elevation_deg) / 8.0).clamp(0.0, 1.0) as f32;
    t * t * (3.0 - 2.0 * t)
}

pub struct BuildingMaterialPlugin;

impl Plugin for BuildingMaterialPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "building.wesl");
        app.add_plugins(MaterialPlugin::<BuildingMaterial>::default())
            .add_systems(Update, sync_house_material);
    }
}

/// Makes the shared material, gives it the library's textures once they
/// are loaded, and lights the windows at night (changed only when the
/// night factor moves by 2 %: a changed material is uploaded again).
pub(crate) fn sync_house_material(
    mut commands: Commands,
    house: Option<ResMut<HouseMaterial>>,
    library: Option<Res<MaterialLibrary>>,
    view: Option<Res<crate::RideView>>,
    mut materials: ResMut<Assets<BuildingMaterial>>,
) {
    let styles = &*crate::house_style::STYLES;
    let night = view
        .as_deref()
        .and_then(|v| v.sky.as_ref())
        .map_or(0.0, |s| night_factor(s.sky.sun.elevation_deg));
    let textured = library
        .as_deref()
        .and_then(|l| l.buildings.as_ref())
        .is_some_and(|b| b.maps.is_some());
    let Some(mut house) = house else {
        let mut ext = BuildingExtension::new(styles, library.as_deref());
        ext.look.set_night(night);
        let handle = materials.add(BuildingMaterial {
            base: StandardMaterial {
                base_color: Color::WHITE,
                perceptual_roughness: 0.9,
                ..default()
            },
            extension: ext.into(),
        });
        commands.insert_resource(HouseMaterial {
            handle,
            textured,
            night,
        });
        return;
    };
    // The library came, or its textures came or went.
    let changed = library.as_ref().is_some_and(|l| l.is_changed());
    if changed || house.textured != textured || (house.night - night).abs() > 0.02 {
        if let Some(mut m) = materials.get_mut(&house.handle) {
            if changed && let Some(lib) = library.as_deref() {
                m.extension.set_library(lib);
            }
            m.extension.look.set_night(night);
        }
        house.textured = textured;
        house.night = night;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn look_holds_every_window_style_and_layer() {
        let styles = &*crate::house_style::STYLES;
        let l = BuildingLook::new(styles);
        assert_eq!(l.mode.x, 0.0, "untextured without a library");
        assert!(l.mode.y < l.mode.z && l.facade.x < l.facade.y);
        // The garage style: no window, a 2.5 m door.
        let g = styles
            .windows
            .iter()
            .position(|w| w.id == "garage")
            .unwrap();
        assert_eq!(l.windows[g * 4].y, 0.0);
        assert_eq!(l.windows[g * 4 + 2].w, 2.5);
        // Shutter and shop-front flags.
        let a = styles
            .windows
            .iter()
            .position(|w| w.id == "alpine")
            .unwrap();
        assert_eq!(l.windows[a * 4 + 1].w, 1.0);
        let s = styles.windows.iter().position(|w| w.id == "shop").unwrap();
        assert_eq!(l.windows[s * 4 + 1].w, 2.0);
        // Glass has its colour in the means (no texture).
        assert!(l.means[Layer::Glass as usize].x < 0.1);
    }

    /// A frame must leave a usable pane even on the smallest house.
    /// From the side a person sees the edge of the opening nearer the
    /// eye hide the frame. Test the actual catalogue and shader dimensions.
    #[test]
    fn casements_fit_and_the_reveal_offsets_in_the_view_direction() {
        let src = include_str!("joinery.wesl");
        let metres = |name: &str| {
            let prefix = format!("const {name}: f32 = ");
            src.lines()
                .find_map(|s| s.strip_prefix(&prefix))
                .unwrap()
                .trim_end_matches(';')
                .parse::<f32>()
                .unwrap()
        };
        let (recess, sash) = (metres("RECESS"), metres("SASH"));
        let (bar, pitch) = (metres("MULLION"), metres("PITCH"));
        assert!(bar > 0.0 && bar < sash && sash < recess);
        let styles = &*crate::house_style::STYLES;
        let look = BuildingLook::new(styles);
        let mut counts = Vec::new();
        for (i, w) in styles.windows.iter().enumerate() {
            let opening = look.windows[4 * i];
            let (width, height) = (opening.y, opening.z);
            if width <= 0.0 {
                continue;
            }
            let n = (width / pitch + 0.85).floor().clamp(1.0, 5.0);
            counts.push(n as u32);
            assert!(width / n - 2.0 * sash > 0.25, "{}", w.id);
            assert!(height * 0.5 > sash + bar, "{}", w.id);
            assert!(width + 0.13 < opening.x, "sill of {}", w.id);
            // Looking across the opening, see the far reveal and a pane
            // by the near edge. Even a narrow window has glass in the middle.
            let half = 0.5 * width;
            let at = |x: f32, tangent: f32| (x - recess * tangent).abs();
            for side in [-1.0, 1.0] {
                assert!(at(-side * half, side) > half);
                assert!(at(side * half, side) < half - sash);
                assert!(at(0.0, side) < half - sash);
            }
        }
        assert!(counts.contains(&1) && counts.contains(&2) && counts.iter().any(|&n| n >= 3));
    }

    /// Regression (spec §14 Phase 9, 9I-S2): lit windows were all the same
    /// harsh warm white at 60; now per building a share of them, warm and
    /// varied, dimmer, some buildings dark – deterministic.
    #[test]
    fn lit_windows_are_warm_varied_and_deterministic() {
        let (mut lit, mut total, mut dark_buildings) = (0, 0, 0);
        let (mut warm, mut cool) = (0, 0);
        let mut bright = (f32::MAX, f32::MIN);
        for seed in 0..800u32 {
            let mut any = false;
            for storey in 0..4 {
                for cell in 0..6 {
                    total += 1;
                    let Some(c) = window_light(seed, cell, storey) else {
                        continue;
                    };
                    assert_eq!(window_light(seed, cell, storey), Some(c), "deterministic");
                    any = true;
                    lit += 1;
                    let max = c[0].max(c[1]).max(c[2]);
                    let min = c[0].min(c[1]).min(c[2]);
                    assert!(min < 0.8 * max, "never white: {c:?}");
                    if c[0] > c[2] {
                        warm += 1;
                    } else {
                        cool += 1;
                    }
                    bright = (bright.0.min(max), bright.1.max(max));
                }
            }
            if lit_share(seed) == 0.0 {
                assert!(!any);
                dark_buildings += 1;
            }
        }
        let share = lit as f32 / total as f32;
        assert!((0.2..0.4).contains(&share), "{share}");
        assert!((60..140).contains(&dark_buildings), "{dark_buildings}");
        assert!(warm > 3 * cool && cool > 0, "{warm} warm, {cool} cool");
        assert!(bright.0 < 0.4 && bright.1 > 0.95, "{bright:?}");
        // Neighbouring windows differ (not whole floors at once).
        let row: Vec<bool> = (0..40).map(|c| window_light(7, c, 1).is_some()).collect();
        assert!(row.iter().any(|l| *l) && row.iter().any(|l| !*l), "{row:?}");
    }

    /// Some houses have a few shutters closed, most have none; the pattern
    /// is the house's own.
    #[test]
    fn a_few_shutters_are_closed_on_some_houses() {
        let (mut closed, mut total, mut open_houses) = (0, 0, 0);
        for seed in 0..1000u32 {
            let shut = |s| (0..3).flat_map(move |f| (0..8).map(move |c| shutters_closed(s, c, f)));
            let n = shut(seed).filter(|c| *c).count();
            assert!(shut(seed).eq(shut(seed)));
            assert!(n <= 12, "house {seed}: {n} of 24");
            open_houses += usize::from(n == 0);
            closed += n;
            total += 24;
        }
        let share = closed as f64 / f64::from(total);
        assert!((0.035..0.055).contains(&share), "{share}");
        assert!((600..720).contains(&open_houses), "{open_houses}");
    }

    /// The shader's numbers are the sheets' (`ocw_assets::joinery`), the
    /// kinds are their cells, and behind a closed shutter no light shows.
    #[test]
    fn the_shader_reads_the_sheets_as_they_are_drawn() {
        use crate::house_style::{DoorKind, ShutterKind};
        use ocw_assets::joinery as j;
        for k in ShutterKind::ALL {
            assert_eq!(j::SHUTTERS[k as usize - 1], k.name());
        }
        for k in &DoorKind::ALL[1..] {
            assert_eq!(j::DOORS[*k as usize - 1], k.name());
        }
        let wesl = include_str!("joinery.wesl");
        for line in [
            format!("const COLUMNS: u32 = {}u;", j::COLUMNS),
            format!("const ROWS: u32 = {}u;", j::ROWS),
            format!("const GUTTER: f32 = {};", j::GUTTER),
            format!("const NEUTRAL: f32 = {};", j::NEUTRAL),
            format!("const PAINT_LEAST: f32 = {};", j::PAINT_LEAST),
            format!(
                "const BARE: vec2<f32> = vec2<f32>({}, {});",
                j::BARE[0],
                j::BARE[1]
            ),
        ] {
            assert!(wesl.contains(&line), "{line}");
        }
        assert!(!wesl.contains("@binding") && !wesl.contains("textureSample"));
        let house = include_str!("building.wesl");
        let closed = house.find("if closed {").unwrap();
        let dark = house[closed..].find("glass = 0.0;").unwrap();
        let light = house[closed..].find("emissive = light").unwrap();
        assert!(dark < light);
        // Beside a front door hangs no shutter of a window behind it.
        assert!(house.contains("} else if in_door_bay {"));
        // No binding more than before: the browser's WebGL 2 has none left.
        assert_eq!(house.matches("@binding(").count(), 4);
    }

    /// The sheets are two layers after the building materials; a library of
    /// before them, or none at all, draws plain shutters and doors.
    #[test]
    fn without_the_sheets_shutters_and_doors_stay_plain() {
        use crate::materials::{Maps, MaterialLibrary};
        use ocw_assets::joinery::SHEET_IDS;
        use ocw_assets::materials::{MaterialManifest, SHIPPED};
        let styles = &*crate::house_style::STYLES;
        assert_eq!(BuildingLook::new(styles).joinery.x, 0.0);
        let mut manifest = MaterialManifest::parse(SHIPPED).unwrap();
        let layer = |m: &MaterialManifest, maps: bool| {
            let mut lib = MaterialLibrary::look_only(m, |m| m.mean.unwrap()).unwrap();
            lib.buildings.as_mut().unwrap().maps = maps.then(|| Maps {
                albedo: Handle::default(),
                normal: Handle::default(),
            });
            let look = BuildingLook::new(styles).with_library(&lib);
            (look.mode.x, look.joinery.x)
        };
        assert_eq!(layer(&manifest, true), (1.0, LAYERS as f32));
        assert_eq!(layer(&manifest, false), (0.0, 0.0));
        let pack = ocw_assets::web_set::packs(&manifest)
            .into_iter()
            .find(|p| p.id == ocw_assets::web_set::BUILDING_PACK)
            .unwrap();
        assert_eq!(pack.materials[LAYERS..], SHEET_IDS);
        manifest
            .materials
            .retain(|m| !SHEET_IDS.contains(&m.id.as_str()));
        assert_eq!(layer(&manifest, true), (1.0, 0.0));
    }

    #[test]
    fn windows_light_up_after_sunset() {
        assert_eq!(night_factor(30.0), 0.0);
        assert_eq!(night_factor(2.0), 0.0);
        assert!(night_factor(-2.0) > 0.3 && night_factor(-2.0) < 0.7);
        assert_eq!(night_factor(-6.0), 1.0);
        assert_eq!(night_factor(-40.0), 1.0);
    }
}

crate::terrain_shadowed!(BuildingExtension);
