//! The workshop's decoration in the renderer (spec 14 Phase 4, 4P): the
//! plan of `ocw_assets::workshop::decor` for the open room, drawn as a few
//! merged meshes (≤ 10 draw calls: posters, photos, painted things, metal,
//! the picture lights), the poster and photo atlases filled off the
//! frame's critical path (a thread on the desktop, a cell or two per frame
//! in the browser; until then the posters show a plain card colour), no
//! new shadow-casting light, nothing casting shadows, and no picking: a
//! click or tap goes to the bikes, the rider, the markers and the panels
//! as before.
//!
//! The app puts what the room is made of into [`super::workshop::
//! WorkshopView::decor`] ([`DecorView`]: the seed, the rider's name, what
//! was earned, the wall's photos with their thumbnails, the jerseys).

use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Mutex;

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::RenderLayers;
use bevy::light::NotShadowCaster;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use ocw_assets::model::Primitive;
use ocw_assets::workshop::decor::{
    self, CardLook, DecorInput, PhotoAtlas, PosterAtlas, Thumb, atlas_hash, atlas_size,
};

use crate::font::BrandFont;
use crate::workshop::{LAYER, WorkshopView};

/// What the room's decoration is made of (the app's).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DecorData {
    pub input: DecorInput,
    pub look: CardLook,
    /// The wall's photos' pixels (`input.photos`' order; `None`: not here
    /// yet).
    pub thumbs: Vec<Option<Thumb>>,
    /// Phone or *Low* graphics: the 1024 px atlases.
    pub small: bool,
}

/// A shared [`DecorData`]; equal only to itself (the view is compared
/// every frame: no compare of the pixels).
#[derive(Debug, Clone)]
pub struct DecorView(pub Arc<DecorData>);

impl PartialEq for DecorView {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// What the decoration drew (for the console and the tests).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct DecorStats {
    pub items: usize,
    pub posters: usize,
    pub photos: usize,
    pub triangles: usize,
    pub draws: usize,
    pub atlas: u32,
    /// The atlases are filled (`None`: still drawing).
    pub poster_hash: Option<u64>,
    pub photo_hash: Option<u64>,
    /// The headings' font the posters were drawn with.
    pub font: &'static str,
    /// Texture memory of the two atlases (MiB; RGBA8, no mips).
    pub texture_mib: f32,
}

#[derive(Resource, Default)]
struct Spawned {
    root: Option<Entity>,
    key: Option<(usize, usize)>,
    data: Option<Arc<DecorData>>,
    poster_mat: Option<Handle<StandardMaterial>>,
    photo_mat: Option<Handle<StandardMaterial>>,
    job: Option<Job>,
}

/// The two atlases' pixels (posters, photos).
#[cfg(not(target_arch = "wasm32"))]
type Atlases = (Vec<u8>, Vec<u8>);

/// The atlases being drawn.
enum Job {
    /// On a thread (native): the result when done.
    #[cfg(not(target_arch = "wasm32"))]
    Thread(Arc<Mutex<Option<Atlases>>>),
    /// A few cells per frame (the browser).
    #[allow(dead_code)]
    Frames(Box<(PosterAtlas, PhotoAtlas)>),
}

pub struct WorkshopDecorPlugin;

impl Plugin for WorkshopDecorPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Spawned>()
            .init_resource::<DecorStats>()
            .add_systems(Update, (spawn_decor, fill_atlases).chain());
    }
}

fn layer() -> RenderLayers {
    RenderLayers::layer(LAYER)
}

/// A decoration primitive as a mesh (positions, normals, texture
/// coordinates and vertex colours where it has them).
pub fn decor_mesh(p: &Primitive) -> Mesh {
    let mut m = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    m.insert_attribute(Mesh::ATTRIBUTE_POSITION, p.positions.clone());
    m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, p.normals.clone());
    if !p.uvs.is_empty() {
        m.insert_attribute(Mesh::ATTRIBUTE_UV_0, p.uvs.clone());
    }
    if !p.colors.is_empty() {
        m.insert_attribute(Mesh::ATTRIBUTE_COLOR, p.colors.clone());
    }
    m.insert_indices(Indices::U32(p.indices.clone()));
    m
}

