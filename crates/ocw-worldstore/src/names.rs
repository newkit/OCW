//! The name index on the client (spec 4.7.5 E4, 3.2.1 Q1): which name
//! files of the server's grid worlds the globe needs for what it shows,
//! their check against the root and what they say – the places and roads
//! to label, the road nearest a picked start point.
//!
//! **What is fetched:** the files of the squares in view
//! ([`NameView`]); the *places* level (places and major roads) from
//! [`PLACES_BELOW_KM`] down, the *streets* level only close up
//! ([`STREETS_BELOW_KM`]); a picked point asks for both levels of its
//! square ([`NameStore::ask_point`]). Each file is checked by its size and
//! SHA-256 in the root before it is read; at most [`MAX_FILES`] stay in
//! memory (the least recently used go).
//!
//! Sans I/O: the app fetches the URLs [`NameStore::plan`] returns
//! (threads on the desktop, `fetch()` in the browser) and feeds the
//! answers back ([`NameStore::feed`]). Pure and wasm-safe.

use std::collections::HashMap;
use std::sync::Arc;

use ocw_world::grid::names::{self, NameIndex, NameLevel};
use ocw_world::grid::root::SQUARE_KM;
use ocw_world::manifest::{Sha256Hash, sha256};

use crate::world_list::{ListedNames, ListedWorld};

/// The places level is read below this camera altitude (km).
pub const PLACES_BELOW_KM: f64 = 500.0;
/// The streets level is read below this camera altitude (km).
pub const STREETS_BELOW_KM: f64 = 15.0;
/// Files kept in memory.
pub const MAX_FILES: usize = 48;
/// Places files read for the search at most (spec 4.7.5 E6).
pub const MAX_PLACE_FILES: usize = 32;
/// Files asked for at once.
pub const IN_FLIGHT: usize = 4;
/// Files of the squares in view asked for at most (the nearest first).
const MAX_PLANNED: usize = 24;
/// Half a square's diagonal (km): a square is in view when its middle is
/// within the view's radius plus this.
const SQUARE_REACH_KM: f64 = SQUARE_KM as f64 * 0.7072;

/// What the globe shows: the ground under the camera.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NameView {
    pub lat: f64,
    pub lon: f64,
    /// The ground in view around (lat, lon) (km).
    pub radius_km: f64,
    pub altitude_km: f64,
}

impl NameView {
    /// The levels read at this altitude.
    pub fn levels(&self) -> &'static [NameLevel] {
        if self.altitude_km <= STREETS_BELOW_KM {
            &[NameLevel::Places, NameLevel::Streets]
        } else if self.altitude_km <= PLACES_BELOW_KM {
            &[NameLevel::Places]
        } else {
            &[]
        }
    }
}

#[derive(Debug, Clone)]
enum Slot {
    /// Asked for: what it must be.
    Asked {
        size: u64,
        sha256: Sha256Hash,
    },
    Loaded {
        index: Arc<NameIndex>,
        used: u64,
    },
    Failed(String),
}

/// The road the index names nearest a point.
#[derive(Debug, Clone, PartialEq)]
pub enum NearRoad {
    /// Its name, how far (m), the point on it (lat, lon).
    Found {
        name: String,
        distance_m: f64,
        lat: f64,
        lon: f64,
    },
    /// The files of the point's square are not here yet.
    NotLoaded,
    /// No named road within reach (or no index for the point).
    None,
}

/// The name files fetched and read (see the module docs).
#[derive(Debug, Clone, Default)]
pub struct NameStore {
    files: HashMap<String, Slot>,
    tick: u64,
    revision: u64,
}

/// (lat, lon) of a square's middle.
fn square_centre(n: &ListedNames) -> (f64, f64) {
    let half = f64::from(SQUARE_KM) * 500.0;
    n.square.zone.inverse(
        f64::from(n.square.e_km) * 1000.0 + half,
        f64::from(n.square.n_km) * 1000.0 + half,
    )
}

/// Great-circle distance (km).
fn distance_km(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (la1, la2) = (a.0.to_radians(), b.0.to_radians());
    let dla = la2 - la1;
    let dlo = (b.1 - a.1).to_radians();
    let h = (dla / 2.0).sin().powi(2) + la1.cos() * la2.cos() * (dlo / 2.0).sin().powi(2);
    2.0 * 6371.0 * h.sqrt().min(1.0).asin()
}

