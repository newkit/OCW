//! Regional house styles (spec §4.6, §14 Phase 8 T4): the presets of
//! `assets/building-styles.toml` (built in) and how a building's look –
//! roof shape and height, eaves, walls, roof, windows – is resolved from its
//! OSM facts (`crate::buildings::BuildingTags`, section `BTAG`), its
//! measured roof colour (section `ROOF`, T3) and the preset of its region,
//! kind and use. Pure and deterministic: every choice a preset leaves to
//! chance is drawn from a hash of the building's position, so a house looks
//! the same on every machine and after every rebuild.
//!
//! Style selection follows the material sets (§4.6 `[[region]]`): by the
//! package's time zone, optionally a latitude / longitude box, and the
//! building's elevation (Alpine villages above the Rhine valley).

use std::collections::BTreeMap;
use std::sync::LazyLock;

use crate::buildings::{
    Building, BuildingKind, BuildingUse, Roof, RoofMaterial, RoofShape, WallMaterial,
};
use crate::look::RoofColour;
use glam::Vec2;
use serde::Deserialize;

use super::house_site::{BASEMENT_M, GARAGE_ROAD_M, SHUTTER_ROAD_M, Site};

/// The shipped style file.
pub const STYLES_TOML: &str = include_str!("../../../../assets/building-styles.toml");
/// Window styles the shader holds (window code 15 is the roof windows'
/// and dormers' detail on roof faces, `building.wesl`).
pub const MAX_WINDOW_STYLES: usize = 14;
/// Walls reach this far below the lowest ground (as the world builder's
/// `SINK_M`): the ground floor starts this much above the wall foot.
pub const SINK_M: f32 = 0.5;
/// Untagged buildings with a larger footprint (m²; farms excepted) get no
/// timber walls from the presets: apartment blocks and halls are plastered.
pub const TIMBER_MAX_AREA_M2: f32 = 350.0;
/// Least wall height left after the eaves come down (m).
pub const MIN_EAVE_M: f32 = 2.4;

/// The styles of the shipped file (parsed once; the file is checked by the
/// tests, so this cannot fail at run time).
pub static STYLES: LazyLock<BuildingStyles> = LazyLock::new(|| {
    BuildingStyles::parse(STYLES_TOML).unwrap_or_else(|e| panic!("building-styles.toml: {e:?}"))
});

/// A material layer of the building texture arrays
/// (`ocw_assets::materials::BUILDING_IDS` order); glass has no texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Layer {
    /// The Mediterranean barrel tile.
    RoofBarrel = 0,
    Plaster = 1,
    Timber = 2,
    /// Wooden shingles.
    RoofShingles = 3,
    Metal = 4,
    Brick = 5,
    Stone = 6,
    Concrete = 7,
    /// The flat interlocking clay tile of Central Europe.
    RoofInterlock = 8,
    RoofSlate = 9,
    /// Terracotta tiles of a roof terrace.
    TerraceTiles = 10,
    /// Dry volcanic stone, laid without mortar (walls beside the roads and
    /// terraces of Tenerife, [`super::wall_look`]).
    Basalt = 11,
    /// Untextured, glossy.
    Glass = 15,
}

/// Number of textured building layers.
pub const LAYERS: usize = 12;

impl Layer {
    /// The textured layers, in the order of the texture arrays.
    pub const TEXTURED: [Layer; LAYERS] = [
        Layer::RoofBarrel,
        Layer::Plaster,
        Layer::Timber,
        Layer::RoofShingles,
        Layer::Metal,
        Layer::Brick,
        Layer::Stone,
        Layer::Concrete,
        Layer::RoofInterlock,
        Layer::RoofSlate,
        Layer::TerraceTiles,
        Layer::Basalt,
    ];

    /// The library material id of a textured layer.
    pub fn material_id(self) -> Option<&'static str> {
        Some(match self {
            Layer::RoofBarrel => "roof_barrel",
            Layer::Plaster => "plaster",
            Layer::Timber => "timber",
            Layer::RoofShingles => "roof_shingles",
            Layer::Metal => "metal_sheet",
            Layer::Brick => "brick",
            Layer::Stone => "stone_wall",
            Layer::Concrete => "concrete",
            Layer::RoofInterlock => "roof_interlock",
            Layer::RoofSlate => "roof_slate",
            Layer::TerraceTiles => "terrace_tiles",
            Layer::Basalt => "basalt_wall",
            Layer::Glass => return None,
        })
    }

    /// The colour of the material itself (linear) without a library
    /// (with one: its measured mean, [`HouseLook::natural`]).
    pub fn fallback_colour(self) -> [f32; 3] {
        let srgb = match self {
            Layer::RoofBarrel | Layer::RoofInterlock => [0.55, 0.26, 0.18],
            Layer::Plaster => [0.88, 0.86, 0.81],
            Layer::Timber => [0.45, 0.32, 0.21],
            Layer::RoofShingles => [0.33, 0.25, 0.19],
            Layer::RoofSlate => [0.38, 0.40, 0.42],
            Layer::TerraceTiles => [0.68, 0.46, 0.30],
            Layer::Basalt => [0.32, 0.29, 0.26],
            Layer::Metal => [0.56, 0.58, 0.60],
            Layer::Brick => [0.56, 0.29, 0.22],
            Layer::Stone => [0.62, 0.58, 0.50],
            Layer::Concrete => [0.63, 0.63, 0.61],
            Layer::Glass => [0.10, 0.13, 0.16],
        };
        linear(srgb)
    }

    fn of_wall(m: WallMaterial) -> Self {
        match m {
            WallMaterial::Plaster => Layer::Plaster,
            WallMaterial::Timber => Layer::Timber,
            WallMaterial::Stone => Layer::Stone,
            WallMaterial::Brick => Layer::Brick,
            WallMaterial::Concrete => Layer::Concrete,
            WallMaterial::Glass => Layer::Glass,
            WallMaterial::Metal => Layer::Metal,
        }
    }

    /// The layer of a roof material (`tiles`: the region's clay tile) and,
    /// for wood and grass, the colour they are drawn in (sRGB).
    fn of_roof(m: RoofMaterial, tiles: TileKind) -> (Self, Option<[f32; 3]>) {
        match m {
            RoofMaterial::Tiles => (tiles.layer(), None),
            RoofMaterial::Slate => (Layer::RoofSlate, None),
            RoofMaterial::Metal => (Layer::Metal, None),
            RoofMaterial::Concrete => (Layer::Concrete, None),
            RoofMaterial::Glass => (Layer::Glass, None),
            RoofMaterial::Wood => (Layer::RoofShingles, Some([0.33, 0.25, 0.19])),
            RoofMaterial::Grass => (Layer::Concrete, Some([0.36, 0.42, 0.24])),
        }
    }
}

pub use super::colour::{linear, srgb};

/// Parses `#rgb` / `#rrggbb` (sRGB 0–1).
pub fn parse_hex(s: &str) -> Option<[f32; 3]> {
    let h = s.trim().strip_prefix('#')?;
    let v = |a: &str| u8::from_str_radix(a, 16).ok().map(|x| f32::from(x) / 255.0);
    match h.len() {
        6 => Some([v(&h[0..2])?, v(&h[2..4])?, v(&h[4..6])?]),
        3 => {
            let d = |i: usize| v(&h[i..=i]).map(|x| x * 17.0);
            Some([d(0)?, d(1)?, d(2)?])
        }
        _ => None,
    }
}

// --- The style file ---------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowFile {
    id: String,
    bay_m: f32,
    width_m: f32,
    height_m: f32,
    sill_m: f32,
    frame: String,
    #[serde(default)]
    shutters: Option<String>,
    #[serde(default)]
    shutter_kinds: Option<BTreeMap<String, f32>>,
    door: String,
    #[serde(default)]
    door_kinds: Option<BTreeMap<String, f32>>,
    #[serde(default = "door_width")]
    door_width_m: f32,
    #[serde(default = "door_height")]
    door_height_m: f32,
    #[serde(default)]
    shopfront: bool,
}

fn door_width() -> f32 {
    1.1
}

fn door_height() -> f32 {
    2.2
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PresetFile {
    roofs: Option<BTreeMap<String, f32>>,
    pitch: Option<f32>,
    eave_drop_m: Option<f32>,
    overhang_m: Option<f32>,
    parapet_m: Option<f32>,
    walls: Option<BTreeMap<String, f32>>,
    upper: Option<BTreeMap<String, f32>>,
    wall_colours: Option<Vec<String>>,
    roof_materials: Option<BTreeMap<String, f32>>,
    roof_colours: Option<Vec<String>>,
    tiles: Option<String>,
    slate_colours: Option<Vec<String>>,
    metal_colours: Option<Vec<String>>,
    flat_roofs: Option<BTreeMap<String, f32>>,
    terrace_colours: Option<Vec<String>>,
    coating_colours: Option<Vec<String>>,
    window: Option<String>,
    shutter_kinds: Option<BTreeMap<String, f32>>,
    door_kinds: Option<BTreeMap<String, f32>>,
    chimney: Option<f32>,
    dormers: Option<BTreeMap<String, f32>>,
    balconies: Option<BTreeMap<String, f32>>,
    entrances: Option<BTreeMap<String, f32>>,
    garage_doors: Option<BTreeMap<String, f32>>,
    bases: Option<BTreeMap<String, f32>>,
    base_colours: Option<Vec<String>>,
    plinth: Option<f32>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct StyleFile {
    id: String,
    name: String,
    #[serde(default)]
    time_zones: Vec<String>,
    #[serde(default)]
    bbox: Option<[f64; 4]>,
    #[serde(default)]
    min_elevation_m: Option<f64>,
    #[serde(default)]
    kind: BTreeMap<String, PresetFile>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    window: Vec<WindowFile>,
    style: Vec<StyleFile>,
}

// --- Resolved styles ---------------------------------------------------------

/// A window style (one per shader slot), colours linear.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowStyle {
    pub id: String,
    pub bay_m: f32,
    pub width_m: f32,
    pub height_m: f32,
    pub sill_m: f32,
    pub frame: [f32; 3],
    pub shutters: Option<[f32; 3]>,
    /// What the shutters are (`None`: the region's, [`Preset::shutters`]).
    pub shutter_kinds: Option<Mix<ShutterKind>>,
    pub door: [f32; 3],
    /// What the door is (`None`: the region's, [`Preset::doors`]).
    pub door_kinds: Option<Mix<DoorKind>>,
    pub door_width_m: f32,
    pub door_height_m: f32,
    pub shopfront: bool,
}

/// A weighted choice (sorted by name, weights > 0).
type Mix<T> = Vec<(T, f32)>;

/// A preset with its names checked; `None`: not set here.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Preset {
    pub roofs: Option<Mix<RoofShape>>,
    pub pitch: Option<f32>,
    pub eave_drop_m: Option<f32>,
    pub overhang_m: Option<f32>,
    pub parapet_m: Option<f32>,
    pub walls: Option<Mix<WallMaterial>>,
    /// The upper floors' material and its probability.
    pub upper: Option<Mix<WallMaterial>>,
    /// sRGB.
    pub wall_colours: Option<Vec<[f32; 3]>>,
    pub roof_materials: Option<Mix<RoofMaterial>>,
    /// sRGB.
    pub roof_colours: Option<Vec<[f32; 3]>>,
    /// The region's clay tile.
    pub tiles: Option<TileKind>,
    /// sRGB; `None`: the slate picture's own colour.
    pub slate_colours: Option<Vec<[f32; 3]>>,
    /// sRGB; `None`: the metal picture's own colour (a red sheet).
    pub metal_colours: Option<Vec<[f32; 3]>>,
    /// The covering of untagged flat roofs.
    pub flat_roofs: Option<Mix<FlatRoof>>,
    /// sRGB.
    pub terrace_colours: Option<Vec<[f32; 3]>>,
    /// sRGB.
    pub coating_colours: Option<Vec<[f32; 3]>>,
    /// Window style index (`Some(None)`: no windows).
    pub window: Option<Option<u8>>,
    /// The region's shutters and front doors, weights; one kind a house.
    pub shutters: Option<Mix<ShutterKind>>,
    pub doors: Option<Mix<DoorKind>>,
    pub chimney: Option<f32>,
    /// Dormers or roof windows on untagged pitched roofs, each kind with
    /// its probability (the kind for a tagged `roof:levels`).
    pub dormers: Option<Mix<Dormer>>,
    /// A balcony on the gable or the long side, with its probability.
    pub balconies: Option<Mix<BalconySide>>,
    /// The ground floor's entrance (spec 4.8.11, Q3 (a)): door only, door
    /// and garage door, door and roller shutter, weights.
    pub entrances: Option<Mix<GroundFloor>>,
    /// The garage doors' material (wood: swing doors, metal: sectional).
    pub garage_doors: Option<Mix<GarageMaterial>>,
    /// The base's (plinth's) material, weights.
    pub bases: Option<Mix<BaseKind>>,
    /// Painted bases' colours (sRGB).
    pub base_colours: Option<Vec<[f32; 3]>>,
    /// Probability of a low plinth (a raised ground floor with steps) on
    /// flat ground.
    pub plinth: Option<f32>,
}

