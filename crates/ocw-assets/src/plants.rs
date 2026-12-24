//! The plant pictures (spec 4.6 *Plant pictures*, realism plan TX14):
//! bark tiles, sheets of leaf and needle sprays with a coverage channel,
//! and the closed leaf and needle patterns of far crowns.
//!
//! `assets/plants.toml` (in git) names every picture: how it is made
//! ([`Recipe`]), the pinned CC0 sources it is made from (URL and SHA-256,
//! with licence, author and page, like `assets/materials.toml`), its size
//! in metres and its mean colour. The pictures themselves are not in git:
//! `ocw-assets plants bake` ([`crate::plantbake`]) makes them from the
//! sources, the same input giving the same picture.
//!
//! Their files are the material library's ([`crate::materials`]):
//! `<id>.albedo.ktx2` and `<id>.normal.ktx2`. Bark and patterns hold the
//! roughness in the albedo's alpha, sheets the coverage.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::licence::{self, Obligation};
use crate::materials::{Credit, Group, Material, SourceFile, is_sha256};
use crate::web_set::Pack;

/// File name of the manifest in the repository (`assets/`).
pub const PLANT_MANIFEST: &str = "plants.toml";
/// The repository's manifest.
pub const SHIPPED: &str = include_str!("../../../assets/plants.toml");
/// Version of the bake ([`crate::plantbake`]): a change makes every
/// picture again.
pub const BAKE_VERSION: u32 = 1;
/// KTX2 metadata key of a sheet's covered share, 0 … 1: the texels with a
/// coverage of at least one half, the same on every level.
pub const META_COVERAGE: &str = "OCWcoverage";
/// KTX2 metadata key of a pattern: what its channels hold
/// ([`PATTERN_LAYOUT`]).
pub const META_PATTERN: &str = "OCWpattern";
/// A pattern's one texture, all of it linear (stored in the albedo format):
/// red the brightness against [`PATTERN_LIGHT`], green and blue the relief's
/// slope to the right and up (0.5: flat), alpha the roughness.
pub const PATTERN_LAYOUT: &str = "light right up rough 1";
/// The mean of a pattern's brightness.
pub const PATTERN_LIGHT: f32 = 0.30;

/// Who made the pictures without a source.
pub const OWN_AUTHOR: &str = "Open Cycling World contributors";
pub const OWN_LICENCE: &str = "MIT OR Apache-2.0";
/// What `own_work` says: the generator and its version ([`BAKE_VERSION`]).
pub const OWN_WORK: &str = "ocw-assets plants bake, version 1";

/// What a picture is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Tiles round a trunk and along it: across the picture is round the
    /// trunk, up the picture is up the tree.
    Bark,
    /// [`SHEET_CELLS`] sprays with coverage in alpha, one to a cell, each
    /// growing up from the middle of its cell's lower edge.
    Sheet,
    /// Tiles, closed (no holes): the surface of a crown. Colourless, in one
    /// texture ([`PATTERN_LAYOUT`]).
    Pattern,
}

/// Cells of a sheet, in columns and in rows.
pub const SHEET_CELLS: u32 = 2;

/// How a picture is made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "make", rename_all = "snake_case", deny_unknown_fields)]
pub enum Recipe {
    /// From a photographed bark.
    Photo {
        /// How much of the picture's own colour differences stay (1: all).
        #[serde(default = "one")]
        saturation: f32,
        /// How much of the slow changes of brightness and colour across
        /// the picture goes (1: all): they show the tiling.
        #[serde(default)]
        flatten: f32,
        /// Contrast of the picture (1: as photographed).
        #[serde(default = "one")]
        contrast: f32,
        /// Places covered with another part of the picture, in shares of
        /// it: x, y, width, height, and the shift to what covers it. The
        /// marks one would see again in every repeat.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        heal: Vec<[f32; 6]>,
        /// The brightest a texel gets, in means of the picture, softly:
        /// pale resin and lichen would show in every repeat.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cap: Option<f32>,
    },
    /// Drawn: white birch bark with lenticels, peeling edges and dark
    /// branch scars.
    Birch { seed: u64 },
    /// Drawn: the lozenge leaf scars of a date palm.
    DatePalm { seed: u64 },
    /// Spruce branches put together from photographed twigs.
    SpruceSprays { seed: u64 },
    /// Beech branches put together from photographed leaves.
    BeechSprays { seed: u64 },
    /// Many sprays of the sheet `of` over each other, tiling.
    Crown {
        seed: u64,
        of: String,
        /// How far the sprays turn from hanging straight down (degrees).
        turn: f32,
    },
    /// Drawn: a palm frond's leaflets on both sides of its rib, which runs
    /// up the middle of the picture; it tiles along the rib.
    PalmFrond { seed: u64 },
}

