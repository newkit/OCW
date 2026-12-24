//! The material library as the browser app loads it (realism plan E1, spec
//! 4.6 *The browser's texture set*): the same materials as
//! [`crate::materials`], stacked to one texture array per use (a *pack*:
//! the ground of a region, the roads, the houses, riders and bikes) and
//! written in the block formats the visitors' GPUs read:
//!
//! - **ASTC 6 × 6** ([`Family::Astc`]): iPhones, iPads, Android phones,
//!   the Quest;
//! - **ETC2 / EAC** ([`Family::Etc2`]): phones without ASTC;
//! - **BC7 / BC5** ([`Family::Bc`]): desktop browsers.
//!
//! Each pack comes in two sizes that take the same memory in every family
//! (ASTC packs 6 × 6 texels into the 16 bytes the others use for 4 × 4):
//! 768 / 384 px in ASTC, 512 / 256 px in the others. Phones take the small
//! size ([`Tier`]): the iPhone's graphics memory leaves about 9 MB for the
//! textures of a ride.
//!
//! `ocw-assets materials web` writes the folder (`index.json`, the packs
//! with a piece of their SHA-256 in the name, `CREDITS.md`); the site
//! serves it beside the page, and the page's `config.json` names it
//! (`materials`). This module also has what the app needs to choose and
//! check the files; it does not read files itself.

use serde::{Deserialize, Serialize};

use crate::joinery::SHEET_IDS;
use crate::ktx2::{TexFormat, Texture, full_chain};
use crate::materials::{BUILDING_IDS, GEAR_IDS, GROUND_IDS, MaterialManifest, ROAD_IDS};

/// File name of the index in a web set's folder.
pub const INDEX_FILE: &str = "index.json";
/// Version of the index's layout.
pub const INDEX_VERSION: u32 = 1;
/// KTX2 metadata key of a pack's material ids, in layer order.
pub const META_LAYERS: &str = "OCWlayers";

/// A family of block formats: what one GPU reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Family {
    Bc,
    Astc,
    Etc2,
}

impl Family {
    pub const ALL: [Family; 3] = [Family::Bc, Family::Astc, Family::Etc2];

    pub fn name(self) -> &'static str {
        match self {
            Family::Bc => "bc",
            Family::Astc => "astc",
            Family::Etc2 => "etc2",
        }
    }

    /// Albedo and roughness.
    pub fn albedo(self) -> TexFormat {
        match self {
            Family::Bc => TexFormat::Bc7Srgb,
            Family::Astc => TexFormat::Astc6x6Srgb,
            Family::Etc2 => TexFormat::Etc2Srgb,
        }
    }

    /// A normal's x and y.
    pub fn normal(self) -> TexFormat {
        match self {
            Family::Bc => TexFormat::Bc5,
            Family::Astc => TexFormat::Astc6x6,
            Family::Etc2 => TexFormat::EacRg,
        }
    }

    /// The family for a GPU: BC first (a desktop GPU that also reads the
    /// others emulates them), then ASTC (sharper than ETC2 in the same
    /// memory).
    pub fn choose(bc: bool, astc: bool, etc2: bool) -> Option<Self> {
        [(bc, Family::Bc), (astc, Family::Astc), (etc2, Family::Etc2)]
            .into_iter()
            .find_map(|(has, f)| has.then_some(f))
    }

    /// The two sizes (px): full, small.
    pub fn sizes(self) -> [u32; 2] {
        match self {
            Family::Astc => [768, 384],
            Family::Bc | Family::Etc2 => [512, 256],
        }
    }
}

/// Which map of the materials a file holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Map {
    Albedo,
    Normal,
}

impl Map {
    pub const ALL: [Map; 2] = [Map::Albedo, Map::Normal];

    pub fn name(self) -> &'static str {
        match self {
            Map::Albedo => "albedo",
            Map::Normal => "normal",
        }
    }

    pub fn format(self, f: Family) -> TexFormat {
        match self {
            Map::Albedo => f.albedo(),
            Map::Normal => f.normal(),
        }
    }
}

/// How much of the set a device takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tier {
    /// Desktop browsers: every pack in the full size.
    Full,
    /// Phones, tablets and headsets: every pack in the small size.
    Phone,
}

