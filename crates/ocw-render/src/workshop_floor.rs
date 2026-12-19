//! The workshop's oak floor on the GPU (spec 14 Phase 4, 4O *The oak
//! floor*): the planks of `ocw_assets::oak_floor` with the oak texture
//! shipped in the binary – colour, normal and roughness maps, 1024² with
//! their mipmaps, plain RGBA8 so every GPU takes them (the desktop, the
//! browser's WebGPU and WebGL 2, phones without BC compression).
//!
//! **A phone's memory** (4Q *The phone's memory*): on WebGL 2 and the Low
//! preset the colour map starts at 512² (the top level dropped) and the
//! floor goes without the normal and roughness maps (a flat satin
//! roughness): 1.3 MB of GPU memory instead of 16 MB. Without the textures (a Git LFS pointer in a
//! checkout without LFS) the planks keep a plain oak colour.

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::render::render_resource::{
    Extent3d, TextureDataOrder, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
};
use ocw_assets::oak_floor;
use ocw_assets::workshop::Layout;

/// The shipped maps (`artwork/textures/workshop/`, `oak_floor::FILES`).
pub const ALBEDO_JPG: &[u8] =
    include_bytes!("../../../artwork/textures/workshop/oak-floor-albedo.jpg");
pub const NORMAL_JPG: &[u8] =
    include_bytes!("../../../artwork/textures/workshop/oak-floor-normal.jpg");
pub const ROUGHNESS_JPG: &[u8] =
    include_bytes!("../../../artwork/textures/workshop/oak-floor-roughness.jpg");

/// The planks' colour without the textures (the colour map's mean).
pub const PLAIN_OAK: Color = Color::srgb(0.635, 0.463, 0.329);

/// The floor's maps, ready for `Assets<Image>`.
pub struct Maps {
    pub albedo: Image,
    pub normal: Option<Image>,
    /// Roughness in G (metallic 0 in B), as Bevy's metallic-roughness map.
    pub roughness: Option<Image>,
}

/// What a map is, for its mipmaps and format.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Albedo,
    Normal,
    Roughness,
}

/// The floor's maps: the full 1024² set, or (`small`: WebGL 2, Low) only
/// the colour map, from 512².
pub fn maps(small: bool, anisotropy: bool) -> Result<Maps, String> {
    let skip = usize::from(small);
    let albedo = map(ALBEDO_JPG, Kind::Albedo, skip, anisotropy)?;
    let (normal, roughness) = if small {
        (None, None)
    } else {
        (
            map(NORMAL_JPG, Kind::Normal, skip, anisotropy).ok(),
            map(ROUGHNESS_JPG, Kind::Roughness, skip, anisotropy).ok(),
        )
    };
    Ok(Maps {
        albedo,
        normal,
        roughness,
    })
}

/// One map: decoded, RGBA8, its mip chain, the first `skip` levels left
/// out.
fn map(jpg: &[u8], kind: Kind, skip: usize, anisotropy: bool) -> Result<Image, String> {
    let img = image::load_from_memory_with_format(jpg, image::ImageFormat::Jpeg)
        .map_err(|e| format!("oak floor {kind:?}: {e}"))?;
    let size = img.width();
    if img.height() != size || !size.is_power_of_two() {
        return Err(format!("oak floor {kind:?}: {size} × {} px", img.height()));
    }
    let rgba: Vec<u8> = match kind {
        // Bevy's metallic-roughness map: roughness in G, metallic in B.
        Kind::Roughness => img
            .to_luma8()
            .into_raw()
            .into_iter()
            .flat_map(|r| [0, r, 0, 255])
            .collect(),
        _ => img.to_rgba8().into_raw(),
    };
    drop(img);
    let levels = mip_chain(rgba, size, kind == Kind::Normal);
    let skip = skip.min(levels.len() - 1);
    let top = size >> skip;
    let levels: Vec<Vec<u8>> = levels.into_iter().skip(skip).collect();
    let format = match kind {
        Kind::Albedo => TextureFormat::Rgba8UnormSrgb,
        _ => TextureFormat::Rgba8Unorm,
    };
    Ok(image_of(levels, top, format, anisotropy))
}