/// The square holding (lat, lon) in a listed file's zone.
fn holds(n: &ListedNames, lat: f64, lon: f64) -> bool {
    let z = n.square.zone;
    if (lon - z.central_meridian()).abs() > 9.0 {
        return false;
    }
    let (e, nn) = z.forward(lat, lon);
    let (e_km, n_km) = (e / 1000.0, nn / 1000.0);
    e_km >= f64::from(n.square.e_km)
        && e_km < f64::from(n.square.e_km + SQUARE_KM)
        && n_km >= f64::from(n.square.n_km)
        && n_km < f64::from(n.square.n_km + SQUARE_KM)
}

fn all(worlds: &[ListedWorld]) -> impl Iterator<Item = &ListedNames> {
    worlds.iter().flat_map(|w| w.names.iter())
}

impl NameStore {
    /// Bumped whenever a file arrives or goes (the labels are made again).
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Files asked for and not answered yet.
    pub fn in_flight(&self) -> usize {
        self.files
            .values()
            .filter(|s| matches!(s, Slot::Asked { .. }))
            .count()
    }

    /// The files refused or not answered, with why.
    pub fn failed(&self) -> Vec<(&str, &str)> {
        let mut v: Vec<(&str, &str)> = self
            .files
            .iter()
            .filter_map(|(k, s)| match s {
                Slot::Failed(e) => Some((k.as_str(), e.as_str())),
                _ => None,
            })
            .collect();
        v.sort_unstable();
        v
    }

    /// Files in memory.
    pub fn loaded(&self) -> usize {
        self.files
            .values()
            .filter(|s| matches!(s, Slot::Loaded { .. }))
            .count()
    }

