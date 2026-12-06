//! The Regions page's view of the shared selection (spec 4.7.4 R-2): what
//! the dropdowns show of [`crate::region_selection::RegionSelection`] –
//! the one seam with the globe (R-3). The selection holds ids (an area,
//! a ready-made region, or none for *Country: All*); the page reads them
//! as a [`Selection`] and writes back with `choose` (the globe then flies
//! there) or, for a click on the globe given as a place, with `pick` of
//! the area [`pick_at`] finds.

use ocw_world::area_index::{Area, AreaIndex};

use super::{PARTLY_BUILT, listed};
use crate::region_selection::RegionSelection;

/// What the page has selected.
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
    /// The page's reading of the shared selection's current id.
    pub fn of(index: &AreaIndex, current: Option<&str>) -> Self {
        match current {
            None => Self::All,
            Some(id) if index.area(id).is_some() => Self::Area(id.into()),
            Some(id) if index.ready_made.iter().any(|r| r.id == id) => Self::Ready(id.into()),
            Some(_) => Self::All,
        }
    }

    /// The page's current selection in `sel`.
    pub fn current(index: &AreaIndex, sel: &RegionSelection) -> Self {
        Self::of(index, sel.current())
    }

    /// The id the shared selection holds for it (`None`: "All").
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::All => None,
            Self::Area(id) | Self::Ready(id) => Some(id),
        }
    }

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

/// The area a click at (`lat`, `lon`) selects where the view shows the
/// dropdown levels down to `max_level` (0 = countries): the deepest area
/// there that the dropdowns list (4.7.4 Q9); `None` outside the built
/// areas ("Not built yet"). `region pick` uses it; the globe has its own
/// pick on what it draws.
pub fn pick_at(index: &AreaIndex, lat: f64, lon: f64, max_level: u8) -> Option<String> {
    index
        .areas_at(lat, lon)
        .into_iter()
        .filter(|a| a.level <= max_level)
        .find(|a| listed(index, a, PARTLY_BUILT).is_some())
        .map(|a| a.id.clone())
}