/// The mip chain of a square RGBA8 image down to 1 × 1 (a 2 × 2 box;
/// normals renormalised).
pub fn mip_chain(rgba: Vec<u8>, size: u32, normal: bool) -> Vec<Vec<u8>> {
    let mut levels = vec![rgba];
    let mut s = size as usize;
    while s > 1 {
        let prev = levels.last().expect("a level");
        let h = s / 2;
        let mut next = vec![0u8; h * h * 4];
        for y in 0..h {
            for x in 0..h {
                let mut acc = [0u32; 4];
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let i = ((2 * y + dy) * s + 2 * x + dx) * 4;
                    for c in 0..4 {
                        acc[c] += u32::from(prev[i + c]);
                    }
                }
                let o = (y * h + x) * 4;
                if normal {
                    let v = Vec3::new(
                        acc[0] as f32 / 510.0 - 1.0,
                        acc[1] as f32 / 510.0 - 1.0,
                        acc[2] as f32 / 510.0 - 1.0,
                    )
                    .normalize_or(Vec3::Z);
                    next[o] = ((v.x * 0.5 + 0.5) * 255.0).round() as u8;
                    next[o + 1] = ((v.y * 0.5 + 0.5) * 255.0).round() as u8;
                    next[o + 2] = ((v.z * 0.5 + 0.5) * 255.0).round() as u8;
                    next[o + 3] = 255;
                } else {
                    for c in 0..4 {
                        next[o + c] = ((acc[c] + 2) / 4) as u8;
                    }
                }
            }
        }
        levels.push(next);
        s = h;
    }
    levels
}

fn image_of(levels: Vec<Vec<u8>>, size: u32, format: TextureFormat, anisotropy: bool) -> Image {
    let count = levels.len() as u32;
    let data: Vec<u8> = levels.concat();
    let linear = ImageFilterMode::Linear;
    Image {
        data: Some(data),
        data_order: TextureDataOrder::LayerMajor,
        texture_descriptor: TextureDescriptor {
            label: Some("workshop oak floor"),
            size: Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: count,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        },
        sampler: ImageSampler::Descriptor(ImageSamplerDescriptor {
            address_mode_u: ImageAddressMode::Repeat,
            address_mode_v: ImageAddressMode::Repeat,
            mag_filter: linear,
            min_filter: linear,
            mipmap_filter: linear,
            anisotropy_clamp: if anisotropy { 8 } else { 1 },
            ..default()
        }),
        asset_usage: RenderAssetUsages::RENDER_WORLD,
        ..default()
    }
}

/// The planks' material: the maps (each `None` left out), white tinted
/// per plank by the vertex colours; satin.
pub fn material(
    albedo: Option<Handle<Image>>,
    normal: Option<Handle<Image>>,
    roughness: Option<Handle<Image>>,
) -> StandardMaterial {
    let textured = albedo.is_some();
    StandardMaterial {
        base_color: if textured { Color::WHITE } else { PLAIN_OAK },
        base_color_texture: albedo,
        perceptual_roughness: if roughness.is_some() {
            oak_floor::ROUGHNESS
        } else {
            oak_floor::ROUGHNESS_FLAT
        },
        metallic: 0.0,
        metallic_roughness_texture: roughness,
        normal_map_texture: normal,
        ..default()
    }
}

/// The planks of the room `layout` as a mesh (normals up, tangents for the
/// normal map).
pub fn mesh(layout: &Layout) -> Mesh {
    let f = oak_floor::for_layout(layout);
    let n = f.positions.len();
    let mut m = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    m.insert_attribute(Mesh::ATTRIBUTE_POSITION, f.positions);
    m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0f32, 1.0, 0.0]; n]);
    m.insert_attribute(Mesh::ATTRIBUTE_UV_0, f.uvs);
    m.insert_attribute(Mesh::ATTRIBUTE_COLOR, f.colors);
    m.insert_indices(Indices::U32(f.indices));
    if let Err(e) = m.generate_tangents() {
        warn!("workshop floor: no tangents ({e}); the normal map is off");
    }
    m
}

/// Whether a primitive of the room is drawn by the oak floor instead:
/// the concrete slab and its joints in the `floor` group.
pub fn replaced(node: &str, material: &str) -> bool {
    node == "floor" && oak_floor::REPLACES.contains(&material)
}