impl Tier {
    pub fn name(self) -> &'static str {
        match self {
            Tier::Full => "full",
            Tier::Phone => "phone",
        }
    }

    /// The size of `pack` (px).
    pub fn px(self, family: Family) -> u32 {
        let [full, small] = family.sizes();
        match self {
            Tier::Phone => small,
            Tier::Full => full,
        }
    }
}

pub const ROAD_PACK: &str = "road";
pub const BUILDING_PACK: &str = "building";
pub const GEAR_PACK: &str = "gear";
/// The crowns' patterns ([`crate::materials::CROWN_IDS`]); a pack of
/// `assets/plants.toml`, one texture without normals.
pub const CROWN_PACK: &str = "crowns";

/// The pack of a ground set (`default` or a `[[region]]`'s id).
pub fn ground_pack(set: &str) -> String {
    format!("ground-{set}")
}

/// A texture array: its id and its materials in layer order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pack {
    pub id: String,
    pub materials: Vec<String>,
}

impl Pack {
    /// The maps its set has.
    pub fn maps(&self) -> &'static [Map] {
        if self.id == CROWN_PACK {
            &[Map::Albedo]
        } else {
            &Map::ALL
        }
    }
}

/// The crowns' pack, as the app asks for it.
pub fn crown_pack() -> Pack {
    Pack {
        id: CROWN_PACK.into(),
        materials: crate::materials::CROWN_IDS.map(String::from).into(),
    }
}

/// Every pack of `manifest`.
pub fn packs(manifest: &MaterialManifest) -> Vec<Pack> {
    let of = |id: &str, ids: &[&str]| Pack {
        id: id.to_owned(),
        materials: ids.iter().map(|s| (*s).to_owned()).collect(),
    };
    let mut v = vec![of(&ground_pack("default"), &GROUND_IDS)];
    v.extend(manifest.regions.iter().map(|r| Pack {
        id: ground_pack(&r.id),
        materials: GROUND_IDS.iter().map(|s| r.layer(s)).collect(),
    }));
    v.push(of(ROAD_PACK, &ROAD_IDS));
    let houses: Vec<&str> = BUILDING_IDS.into_iter().chain(SHEET_IDS).collect();
    v.push(of(BUILDING_PACK, &houses));
    v.push(of(GEAR_PACK, &GEAR_IDS));
    v
}

/// One file of the set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebFile {
    pub pack: String,
    pub map: Map,
    pub family: Family,
    pub px: u32,
    /// File name (with a piece of the hash: it may be cached for ever).
    pub file: String,
    pub bytes: u64,
    pub sha256: String,
}

impl WebFile {
    /// The SHA-256 as a subresource integrity value: the browser checks the
    /// download with it (`fetch(…, { integrity })`).
    pub fn integrity(&self) -> Option<String> {
        use base64::Engine;
        if !self.sha256.is_ascii() || self.sha256.len() != 64 {
            return None;
        }
        let raw: Vec<u8> = (0..32)
            .map(|i| u8::from_str_radix(&self.sha256[2 * i..2 * i + 2], 16).ok())
            .collect::<Option<_>>()?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(raw);
        Some(format!("sha256-{b64}"))
    }
}

/// `index.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebIndex {
    pub version: u32,
    pub files: Vec<WebFile>,
}

impl WebIndex {
    pub fn parse(json: &str) -> Result<Self, String> {
        let i: Self = serde_json::from_str(json).map_err(|e| format!("{INDEX_FILE}: {e}"))?;
        if i.version != INDEX_VERSION {
            return Err(format!(
                "{INDEX_FILE}: version {}, this app reads {INDEX_VERSION}",
                i.version
            ));
        }
        for f in &i.files {
            let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_');
            if f.file.starts_with('.') || !f.file.bytes().all(plain) {
                return Err(format!("{INDEX_FILE}: `{}` is no file name", f.file));
            }
            if f.integrity().is_none() {
                return Err(format!("{INDEX_FILE}: {} has no SHA-256", f.file));
            }
        }
        Ok(i)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("serialisable") + "\n"
    }

    pub fn find(&self, pack: &str, map: Map, family: Family, tier: Tier) -> Option<&WebFile> {
        let px = tier.px(family);
        self.files
            .iter()
            .find(|f| f.pack == pack && f.map == map && f.family == family && f.px == px)
    }

