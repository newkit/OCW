//! The start room's *Where to ride* (spec 3.2.8 stage 6): the list of
//! places, a place's card with *Ride*, *Route* and *With*, and the routes
//! that start near it. Bevy-free, for every app that has the room; the ride
//! pages of the same name are [`super::places`]'.
//!
//! A row opens a place's card and never starts a ride; the card's *Ride*
//! does ([`RIDE_COMMAND`]), pressed at once a free ride. What it rides is in
//! [`Chosen`], so its line needs no names.

use std::collections::HashMap;
use std::sync::Arc;

use ocw_render::hud::Units;
use ocw_render::menu::RowIcon;
use ocw_worldstore::world_list::routes_near;

use super::open_rooms::{RowLook, cut, fact};
use super::pages::{Activate, Page, Row, info_row, open_row};
use super::places::{Place, PlacesInfo, distance_km, distance_label, featured};
use super::rooms::{FittingRoom, all_fitting};
use super::streamed::{PickPlace, REFRESH_COMMAND, StartPick, lat_lon_label, road_label};

/// `place.card "NAME" LAT LON`: the place the card is of.
pub const CARD_COMMAND: &str = "place.card";
/// `place.route KEY|none`: the card's route.
pub const ROUTE_COMMAND: &str = "place.route";
/// `place.with next|prev|alone|others|host`: with whom.
pub const WITH_COMMAND: &str = "place.with";
/// Rides what the card says.
pub const RIDE_COMMAND: &str = "place.ride";
/// Plans a hosted ride of what the card says.
pub const HOST_COMMAND: &str = "host.here";
/// The built-in test route, which needs no map.
pub const TEST_ROUTE: &str = "ride.switch --route hills";

/// Routes that start within this distance of the place are listed (km).
pub const ROUTE_REACH_KM: f64 = 25.0;
/// The list's places while nothing is searched.
const PLACES: usize = 3;
/// Search results shown: the list keeps to one page.
const RESULTS: usize = 5;
/// The longest label of a row (characters).
const LABEL_CHARS: usize = 20;
/// The longest second line of a row.
const SECOND_CHARS: usize = ocw_render::menu::LIST_SECOND_CHARS;

/// With whom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum With {
    #[default]
    Alone,
    /// In a room of the public server that is open here.
    Others,
    /// In a ride this computer serves.
    Host,
}

/// A GPX file of the rider's.
#[derive(Debug, Clone, PartialEq)]
pub struct OwnRoute {
    /// As it can be shown.
    pub name: String,
    pub path: String,
    /// (latitude, longitude, height m; NaN: none): as many as its line on
    /// the globe needs.
    pub points: Arc<Vec<[f64; 3]>>,
    pub km: f64,
    /// `None`: the file has no heights.
    pub climb_m: Option<f64>,
}

impl OwnRoute {
    pub fn start(&self) -> Option<(f64, f64)> {
        self.points.first().map(|p| (p[0], p[1]))
    }
}

/// What a route is ridden from.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    /// The map's: the world to open, and the graph block that holds it.
    Map { spec: String, block: String },
    /// A GPX file, matched to the map each time it is ridden.
    File {
        path: String,
        points: Arc<Vec<[f64; 3]>>,
    },
}

/// A route on the page.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteHere {
    /// As the map or the file names it.
    pub name: String,
    pub km: Option<f64>,
    pub climb_m: Option<f64>,
    /// From the place to its start.
    pub away_km: f64,
    pub start: (f64, f64),
    pub from: Source,
}

impl RouteHere {
    /// Names it in a command line (letters and digits only).
    pub fn key(&self) -> String {
        let source = match &self.from {
            Source::Map { spec, .. } => spec,
            Source::File { path, .. } => path,
        };
        format!(
            "{:08x}{:08x}",
            super::open_rooms::key_of(&self.name),
            super::open_rooms::key_of(source)
        )
    }

    /// Its name on the screen.
    pub fn shown(&self) -> String {
        match ocw_render::font::readable(&self.name) {
            n if n.is_empty() => "a route".into(),
            n => n,
        }
    }