fn one() -> f32 {
    1.0
}

/// A pinned source asset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub license: String,
    pub author: String,
    /// The asset's own name.
    pub title: String,
    /// The asset's page (where its licence was checked).
    pub source: String,
    /// A pinned archive (zip) whose members the files name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive: Option<String>,
    /// By role: `albedo`, `normal`, and `arm`, `roughness`, `ao`, `alpha`.
    pub files: BTreeMap<String, SourceFile>,
}

/// One picture.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plant {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// Real size of the whole picture (m).
    pub size_m: f32,
    /// Mean colour (linear RGB) of the picture (a sheet: of what is
    /// covered). The bake checks it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mean: Option<[f32; 3]>,
    /// A bark's colour on the real tree (linear RGB) where the picture's
    /// is wrong for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colour: Option<[f32; 3]>,
    /// A picture without a source: the generator that draws it
    /// ([`OWN_WORK`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_work: Option<String>,
    /// The trees it is for, best match first (`ocw_world::flora::Species`
    /// in snake case).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub species: Vec<String>,
    pub recipe: Recipe,
    #[serde(default, rename = "source", skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<Source>,
}

impl Plant {
    pub fn albedo_file(&self) -> String {
        format!("{}.albedo.ktx2", self.id)
    }

    pub fn normal_file(&self) -> String {
        format!("{}.normal.ktx2", self.id)
    }

    /// The entry the app's material library shows for it. The files are its
    /// source's; a drawn picture has none. `from`: the plant whose source it
    /// uses.
    fn material(&self, from: &Plant) -> Material {
        let s = self.sources.first();
        let file = |role: &str| {
            s.and_then(|s| s.files.get(role))
                .cloned()
                .unwrap_or(SourceFile {
                    file: String::new(),
                    sha256: String::new(),
                })
        };
        let maybe = |role: &str| s.and_then(|s| s.files.get(role)).cloned();
        let c = self.credit(from);
        Material {
            id: self.id.clone(),
            name: self.name.clone(),
            group: match self.kind {
                Kind::Pattern => Group::Crown,
                _ => Group::Plant,
            },
            size_m: self.size_m,
            license: c.licence,
            source: c.source,
            author: c.author,
            title: c.title,
            archive: s.and_then(|s| s.archive.clone()),
            albedo: file("albedo"),
            normal: file("normal"),
            roughness: maybe("roughness"),
            ao: maybe("ao"),
            arm: maybe("arm"),
            own_work: None,
            mean: self.mean,
            colour: self.colour,
        }
    }

    /// Its line in the credits; `from` is the plant whose source it uses.
    fn credit(&self, from: &Plant) -> Credit {
        match from.sources.first() {
            Some(s) => Credit {
                what: self.name.clone(),
                title: s.title.clone(),
                author: s.author.clone(),
                licence: s.license.clone(),
                source: s.source.clone(),
                attribution_required: licence::check(&s.license) == Ok(Obligation::Attribution),
            },
            None => Credit {
                what: self.name.clone(),
                title: "own work".into(),
                author: OWN_AUTHOR.into(),
                licence: OWN_LICENCE.into(),
                source: from.own_work.clone().unwrap_or_default(),
                attribution_required: false,
            },
        }
    }