    /// Bytes `tier` loads for `packs` (download and GPU memory alike: the
    /// blocks go to the GPU as they are).
    pub fn bytes(&self, packs: &[&str], family: Family, tier: Tier) -> u64 {
        packs
            .iter()
            .flat_map(|p| Map::ALL.map(|m| self.find(p, m, family, tier)))
            .flatten()
            .map(|f| f.bytes)
            .sum()
    }
}

/// Reads a pack's file and checks that it is what the app draws with: the
/// family's format, the size, a full mip chain, the materials in order.
pub fn read_pack(f: &WebFile, materials: &[String], bytes: &[u8]) -> Result<Texture, String> {
    let t = crate::ktx2::read(bytes).map_err(|e| format!("{}: {e}", f.file))?;
    let want = f.map.format(f.family);
    if t.format != want
        || (t.width, t.height) != (f.px, f.px)
        || t.levels.len() as u32 != full_chain(f.px, f.px)
    {
        return Err(format!(
            "{}: {:?} {} × {} with {} levels, expected {want:?} {}² with a full mip chain",
            f.file,
            t.format,
            t.width,
            t.height,
            t.levels.len(),
            f.px
        ));
    }
    let layers = t.meta(META_LAYERS).unwrap_or_default();
    if t.layers as usize != materials.len() || !layers.split(' ').eq(materials.iter()) {
        return Err(format!(
            "{}: layers `{layers}`, expected `{}`",
            f.file,
            materials.join(" ")
        ));
    }
    Ok(t)
}

#[cfg(feature = "tools")]
mod build {
    use super::*;
    use crate::convert;
    use crate::fetch;
    use crate::materials::{CREDITS_FILE, Material, credits_markdown, sha256_hex};
    use crate::plants::{Plant, PlantManifest};
    use std::collections::BTreeMap;
    use std::path::Path;

    /// Version of the set's encoding: a change writes every pack again.
    const WEB_CONVERTER: u32 = 1;

