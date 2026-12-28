//! Render quality presets (spec §14 Phase 10 B7): Low, Medium and High,
//! one set of numbers per level for what costs the GPU most – the sun's
//! shadow maps and cascades, MSAA, the view distance, how far trees are
//! drawn, the houses' levels of detail, the weather's particles and (in
//! the browser) the pixel ratio of the canvas, and how much road damage
//! is drawn (`crate::road_material::sync_damage`).
//!
//! **High is what the renderer always drew** (the desktop's look, the
//! WebGPU build's): with High nothing changes. Medium and Low are cheaper
//! for weaker GPUs, WebGL 2 and phones. Which level runs is the app's
//! choice (`display.quality`, `auto` by GPU API and device:
//! `ocw_client::quality`); the renderer only applies [`RenderQuality`].
//!
//! What a level changes applies at once ([`apply_quality`]): the shadow
//! map and cascades, MSAA, particles, the view distance, and the
//! visibility ranges of the trees and houses already loaded.

use bevy::camera::primitives::Aabb;
use bevy::camera::visibility::{NoAutoAabb, VisibilityRange};
use bevy::light::{CascadeShadowConfig, CascadeShadowConfigBuilder, DirectionalLightShadowMap};
use bevy::prelude::*;
use bevy::render::view::Msaa;

use crate::camera::FollowCamera;
use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};

/// A quality level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub enum QualityLevel {
    Low,
    Medium,
    /// The renderer's own look (the default).
    #[default]
    High,
    /// The Oculus Quest 1 in WebXR (spec §14 Phase 14, 14I W3): Low and
    /// less – a shorter view, smaller shadows, fewer trees, houses,
    /// particles and riders drawn – for two eyes at 72 Hz on a
    /// Snapdragon 835 (the layer's render scale and foveation go with it:
    /// `ocw_client::quality::XrLayer`). Chosen by `auto` in an immersive
    /// session on a Quest 1; not on the flat screen's ladder
    /// ([`Self::ALL`]).
    Quest1,
    /// A VR headset (spec §14 Phase 11, X1): two eyes at the headset's
    /// rate (72 Hz on the Oculus Quest 1, 13.9 ms for both views) – fewer
    /// shadows, a shorter view and fewer trees, MSAA kept (no TAA smear
    /// in VR). Not in [`Self::ALL`] (the flat screen's ladder).
    Vr,
    /// A standalone headset in its own browser (spec 14 Phase 14, 14I
    /// *The headset level*; the Quest 3's rides of 2026-12-09 and
    /// 2026-12-11 drew about 4 – 5 fps with Low: 1,300 draw calls and
    /// 4 – 6 M triangles a frame, 2.8 M of them roads): below `quest1` –
    /// no shadow maps at all, no far trees (the near models only, to
    /// [`crate::vegetation::NEAR_FADE_M`]), a 2.4 km view (the 3 × 3 near
    /// tiles), the roads in full only within [`HEADSET_ROAD_NEAR_M`] and
    /// simplified beyond (`crate::road_far`), no ground detail,
    /// at most [`HEADSET_MAX_RIDERS`] other riders – for two eyes at 72 Hz
    /// with the browser's overhead (WebGL 2 on a mobile GPU). Chosen by
    /// `auto` in an immersive session on the Quest 2 / 3 / Pro, a Pico or
    /// any other mobile headset (`ocw_client::quality::resolve_xr`); its
    /// word is `headset` (`standalone`, its name before v9.24, is still
    /// read); not on the flat screen's ladder.
    Headset,
}

impl QualityLevel {
    /// The ladder of the flat screen, cheapest first.
    pub const ALL: [Self; 3] = [Self::Low, Self::Medium, Self::High];
    /// Every level by name (the console's and the setting's words).
    pub const NAMED: [Self; 6] = [
        Self::Low,
        Self::Medium,
        Self::High,
        Self::Quest1,
        Self::Vr,
        Self::Headset,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Quest1 => "quest1",
            Self::Vr => "vr",
            Self::Headset => "headset",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            // The headset level's name before v9.24 (settings and links
            // kept from then).
            "standalone" => Some(Self::Headset),
            w => Self::NAMED.into_iter().find(|l| l.name() == w),
        }
    }

    /// A level of its own for headsets (not on the flat screen's ladder).
    pub fn is_headset_level(self) -> bool {
        !Self::ALL.contains(&self)
    }
}

impl std::fmt::Display for QualityLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// The other riders the `headset` level draws.
pub const HEADSET_MAX_RIDERS: usize = 4;

/// No level draws a simplified road nearer to the camera than this (m): the
/// road being ridden and everything a rider reads on it is the full one.
pub const ROAD_FAR_LEAST_M: f32 = 290.0;

/// The `headset` level draws a tile's roads in full only while the
/// middle of its roads is nearer than this (m), simplified beyond
/// (`crate::road_far`): more than half a tile's diagonal, so the
/// tile under the rider always has its full roads.
pub const HEADSET_ROAD_NEAR_M: f32 = 1_100.0;

/// The other riders the `quest1` level draws (14I W3).
pub const QUEST1_MAX_RIDERS: usize = 8;

/// Shadow cascades per light the renderer can draw: Bevy's limit of this
/// build (1 on WebGL 2, 4 elsewhere).
pub const MAX_CASCADES: usize = bevy::pbr::MAX_CASCADES_PER_LIGHT;

/// The numbers of a level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QualityPreset {
    pub level: QualityLevel,
    /// Width and height of each shadow cascade's map (texels).
    pub shadow_map_px: usize,
    /// Shadow cascades of the sun (at most [`MAX_CASCADES`] are drawn).
    pub shadow_cascades: usize,
    /// How far the sun's shadows reach (m).
    pub shadow_distance_m: f32,
    /// The first cascade's far bound (m).
    pub first_cascade_m: f32,
    /// MSAA samples (1: off).
    pub msaa_samples: u32,
    /// The view distance (m): the far plane, with fog before it; `None`:
    /// as far as the world reaches.
    pub view_m: Option<f32>,
    /// How far a tile's trees are drawn (m from the tile's centre);
    /// beyond, the ground's forest colour stands in. `None`: while the
    /// tile is loaded.
    pub tree_view_m: Option<f32>,
    /// The houses' level-of-detail distances, scaled (1: as built).
    pub house_lod_scale: f32,
    /// The share of the weather's particle budget.
    pub particle_share: f32,
    /// The canvas' largest pixel ratio (browser only; `None`: the
    /// device's own). A phone at 3 device pixels per CSS pixel draws a
    /// ninth of the pixels at 1.
    pub max_pixel_ratio: Option<f32>,
    /// The share of the road damage drawn (cracks, patches, potholes;
    /// `ocw_world::road_wear::wear_density`); above 0.6 with the alligator
    /// crack pattern.
    pub road_damage_share: f32,
    /// How far the road damage is drawn (m).
    pub road_damage_m: f32,
    /// The share of the near-field ground detail drawn (spec §4.6.2,
    /// `ground_detail`: stones, dirt, tufts, leaves beside the roads; 0
    /// none, 1 all).
    pub ground_detail: f32,
    /// … up to this distance from the camera (m), faded out before it.
    pub ground_detail_m: f32,
    /// The other riders drawn at most: the nearest along the road (`None`:
    /// all; the own rider and the ghost always; `crate::riders`).
    pub max_riders: Option<usize>,
    /// The other riders whose bike lamps are real light sources – a front
    /// spot light on the road and a small red rear light, no shadows – at
    /// most: the nearest within [`crate::sky::RIDER_LIGHT_RANGE_M`] of the
    /// camera (the own rider's always are). Everyone else's lamps are
    /// glowing lenses, halos and a drawn light pool on the road (spec 14
    /// Phase 9, 9I-S2 *Bike lights*: the light budget).
    pub rider_lights: usize,
    /// The bikes that show their close level at most, the own bike among
    /// them: the nearest within [`crate::bike_level::CLOSE_M`] of the
    /// camera (spec 14 Phase 15, *Realistic bikes*; 1: the own bike
    /// alone).
    pub close_bikes: usize,
    /// The sun's (and moon's) shadow maps are drawn (`false`: no shadow
    /// pass at all – the `headset` level; the mountains' shadows from the
    /// height field stay, `terrain_shadow`).
    pub sun_shadows: bool,
    /// A tile's roads are drawn in full only within this distance of the
    /// camera (m, to the middle of the tile's roads), simplified beyond
    /// ([`crate::road_far`]); `None`: in full everywhere. Half a tile's
    /// diagonal (707 m) less is the nearest a simplified road can be: always
    /// more than [`ROAD_FAR_LEAST_M`].
    pub road_near_m: Option<f32>,
    /// The close level of the plants (spec 4.6.1 *Close plant models*,
    /// T2): the detailed models of `artwork/3dmodels/flora/close/` drawn
    /// in place of the basic ones near the camera (`None`: off). Desktop
    /// only ([`close_plants_for`]: never in the browser).
    pub close_plants: Option<ClosePlantLevel>,
    /// The small plants beside the road are drawn as real plants up to this
    /// far from the camera (m; spec 4.6.2 *Real plants near the camera*;
    /// 0: never). Desktop only ([`ground_plants_on`]).
    pub ground_plants_m: f32,
    /// Bark pictures on trunks and branches near the camera
    /// ([`crate::bark`]; never in the browser).
    pub bark: bool,
    /// Leaf and needle patterns on the tree crowns ([`crate::crowns`]):
    /// where they fade to the plain colour (from, to; m); `None`: plain.
    /// Low draws them in the browser only ([`crown_fade_on`]).
    pub crown_pattern: Option<[f32; 2]>,
    /// … with the slow change of light over the crowns' flat sides
    /// (`crown.wesl`'s `clump`): in a dense forest at 1080p it costs a weak
    /// card as much as all the rest of the pattern.
    pub crown_waves: bool,
}