    /// "13 km, 1000 m up".
    fn size(&self, units: Units) -> String {
        let up = self.climb_m.map(|m| units.height_text(m) + " up");
        [self.length(units), up]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn length(&self, units: Units) -> Option<String> {
        self.km.map(|k| units.distance_text(k * 1000.0, 0))
    }

    /// Its row's second line, short: "13 km, +1000 m, 9.8 km off"; an own
    /// file says that it is one instead of how far away. What has no room is
    /// left out from the end, never cut.
    fn says(&self, units: Units) -> String {
        let up = self.climb_m.map(|m| format!("+{}", units.height_text(m)));
        let own = self.is_own().then(|| "your GPX".to_owned());
        let off = (!self.is_own()).then(|| format!("{} off", distance_label(self.away_km, units)));
        let parts = [own, self.length(units), up, off];
        parts
            .into_iter()
            .flatten()
            .reduce(|line, part| {
                let longer = format!("{line}, {part}");
                if longer.chars().count() <= SECOND_CHARS {
                    longer
                } else {
                    line
                }
            })
            .unwrap_or_default()
    }

    pub fn is_own(&self) -> bool {
        matches!(self.from, Source::File { .. })
    }
}

/// The place the card is of, and what was chosen on it.
#[derive(Debug, Clone, PartialEq)]
pub struct Chosen {
    pub place: Place,
    pub route: Option<RouteHere>,
    pub with: With,
    /// The room chosen with [`With::Others`]: this one, not whichever is the
    /// fullest a moment later.
    pub room: Option<String>,
}

impl Chosen {
    pub fn new(place: Place) -> Self {
        Self {
            place,
            route: None,
            with: With::Alone,
            room: None,
        }
    }
}

/// Something to look for on this device while the map server is silent.
#[derive(Debug, Clone, PartialEq)]
pub struct HereAsk {
    /// Names it in [`WhereInfo::here`].
    pub key: String,
    /// The world a ride of it opens, and where it starts (lat, lon).
    pub spec: String,
    pub at: (f64, f64),
    /// A route, which loads all roads of its map; else a free ride.
    pub route: bool,
}

/// [`HereAsk::key`] of a free ride from a place.
fn place_key(lat: f64, lon: f64) -> String {
    format!("{lat:.4} {lon:.4}")
}

/// What the pages know.
#[derive(Debug, Clone, Default)]
pub struct WhereInfo {
    pub places: PlacesInfo,
    pub chosen: Option<Chosen>,
    /// The card's start, looked at with the roads the globe has read.
    pub pick: Option<StartPick>,
    pub own: Vec<Arc<OwnRoute>>,
    /// The map server did not answer the last time: only what is on the disk
    /// can be ridden.
    pub offline: bool,
    /// What was looked for on this device ([`Self::asks`]): whether a ride
    /// opens without the network.
    pub here: Arc<HashMap<String, bool>>,
    /// This app can serve a ride itself.
    pub can_host: bool,
    /// Places near the last start with their distance (km).
    pub near: Vec<(Place, f64)>,
}

/// Whether a place can be ridden from; else why not.
type Rideable = Result<(), &'static str>;

impl WhereInfo {
    fn units(&self) -> Units {
        self.places.units
    }

    fn rideable_at(&self, pick: &PickPlace, lat: f64, lon: f64) -> Rideable {
        match pick {
            PickPlace::NotBuilt => Err("no map here yet"),
            PickPlace::Unknown if self.offline => Err(NOT_HERE),
            PickPlace::Unknown => Err("asking for the map ..."),
            PickPlace::NoRoad { .. } => Err("no road within 3 km"),
            PickPlace::Built { .. } => self.opens(&place_key(lat, lon)),
        }
    }

    /// Whether a ride's files can be had: from the map server, or offline
    /// from this device.
    fn opens(&self, key: &str) -> Rideable {
        match self.here.get(key) {
            _ if !self.offline => Ok(()),
            Some(true) => Ok(()),
            Some(false) => Err(NOT_HERE),
            None => Err("looking on this device ..."),
        }
    }

    /// The place rides now from this device.
    fn is_here(&self, p: &Place) -> bool {
        self.here.get(&place_key(p.lat, p.lon)) == Some(&true)
    }

    /// What to look for on this device: offline every place the pages may
    /// show, and the chosen route.
    pub fn asks(&self) -> Vec<HereAsk> {
        if !self.offline {
            return Vec::new();
        }
        let i = &self.places;
        let mut out: Vec<HereAsk> = Vec::new();
        let shown = i.results.iter().take(RESULTS).cloned();
        let near = self.near.iter().map(|(p, _)| p.clone());
        let places = (self.chosen.iter().map(|c| c.place.clone()))
            .chain(i.recent.iter().cloned())
            .chain(shown)
            .chain(featured())
            .chain(near);
        for p in places {
            let key = place_key(p.lat, p.lon);
            if out.iter().any(|a| a.key == key) {
                continue;
            }
            if let PickPlace::Built { spec, .. } =
                StartPick::at(&i.worlds, i.listed, p.lat, p.lon).place
            {
                out.push(HereAsk {
                    key,
                    spec,
                    at: (p.lat, p.lon),
                    route: false,
                });
            }
        }
        if let Some(r) = self.chosen.as_ref().and_then(|c| c.route.as_ref())
            && let Some(spec) = self.route_spec(r)
        {
            out.push(HereAsk {
                key: r.key(),
                spec,
                at: r.start,
                route: true,
            });
        }
        out
    }

    fn rideable(&self, p: &Place) -> Rideable {
        let i = &self.places;
        let pick = StartPick::at(&i.worlds, i.listed, p.lat, p.lon);
        self.rideable_at(&pick.place, p.lat, p.lon)
    }

