//! How much the ground and the ways shine (spec 4.6.3 item 7): one table
//! ([`TABLE`]) for the near ground, the ground detail, the verges, gravel
//! and dirt tracks, the paved roads, the crowns and the walls.
//!
//! Bevy's defaults are those of a polished plastic (reflectance 0.5: 4 %
//! of the light mirrored head on, all of it at a grazing angle), and the
//! photographed materials bring their own roughness maps, several of them
//! far too smooth for a whole field (the meadow's mean is 0.26, volcanic
//! ash 0.47, gravel 0.49). Together they mirrored the sun: towards it, dry
//! slopes burnt out to white and every bump of the relief glittered.
//!
//! Real dry ground does the opposite. Measured soils, sands and grass show
//! next to no mirror reflection (Coulson 1966; Zhang & Voss 2006), are
//! brightest with the sun *behind* the viewer (their grains and blades
//! hide their own shadows: Oren & Nayar 1994, Kimes) and dry grass is
//! darkest looking into the sun (Salomonson 1966). Even a smooth, hard
//! clay playa seen into a sun 39° high is only 1.7 × as bright as from
//! above (Abdou 2001, Lunar Lake) – the bound of the tests here.
//!
//! So a material has a **reflectance** and a **least roughness** (its
//! texture's roughness counts only where it is rougher), dry and wet; the
//! shaders (`ground.wesl`, `road.wesl`) take them by layer from a uniform
//! and blend from dry to wet with the weather. Below a reflectance of 0.35
//! Bevy (after Filament) also fades the grazing mirror – `f90 =
//! 49.5 × 0.16 r²` –: the way to say that the hollows between grains and
//! blades swallow it. No texture, no pipeline variant.

use bevy::prelude::*;

use crate::ground::GROUND_LAYERS;

/// How a surface shines, dry and wet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sheen {
    /// `StandardMaterial::reflectance`, dry.
    pub reflectance: f32,
    /// The least perceptual roughness, dry.
    pub roughness: f32,
    /// The reflectance under a wet surface.
    pub wet_reflectance: f32,
    /// The perceptual roughness of the wet surface.
    pub wet_roughness: f32,
    /// The colour's factor when wet: water fills the pores, more light goes
    /// into the ground and less comes back.
    pub wet_colour: f32,
}

const fn sheen(dry: (f32, f32), wet: (f32, f32, f32)) -> Sheen {
    Sheen {
        reflectance: dry.0,
        roughness: dry.1,
        wet_reflectance: wet.0,
        wet_roughness: wet.1,
        wet_colour: wet.2,
    }
}

impl Sheen {
    /// The uniform's vector: x, y dry reflectance and least roughness,
    /// z, w the wet ones.
    pub const fn uniform(&self) -> Vec4 {
        Vec4::new(
            self.reflectance,
            self.roughness,
            self.wet_reflectance,
            self.wet_roughness,
        )
    }

    /// Reflectance and roughness at wetness `wet` (0 … 1) with the
    /// texture's roughness `texture` (the twin of the shaders).
    pub fn at(&self, texture: f32, wet: f32) -> (f32, f32) {
        let w = wet.clamp(0.0, 1.0);
        let dry = texture.max(self.roughness);
        (
            self.reflectance + (self.wet_reflectance - self.reflectance) * w,
            dry + (self.wet_roughness - dry) * w,
        )
    }

    /// A white (vertex coloured) material that shines like this, dry.
    pub fn material(&self) -> StandardMaterial {
        StandardMaterial {
            base_color: Color::WHITE,
            perceptual_roughness: self.roughness,
            reflectance: self.reflectance,
            ..default()
        }
    }
}

/// A film of water that closes over a hard, paved surface: the wet road's
/// mirror and its dark colour (Phase 9, S4), unchanged.
const WET_FILM: (f32, f32, f32) = (0.5, 0.2, 0.55);
/// The same on asphalt: soaked it is as dark as it always was (2.2 % of the
/// light), whatever its dry colour.
const WET_ASPHALT: (f32, f32, f32) = (0.5, 0.2, 0.28);