fn atlas_image(size: u32, rgba: Vec<u8>) -> Image {
    atlas_image_wh(size, size, rgba)
}

pub(crate) fn atlas_image_wh(width: u32, height: u32, rgba: Vec<u8>) -> Image {
    let mut img = Image::new(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        rgba,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    img.sampler = bevy::image::ImageSampler::linear();
    img
}

#[allow(clippy::too_many_arguments)] // a Bevy system
fn spawn_decor(
    mut commands: Commands,
    view: Res<WorkshopView>,
    mut spawned: ResMut<Spawned>,
    mut stats: ResMut<DecorStats>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    brand: Option<Res<BrandFont>>,
) {
    let want = view
        .open
        .then_some(view.decor.as_ref())
        .flatten()
        .map(|d| (d.0.clone(), view.bikes.len()));
    let same = match (&want, &spawned.data) {
        (Some((d, n)), Some(have)) => Arc::ptr_eq(d, have) && spawned.key.map(|k| k.0) == Some(*n),
        (None, None) => true,
        _ => false,
    };
    if same {
        return;
    }
    if let Some(e) = spawned.root.take() {
        commands.entity(e).despawn();
    }
    spawned.data = None;
    spawned.key = None;
    spawned.job = None;
    let Some((data, bikes)) = want else {
        *stats = DecorStats::default();
        return;
    };
    let layout = ocw_assets::workshop::layout(bikes);
    let plan = decor::decor_plan(&layout, &data.input);
    let size = atlas_size(data.small);
    let model = decor::decor_model(&plan, size);
    let root = commands
        .spawn((Transform::default(), Visibility::default(), layer()))
        .id();
    let card = Color::srgb_u8(0xEA, 0xE3, 0xD6);
    let mut poster_mat = None;
    let mut photo_mat = None;
    for n in &model.nodes {
        for p in &n.primitives {
            let m = &model.materials[p.material];
            let mat = match m.name.as_str() {
                "decor_poster" | "decor_photo" => StandardMaterial {
                    base_color: card,
                    perceptual_roughness: m.roughness,
                    ..default()
                },
                "decor_logo" => {
                    // Drawn at once: a few vector paths on the wall's colour.
                    let pm = decor::logo_atlas(size);
                    let img = atlas_image_wh(pm.width(), pm.height(), pm.data().to_vec());
                    let logo_img = images.add(img);
                    StandardMaterial {
                        base_color: Color::WHITE,
                        base_color_texture: Some(logo_img),
                        perceptual_roughness: m.roughness,
                        ..default()
                    }
                }
                "decor_glow" => StandardMaterial {
                    base_color: Color::WHITE,
                    emissive: LinearRgba::rgb(m.emissive[0], m.emissive[1], m.emissive[2]),
                    ..default()
                },
                _ => StandardMaterial {
                    base_color: Color::WHITE,
                    metallic: m.metallic,
                    perceptual_roughness: m.roughness,
                    ..default()
                },
            };
            let h = materials.add(mat);
            match m.name.as_str() {
                "decor_poster" => poster_mat = Some(h.clone()),
                "decor_photo" => photo_mat = Some(h.clone()),
                _ => {}
            }
            commands.spawn((
                Mesh3d(meshes.add(decor_mesh(p))),
                MeshMaterial3d(h),
                Transform::default(),
                NotShadowCaster,
                ChildOf(root),
                layer(),
            ));
        }
    }
    let font: Vec<u8> = brand
        .as_ref()
        .map_or(crate::font::HEADING_FALLBACK, |b| b.heading_bytes())
        .to_vec();
    *stats = DecorStats {
        items: plan.items.len(),
        posters: plan.posters().len(),
        photos: plan.photos().len(),
        triangles: decor::triangles(&model),
        draws: decor::draws(&model),
        atlas: size,
        poster_hash: None,
        photo_hash: None,
        font: brand
            .as_ref()
            .map_or(crate::font::FALLBACK_FAMILY, |b| b.family()),
        texture_mib: 2.0 * (size as f32).powi(2) * 4.0 / (1024.0 * 1024.0),
    };
    let captions: Vec<String> = data
        .input
        .photos
        .iter()
        .map(|p| p.caption.clone())
        .collect();
    let posters = PosterAtlas::new(&plan, &data.input, data.look, size);
    let photos = PhotoAtlas::new(&plan, size);
    #[cfg(not(target_arch = "wasm32"))]
    let job = {
        let out = Arc::new(Mutex::new(None));
        let slot = out.clone();
        let thumbs = data.thumbs.clone();
        std::thread::Builder::new()
            .name("workshop-atlas".into())
            .spawn(move || {
                let (mut a, mut b) = (posters, photos);
                a.step(usize::MAX, &font);
                b.step(usize::MAX, &thumbs, &captions, &font);
                *slot.lock().expect("atlas") = Some((a.rgba().to_vec(), b.rgba().to_vec()));
            })
            .ok()
            .map(|_| Job::Thread(out))
    };
    #[cfg(target_arch = "wasm32")]
    let job = {
        let _ = (&font, &captions);
        Some(Job::Frames(Box::new((posters, photos))))
    };
    spawned.root = Some(root);
    spawned.key = Some((bikes, size as usize));
    spawned.data = Some(data);
    spawned.poster_mat = poster_mat;
    spawned.photo_mat = photo_mat;
    spawned.job = job;
}

fn fill_atlases(
    mut spawned: ResMut<Spawned>,
    mut stats: ResMut<DecorStats>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    brand: Option<Res<BrandFont>>,
) {
    let data = spawned.data.clone().unwrap_or_default();
    let Some(job) = spawned.job.as_mut() else {
        return;
    };
    let done: Option<(Vec<u8>, Vec<u8>)> = match job {
        #[cfg(not(target_arch = "wasm32"))]
        Job::Thread(slot) => slot.lock().ok().and_then(|mut s| s.take()),
        Job::Frames(b) => {
            let font = brand
                .as_ref()
                .map_or(crate::font::HEADING_FALLBACK, |b| b.heading_bytes());
            let (a, p) = &mut **b;
            // One poster or two photos a frame (the browser's frame budget).
            if !a.done() {
                a.step(1, font);
                None
            } else if !p.done() {
                let captions: Vec<String> = data
                    .input
                    .photos
                    .iter()
                    .map(|p| p.caption.clone())
                    .collect();
                p.step(2, &data.thumbs, &captions, font);
                None
            } else {
                Some((a.rgba().to_vec(), p.rgba().to_vec()))
            }
        }
    };
    let Some((posters, photos)) = done else {
        return;
    };
    spawned.job = None;
    let size = stats.atlas.max(1);
    stats.poster_hash = Some(atlas_hash(&posters));
    stats.photo_hash = Some(atlas_hash(&photos));
    for (rgba, mat) in [
        (posters, spawned.poster_mat.clone()),
        (photos, spawned.photo_mat.clone()),
    ] {
        let Some(mat) = mat else { continue };
        let img = images.add(atlas_image(size, rgba));
        if let Some(mut m) = materials.get_mut(&mat) {
            // A little under white: the room's bright lamps wash paper out.
            m.base_color = Color::srgb(0.84, 0.84, 0.84);
            m.base_color_texture = Some(img);
        }
    }
}

/// The decoration's entities exist (tests).
pub fn decor_spawned(world: &World) -> bool {
    world
        .get_resource::<Spawned>()
        .is_some_and(|s| s.root.is_some())
}