/// How a house's shutters are made (realism plan TX29a): the cell of the
/// shutters' sheet in the houses' textures + 1
/// (`ocw_assets::joinery::SHUTTERS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ShutterKind {
    /// Slats in a frame.
    Louvred = 1,
    /// Two panels in a frame.
    Panelled = 2,
    /// Upright boards on two battens.
    Boarded = 3,
    /// Panels with a heart cut out of the upper one (Black Forest).
    Heart = 4,
}

impl ShutterKind {
    pub const ALL: [ShutterKind; 4] = [
        ShutterKind::Louvred,
        ShutterKind::Panelled,
        ShutterKind::Boarded,
        ShutterKind::Heart,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ShutterKind::Louvred => "louvred",
            ShutterKind::Panelled => "panelled",
            ShutterKind::Boarded => "boarded",
            ShutterKind::Heart => "heart",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|d| d.name() == s)
    }
}

/// How a house's front door is made (realism plan TX29a): the cell of the
/// doors' sheet + 1 (`ocw_assets::joinery::DOORS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DoorKind {
    /// No picture: a gate still drawn as one plain colour.
    Plain = 0,
    /// Six panels, the upper two glazed.
    Panelled = 1,
    /// Smooth, with a strip of glass and a long bar.
    Modern = 2,
    /// Upright boards on strap hinges (farms, barns).
    Boarded = 3,
    /// Broad boards with studs in a heavy frame (the Pyrenees, churches).
    Heavy = 4,
    /// Two narrow leaves with tall panels (the Canary Islands).
    Tall = 5,
}

impl DoorKind {
    pub const ALL: [DoorKind; 6] = [
        DoorKind::Plain,
        DoorKind::Panelled,
        DoorKind::Modern,
        DoorKind::Boarded,
        DoorKind::Heavy,
        DoorKind::Tall,
    ];

    pub fn name(self) -> &'static str {
        match self {
            DoorKind::Plain => "plain",
            DoorKind::Panelled => "panelled",
            DoorKind::Modern => "modern",
            DoorKind::Boarded => "boarded",
            DoorKind::Heavy => "heavy",
            DoorKind::Tall => "tall",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|d| d.name() == s)
    }
}

/// The clay tile of a region (realism stage TX1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TileKind {
    /// Flat interlocking tiles (Central Europe).
    #[default]
    Flat,
    /// Barrel tiles (the Mediterranean, the Canary Islands).
    Barrel,
}

impl TileKind {
    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "flat" => Some(TileKind::Flat),
            "barrel" => Some(TileKind::Barrel),
            _ => None,
        }
    }

    pub fn layer(self) -> Layer {
        match self {
            TileKind::Flat => Layer::RoofInterlock,
            TileKind::Barrel => Layer::RoofBarrel,
        }
    }
}

/// What an untagged flat roof is covered with (realism stage TX1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlatRoof {
    Concrete,
    /// Terracotta tiles.
    Terrace,
    /// A pale coating on render.
    Coating,
}

impl FlatRoof {
    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "concrete" => Some(FlatRoof::Concrete),
            "terrace" => Some(FlatRoof::Terrace),
            "coating" => Some(FlatRoof::Coating),
            _ => None,
        }
    }

    /// The covering that fits a roof colour measured in the orthophoto:
    /// no terracotta on white and grey roofs, no pale coating on roofs the
    /// colour of clay.
    fn fitting(self, measured: Option<RoofColour>) -> Self {
        let clay = measured_clay(measured);
        let warm = measured.is_some_and(|m| crate::looks::region_look::is_warm(m.rgb));
        match (self, clay) {
            (FlatRoof::Terrace, Some(false)) if !warm => FlatRoof::Coating,
            (FlatRoof::Coating, Some(true)) => FlatRoof::Terrace,
            (f, _) => f,
        }
    }
}

/// Whether the roof's measured colour is that of fired clay; `None`: not
/// measured (an OSM `roof:colour` is no measurement).
fn measured_clay(measured: Option<RoofColour>) -> Option<bool> {
    measured
        .filter(|m| m.origin == crate::look::RoofOrigin::Orthophoto)
        .map(|m| crate::looks::region_look::is_clay(m.rgb))
}

/// The ground floor's entrance (spec 4.8.11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub enum GroundFloor {
    #[default]
    Door,
    /// Door and garage door.
    Garage,
    /// Door and roller shutter (a garage or a shop front).
    Shutter,
}

impl GroundFloor {
    pub const ALL: [GroundFloor; 3] =
        [GroundFloor::Door, GroundFloor::Garage, GroundFloor::Shutter];

    pub fn name(self) -> &'static str {
        match self {
            GroundFloor::Door => "door",
            GroundFloor::Garage => "garage",
            GroundFloor::Shutter => "shutter",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|d| d.name() == s)
    }
}

/// A garage door's material.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GarageMaterial {
    Wood,
    Metal,
}

impl GarageMaterial {
    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "wood" => Some(GarageMaterial::Wood),
            "metal" => Some(GarageMaterial::Metal),
            _ => None,
        }
    }
}

/// The material of a building's base (plinth; spec 4.8.11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BaseKind {
    /// Natural stone, grey or warm (Black Forest, Alps).
    Stone,
    /// Rough render in a darker shade of the wall.
    Render,
    /// Exposed concrete.
    Concrete,
    /// Dark basalt (Tenerife).
    Basalt,
    /// A painted band (deep green, ochre, anthracite, …).
    Painted,
}

impl BaseKind {
    pub const ALL: [BaseKind; 5] = [
        BaseKind::Stone,
        BaseKind::Render,
        BaseKind::Concrete,
        BaseKind::Basalt,
        BaseKind::Painted,
    ];

    pub fn name(self) -> &'static str {
        match self {
            BaseKind::Stone => "stone",
            BaseKind::Render => "render",
            BaseKind::Concrete => "concrete",
            BaseKind::Basalt => "basalt",
            BaseKind::Painted => "painted",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|d| d.name() == s)
    }
}

/// What lights a storey in the roof (spec §14 Phase 8 T4, v3.26): near,
/// geometry on the roof; mid, a detail the shader paints on the roof faces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Dormer {
    /// A dormer with its own small gable roof.
    Gabled,
    /// A shed dormer: a wide front under a flatter slope.
    Shed,
    /// Roof windows in the slope.
    Window,
}

impl Dormer {
    pub const ALL: [Dormer; 3] = [Dormer::Gabled, Dormer::Shed, Dormer::Window];

    pub fn name(self) -> &'static str {
        match self {
            Dormer::Gabled => "gabled",
            Dormer::Shed => "shed",
            Dormer::Window => "window",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|d| d.name() == s)
    }
}

/// Where a balcony runs (spec §14 Phase 8 T4, v3.26).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BalconySide {
    /// Across a gable end (alpine chalets).
    Gable,
    /// Along an eave side (the Black Forest farms' gallery).
    Long,
}

impl BalconySide {
    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "gable" => Some(BalconySide::Gable),
            "long" => Some(BalconySide::Long),
            _ => None,
        }
    }
}

/// One regional style.
#[derive(Debug, Clone, PartialEq)]
pub struct Style {
    pub id: String,
    pub name: String,
    pub time_zones: Vec<String>,
    /// South, west, north, east (degrees).
    pub bbox: Option<[f64; 4]>,
    pub min_elevation_m: Option<f64>,
    /// Presets by kind or use name.
    pub presets: BTreeMap<String, Preset>,
}

/// All styles; the first is the default.
#[derive(Debug, Clone, PartialEq)]
pub struct BuildingStyles {
    pub windows: Vec<WindowStyle>,
    pub styles: Vec<Style>,
}

/// The preset key names: building kinds, then the finer uses.
pub fn kind_name(k: BuildingKind) -> &'static str {
    match k {
        BuildingKind::Other => "other",
        BuildingKind::House => "house",
        BuildingKind::Apartments => "apartments",
        BuildingKind::Commercial => "commercial",
        BuildingKind::Industrial => "industrial",
        BuildingKind::Farm => "farm",
        BuildingKind::Religious => "religious",
        BuildingKind::Public => "public",
        BuildingKind::Small => "small",
    }
}

fn mix<T: Copy>(
    m: &BTreeMap<String, f32>,
    what: &str,
    parse: impl Fn(&str) -> Option<T>,
    errors: &mut Vec<String>,
) -> Mix<T> {
    let mut out = Vec::new();
    for (k, w) in m {
        match parse(k) {
            Some(v) if w.is_finite() && *w >= 0.0 => {
                if *w > 0.0 {
                    out.push((v, *w));
                }
            }
            Some(_) => errors.push(format!("{what}: weight of {k} must be ≥ 0")),
            None => errors.push(format!("{what}: unknown name {k}")),
        }
    }
    out
}

fn colours(v: &[String], what: &str, errors: &mut Vec<String>) -> Vec<[f32; 3]> {
    let out: Vec<[f32; 3]> = v
        .iter()
        .filter_map(|c| {
            let p = parse_hex(c);
            if p.is_none() {
                errors.push(format!("{what}: bad colour {c}"));
            }
            p
        })
        .collect();
    if out.is_empty() {
        errors.push(format!("{what}: no colours"));
    }
    out
}

fn shutter_mix(
    m: &Option<BTreeMap<String, f32>>,
    what: &str,
    errors: &mut Vec<String>,
) -> Option<Mix<ShutterKind>> {
    let what = format!("{what} shutter_kinds");
    m.as_ref()
        .map(|m| mix(m, &what, ShutterKind::from_name, errors))
}

fn door_mix(
    m: &Option<BTreeMap<String, f32>>,
    what: &str,
    errors: &mut Vec<String>,
) -> Option<Mix<DoorKind>> {
    let what = format!("{what} door_kinds");
    m.as_ref()
        .map(|m| mix(m, &what, DoorKind::from_name, errors))
}

