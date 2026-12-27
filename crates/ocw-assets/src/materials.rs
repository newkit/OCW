//! The material library (spec §4.6, §8.1, §13, Phase 8 T1): a small
//! curated set of tiling PBR materials for the ground, the roads and (later,
//! T4) the houses.
//!
//! **Shipping (spec §4.6 "Material library"):** the textures are not in
//! git. `assets/materials.toml` (in git) pins every source file – URL (or
//! member of a pinned archive) and SHA-256 – with its licence, author and
//! source page. `scripts/fetch-materials.sh` (`ocw-assets materials
//! fetch`) downloads the sources once into a cache, checks every hash,
//! converts them to KTX2 ([`crate::convert`]) and writes the library into
//! the git-ignored `assets/materials/` together with a copy of the
//! manifest and `CREDITS.md`. Release packages and the test deployment
//! carry that folder; the app finds it beside the binary
//! ([`library_candidates`]) and draws flat colours without it.
//!
//! The validator rejects entries without `license`, `source` or `author`,
//! licences outside [`crate::licence`] (share-alike, non-commercial,
//! no-derivatives, unknown) and files without a SHA-256.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::licence::{self, Obligation};
use crate::plants::{PLANT_MANIFEST, PlantManifest};

/// File name of the manifest in the repository (`assets/`).
pub const SOURCE_MANIFEST: &str = "materials.toml";
/// File name of the manifest copy inside a library folder.
pub const LIBRARY_MANIFEST: &str = "manifest.toml";
/// Credits written into a library folder.
pub const CREDITS_FILE: &str = "CREDITS.md";

/// Ground materials, in the order of the renderer's texture array layers
/// (spec §4.6: what the land classes are drawn with).
pub const GROUND_IDS: [&str; 9] = [
    "meadow",
    "farmland",
    "forest_floor",
    "rock",
    "scree",
    "gravel",
    "sand",
    "snow",
    "wetland",
];

/// Road materials, in layer order: the `ocw_world::RoadSurface` codes,
/// then the sidewalk pavers and the kerb stones (spec §14 Phase 8 T5,
/// `ocw_world::road_dress::{SIDEWALK_LAYER, KERB_LAYER}`).
pub const ROAD_IDS: [&str; 7] = [
    "asphalt",
    "asphalt_worn",
    "gravel_road",
    "paving",
    "dirt_road",
    "sidewalk",
    "kerb",
];

/// Building materials (Phase 8 T4), in the order of the renderer's
/// building layers (`ocw_render::house_style::Layer`).
pub const BUILDING_IDS: [&str; 12] = [
    "roof_barrel",
    "plaster",
    "timber",
    "roof_shingles",
    "metal_sheet",
    "brick",
    "stone_wall",
    "concrete",
    "roof_interlock",
    "roof_slate",
    "terrace_tiles",
    "basalt_wall",
];

/// Rider and bike materials (Phase 8 T6), in the order of the gear
/// shader's texture layers (`ocw_render::gear`): the jersey knit, the
/// carbon weave, the saddle leather. Everything else on riders and bikes
/// (metals, rubber, lycra, plastics, the patterns) is procedural.
pub const GEAR_IDS: [&str; 3] = ["jersey_knit", "carbon_weave", "saddle_leather"];

/// Bark (realism plan TX14, TX4a), in the order of the renderer's texture
/// layers; new ones are appended. They are entries of `assets/plants.toml`
/// ([`crate::plants`]), not of `materials.toml`: they are made from their
/// sources, not converted as they are.
pub const BARK_IDS: [&str; 9] = [
    "spruce_bark",
    "beech_bark",
    "pine_bark",
    "oak_bark",
    "birch_bark",
    "larch_bark",
    "canary_pine_bark",
    "date_palm_bark",
    "slender_palm_bark",
];

/// Closed crowns' patterns (realism plan TX5), in the order of the
/// renderer's texture layers; entries of `assets/plants.toml` too. One
/// picture holds all of a pattern ([`crate::plants::Kind::Pattern`]), so
/// they have no normals of their own.
pub const CROWN_IDS: [&str; 3] = ["crown_leaf", "crown_needle", "crown_palm"];

/// Interior materials (spec 14 Phase 4, 4O): the workshop's oak floor. The
/// renderer draws it from the copy shipped in the binary
/// ([`crate::oak_floor`]), made from this entry's pinned sources.
pub const INTERIOR_IDS: [&str; 1] = ["workshop_oak"];

/// What a material is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Group {
    Ground,
    Road,
    Building,
    /// Riders and bikes (Phase 8 T6).
    Gear,
    /// Rooms (spec 14 Phase 4, 4O: the workshop's floor).
    Interior,
    /// Bark ([`BARK_IDS`]).
    Plant,
    /// Crowns' patterns ([`CROWN_IDS`]).
    Crown,
}

/// One pinned source file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourceFile {
    /// A URL, or the member name inside the material's `archive`.
    pub file: String,
    /// SHA-256 of the file's bytes (lowercase hex).
    pub sha256: String,
}

impl SourceFile {
    /// No file: the picture is drawn ([`Material::own_work`]).
    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }
}