    /// Writes the web set of `manifest` into `out` (sources from `cache`);
    /// returns its index. A folder made from the same pins is left alone.
    /// The packs of `plants` are in it too (the app ignores packs it does
    /// not know).
    pub fn build(
        manifest: &MaterialManifest,
        plants: &PlantManifest,
        out: &Path,
        cache: &Path,
        families: &[Family],
    ) -> Result<WebIndex, String> {
        let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
        let mut packs = packs(manifest);
        let pictures: Vec<&Plant> = (plants.plants.iter())
            .filter(|p| plants.packed(p))
            .collect();
        packs.extend(plants.web_packs());
        let used: Vec<&Material> = manifest
            .materials
            .iter()
            .filter(|m| packs.iter().any(|p| p.materials.contains(&m.id)))
            .collect();
        let mut stamp = format!("web set {WEB_CONVERTER} families {families:?} packs {packs:?}\n");
        for m in &used {
            stamp.push_str(&format!("{}\n{}", m.id, m.stamp()));
        }
        for p in &pictures {
            stamp.push_str(&crate::plantbake::stamp(plants, p));
        }
        let stamp = sha256_hex(stamp.as_bytes());
        let stamp_path = out.join("stamp");
        let index_path = out.join(INDEX_FILE);
        if std::fs::read_to_string(&stamp_path).is_ok_and(|s| s == stamp)
            && let Ok(json) = std::fs::read_to_string(&index_path)
            && let Ok(i) = WebIndex::parse(&json)
            && i.files
                .iter()
                .all(|f| std::fs::metadata(out.join(&f.file)).is_ok_and(|m| m.len() == f.bytes))
        {
            return Ok(i);
        }
        std::fs::create_dir_all(out).map_err(|e| io(out, e))?;
        let _ = std::fs::remove_file(&stamp_path);
        // Every material once per format and size.
        let mut made: BTreeMap<(String, usize, usize, usize), Texture> = BTreeMap::new();
        let mut report = fetch::Report::default();
        for m in &used {
            let pictures = fetch::Pictures::of(m, cache, &mut report)?;
            for (fi, family) in families.iter().enumerate() {
                for (si, px) in family.sizes().into_iter().enumerate() {
                    let (colour, normals) = pictures.at(px)?;
                    let a = fetch::encode_colour(m, &colour, &normals, *family)?;
                    let n = convert::encode_normal(&normals, &m.id, *family)?;
                    made.insert((m.id.clone(), fi, si, 0), a);
                    made.insert((m.id.clone(), fi, si, 1), n);
                }
            }
            eprintln!("encoded {}", m.id);
        }
        for p in &pictures {
            let img = crate::plantbake::paint(plants, p, cache, &mut report)?;
            for (fi, family) in families.iter().enumerate() {
                for (si, px) in family.sizes().into_iter().enumerate() {
                    let (a, n) = crate::plantbake::textures(p, &img, px, *family)?;
                    made.insert((p.id.clone(), fi, si, 0), a);
                    if let Some(n) = n {
                        made.insert((p.id.clone(), fi, si, 1), n);
                    }
                }
            }
            eprintln!("encoded {}", p.id);
        }
        let mut index = WebIndex {
            version: INDEX_VERSION,
            files: Vec::new(),
        };
        for p in &packs {
            for (fi, family) in families.iter().enumerate() {
                for (si, px) in family.sizes().into_iter().enumerate() {
                    for (mi, map) in p.maps().iter().copied().enumerate() {
                        let layers: Vec<&Texture> = p
                            .materials
                            .iter()
                            .map(|id| {
                                made.get(&(id.clone(), fi, si, mi))
                                    .ok_or_else(|| format!("{}: material `{id}` missing", p.id))
                            })
                            .collect::<Result<_, _>>()?;
                        let meta = vec![(META_LAYERS.into(), p.materials.join(" "))];
                        let bytes = crate::ktx2::write(&Texture::stack(&layers, meta)?)?;
                        let sha256 = sha256_hex(&bytes);
                        let file = format!(
                            "{}.{}.{}{px}.{}.ktx2",
                            p.id,
                            map.name(),
                            family.name(),
                            &sha256[..12]
                        );
                        let path = out.join(&file);
                        std::fs::write(&path, &bytes).map_err(|e| io(&path, e))?;
                        index.files.push(WebFile {
                            pack: p.id.clone(),
                            map,
                            family: *family,
                            px,
                            file,
                            bytes: bytes.len() as u64,
                            sha256,
                        });
                    }
                }
            }
        }
        // Files of an older build are not served along.
        if let Ok(dir) = std::fs::read_dir(out) {
            for e in dir.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.ends_with(".ktx2") && !index.files.iter().any(|f| f.file == name) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        let credits = out.join(CREDITS_FILE);
        let text = credits_markdown(manifest, &plants.credits());
        std::fs::write(&credits, text).map_err(|e| io(&credits, e))?;
        std::fs::write(&index_path, index.to_json()).map_err(|e| io(&index_path, e))?;
        std::fs::write(&stamp_path, stamp).map_err(|e| io(&stamp_path, e))?;
        Ok(index)
    }
}

#[cfg(feature = "tools")]
pub use build::build;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materials::SHIPPED;

    fn manifest() -> MaterialManifest {
        MaterialManifest::parse(SHIPPED).unwrap()
    }

    fn file(pack: &str, map: Map, family: Family, px: u32) -> WebFile {
        WebFile {
            pack: pack.into(),
            map,
            family,
            px,
            file: format!("{pack}.{}.{}{px}.ktx2", map.name(), family.name()),
            bytes: 100,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        }
    }

    /// Desktop GPUs take BC, phones and headsets ASTC, the rest ETC2;
    /// without any the ground stays flat.
    #[test]
    fn the_family_follows_the_gpu() {
        assert_eq!(Family::choose(true, true, true), Some(Family::Bc));
        assert_eq!(Family::choose(false, true, true), Some(Family::Astc));
        assert_eq!(Family::choose(false, false, true), Some(Family::Etc2));
        assert_eq!(Family::choose(false, false, false), None);
    }

    /// Every family's level 0 is a multiple of its block (WebGPU and wgpu
    /// refuse other sizes) and both sizes cost the same in every family.
    #[test]
    fn sizes_fit_the_blocks_and_cost_the_same() {
        for f in Family::ALL {
            for (i, px) in f.sizes().into_iter().enumerate() {
                for m in Map::ALL {
                    let t = m.format(f);
                    assert_eq!(px % t.block_px(), 0, "{f:?} {px}");
                    assert_eq!(t.level_bytes(px, px), [262_144, 65_536][i], "{f:?}");
                }
            }
        }
    }

