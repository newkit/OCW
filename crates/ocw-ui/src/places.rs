//! World → *Where to ride* in both apps (spec 4.7.5 W4 (c), stage E6;
//! 3.2.1 *World menu*): the search over the streamed map's places, the
//! featured, recent and near places and *About this place*. The pure
//! model and rows are [`ocw_client::menu::places`]; this is the glue: the
//! places files of the name index (E4) fetched when the page opens
//! ([`crate::globe_names`]'s store and fetcher), the search row typed
//! into ([`capture`]), the recent places in the setting
//! `world.recent_places`, and the commands:
//!
//! - `place.type` – type into the search row (Enter keeps the text, Esc
//!   clears it);
//! - `place.search TEXT` – search without typing (a phone, the tests);
//! - `place.go "NAME" LAT LON` – ride from the road nearest the place
//!   (located in the listed worlds as a globe pick, remembered as recent,
//!   then `world.open SPEC --start X,Z`);
//! - `place.list` – what the page lists.

use bevy::input::keyboard::KeyboardInput;
use bevy::prelude::*;
use clap::{Arg, ArgAction, Command};
use ocw_client::menu::join::TextField;
use ocw_client::menu::model::Page as MenuPage;
use ocw_client::menu::pages::{Activate, Page, Row};
use ocw_client::menu::places::{
    self, AboutPlace, GO_COMMAND, Place, PlacesInfo, RECENT_KEY, SEARCH_COMMAND, TYPE_COMMAND,
};
use ocw_render::RideView;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
use ocw_worldstore::world_list::ListedKind;

use crate::globe_names::{GlobeNames, NameFetch};
use crate::join::FieldEnd;
use crate::world_list::StreamedWorldsMenu;

/// The search row and its results.
#[derive(Resource, Default)]
pub struct PlacesMenu {
    pub field: TextField,
    pub typing: bool,
    /// The text searched for.
    pub query: String,
    pub results: Vec<Place>,
    /// What the results were made from: the query, the name store's
    /// revision, the worlds' name files.
    made: Option<(String, u64, usize)>,
}

