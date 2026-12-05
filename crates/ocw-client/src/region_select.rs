//! The region picker's selection (spec 4.7.4 *Region downloads*, R-2),
//! shared by the dropdowns and the globe (R-3) – Bevy-free.
//!
//! **The interface the globe uses** (`ocw_ui::region_select` holds it as a
//! resource):
//!
//! - [`RegionSelection::get`]: what is selected now ([`Selection`]);
//! - [`RegionSelection::generation`]: changes whenever the selection
//!   changes – the globe flies to [`RegionSelection::frame`] when it sees
//!   a new one (a dropdown choice selects *and frames* the area);
//! - [`RegionSelection::pick_at`]: a click (tap, stick and A) on the
//!   globe at a latitude / longitude, with the deepest dropdown level the
//!   globe's zoom shows: selects the deepest listed area there, so the
//!   dropdowns follow (their parents set by the cascade); outside the
//!   built areas it changes nothing and says "Not built yet";
//! - [`RegionSelection::choose`]: what the dropdowns and `region select`
//!   do.
//!
//! What is listed follows [`crate::menu::regions::listed`] (4.7.4 Q9), so
//! a pick never selects an area the dropdowns do not offer.

use ocw_world::area_index::{Area, AreaIndex};

use crate::menu::regions::{PARTLY_BUILT, listed};

/// What the picker has selected.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Selection {
    /// "All" in the country dropdown: every built country.
    #[default]
    All,
    /// An area of the index (`DE-BW`, `osm-r62587`): also what "All" in a
    /// lower dropdown selects – the area above it.
    Area(String),
    /// A ready-made region (4.7.4 Q10 (a)) by its id (`black-forest`).
    Ready(String),
}

impl Selection {
    /// The region's id in the download list and the `region` command:
    /// the area's id, `ready:<id>`, or `all`.
    pub fn region_id(&self) -> String {
        match self {
            Self::All => "all".into(),
            Self::Area(id) => id.clone(),
            Self::Ready(id) => format!("ready:{id}"),
        }
    }

    /// The inverse of [`Self::region_id`].
    pub fn from_region_id(id: &str) -> Self {
        match id {
            "all" | "" => Self::All,
            _ => match id.strip_prefix("ready:") {
                Some(r) => Self::Ready(r.into()),
                None => Self::Area(id.into()),
            },
        }
    }

    /// The selected area, if it is one.
    pub fn area<'a>(&self, index: &'a AreaIndex) -> Option<&'a Area> {
        match self {
            Self::Area(id) => index.area(id),
            _ => None,
        }
    }

    /// Whether the selection exists in `index`.
    pub fn valid(&self, index: &AreaIndex) -> bool {
        match self {
            Self::All => true,
            Self::Area(id) => index.area(id).is_some(),
            Self::Ready(id) => index.ready_made.iter().any(|r| &r.id == id),
        }
    }
}

/// What a click on the globe did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    /// This area is selected now.
    Selected(String),
    /// Nothing built there (the globe says so; the selection stays).
    NotBuilt,
}

impl Pick {
    /// The globe's words for it.
    pub fn message(&self, index: &AreaIndex) -> String {
        match self {
            Self::Selected(id) => index
                .area(id)
                .map_or_else(|| id.clone(), Area::display_name),
            Self::NotBuilt => "Not built yet".into(),
        }
    }
}

/// The selection and its change counter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RegionSelection {
    selection: Selection,
    generation: u64,
}

impl RegionSelection {
    pub fn get(&self) -> &Selection {
        &self.selection
    }

    /// Changes on every new selection (starting at 0).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Selects `selection`; `true` if it changed.
    pub fn choose(&mut self, selection: Selection) -> bool {
        if self.selection == selection {
            return false;
        }
        self.selection = selection;
        self.generation += 1;
        true
    }

    /// A click on the globe at (`lat`, `lon`) where the zoom shows the
    /// areas down to dropdown level `max_level` (0 = countries, 1 = the
    /// first level below, …): selects the deepest listed area there.
    pub fn pick_at(&mut self, index: &AreaIndex, lat: f64, lon: f64, max_level: u8) -> Pick {
        let hit = index
            .areas_at(lat, lon)
            .into_iter()
            .filter(|a| a.level <= max_level)
            .find(|a| listed(index, a, PARTLY_BUILT).is_some());
        match hit {
            Some(a) => {
                self.choose(Selection::Area(a.id.clone()));
                Pick::Selected(a.id.clone())
            }
            None => Pick::NotBuilt,
        }
    }

    /// Where the globe frames the selection: (south, west, north, east) in
    /// degrees – the area's outline, a ready-made region's worlds, or every
    /// built country's for "All".
    pub fn frame(&self, index: &AreaIndex) -> Option<[f64; 4]> {
        let union = |boxes: Vec<[f64; 4]>| {
            boxes.into_iter().reduce(|a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            })
        };
        match &self.selection {
            Selection::All => union(index.countries().iter().filter_map(|a| a.bbox()).collect()),
            Selection::Area(id) => index.area(id)?.bbox(),
            // Its worlds' boxes (a package's region outline may reach far
            // out to sea: Tenerife's holds the other islands).
            Selection::Ready(id) => {
                let r = index.ready_made.iter().find(|r| &r.id == id)?;
                union(
                    r.tiles
                        .iter()
                        .filter_map(|t| index.world(&t.world))
                        .map(|w| [w.bounds.south, w.bounds.west, w.bounds.north, w.bounds.east])
                        .collect(),
                )
            }
        }
    }
}