    /// The card's start.
    fn card_pick(&self) -> Option<StartPick> {
        let c = self.chosen.as_ref()?;
        let (lat, lon) = (c.place.lat, c.place.lon);
        let same = |p: &&StartPick| p.lat == lat && p.lon == lon;
        Some(
            self.pick.as_ref().filter(same).cloned().unwrap_or_else(|| {
                StartPick::at(&self.places.worlds, self.places.listed, lat, lon)
            }),
        )
    }

    /// The world the card's place lies in.
    pub fn start_spec(&self) -> Option<String> {
        match self.card_pick()?.place {
            PickPlace::Built { spec, .. } => Some(spec),
            _ => None,
        }
    }

    /// The rooms open at the card's place, the fullest first: free rides
    /// only.
    fn rooms(&self) -> Vec<FittingRoom> {
        let (Some(c), Some(spec)) = (&self.chosen, self.start_spec()) else {
            return Vec::new();
        };
        if c.route.is_some() || self.offline {
            return Vec::new();
        }
        all_fitting(&self.places.rooms, &spec, c.place.lat, c.place.lon)
    }

    /// The room chosen, as long as it is open; before one is chosen the one
    /// that is offered.
    pub fn room(&self) -> Option<FittingRoom> {
        let chosen = self
            .chosen
            .as_ref()
            .filter(|c| c.with == With::Others)
            .and_then(|c| c.room.as_deref());
        let mut all = self.rooms().into_iter();
        match chosen {
            Some(id) => all.find(|r| r.id == id),
            None => all.next(),
        }
    }

    /// Why the chosen room is not offered any more.
    fn room_gone(&self) -> &'static str {
        let id = self.chosen.as_ref().and_then(|c| c.room.as_deref());
        let info = self.places.rooms.info.as_ref();
        let full = info.is_some_and(|i| {
            let mut open = i.open_rooms().into_iter();
            open.any(|r| Some(r.id.as_str()) == id && r.full)
        });
        if full {
            "the room is full now"
        } else {
            "the room has closed"
        }
    }

    /// The card's choice of `with`: of the rooms there the one offered now.
    pub fn choose_with(&self, with: With) -> Option<Chosen> {
        let mut c = self.chosen.clone()?;
        c.with = with;
        c.room = (with == With::Others)
            .then(|| self.rooms().into_iter().next().map(|r| r.id))
            .flatten();
        Some(c)
    }

    /// The choices of *With* now.
    pub fn withs(&self) -> Vec<With> {
        let mut out = vec![With::Alone];
        if !self.rooms().is_empty() {
            out.push(With::Others);
        }
        if self.can_host {
            out.push(With::Host);
        }
        out
    }

    /// The choice `by` further on.
    pub fn step_with(&self, by: isize) -> With {
        let all = self.withs();
        let now = self.chosen.as_ref().map_or(With::Alone, |c| c.with);
        match all.iter().position(|w| *w == now) {
            Some(i) => all[(i as isize + by).rem_euclid(all.len() as isize) as usize],
            None => With::Alone,
        }
    }

    /// The routes that start near the card's place: the map's, nearest
    /// first, then the rider's own files.
    pub fn routes(&self) -> Vec<RouteHere> {
        let Some(c) = &self.chosen else {
            return Vec::new();
        };
        let at = (c.place.lat, c.place.lon);
        let mut out: Vec<RouteHere> = routes_near(&self.places.worlds, at.0, at.1, ROUTE_REACH_KM)
            .into_iter()
            .filter_map(|r| {
                let start = r.route.start?;
                Some(RouteHere {
                    name: r.route.name,
                    km: r.route.length_km,
                    climb_m: r.route.climb_m,
                    away_km: r.km,
                    start,
                    from: Source::Map {
                        spec: r.spec,
                        block: r.route.start_block,
                    },
                })
            })
            .collect();
        let mut own: Vec<RouteHere> = self
            .own
            .iter()
            .filter_map(|f| {
                let start = f.start()?;
                let away_km = distance_km(at, start);
                (away_km <= ROUTE_REACH_KM).then(|| RouteHere {
                    name: f.name.clone(),
                    km: Some(f.km),
                    climb_m: f.climb_m,
                    away_km,
                    start,
                    from: Source::File {
                        path: f.path.clone(),
                        points: f.points.clone(),
                    },
                })
            })
            .collect();
        own.sort_by(|a, b| {
            a.away_km
                .total_cmp(&b.away_km)
                .then_with(|| a.name.cmp(&b.name))
        });
        out.extend(own);
        out
    }

    /// The world to open for the chosen route: the map's own, for a file the
    /// one its start lies in.
    pub fn route_spec(&self, r: &RouteHere) -> Option<String> {
        match &r.from {
            Source::Map { spec, .. } => Some(spec.clone()),
            Source::File { .. } => {
                let i = &self.places;
                match StartPick::at(&i.worlds, i.listed, r.start.0, r.start.1).place {
                    PickPlace::Built { spec, .. } => Some(spec),
                    _ => None,
                }
            }
        }
    }