impl PlacesMenu {
    /// Starts typing (the text kept, the cursor at its end).
    pub fn start(&mut self) {
        self.field = TextField::new(&self.query);
        self.typing = true;
    }
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<PlacesMenu>()
        .add_systems(Update, (ask_files, update_results).chain())
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new(TYPE_COMMAND)
                .about("World -> Where to ride: type into the search row (Enter keeps it, Esc clears it)"),
            |world, _| {
                world.resource_mut::<PlacesMenu>().start();
                Ok(String::new())
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new(SEARCH_COMMAND)
                .about("World -> Where to ride: search the map's places for TEXT (none: clear the search)")
                .arg(Arg::new("text").num_args(0..).action(ArgAction::Append)),
            |world, m| {
                let text: Vec<String> = m
                    .get_many::<String>("text")
                    .map(|v| v.cloned().collect())
                    .unwrap_or_default();
                let mut p = world.resource_mut::<PlacesMenu>();
                p.query = text.join(" ").trim().to_owned();
                p.typing = false;
                p.made = None;
                Ok(String::new())
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new(GO_COMMAND)
                .about("Ride from the road nearest a place: place.go \"NAME\" LAT LON (World -> Where to ride)")
                .arg(Arg::new("name").required(true))
                .arg(Arg::new("lat").required(true).allow_negative_numbers(true))
                .arg(Arg::new("lon").required(true).allow_negative_numbers(true))
                .arg(
                    Arg::new("room")
                        .long("room")
                        .value_name("ID")
                        .help("ride there in this room of the server"),
                ),
            |world, m| {
                let num = |k: &str| -> Result<f64, String> {
                    m.get_one::<String>(k)
                        .ok_or_else(|| format!("{k} missing"))?
                        .parse::<f64>()
                        .map_err(|_| format!("{k}: not a number"))
                };
                let name = m.get_one::<String>("name").cloned().unwrap_or_default();
                let place = Place::new(&name, "", num("lat")?, num("lon")?);
                go_in(world, &place, m.get_one::<String>("room").map(String::as_str))
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("place.list")
                .about("World -> Where to ride: the search's results, the featured, recent and near places"),
            |world, _| Ok(list_text(world)),
        ));
}

/// Rides from the road nearest `p`: located in the listed worlds (as a
/// globe pick), remembered as recent, then the world's `world.open`.
pub fn go(world: &mut World, p: &Place) -> Result<String, String> {
    go_in(world, p, None)
}

/// [`go`], in the server's room `room` (`room.join`, [`crate::rooms`]).
pub fn go_in(world: &mut World, p: &Place, room: Option<&str>) -> Result<String, String> {
    if !(p.lat.is_finite() && p.lon.is_finite())
        || !(-90.0..=90.0).contains(&p.lat)
        || !(-180.0..=180.0).contains(&p.lon)
    {
        return Err("place.go: LAT LON in degrees".into());
    }
    let pick = crate::start_pick::pick_at(world, p.lat, p.lon);
    let line = pick.ride_line().map(|alone| match room {
        Some(r) => ocw_client::menu::rooms::join_line(r, p.lat, p.lon),
        None => alone,
    });
    let Some(line) = line else {
        let why = format!(
            "{}: {}",
            p.name,
            pick.bar_text(crate::settings::units(world))
        );
        crate::world_list::say(world, why.clone());
        return Err(why);
    };
    let recent = places::remember(&recent(world), p);
    crate::settings::save_setting(world, RECENT_KEY, &places::format_recent(&recent));
    info!(place = %p.name, %line, "ride from a place");
    world.resource_mut::<ConsoleState>().queue(line.clone());
    Ok(format!("{} -> {line}", p.name))
}

/// The recent places of the setting.
pub fn recent(world: &World) -> Vec<Place> {
    world
        .get_resource::<crate::settings::UserSettings>()
        .map(|u| places::parse_recent(&u.value(RECENT_KEY).to_string()))
        .unwrap_or_default()
}

/// Whether one of the place pages is open.
fn on_place_pages(world: &World) -> bool {
    world
        .get_resource::<crate::menu::MenuState>()
        .is_some_and(|m| {
            m.menu.is_open()
                && matches!(
                    m.menu.page(),
                    Some(MenuPage::Sub(p)) if p == Page::Worlds || p.is_place_page()
                )
        })
}

/// Where the rider is on the map (`None`: a test route).
pub fn here(world: &World) -> Option<(f64, f64)> {
    world
        .get_resource::<RideView>()
        .and_then(|v| v.position)
        .map(|p| (p.0, p.1))
        .filter(|p| p.0.is_finite() && p.1.is_finite())
}

/// The server's rooms with where the rider is now.
fn rooms_now(
    world: &World,
    rooms: &ocw_client::menu::rooms::RoomsNow,
) -> ocw_client::menu::rooms::RoomsNow {
    ocw_client::menu::rooms::RoomsNow {
        here: here(world),
        ..rooms.clone()
    }
}

/// The places files are asked for while the pages are open (and while
/// typing): every listed square's, the nearest first.
fn ask_files(world: &mut World, mut last: Local<Option<(u64, usize)>>) {
    let typing = world.resource::<PlacesMenu>().typing;
    if !(typing || on_place_pages(world)) || !world.contains_resource::<NameFetch>() {
        *last = None;
        return;
    }
    let worlds = world
        .resource::<StreamedWorldsMenu>()
        .0
        .globe_worlds()
        .to_vec();
    let n: usize = worlds.iter().map(|w| w.names.len()).sum();
    let rev = world.resource::<GlobeNames>().store.revision();
    if *last == Some((rev, n)) {
        return;
    }
    *last = Some((rev, n));
    let near = here(world);
    let urls = world
        .resource_mut::<GlobeNames>()
        .store
        .ask_places(&worlds, near);
    crate::globe_names::request(world, urls);
}

/// The search's results follow the text and the files that arrive.
fn update_results(world: &mut World) {
    let rev = world.resource::<GlobeNames>().store.revision();
    let worlds = world
        .resource::<StreamedWorldsMenu>()
        .0
        .globe_worlds()
        .to_vec();
    let n: usize = worlds.iter().map(|w| w.names.len()).sum();
    let key = (world.resource::<PlacesMenu>().query.clone(), rev, n);
    if world.resource::<PlacesMenu>().made.as_ref() == Some(&key) {
        return;
    }
    let files = world.resource::<GlobeNames>().store.place_files(&worlds);
    let areas = crate::regions::index(world);
    let results = places::search(&files, areas.as_deref(), &key.0);
    let mut p = world.resource_mut::<PlacesMenu>();
    p.results = results;
    p.made = Some(key);
}

/// While the search row is typed into: this frame's keys are its; each
/// key searches again. `true`: the input was taken (`false`: a tap left
/// the field and the menu takes it, `crate::text_entry`).
pub fn capture(world: &mut World) -> bool {
    #[derive(Resource, Default)]
    struct Cursor(bevy::ecs::message::MessageCursor<KeyboardInput>);
    world.init_resource::<Cursor>();
    let typed: Vec<KeyboardInput> = world.resource_scope(|world, mut c: Mut<Cursor>| {
        world
            .get_resource::<Messages<KeyboardInput>>()
            .map(|m| c.0.read(m).cloned().collect())
            .unwrap_or_default()
    });
    if !world.get_resource::<PlacesMenu>().is_some_and(|p| p.typing) {
        return false;
    }
    let mut frame = crate::text_entry::frame(world, typed);
    {
        let mut p = world.resource_mut::<PlacesMenu>();
        let p = p.as_mut();
        let (_, end) = frame.edit(&mut p.field);
        match end {
            Some(FieldEnd::Enter) => p.typing = false,
            Some(FieldEnd::Escape) => {
                p.typing = false;
                p.field.clear();
            }
            None => {}
        }
        p.query = p.field.text.trim().to_owned();
    }
    crate::text_entry::finish(world, frame)
}

/// What the pages list now.
pub fn info(world: &World) -> PlacesInfo {
    let menu = world.get_resource::<StreamedWorldsMenu>();
    let (worlds, listed) = menu.map_or((Vec::new(), false), |m| {
        let s = &m.0;
        (
            s.globe_worlds().to_vec(),
            matches!(s.state, ocw_client::menu::streamed::ListState::Loaded(_))
                || !s.last.is_empty(),
        )
    });
    let files = world
        .get_resource::<GlobeNames>()
        .map(|n| n.store.place_files(&worlds))
        .unwrap_or_default();
    let loading = world
        .get_resource::<GlobeNames>()
        .is_some_and(|n| n.store.places_coming(&worlds));
    let here = here(world);
    let (query, typing, results) = world
        .get_resource::<PlacesMenu>()
        .map(|p| {
            (
                p.query.clone(),
                p.typing.then(|| p.field.shown(true, "")),
                p.results.clone(),
            )
        })
        .unwrap_or_default();
    let near = here
        .map(|(la, lo)| places::near(&files, la, lo))
        .unwrap_or_default();
    let about = about(world, here, &files, &worlds);
    let units = crate::settings::units(world);
    let mut about = about;
    about.units = units;
    let mut rooms = menu
        .map(|m| rooms_now(world, &m.0.rooms))
        .unwrap_or_default();
    rooms.units = units;
    PlacesInfo {
        units,
        query,
        typing,
        results,
        recent: recent(world),
        near,
        here,
        worlds,
        listed,
        loading,
        about,
        rooms,
    }
}

/// *About this place* where the rider is.
fn about(
    world: &World,
    here: Option<(f64, f64)>,
    files: &[std::sync::Arc<ocw_world::grid::names::NameIndex>],
    worlds: &[ocw_worldstore::world_list::ListedWorld],
) -> AboutPlace {
    let mut a = AboutPlace {
        position: here,
        ..AboutPlace::default()
    };
    if let Some((lat, lon)) = here {
        a.place = places::place_at(files, lat, lon).map(|(p, d)| (p.name, d));
        a.area_path = crate::regions::index(world).and_then(|ix| {
            let mut v: Vec<String> = ix
                .areas_at(lat, lon)
                .into_iter()
                .rev()
                .map(|a| a.display_name())
                .collect();
            v.dedup();
            (!v.is_empty()).then(|| v.join(" › "))
        });
        if let Some(i) = ocw_worldstore::world_list::locate(worlds, lat, lon).map(|(i, _)| i) {
            let w = &worlds[i];
            a.version = Some(match &w.kind {
                ListedKind::Grid { version, zone } => format!("{version} ({zone})"),
                ListedKind::Earth { version, zone } => format!("earth {version} ({zone})"),
                ListedKind::Package { id, version } => format!("{id} v{version}"),
            });
        }
        a.sources = vec![
            "Roads, places: © OpenStreetMap contributors (ODbL)".into(),
            "Areas: OpenStreetMap boundaries (ODbL)".into(),
        ];
    }
    if let (Some(tm), Some(p)) = (
        world.get_resource::<crate::timemachine::TimeMachine>(),
        world.get_resource::<crate::timemachine::WorldPlace>(),
    ) && let Some(t) = &tm.0.time
    {
        a.local_time = Some(format!("{t} ({})", p.zone.id()));
    }
    a
}

/// The rows of *Where to ride*, the same in both apps: a globe pick's
/// (*Start point*, *Ride from here*), then the places' and *Download for
/// offline*, and the retry row when the built map's list did not come.
/// No worlds (4.7.5 E6 part 2: one world; O2).
pub fn where_rows(world: &World) -> Vec<Row> {
    let menu = world.get_resource::<StreamedWorldsMenu>();
    let mut out = menu
        .and_then(|m| {
            m.0.pick
                .as_ref()
                .map(|p| ocw_client::menu::streamed::pick_rows(p, &rooms_now(world, &m.0.rooms)))
        })
        .unwrap_or_default();
    let mut of_places = places::where_rows(&info(world));
    if crate::room::in_room(world) {
        // *Near me* and *About this place* speak of the ride (spec 3.2.8).
        of_places.retain(|r| {
            !matches!(
                r.confirm,
                Some(Activate::Open(Page::PlacesNear | Page::PlaceInfo))
            )
        });
    }
    out.extend(of_places);
    if let Some(m) = menu {
        out.extend(ocw_client::menu::streamed::status_rows(&m.0));
    }
    out
}

/// The rows of the place pages.
pub fn rows(world: &World, page: Page) -> Vec<Row> {
    let info = info(world);
    match page {
        Page::PlacesFeatured => places::featured_rows(&info),
        Page::PlacesRecent => places::recent_rows(&info),
        Page::PlacesNear => places::near_rows(&info),
        // No *Region*, no *World details* (4.7.5 E6 part 2: one world).
        Page::PlaceInfo => places::about_rows(&info.about),
        _ => Vec::new(),
    }
}

/// `place.list`.
pub fn list_text(world: &World) -> String {
    let i = info(world);
    let line = |p: &Place| format!("  {} ({}) {:.4}, {:.4}", p.name, p.detail, p.lat, p.lon);
    let mut out = String::new();
    if !i.query.is_empty() {
        out.push_str(&format!("search \"{}\":\n", i.query));
        for p in &i.results {
            out.push_str(&line(p));
            out.push('\n');
        }
    }
    out.push_str("featured:\n");
    for p in places::featured() {
        out.push_str(&line(&p));
        out.push('\n');
    }
    out.push_str("recent:\n");
    for p in &i.recent {
        out.push_str(&line(p));
        out.push('\n');
    }
    out.push_str("near:\n");
    for (p, d) in &i.near {
        out.push_str(&format!("{} {d:.1} km\n", line(p)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_list::WorldListSource;
    use ocw_client::menu::pages::Activate;
    use ocw_client::menu::streamed::ListState;
    use std::sync::Arc;

    fn bf_zone() -> ocw_worldstore::world_list::ListedWorld {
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

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ocw_render::console::ConsoleCorePlugin))
            .add_message::<KeyboardInput>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<crate::settings::UserSettings>()
            .insert_resource(WorldListSource {
                kept: None,
                url: "https://h.invalid/worlds/catalogue.json".into(),
                fetch: Arc::new(|_, _| {}),
                open: |_, spec, at| Ok(format!("opened {spec} {at:?}")),
            })
            .add_plugins(crate::world_list::WorldListPlugin);
        app.world_mut().resource_mut::<StreamedWorldsMenu>().0.state =
            ListState::Loaded(vec![bf_zone()]);
        app.update();
        app
    }

    fn run(app: &mut App, line: &str) -> String {
        app.world_mut().resource_mut::<ConsoleState>().queue(line);
        app.update();
        app.update();
        app.update();
        app.world().resource::<ConsoleState>().log().join("\n")
    }

    /// Regression (pictures of 2026-12-18): Featured places opened
    /// straight (not through Where to ride) listed every place "world
    /// list not loaded" and `place.go` refused – the list was asked only
    /// on Where to ride. Every place page asks for it now.
    #[test]
    fn the_place_pages_ask_for_the_world_list() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let asked = Arc::new(AtomicUsize::new(0));
        let counter = asked.clone();
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ocw_render::console::ConsoleCorePlugin))
            .add_message::<KeyboardInput>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<crate::settings::UserSettings>()
            .init_resource::<crate::menu::MenuState>()
            .insert_resource(WorldListSource {
                kept: None,
                url: "https://h.invalid/worlds/catalogue.json".into(),
                fetch: Arc::new(move |_, _| {
                    counter.fetch_add(1, Ordering::SeqCst);
                }),
                open: |_, spec, at| Ok(format!("opened {spec} {at:?}")),
            })
            .add_plugins(crate::world_list::WorldListPlugin);
        app.update();
        assert_eq!(asked.load(Ordering::SeqCst), 0, "no menu, no fetch");
        {
            let mut m = app.world_mut().resource_mut::<crate::menu::MenuState>();
            m.menu.apply(ocw_client::menu::model::Action::Open);
            m.menu.apply(ocw_client::menu::model::Action::OpenSub(
                Page::PlacesFeatured,
            ));
        }
        app.update();
        assert_eq!(
            app.world().resource::<crate::menu::MenuState>().menu.page(),
            Some(MenuPage::Sub(Page::PlacesFeatured))
        );
        assert_eq!(asked.load(Ordering::SeqCst), 1, "Featured places asks");
    }

    /// Spec 4.7.5 E6 at the app layer: a featured place's row rides from
    /// there – `place.go` locates it in the listed world, remembers it as
    /// recent and opens the world at its metres (`world.open … --start`);
    /// a place outside what is built refuses and is not remembered.
    #[test]
    fn a_featured_place_rides_from_there_and_becomes_recent() {
        let mut app = app();
        let rows = rows_of(&mut app, Page::PlacesFeatured);
        let bb = rows.iter().find(|r| r.label == "Baden-Baden").unwrap();
        let Some(Activate::Ask(line)) = bb.confirm.clone() else {
            panic!("{bb:?}")
        };
        let log = run(&mut app, &line);
        assert!(log.contains("Baden-Baden -> world.open"), "{log}");
        assert!(
            log.contains("opened https://h.invalid/worlds/grid/v1/root.json#32N Some("),
            "{log}"
        );
        let r = recent(app.world());
        assert_eq!(r.len(), 1, "{r:?}");
        assert_eq!(r[0].name, "Baden-Baden");
        let recent_rows = rows_of(&mut app, Page::PlacesRecent);
        assert_eq!(recent_rows[0].label, "Baden-Baden");
        // Teide is not in the listed worlds: refused, not remembered.
        let log = run(&mut app, "place.go \"Teide\" 28.2724 -16.6425");
        assert!(log.contains("Not built yet"), "{log}");
        assert_eq!(recent(app.world()).len(), 1);
    }

    fn rows_of(app: &mut App, page: Page) -> Vec<Row> {
        rows(app.world(), page)
    }

    /// The search row is typed into: each key searches again (the places
    /// of the name files here), Esc clears; `place.search` does the same
    /// without typing.
    #[test]
    fn the_search_row_is_typed_and_searches() {
        let mut app = app();
        run(&mut app, "place.type");
        assert!(app.world().resource::<PlacesMenu>().typing);
        for c in "kar".chars() {
            let t = c.to_string();
            app.world_mut().write_message(KeyboardInput {
                key_code: KeyCode::KeyA,
                logical_key: bevy::input::keyboard::Key::Character(t.clone().into()),
                state: bevy::input::ButtonState::Pressed,
                text: Some(t.into()),
                repeat: false,
                window: Entity::PLACEHOLDER,
            });
            assert!(capture(app.world_mut()));
        }
        assert_eq!(app.world().resource::<PlacesMenu>().query, "kar");
        let r = where_rows(app.world());
        assert_eq!(r[0].value.as_deref(), Some("kar_"));
        // No name files here (the test has no fetcher): nothing found.
        assert_eq!(r[1].label, "No place found");
        app.world_mut().write_message(KeyboardInput {
            key_code: KeyCode::Escape,
            logical_key: bevy::input::keyboard::Key::Escape,
            state: bevy::input::ButtonState::Pressed,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        assert!(capture(app.world_mut()));
        let p = app.world().resource::<PlacesMenu>();
        assert!(!p.typing && p.query.is_empty());
        run(&mut app, "place.search Baden");
        assert_eq!(app.world().resource::<PlacesMenu>().query, "Baden");
        // About this place without a position: dashes; no region and no
        // world details (one world, 4.7.5 E6 part 2).
        let a = rows_of(&mut app, Page::PlaceInfo);
        assert_eq!(a[0].label, "Place");
        assert!(
            a.iter()
                .all(|r| r.label != "World details" && r.label != "Region"),
            "{a:?}"
        );
        assert_eq!(
            rows_of(&mut app, Page::PlacesNear)[0].label,
            "Not on the map"
        );
    }
}
