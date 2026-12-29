//! The shader library `maps.wesl` (how a normal map's texels lean and lie on
//! a surface; its twins in Rust: `relief`).

use bevy::prelude::*;

/// Registers `maps.wesl`. Every plugin whose shader reads it asks for it
/// ([`add`]): the world's renderers, and the riders' and bikes' material,
/// which the workshop app draws without them.
pub(crate) struct MapsLibraryPlugin;

impl Plugin for MapsLibraryPlugin {
    fn build(&self, app: &mut App) {
        bevy::shader::load_shader_library!(app, "maps.wesl");
    }
}

/// Once is enough.
pub(crate) fn add(app: &mut App) {
    if !app.is_plugin_added::<MapsLibraryPlugin>() {
        app.add_plugins(MapsLibraryPlugin);
    }
}