/// The crowns' patterns on High, on Medium, and on a phone.
pub const CROWN_FADE_M: [f32; 2] = [110.0, 250.0];
pub const CROWN_FADE_MEDIUM_M: [f32; 2] = [60.0, 150.0];
pub const CROWN_FADE_PHONE_M: [f32; 2] = [40.0, 100.0];

/// Where `preset` fades the crowns' patterns out in the `browser` or on the
/// desktop. Phones and WebGL 2 run on Low in the browser and draw them; the
/// desktop's Low is for the weakest cards and stays plain.
pub fn crown_fade_on(preset: &QualityPreset, browser: bool) -> Option<[f32; 2]> {
    if preset.level == QualityLevel::Low && !browser {
        None
    } else {
        preset.crown_pattern
    }
}

/// How the close plant models are drawn (spec 4.6.1, Q2 and T2): up to
/// `range_m` from the camera (to a tree's foot, across the ground), at
/// most the nearest `max_trees`, and their own shadows only within
/// `shadow_m` (the basic model casts beyond).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClosePlantLevel {
    pub range_m: f32,
    pub max_trees: usize,
    pub shadow_m: f32,
}

/// High's close level (Q2: 60 – 80 m, ~300 trees, shadows within ~40 m).
pub const CLOSE_PLANTS_HIGH: ClosePlantLevel = ClosePlantLevel {
    range_m: 70.0,
    max_trees: 300,
    shadow_m: 40.0,
};
/// Medium's: nearer, fewer.
pub const CLOSE_PLANTS_MEDIUM: ClosePlantLevel = ClosePlantLevel {
    range_m: 50.0,
    max_trees: 150,
    shadow_m: 25.0,
};

/// The close level `preset` draws on this build: the preset's on the
/// desktop, never in the browser (Q3: the close files are not in the
/// wasm build).
pub fn close_plants_for(preset: &QualityPreset) -> Option<ClosePlantLevel> {
    close_plants_on(preset, cfg!(target_arch = "wasm32"))
}

/// [`close_plants_for`] on the browser (`wasm`) or the desktop.
pub fn close_plants_on(preset: &QualityPreset, wasm: bool) -> Option<ClosePlantLevel> {
    if wasm { None } else { preset.close_plants }
}

/// How far (m) `preset` draws the real ground plants in the browser
/// (`wasm`: never, their files are not in that build) or on the desktop.
pub fn ground_plants_on(preset: &QualityPreset, wasm: bool) -> f32 {
    if wasm { 0.0 } else { preset.ground_plants_m }
}

impl QualityPreset {
    /// The numbers of `level`.
    pub const fn of(level: QualityLevel) -> Self {
        match level {
            // The look before the presets (world.rs, camera.rs).
            QualityLevel::High => Self {
                level,
                shadow_map_px: 4096,
                shadow_cascades: 4,
                shadow_distance_m: 250.0,
                first_cascade_m: 20.0,
                msaa_samples: 4,
                view_m: None,
                tree_view_m: None,
                house_lod_scale: 1.0,
                particle_share: 1.0,
                max_pixel_ratio: None,
                road_damage_share: 1.0,
                road_damage_m: 160.0,
                ground_detail: 1.0,
                ground_detail_m: 80.0,
                max_riders: None,
                rider_lights: 4,
                close_bikes: 3,
                sun_shadows: true,
                road_near_m: Some(2_000.0),
                close_plants: Some(CLOSE_PLANTS_HIGH),
                ground_plants_m: 15.0,
                bark: true,
                crown_pattern: Some(CROWN_FADE_M),
                crown_waves: true,
            },
            QualityLevel::Medium => Self {
                level,
                shadow_map_px: 2048,
                shadow_cascades: 3,
                shadow_distance_m: 180.0,
                first_cascade_m: 18.0,
                msaa_samples: 4,
                view_m: Some(30_000.0),
                tree_view_m: Some(3_000.0),
                house_lod_scale: 0.75,
                particle_share: 0.5,
                max_pixel_ratio: Some(2.0),
                road_damage_share: 0.8,
                road_damage_m: 110.0,
                ground_detail: 0.6,
                ground_detail_m: 55.0,
                max_riders: None,
                rider_lights: 3,
                close_bikes: 2,
                sun_shadows: true,
                road_near_m: Some(1_500.0),
                close_plants: Some(CLOSE_PLANTS_MEDIUM),
                ground_plants_m: 12.0,
                bark: true,
                crown_pattern: Some(CROWN_FADE_MEDIUM_M),
                crown_waves: false,
            },
            // VR (Phase 11): each eye costs about a flat frame, at 72–90 Hz.
            // One cascade over the near road (v4.70: every eye draws its own
            // cascades), **no MSAA** (v4.71, measured on Weela with the Quest
            // 1 over Link: MSAA 4× held the GPU at 36 fps, 2× at 50–62;
            // without it 68–72 – below 72 Link halves the rate to 36, which
            // reads as lag), the view and the trees between Medium and
            // Low. The same numbers suit the standalone Quest (Phase 14)
            // with its own render scale.
            QualityLevel::Vr => Self {
                level,
                shadow_map_px: 2048,
                shadow_cascades: 1,
                shadow_distance_m: 70.0,
                first_cascade_m: 70.0,
                msaa_samples: 1,
                view_m: Some(12_000.0),
                tree_view_m: Some(1_500.0),
                house_lod_scale: 0.6,
                particle_share: 0.35,
                max_pixel_ratio: None,
                // Between Medium and Low, like the rest (main's fields of
                // v5.x, set at the merge onto main).
                road_damage_share: 0.6,
                road_damage_m: 70.0,
                ground_detail: 0.35,
                ground_detail_m: 40.0,
                max_riders: None,
                rider_lights: 2,
                close_bikes: 1,
                sun_shadows: true,
                road_near_m: Some(1_100.0),
                close_plants: None,
                ground_plants_m: 0.0,
                bark: false,
                // (The PC in front of the headset; not measured yet.)
                crown_pattern: Some([60.0, 150.0]),
                crown_waves: true,
            },
            // WebGL 2 and phones: one cascade (WebGL 2 has no more) over
            // the rider's surroundings, no MSAA.
            QualityLevel::Low => Self {
                level,
                shadow_map_px: 2048,
                shadow_cascades: 1,
                shadow_distance_m: 70.0,
                first_cascade_m: 70.0,
                msaa_samples: 1,
                view_m: Some(8_000.0),
                tree_view_m: Some(1_200.0),
                house_lod_scale: 0.5,
                particle_share: 0.25,
                max_pixel_ratio: Some(1.0),
                road_damage_share: 0.55,
                road_damage_m: 60.0,
                ground_detail: 0.25,
                ground_detail_m: 35.0,
                max_riders: None,
                // WebGL 2 and phones: few lights per cluster.
                rider_lights: 2,
                close_bikes: 1,
                sun_shadows: true,
                road_near_m: Some(1_100.0),
                close_plants: None,
                ground_plants_m: 0.0,
                bark: false,
                crown_pattern: Some(CROWN_FADE_PHONE_M),
                crown_waves: true,
            },
            // The Quest 1 in WebXR (14I W3): Low's one cascade at half the
            // map over the nearest 40 m, no MSAA, half Low's view (4 km)
            // with the trees to 800 m (the render distance's least), the
            // houses' details nearer, few particles and little ground
            // detail, and at most 8 other riders.
            QualityLevel::Quest1 => Self {
                level,
                shadow_map_px: 1024,
                shadow_cascades: 1,
                shadow_distance_m: 40.0,
                first_cascade_m: 40.0,
                msaa_samples: 1,
                view_m: Some(4_000.0),
                tree_view_m: Some(800.0),
                house_lod_scale: 0.4,
                particle_share: 0.12,
                max_pixel_ratio: Some(1.0),
                road_damage_share: 0.3,
                road_damage_m: 35.0,
                ground_detail: 0.1,
                ground_detail_m: 20.0,
                max_riders: Some(QUEST1_MAX_RIDERS),
                rider_lights: 1,
                close_bikes: 1,
                sun_shadows: true,
                road_near_m: Some(1_000.0),
                close_plants: None,
                ground_plants_m: 0.0,
                bark: false,
                crown_pattern: None,
                crown_waves: true,
            },
            // A standalone headset (14I *The headset level*; the Quest 3
            // of 2026-12-09: 5 fps with Low, the far plants 170 MB / 3.7 M
            // vertices of 246 MB; of 2026-12-11: 4 fps, 570 of 1,300 draw
            // calls the shadow maps', 2.8 M of 5 M triangles the roads'):
            // below `quest1` – no shadow maps, no far trees at all (a tree
            // range of 0: the near models only), a 2.4 km view (below
            // `NEAR_STREAM_VIEW_M`: the 3 × 3 near tiles), the roads in
            // full within 1.1 km only, no ground detail, little road
            // damage, 4 other riders, no rider lamps as light sources
            // (only the own rider's).
            QualityLevel::Headset => Self {
                level,
                shadow_map_px: 512,
                shadow_cascades: 1,
                shadow_distance_m: 25.0,
                first_cascade_m: 25.0,
                msaa_samples: 1,
                view_m: Some(2_400.0),
                tree_view_m: Some(0.0),
                house_lod_scale: 0.3,
                particle_share: 0.08,
                max_pixel_ratio: Some(1.0),
                road_damage_share: 0.15,
                road_damage_m: 25.0,
                ground_detail: 0.0,
                ground_detail_m: 0.0,
                max_riders: Some(HEADSET_MAX_RIDERS),
                rider_lights: 0,
                close_bikes: 1,
                sun_shadows: false,
                road_near_m: Some(HEADSET_ROAD_NEAR_M),
                close_plants: None,
                ground_plants_m: 0.0,
                bark: false,
                crown_pattern: None,
                crown_waves: true,
            },
        }
    }

