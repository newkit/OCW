//! The name index on Change world's globe in both apps (spec 4.7.5 E4,
//! 3.2.1 Q1): the name files of what the globe shows are fetched from
//! the server's grid (the root lists them, `ocw_worldstore::names`) and
//! handed to the globe's labels ([`GlobeMarks::names`]); a picked start
//! point in a world not ridden now is named from them ("Hauptstrasse,
//! 120 m off") once its square's files are here.
//!
//! The app gives the fetcher ([`NameFetch`]: threads on the desktop,
//! `fetch()` in the browser); without one the globe shows no names and a
//! pick keeps its coordinates. Console: `globe.names` (what is fetched
//! and shown).

use std::sync::Arc;

use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use clap::Command;
use ocw_client::globe::Viewport;
use ocw_client::menu::streamed::{PickPlace, RoadNear};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_worldstore::names::{NameStore, NameView, NearRoad};

use crate::far_view::{FetchFail, Inbox, LodFetch};
use crate::globe::{GlobeMarks, GlobePurpose, GlobeView};
use crate::start_pick::SNAP_REACH_M;
use crate::world_list::StreamedWorldsMenu;

/// How the app fetches the name files.
#[derive(Resource)]
pub struct NameFetch(pub Box<dyn LodFetch>);

/// The name files fetched and read.
#[derive(Resource, Default)]
pub struct GlobeNames {
    pub store: NameStore,
    inbox: Inbox,
    /// Files refused or not answered (for `globe.names`).
    pub errors: Vec<String>,
}

/// The name index's systems (the globe's roads come after them).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct NamesSet;

pub(crate) fn build(app: &mut App) {
    app.init_resource::<GlobeNames>()
        .add_systems(
            Update,
            (pump, plan, name_the_pick).chain().in_set(NamesSet),
        )
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("globe.names")
                .about("The globe's place and road names (spec 4.7.5 E4): the name files fetched, the labels' files and the last errors"),
            |world, _| Ok(status(world)),
        ));
}

fn showing(world: &World) -> bool {
    world
        .get_resource::<GlobeView>()
        .is_some_and(|v| v.shown && v.purpose != GlobePurpose::Regions)
}

/// The globe's viewport (as the page placed it).
fn viewport(world: &mut World) -> Viewport {
    let mut q = world.query_filtered::<&Window, With<PrimaryWindow>>();
    let (w, h) = q
        .iter(world)
        .next()
        .map_or((1280.0, 720.0), |w| (w.width(), w.height()));
    let r = world
        .resource::<GlobeView>()
        .rect
        .unwrap_or([0.0, 0.0, (w * 2.0 / 3.0).round(), h]);
    Viewport::new(f64::from(r[2]), f64::from(r[3]))
}

/// What the camera sees.
pub(crate) fn name_view(world: &mut World) -> NameView {
    let vp = viewport(world);
    let cam = world.resource::<GlobeView>().globe.camera;
    // Half the view's diagonal on the ground.
    let span = cam.ground_span_km(vp);
    NameView {
        lat: cam.lat,
        lon: cam.lon,
        radius_km: span * 0.5 * (1.0 + vp.aspect().powi(2)).sqrt(),
        altitude_km: cam.altitude_km,
    }
}

pub(crate) fn request(world: &World, urls: Vec<String>) {
    if urls.is_empty() {
        return;
    }
    let (Some(f), Some(n)) = (
        world.get_resource::<NameFetch>(),
        world.get_resource::<GlobeNames>(),
    ) else {
        return;
    };
    for u in urls {
        f.0.request(u.clone(), u, n.inbox.clone());
    }
}

/// The answers into the store.
fn pump(mut names: ResMut<GlobeNames>) {
    let got = names.inbox.take_all();
    for (url, r) in got {
        if let Err(e) = names.store.feed(&url, r.map_err(|e| e.why)) {
            warn!("globe names: {e}");
            names.errors.push(e);
            let n = names.errors.len();
            if n > 8 {
                names.errors.drain(..n - 8);
            }
        }
    }
}