/// The table: material id of the library (`assets/materials.toml`) → its
/// sheen. Loose, grown or littered ground hides nearly all of the mirror
/// (0.08 – 0.15; the darker the ground, the less, or the rest would show);
/// wet, it drains: it shines, but more like leather than like glass –
/// water that stands (puddles) is drawn by the road's shader. What tells
/// wet ground from dry is its colour: soaked bare soil and sand keep 0.50 –
/// 0.65 of their brightness, stones and litter a little more, grass (most of
/// it still leaf) about two thirds; judged, not measured.
pub const TABLE: [(&str, Sheen); 20] = [
    // Dry grassland is darkest looking into the sun (Salomonson, NASA
    // 1966; sun 34° high), full vegetation bowl-shaped (Kimes): matt.
    ("meadow", sheen((0.12, 0.95), (0.20, 0.80, 0.68))),
    // Ploughed soil: a strong hot spot, shadows into the sun (NASA 1987).
    ("farmland", sheen((0.10, 0.95), (0.22, 0.80, 0.58))),
    // Litter, needles, moss: judged like the soils; no measurement found.
    ("forest_floor", sheen((0.10, 0.95), (0.22, 0.82, 0.65))),
    ("pine_floor", sheen((0.10, 0.95), (0.22, 0.82, 0.65))),
    // Weathered rock: smoother faces than soil, still no mirror.
    ("rock", sheen((0.15, 0.90), (0.28, 0.72, 0.72))),
    ("lava_rock", sheen((0.12, 0.90), (0.28, 0.72, 0.72))),
    // Stones and grit scatter back (Peltoniemi, FGI).
    ("scree", sheen((0.12, 0.95), (0.25, 0.78, 0.68))),
    ("gravel", sheen((0.15, 0.95), (0.25, 0.78, 0.68))),
    ("volcanic_ash", sheen((0.10, 0.95), (0.22, 0.80, 0.58))),
    // Dry sand: "a small specular component" (Oren & Nayar 1994); wet, its
    // forward peak passes the hot spot (Zhang & Voss 2006).
    ("sand", sheen((0.15, 0.95), (0.28, 0.72, 0.58))),
    ("black_sand", sheen((0.08, 0.95), (0.25, 0.75, 0.55))),
    // Snow scatters forward a little, more at a low sun; its relief takes
    // most of the peak (Hudson 2006). Wet: melting snow, ice crusts.
    ("snow", sheen((0.20, 0.85), (0.30, 0.70, 0.90))),
    // Moss and reed on damp ground.
    ("wetland", sheen((0.15, 0.90), (0.30, 0.70, 0.80))),
    // Tracks: the gravel and the soil above, a little compacted; wet mud
    // shines more than stones.
    ("gravel_road", sheen((0.15, 0.95), (0.28, 0.72, 0.70))),
    ("dirt_road", sheen((0.12, 0.95), (0.30, 0.70, 0.60))),
    // Asphalt has no strong peak dry (Meister, Hamburg: a specular albedo
    // of 0.001 – 0.011); worn, its stones are polished by the tyres.
    ("asphalt", sheen((0.20, 0.85), WET_ASPHALT)),
    ("asphalt_worn", sheen((0.25, 0.80), WET_FILM)),
    ("paving", sheen((0.22, 0.82), WET_FILM)),
    ("sidewalk", sheen((0.20, 0.88), WET_FILM)),
    ("kerb", sheen((0.22, 0.85), WET_FILM)),
];