impl BuildingStyles {
    /// Parses and checks a style file: names of kinds, shapes, materials
    /// and windows, colours, weights, at least one style, the first one
    /// without a region (the default).
    pub fn parse(text: &str) -> Result<Self, Vec<String>> {
        let file: File = toml::from_str(text).map_err(|e| vec![e.to_string()])?;
        let mut errors = Vec::new();
        if file.window.len() > MAX_WINDOW_STYLES {
            errors.push(format!(
                "{} window styles, at most {MAX_WINDOW_STYLES}",
                file.window.len()
            ));
        }
        let mut windows = Vec::new();
        for w in &file.window {
            let c = |s: &str, errors: &mut Vec<String>| {
                parse_hex(s).map(linear).unwrap_or_else(|| {
                    errors.push(format!("window {}: bad colour {s}", w.id));
                    [0.0; 3]
                })
            };
            if w.bay_m <= 0.5 || w.width_m < 0.0 || w.width_m > w.bay_m {
                errors.push(format!(
                    "window {}: needs 0 ≤ width ≤ bay, bay > 0.5 m",
                    w.id
                ));
            }
            windows.push(WindowStyle {
                id: w.id.clone(),
                bay_m: w.bay_m,
                width_m: w.width_m,
                height_m: w.height_m,
                sill_m: w.sill_m,
                frame: c(&w.frame, &mut errors),
                shutters: w.shutters.as_deref().map(|s| c(s, &mut errors)),
                shutter_kinds: None,
                door: c(&w.door, &mut errors),
                door_kinds: None,
                door_width_m: w.door_width_m,
                door_height_m: w.door_height_m,
                shopfront: w.shopfront,
            });
        }
        for (w, f) in windows.iter_mut().zip(&file.window) {
            let what = format!("window {}", w.id);
            w.shutter_kinds = shutter_mix(&f.shutter_kinds, &what, &mut errors);
            w.door_kinds = door_mix(&f.door_kinds, &what, &mut errors);
            // Open, the leaves lie beside the window in their own bay.
            if w.shutters.is_some() && 2.0 * w.width_m > w.bay_m {
                errors.push(format!("{what}: no room for the open shutters"));
            }
        }
        let known_key = |k: &str| {
            BuildingKind::ALL.iter().any(|b| kind_name(*b) == k)
                || BuildingUse::from_name(k).is_some_and(|u| u != BuildingUse::Unknown)
        };
        let mut styles = Vec::new();
        for (i, s) in file.style.iter().enumerate() {
            if i == 0
                && (!s.time_zones.is_empty() || s.bbox.is_some() || s.min_elevation_m.is_some())
            {
                errors.push(format!(
                    "style {}: the first style is the default (no region)",
                    s.id
                ));
            }
            if i > 0 && s.time_zones.is_empty() {
                errors.push(format!("style {}: needs time_zones", s.id));
            }
            let mut presets = BTreeMap::new();
            for (k, p) in &s.kind {
                let what = format!("style {}, {k}", s.id);
                if !known_key(k) {
                    errors.push(format!("{what}: unknown kind or use"));
                }
                let window = p.window.as_deref().map(|w| {
                    if w == "none" {
                        None
                    } else {
                        let i = windows.iter().position(|x| x.id == w);
                        if i.is_none() {
                            errors.push(format!("{what}: unknown window {w}"));
                        }
                        i.map(|i| i as u8)
                    }
                });
                presets.insert(
                    k.clone(),
                    Preset {
                        roofs: p.roofs.as_ref().map(|m| {
                            mix(
                                m,
                                &format!("{what} roofs"),
                                RoofShape::from_name,
                                &mut errors,
                            )
                        }),
                        pitch: p.pitch,
                        eave_drop_m: p.eave_drop_m,
                        overhang_m: p.overhang_m,
                        parapet_m: p.parapet_m,
                        walls: p.walls.as_ref().map(|m| {
                            mix(
                                m,
                                &format!("{what} walls"),
                                WallMaterial::from_name,
                                &mut errors,
                            )
                        }),
                        upper: p.upper.as_ref().map(|m| {
                            mix(
                                m,
                                &format!("{what} upper"),
                                WallMaterial::from_name,
                                &mut errors,
                            )
                        }),
                        wall_colours: p
                            .wall_colours
                            .as_ref()
                            .map(|v| colours(v, &format!("{what} wall_colours"), &mut errors)),
                        roof_materials: p.roof_materials.as_ref().map(|m| {
                            mix(
                                m,
                                &format!("{what} roof_materials"),
                                RoofMaterial::from_name,
                                &mut errors,
                            )
                        }),
                        roof_colours: p
                            .roof_colours
                            .as_ref()
                            .map(|v| colours(v, &format!("{what} roof_colours"), &mut errors)),
                        tiles: p.tiles.as_deref().and_then(|t| {
                            let k = TileKind::from_name(t);
                            if k.is_none() {
                                errors.push(format!("{what}: unknown tiles {t}"));
                            }
                            k
                        }),
                        slate_colours: p
                            .slate_colours
                            .as_ref()
                            .map(|v| colours(v, &format!("{what} slate_colours"), &mut errors)),
                        metal_colours: p
                            .metal_colours
                            .as_ref()
                            .map(|v| colours(v, &format!("{what} metal_colours"), &mut errors)),
                        flat_roofs: p.flat_roofs.as_ref().map(|m| {
                            mix(
                                m,
                                &format!("{what} flat_roofs"),
                                FlatRoof::from_name,
                                &mut errors,
                            )
                        }),
                        terrace_colours: p
                            .terrace_colours
                            .as_ref()
                            .map(|v| colours(v, &format!("{what} terrace_colours"), &mut errors)),
                        coating_colours: p
                            .coating_colours
                            .as_ref()
                            .map(|v| colours(v, &format!("{what} coating_colours"), &mut errors)),
                        window,
                        shutters: shutter_mix(&p.shutter_kinds, &what, &mut errors),
                        doors: door_mix(&p.door_kinds, &what, &mut errors),
                        chimney: p.chimney,
                        dormers: p.dormers.as_ref().map(|m| {
                            mix(
                                m,
                                &format!("{what} dormers"),
                                Dormer::from_name,
                                &mut errors,
                            )
                        }),
                        balconies: p.balconies.as_ref().map(|m| {
                            mix(
                                m,
                                &format!("{what} balconies"),
                                BalconySide::from_name,
                                &mut errors,
                            )
                        }),
                        entrances: p.entrances.as_ref().map(|m| {
                            mix(
                                m,
                                &format!("{what} entrances"),
                                GroundFloor::from_name,
                                &mut errors,
                            )
                        }),
                        garage_doors: p.garage_doors.as_ref().map(|m| {
                            mix(
                                m,
                                &format!("{what} garage_doors"),
                                GarageMaterial::from_name,
                                &mut errors,
                            )
                        }),
                        bases: p.bases.as_ref().map(|m| {
                            mix(
                                m,
                                &format!("{what} bases"),
                                BaseKind::from_name,
                                &mut errors,
                            )
                        }),
                        base_colours: p
                            .base_colours
                            .as_ref()
                            .map(|v| colours(v, &format!("{what} base_colours"), &mut errors)),
                        plinth: p.plinth,
                    },
                );
            }
            styles.push(Style {
                id: s.id.clone(),
                name: s.name.clone(),
                time_zones: s.time_zones.clone(),
                bbox: s.bbox,
                min_elevation_m: s.min_elevation_m,
                presets,
            });
        }
        if styles.is_empty() {
            errors.push("no style".into());
        }
        // The default style's `other` must give every field: it is the end
        // of every lookup.
        if let Some(o) = styles.first().and_then(|s| s.presets.get("other")) {
            let complete = o.roofs.is_some()
                && o.pitch.is_some()
                && o.overhang_m.is_some()
                && o.parapet_m.is_some()
                && o.walls.as_ref().is_some_and(|w| !w.is_empty())
                && o.wall_colours.is_some()
                && o.roof_materials.as_ref().is_some_and(|w| !w.is_empty())
                && o.roof_colours.is_some()
                && o.window.is_some()
                && o.shutters.as_ref().is_some_and(|w| !w.is_empty())
                && o.doors.as_ref().is_some_and(|w| !w.is_empty())
                && o.chimney.is_some();
            if !complete {
                errors.push("the default style's `other` must set every field".into());
            }
        } else {
            errors.push("the default style needs an `other` preset".into());
        }
        if errors.is_empty() {
            Ok(Self { windows, styles })
        } else {
            Err(errors)
        }
    }

    /// The style for a building: of the styles listing the package's time
    /// zone (and containing `lat_lon` in their box), those whose
    /// `min_elevation_m` the building reaches; the highest such threshold
    /// wins; else the default.
    pub fn select(&self, time_zone: Option<&str>, lat_lon: (f64, f64), elevation: f64) -> usize {
        let Some(tz) = time_zone else {
            return 0;
        };
        self.styles
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(_, s)| s.time_zones.iter().any(|z| z == tz))
            .filter(|(_, s)| {
                s.bbox.is_none_or(|b| {
                    (b[0]..=b[2]).contains(&lat_lon.0) && (b[1]..=b[3]).contains(&lat_lon.1)
                })
            })
            .filter(|(_, s)| s.min_elevation_m.is_none_or(|m| elevation >= m))
            .max_by(|a, b| {
                let m = |s: &Style| s.min_elevation_m.unwrap_or(f64::NEG_INFINITY);
                m(a.1).total_cmp(&m(b.1)).then(b.0.cmp(&a.0))
            })
            .map_or(0, |(i, _)| i)
    }

    /// The lookup chain of presets for a building of `kind` and `use_` in
    /// style `style`: the style's use, its kind, the default's use (a
    /// garage stays a garage in every region), the style's `other`, the
    /// default's kind, the default's `other`.
    pub fn chain(
        &self,
        style: usize,
        kind: BuildingKind,
        use_: Option<BuildingUse>,
    ) -> Vec<&Preset> {
        let mut out = Vec::new();
        let s = &self.styles[style.min(self.styles.len() - 1)];
        let d = &self.styles[0];
        let u = use_
            .filter(|u| *u != BuildingUse::Unknown)
            .map(|u| u.name());
        for (st, key) in [
            (s, u),
            (s, Some(kind_name(kind))),
            (d, u),
            (s, Some("other")),
            (d, Some(kind_name(kind))),
            (d, Some("other")),
        ] {
            if let Some(p) = key.and_then(|k| st.presets.get(k)) {
                out.push(p);
            }
        }
        out
    }
}

/// The first preset in `chain` that sets a field.
fn field<'a, T>(chain: &[&'a Preset], f: impl Fn(&'a Preset) -> Option<&'a T>) -> Option<&'a T> {
    chain.iter().find_map(|p| f(p))
}

/// A deterministic number in [0, 1) for decision `k` of a building.
pub fn chance(seed: u64, k: u64) -> f32 {
    let mut h = seed ^ k.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^= h >> 33;
    h = h.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    h ^= h >> 33;
    (h >> 40) as f32 / (1u64 << 24) as f32
}

/// The seed of a building: its first outline point.
pub fn seed_of(b: &Building) -> u64 {
    let p = b.outline.first().copied().unwrap_or([0.0, 0.0]);
    (u64::from(p[0].to_bits()) << 32) ^ u64::from(p[1].to_bits()) ^ 0x5EED
}

fn pick<T: Copy>(m: &[(T, f32)], r: f32) -> Option<T> {
    let total: f32 = m.iter().map(|(_, w)| w).sum();
    if total <= 0.0 {
        return None;
    }
    let mut at = r * total;
    for (v, w) in m {
        if at < *w {
            return Some(*v);
        }
        at -= w;
    }
    m.last().map(|(v, _)| *v)
}

fn pick_colour(v: &[[f32; 3]], r: f32) -> Option<[f32; 3]> {
    (!v.is_empty()).then(|| v[((r * v.len() as f32) as usize).min(v.len() - 1)])
}

/// A drawn surface: material layer and colour (linear).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Surface {
    pub layer: Layer,
    pub colour: [f32; 3],
}

/// Everything the geometry needs to draw one building (heights absolute).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HouseSpec {
    pub shape: RoofShape,
    /// Roof height above the eaves (0 for flat roofs).
    pub roof_h: f32,
    /// The eaves (or the flat roof).
    pub eave_y: f32,
    /// Foot of the walls (below the ground, or above it for canopies and
    /// buildings on stilts).
    pub wall_bottom: f32,
    /// Floor of the ground storey (windows count from here).
    pub ground_y: f32,
    pub overhang: f32,
    pub parapet: f32,
    pub wall: Surface,
    /// Floors above the ground floor and the gables.
    pub upper: Surface,
    pub roof: Surface,
    /// Window style (index into [`BuildingStyles::windows`]).
    pub window: Option<u8>,
    /// The shutters of all its windows, if its window style has any.
    pub shutters: Option<ShutterKind>,
    pub door: DoorKind,
    pub levels: u8,
    pub storey_h: f32,
    pub chimney: bool,
    /// A roof on posts (`building=roof`, carports).
    pub canopy: bool,
    /// The roof is drawn over the polygon (straight skeleton, v3.26):
    /// `shape` is then hipped or gabled.
    pub skeleton: bool,
    /// Dormers or roof windows (pitched roofs; they need room in the roof).
    pub dormers: Option<Dormer>,
    /// A balcony (near detail; at least two storeys).
    pub balcony: Option<BalconySide>,
    /// The building's seed: its door, lit windows, chimney and dormers (a
    /// part has its building's).
    pub seed: u64,
    /// The ground floor on its site (spec 4.8.11): base, door, garage;
    /// default (no base): drawn as before, without the site.
    pub footing: Footing,
}

/// How a building stands on its site (spec 4.8.11): the base below the
/// ground floor, the door on the wall facing the road, a garage door or a
/// roller shutter. Default: no site known (the walls drawn as one from
/// `wall_bottom`, the door on the longest wall).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Footing {
    /// The base (plinth) from the wall's foot up to the ground floor, or
    /// (`per_side`) to the lowest storey the wall shows; `None`: drawn
    /// without a site.
    pub base: Option<Base>,
    /// The base is per side (decision 2026-12-25): the storeys go on below
    /// the ground floor down to each wall's own ground
    /// (`house_site::WallPlan::lower`); false: one base up to the ground
    /// floor, as before.
    pub per_side: bool,
    /// The door: on this outer wall, in this bay.
    pub door: Option<DoorAt>,
    pub garage: Option<GarageDoor>,
    /// The ground floor above the ground in front of the door (steps).
    pub raise: f32,
    pub entrance: GroundFloor,
}

/// The base of a building (spec 4.8.11): its material and colour, matched
/// to the wall, and the thin ledge line between base and wall.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Base {
    pub kind: BaseKind,
    pub surface: Surface,
    /// Linear RGB.
    pub ledge: [f32; 3],
}

/// The door's place: outer wall `wall`, bay `bay` (from the wall's first
/// point).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DoorAt {
    pub wall: u16,
    pub bay: u16,
}

/// The kind of a garage door.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GarageKind {
    /// Two wooden wings.
    Swing,
    /// Horizontal panels.
    Sectional,
    /// A roller shutter (garage or shop front).
    Roller,
}

/// A garage door or roller shutter in an outer wall.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GarageDoor {
    pub wall: u16,
    /// Its centre, metres along the wall from its first point.
    pub at_m: f32,
    pub width_m: f32,
    pub height_m: f32,
    /// Its threshold (the ground in front of it).
    pub bottom: f32,
    pub kind: GarageKind,
    pub surface: Surface,
}

/// A part's footing (spec 4.8.11): the parts of a building share its
/// ground floor, and their heights count from it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Given {
    pub ground_y: f32,
    pub mean: f32,
    pub high: f32,
    pub raise: f32,
}

impl HouseSpec {
    /// Top of the building (ridge, spire or parapet).
    pub fn top(&self) -> f32 {
        self.eave_y + self.roof_h.max(self.parapet)
    }

    /// The height of the storeys below the ground floor (m): the
    /// building's own, as the façade's shader draws it (whole decimetres).
    pub fn lower_storey_m(&self) -> f32 {
        (self.storey_h * 10.0).round() / 10.0
    }

    /// The top of the base below `down` storeys under the ground floor.
    pub fn base_top(&self, down: u32) -> f32 {
        self.ground_y - down as f32 * self.lower_storey_m()
    }
}

/// What the colours of the materials are (linear): the library's means,
/// else [`Layer::fallback_colour`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct HouseLook {
    pub means: Option<[[f32; 3]; LAYERS]>,
}

