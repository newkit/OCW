//! World → *Where to ride* (spec 4.7.5 W4 (c), stage E6; 3.2.1 *World
//! menu*), the same in both apps: a ride starts at a **place**, not in a
//! world. The page's first rows are the search over the streamed map's
//! places (the E4 name index, `ocw_world::grid::names`, plus the area
//! index's names), today's regions as **featured places**, the **recent
//! places** (setting `world.recent_places`), the places **near me** and
//! *About this place*, after a globe pick's rows ([`super::streamed`]),
//! and last *Download for offline* ([`super::offline_area`]).
//!
//! **One world** (4.7.5 *Only one world*, stage E6 part 2): the page
//! lists no worlds – not the server's, not this computer's packages, no
//! test routes (O2: developers open them with `--world` / `--route`); a
//! place's row names the place only (a featured place its region as a
//! hint), never the world it lies in.
//!
//! A place's row rides from there: `place.go "NAME" LAT LON` (asked
//! first: *Change the ride?*) – the app locates the point in the listed
//! worlds as a globe pick does, remembers the place and rides
//! `world.open SPEC --start X,Z`, a free ride from the road nearest it. A
//! place outside every built area is listed dimmed, "not built yet".

use ocw_render::hud::Units;
use std::sync::Arc;

use ocw_world::area_index::{AreaIndex, sort_key};
use ocw_world::grid::names::{NameIndex, NamedPlace};
use ocw_world::places::PlaceKind;
use ocw_worldstore::world_list::ListedWorld;

use super::pages::{Activate, Page, Row, info_row, open_row, short_label};
use super::rooms::{RoomsNow, fitting};
use super::streamed::{PickPlace, StartPick, lat_lon_label};

/// `place.go "NAME" LAT LON`: ride from the road nearest the place.
pub const GO_COMMAND: &str = "place.go";
/// `place.type`: type into the search row.
pub const TYPE_COMMAND: &str = "place.type";
/// `place.search TEXT`: search without typing (phones, tests).
pub const SEARCH_COMMAND: &str = "place.search";
/// The search row's label.
pub const SEARCH: &str = "Search places";
/// The rows that open the featured, recent and near pages.
pub const FEATURED: &str = "Featured places";
pub const RECENT: &str = "Recent places";
pub const NEAR_ME: &str = "Near me";
/// The row that opens *About this place*.
pub const ABOUT: &str = "About this place";
/// The setting with the recent places (`NAME|LAT|LON;…`, newest first).
pub const RECENT_KEY: &str = "world.recent_places";
/// At most this many recent places are kept.
pub const MAX_RECENT: usize = 5;
/// At most this many search results are listed.
pub const MAX_RESULTS: usize = 6;
/// Places within this distance of the rider are *near me* (km).
pub const NEAR_KM: f64 = 25.0;
/// At most this many places are listed near the rider.
pub const MAX_NEAR: usize = 8;

/// A place to ride from.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub name: String,
    /// What it is ("town", "district", "Black Forest north").
    pub detail: String,
    pub lat: f64,
    pub lon: f64,
}

impl Place {
    pub fn new(name: &str, detail: &str, lat: f64, lon: f64) -> Self {
        Self {
            name: name.into(),
            detail: detail.into(),
            lat,
            lon,
        }
    }
}

/// Today's ready-made regions as featured places (W4 (c)): one place in
/// each, where its rides usually start. Feldberg of the plan lies south
/// of the built Black Forest north, so its place is Baden-Baden until the
/// south is built.
pub fn featured() -> Vec<Place> {
    vec![
        Place::new("Baden-Baden", "Black Forest north", 48.7606, 8.2398),
        Place::new("Teide", "Tenerife", 28.2724, -16.6425),
        Place::new("Vaduz", "Liechtenstein", 47.1410, 9.5209),
        Place::new("Andorra la Vella", "Andorra", 42.5063, 1.5218),
    ]
}

/// A place kind for people.
pub fn kind_label(k: PlaceKind) -> &'static str {
    match k {
        PlaceKind::City => "city",
        PlaceKind::Town => "town",
        PlaceKind::Village => "village",
        PlaceKind::Hamlet => "hamlet",
        PlaceKind::Suburb => "suburb",
        PlaceKind::Neighbourhood => "neighbourhood",
        PlaceKind::Locality => "locality",
        PlaceKind::IsolatedDwelling => "farm",
        PlaceKind::Unknown => "place",
    }
}