/// What [`plan`] last did: the camera, the store's revision.
type Planned = Option<(ocw_client::globe::GlobeCamera, u64, usize)>;

/// The files the globe needs are asked for; the labels get the files of
/// what it shows.
fn plan(world: &mut World, mut last: Local<Planned>) {
    if !showing(world) || !world.contains_resource::<NameFetch>() {
        if last.take().is_some() {
            let mut m = world.resource_mut::<GlobeMarks>();
            if !m.names.is_empty() {
                m.names.clear();
                m.names_revision += 1;
            }
        }
        return;
    }
    let cam = world.resource::<GlobeView>().globe.camera;
    let rev = world.resource::<GlobeNames>().store.revision();
    let worlds_n = {
        let m = &world.resource::<StreamedWorldsMenu>().0;
        m.globe_worlds()
            .iter()
            .map(|w| w.names.len())
            .sum::<usize>()
    };
    if *last == Some((cam, rev, worlds_n)) {
        return;
    }
    *last = Some((cam, rev, worlds_n));
    let view = name_view(world);
    let worlds = world
        .resource::<StreamedWorldsMenu>()
        .0
        .globe_worlds()
        .to_vec();
    let (urls, shown) = {
        let mut n = world.resource_mut::<GlobeNames>();
        let urls = n.store.plan(&worlds, &view);
        (urls, n.store.shown(&worlds, &view))
    };
    request(world, urls);
    let mut m = world.resource_mut::<GlobeMarks>();
    let same =
        m.names.len() == shown.len() && m.names.iter().zip(&shown).all(|(a, b)| Arc::ptr_eq(a, b));
    if !same {
        m.names = shown;
        m.names_revision += 1;
    }
}

/// The index's (thinned) line of a road is this near its road.
const SAME_ROAD_M: f64 = 40.0;

/// A pick in a world not ridden now is named from the index (spec 3.2.1
/// Q1): its square's files are asked for, and once here the nearest named
/// road within reach becomes the pick's road.
/// What [`name_the_pick`] did last: the place, the list's revision, and
/// whether it was named.
type LastNamed = Option<((f64, f64), u64, bool)>;

fn name_the_pick(world: &mut World, mut last: Local<LastNamed>) {
    let Some(p) = world.resource::<StreamedWorldsMenu>().0.pick.clone() else {
        *last = None;
        return;
    };
    let PickPlace::Built { road, .. } = &p.place else {
        return;
    };
    // The road read from the graph is where the ride starts: only its name
    // is missing.
    let at = match road {
        Some(r) if r.name.is_some() => return,
        r => r.as_ref().map(|r| (r.lat, r.lon)),
    };
    if !world.contains_resource::<NameFetch>() {
        return;
    }
    let rev = world.resource::<GlobeNames>().store.revision();
    let key = Some(((p.lat, p.lon), rev, at.is_some()));
    if *last == key {
        return;
    }
    *last = key;
    let worlds = world
        .resource::<StreamedWorldsMenu>()
        .0
        .globe_worlds()
        .to_vec();
    let near =
        world
            .resource::<GlobeNames>()
            .store
            .nearest_road(&worlds, p.lat, p.lon, SNAP_REACH_M);
    match near {
        NearRoad::NotLoaded => {
            let urls = world
                .resource_mut::<GlobeNames>()
                .store
                .ask_point(&worlds, p.lat, p.lon);
            request(world, urls);
        }
        NearRoad::Found {
            name,
            distance_m,
            lat,
            lon,
        } => {
            if at.is_some_and(|at| {
                ocw_client::globe::geo::distance_km(at, (lat, lon)) * 1000.0 > SAME_ROAD_M
            }) {
                return;
            }
            let mut named = p.clone();
            if let PickPlace::Built { road, .. } = &mut named.place {
                *road = Some(RoadNear {
                    name: Some(name),
                    distance_m,
                    lat,
                    lon,
                });
            }
            info!(lat = p.lat, lon = p.lon, bar = %named.bar_text(ocw_render::hud::Units::Metric), "start point named from the name index");
            world.resource_mut::<GlobeMarks>().snapped = Some((lat, lon));
            let bar = crate::start_pick::bar_of(world, &named);
            world.resource_mut::<GlobeView>().bar = Some(bar);
            // The same point picked again (a place's card after its row) is
            // named again.
            *last = None;
            world.resource_mut::<StreamedWorldsMenu>().0.pick = Some(named);
        }
        NearRoad::None => {}
    }
}