/// One material.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Material {
    pub id: String,
    pub name: String,
    pub group: Group,
    /// Real-world size of one texture repeat (m).
    pub size_m: f32,
    #[serde(default)]
    pub license: String,
    /// The asset's page (where its licence was checked).
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub author: String,
    /// The source asset's own name (e.g. "Grass 004").
    #[serde(default)]
    pub title: String,
    /// A pinned archive (zip) whose members the files name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive: Option<String>,
    #[serde(default, skip_serializing_if = "SourceFile::is_none")]
    pub albedo: SourceFile,
    #[serde(default, skip_serializing_if = "SourceFile::is_none")]
    pub normal: SourceFile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roughness: Option<SourceFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ao: Option<SourceFile>,
    /// Packed ambient occlusion (R), roughness (G), metalness (B).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arm: Option<SourceFile>,
    /// Drawn by our own code instead of made from `albedo`, `normal` and the
    /// others: the generator and its version ([`crate::joinery`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_work: Option<String>,
    /// Mean albedo (linear RGB, occlusion applied) as the converter
    /// computes it: the far colour, also known where no texture is (the
    /// browser before its textures arrive). `materials fetch` checks it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mean: Option<[f32; 3]>,
    /// The mean colour the surface is drawn in (linear RGB) where the
    /// picture's own is wrong for it: the picture gives the detail, this
    /// the colour ([`Material::picture_tint`]). Without it: `mean`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colour: Option<[f32; 3]>,
}

impl Material {
    /// The source files with their role (none: a drawn picture).
    pub fn files(&self) -> Vec<(&'static str, &SourceFile)> {
        if self.own_work.is_some() {
            return Vec::new();
        }
        let mut v = vec![("albedo", &self.albedo), ("normal", &self.normal)];
        for (role, f) in [
            ("roughness", &self.roughness),
            ("ao", &self.ao),
            ("arm", &self.arm),
        ] {
            if let Some(f) = f {
                v.push((role, f));
            }
        }
        v
    }

    /// The mean colour the material is drawn in, near and far, with its
    /// picture (of mean `mean`) or without.
    pub fn base_colour(&self, mean: [f32; 3]) -> [f32; 3] {
        self.colour.unwrap_or(mean)
    }

    /// What the picture of mean `mean` is multiplied by to be drawn in
    /// [`Material::base_colour`]: exactly 1 without a `colour`.
    pub fn picture_tint(&self, mean: [f32; 3]) -> [f32; 3] {
        self.colour.map_or([1.0; 3], |c| {
            std::array::from_fn(|k| c[k] / mean[k].max(1e-3))
        })
    }

    /// File names of the converted textures.
    pub fn albedo_file(&self) -> String {
        format!("{}.albedo.ktx2", self.id)
    }

    pub fn normal_file(&self) -> String {
        format!("{}.normal.ktx2", self.id)
    }

    /// Where `f` is downloaded from.
    pub fn url_of<'a>(&'a self, f: &'a SourceFile) -> &'a str {
        self.archive.as_deref().unwrap_or(&f.file)
    }

    /// Whether the relief that is too small to be seen from afar goes into
    /// the roughness of the smaller levels (`convert::rough_levels`): the
    /// ground, whose blades and pebbles shine one by one and whose slopes
    /// do not. The roads, houses and fabrics keep their looks.
    pub fn relief_in_roughness(&self) -> bool {
        self.group == Group::Ground
    }

    /// What the conversion depends on: a change re-converts the material.
    pub fn stamp(&self) -> String {
        let mut s = format!("converter {} size {}", CONVERTER_VERSION, TEXTURE_SIZE);
        for (role, f) in self.files() {
            s.push_str(&format!("\n{role} {}", f.sha256));
        }
        if let Some(by) = &self.own_work {
            s.push_str(&format!("\n{by}"));
        }
        if self.relief_in_roughness() {
            s.push_str("\nrelief in the roughness 1");
        }
        s.push('\n');
        s
    }
}

/// Texture size the library is converted to (1K: about 3 mm per texel on
/// a 3 m tile).
pub const TEXTURE_SIZE: u32 = 1024;
/// Version of the conversion ([`crate::convert`] when built with the
/// `tools` feature); a change re-converts every material.
/// (2: the albedo in BC7, realism plan E1.)
pub const CONVERTER_VERSION: u32 = 2;
/// KTX2 metadata key of the mean albedo ("r g b", linear).
pub const META_MEAN: &str = "OCWmeanLinearRGB";
/// KTX2 metadata key of the material id.
pub const META_ID: &str = "OCWmaterial";

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    #[serde(default)]
    material: Vec<Material>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    region: Vec<Region>,
}

/// The land classes (`ocw_world::landuse::LandClass`), lowercase, in the
/// order of their codes: the keys of [`Region::classes`].
pub const LAND_CLASS_NAMES: [&str; 17] = [
    "default",
    "meadow",
    "farmland",
    "forest",
    "orchard",
    "vineyard",
    "residential",
    "commercial",
    "industrial",
    "park",
    "water",
    "wetland",
    "rock",
    "scree",
    "glacier",
    "bare",
    "scrub",
];

/// A regional material set (spec §4.6, Phase 8 T2 / T3): where a package's
/// time zone is one of `time_zones`, ground layer slots are drawn with
/// other materials of the library (`layers`: slot id → material id, e.g.
/// the rock slot with lava on the Canary Islands), and land classes with
/// another mix of the slots (`classes`: class name → slot id → weight).
/// Everything else stays as in the default set. Data-driven, so the
/// regional calibration (T3) can add regions and mixes without code.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub time_zones: Vec<String>,
    #[serde(default)]
    pub layers: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub classes: std::collections::BTreeMap<String, std::collections::BTreeMap<String, f32>>,
}

impl Region {
    /// The material id drawn in ground slot `slot` (`GROUND_IDS[i]`).
    pub fn layer(&self, slot: &str) -> String {
        self.layers
            .get(slot)
            .cloned()
            .unwrap_or_else(|| slot.to_owned())
    }