    /// The cascades this build draws: at most [`MAX_CASCADES`]. With fewer
    /// than asked (High on WebGL 2) the shadows reach only as far as the
    /// one cascade of Low, so they stay as sharp near the rider.
    pub fn cascades_drawn(&self) -> (usize, f32) {
        if self.shadow_cascades <= MAX_CASCADES {
            (self.shadow_cascades, self.shadow_distance_m)
        } else {
            let low = Self::of(QualityLevel::Low);
            (
                MAX_CASCADES,
                self.shadow_distance_m.min(low.shadow_distance_m),
            )
        }
    }

    /// The sun's cascade configuration.
    pub fn cascades(&self) -> CascadeShadowConfig {
        let (n, distance) = self.cascades_drawn();
        CascadeShadowConfigBuilder {
            num_cascades: n,
            minimum_distance: 0.1,
            maximum_distance: distance,
            first_cascade_far_bound: if n > 1 {
                self.first_cascade_m
            } else {
                distance
            },
            // Generous overlap: softer cascade transitions.
            overlap_proportion: 0.3,
        }
        .build()
    }

    pub fn msaa(&self) -> Msaa {
        match self.msaa_samples {
            0 | 1 => Msaa::Off,
            2 => Msaa::Sample2,
            8 => Msaa::Sample8,
            _ => Msaa::Sample4,
        }
    }

    /// The weather's particle budget.
    pub fn particles(&self) -> u32 {
        (ocw_weather::particles::BUDGET as f32 * self.particle_share).round() as u32
    }

    /// The far plane and the fog for a view that would reach `far_m`
    /// with this fog: the preset's view distance, fogged out before it.
    pub fn limit_view(
        &self,
        far_m: f32,
        falloff: bevy::pbr::FogFalloff,
    ) -> (f32, bevy::pbr::FogFalloff) {
        limit_view_to(self.view_m, far_m, falloff)
    }

    /// The preset with its view distance set to `view_m` (`None`:
    /// unlimited; the render distance of spec §14 Phase 10, 10G): the far
    /// plane and the fog follow it both ways; the trees' range and the
    /// houses' levels of detail only come down with a shorter distance
    /// ([`tree_view_for`], [`house_lod_for`]), never above the preset's
    /// own. At the preset's own distance nothing changes (Low at 8 km,
    /// Medium at 30 km, High unlimited).
    pub fn with_view_distance(&self, view_m: Option<f32>) -> Self {
        let tree_view_m = match (self.tree_view_m, tree_view_for(view_m)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        Self {
            view_m,
            tree_view_m,
            house_lod_scale: self.house_lod_scale.min(house_lod_for(view_m)),
            ..*self
        }
    }

    /// The preset in one line (the console's `quality` and `gpu`).
    pub fn summary(&self) -> String {
        self.summary_drawn(if self.sun_shadows {
            Ok(self.shadow_map_px)
        } else {
            Err("the level's")
        })
    }

    /// [`Self::summary`] with the shadows as drawn: `Ok(px)` the sun's map
    /// (the preset's within a phone's cap or `shadowmap=`), `Err(why)` off
    /// (spec 14 Phase 10, 10G: iOS WebKit on WebGL 2).
    pub fn summary_drawn(&self, shadows: Result<usize, &str>) -> String {
        let (n, distance) = self.cascades_drawn();
        let shadows = match shadows {
            Ok(px) => format!("shadows {px}² × {n} over {distance:.0} m"),
            Err(why) => format!("shadows off ({why})"),
        };
        let km = |m: Option<f32>| match m {
            Some(m) => format!("{:.1} km", m / 1000.0),
            None => "full".into(),
        };
        let roads = match self.road_near_m {
            Some(m) => format!(", roads in full to {:.1} km", m / 1000.0),
            None => String::new(),
        };
        format!(
            "{shadows}, MSAA {msaa}, view {view}, trees {trees}, house LOD × {lod:.2}, particles {p}, pixel ratio {ratio}, ground detail × {gd:.2} to {gdm:.0} m{roads}",
            msaa = match self.msaa_samples {
                0 | 1 => "off".to_string(),
                s => format!("{s}×"),
            },
            view = km(self.view_m),
            trees = km(self.tree_view_m),
            lod = self.house_lod_scale,
            p = self.particles(),
            ratio = match self.max_pixel_ratio {
                Some(r) => format!("≤ {r}"),
                None => "native".into(),
            },
            gd = self.ground_detail,
            gdm = self.ground_detail_m,
        )
    }
}

impl Default for QualityPreset {
    fn default() -> Self {
        Self::of(QualityLevel::High)
    }
}

/// The least render distance of the slider (m).
pub const MIN_VIEW_M: f32 = 1_000.0;
/// Trees are drawn to this share of the render distance …
pub const TREE_VIEW_SHARE: f32 = 0.15;
/// … but at least this far (m) …
pub const MIN_TREE_VIEW_M: f32 = 800.0;
/// … in steps of this many metres (the ranges are not rebuilt for every
/// small step of the dynamic mode).
pub const TREE_VIEW_STEP_M: f32 = 250.0;
/// The houses' LOD scale is [`MIN_HOUSE_LOD`] up to this render distance
/// (m) …
pub const HOUSE_LOD_NEAR_M: f32 = 2_000.0;
/// … and 1 (as built) from this one on, linear between.
pub const HOUSE_LOD_FULL_M: f32 = 20_000.0;
pub const MIN_HOUSE_LOD: f32 = 0.5;
/// Below this render distance the renderer meshes only the 3 × 3 tiles
/// around the rider (else [`crate::package::STREAM_RADIUS`]).
pub const NEAR_STREAM_VIEW_M: f32 = 2_500.0;

/// How far trees are drawn at a render distance (`None`: while loaded):
/// 15 % of it, at least 800 m, rounded up to 250 m steps (so at least
/// Low's 1.2 km at its 8 km and Medium's 3 km at its 30 km: with the
/// preset's own as the cap, nothing changes there).
pub fn tree_view_for(view_m: Option<f32>) -> Option<f32> {
    view_m.map(|v| {
        let m = (TREE_VIEW_SHARE * v).max(MIN_TREE_VIEW_M);
        (m / TREE_VIEW_STEP_M - 1e-4).ceil().max(1.0) * TREE_VIEW_STEP_M
    })
}

/// The houses' LOD scale at a render distance: 0.5 up to 2 km, 1 from
/// 20 km on (and unlimited), linear between, in steps of 0.05.
pub fn house_lod_for(view_m: Option<f32>) -> f32 {
    let Some(v) = view_m else {
        return 1.0;
    };
    let t = ((v - HOUSE_LOD_NEAR_M) / (HOUSE_LOD_FULL_M - HOUSE_LOD_NEAR_M)).clamp(0.0, 1.0);
    let s = MIN_HOUSE_LOD + (1.0 - MIN_HOUSE_LOD) * t;
    ((s * 20.0 + 1e-4).floor() / 20.0).clamp(MIN_HOUSE_LOD, 1.0)
}

/// The ring of near tiles the renderer meshes around the rider at a
/// render distance: 1 (3 × 3 tiles) below 2.5 km, else
/// [`crate::package::STREAM_RADIUS`] (5 × 5; never more than before).
pub fn stream_radius_for(view_m: Option<f32>) -> i32 {
    match view_m {
        Some(v) if v < NEAR_STREAM_VIEW_M => 1,
        _ => crate::package::STREAM_RADIUS,
    }
}

/// Up to this view distance the fog has the atmosphere's horizon colour
/// (distant terrain fades into the sky) …
pub const HORIZON_FOG_FULL_M: f32 = 30_000.0;
/// … from this one on (and unlimited) the light model's, the look of High
/// before the render distance; linear between.
pub const HORIZON_FOG_NONE_M: f32 = 60_000.0;

/// How much of the fog's colour is the atmosphere's horizon at a view
/// distance (0 … 1; `None`: unlimited → 0): a limited view fogs whole
/// mountains out, and they must fade into the sky, not stand in front of
/// it as flat shapes in a darker colour (spec §14 Phase 10, 10G). A
/// weather fog (`weather_vis_m`) nearer than the view distance keeps the
/// weather's colour (none at or below the distance, all from twice it).
pub fn horizon_fog_share(view_m: Option<f32>, weather_vis_m: Option<f32>) -> f32 {
    let Some(v) = view_m else {
        return 0.0;
    };
    let by_view =
        ((HORIZON_FOG_NONE_M - v) / (HORIZON_FOG_NONE_M - HORIZON_FOG_FULL_M)).clamp(0.0, 1.0);
    let by_weather = weather_vis_m.map_or(1.0, |w| (w / v.max(1.0) - 1.0).clamp(0.0, 1.0));
    by_view * by_weather
}

/// The atmosphere's own haze (its aerial perspective) is added over the
/// fogged terrain, and the farther the fully fogged band lies the more:
/// the horizon colour is scaled down (linear light) from 1 up to
/// [`HAZE_NEAR_M`] to [`HAZE_SCALE_FAR`] from [`HAZE_FAR_M`] on (measured:
/// the fogged band at 8 – 12 km from the Schauinsland was about 0.05
/// brighter than the sky above it, at 2 km in Las Cañadas level with it).
pub const HAZE_NEAR_M: f32 = 3_000.0;
pub const HAZE_FAR_M: f32 = 10_000.0;
pub const HAZE_SCALE_FAR: f32 = 0.85;

/// [`HAZE_SCALE_FAR`]'s ramp at a view distance (`None`: unlimited).
pub fn horizon_fog_scale(view_m: Option<f32>) -> f32 {
    let v = view_m.unwrap_or(f32::INFINITY);
    let t = ((v - HAZE_NEAR_M) / (HAZE_FAR_M - HAZE_NEAR_M)).clamp(0.0, 1.0);
    1.0 + (HAZE_SCALE_FAR - 1.0) * t
}

/// Seconds the fog takes to follow a new render distance (95 % of the
/// way).
pub const FOG_EASE_S: f32 = 2.0;

/// The view distance the fog shows while it eases from `shown` to
/// `target` (`None`: unlimited) over [`FOG_EASE_S`]: exponentially, so a
/// step of the dynamic mode never jumps. Unlimited eases towards
/// `unlimited_m` (the far terrain's reach) and is reached there.
pub fn ease_view(
    shown: Option<f32>,
    target: Option<f32>,
    dt_s: f32,
    unlimited_m: f32,
) -> Option<f32> {
    let from = shown.unwrap_or(unlimited_m);
    let to = target.unwrap_or(unlimited_m);
    // 95 % within FOG_EASE_S: e^-3 ≈ 0.05.
    let k = 1.0 - (-3.0 * dt_s.max(0.0) / FOG_EASE_S).exp();
    let next = from + (to - from) * k;
    if (next - to).abs() <= 0.002 * to.max(1.0) {
        target
    } else {
        Some(next)
    }
}

/// [`QualityPreset::limit_view`] for the view distance `view_m` (`None`:
/// unlimited): the far plane at 1.5 × it, with an exponential fog whose
/// visibility is there – unless the given fog (the weather's) is nearer.
pub fn limit_view_to(
    view_m: Option<f32>,
    far_m: f32,
    falloff: bevy::pbr::FogFalloff,
) -> (f32, bevy::pbr::FogFalloff) {
    match view_m {
        Some(v) if v < far_m => {
            let reach = crate::far_terrain::fog_reach(&falloff);
            // Exponential fog with its visibility at `v`: 5 % contrast
            // there, about 1 % at the far plane.
            let fog = if v < reach {
                bevy::pbr::FogFalloff::from_visibility(v)
            } else {
                falloff
            };
            ((1.5 * v).min(far_m), fog)
        }
        _ => (far_m, falloff),
    }
}

/// The quality the renderer draws with (the app sets it; High by
/// default).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Default)]
pub struct RenderQuality(pub QualityPreset);

/// The largest sun shadow map whatever the preset (`None`: the preset's):
/// a phone's browser takes 1024² (4 MB instead of 2048²'s 16 MB on the
/// GPU; spec 14 Phase 10 B7, the iPhone's memory).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ShadowMapCap(pub Option<usize>);

/// A phone's browser (both browser apps; spec 14 Phase 10 B7, 14 Phase 4
/// 4Q *The phone's memory*): the sun's and the spot lights' shadow map at
/// most this (4 MB of GPU memory instead of 2048²'s 16 MB).
pub const PHONE_SHADOW_MAP_PX: usize = 1024;

/// … and the point lights' shadow cube map this small: Bevy allocates
/// one (1024² × 6, 24 MB) although no light of ours casts a point shadow.
pub const PHONE_POINT_SHADOW_PX: usize = 16;

impl ShadowMapCap {
    /// `px` within the cap (at least 256).
    pub fn limit(&self, px: usize) -> usize {
        self.0.map_or(px, |c| px.min(c.max(256)))
    }
}

/// What a phone's memory guard takes away from every preset (the browser
/// app's `memory::MemoryGuard`, spec 14 Phase 10 B7 *The memory guard*):
/// the far plants (their meshes go, as at the headsets' level,
/// [`draws_no_far_plants`]) and the ground detail. The default cuts
/// nothing.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MemoryCut {
    pub no_far_plants: bool,
    pub no_ground_detail: bool,
}