    /// The packs of the shipped manifest: every material the renderer
    /// draws, the volcanic ground with its own rock.
    #[test]
    fn the_shipped_manifest_has_every_pack() {
        let m = manifest();
        let p = packs(&m);
        let ids: Vec<&str> = p.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "ground-default",
                "ground-volcanic",
                "road",
                "building",
                "gear"
            ]
        );
        for pack in &p {
            for id in &pack.materials {
                assert!(m.get(id).is_some(), "{}: {id}", pack.id);
            }
        }
        assert_ne!(p[0].materials, p[1].materials);
        assert_eq!(p[0].materials.len(), p[1].materials.len());
        // The crowns' patterns come as one texture, the rest as two.
        assert!(p.iter().all(|p| p.maps() == Map::ALL));
        assert_eq!(crown_pack().maps(), [Map::Albedo]);
    }

    #[test]
    fn a_phone_takes_the_small_sizes() {
        assert_eq!(Tier::Phone.px(Family::Astc), 384);
        assert_eq!(Tier::Phone.px(Family::Etc2), 256);
        assert_eq!(Tier::Full.px(Family::Astc), 768);
        let i = WebIndex {
            version: INDEX_VERSION,
            files: vec![
                file("road", Map::Albedo, Family::Astc, 768),
                file("road", Map::Albedo, Family::Astc, 384),
                file("road", Map::Normal, Family::Astc, 768),
            ],
        };
        let back = WebIndex::parse(&i.to_json()).unwrap();
        assert_eq!(back, i);
        let f = back.find("road", Map::Albedo, Family::Astc, Tier::Phone);
        assert_eq!(f.unwrap().px, 384);
        assert!(
            back.find("road", Map::Albedo, Family::Bc, Tier::Full)
                .is_none()
        );
        assert_eq!(back.bytes(&["road"], Family::Astc, Tier::Full), 200);
    }

    /// The index names plain files with a hash, nothing outside its folder.
    #[test]
    fn a_bad_index_is_refused() {
        let ok = WebIndex {
            version: INDEX_VERSION,
            files: vec![file("road", Map::Albedo, Family::Astc, 768)],
        };
        assert_eq!(
            ok.files[0].integrity().as_deref(),
            Some("sha256-ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=")
        );
        for bad in ["../x.ktx2", "a/b.ktx2", ".hidden", "https:x"] {
            let mut i = ok.clone();
            i.files[0].file = bad.into();
            assert!(WebIndex::parse(&i.to_json()).is_err(), "{bad}");
        }
        let mut i = ok.clone();
        i.files[0].sha256 = "12".into();
        assert!(WebIndex::parse(&i.to_json()).is_err());
        let mut i = ok;
        i.version = 99;
        assert!(WebIndex::parse(&i.to_json()).unwrap_err().contains("99"));
    }

    /// A pack is only drawn if it is the one the app expects.
    #[test]
    fn a_pack_with_other_layers_or_size_is_refused() {
        let layer = |px: u32| Texture {
            format: TexFormat::EacRg,
            width: px,
            height: px,
            layers: 1,
            levels: (0..full_chain(px, px))
                .map(|i| vec![7; TexFormat::EacRg.level_bytes(px >> i, px >> i)])
                .collect(),
            metadata: vec![],
        };
        let (a, b) = (layer(16), layer(16));
        let meta = vec![(META_LAYERS.into(), "x y".into())];
        let bytes = crate::ktx2::write(&Texture::stack(&[&a, &b], meta).unwrap()).unwrap();
        let f = file("p", Map::Normal, Family::Etc2, 16);
        let ids = |s: &[&str]| s.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        assert_eq!(read_pack(&f, &ids(&["x", "y"]), &bytes).unwrap().layers, 2);
        assert!(read_pack(&f, &ids(&["y", "x"]), &bytes).is_err());
        assert!(read_pack(&f, &ids(&["x"]), &bytes).is_err());
        let other = file("p", Map::Normal, Family::Etc2, 32);
        assert!(read_pack(&other, &ids(&["x", "y"]), &bytes).is_err());
        let albedo = file("p", Map::Albedo, Family::Etc2, 16);
        assert!(read_pack(&albedo, &ids(&["x", "y"]), &bytes).is_err());
        assert!(read_pack(&f, &ids(&["x", "y"]), &bytes[..100]).is_err());
    }
}