    /// The slot mix of land class `class` (by name), if the region sets
    /// one: weights by slot index, normalised.
    pub fn class_mix(&self, class: &str) -> Option<[f32; 9]> {
        let m = self.classes.get(class)?;
        let mut w = [0.0f32; 9];
        for (slot, v) in m {
            let i = GROUND_IDS.iter().position(|g| g == slot)?;
            w[i] += v.max(0.0);
        }
        let sum: f32 = w.iter().sum();
        (sum > 0.0).then(|| w.map(|x| x / sum))
    }
}

/// The parsed manifest.
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialManifest {
    pub materials: Vec<Material>,
    /// Regional material sets.
    pub regions: Vec<Region>,
}

pub(crate) fn is_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl MaterialManifest {
    /// Parses and validates.
    pub fn parse(text: &str) -> Result<Self, Vec<String>> {
        let raw: Raw = toml::from_str(text).map_err(|e| vec![format!("materials: {e}")])?;
        let m = Self {
            materials: raw.material,
            regions: raw.region,
        };
        let errors = m.check();
        if errors.is_empty() {
            Ok(m)
        } else {
            Err(errors)
        }
    }

    /// The shipped materials with the shipped plants' ([`BARK_IDS`],
    /// [`CROWN_IDS`]): what
    /// an app knows before any texture is loaded.
    pub fn shipped() -> Result<Self, Vec<String>> {
        let mut m = Self::parse(SHIPPED)?;
        let plants = PlantManifest::parse(crate::plants::SHIPPED)?;
        m.materials.extend(plants.materials());
        Ok(m)
    }

    /// Back to TOML (the library folder's copy).
    pub fn to_toml(&self) -> String {
        toml::to_string(&Raw {
            material: self.materials.clone(),
            region: self.regions.clone(),
        })
        .expect("serialisable")
    }

    /// The regional set for a package's time zone (`None`: the default).
    pub fn region_for(&self, time_zone: Option<&str>) -> Option<&Region> {
        let tz = time_zone?;
        self.regions
            .iter()
            .find(|r| r.time_zones.iter().any(|z| z == tz))
    }

    pub fn get(&self, id: &str) -> Option<&Material> {
        self.materials.iter().find(|m| m.id == id)
    }

    /// Every problem of the manifest (empty = valid).
    pub fn check(&self) -> Vec<String> {
        let mut errors = Vec::new();
        let mut ids = BTreeSet::new();
        for m in &self.materials {
            let id = &m.id;
            if id.is_empty()
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            {
                errors.push(format!("material `{id}`: ids are lowercase a-z, 0-9, _"));
            }
            if !ids.insert(id.as_str()) {
                errors.push(format!("{id}: listed twice"));
            }
            for (key, value) in [
                ("license", &m.license),
                ("source", m.own_work.as_ref().unwrap_or(&m.source)),
                ("author", &m.author),
            ] {
                if value.trim().is_empty() {
                    errors.push(format!(
                        "{id}: no `{key}` – every material needs a licence entry (spec §13)"
                    ));
                }
            }
            if !m.license.trim().is_empty()
                && let Err(why) = licence::check(&m.license)
            {
                errors.push(format!("{id}: licence `{}`: {why}", m.license));
            }
            if !m.source.trim().is_empty() && !m.source.starts_with("https://") {
                errors.push(format!("{id}: `source` must be the asset's https:// page"));
            }
            if !(m.size_m > 0.0 && m.size_m < 100.0) {
                errors.push(format!("{id}: size_m {} out of range", m.size_m));
            }
            if let Some(a) = &m.archive
                && !a.starts_with("https://")
            {
                errors.push(format!("{id}: archive must be an https:// URL"));
            }
            let given = [&m.albedo, &m.normal].iter().any(|f| !f.is_none())
                || m.roughness.is_some()
                || m.arm.is_some();
            if m.own_work.is_some() && (given || !m.source.is_empty()) {
                errors.push(format!("{id}: `own_work` has no `source` and no files"));
            }
            match (&m.roughness, &m.arm) {
                _ if m.own_work.is_some() => {}
                (None, None) => errors.push(format!("{id}: needs `roughness` or `arm`")),
                (Some(_), Some(_)) => errors.push(format!("{id}: `roughness` and `arm` both set")),
                _ => {}
            }
            if m.mean
                .is_some_and(|c| c.iter().any(|v| !(0.0..=1.0).contains(v)))
            {
                errors.push(format!("{id}: `mean` is no linear colour"));
            }
            if m.colour
                .is_some_and(|c| c.iter().any(|v| !(0.0..=1.0).contains(v)))
            {
                errors.push(format!("{id}: `colour` is no linear colour"));
            }
            if m.ao.is_some() && m.arm.is_some() {
                errors.push(format!("{id}: `ao` and `arm` both set"));
            }
            for (role, f) in m.files() {
                if !is_sha256(&f.sha256) {
                    errors.push(format!(
                        "{id}: {role} needs a sha256 (64 lowercase hex digits)"
                    ));
                }
                if m.archive.is_none() && !f.file.starts_with("https://") {
                    errors.push(format!(
                        "{id}: {role} `{}` is no https:// URL (and there is no archive)",
                        f.file
                    ));
                }
                if f.file.trim().is_empty() {
                    errors.push(format!("{id}: {role} has no file"));
                }
            }
        }
        errors.extend(self.check_regions());
        errors
    }

    fn check_regions(&self) -> Vec<String> {
        let mut errors = Vec::new();
        let mut ids = BTreeSet::new();
        for r in &self.regions {
            let id = &r.id;
            if !ids.insert(id.as_str()) {
                errors.push(format!("region {id}: listed twice"));
            }
            if r.time_zones.is_empty() {
                errors.push(format!("region {id}: no time_zones"));
            }
            for (slot, mat) in &r.layers {
                if !GROUND_IDS.contains(&slot.as_str()) {
                    errors.push(format!("region {id}: `{slot}` is no ground layer"));
                }
                match self.get(mat) {
                    Some(m) if m.group == Group::Ground => {}
                    Some(_) => errors.push(format!("region {id}: `{mat}` is no ground material")),
                    None => errors.push(format!("region {id}: no material `{mat}`")),
                }
            }
            for (class, mix) in &r.classes {
                if !LAND_CLASS_NAMES.contains(&class.as_str()) {
                    errors.push(format!("region {id}: no land class `{class}`"));
                }
                for (slot, w) in mix {
                    if !GROUND_IDS.contains(&slot.as_str()) {
                        errors.push(format!("region {id}, {class}: `{slot}` is no ground layer"));
                    }
                    if w.is_nan() || *w < 0.0 {
                        errors.push(format!("region {id}, {class}: negative weight"));
                    }
                }
                if r.class_mix(class).is_none() && LAND_CLASS_NAMES.contains(&class.as_str()) {
                    errors.push(format!("region {id}, {class}: weights sum to 0"));
                }
            }
        }
        errors
    }

    /// Ids the renderer needs that are missing (ground and road layers).
    pub fn missing_layers(&self) -> Vec<&'static str> {
        GROUND_IDS
            .iter()
            .chain(ROAD_IDS.iter())
            .filter(|id| self.get(id).is_none())
            .copied()
            .collect()
    }
}

