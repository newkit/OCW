//! The material library on the GPU (spec §4.6, Phase 8 T1/T2): the ground
//! and road materials of `assets/materials/` (`scripts/fetch-materials.sh`)
//! as two texture arrays each (albedo + roughness BC7, normal BC5).
//!
//! The library is looked for beside the binary, in the AppImage / macOS
//! bundle layout, in the checkout and in `$OCW_MATERIALS`
//! (`ocw_assets::materials::library_candidates`); `OCW_MATERIALS=off`
//! turns it off. Without it, or on a GPU without BC texture compression,
//! the world keeps the flat land-use colours. The console command
//! `materials` reports which library is in use and lists the credits.
//!
//! **The look and its textures are two things** (realism plan E1): the
//! layers' sizes, mean colours and class mixes ([`MaterialLibrary::look_only`])
//! are what the tiles are built for, the textures ([`Maps`]) can come later
//! and go again ([`crate::material_stream`], the browser): the materials
//! take them in place ([`sync_maps`]), no tile is built again.

use bevy::asset::RenderAssetUsages;
use bevy::image::{
    CompressedImageFormatSupport, CompressedImageFormats, ImageAddressMode, ImageFilterMode,
    ImageSampler, ImageSamplerDescriptor,
};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AstcBlock, AstcChannel, Extent3d, TextureDataOrder, TextureDescriptor, TextureDimension,
    TextureFormat, TextureUsages, TextureViewDescriptor, TextureViewDimension,
};
use clap::Command;
use ocw_assets::joinery::SHEET_IDS;
use ocw_assets::ktx2::TexFormat;
use ocw_assets::materials::{
    BUILDING_IDS, GEAR_IDS, GROUND_IDS, Library, Loaded, Material, MaterialManifest, ROAD_IDS,
    UNKNOWN_MEAN,
};

use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};
use crate::ground::{ClassMix, GROUND_LAYERS, TerrainLook, TerrainMaterial};
use crate::material_stream::MaterialStream;
use crate::road_material::RoadMaterial;

/// The two texture arrays of a use: albedo with roughness, and normals.
#[derive(Debug, Clone, PartialEq)]
pub struct Maps {
    pub albedo: Handle<Image>,
    pub normal: Handle<Image>,
}

/// The ground of one region: the nine layer slots filled with the
/// region's materials (`[[region]]` in `assets/materials.toml`; the first
/// set is the default) and its class mix.
#[derive(Clone)]
pub struct GroundSet {
    pub id: String,
    pub time_zones: Vec<String>,
    /// `None`: not loaded (yet).
    pub maps: Option<Maps>,
    /// Look with the layer sizes, as textured
    /// ([`GroundSet::look_now`]: as it is drawn now).
    pub look: TerrainLook,
    /// Mean albedo of the layers (linear RGB).
    pub means: [[f32; 3]; GROUND_LAYERS],
    pub mix: ClassMix,
}

/// A layer of the library: its repeat size (m), the mean colour it is drawn
/// in and what its picture is multiplied by for it (1 where the picture's
/// own mean is right; [`Material::picture_tint`]).
#[derive(Clone, Copy)]
struct LayerLook {
    size: f32,
    /// The picture's own mean.
    mean: [f32; 3],
    colour: [f32; 3],
    tint: [f32; 3],
}

impl LayerLook {
    fn of(m: &Material, mean: [f32; 3]) -> Self {
        Self {
            size: m.size_m,
            mean,
            colour: m.base_colour(mean),
            tint: m.picture_tint(mean),
        }
    }
}

impl GroundSet {
    /// The look with or without the textures, as they are here now.
    pub fn look_now(&self) -> TerrainLook {
        let mut look = self.look;
        look.mode.x = if self.maps.is_some() { 1.0 } else { 0.0 };
        look
    }

    /// [`GroundSet::look_now`] with the region's tint per layer
    /// ([`crate::package::TileLook::near_tint`]) on top of what brings the
    /// pictures to their materials' colours.
    pub fn look_tinted(&self, near_tint: Option<[[f32; 3]; GROUND_LAYERS]>) -> TerrainLook {
        let mut look = self.look_now();
        for (slot, [r, g, b]) in look
            .material_tint
            .iter_mut()
            .zip(near_tint.into_iter().flatten())
        {
            *slot *= Vec4::new(r, g, b, 1.0);
        }
        look
    }
}