    /// Why *Ride* does nothing now (`Ok`: it rides).
    pub fn ride_now(&self) -> Rideable {
        let Some(c) = &self.chosen else {
            return Err("no place chosen");
        };
        if let Some(r) = &c.route {
            // The others need the route too: Host a ride imports it.
            if c.with == With::Host && r.is_own() {
                return Err("import it in Host a ride");
            }
            return match self.route_spec(r) {
                Some(_) => self.opens(&r.key()),
                None => Err("no map where it starts"),
            };
        }
        let pick = self.card_pick().ok_or("no place chosen")?;
        self.rideable_at(&pick.place, pick.lat, pick.lon)?;
        match (c.with, self.room()) {
            (With::Others, None) => Err(self.room_gone()),
            _ => Ok(()),
        }
    }

    /// The first places of the list: the last ones, then the featured ones;
    /// offline only what is on this device.
    fn first_places(&self) -> Vec<Place> {
        let mut out: Vec<Place> = Vec::new();
        for p in self.places.recent.iter().cloned().chain(featured()) {
            let twice = out
                .iter()
                .any(|o| distance_km((o.lat, o.lon), (p.lat, p.lon)) < 0.5);
            if !twice && (!self.offline || self.is_here(&p)) {
                out.push(p);
            }
        }
        out
    }

    /// The other places: the rest of the last and the featured ones, then
    /// those near the last start.
    fn more_places(&self) -> Vec<Place> {
        let first = self.first_places();
        let n = self.shown_first();
        let mut out: Vec<Place> = first.into_iter().skip(n).collect();
        for (p, km) in &self.near {
            let near = distance_label(*km, self.units());
            let detail = format!("{}, {near} from your last start", p.detail);
            let twice = |o: &Place| distance_km((o.lat, o.lon), (p.lat, p.lon)) < 0.5;
            let known = out.iter().any(twice) || self.first_places()[..n].iter().any(twice);
            if !known && (!self.offline || self.is_here(p)) {
                out.push(Place::new(&p.name, &detail, p.lat, p.lon));
            }
        }
        out
    }

    /// How many places the list itself shows.
    fn shown_first(&self) -> usize {
        // Offline the test route and *Try again* take a row each.
        let n = if self.offline { PLACES - 1 } else { PLACES };
        n.min(self.first_places().len())
    }

    /// The rows of the room's pages.
    pub fn rows(&self, page: Page) -> Vec<Row> {
        match page {
            Page::Worlds => self.list_rows(),
            Page::PlacesMore => {
                let more = self.more_places();
                let mut out: Vec<Row> = more.iter().map(place_row).collect();
                if self.offline {
                    // The downloads can be looked at and deleted.
                    let entry = super::offline_area::ENTRY;
                    out.push(open_row(entry, None, Page::OfflineArea));
                }
                if out.is_empty() {
                    out.push(info_row("No more places", None));
                }
                out
            }
            Page::PlaceCard => self.card_rows(),
            Page::PlaceRoutes => {
                let mut out = vec![Row {
                    label: NO_ROUTE.into(),
                    confirm: Some(Activate::CommandBack(format!("{ROUTE_COMMAND} none"))),
                    ..Row::default()
                }];
                out.extend(self.routes().iter().map(|r| Row {
                    label: cut(&r.shown(), LABEL_CHARS),
                    confirm: Some(Activate::CommandBack(format!(
                        "{ROUTE_COMMAND} {}",
                        r.key()
                    ))),
                    ..Row::default()
                }));
                out
            }
            _ => Vec::new(),
        }
    }

    fn list_rows(&self) -> Vec<Row> {
        let i = &self.places;
        let mut out = vec![Row {
            label: match &i.typing {
                Some(t) => t.clone(),
                None if i.query.is_empty() => "Search".into(),
                None => cut(&i.query, LABEL_CHARS),
            },
            confirm: Some(Activate::Command(super::places::TYPE_COMMAND.into())),
            ..Row::default()
        }];
        if !i.query.trim().is_empty() {
            if i.results.is_empty() {
                let l = if i.loading {
                    "Names loading ..."
                } else {
                    "No place found"
                };
                out.push(info_row(l, None));
            }
            out.extend(i.results.iter().take(RESULTS).map(place_row));
            return out;
        }
        out.extend(
            self.first_places()[..self.shown_first()]
                .iter()
                .map(place_row),
        );
        if self.offline {
            out.push(Row {
                label: "Test route".into(),
                confirm: Some(Activate::Run(TEST_ROUTE.into())),
                ..Row::default()
            });
        }
        out.push(open_row("More places", None, Page::PlacesMore));
        if self.offline {
            out.push(Row {
                label: "Try again".into(),
                confirm: Some(Activate::Command(REFRESH_COMMAND.into())),
                ..Row::default()
            });
        } else {
            out.push(open_row(
                super::offline_area::ENTRY,
                None,
                Page::OfflineArea,
            ));
        }
        out
    }