fn of_named(p: &NamedPlace) -> Place {
    Place::new(&p.name, kind_label(p.kind), p.lat, p.lon)
}

/// Great-circle distance (km).
pub fn distance_km(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (la1, la2) = (a.0.to_radians(), b.0.to_radians());
    let dla = la2 - la1;
    let dlo = (b.1 - a.1).to_radians();
    let h = (dla / 2.0).sin().powi(2) + la1.cos() * la2.cos() * (dlo / 2.0).sin().powi(2);
    2.0 * 6371.0 * h.sqrt().min(1.0).asin()
}

/// The recent places of the setting's text (`NAME|LAT|LON;…`; `none` or
/// anything unreadable: none).
pub fn parse_recent(text: &str) -> Vec<Place> {
    text.split(';')
        .filter_map(|e| {
            let mut it = e.split('|');
            let name = it.next()?.trim();
            let lat: f64 = it.next()?.trim().parse().ok()?;
            let lon: f64 = it.next()?.trim().parse().ok()?;
            let ok = !name.is_empty()
                && name != "none"
                && (-90.0..=90.0).contains(&lat)
                && (-180.0..=180.0).contains(&lon);
            ok.then(|| Place::new(name, "recent", lat, lon))
        })
        .take(MAX_RECENT)
        .collect()
}

/// The setting's text of `recent` (`none` when empty); always within the
/// setting's length ([`crate::settings::MAX_TEXT_LEN`]).
pub fn format_recent(recent: &[Place]) -> String {
    let mut out = String::new();
    for p in recent.iter().take(MAX_RECENT) {
        let name: String = clean_name(&p.name).chars().take(32).collect();
        let entry = format!("{name}|{:.4}|{:.4}", p.lat, p.lon);
        let len = out.chars().count() + entry.chars().count() + 1;
        if len > crate::settings::MAX_TEXT_LEN {
            break;
        }
        if !out.is_empty() {
            out.push(';');
        }
        out.push_str(&entry);
    }
    if out.is_empty() { "none".into() } else { out }
}

/// A name without the characters the setting and the console line use.
pub fn clean_name(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '|' | ';' | '"') && !c.is_control())
        .collect::<String>()
        .trim()
        .to_owned()
}

/// `recent` with `p` first (the same place – its name within 500 m –
/// moved to the front, not twice), at most [`MAX_RECENT`].
pub fn remember(recent: &[Place], p: &Place) -> Vec<Place> {
    let mut out = vec![Place::new(&clean_name(&p.name), "recent", p.lat, p.lon)];
    out.extend(
        recent
            .iter()
            .filter(|r| {
                !(sort_key(&r.name) == sort_key(&p.name)
                    && distance_km((r.lat, r.lon), (p.lat, p.lon)) < 0.5)
            })
            .cloned(),
    );
    out.truncate(MAX_RECENT);
    out
}

/// How well `name` answers `q` (both [`sort_key`]ed): 0 starts with it,
/// 1 a word starts with it, 2 contains it; `None`: no match.
fn match_score(name: &str, q: &str) -> Option<u8> {
    if name.starts_with(q) {
        Some(0)
    } else if name
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| w.starts_with(q))
    {
        Some(1)
    } else if name.contains(q) {
        Some(2)
    } else {
        None
    }
}