/// The loaded library (absent until loaded; [`MaterialState`] says why not).
#[derive(Resource, Clone)]
pub struct MaterialLibrary {
    /// The default ground set first, then one per region.
    pub sets: Vec<GroundSet>,
    /// The road layers' textures (`None`: not loaded yet).
    pub road: Option<Maps>,
    /// Repeat sizes of the road layers (m).
    pub road_sizes: [f32; ROAD_IDS.len()],
    /// The mean colour each road layer is drawn in (linear RGB).
    pub road_means: [[f32; 3]; ROAD_IDS.len()],
    /// What each road layer's picture is multiplied by for it.
    pub road_tints: [[f32; 3]; ROAD_IDS.len()],
    /// The building layers (Phase 8 T4; `None`: a library without them,
    /// the houses keep flat colours).
    pub buildings: Option<BuildingLayers>,
    /// The rider and bike layers (Phase 8 T6; `None`: an older library,
    /// riders and bikes keep their procedural detail only).
    pub gear: Option<GearLayers>,
    /// The browser's patterns on the tree crowns (`CROWN_IDS`; the desktop
    /// reads them with the bark, [`crate::bark`]).
    pub crowns: Option<Handle<Image>>,
    pub credits: Vec<String>,
    pub dir: String,
    /// Whether the orthophoto corridor (spec §14 Phase 8 T7) is drawn with
    /// it: its tile textures are BC3, 2.7 MB each and made on the CPU, so
    /// only with the desktop's library.
    pub corridor: bool,
    /// The textures were given up for this ride
    /// ([`crate::material_stream::make_way`]).
    pub flat: bool,
}

impl MaterialLibrary {
    /// The library of `manifest` without its textures: the sizes, mean
    /// colours and class mixes everything is built for. `mean`: the mean
    /// of a material's picture; it is drawn in its `colour` if it has one.
    pub fn look_only(
        manifest: &MaterialManifest,
        mean: impl Fn(&Material) -> [f32; 3],
    ) -> Result<Self, String> {
        let find = |id: &str| {
            manifest
                .get(id)
                .ok_or_else(|| format!("material `{id}` missing"))
        };
        let layer = |id: &str| find(id).map(|m| LayerLook::of(m, mean(m)));
        let road = ROAD_IDS
            .iter()
            .map(|id| layer(id))
            .collect::<Result<Vec<_>, _>>()?;
        let ground = |id: &str, time_zones: Vec<String>, ids: Vec<String>, mix: ClassMix| {
            let layers = ids
                .iter()
                .map(|id| layer(id))
                .collect::<Result<Vec<_>, String>>()?;
            let mut look = ground_look(&ids);
            look.mode.x = 1.0;
            for (i, l) in layers.iter().enumerate() {
                look.set_size(i, l.size);
                let [r, g, b] = l.tint;
                look.material_tint[i] = Vec4::new(r, g, b, 1.0);
            }
            Ok::<_, String>(GroundSet {
                id: id.to_owned(),
                time_zones,
                maps: None,
                look,
                means: std::array::from_fn(|i| layers[i].colour),
                mix,
            })
        };
        let mut sets = vec![ground(
            "default",
            Vec::new(),
            GROUND_IDS.iter().map(|s| (*s).to_owned()).collect(),
            crate::ground::default_mix(),
        )?];
        for r in &manifest.regions {
            sets.push(ground(
                &r.id,
                r.time_zones.clone(),
                GROUND_IDS.iter().map(|s| r.layer(s)).collect(),
                crate::ground::region_mix(r),
            )?);
        }
        let buildings = BUILDING_IDS
            .iter()
            .map(|id| layer(id))
            .collect::<Result<Vec<_>, _>>();
        let gear = GEAR_IDS
            .iter()
            .map(|id| layer(id))
            .collect::<Result<Vec<_>, _>>();
        let old = |what: &str, e: String| warn!("{what} without textures: {e}");
        Ok(Self {
            sets,
            road: None,
            road_sizes: std::array::from_fn(|i| road[i].size),
            road_means: std::array::from_fn(|i| road[i].colour),
            road_tints: std::array::from_fn(|i| road[i].tint),
            buildings: buildings
                .map_err(|e| old("houses", e))
                .ok()
                .map(|l| BuildingLayers {
                    maps: None,
                    sheets: SHEET_IDS.iter().all(|id| find(id).is_ok()),
                    sizes: std::array::from_fn(|i| l[i].size),
                    means: std::array::from_fn(|i| l[i].mean),
                    colours: std::array::from_fn(|i| l[i].colour),
                }),
            gear: gear
                .map_err(|e| old("riders and bikes", e))
                .ok()
                .map(|l| GearLayers {
                    maps: None,
                    sizes: std::array::from_fn(|i| l[i].size),
                    means: std::array::from_fn(|i| l[i].mean),
                }),
            crowns: None,
            credits: ocw_assets::materials::credits(manifest)
                .iter()
                .map(|c| c.line())
                .collect(),
            dir: String::new(),
            corridor: false,
            flat: false,
        })
    }

    /// What tiles are built for: without splat weights once the textures
    /// are given up.
    pub fn splat_mix(&self, set: &GroundSet) -> Option<std::sync::Arc<ClassMix>> {
        (!self.flat).then(|| std::sync::Arc::new(set.mix))
    }

    /// The slot of a pack's textures ([`ocw_assets::web_set::packs`]).
    pub fn maps_mut(&mut self, pack: &str) -> Option<&mut Option<Maps>> {
        use ocw_assets::web_set::{BUILDING_PACK, GEAR_PACK, ROAD_PACK, ground_pack};
        match pack {
            ROAD_PACK => Some(&mut self.road),
            BUILDING_PACK => self.buildings.as_mut().map(|b| &mut b.maps),
            GEAR_PACK => self.gear.as_mut().map(|g| &mut g.maps),
            _ => self
                .sets
                .iter_mut()
                .find(|s| ground_pack(&s.id) == pack)
                .map(|s| &mut s.maps),
        }
    }