    fn card_rows(&self) -> Vec<Row> {
        let Some(c) = &self.chosen else {
            return vec![info_row("No place chosen", None)];
        };
        let host = c.with == With::Host;
        let ride = match self.ride_now() {
            Err(_) => Activate::Disabled,
            Ok(()) if host => Activate::RunOpen(HOST_COMMAND.into(), Page::HostSummary),
            Ok(()) => Activate::Run(RIDE_COMMAND.into()),
        };
        let step = |d: &str| Some(format!("{WITH_COMMAND} {d}"));
        let one = self.withs() == [c.with];
        vec![
            Row {
                label: if host { "Set up the ride" } else { "Ride" }.into(),
                confirm: Some(ride),
                ..Row::default()
            },
            Row {
                label: "Route".into(),
                confirm: Some(if self.no_routes() {
                    Activate::Disabled
                } else {
                    Activate::Open(Page::PlaceRoutes)
                }),
                ..Row::default()
            },
            Row {
                label: "With".into(),
                left: step("prev").filter(|_| !one),
                right: step("next").filter(|_| !one),
                confirm: Some(match step("next") {
                    Some(l) if !one => Activate::Command(l),
                    _ => Activate::Disabled,
                }),
                ..Row::default()
            },
        ]
    }

    /// Nothing to choose under *Route*, and nothing chosen.
    fn no_routes(&self) -> bool {
        self.chosen.as_ref().is_some_and(|c| c.route.is_none()) && self.routes().is_empty()
    }

    /// The card's title: the place.
    pub fn card_title(&self) -> String {
        self.chosen
            .as_ref()
            .map_or_else(|| "Place".into(), |c| cut(&c.place.name, 40))
    }

    /// The line under the list's title; `globe`: it is beside the list (a
    /// narrow window has no room for it).
    pub fn status(&self, globe: bool) -> String {
        if self.offline {
            "Offline: what this device keeps, and the test route.".into()
        } else if !self.places.listed {
            "Asking for the map ...".into()
        } else if !globe {
            "Choose a place, or search one.".into()
        } else {
            "Choose a place, or press one on the globe.".into()
        }
    }

    /// The facts of the card.
    pub fn card(&self) -> Vec<String> {
        let (Some(c), Some(pick)) = (&self.chosen, self.card_pick()) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if !c.place.detail.is_empty() {
            out.push(fact("Place", &c.place.detail));
        }
        match &c.route {
            None => {
                let start = match &pick.place {
                    PickPlace::Built { road: Some(r), .. } => road_label(r, self.units()),
                    _ => lat_lon_label(pick.lat, pick.lon),
                };
                out.push(fact("Start", &start));
                out.push(fact("Ride", "a free ride, any road"));
            }
            Some(r) => {
                out.push(fact("Route", &r.shown()));
                out.push(fact("Length", &r.size(self.units())));
                let away = distance_label(r.away_km, self.units());
                let own = if r.is_own() { ", your GPX file" } else { "" };
                out.push(fact("Start", &format!("{away} away{own}")));
            }
        }
        if let (With::Others, Some(room)) = (c.with, self.room()) {
            out.push(fact("Room", &room.value(self.units())));
        }
        out
    }

    /// This card with the route of a row of its page, for the facts beside
    /// the page.
    pub fn with_route_of(&self, row: Option<&Row>) -> Self {
        let mut out = self.clone();
        let line = match row.and_then(|r| r.confirm.as_ref()) {
            Some(Activate::CommandBack(l)) => l.strip_prefix(ROUTE_COMMAND).unwrap_or_default(),
            _ => return out,
        };
        let route = self.routes().into_iter().find(|r| r.key() == line.trim());
        if let Some(c) = out.chosen.as_mut() {
            c.route = route;
        }
        out
    }

    /// The line under the routes' title. A free ride reads the roads round
    /// its start, a route all of its map's.
    pub fn routes_status(&self) -> String {
        format!(
            "near {}. A route loads all roads of its map.",
            self.card_title()
        )
    }

