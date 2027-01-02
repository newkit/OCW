//! Leaves and needles on the closed tree crowns (spec 4.6.1 *Leaf and needle
//! patterns*, realism plan TX5): the crowns stay the few big flat sides they
//! are, and a neutral picture ([`CROWN_IDS`]) gives them the light and dark
//! of sprays of leaves, needles or a palm's leaflets.
//!
//! **Colour.** The picture is divided by its own mean. The vertex shader
//! tempers the brightest greens, shades the underside of a crown and
//! varies groups of trees in world metres. This continues past the end
//! of the leaf pattern ([`crate::quality::QualityPreset::crown_pattern`])
//! and on both meshes, including when there are no texture files.
//!
//! **Where.** A crown's vertices say only which picture it is
//! ([`code`], in the bark's place in `TEXCOORD_0.y`: no vertex got bigger).
//! The shader lays the picture on by the crown's place in the world, at its
//! real size: it takes the plane nearest to the surface's direction out of
//! 26 ([`plane`]), so nothing is stretched by more than [`MOST_STRETCH`], and
//! reads the picture once. The borders between the planes, and between the
//! pieces a plane is cut into so that no repeat shows, run raggedly through
//! the leaves. A palm's frond is a leaf of its own: its vertices carry the
//! place on it ([`Frond`]).
//!
//! **The flat sides.** A slow change of light and direction over 1 – 2 m
//! (`crown.wesl`'s `clump`) runs over their edges, which makes these less
//! seen; the outline stays. It is about half of what the patterns cost:
//! Medium leaves it out ([`crate::quality::QualityPreset::crown_waves`]).
//!
//! **One texture** holds all of a picture: brightness, slopes and roughness.
//! On the desktop it is a layer of the bark's array, in the browser a pack
//! of its own (no bark there).

use bevy::prelude::*;
use ocw_assets::materials::{BARK_IDS, CROWN_IDS};
use ocw_assets::plants::PATTERN_LIGHT;
use ocw_world::flora::Species;

use crate::bark::{BarkLook, encode};
use crate::material_stream::MaterialStream;
use crate::quality::{QualityPreset, RenderQuality, crown_fade_on};

/// How strong the patterns are drawn (%; `plants.crown_pattern`).
pub const CROWN_PATTERN_PERCENT: u16 = 100;
/// The most `plants.crown_pattern` takes.
pub const MOST_PERCENT: u16 = 200;

/// The pictures' first layer ([`crate::bark::encode`]): after the barks.
pub const FIRST_LAYER: usize = BARK_IDS.len();
pub const LEAF: usize = FIRST_LAYER;
pub const NEEDLE: usize = FIRST_LAYER + 1;
pub const PALM: usize = FIRST_LAYER + 2;
/// The place of the patterns' own numbers in [`BarkLook`]: x the strength,
/// y / z where they fade out (m), w the relief.
pub const LOOK: usize = FIRST_LAYER + CROWN_IDS.len() + 1;

/// The real width of a picture (m), in [`CROWN_IDS`] order (a test compares
/// it with the library's list).
pub const SIZES_M: [f32; CROWN_IDS.len()] = [2.4, 2.6, 1.15];
/// How much of the pictures' relief is drawn.
pub const RELIEF: f32 = 0.8;

/// The planes a crown's surface is laid on are this far apart, round and up
/// and down.
pub const SECTOR: f32 = std::f32::consts::FRAC_PI_4;
/// How far their borders stray (of a [`SECTOR`]).
pub const RAGGED: f32 = 0.2;
/// So nothing is stretched more than this.
pub const MOST_STRETCH: f32 = 1.45;

/// The pattern of a species' crown (index as [`LEAF`] …), or why it has
/// none.
pub fn layer_of(sp: Species) -> Result<usize, &'static str> {
    use Species::*;
    match sp {
        NorwaySpruce | SilverFir | DouglasFir | Larch | ScotsPine | CanaryPine | MountainPine => {
            Ok(NEEDLE)
        }
        // Rods and stiff narrow leaves: nearer to needles.
        Broom | DragonTree => Ok(NEEDLE),
        Beech | SycamoreMaple | FruitTree | SubtropicalFruit | Laurel | Eucalyptus | Oak | Ash
        | Alder | Willow | Lime | Chestnut | FayaHeath | Birch | GreenAlder | Tabaiba | Unknown => {
            Ok(LEAF)
        }
        DatePalm | SlenderPalm => Ok(PALM),
        Cardon | PricklyPear | Agave => Err("smooth flesh, no leaves"),
        Banana => Err("a few big smooth leaves, drawn as they are"),
    }
}

/// What the vertices of a crown with the pattern `layer` carry.
pub fn code(layer: usize) -> f32 {
    encode(layer, 0.0, 0.0)
}

/// The pattern on a palm's frond: the picture as wide as in reality for a
/// frond of a plant of `scale`, its rib in the middle, each frond from
/// another place on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frond {
    size_m: f32,
    start: f32,
}

impl Frond {
    /// `own`: the frond's own number (0 – 1).
    pub fn new(scale: f32, own: f32) -> Self {
        Self {
            size_m: SIZES_M[PALM - FIRST_LAYER] * scale,
            start: own.rem_euclid(1.0),
        }
    }

    /// Of a vertex `across` m beside the rib and `along` m from the root.
    pub fn code(&self, across: f32, along: f32) -> f32 {
        // (The rib of the second picture: never below 0.)
        encode(
            PALM,
            1.5 + across / self.size_m,
            self.start + along / self.size_m,
        )
    }
}