/// The places of the streamed map's name files and the areas of the
/// area index answering `query` (case and accents ignored): best match
/// first, then the bigger place; the same name within 2 km once; at most
/// [`MAX_RESULTS`].
pub fn search(indices: &[Arc<NameIndex>], areas: Option<&AreaIndex>, query: &str) -> Vec<Place> {
    let q = sort_key(query.trim());
    if q.chars().count() < 2 {
        return Vec::new();
    }
    let mut found: Vec<((u8, u8, i64), Place)> = Vec::new();
    for f in indices {
        for p in &f.places {
            if let Some(s) = match_score(&sort_key(&p.name), &q) {
                let pop = -(i64::from(p.population.unwrap_or(0)));
                found.push(((s, p.rank, pop), of_named(p)));
            }
        }
    }
    if let Some(ix) = areas {
        for a in ix.search(&q) {
            let Some(b) = a.bbox() else { continue };
            let s = match_score(&sort_key(&a.name), &q)
                .or_else(|| {
                    a.name_en
                        .as_deref()
                        .and_then(|e| match_score(&sort_key(e), &q))
                })
                .unwrap_or(2);
            let detail = if a.is_country() { "country" } else { "area" };
            // After the places of the same score: a town before its
            // district.
            found.push((
                (s, 200 + a.level, 0),
                Place::new(
                    &a.display_name(),
                    detail,
                    (b[0] + b[2]) / 2.0,
                    (b[1] + b[3]) / 2.0,
                ),
            ));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
    let mut out: Vec<Place> = Vec::new();
    for (_, p) in found {
        let twice = out
            .iter()
            .any(|o| o.name == p.name && distance_km((o.lat, o.lon), (p.lat, p.lon)) < 2.0);
        if !twice {
            out.push(p);
        }
        if out.len() >= MAX_RESULTS {
            break;
        }
    }
    out
}

/// The places within [`NEAR_KM`] of (lat, lon), nearest first (km), at
/// most [`MAX_NEAR`].
pub fn near(indices: &[Arc<NameIndex>], lat: f64, lon: f64) -> Vec<(Place, f64)> {
    let mut v: Vec<(Place, f64)> = indices
        .iter()
        .flat_map(|f| f.places.iter())
        .map(|p| (of_named(p), distance_km((lat, lon), (p.lat, p.lon))))
        .filter(|(_, d)| *d <= NEAR_KM)
        .collect();
    v.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.name.cmp(&b.0.name)));
    v.dedup_by(|a, b| a.0.name == b.0.name && (a.1 - b.1).abs() < 2.0);
    v.truncate(MAX_NEAR);
    v
}

/// The place that names where (lat, lon) is: the nearest village or
/// bigger within 10 km, else the nearest place within 5 km (km away).
pub fn place_at(indices: &[Arc<NameIndex>], lat: f64, lon: f64) -> Option<(Place, f64)> {
    let all = || {
        indices
            .iter()
            .flat_map(|f| f.places.iter())
            .map(|p| (p, distance_km((lat, lon), (p.lat, p.lon))))
    };
    let best = |max: f64, big: bool| {
        all()
            .filter(|(p, d)| {
                *d <= max
                    && (!big
                        || matches!(
                            p.kind,
                            PlaceKind::City | PlaceKind::Town | PlaceKind::Village
                        ))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(p, d)| (of_named(p), d))
    };
    best(10.0, true).or_else(|| best(5.0, false))
}

/// "2.1 km" / "800 m".
pub fn distance_label(km: f64, units: Units) -> String {
    if units == Units::Imperial {
        let m = km * 1000.0;
        return if km < 10.0 {
            units.near_text(m)
        } else {
            units.distance_text(m, 0)
        };
    }
    if km < 1.0 {
        format!("{:.0} m", (km * 1000.0 / 10.0).round() * 10.0)
    } else if km < 10.0 {
        format!("{km:.1} km")
    } else {
        format!("{km:.0} km")
    }
}

/// The line that rides from `p`: `place.go "NAME" LAT LON`.
pub fn go_line(p: &Place) -> String {
    format!(
        "{GO_COMMAND} \"{}\" {:.5} {:.5}",
        clean_name(&p.name),
        p.lat,
        p.lon
    )
}

/// The line that rides from `p` in the server's room `room`.
pub fn go_line_with(p: &Place, room: &str) -> String {
    format!("{} --room {room}", go_line(p))
}

/// What the page knows to list places.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlacesInfo {
    /// The units of the distances.
    pub units: ocw_render::hud::Units,
    /// The search text (empty: no search).
    pub query: String,
    /// The search row's value while typing (with the cursor).
    pub typing: Option<String>,
    pub results: Vec<Place>,
    pub recent: Vec<Place>,
    /// Places near the rider with their distance (km).
    pub near: Vec<(Place, f64)>,
    /// Where the rider is (`None`: not on the map, a test route).
    pub here: Option<(f64, f64)>,
    /// The listed worlds a place is located in, and whether the list is
    /// there at all.
    pub worlds: Vec<ListedWorld>,
    pub listed: bool,
    /// The server's rooms (a place near one offers it).
    pub rooms: RoomsNow,
    /// Name files still coming (the search may find more).
    pub loading: bool,
    pub about: AboutPlace,
}