    /// Takes a pack's textures (`normal`: none for the crowns' patterns).
    pub fn put(&mut self, pack: &str, albedo: Handle<Image>, normal: Option<Handle<Image>>) {
        if pack == ocw_assets::web_set::CROWN_PACK {
            self.crowns = Some(albedo);
        } else if let (Some(slot), Some(normal)) = (self.maps_mut(pack), normal) {
            *slot = Some(Maps { albedo, normal });
        }
    }

    /// Every texture gone (their memory with the last material that lets
    /// go of them, [`sync_maps`]); the look stays.
    pub fn drop_maps(&mut self) {
        self.road = None;
        self.crowns = None;
        self.sets.iter_mut().for_each(|s| s.maps = None);
        if let Some(b) = &mut self.buildings {
            b.maps = None;
        }
        if let Some(g) = &mut self.gear {
            g.maps = None;
        }
    }

    /// The ground set of a package with this time zone.
    pub fn set_for(&self, time_zone: Option<&str>) -> &GroundSet {
        time_zone
            .and_then(|tz| {
                self.sets
                    .iter()
                    .find(|s| s.time_zones.iter().any(|z| z == tz))
            })
            .unwrap_or(&self.sets[0])
    }
}

/// The building materials as texture arrays, in `house_style::Layer`
/// order (`ocw_assets::materials::BUILDING_IDS`).
#[derive(Clone)]
pub struct BuildingLayers {
    pub maps: Option<Maps>,
    /// The sheets of shutters and doors (`ocw_assets::joinery`) are layers
    /// of the maps too, after the building materials. A library of before
    /// them has none.
    pub sheets: bool,
    /// Repeat sizes (m).
    pub sizes: [f32; crate::house_style::LAYERS],
    /// Mean albedo of the pictures (linear RGB): the shader divides by it.
    pub means: [[f32; 3]; crate::house_style::LAYERS],
    /// The materials' own colours (linear RGB), where a house has none.
    pub colours: [[f32; 3]; crate::house_style::LAYERS],
}

/// The rider and bike materials as texture arrays, in
/// `ocw_assets::materials::GEAR_IDS` order (Phase 8 T6: jersey knit,
/// carbon twill, saddle leather).
#[derive(Clone)]
pub struct GearLayers {
    pub maps: Option<Maps>,
    pub sizes: [f32; GEAR_IDS.len()],
    pub means: [[f32; 3]; GEAR_IDS.len()],
}

/// Whether the library is in use, and why not.
#[derive(Resource, Debug, Clone, PartialEq, Default)]
pub enum MaterialState {
    #[default]
    Pending,
    Loaded(String),
    /// The look is in use, the textures come ([`crate::material_stream`]).
    Streaming(String),
    Unavailable(String),
}

pub struct MaterialsPlugin;

impl Plugin for MaterialsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<MaterialState>()
            .add_systems(
                PreUpdate,
                load_library.run_if(|s: Res<MaterialState>| *s == MaterialState::Pending),
            )
            .add_systems(
                Update,
                (
                    crate::material_stream::take_textures,
                    crate::material_stream::make_way,
                    sync_maps.run_if(resource_exists_and_changed::<MaterialLibrary>),
                )
                    .chain(),
            )
            .console_command(ConsoleCommand::new(
                Permission::User,
                Command::new("materials")
                    .about("Material library (spec §4.6): which one is in use, and its credits"),
                materials_command,
            ));
    }
}

fn materials_command(world: &mut World, _: &clap::ArgMatches) -> Result<String, String> {
    let mut out = match world.resource::<MaterialState>().clone() {
        MaterialState::Pending => "material library: not loaded yet".to_owned(),
        MaterialState::Loaded(d) => format!("material library: {d}"),
        MaterialState::Streaming(d) => match world.get_resource::<MaterialStream>() {
            Some(m) => format!("material library: {d}: {}", m.status()),
            None => format!("material library: {d}"),
        },
        MaterialState::Unavailable(why) => format!("material library: off ({why}); flat colours"),
    };
    if let Some(lib) = world.get_resource::<MaterialLibrary>() {
        for c in &lib.credits {
            out.push('\n');
            out.push_str(c);
        }
    }
    Ok(out)
}

/// The folder of the library, if any (`OCW_MATERIALS=off`: none).
pub fn library_dir() -> Option<std::path::PathBuf> {
    let env = std::env::var("OCW_MATERIALS").ok();
    if env.as_deref() == Some("off") {
        return None;
    }
    let exe = std::env::current_exe().ok();
    let checkout = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let candidates =
        ocw_assets::materials::library_candidates(env.as_deref(), exe.as_deref(), Some(&checkout));
    ocw_assets::materials::find_library(&candidates, |p| p.is_file())
}