impl HouseLook {
    pub fn natural(&self, l: Layer) -> [f32; 3] {
        match (self.means, l) {
            (_, Layer::Glass) | (None, _) => l.fallback_colour(),
            (Some(m), l) => m[l as usize],
        }
    }
}

/// The roof over a polygon (straight skeleton) of a shape: gable-ended
/// shapes become gabled, the others hipped (spec §14 Phase 8 T4, v3.26).
pub fn skeleton_shape(shape: RoofShape) -> RoofShape {
    match shape {
        RoofShape::Flat => RoofShape::Flat,
        RoofShape::Gabled | RoofShape::Gambrel | RoofShape::Skillion => RoofShape::Gabled,
        RoofShape::Hipped | RoofShape::HalfHipped | RoofShape::Pyramidal | RoofShape::Mansard => {
            RoofShape::Hipped
        }
    }
}

/// Resolves a building's look from its OSM facts, its measured roof colour
/// and the preset chain of its style (see [`BuildingStyles::chain`]).
pub fn resolve(
    b: &Building,
    measured_roof: Option<RoofColour>,
    styles: &BuildingStyles,
    style: usize,
    look: &HouseLook,
) -> HouseSpec {
    resolve_seeded(b, seed_of(b), measured_roof, styles, style, look)
}

/// [`resolve`] with the seed of the random choices given: a part of a
/// building (`building:part`) is resolved with its building's seed, so the
/// parts share their plaster, tiles and timber unless OSM says otherwise.
pub fn resolve_seeded(
    b: &Building,
    seed: u64,
    measured_roof: Option<RoofColour>,
    styles: &BuildingStyles,
    style: usize,
    look: &HouseLook,
) -> HouseSpec {
    resolve_sited(b, seed, measured_roof, styles, style, look, None, None)
}

/// [`resolve_seeded`] on a measured site (spec 4.8.11): the ground floor at
/// the ground in front of the door on the wall facing the nearest road (Q1
/// (a)), the storeys counted from it and the base below (Q2 (a)), the
/// entrance by the regional style (Q3 (a)). `given`: a part's footing (its
/// building's ground floor).
#[allow(clippy::too_many_arguments)]
pub fn resolve_sited(
    b: &Building,
    seed: u64,
    measured_roof: Option<RoofColour>,
    styles: &BuildingStyles,
    style: usize,
    look: &HouseLook,
    site: Option<&Site>,
    given: Option<Given>,
) -> HouseSpec {
    let t = &b.tags;
    let chain = styles.chain(style, b.kind, t.building_use);
    let r = |k: u64| chance(seed, k);
    let canopy = t.building_use == Some(BuildingUse::Canopy);
    let lived_in = lived_in(b, canopy);
    let window = if canopy {
        None
    } else {
        field(&chain, |p| p.window.as_ref()).copied().flatten()
    };
    let wstyle = window_style(b, styles, style);
    let sited = site.filter(|_| !canopy && t.building_use != Some(BuildingUse::Chimney));
    let entry = sited.map(|s| entrance(b, s, wstyle, seed));
    let old_ground = b.base_y + SINK_M;
    let raise = match (entry.as_ref(), given) {
        (_, Some(g)) => g.raise,
        (Some(_), None) if lived_in && b.kind != BuildingKind::Commercial => {
            let p = field(&chain, |p| p.plinth.as_ref()).copied().unwrap_or(0.0);
            if r(30) < p { 0.3 + 0.3 * r(31) } else { 0.0 }
        }
        _ => 0.0,
    };
    let (ground_y, eave_base, foot) = match (sited, entry.as_ref()) {
        (Some(s), Some(e)) => {
            let ground_y = given.map_or(e.floor + raise, |g| g.ground_y);
            let (mean, high) = given.map_or((s.mean, s.high), |g| (g.mean, g.high));
            let eave = (ground_y + (b.eave_y - mean))
                .max(high + 2.0)
                .max(ground_y + MIN_EAVE_M);
            (ground_y, eave, b.base_y.min(s.low - SINK_M))
        }
        _ => (old_ground, b.eave_y, b.base_y),
    };
    // Roof shape and height.
    let rect = matches!(b.roof, Roof::Gabled { .. }) && b.outline.len() == 4;
    let bldg_h = match b.roof {
        Roof::Gabled { height_m } => height_m,
        Roof::Flat => 0.0,
    };
    let pitch = *field(&chain, |p| p.pitch.as_ref()).unwrap_or(&1.0);
    let skeleton = !rect && t.skeleton_roof_m.is_some();
    let (mut shape, mut roof_h, tagged_h) = if rect || skeleton {
        let shape = t.roof_shape.filter(|s| s.is_pitched()).unwrap_or_else(|| {
            field(&chain, |p| p.roofs.as_ref())
                .and_then(|m| pick(m, r(1)))
                .unwrap_or(RoofShape::Gabled)
        });
        let shape = if skeleton {
            skeleton_shape(shape)
        } else {
            shape
        };
        let base_h = if skeleton {
            t.skeleton_roof_m.unwrap_or(0.0)
        } else {
            bldg_h
        };
        match t.roof_height_m {
            Some(h) => (shape, h, true),
            None => (shape, base_h * pitch.clamp(0.2, 3.0), false),
        }
    } else if t.roof_shape == Some(RoofShape::Pyramidal)
        && let Some(h) = t.roof_height_m
    {
        (RoofShape::Pyramidal, h, true)
    } else {
        (RoofShape::Flat, 0.0, false)
    };
    if !shape.is_pitched() {
        roof_h = 0.0;
        shape = RoofShape::Flat;
    }
    // The eaves come down for the big farm roofs (untagged heights only).
    let mut eave_y = eave_base;
    if shape.is_pitched() && !tagged_h {
        let drop = field(&chain, |p| p.eave_drop_m.as_ref())
            .copied()
            .unwrap_or(0.0)
            .min(eave_base - ground_y - MIN_EAVE_M)
            .max(0.0);
        eave_y -= drop;
        roof_h += drop;
    }
    let min_h = t.min_height_m.unwrap_or(0.0);
    let wall_bottom = if canopy {
        // A slab: the roof's own thickness.
        eave_y - 0.35
    } else if min_h > 0.0 {
        (ground_y + min_h).min(eave_y - 0.5)
    } else {
        foot
    };
    // Walls.
    let natural = |l: Layer| look.natural(l);
    let big =
        outline_area(&b.outline) > TIMBER_MAX_AREA_M2 && !matches!(b.kind, BuildingKind::Farm);
    let wall_mat = t
        .wall
        .or_else(|| field(&chain, |p| p.walls.as_ref()).and_then(|m| pick(m, r(2))))
        .map(|m| {
            // Timber is for houses, farms and huts, not for blocks.
            if t.wall.is_none() && m == WallMaterial::Timber && big {
                WallMaterial::Plaster
            } else {
                m
            }
        })
        .unwrap_or(WallMaterial::Plaster);
    let wall_layer = Layer::of_wall(wall_mat);
    let plaster_colour = field(&chain, |p| p.wall_colours.as_ref())
        .and_then(|v| pick_colour(v, r(3)))
        .map(linear);
    let wall_colour = match (t.wall_colour, wall_layer) {
        (Some(c), _) => linear(c.map(|v| f32::from(v) / 255.0)),
        (None, Layer::Plaster) => plaster_colour.unwrap_or(natural(Layer::Plaster)),
        (None, l) => natural(l),
    };
    let wall = Surface {
        layer: wall_layer,
        colour: wall_colour,
    };
    let upper = match field(&chain, |p| p.upper.as_ref()) {
        // The upper floors only change when the walls are not tagged.
        Some(m) if t.wall.is_none() && t.wall_colour.is_none() => {
            let total: f32 = m.iter().map(|(_, w)| w).sum();
            if r(4) < total.min(1.0) {
                let up = pick(m, r(5))
                    .filter(|m| !(big && *m == WallMaterial::Timber))
                    .map(Layer::of_wall)
                    .unwrap_or(wall_layer);
                if up == wall_layer {
                    wall
                } else {
                    Surface {
                        layer: up,
                        colour: natural(up),
                    }
                }
            } else {
                wall
            }
        }
        _ => wall,
    };
    // Roof.
    // An untagged flat roof takes the region's covering (concrete, a
    // terracotta terrace, a pale coating), an untagged pitched one the
    // region's mix – but no slate or shingles where the orthophoto shows
    // the colour of clay.
    let tiles = field(&chain, |p| p.tiles.as_ref())
        .copied()
        .unwrap_or_default();
    let colour_of = |v: Option<&Vec<[f32; 3]>>, l: Layer| {
        v.and_then(|v| pick_colour(v, r(7)))
            .unwrap_or(srgb(natural(l)))
    };
    let of_material = |m: RoofMaterial| {
        let (layer, tint) = Layer::of_roof(m, tiles);
        let colour = tint.unwrap_or_else(|| match m {
            RoofMaterial::Tiles => colour_of(field(&chain, |p| p.roof_colours.as_ref()), layer),
            RoofMaterial::Slate => colour_of(field(&chain, |p| p.slate_colours.as_ref()), layer),
            RoofMaterial::Metal => colour_of(field(&chain, |p| p.metal_colours.as_ref()), layer),
            _ => srgb(natural(layer)),
        });
        (layer, colour)
    };
    let (roof_layer, default_roof) = match t.roof_material {
        Some(m) => of_material(m),
        None if !shape.is_pitched() => {
            let cover = field(&chain, |p| p.flat_roofs.as_ref())
                .and_then(|m| pick(m, r(6)))
                .unwrap_or(FlatRoof::Concrete)
                .fitting(measured_roof);
            match cover {
                FlatRoof::Concrete => of_material(RoofMaterial::Concrete),
                FlatRoof::Terrace => {
                    let v = field(&chain, |p| p.terrace_colours.as_ref());
                    (Layer::TerraceTiles, colour_of(v, Layer::TerraceTiles))
                }
                FlatRoof::Coating => {
                    let v = field(&chain, |p| p.coating_colours.as_ref());
                    (Layer::Plaster, colour_of(v, Layer::Plaster))
                }
            }
        }
        None => of_material(
            field(&chain, |p| p.roof_materials.as_ref())
                .and_then(|m| pick(m, r(6)))
                .filter(|m| {
                    measured_clay(measured_roof) != Some(true)
                        || !matches!(m, RoofMaterial::Slate | RoofMaterial::Wood)
                })
                .unwrap_or(RoofMaterial::Tiles),
        ),
    };
    // Measured (ROOF) first, then the tagged roof:colour like an OSM one.
    let measured = measured_roof.or(t.roof_colour.map(|rgb| RoofColour {
        rgb,
        origin: crate::look::RoofOrigin::Osm,
    }));
    let roof = Surface {
        layer: roof_layer,
        colour: linear(super::region_look::roof_colour(measured, default_roof)),
    };
    // Storeys and windows.
    let wall_h = (eave_y - ground_y).max(1.0);
    let levels = t
        .levels
        .map(|l| l.min(60))
        .unwrap_or_else(|| ((wall_h / 3.0).round() as u8).max(1))
        .max(1);
    let storey_h = (wall_h / f32::from(levels)).clamp(2.2, 6.0);
    let chimney = shape.is_pitched()
        && !canopy
        && r(8)
            < field(&chain, |p| p.chimney.as_ref())
                .copied()
                .unwrap_or(0.0);
    let overhang = if shape.is_pitched() {
        field(&chain, |p| p.overhang_m.as_ref())
            .copied()
            .unwrap_or(0.4)
            .clamp(0.0, 2.0)
    } else {
        0.0
    };
    let parapet = if shape.is_pitched() || canopy {
        0.0
    } else {
        field(&chain, |p| p.parapet_m.as_ref())
            .copied()
            .unwrap_or(0.0)
            .clamp(0.0, 1.5)
    };
    // Dormers and balconies where people live (spec §14 Phase 8 T4,
    // v3.26): `roof:levels` says whether the roof has a storey (the kind
    // then from the style, roof windows without one); untagged, the
    // style's chance.
    let chance_of = |m: &Mix<Dormer>| m.iter().map(|(_, w)| w).sum::<f32>().min(1.0);
    let dormer_mix = field(&chain, |p| p.dormers.as_ref());
    let dormers = if !shape.is_pitched() || !lived_in {
        None
    } else {
        match t.roof_levels {
            Some(0) => None,
            Some(_) => dormer_mix
                .and_then(|m| pick(m, r(10)))
                .or(Some(Dormer::Window)),
            None => dormer_mix
                .filter(|m| r(9) < chance_of(m))
                .and_then(|m| pick(m, r(10))),
        }
    };
    let balcony = field(&chain, |p| p.balconies.as_ref())
        .filter(|_| lived_in && levels >= 2)
        .filter(|m| r(11) < m.iter().map(|(_, w)| w).sum::<f32>().min(1.0))
        .and_then(|m| pick(m, r(12)));
    // One kind of shutters and doors a house: the window style's own (a
    // barn's boards), else the region's.
    let shutters = wstyle.filter(|w| w.shutters.is_some()).and_then(|w| {
        let kinds = w.shutter_kinds.as_ref();
        pick(kinds.or(field(&chain, |p| p.shutters.as_ref()))?, r(40))
    });
    let door = wstyle
        .and_then(|w| {
            let kinds = w.door_kinds.as_ref();
            pick(kinds.or(field(&chain, |p| p.doors.as_ref()))?, r(41))
        })
        .unwrap_or(DoorKind::Plain);
    HouseSpec {
        shape,
        roof_h,
        eave_y,
        wall_bottom,
        ground_y,
        overhang,
        parapet,
        wall,
        upper,
        roof,
        window,
        shutters,
        door,
        levels,
        storey_h,
        chimney,
        canopy,
        skeleton: skeleton && shape.is_pitched(),
        dormers,
        balcony,
        seed,
        footing: match (sited, entry) {
            (Some(s), Some(e)) => footing(
                b,
                s,
                &e,
                &FootingInput {
                    chain: &chain,
                    seed,
                    wall,
                    ground_y,
                    eave_y,
                    raise,
                    part: given.is_some(),
                    style: wstyle,
                    natural: &natural,
                },
            ),
            _ => Footing::default(),
        },
    }
}