/// SHA-256 of `bytes`, lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Checks a downloaded file against its pin.
pub fn verify(what: &str, bytes: &[u8], expected: &str) -> Result<(), String> {
    let got = sha256_hex(bytes);
    if got == expected {
        Ok(())
    } else {
        Err(format!(
            "{what}: SHA-256 mismatch (expected {expected}, got {got}); the source changed – check its licence and page again, then update assets/materials.toml"
        ))
    }
}

/// One line of the credits screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credit {
    pub what: String,
    pub title: String,
    pub author: String,
    pub licence: String,
    pub source: String,
    pub attribution_required: bool,
}

impl Credit {
    pub fn line(&self) -> String {
        let title = if self.title.is_empty() {
            String::new()
        } else {
            format!(" ({})", self.title)
        };
        format!(
            "{}{title}: {}, {}, {}",
            self.what, self.author, self.licence, self.source
        )
    }
}

/// Credits of the materials (we credit CC0 sources too, spec Phase 8A).
pub fn credits(m: &MaterialManifest) -> Vec<Credit> {
    m.materials
        .iter()
        .map(|x| Credit {
            what: x.name.clone(),
            title: x.title.clone(),
            author: x.author.clone(),
            licence: x.license.clone(),
            source: x.own_work.as_ref().unwrap_or(&x.source).clone(),
            attribution_required: licence::check(&x.license) == Ok(Obligation::Attribution),
        })
        .collect()
}

/// `CREDITS.md` of a library folder.
pub fn credits_markdown(m: &MaterialManifest, plants: &[Credit]) -> String {
    let mut s = String::from(
        "# Material credits\n\nTiling PBR materials of Open Cycling World (spec §4.6, §13). \
         Converted to KTX2 (resized, compressed, ambient occlusion baked into the albedo) \
         by `ocw-assets materials fetch` from the pinned sources in `assets/materials.toml` \
         and `assets/plants.toml`.\n\n\
         | Material | Source asset | Author | Licence | Page |\n|---|---|---|---|---|\n",
    );
    for c in credits(m).iter().chain(plants) {
        s.push_str(&format!(
            "| {} | {} | {} | {} | {} |\n",
            c.what, c.title, c.author, c.licence, c.source
        ));
    }
    s
}

/// Where the app looks for the library, in order: `$OCW_MATERIALS`,
/// beside the binary (`materials/`; Windows zip, test deployment), the
/// AppImage / Linux layout (`../share/ocw/materials`), the macOS bundle
/// (`../Resources/materials`), the checkout the binary was built from
/// (`assets/materials`, development builds), the working directory.
pub fn library_candidates(
    env: Option<&str>,
    exe: Option<&Path>,
    checkout: Option<&Path>,
) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(e) = env.filter(|e| !e.is_empty()) {
        v.push(PathBuf::from(e));
    }
    if let Some(dir) = exe.and_then(Path::parent) {
        v.push(dir.join("materials"));
        v.push(dir.join("../share/ocw/materials"));
        v.push(dir.join("../Resources/materials"));
    }
    if let Some(c) = checkout {
        v.push(c.join("assets/materials"));
    }
    v.push(PathBuf::from("assets/materials"));
    v
}

/// The first candidate with a library manifest.
pub fn find_library(candidates: &[PathBuf], exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    candidates
        .iter()
        .find(|d| exists(&d.join(LIBRARY_MANIFEST)))
        .cloned()
}

/// A loaded material: its entry and the two textures.
#[derive(Debug, Clone)]
pub struct Loaded {
    pub material: Material,
    pub albedo: crate::ktx2::Texture,
    pub normal: crate::ktx2::Texture,
    /// Mean albedo, linear RGB (far colour).
    pub mean: [f32; 3],
}

/// A loaded library folder.
#[derive(Debug, Clone)]
pub struct Library {
    pub dir: PathBuf,
    pub manifest: MaterialManifest,
    pub materials: Vec<Loaded>,
}

impl Library {
    pub fn get(&self, id: &str) -> Option<&Loaded> {
        self.materials.iter().find(|m| m.material.id == id)
    }
}

