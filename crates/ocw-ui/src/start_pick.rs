//! World → Change world's globe in both apps (spec 3.2.1 *Start point on
//! the globe*): the region picker's globe (`crate::globe`, R-3) beside the
//! page, with the server's worlds' built areas drawn on it; a click, a tap
//! or Enter / A at the crosshair picks a point, which becomes the page's
//! [`StartPick`] – inside a built area *Ride from here* (`world.open SPEC
//! --start X,Z`: a free ride from the road nearest that point), outside
//! *Not built yet*. When the app rides that world now, the point snaps to
//! the road it will start on (its name and distance shown, the road point
//! marked) and the roads near the camera are drawn, so a street can be
//! picked. (Since 4.7.5 E6 part 2 the page has no world rows to focus.)
//!
//! The pure model is [`ocw_client::menu::streamed`]; the globe's input
//! hands the picked points over in [`GlobeView::picks`], the drawing
//! takes [`GlobeMarks`]. Console: `world.pick LAT LON` (a pick without the
//! globe, e.g. on a phone in portrait, and the tests).

use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use clap::{Arg, Command};
use ocw_client::globe::{GlobeCamera, Viewport};
use ocw_client::menu::model::Page as MenuPage;
use ocw_client::menu::pages::Page;
use ocw_client::menu::streamed::{ListState, PickPlace, RoadNear, StartPick};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_render::hud::Units;
use ocw_worldstore::globe_blocks::RoadHere;
use ocw_worldstore::world_list::{START_REACH_M, locate};

use crate::globe_roads::GlobeRoads;

use crate::globe::{GlobeMarks, GlobePurpose, GlobeView};
use crate::world_list::StreamedWorldsMenu;

/// A picked point snaps to a road at most this far away (m); farther, the
/// ride still starts on the nearest road, but its name is not shown.
pub const SNAP_REACH_M: f64 = START_REACH_M;
/// Roads are drawn on the globe below this camera altitude (km).
pub const ROADS_BELOW_KM: f64 = 30.0;
/// At most this many road pieces are drawn.
const MAX_ROAD_EDGES: usize = 6000;

pub(crate) fn build(app: &mut App) {
    app.init_resource::<GlobeView>()
        .init_resource::<GlobeMarks>()
        .add_systems(
        Update,
        (take_picks, snap_again, frame_on_open, sync_marks, forget_on_close).chain(),
    )
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("world.pick")
            .about("World -> Change world: pick a ride's start point at LAT LON, as a click on the globe does")
            .arg(Arg::new("lat").required(true).allow_negative_numbers(true))
            .arg(Arg::new("lon").required(true).allow_negative_numbers(true)),
        |world, m| {
            let num = |k: &str| -> Result<f64, String> {
                m.get_one::<String>(k)
                    .ok_or_else(|| format!("{k} missing"))?
                    .parse::<f64>()
                    .map_err(|_| format!("{k}: not a number"))
            };
            let p = pick_at(world, num("lat")?, num("lon")?);
            Ok(match p.ride_line() {
                Some(line) => format!("{} -> {line}", p.bar_text(Units::Metric)),
                None => p.bar_text(Units::Metric),
            })
        },
    ));
}

/// Whether the Change world page is open (the globe beside it picks start
/// points).
pub fn on_page(world: &World) -> bool {
    world
        .get_resource::<crate::menu::MenuState>()
        .is_some_and(|m| m.menu.is_open() && m.menu.page() == Some(MenuPage::Sub(Page::Worlds)))
}

/// The road the app knows nearest (lat, lon): in the world ridden now,
/// within [`SNAP_REACH_M`].
pub fn snap(world: &World, lat: f64, lon: f64) -> Option<RoadNear> {
    let c = crate::client(world)?;
    let net = c.free_network()?;
    let proj = c.geo_projection()?;
    let p = proj.project(lat, lon);
    let (edge, offset, distance_m, _) = net.nearest_within(p, SNAP_REACH_M)?;
    let q = net.geometry(edge).point_at(offset);
    let (la, lo) = proj.unproject([q[0], q[2]]);
    Some(RoadNear {
        name: net.edge(edge).name.clone(),
        distance_m,
        lat: la,
        lon: lo,
    })
}