    /// The roles its recipe reads from its source.
    fn roles(&self) -> &'static [&'static str] {
        match self.recipe {
            Recipe::Photo { .. } => &["albedo", "normal"],
            Recipe::SpruceSprays { .. } | Recipe::BeechSprays { .. } => {
                &["albedo", "normal", "alpha", "roughness"]
            }
            Recipe::Birch { .. }
            | Recipe::DatePalm { .. }
            | Recipe::PalmFrond { .. }
            | Recipe::Crown { .. } => &[],
        }
    }

    /// Drawn by our own code.
    fn drawn(&self) -> bool {
        matches!(
            self.recipe,
            Recipe::Birch { .. } | Recipe::DatePalm { .. } | Recipe::PalmFrond { .. }
        )
    }
}

/// A texture array the app loads as one (a region's bark, …).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlantPack {
    pub id: String,
    /// The app draws it: `materials fetch` and `materials web` make it.
    #[serde(default)]
    pub shipped: bool,
    pub plants: Vec<String>,
}

/// The parsed manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlantManifest {
    #[serde(rename = "plant")]
    pub plants: Vec<Plant>,
    #[serde(rename = "pack")]
    pub packs: Vec<PlantPack>,
}

impl PlantManifest {
    /// Parses and validates.
    pub fn parse(text: &str) -> Result<Self, Vec<String>> {
        let m: Self = toml::from_str(text).map_err(|e| vec![format!("plants: {e}")])?;
        let errors = m.check();
        if errors.is_empty() {
            Ok(m)
        } else {
            Err(errors)
        }
    }

    /// Back to TOML (the library folder's copy).
    pub fn to_toml(&self) -> String {
        toml::to_string(self).expect("serialisable")
    }

    pub fn get(&self, id: &str) -> Option<&Plant> {
        self.plants.iter().find(|p| p.id == id)
    }

    /// Whether the picture is in a pack; one that is not is only there to
    /// make another of it.
    pub fn packed(&self, p: &Plant) -> bool {
        self.packs.iter().any(|k| k.plants.contains(&p.id))
    }

    /// The picture whose source `p` uses.
    fn origin<'a>(&'a self, p: &'a Plant) -> &'a Plant {
        match &p.recipe {
            Recipe::Crown { of, .. } => self.get(of).unwrap_or(p),
            _ => p,
        }
    }

    /// The manifest with the shipped packs and their pictures only (and the
    /// sheets these are made of).
    pub fn shipped(&self) -> Self {
        let packs: Vec<PlantPack> = self.packs.iter().filter(|p| p.shipped).cloned().collect();
        let made: Vec<&Plant> = (self.plants.iter())
            .filter(|p| packs.iter().any(|k| k.plants.contains(&p.id)))
            .collect();
        let used = |p: &&Plant| (made.iter()).any(|m| m.id == p.id || self.origin(m).id == p.id);
        Self {
            plants: self.plants.iter().filter(used).cloned().collect(),
            packs,
        }
    }

    /// The shipped barks and patterns as entries of the material library, in
    /// the order of the renderer's layers ([`crate::materials::BARK_IDS`],
    /// [`crate::materials::CROWN_IDS`]).
    pub fn materials(&self) -> Vec<Material> {
        crate::materials::BARK_IDS
            .iter()
            .chain(&crate::materials::CROWN_IDS)
            .filter_map(|id| self.get(id))
            .map(|p| p.material(self.origin(p)))
            .collect()
    }

    /// The packs as the browser's set stacks them.
    pub fn web_packs(&self) -> Vec<Pack> {
        self.packs
            .iter()
            .map(|p| Pack {
                id: p.id.clone(),
                materials: p.plants.clone(),
            })
            .collect()
    }

