//! The colours the light geometry takes from the drawn look
//! ([`ocw_world::light`]): the same palette, road, house and season as the
//! tiles are drawn with, without a copy of any number.

use std::path::Path;
use std::sync::Arc;

use ocw_sky::season::{SeasonDay, SeasonModel};
use ocw_world::WorldPackage;
use ocw_world::light::LightLook;

use crate::package::TileLook;

impl TileLook {
    /// The look for the light geometry's tiles (with the orthophoto near
    /// the roads: `photo`, to switch off with the setting).
    pub fn light(&self) -> LightLook {
        LightLook {
            palette: self.palette.clone(),
            road_colours: self.road_colours.clone(),
            season_weights: self.season_weights.clone(),
            house: self.house,
            season: self.season.clone(),
            photo: true,
        }
    }
}

/// The look a package's tiles are drawn with on a day of the year at
/// (lat, lon), as the apps make it, outside an app (the world builder's
/// light reference). `materials`: the material library's folder; `None`:
/// the plain colours.
pub fn tile_look(
    pkg: &WorldPackage,
    materials: Option<&Path>,
    day_of_year: u32,
    (lat, lon): (f64, f64),
) -> Result<TileLook, String> {
    let day = crate::region_look::bucket_day(crate::region_look::season_bucket(day_of_year));
    let lib = materials
        .map(|dir| {
            let lib = ocw_assets::materials::load_library(dir).map_err(|e| e.join("; "))?;
            crate::materials::library_resource(&lib, &mut bevy::asset::Assets::default())
        })
        .transpose()?;
    let set = lib.as_ref().map(|l| l.set_for(pkg.time_zone.as_deref()));
    let base = match (&lib, set) {
        (Some(l), Some(s)) => TileLook::of_library(l, s),
        _ => TileLook::default(),
    };
    let season: Arc<SeasonDay> = Arc::new(SeasonModel::for_place(lat, lon).day(day));
    let snow = season.ramps(500.0, None).snow;
    Ok(base
        .with_region(&pkg.look, set, Some(day))
        .with_season(Some(season), snow))
}