/// The plane a surface of the direction `n` (unit) is laid on, with its
/// borders strayed by `stray` (−1 … 1): the picture's right and up. The twin
/// of `crown.wesl`'s `plane`.
pub fn plane(n: Vec3, stray: Vec2) -> (Vec3, Vec3) {
    let az = (n.z.atan2(n.x) / SECTOR + RAGGED * stray.x).round() * SECTOR;
    let up = n.y.clamp(-1.0, 1.0).asin() / SECTOR + RAGGED * stray.y;
    let el = up.round().clamp(-2.0, 2.0) * SECTOR;
    (
        Vec3::new(az.sin(), 0.0, -az.cos()),
        Vec3::new(-az.cos() * el.sin(), el.cos(), -az.sin() * el.sin()),
    )
}

/// `plants.crown_pattern`: how strong the patterns are drawn (%); `None`: as
/// the quality level has it ([`CROWN_PATTERN_PERCENT`] or not at all).
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CrownSwitch(pub Option<u16>);

/// Whether this app is the browser's: its textures come over the network.
pub fn in_browser(stream: Option<&MaterialStream>) -> bool {
    cfg!(target_arch = "wasm32") || stream.is_some()
}

/// Whether the pictures are to be there (switched off for a comparison they
/// stay).
pub fn wanted(level: &QualityPreset, switch: CrownSwitch, browser: bool) -> bool {
    crown_fade_on(level, browser).is_some() || switch.0.is_some_and(|p| p > 0)
}

/// The patterns' numbers ([`LOOK`]) for a level and the switch; `None`: not
/// drawn.
pub fn mode(level: &QualityPreset, switch: CrownSwitch, browser: bool) -> Option<Vec4> {
    let own = crown_fade_on(level, browser);
    let percent = match (switch.0, own) {
        (Some(p), _) => p,
        (None, Some(_)) => CROWN_PATTERN_PERCENT,
        (None, None) => 0,
    };
    // (Switched on where the level has none: the phone's distance.)
    let [from, to] = own.unwrap_or(crate::quality::CROWN_FADE_PHONE_M);
    (percent > 0).then(|| Vec4::new(f32::from(percent) / 100.0, from, to, RELIEF))
}

/// Puts the patterns into the tree material's numbers: `have` which pictures
/// there are, in the array after `before` others; `waves` whether the slow
/// change is drawn too ([`crate::quality::QualityPreset::crown_waves`]).
pub fn put(
    look: &mut BarkLook,
    mode: Vec4,
    have: [bool; CROWN_IDS.len()],
    before: usize,
    waves: bool,
) {
    let waves = f32::from(u8::from(waves));
    look[LOOK] = mode;
    let mut slot = before;
    for (i, have) in have.into_iter().enumerate() {
        if have {
            slot += 1;
            look[FIRST_LAYER + 1 + i] = Vec4::new(SIZES_M[i], PATTERN_LIGHT, waves, slot as f32);
        }
    }
}

/// `plants.crown_pattern [PERCENT|off|auto]`.
fn register_commands(app: &mut App) {
    use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};
    app.console_command(ConsoleCommand::new(
        Permission::User,
        clap::Command::new("plants.crown_pattern")
            .about("The leaf and needle patterns on the tree crowns (spec 4.6.1): their strength in percent (0 – 200), off, or auto (the quality level's); without an argument: what is drawn")
            .arg(clap::Arg::new("strength").value_name("PERCENT|off|auto")),
        |world, m| {
            if let Some(v) = m.get_one::<String>("strength") {
                let to = match v.trim_end_matches('%') {
                    "auto" => None,
                    "off" => Some(0),
                    p => match p.parse::<u16>() {
                        Ok(p) if p <= MOST_PERCENT => Some(p),
                        _ => return Err(format!("`{v}`: a strength of 0 – {MOST_PERCENT} %, off or auto")),
                    },
                };
                world.insert_resource(CrownSwitch(to));
                return Ok(match to {
                    None => "crown patterns: as the quality level has them, from the next frame".into(),
                    Some(0) => "crown patterns: off from the next frame".into(),
                    Some(p) => format!("crown patterns: {p} % from the next frame"),
                });
            }
            let level = world
                .get_resource::<RenderQuality>()
                .map(|q| q.0)
                .unwrap_or_default();
            let browser = in_browser(world.get_resource::<MaterialStream>());
            let switch = *world.resource::<CrownSwitch>();
            let here = if browser {
                world
                    .get_resource::<crate::materials::MaterialLibrary>()
                    .is_some_and(|l| l.crowns.is_some())
            } else {
                world
                    .resource::<crate::bark::BarkPictures>()
                    .layers
                    .as_ref()
                    .is_some_and(|l| l.crowns.contains(&true))
            };
            Ok(match mode(&level, switch, browser) {
                None => "crown patterns off".into(),
                Some(m) => format!(
                    "crown patterns {:.0} %, fading from {} to {} m; pictures {}",
                    m.x * 100.0,
                    m.y,
                    m.z,
                    if here { "loaded" } else { "not loaded" }
                ),
            })
        },
    ));
}

pub struct CrownPlugin;

impl Plugin for CrownPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<CrownSwitch>();
        register_commands(app);
    }
}

#[cfg(test)]
mod tests;