/// Whether people live in a building (dormers, balconies, plinths).
fn lived_in(b: &Building, canopy: bool) -> bool {
    matches!(
        b.kind,
        BuildingKind::House | BuildingKind::Farm | BuildingKind::Apartments | BuildingKind::Other
    ) && !matches!(
        b.tags.building_use,
        Some(
            BuildingUse::Barn
                | BuildingUse::Garage
                | BuildingUse::Shed
                | BuildingUse::Greenhouse
                | BuildingUse::Canopy
                | BuildingUse::Church
                | BuildingUse::Chapel
        )
    ) && !canopy
}

/// The entrance side of a building on its site.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Entry {
    /// The entrance wall (outer) and its road's distance.
    wall: Option<usize>,
    road_m: Option<f32>,
    door: Option<DoorAt>,
    /// The ground in front of the door (or of the entrance wall's middle).
    floor: f32,
}

/// The entrance (spec 4.8.11 Q1 (a)): the wall facing the nearest road
/// (else the longest wall), the door's bay on it by the building's seed,
/// the ground in front of the door. A part's door stays only where its
/// ground is the building's floor (`house_site::plan_wall` checks it).
/// Where the door of `b` on its site goes (spec 4.8.11 Q1 (a)): on the
/// wall facing the nearest road (else the longest wall), in the bay the
/// seed picks. The same spot [`resolve_sited`] gives the door, so
/// `Site::read_door` can read the drawn ground in front of it first.
pub fn door_spot(
    b: &Building,
    s: &Site,
    style: Option<&WindowStyle>,
    seed: u64,
) -> Option<super::house_site::DoorSpot> {
    let wall = entrance_wall(b, s).0?;
    let g = s.wall(0, wall)?;
    let st = style?;
    let (count, scale) = bays(g.len, st.bay_m);
    if count == 0 {
        return None;
    }
    let k = ((chance(seed, 20) * count as f32) as u32).min(count - 1);
    let c = (k as f32 + 0.5) * g.len / count as f32;
    let half = st.door_width_m / scale / 2.0;
    Some(super::house_site::DoorSpot {
        wall,
        bay: k,
        a: c - half,
        b: c + half,
    })
}

/// The window style of `b` drawn in regional style `style` (none
/// for canopies), as [`resolve_sited`] picks it.
pub fn window_style<'a>(
    b: &Building,
    styles: &'a BuildingStyles,
    style: usize,
) -> Option<&'a WindowStyle> {
    if b.tags.building_use == Some(BuildingUse::Canopy) {
        return None;
    }
    let chain = styles.chain(style, b.kind, b.tags.building_use);
    field(&chain, |p| p.window.as_ref())
        .copied()
        .flatten()
        .and_then(|w| styles.windows.get(usize::from(w)))
}

/// The entrance wall and the distance to its road.
fn entrance_wall(b: &Building, s: &Site) -> (Option<usize>, Option<f32>) {
    match s.road_wall() {
        Some((w, d)) => (Some(w), Some(d)),
        None => (door_wall(&b.outline), None),
    }
}

fn entrance(b: &Building, s: &Site, style: Option<&WindowStyle>, seed: u64) -> Entry {
    let (wall, road_m) = entrance_wall(b, s);
    let ground = wall.and_then(|w| s.wall(0, w));
    let mut door = None;
    let mut floor = None;
    if let (Some(spot), Some(g)) = (door_spot(b, s, style, seed), ground) {
        // The highest ground in front of the door: the wall's samples and
        // the drawn ground read as the world check reads it (one reading
        // for the threshold and the check, spec 4.8.11 (d)).
        floor = g.span(spot.a, spot.b).map(|(_, hi)| {
            s.door_ground(spot.wall, spot.bay)
                .map_or(hi, |read| hi.max(read))
        });
        door = Some(DoorAt {
            wall: spot.wall as u16,
            bay: spot.bay as u16,
        });
    }
    let floor = floor
        .or_else(|| ground.and_then(|g| g.span(g.len / 2.0 - 0.6, g.len / 2.0 + 0.6).map(|v| v.1)))
        .unwrap_or(s.mean);
    Entry {
        wall,
        road_m,
        door,
        floor,
    }
}

/// What [`footing`] needs of the resolved building.
struct FootingInput<'a> {
    chain: &'a [&'a Preset],
    seed: u64,
    wall: Surface,
    ground_y: f32,
    eave_y: f32,
    raise: f32,
    part: bool,
    style: Option<&'a WindowStyle>,
    natural: &'a dyn Fn(Layer) -> [f32; 3],
}