/// The land-use colour map the near ground fades to: the far terrain's
/// light (`far_terrain::FAR_REFLECTANCE`), so the two meet without a
/// border.
pub const COLOUR_MAP: Sheen = sheen(
    (crate::far_terrain::FAR_REFLECTANCE, 1.0),
    (0.15, 0.90, 0.70),
);
/// Road paint: smoother than the asphalt under it.
pub const PAINT: Sheen = sheen((0.35, 0.65), WET_FILM);
/// Bitumen sealing lines: the one dry thing on a road that gleams.
pub const BITUMEN: Sheen = sheen((0.30, 0.60), WET_FILM);
/// Tufts, stones and litter standing on the ground (`ground_detail`):
/// like the ground around them. Fully rough: they have no texture.
pub const GROUND_DETAIL: Sheen = sheen((0.12, 1.0), (0.25, 0.78, 0.62));
/// Crowns, bushes, vines and crops: a leaf has a waxy skin, a crown of
/// thousands of them at all angles only a trace of it.
pub const LEAVES: Sheen = sheen((0.20, 1.0), (0.20, 1.0, 1.0));
/// Walls, fences, boulders and poles with vertex colours: weathered stone
/// and wood.
pub const STONE_AND_WOOD: Sheen = sheen((0.20, 1.0), (0.20, 1.0, 1.0));

/// The sheen of a material of the library; one that is not in the table
/// (a user's own) counts as soil.
pub fn of(id: &str) -> Sheen {
    TABLE
        .iter()
        .find(|(k, _)| *k == id)
        .map_or(SOIL, |(_, s)| *s)
}

const SOIL: Sheen = TABLE[1].1;

/// Entries of the ground's uniform: its layers, then [`COLOUR_MAP`].
pub const GROUND_SHEENS: usize = GROUND_LAYERS + 1;

/// The wet colour factors of `n` entries, packed by four like the layers'
/// sizes (`ground.wesl`, `road.wesl`: `wet_colour[i / 4][i % 4]`).
fn packed(factor: impl Fn(usize) -> f32, n: usize) -> [Vec4; 3] {
    let mut out = [Vec4::ONE; 3];
    for i in 0..n {
        out[i / 4][i % 4] = factor(i);
    }
    out
}

/// The ground's wet colour factors: its layers', then [`COLOUR_MAP`]'s.
pub fn ground_wet_colour<S: AsRef<str>>(ids: &[S]) -> [Vec4; 3] {
    packed(
        |i| {
            if i < GROUND_LAYERS {
                of(ids.get(i).map_or("", AsRef::as_ref)).wet_colour
            } else {
                COLOUR_MAP.wet_colour
            }
        },
        GROUND_SHEENS,
    )
}

/// The road layers' wet colour factors.
pub fn road_wet_colour() -> [Vec4; 3] {
    let ids = &ocw_assets::materials::ROAD_IDS;
    packed(|i| of(ids[i]).wet_colour, ids.len())
}

/// The ground's uniform for the materials `ids` in its layers.
pub fn ground<S: AsRef<str>>(ids: &[S]) -> [Vec4; GROUND_SHEENS] {
    std::array::from_fn(|i| {
        if i < GROUND_LAYERS {
            of(ids.get(i).map_or("", AsRef::as_ref)).uniform()
        } else {
            COLOUR_MAP.uniform()
        }
    })
}

/// Entries of the roads' uniform: the seven road layers, then lying snow,
/// [`PAINT`] and [`BITUMEN`] (`road.wesl`, `SHEEN_*`).
pub const ROAD_SHEENS: usize = ocw_assets::materials::ROAD_IDS.len() + 3;

/// The roads' uniform.
pub fn road() -> [Vec4; ROAD_SHEENS] {
    let ids = &ocw_assets::materials::ROAD_IDS;
    std::array::from_fn(|i| match i.checked_sub(ids.len()) {
        None => of(ids[i]).uniform(),
        Some(0) => of("snow").uniform(),
        Some(1) => PAINT.uniform(),
        Some(_) => BITUMEN.uniform(),
    })
}

#[cfg(test)]
mod tests;
