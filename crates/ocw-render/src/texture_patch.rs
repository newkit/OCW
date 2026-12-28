//! Parts of a texture written in place (spec 11.4.2 *Upload pacing*). A
//! changed `Image` asset is copied whole into the render world and
//! uploaded whole: the map's 1024 px ring sent 4 MB for every 128 px tile
//! drawn into it (64 KB). A [`TexturePatch`] writes only its rectangle
//! into the texture already on the GPU; the image asset is not touched
//! (it can be `RENDER_WORLD` only, without a copy in RAM).
//!
//! A patch is applied in the frame it is queued in, before the frame's
//! passes, in the order queued. For an image whose texture is not there
//! yet it waits ([`WAIT_FRAMES`] at most: the image is gone then).

use bevy::prelude::*;

/// Frames a patch waits for its texture.
pub const WAIT_FRAMES: u32 = 120;

/// A rectangle of an uncompressed texture's first level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TexturePatch {
    pub image: AssetId<Image>,
    pub at: UVec2,
    pub size: UVec2,
    /// The rows without padding, each `size.x` texels of the texture's
    /// format (4 bytes; `Rgba16Float`: 8).
    pub data: Vec<u8>,
}

/// The patches queued in this frame.
#[derive(Resource, Debug, Default)]
pub struct TexturePatches(pub Vec<TexturePatch>);

impl TexturePatches {
    pub fn push(&mut self, patch: TexturePatch) {
        debug_assert!(matches!(
            patch.data.len() as u32 / (patch.size.x * patch.size.y).max(1),
            4 | 8
        ));
        self.0.push(patch);
    }
}

/// The render world's queue: patches with the frames they waited.
#[derive(Resource, Debug, Default)]
struct Waiting(Vec<(TexturePatch, u32)>);

impl Waiting {
    /// Hands every patch whose texture is there to `apply`, in order; the
    /// others wait a frame more.
    fn step(&mut self, mut apply: impl FnMut(&TexturePatch) -> bool) {
        self.0.retain_mut(|(p, waited)| {
            if apply(p) {
                return false;
            }
            *waited += 1;
            *waited < WAIT_FRAMES
        });
    }
}

pub struct TexturePatchPlugin;

impl Plugin for TexturePatchPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TexturePatches>();
        let Some(render) = app.get_sub_app_mut(bevy::render::RenderApp) else {
            // Headless: nobody takes them.
            app.add_systems(First, |mut p: ResMut<TexturePatches>| p.0.clear());
            return;
        };
        use bevy::render::render_asset::prepare_assets;
        use bevy::render::texture::GpuImage;
        use bevy::render::{ExtractSchedule, Render, RenderSystems};
        render
            .init_resource::<Waiting>()
            .add_systems(ExtractSchedule, take)
            .add_systems(
                Render,
                write
                    .in_set(RenderSystems::PrepareAssets)
                    .after(prepare_assets::<GpuImage>),
            );
    }
}

fn take(mut main: ResMut<bevy::render::MainWorld>, mut waiting: ResMut<Waiting>) {
    if let Some(mut p) = main.get_resource_mut::<TexturePatches>()
        && !p.0.is_empty()
    {
        waiting
            .0
            .extend(std::mem::take(&mut p.0).into_iter().map(|p| (p, 0)));
    }
}

fn write(
    mut waiting: ResMut<Waiting>,
    images: Res<bevy::render::render_asset::RenderAssets<bevy::render::texture::GpuImage>>,
    queue: Res<bevy::render::renderer::RenderQueue>,
) {
    use bevy::render::render_resource::{
        Extent3d, Origin3d, TexelCopyBufferLayout, TexelCopyTextureInfo, TextureAspect,
    };
    if waiting.0.is_empty() {
        return;
    }
    waiting.step(|p| {
        let Some(gpu) = images.get(p.image) else {
            return false;
        };
        let size = gpu.texture_descriptor.size;
        if p.at.x + p.size.x > size.width || p.at.y + p.size.y > size.height {
            warn!("a texture patch outside its texture is dropped");
            return true;
        }
        queue.write_texture(
            TexelCopyTextureInfo {
                texture: &gpu.texture,
                mip_level: 0,
                origin: Origin3d {
                    x: p.at.x,
                    y: p.at.y,
                    z: 0,
                },
                aspect: TextureAspect::All,
            },
            &p.data,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(p.data.len() as u32 / p.size.y.max(1)),
                rows_per_image: Some(p.size.y),
            },
            Extent3d {
                width: p.size.x,
                height: p.size.y,
                depth_or_array_layers: 1,
            },
        );
        bevy::render::mesh::upload_count::note_image(p.data.len() as u64);
        true
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patch(n: u8) -> TexturePatch {
        TexturePatch {
            image: AssetId::from(bevy::asset::uuid::Uuid::from_u128(u128::from(n % 2))),
            at: UVec2::ZERO,
            size: UVec2::ONE,
            data: vec![n; 4],
        }
    }

    #[test]
    fn patches_wait_for_their_texture_in_order_and_not_for_ever() {
        let mut w = Waiting((0..4).map(|n| (patch(n), 0)).collect());
        let ready = patch(0).image;
        let mut seen = Vec::new();
        w.step(|p| {
            let ok = p.image == ready;
            if ok {
                seen.push(p.data[0]);
            }
            ok
        });
        assert_eq!(seen, [0, 2]);
        assert_eq!(w.0.len(), 2);
        // The other texture comes: both in the order queued.
        w.step(|p| {
            seen.push(p.data[0]);
            true
        });
        assert_eq!(seen, [0, 2, 1, 3]);
        // One that never comes.
        w.0.push((patch(1), 0));
        for _ in 0..WAIT_FRAMES {
            w.step(|_| false);
        }
        assert!(w.0.is_empty());
    }

    #[test]
    fn without_a_renderer_nothing_piles_up() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(TexturePatchPlugin);
        app.world_mut()
            .resource_mut::<TexturePatches>()
            .push(patch(1));
        app.update();
        assert!(app.world().resource::<TexturePatches>().0.is_empty());
    }
}