    /// How a row is drawn.
    pub fn look(&self, row: &Row) -> RowLook {
        let l = |icon, second: String| RowLook {
            icon: Some(icon),
            second: cut(&second, SECOND_CHARS),
            ..RowLook::default()
        };
        match &row.confirm {
            Some(Activate::RunOpen(line, Page::PlaceCard)) => {
                let Some(p) = place_of(line).map(|at| self.known_at(at)) else {
                    return RowLook::default();
                };
                match self.rideable(&p) {
                    Ok(()) if p.detail == "recent" => l(RowIcon::Pin, "one of your last".into()),
                    Ok(()) => l(RowIcon::Pin, p.detail),
                    Err(why) => RowLook {
                        grey: true,
                        ..l(RowIcon::Pin, why.into())
                    },
                }
            }
            Some(Activate::Open(Page::PlacesMore)) => {
                l(RowIcon::More, "last, featured, near".into())
            }
            Some(Activate::Open(Page::OfflineArea)) => {
                let what = if self.offline {
                    "what is on this device"
                } else {
                    "an area on the globe"
                };
                l(RowIcon::Download, what.into())
            }
            Some(Activate::Open(Page::PlaceRoutes)) => l(RowIcon::Route, self.route_says()),
            Some(Activate::Run(line)) if line == TEST_ROUTE => {
                l(RowIcon::Again, "built in, needs no network".into())
            }
            Some(Activate::Command(line)) if line == super::places::TYPE_COMMAND => l(
                RowIcon::Search,
                if self.places.typing.is_some() {
                    "Enter keeps it, Esc clears it"
                } else {
                    "a place by its name"
                }
                .into(),
            ),
            Some(Activate::Command(line)) if line == REFRESH_COMMAND => {
                l(RowIcon::Again, "the map server is silent".into())
            }
            Some(Activate::CommandBack(line)) => {
                let key = line.split_whitespace().nth(1).unwrap_or_default();
                let now = self.chosen.as_ref().and_then(|c| c.route.as_ref());
                let mark = now.map_or("none".into(), RouteHere::key) == key;
                match self.routes().iter().find(|r| r.key() == key) {
                    None => RowLook {
                        mark,
                        ..l(RowIcon::Globe, "a free ride, any road".into())
                    },
                    Some(r) => RowLook {
                        mark,
                        ..l(RowIcon::Route, r.says(self.units()))
                    },
                }
            }
            _ if row.label == "Ride" || row.label == "Set up the ride" => self.ride_look(),
            _ if row.label == "Route" => RowLook {
                grey: true,
                ..l(RowIcon::Route, self.route_says())
            },
            _ if row.label == "With" => l(RowIcon::People, self.with_says()),
            _ => RowLook::default(),
        }
    }

    /// The place the list shows at `at`, with what it is.
    fn known_at(&self, at: Place) -> Place {
        self.places
            .results
            .iter()
            .filter(|_| !self.places.query.trim().is_empty())
            .cloned()
            .chain(self.first_places())
            .chain(self.more_places())
            .find(|p| distance_km((p.lat, p.lon), (at.lat, at.lon)) < 0.01)
            .unwrap_or(at)
    }

    fn ride_look(&self) -> RowLook {
        let with = self.chosen.as_ref().map(|c| c.with).unwrap_or_default();
        let route = self.chosen.as_ref().and_then(|c| c.route.as_ref());
        let second = match (self.ride_now(), with, route) {
            (Err(why), ..) => why.into(),
            (Ok(()), With::Host, _) => "others join you".into(),
            (Ok(()), With::Others, _) => "with the others".into(),
            (Ok(()), With::Alone, None) => "a free ride, alone".into(),
            (Ok(()), With::Alone, Some(r)) => {
                let n = r.shown();
                let all = format!("{n}, alone");
                if all.chars().count() <= SECOND_CHARS {
                    all
                } else {
                    n
                }
            }
        };
        RowLook {
            icon: Some(if with == With::Host {
                RowIcon::Host
            } else {
                RowIcon::Bike
            }),
            second: cut(&second, SECOND_CHARS),
            mark: self.ride_now().is_ok(),
            grey: self.ride_now().is_err(),
        }
    }

    fn route_says(&self) -> String {
        if let Some(r) = self.chosen.as_ref().and_then(|c| c.route.as_ref()) {
            return r.shown();
        }
        match self.routes().len() {
            0 if !self.places.listed && !self.offline => "asking for the map ...".into(),
            0 => "No routes here yet".into(),
            1 => "none (1 near here)".into(),
            n => format!("none ({n} near here)"),
        }
    }

    fn with_says(&self) -> String {
        match (self.chosen.as_ref().map(|c| c.with), self.room()) {
            (Some(With::Others), Some(r)) => match r.riders {
                Some(1) => format!("{}, 1 rider", r.name),
                Some(n) if n > 0 => format!("{}, {n} riders", r.name),
                _ => r.name,
            },
            (Some(With::Others), None) => self.room_gone().into(),
            (Some(With::Host), _) => "host a ride here".into(),
            (_, Some(r)) => format!("alone (or {})", cut(&r.name, 14)),
            _ => "alone".into(),
        }
    }

    /// The page beside a row that is no place: what it is for.
    pub fn about(&self, row: Option<&Row>) -> (String, Vec<String>) {
        let (title, text): (&str, &str) = match row.and_then(|r| r.confirm.as_ref()) {
            Some(Activate::Command(l)) if l == super::places::TYPE_COMMAND => {
                ("Search", "Type the name of a town, a village or a pass.")
            }
            Some(Activate::Open(Page::PlacesMore)) => (
                "More places",
                "Your last places, the featured ones, and places near your last start.",
            ),
            Some(Activate::Open(Page::OfflineArea)) => (
                "Download for offline",
                "Keep an area's files on this device. Without a network only places ridden here before can be ridden.",
            ),
            Some(Activate::Run(_)) => (
                "Test route",
                "A short made-up route in the app itself. It works everywhere.",
            ),
            Some(Activate::Command(_)) => (
                "Try again",
                "The map server did not answer. Places ridden here before may still be on this device.",
            ),
            _ => (
                "Where to ride",
                "Choose a place, or press any point on the globe.",
            ),
        };
        (title.into(), vec![text.into()])
    }
}

