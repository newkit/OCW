//! Host a ride → *Import GPX …* in the shared menu (spec 2.7 *GPX routes
//! for hosted rides*, stage 2): the page's state as a resource the app
//! keeps current (the desktop from its background import), its rows, text
//! and preview map from [`ocw_client::gpx_host`].

use bevy::prelude::*;
use ocw_client::gpx_host::GpxHostState;
use ocw_render::menu::MenuMap;

/// The GPX page's state (Host a ride → route → *Import GPX …*).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct GpxHostMenu(pub GpxHostState);

/// The page's preview map (miles with `display.units` imperial).
pub fn map(world: &World) -> Option<MenuMap> {
    let state = world.get_resource::<GpxHostMenu>()?;
    let imperial = world
        .get_resource::<crate::settings::UserSettings>()
        .is_some_and(|s| s.value("display.units").to_string() == "imperial");
    ocw_client::gpx_host::map(&state.0, imperial)
}

/// The page's rows.
pub fn rows(world: &World) -> Vec<ocw_client::menu::pages::Row> {
    let empty = GpxHostMenu::default();
    let s = world.get_resource::<GpxHostMenu>().unwrap_or(&empty);
    ocw_client::gpx_host::rows(&s.0)
}

/// The page's text.
pub fn text(world: &World) -> Vec<String> {
    let empty = GpxHostMenu::default();
    let s = world.get_resource::<GpxHostMenu>().unwrap_or(&empty);
    ocw_client::gpx_host::text(&s.0)
}
