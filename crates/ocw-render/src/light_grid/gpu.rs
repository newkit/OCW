//! The light grid's texture on the graphics card: made once at the start
//! where the card can draw with it ([`super::supported`]), bound by every
//! world material ([`crate::world_globals::WithGlobals`]) and never
//! replaced, so no bind group is ever made again. The patches are written in
//! the moment the world globals are: a frame sees the texels and their place
//! from the same step.

use bevy::prelude::*;
use bevy::render::render_resource::{
    AddressMode, BindGroupLayoutEntry, BindingType, Extent3d, FilterMode, Origin3d, Sampler,
    SamplerBindingType, SamplerDescriptor, ShaderStages, TexelCopyBufferLayout,
    TexelCopyTextureInfo, Texture, TextureAspect, TextureDescriptor, TextureDimension,
    TextureFormat, TextureSampleType, TextureUsages, TextureView, TextureViewDescriptor,
    TextureViewDimension,
};
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::render::{ExtractSchedule, MainWorld, RenderApp, RenderStartup};
use ocw_world::light::texels::Patch;

use super::engine::Size;

/// The texture's and the sampler's bindings (`light_grid.wesl`).
pub const TEXTURE: u32 = 123;
pub const SAMPLER: u32 = 124;
/// The shaders read the grid.
pub const SHADER_DEF: &str = "LIGHT_GRID";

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
pub struct GridTexture {
    texture: Texture,
    pub view: TextureView,
    pub sampler: Sampler,
}

/// The bindings in a material's layout.
pub fn layout_entries() -> [BindGroupLayoutEntry; 2] {
    let entry = |binding, ty| BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::FRAGMENT,
        ty,
        count: None,
    };
    [
        entry(
            TEXTURE,
            BindingType::Texture {
                sample_type: TextureSampleType::Float { filterable: true },
                view_dimension: TextureViewDimension::D3,
                multisampled: false,
            },
        ),
        entry(SAMPLER, BindingType::Sampler(SamplerBindingType::Filtering)),
    ]
}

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
    commands.insert_resource(GridTexture {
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
        texture,
    });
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
    for p in patches {
        let data: Vec<u8> = p.texels.iter().flat_map(|t| t.to_le_bytes()).collect();
        let [width, height, depth] = p.size;
        queue.write_texture(
            TexelCopyTextureInfo {
                texture: &grid.texture,
                mip_level: 0,
                origin: Origin3d {
                    x: p.at[0],
                    y: p.at[1],
                    z: p.at[2],
                },
                aspect: TextureAspect::All,
            },
            &data,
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

pub(super) fn build(app: &mut App) {
    if let Some(render) = app.get_sub_app_mut(RenderApp) {
        render
            .add_systems(RenderStartup, make)
            .add_systems(ExtractSchedule, write);
    } else {
        // Headless: nobody takes them.
        app.add_systems(First, |mut u: ResMut<Uploads>| u.0.clear());
    }
}