/// Offline, a place or route whose files are not all kept.
const NOT_HERE: &str = "not on this device";

/// The routes page's first row.
pub const NO_ROUTE: &str = "No route";

/// The row of a place: it opens the card.
fn place_row(p: &Place) -> Row {
    Row {
        label: cut(&p.name, LABEL_CHARS),
        confirm: Some(Activate::RunOpen(card_line(p), Page::PlaceCard)),
        ..Row::default()
    }
}

/// `place.card "NAME" LAT LON`.
pub fn card_line(p: &Place) -> String {
    format!(
        "{CARD_COMMAND} \"{}\" {:.5} {:.5}",
        super::places::clean_name(&p.name).replace('\\', ""),
        p.lat,
        p.lon
    )
}

/// The place a [`card_line`] names.
pub fn place_of(line: &str) -> Option<Place> {
    let rest = line.strip_prefix(CARD_COMMAND)?.trim_start();
    let (name, at) = rest.strip_prefix('"')?.rsplit_once('"')?;
    let mut n = at.split_whitespace().map(str::parse::<f64>);
    Some(Place::new(name, "", n.next()?.ok()?, n.next()?.ok()?))
}

/// The place a row of the list opens.
pub fn row_place(row: &Row) -> Option<Place> {
    match &row.confirm {
        Some(Activate::RunOpen(l, Page::PlaceCard)) => place_of(l),
        _ => None,
    }
}