/// `globe.names`.
fn status(world: &World) -> String {
    let Some(n) = world.get_resource::<GlobeNames>() else {
        return "no name index".into();
    };
    let listed: usize = world.get_resource::<StreamedWorldsMenu>().map_or(0, |m| {
        m.0.globe_worlds().iter().map(|w| w.names.len()).sum()
    });
    let marks = world.get_resource::<GlobeMarks>();
    let (files, places, roads) = marks.map_or((0, 0, 0), |m| {
        (
            m.names.len(),
            m.names.iter().map(|f| f.places.len()).sum::<usize>(),
            m.names.iter().map(|f| f.roads.len()).sum::<usize>(),
        )
    });
    let mut s = format!(
        "name files: {listed} listed, {} here, {} asked; shown from {files} file(s): {places} places, {roads} roads{}",
        n.store.loaded(),
        n.store.in_flight(),
        if world.contains_resource::<NameFetch>() {
            ""
        } else {
            " (this app fetches no names)"
        }
    );
    for e in &n.errors {
        s.push_str("\nerror: ");
        s.push_str(e);
    }
    s
}

/// A fetcher for tests: files from memory, answered at once.
pub fn memory_fetch(files: Vec<(String, Vec<u8>)>) -> NameFetch {
    struct Mem(Vec<(String, Vec<u8>)>);
    impl LodFetch for Mem {
        fn request(&self, key: String, url: String, inbox: Inbox) {
            let r = self
                .0
                .iter()
                .find(|(u, _)| *u == url)
                .map(|(_, b)| b.clone())
                .ok_or_else(|| FetchFail::status(&url, 404));
            inbox.put(key, r);
        }
    }
    NameFetch(Box::new(Mem(files)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_client::client::ClientCore;
    use ocw_client::globe::GlobeCamera;
    use ocw_client::menu::streamed::{START_POINT, pick_rows};
    use ocw_render::console::{ConsoleCorePlugin, ConsoleState};
    use ocw_world::geo::{UtmFrame, UtmZone};
    use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
    use ocw_world::grid::names;
    use ocw_world::grid::root::{BuiltRoot, RootManifest, RootZone, to_unsigned_json};
    use ocw_world::places::{OsmElement, Place, PlaceKind, Places, place_rank};

    fn frame() -> UtmFrame {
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
        }
    }

    /// The server's site: a grid root (one zone, not ridden by the app)
    /// with its name files.
    fn site() -> Vec<(String, Vec<u8>)> {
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
                min_app: None,
                version: "v1".into(),
                created_unix_s: 1,
                source: "t".into(),
                zones: vec![RootZone {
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
        let mut out: Vec<(String, Vec<u8>)> = built
            .files
            .into_iter()
            .map(|(p, b)| (format!("{base}{p}"), b))
            .collect();
        out.push((
            "https://files.invalid/worlds/grid/latest".into(),
            b"v1".to_vec(),
        ));
        out.push((
            format!("{base}root.json"),
            to_unsigned_json(&built.root).into_bytes(),
        ));
        out
    }

    fn no_client(_: &World) -> Option<&ClientCore> {
        None
    }

    fn no_client_mut(_: &mut World) -> Option<Mut<'_, ClientCore>> {
        None
    }

    fn opened(
        _: &mut World,
        spec: &str,
        start: Option<ocw_worldstore::world_list::StartAt>,
    ) -> Result<String, String> {
        Ok(format!("{spec} {start:?}"))
    }

    /// An app that rides nothing (the menu before a ride, or another
    /// world), with the server's list and its name files from memory.
    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .insert_resource(crate::RideAccess {
                client: no_client,
                client_mut: no_client_mut,
                send: |_, _| {},
            })
            .insert_resource(crate::world_list::memory_source(
                "https://files.invalid/worlds/catalogue.json",
                site(),
                opened,
            ))
            .insert_resource(memory_fetch(site()))
            .add_plugins(crate::world_list::WorldListPlugin);
        app.update();
        crate::world_list::refresh(app.world_mut()).unwrap();
        app.update();
        app
    }

    fn run(app: &mut App, line: &str) -> String {
        app.world_mut().resource_mut::<ConsoleState>().queue(line);
        app.update();
        app.world()
            .resource::<ConsoleState>()
            .log()
            .last()
            .cloned()
            .unwrap_or_default()
    }

    /// Spec 3.2.1 Q1 at the app layer: a pick in a world the app does not
    /// ride is named from the name index once its square's files came –
    /// the page's *Start point* row and the globe's bar say "Hauptstrasse,
    /// 120 m off", the road point is marked.
    #[test]
    fn a_pick_in_a_world_not_ridden_is_named_from_the_index() {
        let mut app = app();
        let (lat, lon) = frame().unproject([1380.0, 300.0]);
        let said = run(&mut app, &format!("world.pick {lat} {lon}"));
        assert!(said.contains("--start 1380,300"), "{said}");
        for _ in 0..4 {
            app.update();
        }
        let p = app
            .world()
            .resource::<StreamedWorldsMenu>()
            .0
            .pick
            .clone()
            .unwrap();
        let rows = pick_rows(&p, &Default::default());
        assert_eq!(rows[0].label, START_POINT);
        assert_eq!(rows[0].value.as_deref(), Some("Hauptstrasse, 120 m off"));
        assert!(
            app.world()
                .resource::<GlobeView>()
                .bar
                .as_deref()
                .is_some_and(|b| b.contains("Hauptstrasse, 120 m off")),
        );
        let (slat, slon) = app.world().resource::<GlobeMarks>().snapped.unwrap();
        let on = frame().project(slat, slon);
        assert!(
            (on[0] - 1500.0).abs() < 1.0 && (on[1] - 300.0).abs() < 1.0,
            "{on:?}"
        );
        // The ride still starts from the picked point's metres.
        assert!(p.ride_line().unwrap().contains("--start 1380,300"));
        // The same point picked again (a place's card after its row in the
        // list) has the road's name too.
        run(&mut app, &format!("world.pick {lat} {lon}"));
        for _ in 0..4 {
            app.update();
        }
        let p = app.world().resource::<StreamedWorldsMenu>().0.pick.clone();
        let rows = pick_rows(&p.unwrap(), &Default::default());
        assert_eq!(rows[0].value.as_deref(), Some("Hauptstrasse, 120 m off"));
    }

    /// The globe asks for the names of what it shows: the places level
    /// over the region, the streets close up; the labels get them.
    #[test]
    fn the_globe_gets_the_names_of_what_it_shows() {
        let mut app = app();
        let (lat, lon) = frame().unproject([0.0, 0.0]);
        {
            let mut v = app.world_mut().resource_mut::<GlobeView>();
            v.shown = true;
            v.purpose = GlobePurpose::StartPoint;
            v.globe.jump_to(GlobeCamera::new(lat, lon, 8000.0));
        }
        for _ in 0..3 {
            app.update();
        }
        assert!(
            app.world().resource::<GlobeMarks>().names.is_empty(),
            "too far"
        );
        app.world_mut()
            .resource_mut::<GlobeView>()
            .globe
            .jump_to(GlobeCamera::new(lat, lon, 100.0));
        for _ in 0..3 {
            app.update();
        }
        let m = app.world().resource::<GlobeMarks>().clone();
        assert_eq!(m.names.len(), 1, "the places level");
        assert_eq!(m.names[0].places[0].name, "Ada Town");
        app.world_mut()
            .resource_mut::<GlobeView>()
            .globe
            .jump_to(GlobeCamera::new(lat, lon, 8.0));
        for _ in 0..3 {
            app.update();
        }
        let m = app.world().resource::<GlobeMarks>().clone();
        assert_eq!(m.names.len(), 2, "and the streets");
        let said = run(&mut app, "globe.names");
        assert!(said.contains("2 here"), "{said}");
    }
}
