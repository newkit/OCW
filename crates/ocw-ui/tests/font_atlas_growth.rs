//! The vendored `bevy_text`'s font atlases (vendor/README.md; spec 14 Phase
//! 10, 10G *Where a phone's memory goes*): the published crate gave every
//! font size a 512 x 512 image at once, on the heap and on the GPU – 24 MB
//! each on a phone's ride.

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageSampler, ToExtents};
use bevy::prelude::*;
use bevy::render::render_resource::{TextureDimension, TextureFormat};
use bevy::text::{FontAtlas, FontSmoothing, GlyphCacheKey};

const FIRST: u32 = 64;
const LARGEST: u32 = 512;

fn glyph(size: UVec2, value: u8) -> Image {
    Image::new_fill(
        size.to_extents(),
        TextureDimension::D2,
        &[value; 4],
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::MAIN_WORLD,
    )
}

/// An atlas starts small, grows in place to 512 pixels and keeps every
/// glyph's rectangle and pixels (texts laid out before name them); then it
/// is full.
#[test]
fn a_font_atlas_grows_in_place() {
    let mut images = Assets::<Image>::default();
    let mut atlas = FontAtlas::new(&mut images, UVec2::splat(FIRST), FontSmoothing::None);
    let size = UVec2::new(19, 27);
    let mut rects = Vec::new();
    for id in 0..2000u16 {
        let key = GlyphCacheKey { glyph_id: id };
        let g = glyph(size, id as u8);
        if atlas
            .add_glyph(&mut images, key, &g, Vec2::ZERO, false)
            .is_err()
        {
            break;
        }
        let at = atlas.get_glyph_index(key).unwrap().glyph_index;
        rects.push(atlas.texture_atlas.textures[at]);
        if id == 0 {
            assert_eq!(images.get(&atlas.texture).unwrap().width(), FIRST);
        }
    }
    assert!(rects.len() > 300, "{}", rects.len());
    let image = images.get(&atlas.texture).unwrap();
    assert_eq!(image.size(), UVec2::splat(LARGEST));
    assert!(matches!(image.sampler, ImageSampler::Descriptor(_)));
    assert_eq!(atlas.texture_atlas.size, UVec2::splat(LARGEST));
    for (i, r) in rects.iter().enumerate() {
        assert_eq!(*r, atlas.texture_atlas.textures[i]);
        assert_eq!(r.size(), size);
        for p in [r.min, r.max - 1] {
            let c = image.pixel_bytes(p.extend(0)).unwrap();
            assert_eq!(c, [i as u8; 4], "glyph {i}");
        }
    }
}