/// The road nearest (lat, lon) in the listed world there, as far as the
/// globe has read its graph blocks (another world than the ridden one,
/// which knows its roads by name).
fn road_read(world: &World, lat: f64, lon: f64) -> RoadHere {
    let read = || {
        let worlds = world.resource::<StreamedWorldsMenu>().0.globe_worlds();
        let (i, _) = locate(worlds, lat, lon)?;
        let blocks = &world.get_resource::<GlobeRoads>()?.blocks;
        Some(blocks.road_near(&worlds[i], lat, lon, START_REACH_M))
    };
    read().unwrap_or(RoadHere::Unknown)
}

/// Picks a start point at (lat, lon): the page's rows and the globe's pin
/// follow it.
pub fn pick_at(world: &mut World, lat: f64, lon: f64) -> StartPick {
    let (worlds, listed) = {
        let m = world.resource::<StreamedWorldsMenu>();
        let listed = matches!(m.0.state, ListState::Loaded(_)) || !m.0.last.is_empty();
        (m.0.globe_worlds().to_vec(), listed)
    };
    let mut p = StartPick::at(&worlds, listed, lat, lon);
    let road = snap(world, lat, lon);
    if let PickPlace::Built { road: r, title, .. } = &mut p.place {
        if road.is_some() {
            *r = road;
        } else {
            match road_read(world, lat, lon) {
                RoadHere::At {
                    lat,
                    lon,
                    distance_m,
                } => {
                    *r = Some(RoadNear {
                        name: None,
                        distance_m,
                        lat,
                        lon,
                    });
                }
                RoadHere::None => {
                    let title = std::mem::take(title);
                    p.place = PickPlace::NoRoad { title };
                }
                RoadHere::Unknown => {}
            }
        }
    }
    info!(lat, lon, place = ?p.place, "start point picked");
    let snapped = match &p.place {
        PickPlace::Built { road: Some(r), .. } => Some((r.lat, r.lon)),
        _ => None,
    };
    {
        let mut marks = world.resource_mut::<GlobeMarks>();
        marks.pick = Some((lat, lon));
        marks.snapped = snapped;
        marks.built = p.rideable();
    }
    let text = bar_of(world, &p);
    world.resource_mut::<GlobeView>().bar = Some(text);
    world.resource_mut::<StreamedWorldsMenu>().0.pick = Some(p.clone());
    p
}

/// The globe's line about a picked point.
pub(crate) fn bar_of(world: &World, p: &StartPick) -> String {
    let text = p.bar_text(crate::settings::units(world));
    if crate::room::in_room(world) {
        in_the_room(&text)
    } else {
        text
    }
}

/// The bar's line in the start room: the place's card has the button and
/// names the map, so "Earth: start on X (…) - Ride from here" is
/// "Start on X (…)".
fn in_the_room(text: &str) -> String {
    let text = text.trim_end_matches(" - Ride from here");
    match text.split_once(": start on ") {
        Some((_, at)) => format!("Start on {at}"),
        None => text.to_owned(),
    }
}

/// The globe's clicks (start points) become picks (on Where to ride;
/// Download for offline takes its own, `crate::offline_area`).
fn take_picks(world: &mut World) {
    if world.resource::<GlobeView>().purpose != GlobePurpose::StartPoint {
        return;
    }
    let picks = std::mem::take(&mut world.resource_mut::<GlobeView>().picks);
    for (lat, lon) in picks {
        if crate::room::in_room(world) {
            // A point pressed in the start room opens its card.
            crate::where_to_ride::pressed(world, lat, lon);
        } else {
            pick_at(world, lat, lon);
        }
    }
}

/// A pick follows the roads the globe reads around it (another world's:
/// they come after the click).
fn snap_again(world: &mut World, mut seen: Local<u64>) {
    let rev = world
        .get_resource::<GlobeRoads>()
        .map_or(0, |r| r.blocks.revision());
    if std::mem::replace(&mut *seen, rev) == rev {
        return;
    }
    let pick = world.resource::<StreamedWorldsMenu>().0.pick.clone();
    if let Some(p) = pick
        && matches!(p.place, PickPlace::Built { .. })
        && snap(world, p.lat, p.lon).is_none()
        && road_read(world, p.lat, p.lon) != RoadHere::Unknown
    {
        pick_at(world, p.lat, p.lon);
    }
}

/// The globe's viewport as the page placed it.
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

/// The view that frames `rings` (lat, lon).
fn frame_rings(vp: Viewport, rings: &[Vec<[f64; 2]>]) -> Option<GlobeCamera> {
    let pts: Vec<(f64, f64)> = rings.iter().flatten().map(|p| (p[0], p[1])).collect();
    GlobeCamera::frame(vp, &pts)
}