    /// The files of the squares in `view` at its levels, nearest first.
    fn wanted<'a>(worlds: &'a [ListedWorld], view: &NameView) -> Vec<&'a ListedNames> {
        let levels = view.levels();
        let mut v: Vec<(f64, &ListedNames)> = all(worlds)
            .filter(|n| levels.contains(&n.level))
            .filter_map(|n| {
                let d = distance_km((view.lat, view.lon), square_centre(n));
                (d <= view.radius_km + SQUARE_REACH_KM).then_some((d, n))
            })
            .collect();
        v.sort_by(|a, b| a.1.level.cmp(&b.1.level).then(a.0.total_cmp(&b.0)));
        v.into_iter().take(MAX_PLANNED).map(|(_, n)| n).collect()
    }

    /// The URLs to fetch now for `view` (marked asked; at most
    /// [`IN_FLIGHT`] in flight); the files in view are marked used.
    pub fn plan(&mut self, worlds: &[ListedWorld], view: &NameView) -> Vec<String> {
        self.tick += 1;
        let wanted = Self::wanted(worlds, view);
        self.ask(wanted)
    }

    fn ask(&mut self, wanted: Vec<&ListedNames>) -> Vec<String> {
        let mut free = IN_FLIGHT.saturating_sub(self.in_flight());
        let mut out = Vec::new();
        for n in wanted {
            match self.files.get_mut(&n.url) {
                Some(Slot::Loaded { used, .. }) => *used = self.tick,
                Some(_) => {}
                None if free > 0 => {
                    free -= 1;
                    self.files.insert(
                        n.url.clone(),
                        Slot::Asked {
                            size: n.size,
                            sha256: n.sha256,
                        },
                    );
                    out.push(n.url.clone());
                }
                None => {}
            }
        }
        out
    }

    /// The URLs of both levels of the square under a picked point (to
    /// name its road), asked for now.
    pub fn ask_point(&mut self, worlds: &[ListedWorld], lat: f64, lon: f64) -> Vec<String> {
        self.tick += 1;
        let wanted: Vec<&ListedNames> = all(worlds).filter(|n| holds(n, lat, lon)).collect();
        self.ask(wanted)
    }

    /// The answer to a URL of [`Self::plan`]: checked against the root and
    /// read. Returns an error to log when the file is refused.
    pub fn feed(&mut self, url: &str, got: Result<Vec<u8>, String>) -> Result<(), String> {
        let Some(Slot::Asked { size, sha256: want }) = self.files.get(url).cloned() else {
            return Ok(());
        };
        let read = got.and_then(|b| {
            if b.len() as u64 != size || sha256(&b) != want {
                return Err(format!("{url}: does not match its SHA-256 in the root"));
            }
            names::read(&b).map_err(|e| format!("{url}: {e}"))
        });
        self.revision += 1;
        match read {
            Ok(index) => {
                self.files.insert(
                    url.to_owned(),
                    Slot::Loaded {
                        index: Arc::new(index),
                        used: self.tick,
                    },
                );
                self.evict();
                Ok(())
            }
            Err(e) => {
                self.files.insert(url.to_owned(), Slot::Failed(e.clone()));
                Err(e)
            }
        }
    }

    /// The least recently used files go beyond [`MAX_FILES`].
    fn evict(&mut self) {
        let mut loaded: Vec<(u64, String)> = self
            .files
            .iter()
            .filter_map(|(k, s)| match s {
                Slot::Loaded { used, .. } => Some((*used, k.clone())),
                _ => None,
            })
            .collect();
        if loaded.len() <= MAX_FILES {
            return;
        }
        loaded.sort();
        for (_, k) in loaded.into_iter().take(self.loaded() - MAX_FILES) {
            self.files.remove(&k);
        }
    }

    fn index(&self, url: &str) -> Option<&Arc<NameIndex>> {
        match self.files.get(url) {
            Some(Slot::Loaded { index, .. }) => Some(index),
            _ => None,
        }
    }

    /// The files here for what `view` shows (the levels of its altitude).
    pub fn shown(&self, worlds: &[ListedWorld], view: &NameView) -> Vec<Arc<NameIndex>> {
        Self::wanted(worlds, view)
            .into_iter()
            .filter_map(|n| self.index(&n.url).cloned())
            .collect()
    }

    /// The places files (level 0) of every listed square – what *Where to
    /// ride*'s search and *Near me* read (spec 4.7.5 E6; 10 files and
    /// 88 kB for the Black Forest north) – asked for now, at most
    /// [`MAX_PLACE_FILES`], those nearest `near` first; the ones here are
    /// marked used.
    pub fn ask_places(&mut self, worlds: &[ListedWorld], near: Option<(f64, f64)>) -> Vec<String> {
        self.tick += 1;
        let mut wanted: Vec<&ListedNames> = all(worlds)
            .filter(|n| n.level == NameLevel::Places)
            .collect();
        if let Some(at) = near {
            wanted.sort_by(|a, b| {
                distance_km(at, square_centre(a)).total_cmp(&distance_km(at, square_centre(b)))
            });
        }
        wanted.truncate(MAX_PLACE_FILES);
        self.ask(wanted)
    }

    /// The places files of the listed squares that are here.
    pub fn place_files(&self, worlds: &[ListedWorld]) -> Vec<Arc<NameIndex>> {
        all(worlds)
            .filter(|n| n.level == NameLevel::Places)
            .filter_map(|n| self.index(&n.url).cloned())
            .collect()
    }

    /// Whether places files of the listed squares are still on their way.
    pub fn places_coming(&self, worlds: &[ListedWorld]) -> bool {
        all(worlds)
            .filter(|n| n.level == NameLevel::Places)
            .any(|n| matches!(self.files.get(&n.url), Some(Slot::Asked { .. })))
    }

    /// The named road nearest (lat, lon) within `reach_m`, from the files
    /// of its square and the squares around (both levels).
    pub fn nearest_road(
        &self,
        worlds: &[ListedWorld],
        lat: f64,
        lon: f64,
        reach_m: f64,
    ) -> NearRoad {
        let own: Vec<&ListedNames> = all(worlds).filter(|n| holds(n, lat, lon)).collect();
        if own.is_empty() {
            return NearRoad::None;
        }
        if own
            .iter()
            .any(|n| matches!(self.files.get(&n.url), None | Some(Slot::Asked { .. })))
        {
            return NearRoad::NotLoaded;
        }
        let near = (reach_m / 1000.0) + SQUARE_REACH_KM;
        let mut best: Option<(f64, &str, [f64; 2])> = None;
        for n in all(worlds).filter(|n| distance_km((lat, lon), square_centre(n)) <= near) {
            let Some(ix) = self.index(&n.url) else {
                continue;
            };
            for r in &ix.roads {
                if let Some((d, at)) = names::road_distance(r, lat, lon)
                    && d <= reach_m
                    && best.is_none_or(|(b, _, _)| d < b)
                {
                    best = Some((d, &r.name, at));
                }
            }
        }
        match best {
            Some((d, name, at)) => NearRoad::Found {
                name: name.to_owned(),
                distance_m: d,
                lat: at[0],
                lon: at[1],
            },
            None => NearRoad::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_list::worlds_of_root;
    use ocw_world::geo::{UtmFrame, UtmZone};
    use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
    use ocw_world::grid::root::{BuiltRoot, RootManifest};
    use ocw_world::places::{OsmElement, Place, PlaceKind, Places, place_rank};

    pub(crate) fn frame() -> UtmFrame {
        UtmFrame {
            zone: UtmZone::parse("32N").unwrap(),
            easting0: 454_000.0,
            northing0: 5_414_000.0,
        }
    }

    fn road(id: u64, pts: Vec<[f64; 2]>, class: RoadClass, name: &str) -> Edge {
        Edge {
            id: EdgeId(id),
            from: VertexId(0),
            to: VertexId(1),
            points: pts,
            class,
            name: Some(name.into()),
            width_m: 6.0,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: id as i64,
            profile: Vec::new(),
            bike: Default::default(),
        }
    }

    /// A made-up zone's root with its name files (two squares) and the
    /// files by URL.
    pub(crate) fn site() -> (Vec<ListedWorld>, HashMap<String, Vec<u8>>) {
        let graph = RoadGraph {
            vertices: Vec::new(),
            edges: vec![
                road(
                    1,
                    vec![[1500.0, -2000.0], [1500.0, 2000.0]],
                    RoadClass::Secondary,
                    "Hauptstrasse",
                ),
                road(
                    2,
                    vec![[-2000.0, 0.0], [2000.0, 0.0]],
                    RoadClass::Residential,
                    "Talstrasse",
                ),
                road(
                    3,
                    vec![[70_000.0, 0.0], [71_000.0, 0.0]],
                    RoadClass::Primary,
                    "Fernstrasse",
                ),
            ],
            boundary_vertices: Default::default(),
        };
        let place = |name: &str, kind, pos: [f32; 2], pop| Place {
            kind,
            rank: place_rank(kind, None, pop),
            pos,
            name: name.into(),
            names: Vec::new(),
            population: pop,
            capital: None,
            area: false,
            element: OsmElement::Node,
            osm_id: 1,
        };
        let places = Places::new(vec![
            place("Ada Town", PlaceKind::Town, [0.0, 0.0], Some(20_000)),
            place("Bea Dorf", PlaceKind::Village, [3000.0, 1000.0], None),
        ]);
        let files = names::build(&frame(), Some(&graph), Some(&places));
        let mut built = BuiltRoot {
            root: RootManifest {
                format: 1,
                version: "v1".into(),
                created_unix_s: 1,
                source: "t".into(),
                zones: vec![ocw_world::grid::root::RootZone {
                    zone: "32N".into(),
                    easting0: 454_000.0,
                    northing0: 5_414_000.0,
                    name: "Black Forest (north, Karlsruhe)".into(),
                    origin: (48.877, 8.373),
                    tile_size_m: 1000.0,
                    samples: 101,
                    blocks: vec!["32N/448/5408/16".into()],
                    routes: Vec::new(),
                }],
                manifests: Vec::new(),
                lod: None,
                names: Vec::new(),
            },
            files: Vec::new(),
        };
        built.add_names(&files);
        let base = "https://files.invalid/worlds/grid/v1/";
        let json = ocw_world::grid::root::to_unsigned_json(&built.root);
        let worlds = worlds_of_root(&format!("{base}root.json"), json.as_bytes()).unwrap();
        let bytes = built
            .files
            .into_iter()
            .map(|(p, b)| (format!("{base}{p}"), b))
            .collect();
        (worlds, bytes)
    }

    /// Spec 4.7.5 E6: *Where to ride* asks for every square's places
    /// file (not the streets), at most four at once, and reads the places
    /// of those here.
    #[test]
    fn where_to_ride_reads_the_places_files() {
        let (worlds, files) = site();
        let mut s = NameStore::default();
        let (lat, lon) = frame().unproject([0.0, 0.0]);
        let urls = s.ask_places(&worlds, Some((lat, lon)));
        assert!(!urls.is_empty());
        assert!(urls.iter().all(|u| u.ends_with(".0.ocwnames")), "{urls:?}");
        assert!(s.places_coming(&worlds));
        assert!(s.place_files(&worlds).is_empty());
        serve(&mut s, urls, &files);
        assert!(!s.places_coming(&worlds));
        assert!(
            s.ask_places(&worlds, None).is_empty(),
            "nothing asked twice"
        );
        let names: Vec<String> = s
            .place_files(&worlds)
            .iter()
            .flat_map(|f| f.places.iter().map(|p| p.name.clone()))
            .collect();
        assert!(names.contains(&"Ada Town".to_string()), "{names:?}");
    }

    fn serve(store: &mut NameStore, urls: Vec<String>, files: &HashMap<String, Vec<u8>>) {
        for u in urls {
            store
                .feed(&u, files.get(&u).cloned().ok_or_else(|| "404".to_string()))
                .unwrap();
        }
    }

    /// Spec 4.7.5 E4: far out nothing is fetched; over the region the
    /// places level of the squares in view; close up the streets too –
    /// each file checked and read; the road nearest a picked point named
    /// once its square is here.
    #[test]
    fn the_globe_fetches_the_names_it_shows() {
        let (worlds, files) = site();
        assert_eq!(worlds[0].names.len(), 3, "{:?}", worlds[0].names);
        let (lat, lon) = frame().unproject([0.0, 0.0]);
        let mut s = NameStore::default();
        let far = NameView {
            lat,
            lon,
            radius_km: 3000.0,
            altitude_km: 8000.0,
        };
        assert!(s.plan(&worlds, &far).is_empty());
        let region = NameView {
            lat,
            lon,
            radius_km: 60.0,
            altitude_km: 120.0,
        };
        let urls = s.plan(&worlds, &region);
        assert_eq!(urls.len(), 2, "the places of both squares: {urls:?}");
        assert!(urls.iter().all(|u| u.ends_with(".0.ocwnames")));
        assert!(s.plan(&worlds, &region).is_empty(), "asked once");
        serve(&mut s, urls, &files);
        let shown = s.shown(&worlds, &region);
        let places: Vec<&str> = shown
            .iter()
            .flat_map(|f| f.places.iter().map(|p| p.name.as_str()))
            .collect();
        assert_eq!(places, ["Ada Town", "Bea Dorf"]);
        // The pick: the streets of its square are not here yet.
        let (plat, plon) = frame().unproject([1380.0, 300.0]);
        assert_eq!(
            s.nearest_road(&worlds, plat, plon, 3000.0),
            NearRoad::NotLoaded
        );
        let urls = s.ask_point(&worlds, plat, plon);
        assert_eq!(urls.len(), 1);
        assert!(urls[0].ends_with(".1.ocwnames"));
        serve(&mut s, urls, &files);
        match s.nearest_road(&worlds, plat, plon, 3000.0) {
            NearRoad::Found {
                name, distance_m, ..
            } => {
                assert_eq!(name, "Hauptstrasse");
                assert!((distance_m - 120.0).abs() < 1.0, "{distance_m}");
            }
            r => panic!("{r:?}"),
        }
        // Close to the Talstrasse: the street level names it.
        let (tlat, tlon) = frame().unproject([-500.0, 40.0]);
        assert!(matches!(
            s.nearest_road(&worlds, tlat, tlon, 3000.0),
            NearRoad::Found { ref name, .. } if name == "Talstrasse"
        ));
        // Out of every square: nothing to name.
        assert_eq!(s.nearest_road(&worlds, 48.86, 2.35, 3000.0), NearRoad::None);
    }

    /// A file that is not the root's (another hash) is refused and not
    /// asked for again.
    #[test]
    fn files_are_checked_and_bounded() {
        let (worlds, mut files) = site();
        let (lat, lon) = frame().unproject([0.0, 0.0]);
        let view = NameView {
            lat,
            lon,
            radius_km: 5.0,
            altitude_km: 10.0,
        };
        let mut s = NameStore::default();
        let urls = s.plan(&worlds, &view);
        assert!(!urls.is_empty());
        for b in files.values_mut() {
            b.push(0);
        }
        for u in &urls {
            assert!(s.feed(u, Ok(files[u].clone())).is_err());
        }
        assert!(s.shown(&worlds, &view).is_empty());
        assert_eq!(s.failed().len(), urls.len());
        assert!(
            s.plan(&worlds, &view).is_empty(),
            "a refused file is not asked again"
        );
        assert_eq!(s.in_flight(), 0);
    }
}
