//! The material of a tunnel's parts in daylight: galleries, portals, wing
//! walls and the decks that cross a cutting (spec 4.6.6 *The light grid
//! drawn*, 4.6.7).
//!
//! They stand like houses and bridges, so they take the ambient light as
//! those do (`terrain_shadow`): the light grid at a place off the
//! surface. Bevy's own material reads it at the point itself, which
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

/// So much lower than itself a place takes its light where its vertex
/// colour's alpha is 0 (m; 1: at its own height): the top of a gallery's
/// wall, which the light above the roof would reach.
pub const LOWER_M: f32 = 2.0;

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
    use ocw_world::light::GridSpec;

    /// A gallery's ceiling and walls ask the grid a whole cell off (half of
    /// it here, half in `light_grid::at`), so of the probes round the place
    /// none lies beyond the surface.
    #[test]
    fn no_probe_beyond_the_roof_counts() {
        let s = include_str!("tunnel_lit.wesl");
        let cell = GridSpec::DESKTOP.cells[0];
        assert!(s.contains(&format!("const HALF_CELL_M: f32 = {:.1};", 0.5 * cell)));
        assert!(s.contains(&format!("const LOWER_M: f32 = {:.1};", super::LOWER_M)));
        assert_eq!(super::LOWER_M, cell);
        assert!(s.contains("terrain_shadow::lit_in_sun(pbr_input, sun, light)"));
        for i in 0..40 {
            let ceiling = 5.2 + i as f32 * 0.05;
            let at = ceiling - cell;
            let above = (at / cell).floor() * cell + cell;
            let weight = (at / cell).fract();
            assert!(above <= ceiling + 1e-3 || weight < 1e-3, "{ceiling}");
        }
    }
}