impl MemoryCut {
    /// `preset` with the cuts.
    pub fn apply(&self, mut preset: QualityPreset) -> QualityPreset {
        if self.no_far_plants {
            preset.tree_view_m = Some(0.0);
        }
        if self.no_ground_detail {
            preset.ground_detail = 0.0;
        }
        preset
    }
}

/// A house mesh of a tile with its level of detail (0 near, 1 mid, 2
/// far; `houses::lod_ranges`).
#[derive(Component, Debug, Clone, Copy)]
pub struct HouseLod(pub u8);

/// A tile's far tree mesh (its draw distance follows the preset).
#[derive(Component, Debug, Clone, Copy)]
pub struct TileTrees;

/// A tile's road meshes by distance (spec 4.5 *Roads by distance*,
/// [`QualityPreset::road_near_m`]): `Near` the full meshes (roads and
/// overlays), `Far` the simplified ones ([`crate::road_far`]), `FarOverlay`
/// the crossings and stop lines over those.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoadLod {
    Near,
    Far,
    FarOverlay,
}

/// The box all road meshes of a tile share. A range counts from the middle
/// of a mesh's box; with boxes of their own – the far mesh has no skirts,
/// the overlays lie at a few junctions only – the levels would switch at
/// different distances and a tile near the line would show both or none.
#[derive(Bundle, Debug, Clone)]
pub struct RoadBounds(Aabb, NoAutoAabb);

impl RoadBounds {
    /// Around all of `meshes`.
    pub fn of(meshes: [&crate::package::MeshArrays; 3]) -> Self {
        let all = || {
            meshes
                .iter()
                .flat_map(|m| m.places())
                .copied()
                .map(Vec3::from)
        };
        let lo = all().reduce(Vec3::min).unwrap_or(Vec3::ZERO);
        let hi = all().reduce(Vec3::max).unwrap_or(Vec3::ZERO);
        Self(Aabb::from_min_max(lo, hi), NoAutoAabb)
    }

    pub fn aabb(&self) -> Aabb {
        self.0
    }
}

/// The visibility range of a tile's road meshes of `lod` for a preset:
/// without a road level of detail the full meshes everywhere and the far
/// ones never; with one the full meshes up to it, the far ones beyond
/// (abrupt: at that distance the two differ by less than a pixel). The
/// headsets' levels, which pay per draw, leave out the far overlays.
pub fn road_range(preset: &QualityPreset, lod: RoadLod) -> VisibilityRange {
    let (start, end) = match (preset.road_near_m, lod) {
        (None, RoadLod::Near) => (0.0, ENDLESS_M),
        (None, _) => (ENDLESS_M, ENDLESS_M),
        (Some(m), RoadLod::Near) => (0.0, m),
        (Some(_), RoadLod::FarOverlay) if preset.level.is_headset_level() => (ENDLESS_M, ENDLESS_M),
        (Some(m), _) => (m, ENDLESS_M),
    };
    VisibilityRange {
        start_margin: start..start,
        end_margin: end..end,
        use_aabb: true,
    }
}

/// No end to a range (drawn while the tile is loaded).
const ENDLESS_M: f32 = 1.0e7;

/// Whether the preset draws no far plants at all (`tree_view_m` 0: the
/// standalone headsets' level). Their meshes are then not kept on the GPU
/// either – on the Quest 3 of 2026-12-09 the far plants were 170 MB of the
/// 246 MB of meshes: [`apply_quality`] drops the loaded tiles' and the
/// tiles built meanwhile make none (`package::upload_tiles`); after a
/// change back they come with the tiles loaded again.
pub fn draws_no_far_plants(q: &QualityPreset) -> bool {
    q.tree_view_m.is_some_and(|m| m <= 0.0)
}

/// The visibility range of a chunk's far trees (spec §14 Phase 8 T8): from
/// where the near models fade out (`vegetation::NEAR_FADE_M`) to `end` m
/// (`None`: while the tile is loaded), faded out (dithered) over the last
/// 15 %.
pub fn far_tree_range(end: Option<f32>) -> VisibilityRange {
    let end = end.unwrap_or(ENDLESS_M);
    VisibilityRange {
        start_margin: crate::vegetation::NEAR_FADE_M,
        end_margin: 0.85 * end..end,
        use_aabb: false,
    }
}

/// The visibility range of a chunk's near plants (the detailed models,
/// vines, field stands): up to `vegetation::NEAR_FADE_M`. Measured from the
/// chunk's origin, as the shader's cross-fade is: the near and the far mesh
/// of a chunk have different middles, and pixels neither of them drew would
/// be holes.
pub fn near_tree_range() -> VisibilityRange {
    VisibilityRange {
        start_margin: 0.0..0.0,
        end_margin: crate::vegetation::NEAR_FADE_M,
        use_aabb: false,
    }
}

/// The visibility range of a detail chunk's plants (banana plants, vine
/// rows): up to `vegetation::DETAIL_FADE_M`.
pub fn detail_plant_range() -> VisibilityRange {
    VisibilityRange {
        start_margin: 0.0..0.0,
        end_margin: crate::vegetation::DETAIL_FADE_M,
        use_aabb: false,
    }
}

/// The visibility range of a tile's far trees for this preset.
pub fn tree_range(preset: &QualityPreset) -> VisibilityRange {
    far_tree_range(preset.tree_view_m)
}