    /// Every problem of the manifest (empty = valid).
    pub fn check(&self) -> Vec<String> {
        let mut errors = Vec::new();
        let mut ids = BTreeSet::new();
        for p in &self.plants {
            let id = &p.id;
            let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
            if id.is_empty() || !id.bytes().all(plain) {
                errors.push(format!("plant `{id}`: ids are lowercase a-z, 0-9, _"));
            }
            if !ids.insert(id.as_str()) {
                errors.push(format!("{id}: listed twice"));
            }
            if !(p.size_m > 0.0 && p.size_m < 20.0) {
                errors.push(format!("{id}: size_m {} out of range", p.size_m));
            }
            for c in [p.mean, p.colour].into_iter().flatten() {
                if c.iter().any(|v| !(0.0..=1.0).contains(v)) {
                    errors.push(format!("{id}: {c:?} is no linear colour"));
                }
            }
            let kind = match p.recipe {
                Recipe::Photo { .. } | Recipe::Birch { .. } | Recipe::DatePalm { .. } => Kind::Bark,
                Recipe::SpruceSprays { .. } | Recipe::BeechSprays { .. } => Kind::Sheet,
                Recipe::Crown { .. } | Recipe::PalmFrond { .. } => Kind::Pattern,
            };
            if kind != p.kind {
                errors.push(format!("{id}: its recipe makes a {kind:?}"));
            }
            if let Recipe::Crown { of, .. } = &p.recipe
                && self.get(of).is_none_or(|s| s.kind != Kind::Sheet)
            {
                errors.push(format!("{id}: `{of}` is no sheet"));
            }
            let roles = p.roles();
            if usize::from(!roles.is_empty()) != p.sources.len() {
                errors.push(format!("{id}: {} sources for its recipe", p.sources.len()));
            }
            // Drawn by our own code: the entry says so, with the generator.
            let own = p.drawn();
            if p.own_work.as_deref() != own.then_some(OWN_WORK) {
                errors.push(format!(
                    "{id}: `own_work` is {:?}, not {:?}",
                    p.own_work,
                    own.then_some(OWN_WORK)
                ));
            }
            for s in &p.sources {
                errors.extend(check_source(id, s, roles));
            }
        }
        let mut packs = BTreeSet::new();
        for p in &self.packs {
            if !packs.insert(p.id.as_str()) {
                errors.push(format!("pack {}: listed twice", p.id));
            }
            if p.plants.is_empty() {
                errors.push(format!("pack {}: empty", p.id));
            }
            for id in &p.plants {
                if self.get(id).is_none() {
                    errors.push(format!("pack {}: no picture `{id}`", p.id));
                }
            }
        }
        errors
    }

    /// Credits of the pictures.
    pub fn credits(&self) -> Vec<Credit> {
        (self.plants.iter())
            .filter(|p| self.packed(p))
            .map(|p| p.credit(self.origin(p)))
            .collect()
    }
}