/// Spawns the floor of `layout` under `parent` and returns its material
/// (the maps added to `images`).
#[allow(clippy::too_many_arguments)] // the scene's assets, one parameter each
pub fn spawn(
    commands: &mut Commands,
    parent: Entity,
    layout: &Layout,
    small: bool,
    on_gl: bool,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
    layer: impl Bundle + Clone,
) -> Handle<StandardMaterial> {
    let mat = match maps(small, !on_gl) {
        Ok(m) => material(
            Some(images.add(m.albedo)),
            m.normal.map(|i| images.add(i)),
            m.roughness.map(|i| images.add(i)),
        ),
        Err(e) => {
            warn!("{e}: the workshop floor is plain oak (git lfs pull?)");
            material(None, None, None)
        }
    };
    let mat = materials.add(mat);
    commands.spawn((
        Mesh3d(meshes.add(mesh(layout))),
        MeshMaterial3d(mat.clone()),
        Transform::default(),
        Visibility::default(),
        ChildOf(parent),
        layer,
    ));
    mat
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shipped maps decode to 1024² with their full mip chains; a
    /// phone's colour map starts at 512², without the other two.
    #[test]
    fn the_shipped_maps_decode_with_mipmaps() {
        let full = maps(false, true).expect("the oak maps (git lfs pull)");
        for (img, format) in [
            (&full.albedo, TextureFormat::Rgba8UnormSrgb),
            (
                full.normal.as_ref().expect("normal"),
                TextureFormat::Rgba8Unorm,
            ),
            (
                full.roughness.as_ref().expect("roughness"),
                TextureFormat::Rgba8Unorm,
            ),
        ] {
            let d = &img.texture_descriptor;
            assert_eq!(d.format, format);
            assert_eq!(
                (d.size.width, d.size.height),
                (oak_floor::TEXTURE_PX, oak_floor::TEXTURE_PX)
            );
            assert_eq!(d.mip_level_count, 11);
            let bytes: usize = (0..11).map(|l| (1024usize >> l).pow(2) * 4).sum();
            assert_eq!(img.data.as_ref().unwrap().len(), bytes);
        }
        let small = maps(true, false).unwrap();
        assert_eq!(small.albedo.texture_descriptor.size.width, 512);
        assert_eq!(small.albedo.texture_descriptor.mip_level_count, 10);
        assert!(small.normal.is_none());
        assert!(small.roughness.is_none());
        // A phone's floor: under 1.5 MB of GPU memory.
        let gpu: usize = [Some(&small.albedo), small.normal.as_ref()]
            .into_iter()
            .flatten()
            .map(|i| i.data.as_ref().unwrap().len())
            .sum();
        assert!(gpu < 3 << 19, "{gpu} bytes");
        // Warm oak: red over green over blue, a satin roughness map.
        let px = &full.albedo.data.as_ref().unwrap();
        let n = 1024 * 1024;
        let mean = |c: usize| {
            px[..n * 4]
                .iter()
                .skip(c)
                .step_by(4)
                .map(|&v| v as f64)
                .sum::<f64>()
                / n as f64
        };
        assert!(mean(0) > mean(1) && mean(1) > mean(2), "warm oak");
        let r = full.roughness.as_ref().unwrap().data.as_ref().unwrap();
        let rough = r[..n * 4]
            .iter()
            .skip(1)
            .step_by(4)
            .map(|&v| v as f64)
            .sum::<f64>()
            / n as f64
            / 255.0;
        assert!((0.3..0.6).contains(&rough), "satin: {rough}");
    }

    /// The floor's material uses the oak maps (none: plain oak).
    #[test]
    fn the_floor_material_uses_the_oak_maps() {
        let mut images = Assets::<Image>::default();
        let m = maps(false, true).unwrap();
        let (a, n, r) = (
            images.add(m.albedo),
            images.add(m.normal.unwrap()),
            images.add(m.roughness.unwrap()),
        );
        let mat = material(Some(a.clone()), Some(n.clone()), Some(r.clone()));
        assert_eq!(mat.base_color_texture, Some(a));
        assert_eq!(mat.normal_map_texture, Some(n));
        assert_eq!(mat.metallic_roughness_texture, Some(r));
        assert_eq!(mat.base_color, Color::WHITE);
        assert_eq!(mat.metallic, 0.0);
        let plain = material(None, None, None);
        assert_eq!(plain.base_color, PLAIN_OAK);
        assert_eq!(plain.perceptual_roughness, oak_floor::ROUGHNESS_FLAT);
        assert!(replaced("floor", "floor_concrete"));
        assert!(replaced("floor", "concrete_dark"));
        assert!(!replaced("floor", "rubber"));
        assert!(!replaced("walls", "floor_concrete"));
    }

    /// The mesh has UVs, tint colours and tangents for the normal map.
    #[test]
    fn the_floor_mesh_is_ready_for_the_normal_map() {
        let m = mesh(&ocw_assets::workshop::layout(2));
        for a in [
            Mesh::ATTRIBUTE_POSITION,
            Mesh::ATTRIBUTE_NORMAL,
            Mesh::ATTRIBUTE_UV_0,
            Mesh::ATTRIBUTE_COLOR,
            Mesh::ATTRIBUTE_TANGENT,
        ] {
            assert!(m.attribute(a).is_some(), "{a:?}");
        }
    }

    /// Mipmaps: a 2 × 2 box; normals stay unit length.
    #[test]
    fn mip_chains_average_and_renormalise() {
        let rgba = vec![
            0, 0, 0, 255, 255, 255, 255, 255, //
            255, 255, 255, 255, 0, 0, 0, 255,
        ];
        let l = mip_chain(rgba, 2, false);
        assert_eq!(l.len(), 2);
        assert_eq!(l[1], vec![128, 128, 128, 255]);
        // Two normals tilted ±x average to straight up.
        let n = vec![
            218, 128, 218, 255, 38, 128, 218, 255, //
            218, 128, 218, 255, 38, 128, 218, 255,
        ];
        let l = mip_chain(n, 2, true);
        assert_eq!(&l[1][..3], &[128, 128, 255]);
    }
}
