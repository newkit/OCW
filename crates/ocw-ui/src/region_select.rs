//! The region page's shared state as Bevy resources (spec 4.7.4 R-2 /
//! R-3): the selection the dropdowns and the globe share
//! ([`ocw_client::region_selection::RegionSelection`] – selected ids, the
//! frame request, the cached state per area) and the area index they both
//! read (the shipped one until a newer version is fetched).
//!
//! The dropdowns write with `choose` / `add` (the globe flies to frame the
//! choice) and `set_cached`; the globe writes with `pick`; each side
//! follows the other by `revision()` and `source()`.

use std::sync::Arc;

use bevy::prelude::*;
use ocw_client::region_selection::{RegionSelection, bundled_index};
use ocw_world::area_index::AreaIndex;

/// The selection both sides share.
#[derive(Resource, Debug, Clone, Default, Deref, DerefMut)]
pub struct RegionSelect(pub RegionSelection);

/// The area index the page shows (`None` until first used: then the
/// shipped one; the downloader replaces it with a fetched version).
#[derive(Resource, Debug, Clone, Default)]
pub struct RegionIndex(pub Option<Arc<AreaIndex>>);

impl RegionIndex {
    /// The index, the shipped one loaded on first use.
    pub fn get(&mut self) -> Option<Arc<AreaIndex>> {
        if self.0.is_none() {
            match bundled_index() {
                Ok(i) => self.0 = Some(i),
                Err(e) => warn!("area index: {e}"),
            }
        }
        self.0.clone()
    }
}

/// Adds both resources (idempotent).
pub fn init(app: &mut App) {
    app.init_resource::<RegionSelect>()
        .init_resource::<RegionIndex>();
}