fn load_library(
    mut commands: Commands,
    mut state: ResMut<MaterialState>,
    support: Option<Res<CompressedImageFormatSupport>>,
    mut images: ResMut<Assets<Image>>,
    stream: Option<ResMut<MaterialStream>>,
) {
    let Some(support) = support else {
        // No render device (headless tests): stay flat.
        *state = MaterialState::Unavailable("no GPU".into());
        return;
    };
    // The browser: the look now, the textures while riding.
    if let Some(mut stream) = stream {
        *state = match stream.start(support.0) {
            Ok(lib) => {
                info!("material library: {}", stream.status());
                commands.insert_resource(lib);
                MaterialState::Streaming("the page's texture set".into())
            }
            Err(why) => {
                info!("material library off: {why}");
                MaterialState::Unavailable(why)
            }
        };
        return;
    }
    if !support.0.contains(CompressedImageFormats::BC) {
        *state = MaterialState::Unavailable("the GPU has no BC texture compression".into());
        warn!("material library off: the GPU has no BC texture compression");
        return;
    }
    let Some(dir) = library_dir() else {
        *state = MaterialState::Unavailable(
            "no material library (scripts/fetch-materials.sh, or OCW_MATERIALS=off)".into(),
        );
        info!("no material library found: flat land-use colours (run scripts/fetch-materials.sh)");
        return;
    };
    let t = std::time::Instant::now();
    // (The plants' pictures: `crate::bark`, where they are drawn.)
    use ocw_assets::materials::Group;
    let own = |m: &Material| !matches!(m.group, Group::Plant | Group::Crown);
    match ocw_assets::materials::load_library_of(&dir, own) {
        Ok(lib) => match library_resource(&lib, &mut images) {
            Ok(res) => {
                info!(
                    "material library {}: {} materials in {:.0} ms",
                    dir.display(),
                    lib.materials.len(),
                    t.elapsed().as_secs_f64() * 1000.0
                );
                *state = MaterialState::Loaded(dir.display().to_string());
                commands.insert_resource(res);
            }
            Err(e) => {
                warn!("material library {}: {e}", dir.display());
                *state = MaterialState::Unavailable(e);
            }
        },
        Err(errors) => {
            let e = errors.join("; ");
            warn!("material library {}: {e}", dir.display());
            *state = MaterialState::Unavailable(e);
        }
    }
}

fn layers<'a>(lib: &'a Library, ids: &[&str]) -> Result<Vec<&'a Loaded>, String> {
    ids.iter()
        .map(|id| {
            lib.get(id)
                .ok_or_else(|| format!("material `{id}` missing"))
        })
        .collect()
}

/// The GPU format of a library texture format.
pub fn gpu_format(f: TexFormat) -> TextureFormat {
    let astc = |channel| TextureFormat::Astc {
        block: AstcBlock::B6x6,
        channel,
    };
    match f {
        TexFormat::Bc3Srgb => TextureFormat::Bc3RgbaUnormSrgb,
        TexFormat::Bc7Srgb => TextureFormat::Bc7RgbaUnormSrgb,
        TexFormat::Bc5 => TextureFormat::Bc5RgUnorm,
        TexFormat::Astc6x6Srgb => astc(AstcChannel::UnormSrgb),
        TexFormat::Astc6x6 => astc(AstcChannel::Unorm),
        TexFormat::Etc2Srgb => TextureFormat::Etc2Rgba8UnormSrgb,
        TexFormat::EacRg => TextureFormat::EacRg11Unorm,
        TexFormat::Rgba8Srgb => TextureFormat::Rgba8UnormSrgb,
        TexFormat::Rgba8 => TextureFormat::Rgba8Unorm,
    }
}

/// One texture array of `textures` (all the same size, format and level
/// count): layer-major data, repeating, trilinear, anisotropic.
pub fn array_image(
    textures: &[&ocw_assets::ktx2::Texture],
    label: &'static str,
) -> Result<Image, String> {
    let first = textures.first().ok_or("no layers")?;
    for t in textures {
        if (t.format, t.width, t.height, t.levels.len())
            != (first.format, first.width, first.height, first.levels.len())
        {
            return Err(format!("{label}: layers differ in size or format"));
        }
    }
    // One buffer of the exact size (a collected iterator grows by doubling:
    // up to twice the array's bytes at once).
    let total: usize = textures
        .iter()
        .map(|t| t.levels.iter().map(Vec::len).sum::<usize>())
        .sum();
    let mut data: Vec<u8> = Vec::with_capacity(total);
    for t in textures {
        for level in &t.levels {
            data.extend_from_slice(level);
        }
    }
    let layers = textures.len() as u32;
    Ok(maps_image(
        first,
        layers,
        data,
        TextureDataOrder::LayerMajor,
        ANISOTROPY,
        label,
    ))
}

/// Anisotropic filtering of the library's textures; phones take less
/// ([`crate::material_stream`]).
pub const ANISOTROPY: u16 = 8;

/// A pack as it is loaded (its levels hold all layers) as an image.
pub fn pack_image(t: ocw_assets::ktx2::Texture, anisotropy: u16) -> Image {
    let mut data = Vec::with_capacity(t.bytes());
    for level in &t.levels {
        data.extend_from_slice(level);
    }
    maps_image(
        &t,
        t.layers,
        data,
        TextureDataOrder::MipMajor,
        anisotropy,
        "material pack",
    )
}