/// Loads (and checks) a library folder: the manifest copy and both
/// textures of every material, all the same size with a full mip chain.
/// The plants' materials whose textures are there come after them; one
/// that is missing (a library of before them) is left out.
pub fn load_library(dir: &Path) -> Result<Library, Vec<String>> {
    load_library_of(dir, |_| true)
}

/// [`load_library`] with the textures of the `wanted` materials only: the
/// app reads the plants' pictures apart, where they are drawn. The manifest
/// (and so the credits) is whole. The crowns' patterns are never among the
/// textures ([`load_crowns`]).
pub fn load_library_of(
    dir: &Path,
    wanted: impl Fn(&Material) -> bool,
) -> Result<Library, Vec<String>> {
    let text = std::fs::read_to_string(dir.join(LIBRARY_MANIFEST))
        .map_err(|e| vec![format!("{}: {e}", dir.join(LIBRARY_MANIFEST).display())])?;
    let mut manifest = MaterialManifest::parse(&text)?;
    if let Ok(text) = std::fs::read_to_string(dir.join(PLANT_MANIFEST)) {
        let made = |m: &Material| {
            dir.join(m.albedo_file()).is_file()
                && (m.group == Group::Crown || dir.join(m.normal_file()).is_file())
        };
        let plants = PlantManifest::parse(&text)?.materials();
        manifest.materials.extend(plants.into_iter().filter(made));
    }
    let mut errors = Vec::new();
    let mut materials = Vec::new();
    let drawn = |m: &&Material| m.group != Group::Crown && wanted(m);
    for m in manifest.materials.iter().filter(drawn) {
        let load = |name: String, want: &[crate::ktx2::TexFormat]| load_texture(dir, &name, want);
        // BC7; BC3 in a library of before realism plan E1.
        use crate::ktx2::TexFormat::{Bc3Srgb, Bc5, Bc7Srgb};
        let albedo = load(m.albedo_file(), &[Bc7Srgb, Bc3Srgb]);
        let normal = load(m.normal_file(), &[Bc5]);
        match (albedo, normal) {
            (Ok(albedo), Ok(normal)) => {
                let mean = mean_of(&albedo).or(m.mean).unwrap_or(UNKNOWN_MEAN);
                materials.push(Loaded {
                    material: m.clone(),
                    albedo,
                    normal,
                    mean,
                });
            }
            (a, n) => {
                errors.extend(a.err());
                errors.extend(n.err());
            }
        }
    }
    if errors.is_empty() {
        Ok(Library {
            dir: dir.to_path_buf(),
            manifest,
            materials,
        })
    } else {
        Err(errors)
    }
}

/// One texture of a library folder: the wanted format and size.
fn load_texture(
    dir: &Path,
    name: &str,
    want: &[crate::ktx2::TexFormat],
) -> Result<crate::ktx2::Texture, String> {
    let bytes = std::fs::read(dir.join(name)).map_err(|e| format!("{name}: {e}"))?;
    let t = crate::ktx2::read(&bytes).map_err(|e| format!("{name}: {e}"))?;
    if !want.contains(&t.format) || t.layers != 1 {
        return Err(format!("{name}: {:?}, expected {want:?}", t.format));
    }
    if (t.width, t.height) != (TEXTURE_SIZE, TEXTURE_SIZE)
        || t.levels.len() as u32 != crate::ktx2::full_chain(TEXTURE_SIZE, TEXTURE_SIZE)
    {
        return Err(format!(
            "{name}: {} × {} with {} levels, expected {TEXTURE_SIZE}² with a full mip chain",
            t.width,
            t.height,
            t.levels.len()
        ));
    }
    Ok(t)
}

/// The crowns' patterns of a library folder, in [`CROWN_IDS`] order; `None`:
/// not there (a library of before them).
pub fn load_crowns(dir: &Path) -> [Option<crate::ktx2::Texture>; CROWN_IDS.len()] {
    CROWN_IDS.map(|id| {
        let name = format!("{id}.albedo.ktx2");
        let t = load_texture(dir, &name, &[crate::ktx2::TexFormat::Bc7Srgb]).ok()?;
        // (Never a plain picture: its colours would be read as slopes.)
        t.meta(crate::plants::META_PATTERN)
            .is_some_and(|v| v == crate::plants::PATTERN_LAYOUT)
            .then_some(t)
    })
}

/// The far colour of a material without a known mean.
pub const UNKNOWN_MEAN: [f32; 3] = [0.2, 0.2, 0.2];

/// The mean albedo stored by the converter.
pub fn mean_of(t: &crate::ktx2::Texture) -> Option<[f32; 3]> {
    let v: Vec<f32> = t
        .meta(META_MEAN)?
        .split_whitespace()
        .filter_map(|x| x.parse().ok())
        .collect();
    (v.len() == 3).then(|| [v[0], v[1], v[2]])
}

/// The shipped source manifest (`assets/materials.toml`).
pub const SHIPPED: &str = include_str!("../../../assets/materials.toml");

#[cfg(test)]
mod tests {
    use super::*;
    use crate::joinery::SHEET_IDS;

    const H: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn entry(extra: &str) -> String {
        format!(
            "[[material]]\nid = \"meadow\"\nname = \"Meadow\"\ngroup = \"ground\"\nsize_m = 1.4\n\
             archive = \"https://example.org/a.zip\"\n\
             albedo = {{ file = \"c.jpg\", sha256 = \"{H}\" }}\n\
             normal = {{ file = \"n.jpg\", sha256 = \"{H}\" }}\n\
             roughness = {{ file = \"r.jpg\", sha256 = \"{H}\" }}\n{extra}\n"
        )
    }

    const OK: &str =
        "license = \"CC0-1.0\"\nsource = \"https://example.org/meadow\"\nauthor = \"Someone\"";