/// *About this place* (W4): where the rider is, what it is called, the
/// area path, local time and the map's version (no region: one world,
/// 4.7.5 E6 part 2).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AboutPlace {
    /// The units of the distances.
    pub units: ocw_render::hud::Units,
    pub position: Option<(f64, f64)>,
    /// The named place there and how far.
    pub place: Option<(String, f64)>,
    /// "Germany › Baden-Württemberg › Landkreis Rastatt".
    pub area_path: Option<String>,
    /// "14:05 CET (Europe/Berlin)".
    pub local_time: Option<String>,
    /// The map's version there.
    pub version: Option<String>,
    /// The tiles' data and their licences.
    pub sources: Vec<String>,
}

/// Why a place cannot be ridden from: not built, or the built map's list
/// not here yet.
pub const NOT_BUILT: &str = "not built yet";
pub const NOT_LOADED: &str = "map not loaded";

/// A place's row: rides from there when it lies in what is built, else
/// dimmed with why. The value is `value` only (what the place is, its
/// distance, a featured place's region) – never the world it lies in
/// (4.7.5 *Only one world*).
pub fn place_row(info: &PlacesInfo, p: &Place, value: Option<String>) -> Row {
    let pick = StartPick::at(&info.worlds, info.listed, p.lat, p.lon);
    let (why, confirm) = match &pick.place {
        PickPlace::Built { .. } => (None, Some(Activate::Ask(go_line(p)))),
        PickPlace::NoRoad { .. } => (Some("no road near"), Some(Activate::Disabled)),
        PickPlace::NotBuilt => (Some(NOT_BUILT), Some(Activate::Disabled)),
        PickPlace::Unknown => (Some(NOT_LOADED), Some(Activate::Disabled)),
    };
    let value = match (value, why) {
        (Some(v), None) => Some(v),
        (Some(v), Some(w)) => Some(format!("{v} - {w}")),
        (None, w) => w.map(str::to_owned),
    };
    Row {
        label: short_label(&p.name, 28),
        value: value.map(|v| short_label(&v, 32)),
        left: None,
        right: None,
        confirm,
    }
}

/// A place's rows: with a room of the server open there, *NAME, with
/// others* (the room, its riders and distance) before the place's own row,
/// *NAME, alone*; else its row only.
pub fn place_rows(info: &PlacesInfo, p: &Place, value: Option<String>) -> Vec<Row> {
    let pick = StartPick::at(&info.worlds, info.listed, p.lat, p.lon);
    let mut alone = place_row(info, p, value);
    let PickPlace::Built { spec, .. } = &pick.place else {
        return vec![alone];
    };
    let Some(room) = fitting(&info.rooms, spec, p.lat, p.lon) else {
        return vec![alone];
    };
    let name = short_label(&p.name, 17);
    alone.label = format!("{name}, alone");
    let with = Row {
        label: format!("{name}, with others"),
        value: Some(room.value(info.rooms.units)),
        left: None,
        right: None,
        confirm: Some(Activate::Ask(go_line_with(p, &room.id))),
    };
    vec![with, alone]
}

/// The rows of *Where to ride* (after a globe pick's): the search (and
/// its results), the featured, recent and near pages, *About this place*
/// and *Download for offline* (4.7.5 O1) – no worlds (O2).
pub fn where_rows(info: &PlacesInfo) -> Vec<Row> {
    let mut out = vec![Row {
        label: SEARCH.into(),
        value: Some(match &info.typing {
            Some(t) => t.clone(),
            None if info.query.is_empty() => "type a place".into(),
            None => short_label(&info.query, 24),
        }),
        left: None,
        right: None,
        confirm: Some(Activate::Command(TYPE_COMMAND.into())),
    }];
    if !info.query.trim().is_empty() {
        if info.results.is_empty() {
            out.push(info_row(
                "No place found",
                Some(if info.loading {
                    "names loading ...".into()
                } else {
                    short_label(&info.query, 24)
                }),
            ));
        }
        out.extend(
            info.results
                .iter()
                .flat_map(|p| place_rows(info, p, Some(p.detail.clone()))),
        );
    }
    out.push(open_row(
        FEATURED,
        Some(featured().len().to_string()),
        Page::PlacesFeatured,
    ));
    out.push(open_row(
        RECENT,
        Some(info.recent.len().to_string()),
        Page::PlacesRecent,
    ));
    out.push(open_row(
        NEAR_ME,
        Some(match info.here {
            Some(_) => info.near.len().to_string(),
            None => "-".into(),
        }),
        Page::PlacesNear,
    ));
    out.push(open_row(
        ABOUT,
        Some(match &info.about.place {
            Some((n, _)) => short_label(n, 22),
            None => "-".into(),
        }),
        Page::PlaceInfo,
    ));
    out.push(open_row(
        super::offline_area::ENTRY,
        Some("an area on the globe".into()),
        Page::OfflineArea,
    ));
    out
}