/// A texture array of `like`'s size and format: repeating, trilinear,
/// anisotropic.
fn maps_image(
    like: &ocw_assets::ktx2::Texture,
    layers: u32,
    data: Vec<u8>,
    data_order: TextureDataOrder,
    anisotropy: u16,
    label: &'static str,
) -> Image {
    Image {
        data: Some(data),
        data_order,
        texture_descriptor: TextureDescriptor {
            label: Some(label),
            size: Extent3d {
                width: like.width,
                height: like.height,
                depth_or_array_layers: layers,
            },
            mip_level_count: like.levels.len() as u32,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: gpu_format(like.format),
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        },
        sampler: ImageSampler::Descriptor(ImageSamplerDescriptor {
            address_mode_u: ImageAddressMode::Repeat,
            address_mode_v: ImageAddressMode::Repeat,
            mag_filter: ImageFilterMode::Linear,
            min_filter: ImageFilterMode::Linear,
            mipmap_filter: ImageFilterMode::Linear,
            anisotropy_clamp: anisotropy,
            ..default()
        }),
        texture_view_descriptor: Some(TextureViewDescriptor {
            label: Some(label),
            dimension: Some(TextureViewDimension::D2Array),
            ..default()
        }),
        asset_usage: RenderAssetUsages::RENDER_WORLD,
        ..default()
    }
}

/// The look of a ground set of the materials `ids`: each shines, and darkens
/// in the rain, as itself.
pub(crate) fn ground_look(ids: &[String]) -> TerrainLook {
    TerrainLook {
        sheen: crate::sheen::ground(ids),
        wet_colour: crate::sheen::ground_wet_colour(ids),
        ..default()
    }
}

/// The resource for a loaded library.
pub fn library_resource(
    lib: &Library,
    images: &mut Assets<Image>,
) -> Result<MaterialLibrary, String> {
    let mut res = MaterialLibrary::look_only(&lib.manifest, |m| {
        lib.get(&m.id).map_or(UNKNOWN_MEAN, |l| l.mean)
    })?;
    let mut maps = |ids: &[&str], labels: [&'static str; 2]| -> Result<Maps, String> {
        let l = layers(lib, ids)?;
        let albedo: Vec<_> = l.iter().map(|m| &m.albedo).collect();
        let normal: Vec<_> = l.iter().map(|m| &m.normal).collect();
        Ok(Maps {
            albedo: images.add(array_image(&albedo, labels[0])?),
            normal: images.add(array_image(&normal, labels[1])?),
        })
    };
    let ground = ["ground albedo", "ground normal"];
    for set in &mut res.sets {
        let region = lib.manifest.regions.iter().find(|r| r.id == set.id);
        let ids: Vec<String> = GROUND_IDS
            .iter()
            .map(|s| region.map_or_else(|| (*s).to_owned(), |r| r.layer(s)))
            .collect();
        let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
        set.maps = Some(maps(&refs, ground)?);
    }
    res.road = Some(maps(&ROAD_IDS, ["road albedo", "road normal"])?);
    // An older library folder may lack these (a warning, no textures).
    let mut optional = |ids: &[&str], labels, what: &str| {
        maps(ids, labels)
            .map_err(|e| warn!("{what} without textures: {e} (run scripts/fetch-materials.sh)"))
            .ok()
    };
    if let Some(b) = &mut res.buildings {
        let sheets: &[&str] = if b.sheets { &SHEET_IDS } else { &[] };
        let ids: Vec<&str> = BUILDING_IDS.iter().chain(sheets).copied().collect();
        b.maps = optional(&ids, ["building albedo", "building normal"], "houses");
    }
    if let Some(g) = &mut res.gear {
        g.maps = optional(
            &GEAR_IDS,
            ["gear albedo", "gear normal"],
            "riders and bikes",
        );
    }
    res.buildings = res.buildings.filter(|b| b.maps.is_some());
    res.gear = res.gear.filter(|g| g.maps.is_some());
    res.dir = lib.dir.display().to_string();
    res.corridor = true;
    Ok(res)
}

/// Puts `maps` (or none) into a material's two slots and says whether that
/// changes anything.
fn slots_differ(maps: Option<&Maps>, albedo: &Option<Handle<Image>>, textured: bool) -> bool {
    match maps {
        Some(m) => !textured || albedo.as_ref() != Some(&m.albedo),
        None => textured,
    }
}