    #[test]
    fn a_complete_entry_passes_and_round_trips() {
        let m = MaterialManifest::parse(&entry(OK)).unwrap();
        assert_eq!(m.materials.len(), 1);
        assert_eq!(m.materials[0].albedo_file(), "meadow.albedo.ktx2");
        // Manifest round trip (the library folder's copy).
        let back = MaterialManifest::parse(&m.to_toml()).unwrap();
        assert_eq!(back, m);
        assert!(m.missing_layers().contains(&"asphalt"));
    }

    /// A drawn picture has no files and no page, and says who draws it; its
    /// version is part of what the conversion depends on.
    #[test]
    fn a_drawn_picture_names_its_generator_instead_of_files() {
        let head = "[[material]]\nid = \"doors\"\nname = \"Doors\"\ngroup = \"building\"\nsize_m = 1.0\n\
                    license = \"MIT OR Apache-2.0\"\nauthor = \"us\"\n";
        let own = "own_work = \"joinery, version 1\"\n";
        let m = MaterialManifest::parse(&format!("{head}{own}")).unwrap();
        assert!(m.materials[0].files().is_empty());
        assert!(m.materials[0].stamp().contains("joinery, version 1"));
        assert_eq!(MaterialManifest::parse(&m.to_toml()).unwrap(), m);
        assert!(credits(&m)[0].line().contains("joinery, version 1"));
        // Neither files nor a generator; both.
        assert!(MaterialManifest::parse(head).is_err());
        let both = format!("{head}{own}normal = {{ file = \"n.jpg\", sha256 = \"{H}\" }}\n");
        assert!(MaterialManifest::parse(&both).is_err());
    }

    /// Licence validator (spec Phase 8E): entries without licence, source
    /// or author, and share-alike / non-commercial / no-derivatives /
    /// unknown licences are rejected.
    #[test]
    fn materials_without_an_acceptable_licence_entry_are_rejected() {
        let errs = MaterialManifest::parse(&entry("")).unwrap_err();
        assert_eq!(errs.len(), 3, "{errs:?}");
        assert!(errs.iter().all(|e| e.contains("licence entry")));
        for (bad, why) in [
            ("CC-BY-NC-4.0", "non-commercial"),
            ("CC-BY-SA-4.0", "share-alike"),
            ("CC-BY-ND-4.0", "no-derivatives"),
            ("Royalty free", "unknown"),
        ] {
            let errs = MaterialManifest::parse(&entry(&OK.replace("CC0-1.0", bad))).unwrap_err();
            assert_eq!(errs.len(), 1, "{errs:?}");
            assert!(errs[0].contains(why), "{bad}: {errs:?}");
        }
        // Attribution licences are fine, and marked for the credits.
        let by = MaterialManifest::parse(&entry(&OK.replace("CC0-1.0", "CC-BY-4.0"))).unwrap();
        assert!(credits(&by)[0].attribution_required);
        let errs = MaterialManifest::parse(&entry(
            &OK.replace("https://example.org/meadow", "ambientcg"),
        ))
        .unwrap_err();
        assert!(errs[0].contains("https://"), "{errs:?}");
    }

    #[test]
    fn files_need_pins_and_a_roughness_source() {
        let no_hash = entry(OK).replacen(H, "abc", 1);
        let errs = MaterialManifest::parse(&no_hash).unwrap_err();
        assert!(errs[0].contains("albedo needs a sha256"), "{errs:?}");
        // Without an archive every file is a URL.
        let no_archive = entry(OK).replace("archive = \"https://example.org/a.zip\"\n", "");
        let errs = MaterialManifest::parse(&no_archive).unwrap_err();
        assert_eq!(errs.len(), 3, "{errs:?}");
        let no_rough = entry(OK).replace(
            &format!("roughness = {{ file = \"r.jpg\", sha256 = \"{H}\" }}\n"),
            "",
        );
        let errs = MaterialManifest::parse(&no_rough).unwrap_err();
        assert!(errs[0].contains("roughness"), "{errs:?}");
        let twice = format!("{}{}", entry(OK), entry(OK));
        assert!(
            MaterialManifest::parse(&twice)
                .unwrap_err()
                .iter()
                .any(|e| e.contains("twice"))
        );
        assert!(MaterialManifest::parse(&format!("{}\ntone = 1", entry(OK))).is_err());
    }

    /// The pure part of the fetch: the hash check.
    #[test]
    fn downloads_are_checked_against_their_pin() {
        let bytes = b"abc";
        let h = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(sha256_hex(bytes), h);
        assert!(verify("x", bytes, h).is_ok());
        let e = verify("meadow albedo", b"abd", h).unwrap_err();
        assert!(e.contains("meadow albedo") && e.contains("mismatch"), "{e}");
        // The stamp changes with any pinned hash.
        let m = MaterialManifest::parse(&entry(OK)).unwrap();
        let mut other = m.materials[0].clone();
        other.normal.sha256 = H.replace('0', "f");
        assert_ne!(m.materials[0].stamp(), other.stamp());
    }