/// *Featured places*: today's regions, one place each – the place's
/// name, its region as a hint.
pub fn featured_rows(info: &PlacesInfo) -> Vec<Row> {
    featured()
        .iter()
        .flat_map(|p| place_rows(info, p, Some(p.detail.clone())))
        .collect()
}

/// *Recent places*: newest first.
pub fn recent_rows(info: &PlacesInfo) -> Vec<Row> {
    if info.recent.is_empty() {
        return vec![info_row(
            "No recent places",
            Some("ride from one first".into()),
        )];
    }
    info.recent
        .iter()
        .flat_map(|p| place_rows(info, p, None))
        .collect()
}

/// *Near me*: the places around the rider, nearest first.
pub fn near_rows(info: &PlacesInfo) -> Vec<Row> {
    if info.here.is_none() {
        return vec![info_row("Not on the map", Some("a test route".into()))];
    }
    if info.near.is_empty() {
        return vec![info_row(
            "No places near",
            Some(if info.loading {
                "names loading ...".into()
            } else {
                format!("within {}", info.units.distance_text(NEAR_KM * 1000.0, 0))
            }),
        )];
    }
    info.near
        .iter()
        .flat_map(|(p, d)| {
            place_rows(
                info,
                p,
                Some(format!("{}, {}", p.detail, distance_label(*d, info.units))),
            )
        })
        .collect()
}

/// *About this place*.
pub fn about_rows(a: &AboutPlace) -> Vec<Row> {
    let dash = || Some("-".to_string());
    let mut out = vec![
        info_row(
            "Place",
            a.place
                .as_ref()
                .map(|(n, d)| {
                    if *d < 0.5 {
                        short_label(n, 30)
                    } else {
                        format!(
                            "{}, {} away",
                            short_label(n, 22),
                            distance_label(*d, a.units)
                        )
                    }
                })
                .or_else(dash),
        ),
        info_row(
            "Area",
            a.area_path
                .as_ref()
                .map(|p| short_label(p, 40))
                .or_else(dash),
        ),
        info_row(
            "Position",
            a.position
                .map(|(la, lo)| lat_lon_label(la, lo))
                .or_else(dash),
        ),
        info_row("Local time", a.local_time.clone().or_else(dash)),
        info_row(
            "Earth version",
            a.version.as_ref().map(|v| short_label(v, 30)).or_else(dash),
        ),
    ];
    for s in &a.sources {
        out.push(info_row("Data", Some(short_label(s, 40))));
    }
    out
}