/// `road.lod`: which level the roads are drawn in, for before / after
/// pictures and for finding a fault (visual only).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RoadLodMode {
    /// By distance, as the preset says.
    #[default]
    Auto,
    /// The full meshes at every distance (the look without levels).
    Full,
    /// The far meshes at every distance, under the rider too.
    Far,
}

impl RoadLodMode {
    /// The names `road.lod` takes.
    pub const NAMES: [&'static str; 3] = ["auto", "full", "far"];

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(Self::Auto),
            "full" => Some(Self::Full),
            "far" => Some(Self::Far),
            _ => None,
        }
    }

    /// `preset` with this mode's road distance.
    pub fn on(self, preset: &QualityPreset) -> QualityPreset {
        QualityPreset {
            road_near_m: match self {
                Self::Auto => preset.road_near_m,
                Self::Full => None,
                Self::Far => Some(0.0),
            },
            ..*preset
        }
    }
}

/// Sun shadow comparisons in desktop rides. The map sizes, coverage,
/// cascade overlap and all geometry are independent of this choice.
#[derive(
    Resource, Debug, Default, Clone, Copy, PartialEq, Eq, clap::ValueEnum, serde::Serialize,
)]
pub enum ShadowFilter {
    /// Balanced on High and Medium, the camera's own filter otherwise.
    #[default]
    Auto,
    /// The camera's original nine comparisons per cascade.
    Gaussian,
    /// Keep the nearest cascade, use a four-sample tent beyond it.
    Balanced,
    /// One hardware-filtered comparison throughout, for measuring the cost.
    Hardware,
}

impl ShadowFilter {
    /// `globals.scene[1].w` in Bevy's `shadows.wesl`. Leave every other
    /// scene and the headset and browser paths alone.
    pub(crate) fn shader_value(self, level: QualityLevel, desktop_ride: bool) -> f32 {
        if !desktop_ride
            || !matches!(
                level,
                QualityLevel::High | QualityLevel::Medium | QualityLevel::Low
            )
        {
            return 0.0;
        }
        match self {
            Self::Gaussian => 0.0,
            Self::Auto if level == QualityLevel::Low => 0.0,
            Self::Auto | Self::Balanced => 1.0,
            Self::Hardware => 2.0,
        }
    }
}

pub struct QualityPlugin;

impl Plugin for QualityPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RenderQuality>()
            .init_resource::<RoadLodMode>()
            .init_resource::<ShadowFilter>()
            .add_systems(PostUpdate, apply_quality);
        #[cfg(not(target_arch = "wasm32"))]
        app.console_command(ConsoleCommand::new(
            Permission::User,
            clap::Command::new("shadow.filter")
                .about("Sun shadow filtering in a desktop ride. Auto keeps the near cascade sharp and uses a smaller filter farther away on High and Medium. Gaussian restores the original, hardware uses one sample.")
                .arg(clap::Arg::new("mode").value_parser(clap::value_parser!(ShadowFilter))),
            |world, m| {
                if let Some(mode) = m.get_one::<ShadowFilter>("mode") {
                    *world.resource_mut::<ShadowFilter>() = *mode;
                }
                Ok(format!("shadow filter: {:?}", world.resource::<ShadowFilter>()))
            },
        ));
        app.console_command(ConsoleCommand::new(
            Permission::User,
            clap::Command::new("road.lod")
                .about("The roads' level of detail: by distance as the quality level says (auto), the full or the far meshes at every distance (for before / after pictures): road.lod [auto|full|far]")
                .arg(clap::Arg::new("mode").value_parser(RoadLodMode::NAMES)),
            |world, m| {
                if let Some(v) = m.get_one::<String>("mode") {
                    let mode = RoadLodMode::parse(v).ok_or_else(|| format!("unknown mode {v}"))?;
                    *world.resource_mut::<RoadLodMode>() = mode;
                }
                Ok(format!("road detail: {:?}", world.resource::<RoadLodMode>()))
            },
        ));
    }
}

/// Applies the preset: on a change everything, and to what was spawned
/// since (new tiles' trees and houses, a new camera or sun) its part.
/// What a level leaves as it is (High) is never touched, so commands
/// like `weather.fx particles N` keep their value until the level
/// changes.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn apply_quality(
    mut commands: Commands,
    quality: Res<RenderQuality>,
    mut last: Local<Option<QualityPreset>>,
    mut shadow_map: Option<ResMut<DirectionalLightShadowMap>>,
    mut fx: Option<ResMut<crate::weather::WeatherFx>>,
    mut suns: Query<&mut CascadeShadowConfig, With<crate::sky::Sun>>,
    cameras: Query<(Entity, Option<&Msaa>, Ref<FollowCamera>)>,
    mut houses: Query<(Ref<HouseLod>, &mut VisibilityRange)>,
    trees: Query<(Entity, Ref<TileTrees>, Has<VisibilityRange>)>,
    cap: Option<Res<ShadowMapCap>>,
    (road_mode, mut roads): (
        Option<Res<RoadLodMode>>,
        Query<(Ref<RoadLod>, &mut VisibilityRange), Without<HouseLod>>,
    ),
) {
    let q = quality.0;
    let cap = cap.as_deref().copied().unwrap_or_default();
    let before = last.unwrap_or_default();
    let changed = *last != Some(q);
    *last = Some(q);
    if changed && q.shadow_map_px != before.shadow_map_px {
        if let Some(map) = shadow_map.as_deref_mut() {
            map.size = cap.limit(q.shadow_map_px);
        } else {
            commands.insert_resource(DirectionalLightShadowMap {
                size: cap.limit(q.shadow_map_px),
            });
        }
    }
    if shadow_map
        .as_ref()
        .is_some_and(|m| m.size != cap.limit(m.size))
        && let Some(map) = shadow_map.as_deref_mut()
    {
        map.size = cap.limit(map.size);
    }
    if changed
        && q.particle_share != before.particle_share
        && let Some(fx) = fx.as_deref_mut()
    {
        fx.particles = q.particles();
    }
    let new = q.cascades();
    for mut config in &mut suns {
        if (changed || config.is_added()) && !same_cascades(&config, &new) {
            *config = new.clone();
        }
    }
    let msaa = q.msaa();
    for (e, has, seen) in &cameras {
        if (changed || seen.is_added()) && has != Some(&msaa) {
            commands.entity(e).insert(msaa);
        }
    }
    let ranges = crate::houses::lod_ranges_scaled(q.house_lod_scale);
    for (lod, mut range) in &mut houses {
        if changed || lod.is_added() {
            let want = &ranges[usize::from(lod.0.min(2))];
            if *range != *want {
                *range = want.clone();
            }
        }
    }
    let new_mode = road_mode.as_ref().is_some_and(|m| m.is_changed());
    let on_roads = road_mode.map(|m| *m).unwrap_or_default().on(&q);
    for (lod, mut range) in &mut roads {
        if changed || new_mode || lod.is_added() {
            let want = road_range(&on_roads, *lod);
            if *range != want {
                *range = want;
            }
        }
    }
    let off = draws_no_far_plants(&q);
    let tree = tree_range(&q);
    for (e, seen, _) in &trees {
        if off {
            // The mesh goes with the entity (its only handle).
            commands.entity(e).despawn();
        } else if changed || seen.is_added() {
            commands.entity(e).insert(tree.clone());
        }
    }
}