    /// Regional sets: slots remapped to other ground materials, class
    /// mixes by slot; bad references are rejected.
    #[test]
    fn regional_sets_are_checked_and_resolved() {
        let ground = |id: &str| entry(OK).replace("id = \"meadow\"", &format!("id = \"{id}\""));
        let base = format!("{}{}", ground("meadow"), ground("lava"));
        let region = "[[region]]\nid = \"v\"\nname = \"Volcanic\"\ntime_zones = [\"Atlantic/Canary\"]\n\
                      layers = { rock = \"lava\" }\n[region.classes]\ndefault = { meadow = 1.0, gravel = 3.0 }\n";
        let m = MaterialManifest::parse(&format!("{base}{region}")).unwrap();
        let r = m.region_for(Some("Atlantic/Canary")).unwrap();
        assert_eq!(r.layer("rock"), "lava");
        assert_eq!(r.layer("snow"), "snow");
        let mix = r.class_mix("default").unwrap();
        assert!((mix[0] - 0.25).abs() < 1e-6 && (mix[5] - 0.75).abs() < 1e-6);
        assert!(r.class_mix("forest").is_none());
        assert_eq!(MaterialManifest::parse(&m.to_toml()).unwrap(), m);
        for (bad, why) in [
            (
                "layers = { rock = \"lava\" }",
                "layers = { rock = \"nope\" }",
            ),
            (
                "layers = { rock = \"lava\" }",
                "layers = { lava = \"lava\" }",
            ),
            ("default = {", "jungle = {"),
            ("meadow = 1.0, gravel = 3.0", "meadow = 0.0"),
        ] {
            let text = format!("{base}{}", region.replace(bad, why));
            assert!(MaterialManifest::parse(&text).is_err(), "{why}");
        }
        assert_eq!(LAND_CLASS_NAMES.len(), 17);
    }

    #[test]
    fn the_library_is_found_beside_the_binary_first() {
        let exe = Path::new("/opt/ocw/usr/bin/ocw-desktop");
        let c = library_candidates(None, Some(exe), Some(Path::new("/src/ocw")));
        assert_eq!(c[0], PathBuf::from("/opt/ocw/usr/bin/materials"));
        assert!(c.contains(&PathBuf::from("/opt/ocw/usr/bin/../share/ocw/materials")));
        assert!(c.contains(&PathBuf::from("/src/ocw/assets/materials")));
        let c2 = library_candidates(Some("/x"), Some(exe), None);
        assert_eq!(c2[0], PathBuf::from("/x"));
        let found = find_library(&c, |p| p.starts_with("/src"));
        assert_eq!(found, Some(PathBuf::from("/src/ocw/assets/materials")));
        assert_eq!(find_library(&c, |_| false), None);
    }

    /// The shipped manifest is valid, CC0 throughout (as chosen in T1), and
    /// has every layer the renderer needs.
    #[test]
    fn the_shipped_manifest_is_complete() {
        let m = MaterialManifest::parse(SHIPPED).unwrap_or_else(|e| panic!("{e:#?}"));
        assert!(m.missing_layers().is_empty(), "{:?}", m.missing_layers());
        for id in BUILDING_IDS
            .iter()
            .chain(SHEET_IDS.iter())
            .chain(GEAR_IDS.iter())
            .chain(INTERIOR_IDS.iter())
        {
            assert!(m.get(id).is_some(), "{id}");
        }
        for x in &m.materials {
            let want = if ROAD_IDS.contains(&x.id.as_str()) {
                Group::Road
            } else if BUILDING_IDS.contains(&x.id.as_str()) || x.own_work.is_some() {
                Group::Building
            } else if GEAR_IDS.contains(&x.id.as_str()) {
                Group::Gear
            } else if INTERIOR_IDS.contains(&x.id.as_str()) {
                Group::Interior
            } else {
                Group::Ground
            };
            assert_eq!(x.group, want, "{}", x.id);
            let drawn = SHEET_IDS.contains(&x.id.as_str());
            assert_eq!(x.own_work.is_some(), drawn, "{}", x.id);
            let licence = if drawn {
                "MIT OR Apache-2.0"
            } else {
                "CC0-1.0"
            };
            assert_eq!(x.license, licence, "{}", x.id);
        }
        // The volcanic set for Tenerife: lava, ash, black sand.
        let canary = m.region_for(Some("Atlantic/Canary")).expect("Canary set");
        assert_eq!(canary.layer("rock"), "lava_rock");
        assert_eq!(canary.layer("sand"), "black_sand");
        assert_eq!(canary.layer("meadow"), "meadow");
        assert!(m.region_for(Some("Europe/Vaduz")).is_none());
        assert!(m.region_for(None).is_none());
        let md = credits_markdown(&m, &[]);
        let photos = m.materials.len() - SHEET_IDS.len();
        assert_eq!(md.matches("| CC0-1.0 |").count(), photos);
        assert!(md.contains("| own work | Open Cycling World contributors |"));
        assert!(md.contains("ambientCG") && md.contains("Poly Haven"));
    }

    /// The regional roofs and the cracked worn asphalt (realism stage
    /// TX1): the assets that were looked at, at the size their pages give.
    #[test]
    fn the_roof_pictures_are_the_checked_ones() {
        let m = MaterialManifest::parse(SHIPPED).unwrap_or_else(|e| panic!("{e:#?}"));
        for (id, asset, size) in [
            ("roof_interlock", "polyhaven.com/a/clay_roof_tiles_03", 2.6),
            ("roof_slate", "polyhaven.com/a/grey_roof_tiles_02", 1.5),
            ("terrace_tiles", "polyhaven.com/a/patio_tiles", 2.15),
            // The dry stone walls of Tenerife (realism stage TX13).
            ("basalt_wall", "polyhaven.com/a/rock_wall_08", 1.8),
            // The barrel tile and, despite its name, wooden shingles.
            ("roof_barrel", "polyhaven.com/a/clay_roof_tiles_02", 2.5),
            ("roof_shingles", "polyhaven.com/a/roof_slates_02", 3.0),
            // Decided 2026-12-23: worn roads keep the cracked asphalt.
            ("asphalt_worn", "polyhaven.com/a/asphalt_02", 3.0),
        ] {
            let x = m.get(id).expect(id);
            assert_eq!(x.source, format!("https://{asset}"), "{id}");
            assert_eq!(x.size_m, size, "{id}");
        }
    }