/// The library's textures came or went: the ground of the loaded tiles and
/// the roads take them in place (houses: `building_material`, riders and
/// bikes: `gear`; tiles made later: `package`).
pub(crate) fn sync_maps(
    library: Res<MaterialLibrary>,
    world: Option<Res<crate::package::PackageWorld>>,
    tiles: Option<Res<crate::package::TileStreamer>>,
    terrain: Option<ResMut<Assets<TerrainMaterial>>>,
    roads: Option<ResMut<Assets<RoadMaterial>>>,
) {
    if let (Some(world), Some(tiles), Some(mut terrain)) = (world, tiles, terrain) {
        for ((member, _), handle) in &tiles.terrain {
            let tz = world
                .set
                .members()
                .get(*member)
                .and_then(|m| m.package())
                .and_then(|p| p.time_zone.as_deref());
            let maps = library.set_for(tz).maps.as_ref();
            // A tile without splat weights cannot be textured.
            let changes = terrain.get(handle).is_some_and(|m| {
                let e = &m.extension;
                (maps.is_none() || e.splat_a.is_some())
                    && slots_differ(maps, &e.albedo, e.look.textured())
            });
            if changes && let Some(mut m) = terrain.get_mut(handle) {
                let e = &mut m.extension;
                e.look.mode.x = if maps.is_some() { 1.0 } else { 0.0 };
                e.albedo = maps.map(|m| m.albedo.clone());
                e.normal = maps.map(|m| m.normal.clone());
                if library.flat {
                    // Given up: the weights are of no more use.
                    (e.splat_a, e.splat_b) = (None, None);
                }
            }
        }
    }
    if let Some(mut roads) = roads {
        let maps = library.road.as_ref();
        let ids: Vec<_> = roads
            .iter()
            .filter(|(_, m)| slots_differ(maps, &m.extension.albedo, m.extension.look.mode.x > 0.5))
            .map(|(id, _)| id)
            .collect();
        for id in ids {
            if let Some(mut m) = roads.get_mut(id) {
                m.extension.set_library(&library);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_assets::ktx2::{Texture, full_chain};

    fn tex(format: TexFormat, size: u32, fill: u8) -> Texture {
        let n = full_chain(size, size) as usize;
        Texture {
            format,
            width: size,
            height: size,
            layers: 1,
            levels: (0..n)
                .map(|i| vec![fill; format.level_bytes((size >> i).max(1), (size >> i).max(1))])
                .collect(),
            metadata: vec![],
        }
    }

    /// The texture layers in the order of the library's list, each with its
    /// material of the shipped manifest (realism stage TX1).
    #[test]
    fn every_layer_has_its_material() {
        for (i, l) in crate::house_style::Layer::TEXTURED.into_iter().enumerate() {
            assert_eq!(l as usize, i);
            assert_eq!(l.material_id(), Some(BUILDING_IDS[i]), "{l:?}");
        }
    }

    #[test]
    fn layers_become_one_array_in_layer_major_order() {
        let (a, b) = (tex(TexFormat::Bc3Srgb, 8, 1), tex(TexFormat::Bc3Srgb, 8, 2));
        let img = array_image(&[&a, &b], "t").unwrap();
        let d = img.texture_descriptor;
        assert_eq!(d.size.depth_or_array_layers, 2);
        assert_eq!(d.mip_level_count, 4);
        assert_eq!(d.format, TextureFormat::Bc3RgbaUnormSrgb);
        let data = img.data.unwrap();
        let per_layer: usize = a.levels.iter().map(Vec::len).sum();
        assert_eq!(data.len(), 2 * per_layer);
        assert!(data[..per_layer].iter().all(|x| *x == 1));
        assert!(data[per_layer..].iter().all(|x| *x == 2));
        assert_eq!(
            img.texture_view_descriptor.unwrap().dimension,
            Some(TextureViewDimension::D2Array)
        );
        // Mismatched layers are refused.
        let small = tex(TexFormat::Bc3Srgb, 4, 0);
        assert!(array_image(&[&a, &small], "t").is_err());
        assert_eq!(gpu_format(TexFormat::Bc5), TextureFormat::Bc5RgUnorm);
    }

    /// Every format of the texture sets is the same block on the GPU.
    #[test]
    fn gpu_formats_have_the_files_blocks() {
        for f in TexFormat::ALL {
            let g = gpu_format(f);
            assert_eq!(g.block_dimensions(), (f.block_px(), f.block_px()), "{f:?}");
            assert_eq!(
                g.block_copy_size(None),
                Some(f.block_bytes() as u32),
                "{f:?}"
            );
            let srgb = matches!(
                f,
                TexFormat::Bc3Srgb
                    | TexFormat::Bc7Srgb
                    | TexFormat::Astc6x6Srgb
                    | TexFormat::Etc2Srgb
                    | TexFormat::Rgba8Srgb
            );
            assert_eq!(g.is_srgb(), srgb, "{f:?}");
        }
    }

    /// A pack's levels hold all layers: the image is mip-major.
    #[test]
    fn a_pack_becomes_one_mip_major_array() {
        let (a, b) = (
            tex(TexFormat::Astc6x6, 12, 1),
            tex(TexFormat::Astc6x6, 12, 2),
        );
        let t = Texture::stack(&[&a, &b], vec![]).unwrap();
        let img = pack_image(t, 2);
        assert_eq!(img.data_order, TextureDataOrder::MipMajor);
        assert_eq!(img.texture_descriptor.size.depth_or_array_layers, 2);
        let level0 = a.levels[0].len();
        let data = img.data.unwrap();
        assert!(data[..level0].iter().all(|x| *x == 1));
        assert!(data[level0..2 * level0].iter().all(|x| *x == 2));
    }

    /// The look without the textures: the same sizes, means and mixes, not
    /// textured until the maps come.
    #[test]
    fn the_look_comes_without_the_textures() {
        let manifest = MaterialManifest::parse(ocw_assets::materials::SHIPPED).unwrap();
        for m in &manifest.materials {
            assert!(m.mean.is_some(), "{}: no `mean` in the manifest", m.id);
        }
        let mut lib = MaterialLibrary::look_only(&manifest, |m| m.mean.unwrap()).unwrap();
        assert_eq!(lib.sets.len(), 1 + manifest.regions.len());
        let set = lib.set_for(Some("Atlantic/Canary"));
        assert_eq!(set.id, "volcanic");
        assert!(set.look.textured() && !set.look_now().textured());
        let maps = Maps {
            albedo: Handle::default(),
            normal: Handle::default(),
        };
        for p in ocw_assets::web_set::packs(&manifest) {
            *lib.maps_mut(&p.id).expect("a slot per pack") = Some(maps.clone());
        }
        assert!(lib.maps_mut("ground-nowhere").is_none());
        assert!(lib.set_for(None).look_now().textured());
        assert!(lib.road.is_some() && lib.gear.as_ref().unwrap().maps.is_some());
        lib.put("crowns", Handle::default(), None);
        assert!(lib.crowns.is_some());
        lib.drop_maps();
        assert!(lib.crowns.is_none());
        assert!(lib.road.is_none() && lib.buildings.as_ref().unwrap().maps.is_none());
        assert!(!lib.set_for(None).look_now().textured());
    }

    fn shipped() -> (MaterialManifest, MaterialLibrary) {
        let manifest = MaterialManifest::parse(ocw_assets::materials::SHIPPED).unwrap();
        let lib = MaterialLibrary::look_only(&manifest, |m| m.mean.unwrap()).unwrap();
        (manifest, lib)
    }

    /// Within 3 % of each other, channel by channel.
    fn same(a: [f32; 3], b: [f32; 3]) -> bool {
        (0..3).all(|k| (a[k] / b[k] - 1.0).abs() < 0.03)
    }

    fn luma(c: [f32; 3]) -> f32 {
        0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
    }

    /// Realism stage TX1c: a surface's colour is the same with its picture
    /// (the picture's mean times what the shader multiplies it by), without
    /// it and far away: roads and houses.
    #[test]
    fn a_picture_brings_detail_and_no_other_colour() {
        let (manifest, lib) = shipped();
        let picture = |id: &str| manifest.get(id).unwrap().mean.unwrap();
        let road = crate::road_material::RoadExtension::new(
            Some(&lib),
            &ocw_world::road_dress::MarkingStyle::default(),
        );
        let mixed = |p: [f32; 3], t: Vec4| [p[0] * t.x, p[1] * t.y, p[2] * t.z];
        for (i, id) in ROAD_IDS.iter().enumerate() {
            let near = mixed(picture(id), road.look.tints[i]);
            assert!(same(near, lib.road_means[i]), "{id}: {near:?}");
        }
        // Houses: the shader divides by the picture's mean and multiplies by
        // the house's colour, so the divisor has to stay the picture's.
        let b = lib.buildings.as_ref().unwrap();
        for (i, id) in BUILDING_IDS.iter().enumerate() {
            assert_eq!(b.means[i], picture(id), "{id}");
            let own = manifest.get(id).unwrap().base_colour(picture(id));
            assert_eq!(b.colours[i], own, "{id}");
        }
        let set = &lib.sets[0];
        let look = crate::package::TileLook::of_library(&lib, set);
        assert_eq!(look.house.means, Some(b.colours));
        assert_eq!(look.road_colours, Some(lib.road_means.to_vec()));
    }

    /// The same for the ground: every land class of every region, plain and
    /// with a measured palette. Near: the class's mix of tinted pictures
    /// under the canopy's shade; far: the class's colour in the colour map.
    #[test]
    fn every_land_class_has_one_colour_near_and_far() {
        use crate::package::TileLook;
        use ocw_world::landuse::LandClass;
        use ocw_world::look::{Palette, PaletteEntry, PaletteKey, RegionLook};
        let (manifest, lib) = shipped();
        let entry = |class, rgb| PaletteEntry {
            key: PaletteKey::Land(class),
            rgb,
            samples: 1000,
            source: 0,
        };
        let measured = RegionLook {
            palette: Some(Palette {
                sources: vec![],
                entries: vec![
                    entry(LandClass::Meadow, [104, 118, 66]),
                    entry(LandClass::Forest, [52, 66, 40]),
                    entry(LandClass::Wetland, [92, 100, 62]),
                    entry(LandClass::Rock, [120, 115, 100]),
                ],
            }),
            ..Default::default()
        };
        for set in &lib.sets {
            let region = manifest.regions.iter().find(|r| r.id == set.id);
            let pictures: [[f32; 3]; GROUND_LAYERS] = std::array::from_fn(|i| {
                let id = region.map_or(GROUND_IDS[i].to_owned(), |r| r.layer(GROUND_IDS[i]));
                manifest.get(&id).unwrap().mean.unwrap()
            });
            let plain = TileLook::of_library(&lib, set);
            let tinted = plain.clone().with_region(&measured, Some(set), None);
            assert!(tinted.near_tint.is_some());
            for look in [plain, tinted] {
                let near = set.look_tinted(look.near_tint);
                let far = look.palette.as_ref().unwrap();
                for class in LandClass::ALL {
                    let w = set.mix[class as usize];
                    let shade = crate::ground::canopy_shade(w[crate::ground::FOREST_FLOOR]);
                    let near: [f32; 3] = std::array::from_fn(|k| {
                        let one = |i: usize| w[i] * pictures[i][k] * near.material_tint[i][k];
                        (0..GROUND_LAYERS).map(one).sum::<f32>() * shade
                    });
                    let far = crate::house_style::linear(far[class as usize]);
                    assert!(same(near, far), "{} {class:?}: {near:?} {far:?}", set.id);
                }
            }
        }
    }

    /// The colours that were wrong with the textures (realism stage TX1c):
    /// asphalt (bleached to a pale grey) is as bright as in the flat look,
    /// a road in use (between fresh, 4 - 5 %, and old, 10 - 15 %) and a
    /// neutral grey, concrete (yellow) a neutral grey as bright as its
    /// picture; a forest's ground is dark and green-brown (it was beige).
    #[test]
    fn asphalt_concrete_and_the_forest_floor_have_true_colours() {
        use ocw_world::RoadSurface;
        use ocw_world::landuse::LandClass;
        let (_, lib) = shipped();
        let asphalt = lib.road_means[RoadSurface::Asphalt.code() as usize];
        let [r, g, b, _] = ocw_world::looks::surfaces::road_colour(
            ocw_world::graph::RoadClass::Secondary,
            RoadSurface::Asphalt,
        );
        assert!((luma(asphalt) / luma([r, g, b]) - 1.0).abs() < 0.03);
        // No violet: never less green than red or blue.
        assert!(asphalt[1] >= asphalt[0] && asphalt[1] >= asphalt[2]);
        assert!(asphalt[2] > 0.95 * asphalt[1] && asphalt[0] > 0.95 * asphalt[1]);
        assert!((0.07..0.12).contains(&luma(asphalt)), "{asphalt:?}");
        // White lines stand out from it as they do in the flat look.
        let white = luma(ocw_world::road_dress::MarkingStyle::default().line_colour);
        assert!(white / luma(asphalt) > 0.99 * white / luma([r, g, b]));
        // New asphalt is darker than the worn one.
        let worn = lib.road_means[RoadSurface::WornAsphalt.code() as usize];
        assert!(luma(asphalt) < 0.9 * luma(worn));
        let flat = ocw_world::looks::surfaces::road_colour(
            ocw_world::graph::RoadClass::Secondary,
            RoadSurface::WornAsphalt,
        );
        assert!(same(worn, [flat[0], flat[1], flat[2]]), "{flat:?}");

        let layer = crate::house_style::Layer::Concrete;
        let concrete = lib.buildings.as_ref().unwrap().colours[layer as usize];
        let picture = lib.buildings.as_ref().unwrap().means[layer as usize];
        assert!((luma(concrete) / luma(picture) - 1.0).abs() < 0.03);
        // Neutral, a little warm.
        assert!(concrete[2] < concrete[1] && concrete[2] > 0.9 * concrete[0]);

        let look = crate::package::TileLook::of_library(&lib, &lib.sets[0]);
        let floor = look.palette.unwrap()[LandClass::Forest as usize];
        assert!(!crate::region_look::is_sand(floor), "{floor:?}");
        assert!(
            floor[1] >= floor[0] && floor[0] > 1.2 * floor[2],
            "{floor:?}"
        );
        assert!(luma(crate::house_style::linear(floor)) < 0.09);
    }

    /// Decided 2026-12-23: the worn, cracked asphalt stays as it is – its
    /// picture's own colour, multiplied by exactly 1.
    #[test]
    fn the_worn_asphalt_is_drawn_as_its_picture() {
        let (_, lib) = shipped();
        let i = ocw_world::RoadSurface::WornAsphalt.code() as usize;
        assert_eq!(ROAD_IDS[i], "asphalt_worn");
        assert_eq!(lib.road_means[i], [0.0929, 0.0915, 0.0815]);
        let road = crate::road_material::RoadExtension::new(
            Some(&lib),
            &ocw_world::road_dress::MarkingStyle::default(),
        );
        assert_eq!(road.look.tints[i], Vec4::ONE);
        assert_eq!(road.look.sizes[0][i], 3.0);
    }

    /// The road layers are the road surfaces' materials, in code order.
    #[test]
    fn road_layers_match_the_road_surfaces() {
        for s in ocw_world::RoadSurface::ALL {
            assert_eq!(ROAD_IDS[s.code() as usize], s.material_id());
        }
    }

    /// Without a GPU (headless tests) the library stays off and the world
    /// flat-coloured; `OCW_MATERIALS=off` is honoured.
    #[test]
    fn without_a_gpu_the_library_is_off() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Image>()
            .add_plugins(crate::console::ConsoleCorePlugin)
            .add_plugins(MaterialsPlugin);
        app.update();
        assert!(matches!(
            app.world().resource::<MaterialState>(),
            MaterialState::Unavailable(_)
        ));
        assert!(app.world().get_resource::<MaterialLibrary>().is_none());
    }
}