/// Relative luminance of a linear colour.
pub fn luminance(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

fn scale3(c: [f32; 3], k: f32) -> [f32; 3] {
    c.map(|v| (v * k).clamp(0.0, 1.0))
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

/// A base colour matched to the wall (spec 4.8.11): a little of the wall's
/// hue, and always darker than the wall (at most 75 % of its luminance).
pub fn match_base(base: [f32; 3], wall: [f32; 3]) -> [f32; 3] {
    let lw = luminance(wall).max(1e-4);
    let hue = wall.map(|v| (v / lw).clamp(0.0, 3.0));
    let tinted = [0, 1, 2].map(|i| base[i] * (0.85 + 0.15 * hue[i]));
    let lb = luminance(tinted).max(1e-4);
    let cap = 0.75 * lw;
    if lb > cap {
        scale3(tinted, cap / lb)
    } else {
        tinted
    }
}

/// Garage door and roller shutter colours (sRGB) by kind.
const SHUTTER_COLOURS: [[f32; 3]; 4] = [
    [0.82, 0.83, 0.82],
    [0.62, 0.64, 0.65],
    [0.27, 0.29, 0.31],
    [0.9, 0.89, 0.85],
];
const WOOD_DOOR_COLOURS: [[f32; 3]; 4] = [
    [0.42, 0.29, 0.19],
    [0.55, 0.38, 0.24],
    [0.35, 0.24, 0.16],
    [0.30, 0.36, 0.27],
];
const METAL_DOOR_COLOURS: [[f32; 3]; 5] = [
    [0.9, 0.9, 0.88],
    [0.58, 0.6, 0.62],
    [0.25, 0.27, 0.29],
    [0.36, 0.43, 0.34],
    [0.47, 0.25, 0.2],
];

/// The base, the entrance and the garage door of a building on its site.
fn footing(b: &Building, s: &Site, e: &Entry, f: &FootingInput) -> Footing {
    let r = |k: u64| chance(f.seed, k);
    let natural = f.natural;
    // The base: material by region, colour matched to the wall.
    let kind = field(f.chain, |p| p.bases.as_ref())
        .and_then(|m| pick(m, r(33)))
        .unwrap_or(BaseKind::Render);
    let shade = 0.8 + 0.25 * r(34);
    let (layer, raw) = match kind {
        BaseKind::Stone => (Layer::Stone, scale3(natural(Layer::Stone), shade)),
        BaseKind::Render => (Layer::Plaster, scale3(f.wall.colour, 0.5 + 0.15 * r(34))),
        BaseKind::Concrete => (
            Layer::Concrete,
            scale3(natural(Layer::Concrete), 0.85 * shade),
        ),
        BaseKind::Basalt => (Layer::Stone, scale3(linear([0.24, 0.23, 0.22]), shade)),
        BaseKind::Painted => (
            Layer::Plaster,
            field(f.chain, |p| p.base_colours.as_ref())
                .and_then(|v| pick_colour(v, r(35)))
                .map(linear)
                .unwrap_or_else(|| scale3(f.wall.colour, 0.45)),
        ),
    };
    let colour = match_base(raw, f.wall.colour);
    let base = Base {
        kind,
        surface: Surface { layer, colour },
        ledge: lerp3(colour, f.wall.colour, 0.55),
    };
    let mut out = Footing {
        base: Some(base),
        per_side: super::house_site::base_per_side_on(),
        door: e.door,
        garage: None,
        raise: f.raise,
        entrance: GroundFloor::Door,
    };
    if f.part {
        return out;
    }
    // The entrance by region (Q3 (a)), weighted by what the building is.
    let t = &b.tags;
    let area = outline_area(&b.outline);
    let road = e.road_m.unwrap_or(f32::INFINITY);
    let use_ok = !matches!(
        t.building_use,
        Some(
            BuildingUse::Garage
                | BuildingUse::Shed
                | BuildingUse::Barn
                | BuildingUse::Greenhouse
                | BuildingUse::Church
                | BuildingUse::Chapel
                | BuildingUse::Hut
        )
    );
    let house =
        matches!(b.kind, BuildingKind::House) || (b.kind == BuildingKind::Other && area <= 220.0);
    let garage_ok = use_ok && house && road <= GARAGE_ROAD_M;
    let shutter_ok = use_ok
        && matches!(
            b.kind,
            BuildingKind::House
                | BuildingKind::Other
                | BuildingKind::Apartments
                | BuildingKind::Commercial
        )
        && road <= SHUTTER_ROAD_M;
    let default_mix = [
        (GroundFloor::Door, 0.5),
        (GroundFloor::Garage, 0.25),
        (GroundFloor::Shutter, 0.25),
    ];
    let mix: Vec<(GroundFloor, f32)> = field(f.chain, |p| p.entrances.as_ref())
        .map_or(default_mix.to_vec(), Clone::clone)
        .into_iter()
        .filter(|(g, _)| match g {
            GroundFloor::Door => true,
            GroundFloor::Garage => garage_ok,
            GroundFloor::Shutter => shutter_ok,
        })
        .collect();
    let want = pick(&mix, r(36)).unwrap_or(GroundFloor::Door);
    if want == GroundFloor::Door {
        return out;
    }
    let (Some(w), Some(st)) = (e.wall, f.style) else {
        return out;
    };
    let Some(g) = s.wall(0, w) else {
        return out;
    };
    let (kind, layer, colours): (GarageKind, Layer, &[[f32; 3]]) = match want {
        GroundFloor::Shutter => (GarageKind::Roller, Layer::Metal, &SHUTTER_COLOURS),
        _ => match field(f.chain, |p| p.garage_doors.as_ref()).and_then(|m| pick(m, r(37))) {
            Some(GarageMaterial::Wood) => (GarageKind::Swing, Layer::Timber, &WOOD_DOOR_COLOURS),
            _ => (GarageKind::Sectional, Layer::Metal, &METAL_DOOR_COLOURS),
        },
    };
    let colour = linear(colours[((r(38) * colours.len() as f32) as usize).min(colours.len() - 1)]);
    let (width, height) = match kind {
        GarageKind::Swing => (2.4, 2.1),
        GarageKind::Sectional => (2.5, 2.15),
        GarageKind::Roller => (2.4, 2.2),
    };
    let (count, scale) = bays(g.len, st.bay_m);
    if count < 2 {
        return out;
    }
    let bay_w = g.len / count as f32;
    let door_c = e.door.map(|d| {
        (
            (f32::from(d.bay) + 0.5) * bay_w,
            st.door_width_m / scale / 2.0,
        )
    });
    let start = ((r(39) * count as f32) as u32).min(count - 1);
    let floor = f.ground_y - f.raise;
    for j in 0..count {
        let k = (start + j) % count;
        if e.door.is_some_and(|d| u32::from(d.bay) == k) {
            continue;
        }
        let c = (k as f32 + 0.5) * bay_w;
        if c - width / 2.0 < 0.3 || c + width / 2.0 > g.len - 0.3 {
            continue;
        }
        if let Some((dc, hw)) = door_c
            && (c - dc).abs() < width / 2.0 + hw + 0.3
        {
            continue;
        }
        let Some((lo, hi)) = g.span(c - width / 2.0 - 0.3, c + width / 2.0 + 0.3) else {
            continue;
        };
        if hi - lo > 0.4 {
            continue; // not level in front of it
        }
        let entrance_level = hi <= floor + 0.15 && hi >= floor - 0.6;
        let basement = f.ground_y - hi >= BASEMENT_M && hi + height <= f.ground_y - 0.3;
        if !(entrance_level || basement) || hi + height > f.eave_y - 0.3 {
            continue;
        }
        out.garage = Some(GarageDoor {
            wall: w as u16,
            at_m: c,
            width_m: width,
            height_m: height,
            bottom: hi,
            kind,
            surface: Surface { layer, colour },
        });
        out.entrance = want;
        return out;
    }
    out
}

/// Window bays on a wall of `len` metres: (count, u scale).
pub fn bays(len: f32, bay: f32) -> (u32, f32) {
    if bay <= 0.0 || len < 0.6 * bay {
        return (0, 1.0);
    }
    let n = (len / bay).round().max(1.0);
    (n as u32, n * bay / len)
}

/// The wall that gets the door: the longest outer wall of at least 3 m.
pub fn door_wall(outline: &[[f32; 2]]) -> Option<usize> {
    let n = outline.len();
    (0..n)
        .map(|i| {
            let (a, b) = (Vec2::from(outline[i]), Vec2::from(outline[(i + 1) % n]));
            (i, a.distance(b))
        })
        .filter(|(_, l)| *l >= 3.0)
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
        .map(|(i, _)| i)
}

/// Footprint area of an outline (m²).
pub fn outline_area(outline: &[[f32; 2]]) -> f32 {
    (crate::buildings::signed_area(outline) / 2.0).abs() as f32
}

/// The resolved looks of a tile's buildings and of their parts.
#[derive(Debug, Clone, Default)]
pub struct TileSpecs {
    pub specs: Vec<HouseSpec>,
    /// Per building the looks of its parts (`Building::parts`, in order).
    pub parts: Vec<Vec<HouseSpec>>,
    /// Per building its site (spec 4.8.11; empty or `None`: drawn without
    /// one).
    pub sites: Vec<Option<Site>>,
    /// Per building its parts' sites.
    pub part_sites: Vec<Vec<Option<Site>>>,
}

impl TileSpecs {
    /// The top of building `i`: its own, or its highest part's.
    pub fn top(&self, i: usize) -> f32 {
        let own = self.specs.get(i).map_or(f32::MIN, HouseSpec::top);
        self.parts
            .get(i)
            .into_iter()
            .flatten()
            .map(HouseSpec::top)
            .fold(own, f32::max)
    }

    /// The site of building `i`.
    pub fn site(&self, i: usize) -> Option<&Site> {
        self.sites.get(i).and_then(Option::as_ref)
    }

    /// The site of part `k` of building `i`.
    pub fn part_site(&self, i: usize, k: usize) -> Option<&Site> {
        self.part_sites
            .get(i)
            .and_then(|v| v.get(k))
            .and_then(Option::as_ref)
    }
}

/// The look of each building of a package tile: the regional style chosen
/// by the package's time zone, the building's place and elevation
/// ([`BuildingStyles::select`]), resolved with its
/// measured roof colour (`roofs[i]`). Its parts take the building's style
/// and seed, and the measured roof colour when they cover at least 30 %
/// of the outline.
pub fn house_specs(
    pkg: &crate::package::WorldPackage,
    buildings: &[Building],
    roofs: &[Option<crate::look::RoofColour>],
    look: &HouseLook,
) -> TileSpecs {
    house_specs_sited(pkg, buildings, roofs, look, None)
}

/// [`house_specs`] on the drawn ground and the roads (spec 4.8.11): each
/// building's site measured, its ground floor at the ground in front of the
/// door on the wall facing the nearest road; `None`: as before.
pub fn house_specs_sited(
    pkg: &crate::package::WorldPackage,
    buildings: &[Building],
    roofs: &[Option<crate::look::RoofColour>],
    look: &HouseLook,
    src: Option<&super::house_site::SiteSource>,
) -> TileSpecs {
    let styles = &*STYLES;
    let proj = pkg.projection();
    let tz = pkg.time_zone.as_deref();
    let mut out = TileSpecs::default();
    for (i, b) in buildings.iter().enumerate() {
        let c = centroid(&b.outline);
        let ll = proj.unproject([f64::from(c.x), f64::from(c.y)]);
        let elevation = f64::from(b.base_y + SINK_M);
        let style = styles.select(tz, ll, elevation);
        let measured = roofs.get(i).copied().flatten();
        let seed = seed_of(b);
        let site = src.and_then(|s| measure_site(b, s, styles, style, seed));
        let spec = resolve_sited(b, seed, measured, styles, style, look, site.as_ref(), None);
        let given = site.as_ref().map(|s| Given {
            ground_y: spec.ground_y,
            mean: s.mean,
            high: s.high,
            raise: spec.footing.raise,
        });
        let area = outline_area(&b.outline);
        let mut part_sites = Vec::new();
        let parts = b
            .parts
            .list
            .iter()
            .map(|p| {
                let m = measured.filter(|_| outline_area(&p.outline) >= 0.3 * area);
                let ps = given
                    .and(src)
                    .and_then(|s| measure_site(p, s, styles, style, spec.seed));
                let h = resolve_sited(p, spec.seed, m, styles, style, look, ps.as_ref(), given);
                part_sites.push(ps);
                h
            })
            .collect();
        out.specs.push(spec);
        out.parts.push(parts);
        out.sites.push(site);
        out.part_sites.push(part_sites);
    }
    out
}

/// The site of `b` (spec 4.8.11): the ground round it measured, and the
/// drawn ground in front of its door read the way the world check reads it
/// (`Site::read_door`), so the ground floor and the door's threshold stand
/// on the ground the rider sees.
pub fn measure_site(
    b: &Building,
    src: &super::house_site::SiteSource,
    styles: &BuildingStyles,
    style: usize,
    seed: u64,
) -> Option<Site> {
    let mut site = Site::measure(&b.outline, &b.holes, src)?;
    if !super::house_site::door_read_on() {
        return Some(site);
    }
    let window = window_style(b, styles, style);
    if let Some(spot) = door_spot(b, &site, window, seed) {
        site.read_door(&b.outline, spot, src.ground);
    }
    Some(site)
}

/// The mean of a ring's points.
pub fn centroid(ring: &[[f32; 2]]) -> Vec2 {
    ring.iter().map(|p| Vec2::from(*p)).sum::<Vec2>() / ring.len().max(1) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buildings::BuildingTags;

    fn house(kind: BuildingKind, tags: BuildingTags, at: [f32; 2]) -> Building {
        Building {
            kind,
            outline: vec![
                at,
                [at[0] + 12.0, at[1]],
                [at[0] + 12.0, at[1] + 8.0],
                [at[0], at[1] + 8.0],
            ],
            holes: vec![],
            base_y: 449.5,
            eave_y: 456.0,
            roof: Roof::Gabled { height_m: 3.2 },
            tags,
            parts: Default::default(),
        }
    }

    fn style(id: &str) -> usize {
        STYLES.styles.iter().position(|s| s.id == id).unwrap()
    }

    const LOOK: HouseLook = HouseLook { means: None };

    /// The shipped file parses, every window fits the shader and every
    /// region has its style.
    #[test]
    fn the_shipped_styles_are_valid() {
        let s = BuildingStyles::parse(STYLES_TOML).unwrap_or_else(|e| panic!("{e:#?}"));
        assert_eq!(s.styles[0].id, "central");
        assert!(s.windows.len() <= MAX_WINDOW_STYLES);
        for id in ["alpine", "blackforest", "canary", "pyrenean"] {
            assert!(s.styles.iter().any(|x| x.id == id), "{id}");
        }
        // Mistakes are reported, not ignored.
        let bad = STYLES_TOML.replace("half-hipped = 0.1", "half_hiped = 0.1");
        let e = BuildingStyles::parse(&bad).unwrap_err();
        assert!(e.iter().any(|e| e.contains("half_hiped")), "{e:?}");
        let bad = STYLES_TOML.replace("window = \"farm\"", "window = \"barnyard\"");
        assert!(BuildingStyles::parse(&bad).is_err());
        assert!(BuildingStyles::parse("[[style]]\nid = \"x\"\nname = \"x\"\n").is_err());
    }

    /// Styles by time zone, box and elevation (spec §14 Phase 8 T4).
    #[test]
    fn styles_are_selected_by_region_and_elevation() {
        let s = &*STYLES;
        let vaduz = (47.14, 9.52);
        assert_eq!(
            s.select(Some("Europe/Vaduz"), vaduz, 455.0),
            0,
            "Rhine valley"
        );
        assert_eq!(
            s.select(Some("Europe/Vaduz"), vaduz, 1600.0),
            style("alpine")
        );
        assert_eq!(
            s.select(Some("Europe/Zurich"), vaduz, 900.0),
            style("alpine")
        );
        let bf = (47.95, 8.10);
        assert_eq!(
            s.select(Some("Europe/Berlin"), bf, 900.0),
            style("blackforest")
        );
        assert_eq!(s.select(Some("Europe/Berlin"), bf, 280.0), 0, "Freiburg");
        assert_eq!(
            s.select(Some("Europe/Berlin"), (52.5, 13.4), 900.0),
            0,
            "outside the box"
        );
        assert_eq!(
            s.select(Some("Atlantic/Canary"), (28.3, -16.5), 50.0),
            style("canary")
        );
        assert_eq!(
            s.select(Some("Europe/Andorra"), (42.507, 1.522), 1050.0),
            style("pyrenean"),
            "Andorra la Vella"
        );
        assert_eq!(
            s.select(Some("Europe/Paris"), (42.507, 1.522), 1050.0),
            0,
            "the French side keeps the default"
        );
        assert_eq!(s.select(None, vaduz, 1600.0), 0);
        assert_eq!(s.select(Some("Asia/Tokyo"), (35.0, 139.0), 0.0), 0);
    }

    #[test]
    fn presets_are_looked_up_along_the_chain() {
        let s = &*STYLES;
        // A Black Forest barn: the barn preset, then farm, then the default's barn …
        let chain = s.chain(
            style("blackforest"),
            BuildingKind::Farm,
            Some(BuildingUse::Barn),
        );
        assert!(chain.len() >= 4);
        assert_eq!(chain[0].eave_drop_m, Some(1.5));
        assert_eq!(chain[1].eave_drop_m, Some(2.5));
        // The default's `other` ends every chain.
        let chain = s.chain(style("canary"), BuildingKind::Public, None);
        assert_eq!(chain.last().unwrap(), &&s.styles[0].presets["other"]);
    }

    #[test]
    fn tagged_facts_win_over_the_preset() {
        let s = &*STYLES;
        let tags = BuildingTags {
            roof_shape: Some(RoofShape::Mansard),
            roof_height_m: Some(5.0),
            levels: Some(3),
            wall: Some(WallMaterial::Brick),
            wall_colour: Some([200, 60, 50]),
            roof_material: Some(RoofMaterial::Slate),
            ..Default::default()
        };
        let b = house(BuildingKind::House, tags, [10.0, 20.0]);
        // Even in Tenerife (flat roofs by default) the tagged mansard stays.
        let h = resolve(&b, None, s, style("canary"), &LOOK);
        assert_eq!(h.shape, RoofShape::Mansard);
        assert_eq!(h.roof_h, 5.0);
        assert_eq!(h.eave_y, 456.0, "no eave drop on a tagged height");
        assert_eq!(h.levels, 3);
        assert!((h.storey_h - 6.0 / 3.0).max(2.2) - h.storey_h < 1e-6);
        assert_eq!(h.wall.layer, Layer::Brick);
        assert_eq!(
            h.wall.colour,
            linear([200.0 / 255.0, 60.0 / 255.0, 50.0 / 255.0])
        );
        assert_eq!(h.upper, h.wall, "tagged walls have no other upper floors");
        assert_eq!(h.roof.layer, Layer::RoofSlate);
        // A tagged flat roof stays flat (the BLDG outline is not a rectangle then).
        let flat = Building {
            roof: Roof::Flat,
            ..house(BuildingKind::House, BuildingTags::default(), [0.0, 0.0])
        };
        let h = resolve(&flat, None, s, style("alpine"), &LOOK);
        assert_eq!((h.shape, h.roof_h), (RoofShape::Flat, 0.0));
        // A pyramid on a polygon (spire) with its height.
        let tower = Building {
            roof: Roof::Flat,
            outline: (0..8)
                .map(|i| {
                    let a = i as f32 * std::f32::consts::FRAC_PI_4;
                    [3.0 * a.cos(), 3.0 * a.sin()]
                })
                .collect(),
            tags: BuildingTags {
                roof_shape: Some(RoofShape::Pyramidal),
                roof_height_m: Some(12.0),
                ..Default::default()
            },
            ..house(BuildingKind::Religious, BuildingTags::default(), [0.0, 0.0])
        };
        let h = resolve(&tower, None, s, 0, &LOOK);
        assert_eq!((h.shape, h.roof_h), (RoofShape::Pyramidal, 12.0));
        assert_eq!(h.top(), 456.0 + 12.0);
    }

    /// Untagged buildings take their region's preset: flat roofs with a
    /// parapet in Tenerife, low pitch and wide eaves in the Alps, the big
    /// roof coming down on a Black Forest farm.
    #[test]
    fn regional_defaults_shape_untagged_houses() {
        let s = &*STYLES;
        let many = |kind: BuildingKind, st: usize| -> Vec<HouseSpec> {
            (0..200)
                .map(|i| {
                    let b = house(kind, BuildingTags::default(), [i as f32 * 37.0, 11.0]);
                    resolve(&b, None, s, st, &LOOK)
                })
                .collect()
        };
        let canary = many(BuildingKind::House, style("canary"));
        let flat = canary.iter().filter(|h| h.shape == RoofShape::Flat).count();
        assert!((130..=190).contains(&flat), "{flat} of 200 flat");
        assert!(
            canary
                .iter()
                .filter(|h| h.shape == RoofShape::Flat)
                .all(|h| h.parapet > 0.5)
        );
        // Big untagged blocks are not timber.
        let block = Building {
            outline: vec![[0.0, 0.0], [40.0, 0.0], [40.0, 20.0], [0.0, 20.0]],
            ..house(
                BuildingKind::Apartments,
                BuildingTags::default(),
                [0.0, 0.0],
            )
        };
        for i in 0..50 {
            let b = Building {
                outline: block
                    .outline
                    .iter()
                    .map(|p| [p[0] + i as f32 * 50.0, p[1]])
                    .collect(),
                ..block.clone()
            };
            let h = resolve(&b, None, s, style("alpine"), &LOOK);
            assert!(h.wall.layer != Layer::Timber && h.upper.layer != Layer::Timber);
        }
        let alpine = many(BuildingKind::House, style("alpine"));
        assert!(alpine.iter().all(|h| h.shape == RoofShape::Gabled));
        assert!(alpine.iter().all(|h| (h.roof_h - 3.2 * 0.6).abs() < 1e-5));
        assert!(alpine.iter().all(|h| h.overhang >= 1.0));
        assert!(alpine.iter().any(|h| h.upper.layer == Layer::Timber));
        let farms = many(BuildingKind::Farm, style("blackforest"));
        assert!(
            farms
                .iter()
                .all(|h| matches!(h.shape, RoofShape::Hipped | RoofShape::HalfHipped))
        );
        // Eaves 2.5 m lower, the ridge as high as the roof's pitch makes it.
        let h = &farms[0];
        assert!((h.eave_y - (456.0 - 2.5)).abs() < 1e-4);
        assert!((h.eave_y + h.roof_h - (456.0 + 3.2 * 1.25)).abs() < 1e-4);
        // Central: gabled, hipped and half-hipped houses, clay tile colours varied.
        let central = many(BuildingKind::House, 0);
        for shape in [RoofShape::Gabled, RoofShape::Hipped, RoofShape::HalfHipped] {
            assert!(central.iter().any(|h| h.shape == shape), "{shape:?}");
        }
        let colours: std::collections::BTreeSet<String> = central
            .iter()
            .map(|h| format!("{:?}", h.roof.colour))
            .collect();
        assert!(colours.len() >= 4);
        // Deterministic: the same house resolves the same.
        assert_eq!(many(BuildingKind::House, 0), central);
    }

    #[test]
    fn roof_colours_measured_first() {
        let s = &*STYLES;
        let b = house(BuildingKind::House, BuildingTags::default(), [0.0, 0.0]);
        let measured = RoofColour {
            rgb: [90, 90, 90],
            origin: crate::look::RoofOrigin::Orthophoto,
        };
        let h = resolve(&b, Some(measured), s, 0, &LOOK);
        assert_eq!(h.roof.colour, linear([90.0 / 255.0; 3]));
        // A tagged roof:colour without a measurement: a quarter towards the default.
        let red = Building {
            tags: BuildingTags {
                roof_colour: Some([255, 0, 0]),
                ..Default::default()
            },
            ..b.clone()
        };
        let h = resolve(&red, None, s, 0, &LOOK);
        let c = srgb(h.roof.colour);
        assert!(c[0] > 0.8 && c[1] < 0.2, "{c:?}");
    }

    #[test]
    fn canopies_storeys_and_stilts() {
        let s = &*STYLES;
        let canopy = Building {
            kind: BuildingKind::Small,
            roof: Roof::Flat,
            tags: BuildingTags {
                building_use: Some(BuildingUse::Canopy),
                ..Default::default()
            },
            ..house(BuildingKind::Small, BuildingTags::default(), [0.0, 0.0])
        };
        let h = resolve(&canopy, None, s, 0, &LOOK);
        assert!(h.canopy && h.window.is_none() && h.parapet == 0.0);
        // An industrial chimney: a plain concrete shaft – no windows, no
        // parapet, eaves or roof chimney, in every style.
        for style in 0..s.styles.len() {
            let chimney = Building {
                kind: BuildingKind::Industrial,
                roof: Roof::Flat,
                tags: BuildingTags {
                    building_use: Some(BuildingUse::Chimney),
                    ..Default::default()
                },
                ..house(
                    BuildingKind::Industrial,
                    BuildingTags::default(),
                    [0.0, 0.0],
                )
            };
            let h = resolve(&chimney, None, s, style, &LOOK);
            assert!(
                h.window.is_none() && h.parapet == 0.0 && h.overhang == 0.0,
                "{h:?}"
            );
            assert!(!h.chimney && !h.shape.is_pitched());
            assert_eq!(h.wall.layer, Layer::Concrete);
        }
        assert!((h.wall_bottom - (h.eave_y - 0.35)).abs() < 1e-5);
        // Storeys from the wall height (6 m: two of 3 m) when untagged.
        let b = house(
            BuildingKind::Apartments,
            BuildingTags::default(),
            [5.0, 5.0],
        );
        let h = resolve(&b, None, s, 0, &LOOK);
        assert_eq!(h.levels, 2);
        assert!((h.storey_h - 3.0).abs() < 1e-5);
        assert_eq!(
            h.window,
            STYLES
                .windows
                .iter()
                .position(|w| w.id == "apartments")
                .map(|i| i as u8)
        );
        // On stilts: walls from min_height.
        let stilts = Building {
            tags: BuildingTags {
                min_height_m: Some(3.0),
                ..Default::default()
            },
            ..b
        };
        let h = resolve(&stilts, None, s, 0, &LOOK);
        assert!((h.wall_bottom - (450.0 + 3.0)).abs() < 1e-5);
    }

    #[test]
    fn chance_is_uniform_enough_and_picks_follow_weights() {
        let n = 10_000;
        let mean: f32 = (0..n).map(|i| chance(i, 3)).sum::<f32>() / n as f32;
        assert!((mean - 0.5).abs() < 0.02, "{mean}");
        assert!((0..n).all(|i| (0.0..1.0).contains(&chance(i, 7))));
        let m = [(1, 3.0), (2, 1.0)];
        assert_eq!(pick(&m, 0.0), Some(1));
        assert_eq!(pick(&m, 0.74), Some(1));
        assert_eq!(pick(&m, 0.76), Some(2));
        assert_eq!(pick::<u8>(&[], 0.5), None);
        assert_eq!(parse_hex("#fff"), Some([1.0; 3]));
        assert_eq!(parse_hex("#000000"), Some([0.0; 3]));
        assert_eq!(parse_hex("red"), None);
    }

    /// Untagged buildings of `kind` and `use_` in style `st`, 600 of them.
    fn untagged(st: &str, kind: BuildingKind, use_: Option<BuildingUse>) -> Vec<HouseSpec> {
        (0..600)
            .map(|i| {
                let tags = BuildingTags {
                    building_use: use_,
                    ..Default::default()
                };
                let b = house(kind, tags, [i as f32 * 23.0, i as f32 * 7.0]);
                resolve(&b, None, &STYLES, style(st), &LOOK)
            })
            .collect()
    }

    /// The share of `layer` among the pitched (or the flat) roofs of `v`.
    fn share(v: &[HouseSpec], pitched: bool, layer: Layer) -> f32 {
        let of: Vec<_> = v
            .iter()
            .filter(|h| h.shape.is_pitched() == pitched)
            .collect();
        assert!(of.len() > 50, "{} roofs", of.len());
        of.iter().filter(|h| h.roof.layer == layer).count() as f32 / of.len() as f32
    }

    /// The right roofs (realism stage TX1): flat clay tiles and no slate on
    /// the untagged houses of the Black Forest and the Rhine plain, slate on
    /// nearly every roof in Andorra, barrel tiles only in Tenerife.
    #[test]
    fn untagged_roofs_follow_their_region() {
        use BuildingKind::*;
        for st in ["central", "blackforest"] {
            for kind in [Other, House, Apartments, Farm] {
                let v = untagged(st, kind, None);
                assert_eq!(share(&v, true, Layer::RoofSlate), 0.0, "{st} {kind:?}");
                assert_eq!(share(&v, true, Layer::RoofBarrel), 0.0, "{st} {kind:?}");
                let tiles = share(&v, true, Layer::RoofInterlock);
                assert!(tiles > 0.69, "{st} {kind:?}: {tiles}");
            }
        }
        // Shingles: a few in the Black Forest, more on its farms.
        let shingles = |kind| {
            share(
                &untagged("blackforest", kind, None),
                true,
                Layer::RoofShingles,
            )
        };
        let (houses, farms) = (shingles(House), shingles(Farm));
        assert!((0.005..0.07).contains(&houses), "{houses}");
        assert!((0.10..0.20).contains(&farms), "{farms}");
        // The Alps: mostly tiles, some slate.
        let alpine = untagged("alpine", House, None);
        assert!(share(&alpine, true, Layer::RoofInterlock) > 0.6);
        assert!((0.05..0.16).contains(&share(&alpine, true, Layer::RoofSlate)));
        // Andorra: every kind of house, the barns too.
        for (kind, use_) in [
            (Other, None),
            (House, None),
            (Apartments, None),
            (Commercial, None),
            (Farm, None),
            (Farm, Some(BuildingUse::Barn)),
            (Religious, None),
            (Public, None),
        ] {
            let slate = share(&untagged("pyrenean", kind, use_), true, Layer::RoofSlate);
            assert!(slate >= 0.85, "{kind:?} {use_:?}: {slate}");
        }
        // Its metal roofs are grey or brown, not the sheet picture's red.
        for h in untagged("pyrenean", House, None) {
            if h.roof.layer == Layer::Metal {
                let [r, _, b] = h.roof.colour;
                assert!(r < 3.0 * b, "{:?}", h.roof.colour);
            }
        }
        // Tenerife's tiled roofs keep the barrel tile.
        let canary = untagged("canary", House, None);
        assert_eq!(share(&canary, true, Layer::RoofBarrel), 1.0);
    }

    /// Tenerife's untagged flat roofs are terraces or pale coatings, bare
    /// concrete about one in ten; elsewhere they stay concrete (TX1).
    #[test]
    fn flat_roofs_of_tenerife_are_terraces() {
        use BuildingKind::*;
        for kind in [
            Other, House, Apartments, Commercial, Industrial, Farm, Small,
        ] {
            let v = untagged("canary", kind, None);
            let bare = share(&v, false, Layer::Concrete);
            assert!((0.02..0.14).contains(&bare), "{kind:?}: {bare}");
        }
        let v = untagged("canary", House, None);
        let terrace = share(&v, false, Layer::TerraceTiles);
        assert!((0.42..0.58).contains(&terrace), "{terrace}");
        assert!(
            v.iter()
                .filter(|h| h.roof.layer == Layer::Plaster)
                .all(|h| srgb(h.roof.colour).iter().all(|c| *c > 0.55)),
            "coatings are pale"
        );
        for (st, use_) in [
            ("canary", BuildingUse::Canopy),
            ("canary", BuildingUse::Chimney),
            ("central", BuildingUse::Garage),
        ] {
            let v = untagged(st, Small, Some(use_));
            assert!(
                v.iter()
                    .filter(|h| !h.shape.is_pitched())
                    .all(|h| h.roof.layer == Layer::Concrete),
                "{st} {use_:?}"
            );
        }
    }

    /// `roof:material` wins over every regional share, flat or pitched:
    /// "slate" is the slate picture, "wood" the shingles, "roof_tiles" the
    /// region's tile (TX1).
    #[test]
    fn a_tagged_roof_material_wins_in_every_region() {
        for st in ["central", "alpine", "blackforest", "canary", "pyrenean"] {
            let tile = if st == "canary" {
                Layer::RoofBarrel
            } else {
                Layer::RoofInterlock
            };
            for (m, layer) in [
                (RoofMaterial::Slate, Layer::RoofSlate),
                (RoofMaterial::Wood, Layer::RoofShingles),
                (RoofMaterial::Tiles, tile),
                (RoofMaterial::Concrete, Layer::Concrete),
                (RoofMaterial::Metal, Layer::Metal),
            ] {
                for roof in [Roof::Flat, Roof::Gabled { height_m: 3.0 }] {
                    for i in 0..40 {
                        let tags = BuildingTags {
                            roof_material: Some(m),
                            ..Default::default()
                        };
                        let b = Building {
                            roof,
                            ..house(BuildingKind::House, tags, [i as f32 * 19.0, 4.0])
                        };
                        // Whatever colour the orthophoto shows.
                        for measured in [None, photo([170, 90, 60]), photo([200, 200, 195])] {
                            let h = resolve(&b, measured, &STYLES, style(st), &LOOK);
                            assert_eq!(h.roof.layer, layer, "{st} {m:?}");
                        }
                    }
                }
            }
        }
    }

    fn photo(rgb: [u8; 3]) -> Option<RoofColour> {
        Some(RoofColour {
            rgb,
            origin: crate::look::RoofOrigin::Orthophoto,
        })
    }

    /// A measured roof colour decides between the region's pictures (TX1):
    /// no white terracotta, no red slate.
    #[test]
    fn measured_colours_pick_a_fitting_picture() {
        let (clay, pale) = (photo([168, 98, 72]), photo([205, 200, 190]));
        for i in 0..200 {
            let at = [i as f32 * 29.0, 3.0];
            let flat = Building {
                roof: Roof::Flat,
                ..house(BuildingKind::House, BuildingTags::default(), at)
            };
            let on = |b: &Building, m, st: &str| resolve(b, m, &STYLES, style(st), &LOOK).roof;
            let red = on(&flat, clay, "canary");
            assert!(matches!(red.layer, Layer::TerraceTiles | Layer::Concrete));
            assert_eq!(red.colour, linear([168.0, 98.0, 72.0].map(|v| v / 255.0)));
            let white = on(&flat, pale, "canary").layer;
            assert!(matches!(white, Layer::Plaster | Layer::Concrete));
            // A pale pink block keeps its region's choice, in its colour.
            let pink = on(&flat, photo([214, 186, 170]), "canary");
            assert_eq!(pink.layer, on(&flat, None, "canary").layer);
            let church = house(BuildingKind::Religious, BuildingTags::default(), at);
            assert_eq!(on(&church, clay, "central").layer, Layer::RoofInterlock);
        }
    }

    fn l_shape(at: [f32; 2]) -> Building {
        let pts = [
            [0.0, 0.0],
            [20.0, 0.0],
            [20.0, 8.0],
            [8.0, 8.0],
            [8.0, 20.0],
            [0.0, 20.0],
        ];
        Building {
            outline: pts.iter().map(|p| [p[0] + at[0], p[1] + at[1]]).collect(),
            roof: Roof::Flat,
            ..house(
                BuildingKind::House,
                BuildingTags {
                    skeleton_roof_m: Some(3.2),
                    ..Default::default()
                },
                at,
            )
        }
    }

    /// A pitched roof over a polygon (v3.26): the style's or the tagged
    /// shape, as a hipped or gabled skeleton roof; its height scaled by the
    /// style's pitch unless tagged; flat where the style says so.
    #[test]
    fn polygon_roofs_take_the_style_or_the_tagged_shape() {
        let s = &*STYLES;
        let mut shapes = std::collections::BTreeSet::new();
        for i in 0..40 {
            let b = l_shape([i as f32 * 31.0, 7.0]);
            let h = resolve(&b, None, s, 0, &LOOK);
            assert!(h.skeleton, "{h:?}");
            assert!(matches!(h.shape, RoofShape::Gabled | RoofShape::Hipped));
            assert!((h.roof_h - 3.2).abs() < 1e-5, "central pitch 1");
            shapes.insert(h.shape as u8);
        }
        assert_eq!(shapes.len(), 2, "both from the mix");
        // Alpine pitch 0.6.
        let h = resolve(&l_shape([0.0, 0.0]), None, s, style("alpine"), &LOOK);
        assert!(h.skeleton && (h.roof_h - 3.2 * 0.6).abs() < 1e-5);
        // Tagged: a gambrel is gable-ended, a mansard hipped; the height stays.
        let mut b = l_shape([0.0, 0.0]);
        b.tags.roof_shape = Some(RoofShape::Gambrel);
        b.tags.roof_height_m = Some(4.0);
        let h = resolve(&b, None, s, style("alpine"), &LOOK);
        assert_eq!(
            (h.shape, h.roof_h, h.skeleton),
            (RoofShape::Gabled, 4.0, true)
        );
        b.tags.roof_shape = Some(RoofShape::Mansard);
        assert_eq!(resolve(&b, None, s, 0, &LOOK).shape, RoofShape::Hipped);
        assert_eq!(skeleton_shape(RoofShape::Skillion), RoofShape::Gabled);
        // In Tenerife most of them stay flat.
        let flat = (0..40)
            .filter(|i| {
                let h = resolve(
                    &l_shape([*i as f32 * 31.0, 7.0]),
                    None,
                    s,
                    style("canary"),
                    &LOOK,
                );
                assert_eq!(h.skeleton, h.shape.is_pitched());
                !h.skeleton
            })
            .count();
        assert!(flat > 20, "{flat}");
        // Without the builder's skeleton height the polygon stays flat.
        let mut plain = l_shape([0.0, 0.0]);
        plain.tags.skeleton_roof_m = None;
        let h = resolve(&plain, None, s, 0, &LOOK);
        assert_eq!((h.shape, h.skeleton), (RoofShape::Flat, false));
    }

    /// Dormers (v3.26): `roof:levels` ≥ 1 always gives some (the style's
    /// kind, else roof windows), 0 none; untagged, the style's chance; only
    /// on pitched roofs of buildings people live in.
    #[test]
    fn dormers_come_from_roof_levels_and_the_style() {
        let s = &*STYLES;
        let with = |levels: Option<u8>, kind, use_, st: &str, at: [f32; 2]| {
            let tags = BuildingTags {
                roof_levels: levels,
                building_use: use_,
                ..Default::default()
            };
            resolve(&house(kind, tags, at), None, s, style(st), &LOOK).dormers
        };
        for i in 0..20 {
            let at = [i as f32 * 17.0, 3.0];
            assert!(with(Some(1), BuildingKind::House, None, "alpine", at).is_some());
            assert!(with(Some(2), BuildingKind::Other, None, "central", at).is_some());
            assert_eq!(with(Some(0), BuildingKind::House, None, "alpine", at), None);
            assert_eq!(
                with(
                    Some(1),
                    BuildingKind::Small,
                    Some(BuildingUse::Garage),
                    "alpine",
                    at
                ),
                None
            );
            assert_eq!(
                with(
                    Some(1),
                    BuildingKind::Farm,
                    Some(BuildingUse::Barn),
                    "blackforest",
                    at
                ),
                None
            );
        }
        // Central `other` has no dormer mix: a tagged roof storey has roof windows.
        assert_eq!(
            with(
                Some(1),
                BuildingKind::Apartments,
                None,
                "central",
                [0.0, 0.0]
            ),
            Some(Dormer::Window)
        );
        // Untagged: by the style's chance (alpine 35 %, none in Tenerife).
        let count = |st: &str| {
            (0..400)
                .filter(|i| {
                    with(None, BuildingKind::House, None, st, [*i as f32 * 13.0, 5.0]).is_some()
                })
                .count()
        };
        let alpine = count("alpine");
        assert!((90..190).contains(&alpine), "{alpine}");
        assert_eq!(count("canary"), 0);
        // Black Forest farms: shed dormers.
        let kinds: std::collections::BTreeSet<Dormer> = (0..200)
            .filter_map(|i| {
                with(
                    Some(1),
                    BuildingKind::Farm,
                    None,
                    "blackforest",
                    [i as f32 * 9.0, 1.0],
                )
            })
            .collect();
        assert_eq!(kinds.into_iter().collect::<Vec<_>>(), vec![Dormer::Shed]);
        // Flat roofs never.
        let flat = Building {
            roof: Roof::Flat,
            ..house(
                BuildingKind::House,
                BuildingTags {
                    roof_levels: Some(1),
                    ..Default::default()
                },
                [0.0, 0.0],
            )
        };
        assert_eq!(
            resolve(&flat, None, s, style("alpine"), &LOOK).dormers,
            None
        );
    }

    /// Balconies by style (v3.26): alpine and Black Forest houses of two
    /// storeys or more, by the preset's chances; none in the Rhine valley
    /// towns or Tenerife, none on one-storey houses.
    #[test]
    fn balconies_come_from_the_style() {
        let s = &*STYLES;
        let share = |st: &str, levels: u8, kind: BuildingKind| {
            let mut sides = std::collections::BTreeMap::new();
            let n = (0..400)
                .filter_map(|i| {
                    let tags = BuildingTags {
                        levels: Some(levels),
                        ..Default::default()
                    };
                    let b = house(kind, tags, [i as f32 * 11.0, 2.0]);
                    resolve(&b, None, s, style(st), &LOOK).balcony
                })
                .inspect(|b| *sides.entry(format!("{b:?}")).or_insert(0) += 1)
                .count();
            (n, sides)
        };
        let (alpine, sides) = share("alpine", 2, BuildingKind::House);
        assert!((210..310).contains(&alpine), "{alpine}");
        assert!(sides["Gable"] > sides["Long"], "{sides:?}");
        let (bf, sides) = share("blackforest", 2, BuildingKind::Farm);
        assert!((170..270).contains(&bf), "{bf}");
        assert!(sides["Long"] > sides["Gable"], "{sides:?}");
        assert_eq!(share("central", 3, BuildingKind::House).0, 0);
        assert_eq!(share("canary", 3, BuildingKind::House).0, 0);
        assert_eq!(share("alpine", 1, BuildingKind::House).0, 0);
        assert_eq!(share("alpine", 2, BuildingKind::Industrial).0, 0);
        // The style file checks the names.
        let bad = STYLES_TOML.replace("gable = 0.5, long = 0.15", "gabel = 0.5");
        let e = BuildingStyles::parse(&bad).unwrap_err();
        assert!(e.iter().any(|e| e.contains("gabel")), "{e:?}");
        let bad = STYLES_TOML.replace("gabled = 0.25, window = 0.1", "gable = 0.25");
        assert!(BuildingStyles::parse(&bad).is_err());
    }

    /// A part takes its building's seed: the same plaster and tiles.
    #[test]
    fn parts_share_their_buildings_choices() {
        let s = &*STYLES;
        let b = house(BuildingKind::House, BuildingTags::default(), [5.0, 5.0]);
        let part = house(BuildingKind::House, BuildingTags::default(), [9.0, 1.0]);
        let hb = resolve(&b, None, s, style("alpine"), &LOOK);
        let hp = resolve_seeded(&part, hb.seed, None, s, style("alpine"), &LOOK);
        assert_eq!((hp.wall, hp.roof, hp.seed), (hb.wall, hb.roof, hb.seed));
    }

    /// Realism stage TX29a: one kind of shutters and door per house, by the
    /// region; the window styles keep where shutters are.
    #[test]
    fn shutters_and_doors_follow_the_region() {
        let styles = &*STYLES;
        let kinds = |region: &str, kind: BuildingKind| {
            let mut shutters = BTreeMap::new();
            let mut doors = BTreeMap::new();
            for i in 0..400 {
                let at = [i as f32 * 17.0, 3.0];
                let b = house(kind, BuildingTags::default(), at);
                let h = resolve(&b, None, styles, style(region), &LOOK);
                let w = window_style(&b, styles, style(region)).unwrap();
                assert_eq!(h.shutters.is_some(), w.shutters.is_some(), "{}", w.id);
                *shutters
                    .entry(h.shutters.map(ShutterKind::name))
                    .or_insert(0) += 1;
                *doors.entry(h.door.name()).or_insert(0) += 1;
            }
            (shutters, doors)
        };
        use BuildingKind::{Apartments, Farm, House};
        let share = |n: i32| f64::from(n) / 400.0;
        let (s, d) = kinds("blackforest", House);
        assert!((0.18..0.32).contains(&share(s[&Some("heart")])), "{s:?}");
        assert!((0.32..0.48).contains(&share(s[&Some("louvred")])), "{s:?}");
        assert!((0.73..0.87).contains(&share(d["panelled"])), "{d:?}");
        let (s, d) = kinds("alpine", House);
        assert!(s.len() == 3 && !s.contains_key(&Some("heart")), "{s:?}");
        assert!(d.len() == 3, "{d:?}");
        let (s, d) = kinds("pyrenean", House);
        assert_eq!(s, BTreeMap::from([(Some("boarded"), 400)]));
        assert!(d.keys().eq(["boarded", "heavy"].iter()), "{d:?}");
        let (s, d) = kinds("canary", House);
        assert_eq!(s, BTreeMap::from([(None, 400)]));
        assert!((0.72..0.88).contains(&share(d["tall"])), "{d:?}");
        // The rule of the window style wins in every region.
        for region in ["central", "alpine", "blackforest", "canary", "pyrenean"] {
            let (_, d) = kinds(region, Farm);
            assert_eq!(d, BTreeMap::from([("boarded", 400)]), "{region}");
        }
        for region in ["central", "canary", "pyrenean"] {
            let (_, d) = kinds(region, Apartments);
            assert_eq!(d, BTreeMap::from([("modern", 400)]), "{region}");
        }
    }

    /// An open shutter and a door stay inside their own bay: never over a
    /// neighbour's window, never round the wall's corner.
    #[test]
    fn shutters_and_doors_stay_in_their_bay() {
        for w in &STYLES.windows {
            if w.shutters.is_some() {
                assert!(2.0 * w.width_m <= w.bay_m, "{}", w.id);
            }
            assert!(w.door_width_m <= w.bay_m, "{}", w.id);
        }
        let narrow = STYLES_TOML.replacen("bay_m = 2.8", "bay_m = 1.9", 1);
        let e = BuildingStyles::parse(&narrow).unwrap_err();
        assert!(e.iter().any(|e| e.contains("open shutters")), "{e:?}");
    }
}