    /// A `colour` is what the surface is drawn in, its picture multiplied
    /// for it; without one the picture stays as it is.
    #[test]
    fn a_colour_tints_the_picture() {
        let mean = [0.2, 0.1, 0.05];
        let m = MaterialManifest::parse(&entry(OK)).unwrap();
        let plain = &m.materials[0];
        assert_eq!(plain.base_colour(mean), mean);
        assert_eq!(plain.picture_tint(mean), [1.0; 3]);
        let text = entry(&format!("{OK}\ncolour = [0.1, 0.1, 0.1]"));
        let m = MaterialManifest::parse(&text).unwrap();
        let c = &m.materials[0];
        assert_eq!(c.base_colour(mean), [0.1; 3]);
        let t = c.picture_tint(mean);
        for k in 0..3 {
            assert!((t[k] * mean[k] - 0.1).abs() < 1e-6);
        }
        assert_eq!(c.stamp(), plain.stamp(), "nothing is converted again");
        assert_eq!(MaterialManifest::parse(&m.to_toml()).unwrap(), m);
        let bad = entry(&format!("{OK}\ncolour = [1.4, 0.1, 0.1]"));
        let errs = MaterialManifest::parse(&bad).unwrap_err();
        assert!(errs[0].contains("`colour`"), "{errs:?}");
    }

    /// The materials drawn in another colour than their picture's (realism
    /// stage TX1c) are these and no others; above all not the worn, cracked
    /// asphalt (decided 2026-12-23: picture, colour and size stay), and not
    /// meadow and farmland, whose pictures the season colours first.
    #[test]
    fn only_the_wrong_pictures_are_tinted() {
        let m = MaterialManifest::parse(SHIPPED).unwrap_or_else(|e| panic!("{e:#?}"));
        let tinted = m.materials.iter().filter(|x| x.colour.is_some());
        let ids: Vec<_> = tinted.map(|x| x.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "forest_floor",
                "wetland",
                "lava_rock",
                "asphalt",
                "concrete"
            ]
        );
        let worn = m.get("asphalt_worn").unwrap();
        assert_eq!(worn.mean, Some([0.0929, 0.0915, 0.0815]));
        assert_eq!(worn.size_m, 3.0);
        let pins: Vec<_> = worn
            .files()
            .iter()
            .map(|(r, f)| (*r, f.sha256.clone()))
            .collect();
        let want = [
            (
                "albedo",
                "1aa5ce99f58a625c71d48cfc3e68b65ca85ccb00f39e045c0a928608a0ea25ed",
            ),
            (
                "normal",
                "42a1c381b53204e83a982db2864479a30bc127bbdeebb1006f8ee51bff099df3",
            ),
            (
                "arm",
                "56bd8e591a3db579846fcb5185f60b0651e0bd4ea85c3529c339e6746243c9cf",
            ),
        ];
        assert_eq!(pins, want.map(|(r, h)| (r, h.to_owned())));
    }

    /// The ground's relief goes into its roughness from afar; the roads
    /// (the worn asphalt stays as it is), houses and fabrics are not
    /// converted again.
    #[test]
    fn only_the_ground_gets_rougher_from_afar() {
        let m = MaterialManifest::parse(SHIPPED).unwrap();
        for x in &m.materials {
            let ground = x.group == Group::Ground;
            assert_eq!(x.relief_in_roughness(), ground, "{}", x.id);
            assert_eq!(x.stamp().contains("relief in the roughness"), ground);
        }
        assert!(m.materials.iter().any(|x| x.relief_in_roughness()));
    }

    /// The rider and bike textures (Phase 8 T6) are pinned CC0 sources
    /// from ambientCG with their pages, credited like the others, and the
    /// licence check still rejects what rule 8A excludes.
    #[test]
    fn the_gear_textures_are_pinned_and_licensed() {
        let m = MaterialManifest::parse(SHIPPED).unwrap_or_else(|e| panic!("{e:#?}"));
        let credits = credits(&m);
        for id in GEAR_IDS {
            let x = m.get(id).expect(id);
            assert_eq!(x.group, Group::Gear);
            assert_eq!(x.license, "CC0-1.0", "{id}");
            assert!(
                x.source.starts_with("https://ambientcg.com/view?id="),
                "{id}"
            );
            assert!(
                x.archive
                    .as_deref()
                    .is_some_and(|a| a.starts_with("https://ambientcg.com/get?file=")),
                "{id}"
            );
            for (role, f) in x.files() {
                assert!(is_sha256(&f.sha256), "{id} {role}");
            }
            // A few centimetres per repeat: knit, weave, grain.
            assert!((0.02..=0.3).contains(&x.size_m), "{id} {}", x.size_m);
            assert!(credits.iter().any(|c| c.line().contains(&x.title)), "{id}");
        }
        for bad in ["CC-BY-SA-4.0", "CC-BY-NC-4.0", "proprietary"] {
            let text = SHIPPED.replacen(
                "license = \"CC0-1.0\"\nauthor = \"Lennart Demes (ambientCG)\"\ntitle = \"Fabric 070\"",
                &format!("license = \"{bad}\"\nauthor = \"Lennart Demes (ambientCG)\"\ntitle = \"Fabric 070\""),
                1,
            );
            assert_ne!(text, SHIPPED);
            let errors = MaterialManifest::parse(&text).err().unwrap_or_default();
            assert!(
                errors.iter().any(|e| e.contains("jersey_knit")),
                "{bad}: {errors:?}"
            );
        }
    }
}