fn same_cascades(a: &CascadeShadowConfig, b: &CascadeShadowConfig) -> bool {
    a.bounds == b.bounds
        && a.overlap_proportion == b.overlap_proportion
        && a.minimum_distance == b.minimum_distance
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_desktop_rides_change_the_sun_filter() {
        use QualityLevel::{High, Low, Medium, Vr};
        use ShadowFilter::{Auto, Balanced, Gaussian, Hardware};
        assert_eq!(ShadowFilter::default(), Auto);
        for filter in [Auto, Balanced, Gaussian, Hardware] {
            assert_eq!(filter.shader_value(High, false), 0.0);
            assert_eq!(filter.shader_value(Vr, true), 0.0);
        }
        for level in [High, Medium] {
            assert_eq!(Auto.shader_value(level, true), 1.0);
            assert_eq!(Balanced.shader_value(level, true), 1.0);
            assert_eq!(Gaussian.shader_value(level, true), 0.0);
            assert_eq!(Hardware.shader_value(level, true), 2.0);
        }
        assert_eq!(Auto.shader_value(Low, true), 0.0);
    }

    #[test]
    fn four_pcf_reads_give_the_interpolated_tent() {
        // Check the paired linear reads for every combination of lit and
        // shaded texels along an axis. The 2D filter is their outer product.
        for mask in 0..16 {
            let [a, b, c, d] = [1, 2, 4, 8].map(|i| f32::from(mask & i != 0));
            for step in 0..=64 {
                let s = step as f32 / 64.0;
                let left = a + 2.0 * b + c;
                let right = b + 2.0 * c + d;
                let wa = 3.0 - 2.0 * s;
                let wb = 1.0 + 2.0 * s;
                let first = b + (a - b) * ((1.0 - s) / wa);
                let second = c + (d - c) * (s / wb);
                assert!((first * wa + second * wb - (left + s * (right - left))).abs() < 1e-6);
            }
        }
        let shader = include_str!("../../../vendor/bevy_pbr/src/render/shadows.wesl");
        let tent = shader
            .split_once("fn sample_sun_tent(")
            .unwrap()
            .1
            .split_once("fn sample_directional_cascade(")
            .unwrap()
            .0;
        assert_eq!(tent.matches("sample_shadow_map_hardware(").count(), 4);
        assert!(tent.contains("* (1.0 / 16.0)"));
        assert!(shader.contains("if cascade_index > 0u {"));
    }

    fn same_range(a: Option<&VisibilityRange>, b: Option<&VisibilityRange>) -> bool {
        a == b
    }

    /// High is the look before the presets: the numbers world.rs and the
    /// camera had.
    #[test]
    fn high_is_the_renderers_own_look() {
        let h = QualityPreset::of(QualityLevel::High);
        assert_eq!(h, QualityPreset::default());
        assert_eq!((h.shadow_map_px, h.shadow_cascades), (4096, 4));
        assert_eq!(h.msaa(), Msaa::Sample4);
        assert_eq!(h.msaa(), Msaa::default(), "Bevy's camera default");
        assert_eq!(h.particles(), ocw_weather::particles::BUDGET);
        assert_eq!(
            (h.view_m, h.tree_view_m, h.max_pixel_ratio),
            (None, None, None)
        );
        assert_eq!(h.house_lod_scale, 1.0);
        assert!(crate::houses::lod_ranges_scaled(1.0) == crate::houses::lod_ranges());
        let c = h.cascades();
        assert_eq!(c.bounds.len(), 4);
        assert!((c.bounds[3] - 250.0).abs() < 1e-3);
        // High: the far trees from the near models' fade on, without an end.
        let r = tree_range(&h);
        assert_eq!(r.start_margin, crate::vegetation::NEAR_FADE_M);
        assert!(r.end_margin.start > 1.0e6);
    }

    /// 14I W3: the Quest 1's level is Low and cheaper in every number,
    /// draws at most 8 other riders, is named but not on the ladder.
    #[test]
    fn the_quest1_level_is_cheaper_than_low() {
        let q = QualityPreset::of(QualityLevel::Quest1);
        let low = QualityPreset::of(QualityLevel::Low);
        assert!(q.shadow_map_px < low.shadow_map_px);
        assert_eq!(q.shadow_cascades, 1);
        assert!(q.shadow_distance_m < low.shadow_distance_m);
        assert_eq!(q.msaa(), Msaa::Off);
        assert!(q.view_m.unwrap() < low.view_m.unwrap());
        assert!(q.tree_view_m.unwrap() < low.tree_view_m.unwrap());
        assert!(q.house_lod_scale < low.house_lod_scale);
        assert!(q.particles() < low.particles());
        assert!(q.road_damage_share < low.road_damage_share);
        assert!(q.ground_detail < low.ground_detail);
        assert_eq!(q.max_riders, Some(QUEST1_MAX_RIDERS));
        assert_eq!(low.max_riders, None);
        assert_eq!(QualityLevel::parse("quest1"), Some(QualityLevel::Quest1));
        assert!(!QualityLevel::ALL.contains(&QualityLevel::Quest1));
        // At its own distance the render distance changes nothing.
        assert_eq!(q.with_view_distance(q.view_m), q);
        assert!(
            q.summary().contains("MSAA off, view 4.0 km"),
            "{}",
            q.summary()
        );
    }

    /// The standalone headsets' level (14I *The headset level*): cheaper
    /// than `quest1` in what costs a mobile GPU and the browser most – no
    /// shadow maps, the far trees not drawn at all (a range that ends
    /// before it starts), the roads simplified beyond 1.1 km, a view of
    /// the 3 × 3 near tiles; named (`standalone` still read), not on the
    /// ladder.
    #[test]
    fn the_headset_level_is_cheaper_than_quest1() {
        let s = QualityPreset::of(QualityLevel::Headset);
        let q = QualityPreset::of(QualityLevel::Quest1);
        assert!(s.shadow_map_px < q.shadow_map_px);
        assert_eq!(s.shadow_cascades, 1);
        assert!(s.shadow_distance_m < q.shadow_distance_m);
        assert_eq!(s.msaa(), Msaa::Off);
        assert!(s.view_m.unwrap() < q.view_m.unwrap());
        assert!(s.house_lod_scale < q.house_lod_scale);
        assert!(s.particles() < q.particles());
        assert!(s.road_damage_share < q.road_damage_share);
        assert_eq!(s.ground_detail, 0.0);
        assert!(s.max_riders.unwrap() < q.max_riders.unwrap());
        // The far trees: never inside their range.
        let r = tree_range(&s);
        assert!(r.end_margin.end <= r.start_margin.start);
        assert_eq!(QualityLevel::parse("headset"), Some(QualityLevel::Headset));
        assert_eq!(
            QualityLevel::parse("standalone"),
            Some(QualityLevel::Headset)
        );
        assert_eq!(QualityLevel::Headset.name(), "headset");
        assert!(!QualityLevel::ALL.contains(&QualityLevel::Headset));
        assert!(QualityLevel::Headset.is_headset_level() && !QualityLevel::Low.is_headset_level());
        assert_eq!(s.with_view_distance(s.view_m), s);
        // A render distance never brings the far trees back.
        assert_eq!(s.with_view_distance(None).tree_view_m, Some(0.0));
        // No shadow maps; the only level without them.
        assert!(!s.sun_shadows);
        assert!(s.summary().starts_with("shadows off"), "{}", s.summary());
        for l in QualityLevel::NAMED {
            assert_eq!(QualityPreset::of(l).sun_shadows, l != QualityLevel::Headset);
        }
        // The 3 × 3 near tiles.
        assert_eq!(stream_radius_for(s.view_m), 1);
        assert!(s.view_m.unwrap() <= 3_000.0 && s.view_m.unwrap() >= 2_000.0);
        let near = s.road_near_m.unwrap();
        assert!(near < s.view_m.unwrap());
        assert!(s.summary().contains("roads in full to 1.1 km"));
        assert!(s.rider_lights < q.rider_lights);
    }

    /// The roads by distance (spec 4.5): on every level full meshes within
    /// its distance and simplified ones beyond – one or the other at every
    /// distance, the crossings with them –, never simplified near the
    /// camera; the finer levels keep the full ones farther.
    #[test]
    fn road_ranges_show_one_level_at_every_distance() {
        let want = [
            (QualityLevel::High, 2_000.0),
            (QualityLevel::Medium, 1_500.0),
            (QualityLevel::Vr, 1_100.0),
            (QualityLevel::Low, 1_100.0),
            (QualityLevel::Quest1, 1_000.0),
            (QualityLevel::Headset, HEADSET_ROAD_NEAR_M),
        ];
        assert_eq!(want.len(), QualityLevel::NAMED.len());
        for (l, m) in want {
            let p = QualityPreset::of(l);
            assert_eq!(p.road_near_m, Some(m), "{l}");
            assert!(
                m - 500.0 * std::f32::consts::SQRT_2 > ROAD_FAR_LEAST_M,
                "{l}"
            );
            for d in [0.0, 200.0, m - 0.01, m, m + 0.01, 9_000.0, 50_000.0] {
                let at = |lod| road_range(&p, lod).is_visible_at_all(d);
                assert_eq!(at(RoadLod::Near), d < m, "{l} {d}");
                assert_eq!(at(RoadLod::Far), d >= m, "{l} {d}");
                let over = d >= m && !l.is_headset_level();
                assert_eq!(at(RoadLod::FarOverlay), over, "{l} {d}");
            }
        }
        // `road.lod`: the full meshes or the far ones everywhere.
        let p = QualityPreset::of(QualityLevel::High);
        for (mode, near) in [(RoadLodMode::Full, true), (RoadLodMode::Far, false)] {
            let q = mode.on(&p);
            for d in [0.0, 1_500.0, 50_000.0] {
                assert_eq!(road_range(&q, RoadLod::Near).is_visible_at_all(d), near);
                assert_eq!(road_range(&q, RoadLod::Far).is_visible_at_all(d), !near);
            }
        }
        assert_eq!(RoadLodMode::Auto.on(&p), p);
        for (n, m) in
            RoadLodMode::NAMES
                .iter()
                .zip([RoadLodMode::Auto, RoadLodMode::Full, RoadLodMode::Far])
        {
            assert_eq!(RoadLodMode::parse(n), Some(m));
        }
        assert_eq!(RoadLodMode::parse("near"), None);
    }

    /// The tile's road meshes share one box, so near and far switch at the
    /// same camera distance (each with its own box a tile near the line
    /// showed both levels or none): through Bevy's own visibility systems,
    /// a camera moving over the line in small steps sees exactly one.
    #[test]
    fn a_tile_near_the_line_shows_exactly_one_road() {
        use crate::package::MeshArrays;
        use bevy::camera::visibility::{VisibilityPlugin, VisibleEntityRanges};
        let square = |x: f32, z: f32, y: f32| MeshArrays {
            positions: vec![[0.0, y, 0.0], [x, 0.0, 0.0], [x, 0.0, z]],
            indices: vec![0, 2, 1],
            ..Default::default()
        };
        // The skirts of the near one reach 20 m down; few overlays.
        let parts = [
            square(900.0, 900.0, -20.0),
            square(880.0, 890.0, 0.0),
            square(60.0, 40.0, 0.0),
        ];
        let bounds = RoadBounds::of([&parts[0], &parts[1], &parts[2]]);
        assert_eq!(bounds.aabb().center, Vec3::new(450.0, -10.0, 450.0).into());
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            bevy::transform::TransformPlugin,
            VisibilityPlugin,
            bevy::camera::visibility::VisibilityRangePlugin,
        ))
        .init_asset::<Mesh>()
        .init_asset::<bevy::mesh::skinning::SkinnedMeshInverseBindposes>();
        let p = QualityPreset::of(QualityLevel::Low);
        let lods = [RoadLod::Near, RoadLod::Far, RoadLod::FarOverlay];
        let e = lods.map(|lod| {
            app.world_mut()
                .spawn((
                    Transform::default(),
                    Visibility::default(),
                    road_range(&p, lod),
                    bounds.clone(),
                    lod,
                ))
                .id()
        });
        let cam = app
            .world_mut()
            .spawn((Camera3d::default(), Transform::default()))
            .id();
        let mut seen = [0; 2];
        for i in 0..80 {
            let d = p.road_near_m.unwrap() - 20.0 + i as f32 * 0.5;
            app.world_mut()
                .get_mut::<Transform>(cam)
                .unwrap()
                .translation = Vec3::new(450.0 + d, -10.0, 450.0);
            app.update();
            let r = app.world().resource::<VisibleEntityRanges>();
            let v = e.map(|e| r.entity_is_in_range_of_view(e, cam));
            assert!(v[0] != v[1], "{d} m: {v:?}");
            assert_eq!(v[1], v[2], "{d} m: the crossings with the far road");
            seen[usize::from(v[1])] += 1;
        }
        assert_eq!(seen, [40, 40]);
    }

    /// VR: cheaper than Medium where the GPU pays per pixel and view
    /// (shadows, view distance, trees), no MSAA (v4.71); named, not on the
    /// ladder.
    #[test]
    fn the_vr_preset_fits_two_eyes_at_72_hz() {
        let vr = QualityPreset::of(QualityLevel::Vr);
        let medium = QualityPreset::of(QualityLevel::Medium);
        let low = QualityPreset::of(QualityLevel::Low);
        assert!(vr.shadow_map_px <= medium.shadow_map_px);
        assert!(vr.shadow_cascades < medium.shadow_cascades);
        assert!(vr.shadow_distance_m < medium.shadow_distance_m);
        assert!(vr.view_m.unwrap() < medium.view_m.unwrap());
        assert!(vr.tree_view_m.unwrap() < medium.tree_view_m.unwrap());
        assert!(vr.view_m.unwrap() > low.view_m.unwrap());
        assert_eq!(vr.msaa(), Msaa::Off);
        assert_eq!(vr.max_pixel_ratio, None);
        assert_eq!(QualityLevel::parse("vr"), Some(QualityLevel::Vr));
        assert!(!QualityLevel::ALL.contains(&QualityLevel::Vr));
        // v4.70: one cascade (Weela drew 36 fps with two and 4×); v4.71: no
        // MSAA (68–72 fps on the Quest 1 over Link instead of 50–62 with 2×).
        assert!(
            vr.summary().contains("× 1 over 70 m, MSAA off"),
            "{}",
            vr.summary()
        );
    }

    /// Each level is cheaper than the one above in every number.
    #[test]
    fn lower_levels_cost_less() {
        for pair in QualityLevel::ALL.windows(2) {
            let (lo, hi) = (QualityPreset::of(pair[0]), QualityPreset::of(pair[1]));
            assert!(lo.shadow_map_px <= hi.shadow_map_px);
            assert!(lo.shadow_cascades <= hi.shadow_cascades);
            assert!(lo.shadow_distance_m <= hi.shadow_distance_m);
            assert!(lo.msaa_samples <= hi.msaa_samples);
            assert!(lo.view_m.unwrap_or(f32::MAX) <= hi.view_m.unwrap_or(f32::MAX));
            assert!(lo.tree_view_m.unwrap_or(f32::MAX) <= hi.tree_view_m.unwrap_or(f32::MAX));
            assert!(lo.house_lod_scale <= hi.house_lod_scale);
            assert!(lo.particles() <= hi.particles());
            assert!(
                lo.max_pixel_ratio.unwrap_or(f32::MAX) <= hi.max_pixel_ratio.unwrap_or(f32::MAX)
            );
        }
        let low = QualityPreset::of(QualityLevel::Low);
        assert_eq!(low.msaa(), Msaa::Off);
        assert_eq!(low.cascades().bounds.len(), 1, "one cascade: WebGL 2");
        assert_eq!(low.particles(), 10_000);
    }

    /// The render distance (10G) → fog, trees, houses, tiles: monotone,
    /// and at each preset's own distance the preset's own numbers.
    #[test]
    fn the_render_distance_maps_to_fog_trees_houses_and_tiles() {
        for l in QualityLevel::ALL {
            let p = QualityPreset::of(l);
            assert_eq!(p.with_view_distance(p.view_m), p, "{l}");
        }
        let km = |k: f32| Some(k * 1000.0);
        let mut last: Option<(f32, f32, i32)> = None;
        for k in 1..=60 {
            let d = km(k as f32);
            let t = tree_view_for(d).unwrap();
            let h = house_lod_for(d);
            let r = stream_radius_for(d);
            assert!(
                t >= MIN_TREE_VIEW_M && t % TREE_VIEW_STEP_M == 0.0,
                "{k}: {t}"
            );
            assert!((MIN_HOUSE_LOD..=1.0).contains(&h), "{k}: {h}");
            if let Some((t0, h0, r0)) = last {
                assert!(t >= t0 && h >= h0 && r >= r0, "monotone at {k} km");
            }
            last = Some((t, h, r));
        }
        assert_eq!(tree_view_for(None), None);
        assert_eq!(house_lod_for(None), 1.0);
        assert_eq!(house_lod_for(km(2.0)), 0.5);
        assert_eq!(house_lod_for(km(20.0)), 1.0);
        assert_eq!(stream_radius_for(km(1.0)), 1);
        assert_eq!(stream_radius_for(km(2.0)), 1);
        assert_eq!(stream_radius_for(km(3.0)), crate::package::STREAM_RADIUS);
        assert_eq!(stream_radius_for(None), crate::package::STREAM_RADIUS);

        // High at 12 km: the far plane at 18 km, trees to 2 km, houses
        // × 0.75 – less than High, never more than the preset.
        let high = QualityPreset::of(QualityLevel::High).with_view_distance(km(12.0));
        assert_eq!(high.view_m, km(12.0));
        assert_eq!(high.tree_view_m, Some(2_000.0));
        assert_eq!(high.house_lod_scale, 0.75);
        assert_eq!(high.shadow_map_px, 4096, "the rest of the preset stays");
        // Low at 60 km: the far plane goes out, trees and houses stay Low's.
        let low = QualityPreset::of(QualityLevel::Low);
        let far = low.with_view_distance(km(60.0));
        assert_eq!(far.view_m, km(60.0));
        assert_eq!(far.tree_view_m, low.tree_view_m);
        assert_eq!(far.house_lod_scale, low.house_lod_scale);
        // Unlimited on Medium: the preset's trees and houses.
        let m = QualityPreset::of(QualityLevel::Medium).with_view_distance(None);
        assert_eq!((m.view_m, m.tree_view_m), (None, Some(3_000.0)));
        // The fog follows: a 2 km distance fogs out at 2 km, far plane 3 km.
        let clear = bevy::pbr::FogFalloff::Linear {
            start: 50_000.0,
            end: 100_000.0,
        };
        let (far_m, fog) = limit_view_to(km(2.0), 120_000.0, clear.clone());
        assert_eq!(far_m, 3_000.0);
        assert!((crate::far_terrain::fog_reach(&fog) - 2_000.0).abs() < 100.0);
        let (far_m, _) = limit_view_to(None, 120_000.0, clear);
        assert_eq!(far_m, 120_000.0);
    }

    /// Regression (10G, the flat silhouette): the fog takes the
    /// atmosphere's horizon colour where the view is limited – fully up to
    /// 30 km (Medium, Low, short distances), not at all unlimited (High's
    /// look unchanged) – and the mix is in linear light.
    #[test]
    fn the_fog_colour_follows_the_view_limit() {
        assert_eq!(horizon_fog_share(None, None), 0.0);
        for km in [1.0, 2.0, 8.0, 12.0, 30.0] {
            assert_eq!(horizon_fog_share(Some(km * 1000.0), None), 1.0, "{km}");
        }
        assert!((horizon_fog_share(Some(45_000.0), None) - 0.5).abs() < 1e-6);
        assert_eq!(horizon_fog_share(Some(60_000.0), None), 0.0);
        assert_eq!(horizon_fog_share(Some(200_000.0), None), 0.0);
        // A weather fog nearer than the view: the weather's colour.
        assert_eq!(horizon_fog_share(Some(12_000.0), Some(600.0)), 0.0);
        assert_eq!(horizon_fog_share(Some(12_000.0), Some(12_000.0)), 0.0);
        assert!((horizon_fog_share(Some(12_000.0), Some(18_000.0)) - 0.5).abs() < 1e-6);
        assert_eq!(horizon_fog_share(Some(12_000.0), Some(50_000.0)), 1.0);
        // The haze scale: 1 at short distances, 0.85 from 10 km.
        assert_eq!(horizon_fog_scale(Some(2_000.0)), 1.0);
        assert_eq!(horizon_fog_scale(Some(10_000.0)), HAZE_SCALE_FAR);
        assert_eq!(horizon_fog_scale(None), HAZE_SCALE_FAR);
        let mid = horizon_fog_scale(Some(6_500.0));
        assert!(mid < 1.0 && mid > HAZE_SCALE_FAR, "{mid}");
        let mut last = 1.0;
        for km in 1..=60 {
            let s = horizon_fog_share(Some(km as f32 * 1000.0), None);
            assert!(s <= last, "falls with the distance");
            last = s;
        }
        use crate::sky::mix_linear;
        let a = [0.62, 0.78, 0.95];
        let b = [1.2, 1.3, 1.4];
        let same = |x: [f32; 3], y: [f32; 3]| x.iter().zip(y).all(|(p, q)| (p - q).abs() < 1e-5);
        assert!(same(mix_linear(a, b, 0.0), a));
        assert!(same(mix_linear(a, b, 1.0), b));
        // Halfway in linear light is brighter than halfway in sRGB.
        let mid = mix_linear([0.0; 3], [1.0; 3], 0.5);
        assert!((mid[0] - 0.7354).abs() < 1e-3, "{mid:?}");
        assert!(same(mix_linear(a, b, 7.0), b), "clamped");
    }

    /// The fog eases to a new distance over about 2 s (no jump), also to
    /// and from unlimited.
    #[test]
    fn the_fog_eases_to_a_new_distance() {
        let u = 120_000.0;
        let mut shown = Some(10_000.0);
        let target = Some(8_500.0);
        let first = ease_view(shown, target, 1.0 / 60.0, u).unwrap();
        assert!(first < 10_000.0 && first > 9_900.0, "{first}");
        for _ in 0..120 {
            shown = ease_view(shown, target, 1.0 / 60.0, u);
        }
        let s = shown.unwrap();
        assert!((s - 8_500.0).abs() <= 0.06 * 1_500.0, "95 % in 2 s: {s}");
        for _ in 0..600 {
            shown = ease_view(shown, target, 1.0 / 60.0, u);
        }
        assert_eq!(shown, target, "arrives exactly");
        // To unlimited and back.
        let mut shown = Some(60_000.0);
        for _ in 0..1200 {
            shown = ease_view(shown, None, 1.0 / 60.0, u);
        }
        assert_eq!(shown, None);
        let next = ease_view(None, Some(60_000.0), 1.0 / 60.0, u).unwrap();
        assert!(next > 115_000.0, "{next}");
        // A pause (dt 0) changes nothing.
        assert_eq!(
            ease_view(Some(5_000.0), Some(1_000.0), 0.0, u),
            Some(5_000.0)
        );
    }

    #[test]
    fn levels_by_name() {
        for l in QualityLevel::ALL {
            assert_eq!(QualityLevel::parse(l.name()), Some(l));
        }
        assert_eq!(QualityLevel::parse(" low "), Some(QualityLevel::Low));
        assert_eq!(QualityLevel::parse("ultra"), None);
        assert!(
            QualityPreset::of(QualityLevel::Low)
                .summary()
                .contains("MSAA off")
        );
    }

    /// The view distance: the far plane at 1.5 × and an exponential fog
    /// with its visibility there; a nearer fog (weather) stays.
    #[test]
    fn the_view_distance_fogs_out_before_the_far_plane() {
        use bevy::pbr::FogFalloff;
        let low = QualityPreset::of(QualityLevel::Low);
        let clear = FogFalloff::Linear {
            start: 50_000.0,
            end: 100_000.0,
        };
        let (far, fog) = low.limit_view(120_000.0, clear.clone());
        assert_eq!(far, 12_000.0);
        let reach = crate::far_terrain::fog_reach(&fog);
        assert!((reach - 8_000.0).abs() < 400.0, "{reach}");
        // A thick fog of the weather (300 m) is kept.
        let thick = FogFalloff::from_visibility(300.0);
        let (_, fog) = low.limit_view(120_000.0, thick.clone());
        assert_eq!(
            crate::far_terrain::fog_reach(&fog),
            crate::far_terrain::fog_reach(&thick)
        );
        // A test route's 1 km view: nothing to limit.
        let (far, _) = low.limit_view(1000.0, clear.clone());
        assert_eq!(far, 1000.0);
        let (far, _) = QualityPreset::of(QualityLevel::High).limit_view(120_000.0, clear);
        assert_eq!(far, 120_000.0);
    }

    /// A phone's cap on the sun's shadow map holds whatever the preset
    /// asks (the iPhone's memory, v5.42); without a cap the preset's.
    #[test]
    fn the_shadow_map_cap_holds() {
        assert_eq!(ShadowMapCap(None).limit(4096), 4096);
        assert_eq!(ShadowMapCap(Some(1024)).limit(2048), 1024);
        assert_eq!(ShadowMapCap(Some(1024)).limit(512), 512);
        assert_eq!(ShadowMapCap(Some(1)).limit(2048), 256);
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(QualityPlugin)
            .insert_resource(DirectionalLightShadowMap { size: 4096 })
            .insert_resource(ShadowMapCap(Some(1024)));
        app.update();
        assert_eq!(
            app.world().resource::<DirectionalLightShadowMap>().size,
            1024,
            "High's 4096 capped"
        );
        app.insert_resource(RenderQuality(QualityPreset::of(QualityLevel::Low)));
        app.update();
        app.update();
        assert_eq!(
            app.world().resource::<DirectionalLightShadowMap>().size,
            1024
        );
    }

    /// The preset reaches the sun, the camera, the particles, the houses
    /// and the trees – at once and for what spawns later; High changes
    /// nothing.
    #[test]
    fn a_level_applies_to_the_scene() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(QualityPlugin)
            .insert_resource(DirectionalLightShadowMap { size: 4096 })
            .insert_resource(crate::weather::WeatherFx {
                particles: 5000,
                ..default()
            });
        let high = QualityPreset::default();
        let sun = app
            .world_mut()
            .spawn((crate::sky::Sun, high.cascades()))
            .id();
        let cam = app.world_mut().spawn(FollowCamera).id();
        let ranges = crate::houses::lod_ranges();
        let house = app.world_mut().spawn((HouseLod(0), ranges[0].clone())).id();
        let tree = app.world_mut().spawn(TileTrees).id();
        app.update();
        // High: as spawned; the particle budget set by a command stays.
        let w = app.world();
        assert_eq!(w.resource::<DirectionalLightShadowMap>().size, 4096);
        assert_eq!(w.resource::<crate::weather::WeatherFx>().particles, 5000);
        assert_eq!(w.get::<Msaa>(cam), Some(&Msaa::Sample4));
        assert!(same_range(w.get(house), Some(&ranges[0])));
        assert!(same_range(w.get(tree), Some(&tree_range(&high))));
        assert_eq!(w.get::<CascadeShadowConfig>(sun).unwrap().bounds.len(), 4);

        app.insert_resource(RenderQuality(QualityPreset::of(QualityLevel::Low)));
        app.update();
        let low = QualityPreset::of(QualityLevel::Low);
        let w = app.world();
        assert_eq!(
            w.resource::<DirectionalLightShadowMap>().size,
            low.shadow_map_px
        );
        assert_eq!(w.resource::<crate::weather::WeatherFx>().particles, 10_000);
        assert_eq!(w.get::<Msaa>(cam), Some(&Msaa::Off));
        assert!(same_range(
            w.get(house),
            Some(&crate::houses::lod_ranges_scaled(0.5)[0])
        ));
        assert!(same_range(w.get(tree), Some(&tree_range(&low))));
        assert_eq!(w.get::<CascadeShadowConfig>(sun).unwrap().bounds.len(), 1);

        // A tile loaded later gets the level too.
        let later = app.world_mut().spawn((HouseLod(1), ranges[1].clone())).id();
        let trees = app.world_mut().spawn(TileTrees).id();
        app.update();
        let w = app.world();
        assert!(same_range(
            w.get(later),
            Some(&crate::houses::lod_ranges_scaled(0.5)[1])
        ));
        assert!(w.get::<VisibilityRange>(trees).is_some());

        // Back to High: everything as before.
        app.insert_resource(RenderQuality(high));
        app.update();
        let w = app.world();
        assert_eq!(w.resource::<DirectionalLightShadowMap>().size, 4096);
        assert_eq!(
            w.resource::<crate::weather::WeatherFx>().particles,
            ocw_weather::particles::BUDGET
        );
        assert_eq!(w.get::<Msaa>(cam), Some(&Msaa::Sample4));
        assert!(same_range(w.get(house), Some(&ranges[0])));
        assert!(same_range(w.get(tree), Some(&tree_range(&high))));

        // The standalone headsets' level (the Quest 3 of 2026-12-09: the
        // far plants were 170 MB of its 246 MB of meshes): the loaded
        // tiles' far plants are dropped with their meshes, and a tile's
        // that comes later too.
        let near_roads = app
            .world_mut()
            .spawn((RoadLod::Near, road_range(&high, RoadLod::Near)))
            .id();
        let far_roads = app
            .world_mut()
            .spawn((RoadLod::Far, road_range(&high, RoadLod::Far)))
            .id();
        let headset = QualityPreset::of(QualityLevel::Headset);
        app.insert_resource(RenderQuality(headset));
        app.update();
        let w = app.world();
        assert!(same_range(
            w.get(near_roads),
            Some(&road_range(&headset, RoadLod::Near))
        ));
        assert!(same_range(
            w.get(far_roads),
            Some(&road_range(&headset, RoadLod::Far))
        ));
        // `road.lod full`: the full roads everywhere, and back.
        for mode in [RoadLodMode::Full, RoadLodMode::Auto] {
            app.insert_resource(mode);
            app.update();
            let w = app.world();
            for (e, lod) in [(near_roads, RoadLod::Near), (far_roads, RoadLod::Far)] {
                assert!(same_range(
                    w.get(e),
                    Some(&road_range(&mode.on(&headset), lod))
                ));
            }
        }
        let late = app.world_mut().spawn(TileTrees).id();
        app.update();
        let w = app.world();
        assert!(w.get_entity(tree).is_err() && w.get_entity(trees).is_err());
        assert!(w.get_entity(late).is_err());
        assert!(w.get_entity(house).is_ok());
    }
}