/// Whether `page` is one of the room's *Where to ride* pages.
pub fn is_page(page: Page) -> bool {
    matches!(
        page,
        Page::Worlds | Page::PlacesMore | Page::PlaceCard | Page::PlaceRoutes
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_worldstore::world_list::{ListedRoute, ListedWorld};

    /// In the middle of the map below.
    const HERE: (f64, f64) = (48.80, 8.30);

    fn map(routes: &[(&str, f64, f64)]) -> ListedWorld {
        let root = r#"{"signed": {"format": 1, "version": "2026.12.18", "created_unix_s": 1, "source": "t",
            "zones": [{"zone": "32N", "easting0": 454000, "northing0": 5414000,
              "name": "Musterland", "origin": [48.877, 8.373],
              "tile_size_m": 1000, "samples": 101,
              "blocks": ["32N/432/5392/16", "32N/448/5392/16", "32N/432/5408/16", "32N/448/5408/16"]}],
            "manifests": []}}"#;
        let mut w = ocw_worldstore::world_list::worlds_of_root(
            "https://h.invalid/worlds/grid/v1/root.json",
            root.as_bytes(),
        )
        .unwrap()
        .remove(0);
        w.routes = routes
            .iter()
            .map(|&(name, north_km, length_km)| ListedRoute {
                name: name.into(),
                length_km: Some(length_km),
                climb_m: Some(120.0),
                start: Some((HERE.0 + north_km / 111.2, HERE.1)),
                ..Default::default()
            })
            .collect();
        w
    }

    fn own(name: &str, north_km: f64) -> Arc<OwnRoute> {
        let lat = HERE.0 + north_km / 111.2;
        Arc::new(OwnRoute {
            name: name.into(),
            path: format!("/routes/{name}.gpx"),
            points: Arc::new(vec![[lat, HERE.1, 200.0], [lat + 0.05, HERE.1, 260.0]]),
            km: 5.6,
            climb_m: None,
        })
    }

    fn info(routes: &[(&str, f64, f64)], files: Vec<Arc<OwnRoute>>) -> WhereInfo {
        WhereInfo {
            places: PlacesInfo {
                worlds: vec![map(routes)],
                listed: true,
                ..Default::default()
            },
            chosen: Some(Chosen::new(Place::new(
                "Musterstadt",
                "town",
                HERE.0,
                HERE.1,
            ))),
            own: files,
            can_host: true,
            ..Default::default()
        }
    }

    fn second(i: &WhereInfo, page: Page, label: &str) -> String {
        let row = i.rows(page).into_iter().find(|r| r.label == label);
        i.look(&row.unwrap_or_else(|| panic!("no row {label}")))
            .second
    }

    /// The map's routes within 25 km, nearest first, then the rider's own
    /// files; the first row takes the route off again.
    #[test]
    fn the_routes_nearest_first_then_the_riders_own() {
        let i = info(
            &[
                ("Fernweg", 9.0, 40.0),
                ("Hausrunde", 1.0, 12.0),
                ("Zu weit", 26.0, 8.0),
            ],
            vec![own("Abendrunde", 0.1), own("Ganz woanders", 30.0)],
        );
        let rows = i.rows(Page::PlaceRoutes);
        let names: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(names, [NO_ROUTE, "Hausrunde", "Fernweg", "Abendrunde"]);
        assert_eq!(
            second(&i, Page::PlaceRoutes, "Hausrunde"),
            "12 km, +120 m, 1000 m off"
        );
        assert_eq!(
            second(&i, Page::PlaceRoutes, "Abendrunde"),
            "your GPX, 6 km"
        );
        assert_eq!(second(&i, Page::PlaceCard, "Route"), "none (3 near here)");
        for r in &rows {
            assert!(i.look(r).second.chars().count() <= SECOND_CHARS, "{r:?}");
        }
    }

    /// Pressed at once it is a free ride; a chosen route is on the card and
    /// takes the public room away, which is a free ride's.
    #[test]
    fn a_free_ride_until_a_route_is_chosen() {
        let mut i = info(&[("Hausrunde", 1.0, 12.0)], Vec::new());
        assert_eq!(i.ride_now(), Ok(()));
        assert_eq!(second(&i, Page::PlaceCard, "Ride"), "a free ride, alone");
        let r = i.routes().remove(0);
        // The facts beside the list are those of the row's route.
        let row = i.rows(Page::PlaceRoutes).remove(1);
        assert_eq!(
            i.with_route_of(Some(&row)).chosen.unwrap().route.as_ref(),
            Some(&r)
        );
        assert_eq!(i.chosen.as_ref().unwrap().route, None);
        i.chosen.as_mut().unwrap().route = Some(r);
        assert_eq!(i.ride_now(), Ok(()));
        assert_eq!(second(&i, Page::PlaceCard, "Ride"), "Hausrunde, alone");
        assert_eq!(i.withs(), [With::Alone, With::Host]);
    }

    /// A long own file's line loses its climb, not half of it.
    #[test]
    fn a_long_files_line_is_not_cut() {
        let mut f = (*own("Fernfahrt", 0.1)).clone();
        (f.km, f.climb_m) = (9572.0, Some(43_680.0));
        let i = info(&[], vec![Arc::new(f)]);
        assert_eq!(
            second(&i, Page::PlaceRoutes, "Fernfahrt"),
            "your GPX, 9572 km"
        );
    }

    /// The Black Forest's case: the row says so and opens nothing.
    #[test]
    fn a_place_without_routes_says_so() {
        let i = info(&[], Vec::new());
        assert_eq!(second(&i, Page::PlaceCard, "Route"), "No routes here yet");
        let rows = i.rows(Page::PlaceCard);
        assert_eq!(rows[1].confirm, Some(Activate::Disabled));
    }

    /// Offline only what opens from this device rides, and the list has the
    /// test route.
    #[test]
    fn offline_only_what_is_here() {
        let mut i = info(&[("Hausrunde", 1.0, 12.0)], Vec::new());
        i.offline = true;
        let asks = i.asks();
        assert_eq!((asks[0].at, asks[0].route), (HERE, false));
        assert_eq!(i.ride_now(), Err("looking on this device ..."));
        let mut here = HashMap::from([(asks[0].key.clone(), false)]);
        i.here = Arc::new(here.clone());
        assert_eq!(i.ride_now(), Err(NOT_HERE));
        here.insert(asks[0].key.clone(), true);
        i.here = Arc::new(here.clone());
        assert_eq!(i.ride_now(), Ok(()));
        // The route needs more than the place does.
        let r = i.routes().remove(0);
        i.chosen.as_mut().unwrap().route = Some(r);
        assert_eq!(i.ride_now(), Err("looking on this device ..."));
        let of_route = i.asks().pop().unwrap();
        assert!(of_route.route);
        for (kept, want) in [(false, Err(NOT_HERE)), (true, Ok(()))] {
            here.insert(of_route.key.clone(), kept);
            i.here = Arc::new(here.clone());
            assert_eq!(i.ride_now(), want);
        }
        let rows = i.rows(Page::Worlds);
        let test = rows.iter().find(|r| r.label == "Test route").unwrap();
        assert_eq!(test.confirm, Some(Activate::Run(TEST_ROUTE.into())));
        assert!(rows.iter().all(|r| row_place(r).is_none()), "{rows:?}");
        assert!(i.status(true).starts_with("Offline"));
        i.offline = false;
        assert!(i.asks().is_empty());
        assert!(i.status(true).contains("globe") && !i.status(false).contains("globe"));
    }

    /// A place's line keeps its name and place, whatever the name holds.
    #[test]
    fn a_places_line_reads_back() {
        let p = Place::new("Bad \"Fiktiv\" \\ Süd", "", 48.7, -8.2);
        let back = place_of(&card_line(&p)).unwrap();
        assert!(back.name.contains("Fiktiv"), "{back:?}");
        assert_eq!((back.lat, back.lon), (48.7, -8.2));
        assert_eq!(place_of("place.card Musterstadt 1 2"), None);
    }
}
