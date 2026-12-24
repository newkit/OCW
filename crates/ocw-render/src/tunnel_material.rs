//! The material of a tunnel's parts in daylight: galleries, portals, wing
//! walls and the decks that cross a cutting (spec 4.6.6 *The light grid
//! drawn*, 4.6.7).
//!
//! They stand like houses and bridges, so they take the ambient light as
//! those do ([`crate::terrain_shadow`]'s `lit`): the light grid half a cell
//! off the surface. Bevy's own material reads it at the point itself, which
//! is right for what stands free in the light (riders, vehicles) and lets
//! the light above a gallery's roof through to its ceiling.

use bevy::asset::{AssetPath, embedded_asset, embedded_path};
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::AsBindGroup;
use bevy::shader::ShaderRef;

use crate::world_globals::WithGlobals;

/// The base's colours and picture in the world's light.
pub type TunnelLitMaterial = ExtendedMaterial<StandardMaterial, WithGlobals<TunnelLit>>;

/// Nothing of its own but the mountains' shadow.
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct TunnelLit {
    #[texture(121)]
    #[sampler(122)]
    pub terrain_shadow_map: Option<Handle<Image>>,
}

crate::terrain_shadowed!(TunnelLit);

impl MaterialExtension for TunnelLit {
    fn fragment_shader() -> ShaderRef {
        ShaderRef::Path(
            AssetPath::from_path_buf(embedded_path!("tunnel_lit.wesl")).with_source("embedded"),
        )
    }
}

/// The material with the tunnels' picture (none: the warm-up's specimen).
pub fn tunnel_lit_material(picture: Option<Handle<Image>>) -> TunnelLitMaterial {
    TunnelLitMaterial {
        base: StandardMaterial {
            base_color: Color::WHITE,
            base_color_texture: picture,
            perceptual_roughness: 0.95,
            cull_mode: None,
            double_sided: true,
            ..default()
        },
        extension: default(),
    }
}

pub(crate) fn plugin(app: &mut App) {
    embedded_asset!(app, "tunnel_lit.wesl");
    app.add_plugins(MaterialPlugin::<TunnelLitMaterial>::default());
}

#[cfg(test)]
mod tests {
    /// A gallery's ceiling and walls ask the grid as houses do.
    #[test]
    fn lit_like_the_houses() {
        let s = include_str!("tunnel_lit.wesl");
        assert!(s.contains("terrain_shadow::lit(pbr_input)"));
        assert!(!s.contains("apply_pbr_lighting"));
    }
}