/// When the page opens: once the server's worlds are known (and the
/// rider has not turned the globe yet), the globe flies to frame them –
/// the world ridden now when it is one of them.
fn frame_on_open(world: &mut World, mut state: Local<Option<(GlobeCamera, bool)>>) {
    let showing = world
        .get_resource::<GlobeView>()
        .is_some_and(|v| v.shown && v.purpose == GlobePurpose::StartPoint);
    // On the room's other pages the globe follows the place.
    if showing && crate::room::in_room(world) && !on_page(world) {
        return;
    }
    if !showing || !on_page(world) {
        *state = None;
        return;
    }
    let cam = world.resource::<GlobeView>().globe.camera;
    let (opened_at, done) = *state.get_or_insert((cam, false));
    // Done once framed, or once the camera moved (the rider's hand).
    if done || opened_at != cam || world.resource::<GlobeView>().globe.flight.is_some() {
        return;
    }
    // Where the ride is now (the projection's origin of the world ridden).
    let here = crate::client(world)
        .and_then(|c| c.geo_projection())
        .map(|p| p.origin());
    let (rings, riding) = {
        let m = &world.resource::<StreamedWorldsMenu>().0;
        let rings: Vec<Vec<[f64; 2]>> = m
            .globe_worlds()
            .iter()
            .filter_map(|w| w.area.as_ref())
            .flat_map(|a| a.rings())
            .collect();
        let riding = here.and_then(|(lat, lon)| {
            m.globe_worlds()
                .iter()
                .filter_map(|w| w.area.as_ref())
                .find(|a| a.locate(lat, lon).is_some())
                .map(|a| a.rings())
        });
        (rings, riding)
    };
    if rings.is_empty() {
        return;
    }
    let vp = viewport(world);
    if let Some(to) = frame_rings(vp, riding.as_deref().unwrap_or(&rings)) {
        world.resource_mut::<GlobeView>().globe.fly_to(to);
        // Not again on this visit.
        *state = Some((cam, true));
    }
}

/// What [`sync_marks`] last made the marks for.
#[derive(Default)]
struct MarksFor {
    worlds: Option<u64>,
    roads_at: Option<(f64, f64, i32)>,
}

/// The globe's marks follow the list (the built areas) and the camera
/// (the roads near it, when the app has them).
fn sync_marks(world: &mut World, mut made: Local<MarksFor>) {
    let showing = world
        .get_resource::<GlobeView>()
        .is_some_and(|v| v.shown && v.purpose == GlobePurpose::StartPoint);
    if !showing {
        if made.worlds.is_some() || made.roads_at.is_some() {
            *made = MarksFor::default();
            let mut marks = world.resource_mut::<GlobeMarks>();
            marks.areas.clear();
            marks.roads.clear();
            marks.revision += 1;
        }
        return;
    }
    // The built areas.
    let (listed, rings) = {
        let m = &world.resource::<StreamedWorldsMenu>().0;
        let listed = Some(m.revision);
        let rings = (listed != made.worlds).then(|| {
            m.globe_worlds()
                .iter()
                .filter_map(|w| w.area.as_ref())
                .flat_map(|a| a.rings())
                .collect::<Vec<_>>()
        });
        (listed, rings)
    };
    if let Some(rings) = rings {
        made.worlds = listed;
        let mut marks = world.resource_mut::<GlobeMarks>();
        marks.areas = rings;
        marks.revision += 1;
    }
    // The roads near the camera.
    let cam = world.resource::<GlobeView>().globe.camera;
    if cam.altitude_km > ROADS_BELOW_KM {
        if made.roads_at.take().is_some() {
            let mut marks = world.resource_mut::<GlobeMarks>();
            marks.roads.clear();
            marks.revision += 1;
        }
        return;
    }
    let bucket = (cam.altitude_km.ln() / 1.25f64.ln()).round() as i32;
    let radius_km = (cam.altitude_km * 0.8).clamp(1.5, 20.0);
    if let Some((lat, lon, b)) = made.roads_at {
        let moved = ocw_client::globe::geo::distance_km((lat, lon), (cam.lat, cam.lon));
        if b == bucket && moved < radius_km * 0.25 {
            return;
        }
    }
    made.roads_at = Some((cam.lat, cam.lon, bucket));
    let roads = roads_near(world, cam.lat, cam.lon, radius_km * 1000.0);
    let mut marks = world.resource_mut::<GlobeMarks>();
    if !(roads.is_empty() && marks.roads.is_empty()) {
        marks.roads = roads;
        marks.revision += 1;
    }
}