/// The page's note for *Where to ride*.
pub fn note() -> &'static str {
    "A ride starts at a place: search one, take a featured or recent place, or pick a point on the globe (Tab/Y). A place outside what is built is shown dimmed."
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::grid::names::NameLevel;
    use ocw_world::grid::root::Square;

    fn index(places: &[(&str, PlaceKind, u8, u32, f64, f64)]) -> Arc<NameIndex> {
        Arc::new(NameIndex {
            square: Square {
                zone: ocw_world::geo::UtmZone::new(32, false).unwrap(),
                e_km: 448,
                n_km: 5376,
            },
            level: NameLevel::Places,
            places: places
                .iter()
                .map(|&(name, kind, rank, pop, lat, lon)| NamedPlace {
                    kind,
                    rank,
                    population: (pop > 0).then_some(pop),
                    lat,
                    lon,
                    name: name.into(),
                })
                .collect(),
            roads: Vec::new(),
        })
    }

    fn bf_zone() -> ListedWorld {
        let root = r#"{"signed": {"format": 1, "version": "2026.12.18", "created_unix_s": 1, "source": "t",
            "zones": [{"zone": "32N", "easting0": 454000, "northing0": 5414000,
              "name": "Black Forest (north, Karlsruhe)", "origin": [48.877, 8.373],
              "tile_size_m": 1000, "samples": 101,
              "blocks": ["32N/432/5392/16", "32N/448/5392/16", "32N/432/5408/16", "32N/448/5408/16"]}],
            "manifests": []}}"#;
        ocw_worldstore::world_list::worlds_of_root(
            "https://h.invalid/worlds/grid/v1/root.json",
            root.as_bytes(),
        )
        .unwrap()
        .remove(0)
    }

    fn files() -> Vec<Arc<NameIndex>> {
        vec![index(&[
            ("Musterstadt", PlaceKind::Town, 2, 40_000, 48.80, 8.30),
            ("Musterdorf", PlaceKind::Village, 3, 900, 48.82, 8.32),
            ("Ober-Musterbach", PlaceKind::Village, 3, 400, 48.84, 8.28),
            ("Bad Fiktiv", PlaceKind::Town, 2, 12_000, 48.70, 8.20),
            ("Zinkhof", PlaceKind::Hamlet, 4, 0, 48.801, 8.301),
        ])]
    }

    /// Spec 4.7.5 E6: the search finds places of the name index (case and
    /// accents ignored), the best match and the bigger place first, a
    /// word inside a name too; fewer than two letters search nothing.
    #[test]
    fn the_search_finds_places_best_first() {
        let f = files();
        let r = search(&f, None, "muster");
        let names: Vec<&str> = r.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Musterstadt", "Musterdorf", "Ober-Musterbach"]);
        assert_eq!(r[0].detail, "town");
        assert_eq!(search(&f, None, "MÜSTERSTADT")[0].name, "Musterstadt");
        assert_eq!(search(&f, None, "fiktiv")[0].name, "Bad Fiktiv");
        assert!(search(&f, None, "m").is_empty());
        assert!(search(&f, None, "atlantis").is_empty());
    }

    /// Near me: nearest first within 25 km; the place that names a point.
    #[test]
    fn near_me_and_the_place_here() {
        let f = files();
        let n = near(&f, 48.8005, 8.3005);
        assert_eq!(n[0].0.name, "Zinkhof");
        assert_eq!(n[1].0.name, "Musterstadt");
        assert!(n.iter().all(|(_, d)| *d <= NEAR_KM));
        assert!(n.windows(2).all(|w| w[0].1 <= w[1].1));
        // The town names the point, not the hamlet beside it.
        let (p, d) = place_at(&f, 48.8005, 8.3005).unwrap();
        assert_eq!(p.name, "Musterstadt");
        assert!(d < 0.1);
        assert!(place_at(&f, 10.0, 10.0).is_none());
        assert_eq!(distance_label(2.13, Units::Metric), "2.1 km");
        assert_eq!(distance_label(0.8, Units::Metric), "800 m");
    }

    /// The recent places round trip through the setting, newest first,
    /// the same place once, at most five, within the setting's length.
    #[test]
    fn recent_places_round_trip() {
        assert!(parse_recent("none").is_empty());
        assert!(parse_recent("garbage|x|y").is_empty());
        let mut r = Vec::new();
        for (i, n) in ["Alpha", "Beta", "Gamma", "Delta", "Epsilon", "Zeta"]
            .iter()
            .enumerate()
        {
            r = remember(&r, &Place::new(n, "town", 47.0 + i as f64 * 0.1, 9.0));
        }
        assert_eq!(r.len(), MAX_RECENT);
        assert_eq!(r[0].name, "Zeta");
        r = remember(&r, &Place::new("Gamma", "town", 47.2001, 9.0));
        assert_eq!(r[0].name, "Gamma");
        assert_eq!(r.iter().filter(|p| p.name == "Gamma").count(), 1);
        let text = format_recent(&r);
        assert!(text.chars().count() <= crate::settings::MAX_TEXT_LEN);
        let back = parse_recent(&text);
        assert_eq!(back.len(), r.len());
        assert_eq!(back[0].name, "Gamma");
        assert!((back[0].lat - 47.2001).abs() < 1e-4);
        // Names never break the text.
        let odd = format_recent(&[Place::new("A|B;\"C\"", "x", 1.0, 2.0)]);
        assert_eq!(parse_recent(&odd)[0].name, "ABC");
        let long: Vec<Place> = (0..5)
            .map(|i| Place::new(&"L".repeat(60), "x", f64::from(i), 0.0))
            .collect();
        assert!(format_recent(&long).chars().count() <= crate::settings::MAX_TEXT_LEN);
    }

    /// Where to ride's rows: the search with its results, the featured
    /// places (inside a listed world: asked and ridden with place.go;
    /// outside: dimmed "not built yet"), the recent and near pages and
    /// About this place.
    #[test]
    fn where_to_ride_rows() {
        let bf = bf_zone();
        let mut info = PlacesInfo {
            worlds: vec![bf],
            listed: true,
            here: Some((48.8005, 8.3005)),
            ..Default::default()
        };
        let r = where_rows(&info);
        assert_eq!(r[0].label, SEARCH);
        assert_eq!(r[0].confirm, Some(Activate::Command(TYPE_COMMAND.into())));
        let labels: Vec<&str> = r.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                SEARCH,
                FEATURED,
                RECENT,
                NEAR_ME,
                ABOUT,
                super::super::offline_area::ENTRY
            ]
        );
        assert_eq!(r[1].value.as_deref(), Some("4"));
        let f = featured_rows(&info);
        let bb = f.iter().find(|r| r.label == "Baden-Baden").unwrap();
        assert!(
            matches!(&bb.confirm, Some(Activate::Ask(l)) if l.starts_with("place.go \"Baden-Baden\" 48.76060 8.23980")),
            "{bb:?}"
        );
        // The place's name, its region only as a hint (no world title).
        assert_eq!(bb.value.as_deref(), Some("Black Forest north"));
        let teide = f.iter().find(|r| r.label == "Teide").unwrap();
        assert_eq!(teide.confirm, Some(Activate::Disabled));
        assert_eq!(teide.value.as_deref(), Some("Tenerife - not built yet"));
        // A search.
        info.query = "muster".into();
        info.results = search(&files(), None, "muster");
        let r = where_rows(&info);
        assert_eq!(r[1].label, "Musterstadt");
        assert_eq!(r[1].value.as_deref(), Some("town"));
        assert!(matches!(r[1].confirm, Some(Activate::Ask(_))));
        info.results.clear();
        info.loading = true;
        assert_eq!(where_rows(&info)[1].label, "No place found");
        // Without the list nothing is rideable.
        info.listed = false;
        info.worlds.clear();
        let f = featured_rows(&info);
        let bb = f.iter().find(|r| r.label == "Baden-Baden").unwrap();
        assert_eq!(bb.confirm, Some(Activate::Disabled));
    }

    /// The recent and near pages, and About this place.
    #[test]
    fn recent_near_and_about_pages() {
        let mut info = PlacesInfo {
            worlds: vec![bf_zone()],
            listed: true,
            ..Default::default()
        };
        assert_eq!(recent_rows(&info)[0].label, "No recent places");
        assert_eq!(near_rows(&info)[0].label, "Not on the map");
        info.recent = vec![Place::new("Musterstadt", "recent", 48.80, 8.30)];
        assert!(matches!(
            recent_rows(&info)[0].confirm,
            Some(Activate::Ask(_))
        ));
        info.here = Some((48.8005, 8.3005));
        info.near = near(&files(), 48.8005, 8.3005);
        let n = near_rows(&info);
        assert_eq!(n[0].label, "Zinkhof");
        assert!(
            n[0].value.as_deref().unwrap().starts_with("hamlet, 70 m"),
            "{:?}",
            n[0]
        );
        let a = AboutPlace {
            units: Units::Metric,
            position: Some((48.8005, 8.3005)),
            place: Some(("Musterstadt".into(), 0.1)),
            area_path: Some("Germany › Baden-Württemberg".into()),
            local_time: Some("14:05 CET (Europe/Berlin)".into()),
            version: Some("2026.12.18".into()),
            sources: vec!["© OpenStreetMap contributors (ODbL)".into()],
        };
        let r = about_rows(&a);
        let labels: Vec<&str> = r.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Place",
                "Area",
                "Position",
                "Local time",
                "Earth version",
                "Data"
            ]
        );
        assert_eq!(r[0].value.as_deref(), Some("Musterstadt"));
        assert_eq!(r[2].value.as_deref(), Some("48.8005 N, 8.3005 E"));
        assert!(
            about_rows(&AboutPlace::default())
                .iter()
                .take(5)
                .all(|r| r.value.as_deref() == Some("-"))
        );
    }
}