fn check_source(id: &str, s: &Source, roles: &[&str]) -> Vec<String> {
    let mut errors = Vec::new();
    if s.author.trim().is_empty() || s.title.trim().is_empty() {
        errors.push(format!("{id}: a source without author or title"));
    }
    if let Err(why) = licence::check(&s.license) {
        errors.push(format!("{id}: licence `{}`: {why}", s.license));
    }
    if !s.source.starts_with("https://") {
        errors.push(format!("{id}: `source` must be the asset's https:// page"));
    }
    if s.archive
        .as_ref()
        .is_some_and(|a| !a.starts_with("https://"))
    {
        errors.push(format!("{id}: archive must be an https:// URL"));
    }
    for r in roles {
        if !s.files.contains_key(*r) {
            errors.push(format!("{id}: no `{r}` file"));
        }
    }
    if s.files.contains_key("arm") == s.files.contains_key("roughness") {
        errors.push(format!("{id}: needs either `roughness` or `arm`"));
    }
    for (role, f) in &s.files {
        if !["albedo", "normal", "arm", "roughness", "ao", "alpha"].contains(&role.as_str()) {
            errors.push(format!("{id}: `{role}` is no role"));
        }
        if !is_sha256(&f.sha256) {
            errors.push(format!("{id}: {role} needs a sha256"));
        }
        if s.archive.is_none() && !f.file.starts_with("https://") {
            errors.push(format!("{id}: {role} `{}` is no https:// URL", f.file));
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materials::{BARK_IDS, CROWN_IDS, MaterialManifest};

    fn shipped() -> PlantManifest {
        PlantManifest::parse(SHIPPED).unwrap()
    }

    #[test]
    fn the_shipped_plants_are_complete_and_free_to_use() {
        let m = shipped();
        for s in m.plants.iter().flat_map(|p| &p.sources) {
            assert_eq!(s.license, "CC0-1.0", "{}", s.title);
        }
        // Every tree stage TX4a covers has a bark.
        for sp in [
            "norway_spruce",
            "beech",
            "scots_pine",
            "oak",
            "birch",
            "larch",
            "canary_pine",
            "date_palm",
            "slender_palm",
        ] {
            let n = m
                .plants
                .iter()
                .filter(|p| p.kind == Kind::Bark && p.species.iter().any(|s| s == sp))
                .count();
            assert_eq!(n, 1, "{sp}");
        }
        assert!(m.plants.iter().all(|p| p.mean.is_some()));
        // The barks and the crowns' patterns are the renderer's layers, and
        // only they are shipped; the sheets the patterns are made of come
        // along, but are no pictures of their own there.
        let shipped = m.shipped();
        let made: Vec<_> = (shipped.plants.iter())
            .filter(|p| shipped.packed(p))
            .map(|p| p.id.as_str())
            .collect();
        assert_eq!(made, [&BARK_IDS[..], &CROWN_IDS].concat());
        assert_eq!(shipped.plants.len(), made.len() + 2);
        assert_eq!(PlantManifest::parse(&shipped.to_toml()).unwrap(), shipped);
        assert_eq!(shipped.credits().len(), made.len());
        assert_eq!(shipped.web_packs()[0].materials, BARK_IDS);
        assert_eq!(shipped.web_packs()[1], crate::web_set::crown_pack());
        for id in CROWN_IDS {
            let p = m.get(id).unwrap();
            assert_eq!(p.kind, Kind::Pattern);
            let mean = p.mean.unwrap();
            assert!(mean.iter().all(|v| (v - PATTERN_LIGHT).abs() < 0.002));
        }
        let all = MaterialManifest::shipped().unwrap();
        let leaf = all.get("crown_leaf").unwrap();
        assert!(leaf.group == Group::Crown && leaf.title == "Leaf Set 024");
        for id in BARK_IDS {
            let x = all.get(id).unwrap();
            assert!(x.group == Group::Plant && x.mean.is_some() && !x.source.is_empty());
        }
        let own = m.credits().into_iter().filter(|c| c.title == "own work");
        assert!(own.map(|c| c.source).eq([OWN_WORK; 3]));
        assert!(OWN_WORK.ends_with(&format!("version {BAKE_VERSION}")));
        assert_eq!(m.credits().len(), m.plants.len());
    }

    #[test]
    fn a_picture_without_a_checked_source_is_refused() {
        let m = shipped();
        let bad = |f: &dyn Fn(&mut PlantManifest)| {
            let mut m = m.clone();
            f(&mut m);
            m.check().join("; ")
        };
        let photo = m.plants.iter().position(|p| !p.sources.is_empty()).unwrap();
        assert!(
            bad(&|m| m.plants[photo].sources[0].license = "CC-BY-NC-4.0".into())
                .contains("licence")
        );
        assert!(bad(&|m| m.plants[photo].sources[0].source = "a disk".into()).contains("https"));
        assert!(bad(&|m| m.plants[photo].sources.clear()).contains("0 sources"));
        assert!(
            bad(&|m| {
                m.plants[photo].sources[0].files.remove("normal");
            })
            .contains("`normal`")
        );
        let drawn = m
            .plants
            .iter()
            .position(|p| p.sources.is_empty() && p.own_work.is_some());
        let drawn = drawn.unwrap();
        assert!(bad(&|m| m.plants[drawn].own_work = None).contains("own_work"));
        assert!(bad(&|m| m.plants[photo].kind = Kind::Pattern).contains("makes a Bark"));
        assert!(bad(&|m| m.packs[0].plants.push("bark_plum".into())).contains("bark_plum"));
        let again = m.plants[photo].clone();
        assert!(bad(&|m| m.plants.push(again.clone())).contains("twice"));
    }
}
