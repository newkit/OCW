//! The light grid's texture on the graphics card: made once at the start
//! where the card can draw with it ([`super::supported`]), bound by every
//! view ([`AppViewTexture`], our addition to Bevy's view bindings) and never
//! replaced: no material has a binding for it. The patches are written in
//! the frame the globals are: a frame sees the texels and their place from
//! the same step.

use bevy::pbr::{AppViewTexture, MeshPipelineSystems};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AddressMode, Extent3d, FilterMode, Origin3d, SamplerDescriptor, TexelCopyBufferLayout,
    TexelCopyTextureInfo, Texture, TextureAspect, TextureDescriptor, TextureDimension,
    TextureFormat, TextureUsages, TextureViewDescriptor,
};
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::render::{ExtractSchedule, MainWorld, RenderApp, RenderStartup};
use ocw_world::light::texels::Patch;

use super::engine::Size;

/// The boxes the card is missing (main world), in order.
#[derive(Resource, Debug, Default)]
pub struct Uploads(pub Vec<Patch>);

impl Uploads {
    pub fn bytes(&self) -> usize {
        self.0.iter().map(|p| p.texels.len() * 4).sum()
    }
}

/// The texture (render world), where the card can.
#[derive(Resource)]
struct GridTexture(Texture);

fn make(mut commands: Commands, device: Res<RenderDevice>) {
    if !super::supported(&device) {
        return;
    }
    let [width, height, depth] = super::layout(&Size::HERE).size();
    let texture = device.create_texture(&TextureDescriptor {
        label: Some("light grid"),
        size: Extent3d {
            width,
            height,
            depth_or_array_layers: depth,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D3,
        format: TextureFormat::Rgb9e5Ufloat,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    });
    commands.insert_resource(AppViewTexture {
        view: texture.create_view(&TextureViewDescriptor::default()),
        sampler: device.create_sampler(&SamplerDescriptor {
            label: Some("light grid"),
            // Along the height the bands stand; x and z go round.
            address_mode_u: AddressMode::Repeat,
            address_mode_v: AddressMode::ClampToEdge,
            address_mode_w: AddressMode::Repeat,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..default()
        }),
    });
    commands.insert_resource(GridTexture(texture));
}

/// The queue copies before returning, so it can read the patch in place.
/// Only a big-endian machine needs to change the words first.
fn texture_bytes(texels: &mut [u32]) -> &[u8] {
    #[cfg(target_endian = "big")]
    for t in texels.iter_mut() {
        *t = t.to_le();
    }
    bytemuck::cast_slice(texels)
}

/// Writes the boxes that changed.
fn write(mut main: ResMut<MainWorld>, grid: Option<Res<GridTexture>>, queue: Res<RenderQueue>) {
    let Some(mut uploads) = main.get_resource_mut::<Uploads>() else {
        return;
    };
    if uploads.0.is_empty() {
        return;
    }
    let patches = std::mem::take(&mut uploads.0);
    let Some(grid) = grid else { return };
    for mut p in patches {
        let data = texture_bytes(&mut p.texels);
        let [width, height, depth] = p.size;
        queue.write_texture(
            TexelCopyTextureInfo {
                texture: &grid.0,
                mip_level: 0,
                origin: Origin3d {
                    x: p.at[0],
                    y: p.at[1],
                    z: p.at[2],
                },
                aspect: TextureAspect::All,
            },
            data,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * width),
                rows_per_image: Some(height),
            },
            Extent3d {
                width,
                height,
                depth_or_array_layers: depth,
            },
        );
        bevy::render::mesh::upload_count::note_image(data.len() as u64);
    }
}

#[test]
fn uploads_borrow_the_patch_in_little_endian_order() {
    let mut words = [0x0302_0100u32, 0xff00_8055];
    let at = words.as_ptr().cast::<u8>();
    let bytes = texture_bytes(&mut words);
    assert_eq!(bytes.as_ptr(), at);
    assert_eq!(bytes, [0, 1, 2, 3, 0x55, 0x80, 0, 255]);
}

pub(super) fn build(app: &mut App) {
    if let Some(render) = app.get_sub_app_mut(RenderApp) {
        render
            // Before the views' layouts are chosen.
            .add_systems(RenderStartup, make.before(MeshPipelineSystems))
            .add_systems(ExtractSchedule, write);
    } else {
        // Headless: nobody takes them.
        app.add_systems(First, |mut u: ResMut<Uploads>| u.0.clear());
    }
}