/// The roads of the world ridden now within `radius_m` of (lat, lon), as
/// (lat, lon, height m) polylines.
pub fn roads_near(world: &World, lat: f64, lon: f64, radius_m: f64) -> Vec<Vec<[f64; 3]>> {
    let Some(c) = crate::client(world) else {
        return Vec::new();
    };
    let (Some(net), Some(proj)) = (c.free_network(), c.geo_projection()) else {
        return Vec::new();
    };
    let p = proj.project(lat, lon);
    net.edges_near(p, radius_m)
        .into_iter()
        .take(MAX_ROAD_EDGES)
        .map(|i| {
            net.geometry(i)
                .points
                .iter()
                .map(|q| {
                    let (la, lo) = proj.unproject([q[0], q[2]]);
                    [la, lo, q[1]]
                })
                .collect()
        })
        .collect()
}

/// The pick is forgotten when the menu closes (a ride from it started, or
/// the rider went back to riding).
fn forget_on_close(world: &mut World, mut was_open: Local<bool>) {
    let open = world
        .get_resource::<crate::menu::MenuState>()
        .is_some_and(|m| m.menu.on_a_page());
    let closed = *was_open && !open;
    *was_open = open;
    if !closed || world.resource::<StreamedWorldsMenu>().0.pick.is_none() {
        return;
    }
    world.resource_mut::<StreamedWorldsMenu>().0.pick = None;
    let mut marks = world.resource_mut::<GlobeMarks>();
    marks.pick = None;
    marks.snapped = None;
    world.resource_mut::<GlobeView>().bar = None;
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_client::client::ClientCore;
    use ocw_client::menu::streamed::{NOT_BUILT, RIDE_FROM_HERE, START_POINT, pick_rows};
    use ocw_render::console::{ConsoleCorePlugin, ConsoleState};
    use ocw_world::geo::{Projection, UtmFrame, UtmZone};
    use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
    use std::sync::Arc;

    #[derive(Resource)]
    struct TestClient(ClientCore);

    fn client(w: &World) -> Option<&ClientCore> {
        w.get_resource::<TestClient>().map(|c| &c.0)
    }

    fn client_mut(w: &mut World) -> Option<Mut<'_, ClientCore>> {
        w.get_resource_mut::<TestClient>()
            .map(|c| c.map_unchanged(|c| &mut c.0))
    }

    fn frame() -> UtmFrame {
        UtmFrame {
            zone: UtmZone::parse("32N").unwrap(),
            easting0: 454_000.0,
            northing0: 5_414_000.0,
        }
    }

    fn site() -> Vec<(String, Vec<u8>)> {
        let root = r#"{"signed": {"format": 1, "version": "v1", "created_unix_s": 1, "source": "t",
            "zones": [{"zone": "32N", "easting0": 454000, "northing0": 5414000,
              "name": "Black Forest (north, Karlsruhe)", "origin": [48.877, 8.373],
              "tile_size_m": 1000, "samples": 101, "blocks": ["32N/448/5408/16"]}],
            "manifests": []}}"#;
        vec![
            (
                "https://files.invalid/worlds/grid/latest".into(),
                b"v1".to_vec(),
            ),
            (
                "https://files.invalid/worlds/grid/v1/root.json".into(),
                root.as_bytes().to_vec(),
            ),
        ]
    }

    fn opened(
        _: &mut World,
        spec: &str,
        start: Option<ocw_worldstore::world_list::StartAt>,
    ) -> Result<String, String> {
        Ok(format!("{spec} {start:?}"))
    }

    /// An app riding the Black Forest zone now (a free ride on two named
    /// roads), with the server's list from memory.
    fn app() -> App {
        let road = |id: u64, pts: Vec<[f64; 2]>, name: &str| Edge {
            id: EdgeId(id),
            from: VertexId(0),
            to: VertexId(1),
            points: pts,
            class: RoadClass::Tertiary,
            name: Some(name.into()),
            width_m: 6.0,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            osm_way: id as i64,
            bike: ocw_world::graph::BikeAccess::Open,
            profile: Vec::new(),
        };
        let graph = RoadGraph {
            vertices: vec![[-2000.0, 0.0], [2000.0, 0.0]],
            edges: vec![
                road(1, vec![[-2000.0, 0.0], [2000.0, 0.0]], "Talstrasse"),
                road(2, vec![[1500.0, -2000.0], [1500.0, 2000.0]], "Hauptstrasse"),
            ],
            boundary_vertices: Default::default(),
        };
        let net = Arc::new(ocw_world::RoadNetwork::new(graph));
        let c = ClientCore::free_ride(net, "Ada Rider", ocw_core::RiderProfile::default())
            .with_projection(Projection::Utm(frame()));
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .insert_resource(TestClient(c))
            .insert_resource(crate::RideAccess {
                client,
                client_mut,
                send: |_, _| {},
            })
            .insert_resource(crate::world_list::memory_source(
                "https://files.invalid/worlds/catalogue.json",
                site(),
                opened,
            ))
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

    /// Spec 3.2.1 *Start point on the globe*: in the world ridden now the
    /// picked point snaps to the road the ride will start on – its name
    /// and distance shown, the road point marked on the globe –, and the
    /// roads near the camera are there to pick a street; outside the
    /// built zone "Not built yet", the pin red, nothing snapped.
    #[test]
    fn a_pick_snaps_to_the_road_the_ride_starts_on() {
        let mut app = app();
        // 120 m west of the Hauptstrasse, 300 m south of the Talstrasse.
        let (lat, lon) = frame().unproject([1380.0, 300.0]);
        let said = run(&mut app, &format!("world.pick {lat} {lon}"));
        assert!(said.contains("Hauptstrasse"), "{said}");
        assert!(said.contains("--start 1380,300"), "{said}");
        let m = app.world().resource::<StreamedWorldsMenu>().0.clone();
        let p = m.pick.clone().unwrap();
        let rows = pick_rows(&p, &Default::default());
        assert_eq!(rows[0].label, START_POINT);
        assert_eq!(rows[0].value.as_deref(), Some("Hauptstrasse, 120 m off"));
        assert_eq!(rows[1].label, RIDE_FROM_HERE);
        let marks = app.world().resource::<GlobeMarks>().clone();
        assert!(marks.built);
        let (slat, slon) = marks.snapped.unwrap();
        let on_road = frame().project(slat, slon);
        assert!((on_road[0] - 1500.0).abs() < 0.5 && (on_road[1] - 300.0).abs() < 0.5);
        assert!(
            app.world()
                .resource::<GlobeView>()
                .bar
                .as_deref()
                .is_some_and(|b| b.contains("Hauptstrasse"))
        );
        // The roads near a camera 5 km above.
        let roads = roads_near(app.world(), lat, lon, 3000.0);
        assert_eq!(roads.len(), 2);
        // Outside: not built, nothing snapped.
        let said = run(&mut app, "world.pick 48.86 2.35");
        assert!(said.starts_with(NOT_BUILT), "{said}");
        let marks = app.world().resource::<GlobeMarks>().clone();
        assert!(!marks.built && marks.snapped.is_none());
        // A point of the zone far from every road: no name, the ride
        // still starts on the nearest road.
        let (lat, lon) = frame().unproject([-5000.0, -5000.0]);
        let said = run(&mut app, &format!("world.pick {lat} {lon}"));
        assert!(said.contains("road nearest"), "{said}");
        assert!(app.world().resource::<GlobeMarks>().snapped.is_none());
    }

    /// The start room's card has the button and names the map.
    #[test]
    fn the_globes_line_in_the_room() {
        assert_eq!(
            in_the_room("Earth: start on Hauptstrasse (48.8 N, 8.2 E) - Ride from here"),
            "Start on Hauptstrasse (48.8 N, 8.2 E)"
        );
        assert_eq!(
            in_the_room("Not built yet (1 N, 2 E)"),
            "Not built yet (1 N, 2 E)"
        );
    }

    /// Offline after the list was loaded: picks still find the zone (the
    /// last list is kept for the globe); never loaded: nothing told.
    #[test]
    fn offline_picks_use_the_last_list() {
        let mut app = app();
        app.insert_resource(crate::world_list::offline_source(
            "https://files.invalid/worlds/catalogue.json",
            opened,
        ));
        crate::world_list::refresh(app.world_mut()).unwrap();
        app.update();
        let m = app.world().resource::<StreamedWorldsMenu>().0.clone();
        assert!(matches!(m.state, ListState::Failed(_)), "{:?}", m.state);
        let (lat, lon) = frame().unproject([1380.0, 300.0]);
        let said = run(&mut app, &format!("world.pick {lat} {lon}"));
        assert!(said.contains("--start 1380,300"), "{said}");
        app.world_mut().resource_mut::<StreamedWorldsMenu>().0 = Default::default();
        let said = run(&mut app, &format!("world.pick {lat} {lon}"));
        assert!(said.contains("not loaded"), "{said}");
    }
}
