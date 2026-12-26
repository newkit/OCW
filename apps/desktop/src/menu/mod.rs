//! In-game menu (spec §3.2.1, increment M1): Esc / Start opens it over the
//! running ride. The ride never pauses: the trainer, the ride time, the
//! recording and a video keep going; while the menu is open the steering
//! falls back to autodrive and junctions take their default exit
//! ([`ClientCore::hold_steering`]), restored on closing.
//!
//! Shared with the browser app since Phase 10 B6 (spec §14 Phase 10): the
//! model and the rows are `ocw_client::menu`, the Bevy glue (input →
//! model → `MenuView`, menu functions as console lines) `ocw_ui::menu`.
//! This module adds the desktop's own pages through [`MenuHooks`]: the
//! world catalog (Change world, About this world), routes, rides, GPX
//! import, workouts from the workouts folder, the rider profiles (god
//! mode's captured pointer is the shared menu's, `ocw_ui::god`).
//!
//! [`ClientCore::hold_steering`]: crate::client::ClientCore::hold_steering

pub mod model;

use bevy::prelude::*;
pub use ocw_ui::menu::{MenuHooks, MenuState};

use crate::ride::RideCatalog;
use crate::settings::RiderProfiles;
use crate::settings::pages as settings_pages;
use model::Page;

/// The shared menu with the desktop's pages.
pub struct MenuPlugin;

impl Plugin for MenuPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(MenuHooks {
            rows: desktop_rows,
            text: |world, page| {
                if let Page::Sub(p) = page {
                    let host = crate::ride::host::text(world, p);
                    if !host.is_empty() {
                        return host;
                    }
                    let files = crate::home::text(world, p);
                    if !files.is_empty() {
                        return files;
                    }
                }
                let streamed = world
                    .get_resource::<RideCatalog>()
                    .map(|c| crate::ride::streamed::shown(world, &c.0))
                    .unwrap_or_default();
                page_text(
                    page,
                    world.get_resource::<RideCatalog>(),
                    &streamed,
                    world
                        .get_resource::<crate::weather::WeatherMenu>()
                        .map(|w| &w.0),
                )
            },
            riders: |world| world.get_resource::<RiderProfiles>().map(|r| &r.riders),
            ..MenuHooks::default()
        });
        if !app.is_plugin_added::<ocw_ui::menu::MenuPlugin>() {
            app.add_plugins(ocw_ui::menu::MenuPlugin);
        }
    }
}

/// The rows of the desktop's own pages: the World and the Ride / Navi
/// lists (from the ride catalog).
fn desktop_rows(world: &World, page: settings_pages::Page) -> Option<Vec<settings_pages::Row>> {
    // The start choice (spec 3.2.4).
    if page == settings_pages::Page::Start {
        return Some(crate::start::rows(world));
    }
    // The OCW folder and its questions (spec 3.2.4a).
    if let Some(rows) = crate::home::rows(world, page) {
        return Some(rows);
    }
    // Ride → Host a ride and the hosting's join link.
    if let Some(rows) = crate::ride::host::rows(world, page) {
        return Some(rows);
    }
    let empty = crate::ride::pages::Catalog::default();
    let catalog = world.get_resource::<RideCatalog>().map_or(&empty, |c| &c.0);
    if page.is_world_page() {
        let tm = world
            .get_resource::<crate::timemachine::TimeMachine>()
            .map(|t| t.0.clone())
            .unwrap_or_default();
        let weather = world
            .get_resource::<crate::weather::WeatherMenu>()
            .map(|w| w.0.clone())
            .unwrap_or_default();
        let streamed = crate::ride::streamed::shown(world, catalog);
        let mut rows = crate::ride::world::rows_with(page, catalog, &streamed, &tm, &weather);
        // Where to ride (spec 4.7.5 E6): the places and Download for
        // offline, the same rows as in the browser; no worlds (one world,
        // E6 part 2).
        if page == settings_pages::Page::Worlds {
            rows = ocw_ui::places::where_rows(world);
        }
        // A listed world's direct download link (spec 4.7.4 R-2): in the
        // place of the package line (the World pages' ten-foot rule),
        // never instead of who signed it.
        if let settings_pages::Page::World(i) = page
            && let Some(w) = catalog.worlds.get(i)
            && w.blocked.is_none()
            && let Some(row) = crate::regions::world_download_row(world, w)
        {
            match rows.iter().position(|r| r.label == "Package") {
                Some(at) => rows[at] = row,
                None if rows.len() < ocw_client::menu::model::MAX_ITEMS - 1 => rows.push(row),
                None => {}
            }
        }
        return Some(rows);
    }
    if page.is_ride_page() {
        let mut rows = crate::ride::pages::rows(page, catalog);
        // The import dialog's off-road rule above the files (2.7 Q3 (d)).
        if page == settings_pages::Page::GpxImport
            && let Some(us) = world.get_resource::<ocw_ui::settings::UserSettings>()
        {
            rows.splice(0..0, crate::ride::pages::off_road_rows(&us.settings));
        }
        return Some(rows);
    }
    None
}

/// Text of a page beyond its fixed description (a data source's notice).
fn page_text(
    page: Page,
    catalog: Option<&RideCatalog>,
    streamed: &ocw_client::menu::streamed::StreamedWorlds,
    weather: Option<&crate::weather::WeatherState>,
) -> Vec<String> {
    let clear = crate::weather::WeatherState::default();
    match (page, catalog) {
        (Page::Sub(p), Some(c)) if p.is_world_page() => {
            crate::ride::world::text_with(p, &c.0, streamed, weather.unwrap_or(&clear))
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Args;
    use crate::connection::{ClientState, ConnectionPlugin};
    use bevy::input::mouse::AccumulatedMouseMotion;
    use clap::Parser;
    use ocw_client::menu::hint;
    use ocw_render::RideView;
    use ocw_render::console::ConsoleCorePlugin;
    use ocw_render::console::ConsoleState;
    use ocw_render::menu::{InputContext, MenuPointer, MenuPointerEvent, MenuView};
    use ocw_world::Route;

    /// Every sub page (a new one must be added here: the match below does
    /// not compile otherwise).
    fn all_sub_pages() -> Vec<settings_pages::Page> {
        use ocw_render::navi_screens::NaviScreen as Screen;
        use settings_pages::Page::*;
        let all = vec![
            Controls,
            Trainer,
            Strava,
            Display,
            Audio,
            Riders,
            Rider(0),
            Workshop,
            Bike(0),
            WorldHome,
            Worlds,
            World(0),
            WorldRoutes(0),
            WorldParts(0),
            WorldInfo,
            WorldSun,
            WorldSources,
            WorldSource(0),
            Weather,
            Routes,
            Rides,
            GpxImport,
            GpxPreview,
            Workouts,
            Voice,
            VoiceDevices,
            VoiceParticipants,
            VoiceRider(0),
            VoiceBlocked,
            VoiceSelect,
            AudioVoice,
            EchoTest,
            TimeMachine,
            WeatherPresets,
            WeatherCustom,
            WeatherAir,
            WeatherReal,
            RidingAids,
            Folders,
            FilesMove,
            FilesMigrate,
            Graphics,
            ViewDistance,
            WorldDetail,
            Photographer,
            Performance,
            Vr,
            NaviScreens,
            NaviList,
            NaviScreen(Screen::Climb),
            NaviScreen(Screen::Own(1)),
            NaviFields(Screen::Ride),
            NaviPick(Screen::Ride, 0),
            NaviPickGroup(Screen::Ride, 0, 5),
            NaviReset,
            RiderList,
            Account,
            UnicornControls,
            UnicornFlight,
            Bots,
            TouchHand,
            Bindings,
            BindGroup(0),
            BindGroup(1),
            BindGroup(2),
            BindGroup(3),
            BindReset,
            Accessibility,
            Camera,
            Hud,
            History,
            HistoryRides,
            HistoryRide(0),
            HistoryClimbs(0),
            HistoryRideFile(0),
            HistoryWeeks,
            HistoryMonths,
            HistoryBests,
            HistoryWaiting,
            StravaWaiting,
            EventRules,
            TrustedKeys,
            TrustedKey(0),
            Devices,
            Steering,
            DeviceSearch,
            Device(0),
            Bridge,
            Ant,
            AntDriver,
            AntAccess,
            Join,
            HostWorld,
            HostRoute,
            HostTime,
            HostWeather,
            HostOptions,
            HostSummary,
            HostLink,
            HostGpx,
            Start,
            Calendar(ocw_client::menu::calendar::Cal::at((2026, 11, 16))),
            CalendarDates(ocw_client::menu::calendar::Cal::at((2026, 11, 16))),
            Season,
            Character,
            CharacterBody,
            CharacterFace,
            CharacterHair,
            CharacterHairAge,
            CharacterFacialHair,
            CharacterMakeup,
            Traffic,
            TrafficMore,
            HeartRate,
            HeartRateScan,
            HeartRateSensor(0),
            Regions,
            RegionLevel(0),
            RegionReady,
            RegionDownloads,
            RegionDownload(0),
            OfflineArea,
            PlacesFeatured,
            PlacesRecent,
            PlacesNear,
            PlaceInfo,
        ]
        .into_iter()
        .chain(ocw_client::menu::character::Attr::ALL.map(CharacterPick))
        .collect::<Vec<_>>();
        for p in &all {
            match p {
                Controls | Trainer | Strava | Display | Audio | Riders | Rider(_) | Workshop
                | Bike(_) | WorldHome | Worlds | World(_) | WorldRoutes(_) | WorldParts(_)
                | WorldInfo | WorldSun | WorldSources | WorldSource(_) | Weather | Routes
                | Rides | GpxImport | GpxPreview | Workouts | Voice | VoiceDevices
                | VoiceParticipants | VoiceRider(_) | VoiceBlocked | VoiceSelect | AudioVoice
                | EchoTest | TimeMachine | WeatherPresets | WeatherCustom | WeatherAir
                | WeatherReal | RidingAids | Bots | Folders | FilesMove | FilesMigrate
                | Graphics | ViewDistance | WorldDetail | Photographer | Performance | Vr
                | NaviScreens | NaviList | NaviScreen(_) | NaviFields(_) | NaviPick(..)
                | NaviPickGroup(..) | NaviReset | RiderList | UnicornControls | UnicornFlight
                | TouchHand | Bindings | BindGroup(_) | BindReset | Accessibility | Camera
                | Hud | History | HistoryRides | HistoryRide(_) | HistoryClimbs(_)
                | HistoryRideFile(_) | HistoryWeeks | HistoryMonths | HistoryBests
                | HistoryWaiting | StravaWaiting | EventRules | Account | TrustedKeys
                | TrustedKey(_) | Join | HostWorld | HostRoute | HostTime | HostWeather
                | HostOptions | HostSummary | HostLink | HostGpx | Start | Devices | Steering
                | DeviceSearch | Device(_) | Bridge | Ant | AntDriver | AntAccess | Calendar(_)
                | CalendarDates(_) | Season | Character | CharacterBody | CharacterFace
                | CharacterHair | CharacterHairAge | CharacterFacialHair | CharacterMakeup
                | CharacterPick(_) | Traffic | TrafficMore | HeartRate | HeartRateScan
                | HeartRateSensor(_) | Regions | RegionLevel(_) | RegionReady | RegionDownloads
                | RegionDownload(_) | PlacesFeatured | PlacesRecent | PlacesNear | PlaceInfo
                | OfflineArea => {}
            }
        }
        all
    }

    /// Regression (scene `menu-ride`): the Ride page ran off the bottom of
    /// a 1280x720 window and "Back" was cut off. Every page fits into the
    /// panel at 16:9 (all sizes are in % of the window height, so this
    /// holds for 1280x720 and every larger 16:9 window) with all its text;
    /// sub pages with as many items as a page can have (paged lists).
    #[test]
    fn every_menu_page_fits_a_16_9_window_with_its_text() {
        use ocw_render::menu::{PANEL_MAX_VH, fitted_paragraphs, page_height_vh};
        let aspect = 16.0 / 9.0;
        // Every page is measured; the failures are listed together.
        let mut too_tall = Vec::new();
        let mut check = |view: MenuView| {
            let h = page_height_vh(&view, aspect, view.text.len());
            if h > PANEL_MAX_VH || fitted_paragraphs(&view, aspect) != view.text.len() {
                too_tall.push(format!("{}: {h:.1} vh", view.title));
            }
        };
        let pages = [
            Page::Top,
            Page::Ride,
            Page::Events,
            Page::HostBrowser,
            Page::Navi,
            Page::Settings,
            Page::ConfirmRestart,
            Page::ConfirmQuit,
            Page::ConfirmSwitch,
            Page::ConfirmEvent,
            Page::ConfirmDelete,
            Page::ConfirmRegionDelete,
            Page::ConfirmRegionCancel,
        ];
        let sub = all_sub_pages().into_iter().map(Page::Sub);
        for page in pages.into_iter().chain(sub) {
            let def = page.def();
            // The weather pages with their longest status (a storm,
            // simulated, in a transition, set by the host).
            let mut weather = crate::weather::WeatherState {
                now: ocw_weather::presets::preset("storm"),
                mode: Some(ocw_weather::Mode::Simulated),
                sim_seed: 99_999,
                target: Some((ocw_weather::presets::preset("heavy-snow").unwrap(), 899.0)),
                control: "the host".into(),
                ..Default::default()
            };
            weather.ground = ocw_weather::Ground::settled(&weather.now.unwrap());
            let grid = match page {
                Page::Sub(settings_pages::Page::WeatherPresets) => {
                    Some(crate::weather::grid(&weather))
                }
                // The character editor's tiles (spec §14 Phase 4, 4N).
                Page::Sub(settings_pages::Page::CharacterPick(a)) => Some(
                    ocw_client::menu::character::grid(a, &ocw_client::riders::Rider::default()),
                ),
                _ => None,
            };
            // The calendar (spec §14 Phase 9 S9a): its days and buttons, the
            // longest day line, read-only.
            let cal_info = ocw_client::menu::calendar::CalendarInfo::default();
            let calendar = match page {
                Page::Sub(settings_pages::Page::Calendar(c)) => {
                    let rows = ocw_client::menu::calendar::rows(&c, &cal_info);
                    Some((
                        ocw_client::menu::calendar::view(&c, &cal_info, &rows),
                        rows.iter()
                            .map(model::row_label)
                            .chain(["Back".to_owned()])
                            .collect::<Vec<_>>(),
                    ))
                }
                _ => None,
            };
            let items: Vec<String> = match page {
                Page::Sub(_) if calendar.is_some() => calendar.as_ref().unwrap().1.clone(),
                // A grid: its cells.
                Page::Sub(_) if grid.is_some() => grid
                    .as_ref()
                    .unwrap()
                    .cells
                    .iter()
                    .map(|c| c.label.clone())
                    .collect(),
                // The pages with a chart have fixed rows: a ride's (laps
                // and climbs, export or delete, Back; spec 14 Phase 7, 7A –
                // the Strava line of v5.07 is one more: with it the
                // longest numbers lose their last paragraph) and the bests
                // (four and Back).
                Page::Sub(settings_pages::Page::HistoryRide(_)) => (0..3)
                    .map(|i| format!("Setting {i}:  < some value >"))
                    .collect(),
                Page::Sub(settings_pages::Page::HistoryBests) => (0..5)
                    .map(|i| format!("Setting {i}:  < some value >"))
                    .collect(),
                // The GPX preview (spec 2.7): its rows and Back.
                Page::Sub(settings_pages::Page::HostGpx) => {
                    ocw_client::gpx_host::rows(&gpx_preview())
                        .iter()
                        .map(model::row_label)
                        .chain(["Back".to_owned()])
                        .collect()
                }
                // The browser's import of the same preview, with Cancel.
                Page::Sub(settings_pages::Page::GpxPreview) => {
                    ocw_client::menu::gpx_preview::rows(&browser_gpx_preview())
                        .iter()
                        .map(model::row_label)
                        .chain(["Back".to_owned()])
                        .collect()
                }
                // The character editor's pages (side panel): their own
                // rows, as the menu labels them (spec §14 Phase 4, 4N).
                Page::Sub(p) if ocw_client::menu::character::is_editor_page(p) => {
                    ocw_client::menu::character::rows(p, &ocw_client::riders::Rider::default())
                        .iter()
                        .map(model::row_label)
                        .chain(["Back".to_string()])
                        .collect()
                }
                // A full page of a paged list: rows, Previous, Next, Back.
                Page::Sub(_) => (0..model::MAX_ITEMS)
                    .map(|i| format!("Setting {i}:  < some value >"))
                    .collect(),
                // The desktop's items (the browser's are checked below).
                _ => def
                    .items
                    .iter()
                    // The Ride page's longest mode: hosting.
                    .filter(|i| {
                        model::Platform::Desktop.shows(i)
                            && !matches!(i.when, model::When::Alone | model::When::Joined)
                    })
                    .map(|i| i.label.to_string())
                    .collect(),
            };
            // The longest dynamic text a page gets: the OSM notice; a ride
            // of the training history: its numbers and the power curve.
            let catalog = RideCatalog(crate::ride::world::tests::catalog());
            let history_text = match page {
                Page::Sub(settings_pages::Page::HistoryRide(_)) => vec![
                    "142.3 km in 10:22:05 (moving 10:20:11), 2512 m up, 4060 kJ, 1328 hearts.".to_string(),
                    "Power 215 W, NP 231 W, max 1640 W; heart rate 142 / 171 bpm; 12 crashes; rider 92 %, bike 88 %; workout: Over-unders with a long n...".to_string(),
                ],
                // Into a ride and out of it (spec 3.2.8) at their longest.
                Page::ConfirmEndHosted => ocw_client::menu::room::end_hosted_text(
                    ocw_client::menu::model::RideMode::Hosting { riders: 129 },
                    &ocw_client::menu::room::Keeping::Short("under 10 min and 1.5 km".into()),
                ),
                Page::EndRide => ocw_client::menu::room::end_text(
                    ocw_client::menu::model::RideMode::Hosting { riders: 129 },
                    &ocw_client::menu::room::Keeping::Short("under 10 min and 1.5 km".into()),
                ),
                Page::RideEnded => vec![
                    "142.3 km in 10:22:05, 2512 m up".to_string(),
                    "Average speed 13.7 km/h".to_string(),
                    "Power 215 W on average, 1640 W at most".to_string(),
                    "Heart rate 142 bpm on average, 171 bpm at most".to_string(),
                    "Cadence 84 rpm on average".to_string(),
                ],
                Page::NotStarted => ocw_client::menu::room::failed_text(
                    "Could not load the ride: https://worlds.example.org/grids/liechtenstein-and-the-valley/2026-12-24/root.json: error sending the request (dns error: failed to lookup address information: Temporary failure in name resolution)",
                ),
                // The delete question with everything it can say (7A).
                Page::ConfirmDelete => vec![
                    "The ride (142.3 km in Black Forest - north - Route t...) leaves the training history and its FIT file is deleted. This cannot be undone.".to_string(),
                    "Kept: its 12 Strava recordings and its 48 photos in your activities folder. Not on Strava yet: they still wait there and are uploaded once Strava is set up.".to_string(),
                ],
                // World → Regions (spec 4.7.4 R-2): its longest lines, and
                // the questions with the longest name.
                Page::Sub(p) if ocw_client::menu::regions::is_regions_page(p) => {
                    regions_text(Some(p), "")
                }
                Page::ConfirmRegionDelete => regions_text(None, "region delete osm-r62783"),
                Page::ConfirmRegionCancel => regions_text(None, "region cancel osm-r62783"),
                // The GPX preview with everything it can say (spec 2.7).
                Page::Sub(settings_pages::Page::HostGpx) => {
                    ocw_client::gpx_host::text(&gpx_preview())
                }
                Page::Sub(settings_pages::Page::GpxPreview) => {
                    ocw_client::menu::gpx_preview::text(&browser_gpx_preview())
                }
                _ => Vec::new(),
            };
            let chart = match page {
                Page::Sub(
                    settings_pages::Page::HistoryRide(_) | settings_pages::Page::HistoryBests,
                ) => Some(ocw_render::menu::MenuChart {
                    caption: "Power curve (W): bars this ride, lines your best".into(),
                    bars: (0..10)
                        .map(|i| ocw_render::menu::ChartBar {
                            label: "60m".into(),
                            value: 1.0 - i as f32 * 0.05,
                            text: "1240".into(),
                            mark: Some(1.0),
                            best: false,
                        })
                        .collect(),
                }),
                _ => None,
            };
            check(MenuView {
                open: true,
                title: def.title.into(),
                status: match page {
                    Page::Sub(p) if p.is_weather_page() => (0..18)
                        .map(|f| crate::weather::status(p, &weather, f))
                        .max_by_key(|s| s.len())
                        .unwrap(),
                    Page::Sub(settings_pages::Page::HistoryRide(_)) => {
                        "Sat 14 Nov 2026 10:05   Black Forest - north - Route to the Feldberg".into()
                    }
                    // The longest device message (cut to 56).
                    Page::Sub(settings_pages::Page::Devices) => "Wahoo KICKR 0001: connected (smart trainer (Wahoo...".into(),
                    Page::Sub(settings_pages::Page::BindGroup(_)) => {
                        "Conflict: V: Camera reset and Video recording; L: Camera reset and unicorn mode's flight keys".into()
                    }
                    // The focused tile's name (the longest) under the
                    // pictures (spec §14 Phase 4, 4N).
                    Page::Sub(settings_pages::Page::CharacterPick(a)) => {
                        let r = ocw_client::riders::Rider::default();
                        (0..40)
                            .map(|f| ocw_client::menu::character::status(a, &r, f))
                            .max_by_key(|s| s.len())
                            .unwrap_or_default()
                    }
                    Page::Sub(settings_pages::Page::Calendar(_)) => "Read only, set by the organizer · Wed 30 Sep 2026: sunrise 07:22 · sunset 19:14 · day 11 h 52 min · beech in autumn colours · snow line 2,750 m · first quarter".into(),
                    Page::LoadingRide => "Santa Cruz de Tenerife, over the Anaga ridge to Chamorga and back: waiting for the cancelled ride to stop loading".into(),
                    _ => String::new(),
                },
                text: def
                    .text
                    .iter()
                    .map(|&s| s.to_owned())
                    .chain(page_text(page, Some(&catalog), &Default::default(), Some(&weather)))
                    .chain(history_text)
                    .collect(),
                items,
                focused: 0,
                hint: hint(page, 2, 3),
                dimmed: Vec::new(),
                grid,
                marks: Vec::new(),
                // The ride's map beside the chart (7A).
                map: match page {
                    Page::Sub(settings_pages::Page::HistoryRide(_)) => {
                        Some(ocw_render::menu::MenuMap {
                            caption: ocw_client::menu::history::MAP_CAPTION.into(),
                            track: vec![[47.1, 9.5], [47.12, 9.52]],
                            imperial: false,
                            offroad: Vec::new(),
                            outside: Vec::new(),
                        })
                    }
                    Page::Sub(settings_pages::Page::HostGpx) => {
                        ocw_client::gpx_host::map(&gpx_preview(), false)
                    }
                    Page::Sub(settings_pages::Page::GpxPreview) => {
                        ocw_client::menu::gpx_preview::map(&browser_gpx_preview(), false)
                    }
                    _ => None,
                },
                chart,
                emphasis: Vec::new(),
                // The echo test page: wide, with its meters (spec 7.1.14).
                wide: matches!(
                    page,
                    Page::Sub(
                        settings_pages::Page::EchoTest
                            | settings_pages::Page::HostGpx
                            | settings_pages::Page::GpxPreview
                    )
                ),
                calendar: calendar.map(|c| c.0),
                side: matches!(page, Page::Sub(p) if ocw_client::menu::character::is_editor_page(p)),
                scope: page == Page::Sub(settings_pages::Page::EchoTest),
                // World → Regions beside the globe (spec 4.7.4): the
                // normal width, docked right.
                dock_right: matches!(page, Page::Sub(p) if ocw_ui::regions::with_globe(p)),
                // The loading strip with its bar (3.2.8).
                strip: (page == Page::LoadingRide)
                    .then_some(ocw_render::menu::MenuStrip { fraction: Some(0.62) }),
            });
        }
        assert!(
            too_tall.is_empty(),
            "pages taller than {PANEL_MAX_VH} vh: {too_tall:?}"
        );
    }

    /// The GPX preview of Host a ride with its longest report (spec 2.7):
    /// cut, trimmed and thinned, several off-road parts.
    fn gpx_preview() -> ocw_client::gpx_host::GpxHostState {
        ocw_client::gpx_host::GpxHostState::Ready(Box::new(ocw_client::gpx_host::GpxPreview {
            units: Default::default(),
            name: "Bea's very long morning ride over all the passes".into(),
            file: "bea-morning-ride-over-the-passes.gpx".into(),
            world: "Liechtenstein made-up strip".into(),
            length_m: 299_900.0,
            climb_m: 6_420.0,
            on_road_pct: 87.0,
            off_road_parts: 12,
            off_road_m: 38_400.0,
            // A gap the host is asked about (spec 4.7.5 Q5 (c)): the
            // question with three parts and the answer's line.
            cut: vec!["no built road joins the gap after 241 km: the route ends there".into()],
            parts: vec![
                "12 – 112 km".into(),
                "130 – 241 km".into(),
                "248 – 299 km".into(),
            ],
            gap: ocw_world::gpx_import::GapChoice::RideOn,
            trimmed: Some("trimmed near home: 0.5 km at the start, 0.5 km at the end".into()),
            thinned: Some("Thinned to 49876 points (5 m).".into()),
            blocks: (148, 1024),
            trim_near_home: true,
            track: vec![[47.1, 9.5], [47.11, 9.51], [47.12, 9.52]],
            offroad: vec![false, true, false],
            outside: Vec::new(),
        }))
    }

    /// The same preview on the browser's import page (one model).
    fn browser_gpx_preview() -> ocw_client::menu::gpx_preview::GpxPreviewState {
        let ocw_client::gpx_host::GpxHostState::Ready(p) = gpx_preview() else {
            unreachable!()
        };
        ocw_client::menu::gpx_preview::GpxPreviewState {
            phase: ocw_client::menu::gpx_preview::GpxPhase::Ready(p),
            ..Default::default()
        }
    }

    /// The longest text of a Regions page (or of its question for `line`):
    /// a partly built district with a kept neighbour, a measured speed,
    /// the disk line (the globe's bar says its note).
    fn regions_text(page: Option<settings_pages::Page>, line: &str) -> Vec<String> {
        use ocw_client::menu::regions as r;
        use ocw_client::menu::regions::Selection;
        use ocw_worldstore::regions::{RegionStatus, State, Status};
        let index = ocw_client::region_selection::bundled_index().expect("the shipped index");
        let sel = Selection::Area("osm-r62783".into());
        let status = |id: &str, state| RegionStatus {
            id: id.into(),
            name: r::name(&index, &Selection::Area(id.into())),
            state: Some(state),
            done: 450_000_000,
            total: 451_000_000,
            update: None,
            worlds: vec!["black-forest--middle".into()],
        };
        let downloads = Status {
            regions: vec![
                status("osm-r62587", State::Done),
                status("osm-r62783", State::Downloading),
            ],
            free: Some(412_000_000_000),
            stored: 1_234_000_000,
            speed: Some(6_250_000.0),
            message: None,
        };
        let info = r::RegionsInfo {
            index: Some(&index),
            selection: &sel,
            downloads: &downloads,
            downloader: r::Downloader::Available,
            cache_gb: 500,
        };
        match page {
            Some(p) => r::text(p, &info),
            None => r::confirm_text(line, &info),
        }
    }

    /// The desktop's ride, input and menu plugins without a window: a
    /// stepped local server (as in frame capture), the virtual trainer.
    fn app() -> App {
        app_with(|_| {})
    }

    /// [`app`] with more plugins (added before the first frame).
    fn app_with(extra: impl FnOnce(&mut App)) -> App {
        let capture = std::env::temp_dir().join(format!("ocw-menu-test-{}", std::process::id()));
        let args = Args::parse_from([
            "ocw-desktop",
            "--bots",
            "0",
            "--virtual",
            "--capture",
            capture.to_str().unwrap(),
        ]);
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .add_message::<AppExit>()
            .init_resource::<Exits>()
            .add_systems(
                Last,
                |mut exit: MessageReader<AppExit>, mut n: ResMut<Exits>| n.0 += exit.read().count(),
            )
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(args)
            .insert_resource(RideView::new(Route::test_loop()))
            .insert_resource(crate::connection::Ghosts(None))
            .add_plugins((
                ConnectionPlugin {
                    route: Route::test_loop(),
                },
                crate::devices::DevicesPlugin,
                crate::input::InputPlugin,
                MenuPlugin,
            ));
        extra(&mut app);
        app.update();
        assert!(
            app.world().resource::<ClientState>().0.rider_id().is_some(),
            "joined"
        );
        app
    }

    /// Presses `key` for one frame, then releases it.
    fn tap(app: &mut App, key: KeyCode) {
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(key);
        app.update();
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.release(key);
        keys.clear();
        app.update();
    }

    fn view(app: &App) -> MenuView {
        app.world().resource::<MenuView>().clone()
    }

    /// App exits requested so far.
    #[derive(Resource, Default)]
    struct Exits(usize);

    fn exits(app: &App) -> usize {
        app.world().resource::<Exits>().0
    }

    fn client(app: &mut App) -> Mut<'_, ClientState> {
        app.world_mut().resource_mut::<ClientState>()
    }

    /// The server's word that the local rider finished event `id` (a time
    /// trial): the results panel comes up.
    fn finish_event(app: &mut App, id: u32) {
        use ocw_protocol::v1::server_message::Msg as S;
        let now = app.world().resource::<Time>().elapsed_secs_f64();
        let mut c = client(app);
        let own = c.0.rider_id().unwrap();
        let mut ev = ocw_sim::Event::new(
            id,
            ocw_sim::EventKind::TimeTrial {
                length_m: 1000.0,
                laps: None,
            },
            0,
            0.0,
            vec![(own, "me".into())],
        );
        ev.phase = ocw_sim::EventPhase::Finished;
        ev.entrants[0].finish_s = Some(100.0);
        let standings = ev.standings(&[(own, 1000.0, 0.0)]);
        let bytes = ocw_protocol::encode(&ocw_protocol::server_message(S::Event(
            ocw_protocol::event_state(Some(&ev), &standings, 0),
        )));
        c.0.on_server_message(&bytes, now);
        assert!(c.0.results_showing(now));
    }

    /// Navi → GPX import, the import dialog: the off-road rule's two rows
    /// above the files (spec 2.7 Q3 (d)), stepped with → / ← like any
    /// setting; the import then matches with the new values.
    #[test]
    fn the_gpx_import_dialog_sets_the_off_road_rule() {
        let mut app = app_with(|a| {
            if !a.is_plugin_added::<ocw_ui::settings::SettingsPlugin>() {
                a.add_plugins(ocw_ui::settings::SettingsPlugin);
            }
        });
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("menu gpx-import");
        app.update();
        app.update();
        let v = view(&app);
        assert_eq!(v.title, "GPX import");
        assert!(v.items[0].starts_with("Off-road from"), "{:?}", v.items);
        assert!(v.items[0].contains("80 m of track"), "{:?}", v.items);
        assert!(v.items[1].starts_with("Away from roads"), "{:?}", v.items);
        assert!(v.items[1].contains("30 m"), "{:?}", v.items);
        assert_eq!(v.focused, 0);
        tap(&mut app, KeyCode::ArrowRight);
        tap(&mut app, KeyCode::ArrowRight);
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::ArrowLeft);
        let v = view(&app);
        assert!(v.items[0].contains("100 m of track"), "{:?}", v.items);
        assert!(v.items[1].contains("25 m"), "{:?}", v.items);
        assert_eq!(
            crate::ride::import_rule(app.world()),
            ocw_world::OffRoadRule::new(100.0, 25.0)
        );
    }

    #[test]
    fn esc_and_a_close_the_results_first() {
        let mut app = app();
        finish_event(&mut app, 1);
        tap(&mut app, KeyCode::Escape);
        assert!(
            !view(&app).open,
            "Esc closed the results, not opened the menu"
        );
        let now = app.world().resource::<Time>().elapsed_secs_f64();
        assert!(!client(&mut app).0.results_showing(now));
        // A closes them too, without switching autodrive off.
        finish_event(&mut app, 2);
        tap(&mut app, KeyCode::KeyA);
        let now = app.world().resource::<Time>().elapsed_secs_f64();
        assert!(!client(&mut app).0.results_showing(now));
        assert!(client(&mut app).0.autodrive());
        // Without results Esc opens the menu as always.
        tap(&mut app, KeyCode::Escape);
        assert!(view(&app).open);
    }

    #[test]
    fn esc_opens_the_menu_and_enter_selects_resume() {
        let mut app = app();
        assert!(!view(&app).open);
        tap(&mut app, KeyCode::Escape);
        let v = view(&app);
        assert!(v.open);
        assert_eq!(v.items[v.focused], "Resume");
        assert_eq!(*app.world().resource::<InputContext>(), InputContext::Menu);
        tap(&mut app, KeyCode::Enter);
        assert!(!view(&app).open);
        assert_eq!(*app.world().resource::<InputContext>(), InputContext::Ride);
        assert_eq!(exits(&app), 0);
    }

    #[test]
    fn esc_closes_the_console_first_and_never_quits() {
        let mut app = app();
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .set_open(true);
        app.update();
        tap(&mut app, KeyCode::Escape);
        assert!(!app.world().resource::<ConsoleState>().is_open());
        assert!(!view(&app).open, "the menu stays closed");
        // Esc on the top page closes the menu, never the app.
        for _ in 0..3 {
            tap(&mut app, KeyCode::Escape);
            assert!(view(&app).open);
            tap(&mut app, KeyCode::Escape);
            assert!(!view(&app).open);
        }
        // From a sub page: back, then closed.
        tap(&mut app, KeyCode::Escape);
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::Enter);
        assert_eq!(view(&app).title, "Ride");
        tap(&mut app, KeyCode::Escape);
        assert_eq!(view(&app).title, "Open Cycling World");
        tap(&mut app, KeyCode::Escape);
        assert!(!view(&app).open);
        assert_eq!(exits(&app), 0);
        // The console over the menu: Esc closes the console, the menu stays.
        tap(&mut app, KeyCode::Escape);
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .set_open(true);
        app.update();
        tap(&mut app, KeyCode::Escape);
        assert!(!app.world().resource::<ConsoleState>().is_open());
        assert!(view(&app).open);
        assert_eq!(exits(&app), 0);
    }

    #[test]
    fn ride_keys_are_ignored_while_the_menu_is_open() {
        let mut app = app();
        assert!(client(&mut app).0.autodrive());
        // In the ride: A switches autodrive off.
        tap(&mut app, KeyCode::KeyA);
        assert!(!client(&mut app).0.autodrive());
        tap(&mut app, KeyCode::KeyA);
        assert!(client(&mut app).0.autodrive());
        tap(&mut app, KeyCode::Escape);
        assert!(view(&app).open);
        // In the menu: A, W, ↑ and ← do nothing to the ride.
        let line = client(&mut app).0.lateral_target();
        for key in [
            KeyCode::KeyA,
            KeyCode::KeyW,
            KeyCode::ArrowUp,
            KeyCode::ArrowLeft,
        ] {
            tap(&mut app, key);
        }
        let c = client(&mut app);
        assert!(c.0.autodrive() && !c.0.wild());
        assert_eq!(c.0.key_power_w(), 0.0);
        assert_eq!(c.0.lateral_target(), line);
        // ↑ moved the menu's focus instead (wrapped to Quit).
        assert_eq!(view(&app).items[view(&app).focused], "Quit");
        // R from the menu: no restart (only the confirmed menu item).
        tap(&mut app, KeyCode::KeyR);
        assert_eq!(exits(&app), 0);
    }

    #[test]
    fn steering_falls_back_to_autodrive_and_is_restored() {
        let mut app = app();
        client(&mut app).0.set_lean(0.15);
        assert!(!client(&mut app).0.autodrive());
        tap(&mut app, KeyCode::Escape);
        assert!(client(&mut app).0.autodrive() && client(&mut app).0.steering_held());
        // Through a sub page and back: still held.
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::Enter);
        tap(&mut app, KeyCode::Backspace);
        assert!(client(&mut app).0.autodrive());
        tap(&mut app, KeyCode::Escape);
        let c = client(&mut app);
        assert!(!c.0.steering_held());
        assert_eq!(c.0.lean(), Some(0.0), "manual again, upright");
    }

    #[test]
    fn the_ride_goes_on_under_the_menu() {
        let mut app = app();
        tap(&mut app, KeyCode::Escape);
        let t0 = app.world().resource::<Time>().elapsed_secs_f64();
        let n0 = client(&mut app).0.stats().samples_out;
        std::thread::sleep(std::time::Duration::from_millis(300));
        for _ in 0..20 {
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        assert!(view(&app).open);
        // Time runs and the virtual trainer's samples still reach the server.
        assert!(app.world().resource::<Time>().elapsed_secs_f64() > t0 + 0.3);
        assert!(client(&mut app).0.stats().samples_out > n0);
        let status = app.world().resource::<RideView>().status.clone();
        assert!(status.contains("trainer SIM"), "{status}");
    }

    #[test]
    fn the_top_page_has_no_status_line() {
        // User, 2026-11-29: the ride status (power, speed, trainer,
        // autodrive, brake) is on the HUD, not over the menu's items.
        let mut app = app();
        tap(&mut app, KeyCode::Escape);
        for _ in 0..5 {
            app.update();
        }
        let v = view(&app);
        assert!(v.open);
        assert_eq!(v.title, "Open Cycling World");
        assert!(v.status.is_empty(), "{:?}", v.status);
        // The ride status itself is still there (the HUD shows it).
        assert!(!app.world().resource::<RideView>().status.is_empty());
    }

    #[test]
    fn restart_and_quit_need_a_confirmation() {
        let mut app = app();
        // Quit: Esc, ↑ (wraps to Quit), Enter → the confirmation, Cancel focused.
        tap(&mut app, KeyCode::Escape);
        tap(&mut app, KeyCode::ArrowUp);
        tap(&mut app, KeyCode::Enter);
        let v = view(&app);
        assert_eq!(
            (v.title.as_str(), v.items[v.focused].as_str()),
            ("Quit?", "Cancel")
        );
        tap(&mut app, KeyCode::Enter);
        assert_eq!(view(&app).title, "Open Cycling World");
        assert_eq!(exits(&app), 0);
        // Confirmed: the console's quit (the ride is saved on the exit).
        tap(&mut app, KeyCode::Enter);
        tap(&mut app, KeyCode::ArrowUp);
        tap(&mut app, KeyCode::Enter);
        assert_eq!(exits(&app), 1);
    }

    #[test]
    fn mouse_hover_focuses_only_when_moved_and_clicks_select() {
        let mut app = app();
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("menu open");
        app.update();
        app.update();
        assert!(view(&app).open);
        let push = |app: &mut App, e| app.world_mut().resource_mut::<MenuPointer>().0.push(e);
        push(&mut app, MenuPointerEvent::Hover(3));
        app.update();
        assert_eq!(view(&app).focused, 0, "the mouse did not move");
        app.insert_resource(AccumulatedMouseMotion {
            delta: Vec2::new(3.0, 1.0),
        });
        push(&mut app, MenuPointerEvent::Hover(3));
        app.update();
        assert_eq!(view(&app).focused, 3);
        push(&mut app, MenuPointerEvent::Click(5));
        app.update();
        assert_eq!(view(&app).title, "Settings");
        push(&mut app, MenuPointerEvent::Back);
        app.update();
        assert_eq!(view(&app).title, "Open Cycling World");
        push(&mut app, MenuPointerEvent::Click(0));
        app.update();
        assert!(!view(&app).open);
    }

    /// The menu app with the weather machine (spec §14 Phase 9, S5).
    fn weather_app() -> App {
        app_with(|app| {
            // 40 ms of game time per frame (as in frame capture): the
            // stepped server ticks twice a frame.
            app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_millis(40),
            ))
            .add_plugins(crate::weather::WeatherPlugin);
        })
    }

    /// Runs `n` frames (the stepped local server ticks once per frame).
    fn frames(app: &mut App, n: usize) {
        for _ in 0..n {
            app.update();
        }
    }

    /// The target (or the weather now) of the session weather the client
    /// has from the server.
    fn server_weather(app: &App) -> ocw_weather::WeatherState {
        let info = app
            .world()
            .resource::<ClientState>()
            .0
            .weather()
            .info()
            .cloned()
            .expect("the server's weather");
        info.target.map_or(info.now, |t| t.0)
    }

    fn machine(app: &App) -> crate::weather::Machine {
        app.world()
            .resource::<crate::weather::WeatherMenu>()
            .machine
    }

    /// The weather machine with the keyboard alone: World → Weather →
    /// Presets (a grid: the arrows move), a preset with the transition,
    /// the custom editor's values, the transition, Back.
    #[test]
    fn the_weather_machine_with_the_keyboard() {
        let mut app = weather_app();
        frames(&mut app, 5);
        tap(&mut app, KeyCode::Escape);
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::Enter);
        assert_eq!(view(&app).title, "World");
        for _ in 0..3 {
            tap(&mut app, KeyCode::ArrowDown);
        }
        tap(&mut app, KeyCode::Enter);
        let v = view(&app);
        assert_eq!(v.title, "Weather machine");
        assert!(v.status.ends_with("set by you"), "{}", v.status);
        assert_eq!(v.items[1], "Real weather:  off");
        assert!(!v.dimmed[1] && !v.dimmed[0]);
        // The transition: 1 min → 5 min with →.
        for _ in 0..4 {
            tap(&mut app, KeyCode::ArrowDown);
        }
        tap(&mut app, KeyCode::ArrowRight);
        frames(&mut app, 2);
        assert_eq!(machine(&app).transition_s, 300.0);
        assert_eq!(view(&app).items[4], "Transition:  < 5 min >");
        tap(&mut app, KeyCode::ArrowLeft);
        frames(&mut app, 2);
        assert_eq!(machine(&app).transition_s, 60.0);
        // Presets: the grid.
        tap(&mut app, KeyCode::ArrowUp);
        tap(&mut app, KeyCode::ArrowUp);
        tap(&mut app, KeyCode::Enter);
        let v = view(&app);
        assert_eq!(v.title, "Weather presets");
        let grid = v.grid.expect("a grid");
        assert_eq!((grid.columns, grid.cells.len()), (5, 19));
        assert!(grid.cells[0].marked, "clear now");
        assert!(v.hint.starts_with("Arrows move"));
        // → → ↓ ↓: hail (row 3, column 3); Enter: in 1 min.
        tap(&mut app, KeyCode::ArrowRight);
        tap(&mut app, KeyCode::ArrowRight);
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::ArrowDown);
        assert_eq!(view(&app).focused, 12);
        assert!(
            view(&app).status.starts_with("Hail:"),
            "{}",
            view(&app).status
        );
        tap(&mut app, KeyCode::Enter);
        frames(&mut app, 6);
        let hail = server_weather(&app);
        assert_eq!(
            hail,
            ocw_weather::presets::preset("hail")
                .unwrap()
                .with_temperature(hail.temperature_c)
        );
        let left = app
            .world()
            .resource::<crate::weather::WeatherMenu>()
            .target
            .map(|t| t.1);
        assert!(left.is_some_and(|l| l > 50.0 && l <= 60.0), "{left:?}");
        // Esc: back to the machine; Custom → cloud cover up.
        tap(&mut app, KeyCode::Escape);
        assert_eq!(view(&app).title, "Weather machine");
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::Enter);
        assert_eq!(view(&app).title, "Custom weather: sky");
        // The hail's cumulonimbus: cloud type → stratus (no lightning).
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::ArrowRight);
        frames(&mut app, 6);
        let w = server_weather(&app);
        assert_eq!(w.cloud_type, ocw_weather::CloudType::Cumulus, "wraps round");
        assert_eq!(w.lightning_per_min, 0.0);
        assert_eq!(view(&app).items[1], "Cloud type:  < cumulus >");
        assert_eq!(exits(&app), 0);
    }

    /// An Open-Meteo answer around now (rain, 3 mm/h, 9 °C), so the test
    /// does not depend on the day it runs.
    fn rainy_open_meteo() -> String {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let h0 = now - now % 3600 - 6 * 3600;
        let n = 13;
        let times: Vec<String> = (0..n).map(|i| (h0 + i * 3600).to_string()).collect();
        let col = |v: &str| vec![v; n as usize].join(",");
        format!(
            r#"{{"elevation":400.0,"hourly":{{"time":[{}],"temperature_2m":[{}],"relative_humidity_2m":[{}],"surface_pressure":[{}],"cloud_cover":[{}],"precipitation":[{}],"snowfall":[{}],"weather_code":[{}],"wind_speed_10m":[{}],"wind_gusts_10m":[{}],"wind_direction_10m":[{}]}}}}"#,
            times.join(","),
            col("9.0"),
            col("90"),
            col("960.0"),
            col("100"),
            col("3.0"),
            col("0.0"),
            col("63"),
            col("4.0"),
            col("9.0"),
            col("230")
        )
    }

    /// Real weather with the keyboard (spec §14 Phase 9, S7): World →
    /// Weather → Real weather; the data source to Open-Meteo, Enter turns
    /// it on – the stepped local server asks (recorded answers here, no
    /// network), the rain arrives with the attribution; ride a day queues
    /// the time machine and real weather.
    #[test]
    fn real_weather_with_the_keyboard() {
        let mut app = weather_app();
        let answer = rainy_open_meteo();
        crate::connection::with_stepped_server(app.world(), |s| {
            s.server_mut()
                .set_weather_fetcher(Box::new(ocw_server::realweather::FnFetcher::new(
                    move |f: &ocw_weather::real::feed::Fetch| match f.provider {
                        ocw_weather::real::Provider::OpenMeteo => Ok(answer.clone()),
                        p => Err(format!("{}: no sample", p.name())),
                    },
                )));
        })
        .expect("a stepped server");
        frames(&mut app, 5);
        tap(&mut app, KeyCode::Escape);
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::Enter);
        for _ in 0..3 {
            tap(&mut app, KeyCode::ArrowDown);
        }
        tap(&mut app, KeyCode::Enter);
        assert_eq!(view(&app).title, "Weather machine");
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::Enter);
        let v = view(&app);
        assert_eq!(v.title, "Real weather");
        assert_eq!(v.items[0], "Real weather:  < off >");
        // The data source: ← from Automatic is Open-Meteo.
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::ArrowLeft);
        frames(&mut app, 2);
        assert_eq!(
            machine(&app).provider,
            ocw_weather::real::Choice::Only(ocw_weather::real::Provider::OpenMeteo)
        );
        assert_eq!(view(&app).items[1], "Data source:  < Open-Meteo >");
        // Enter on the first row: on.
        tap(&mut app, KeyCode::ArrowUp);
        tap(&mut app, KeyCode::Enter);
        frames(&mut app, 10);
        let v = view(&app);
        assert_eq!(
            v.items[0], "Real weather:  < at your place >",
            "{:?}",
            v.items
        );
        assert!(
            v.status.starts_with("Weather: Open-Meteo, CC BY 4.0"),
            "{}",
            v.status
        );
        let w = server_weather(&app);
        assert_eq!(w.precip, ocw_weather::Precip::Rain);
        assert!((w.precip_mm_h - 3.0).abs() < 0.01);
        assert_eq!(
            app.world()
                .resource::<ClientState>()
                .0
                .weather()
                .info()
                .unwrap()
                .mode,
            ocw_weather::Mode::Real
        );
        // The HUD's credit.
        let rv = app.world().resource::<RideView>();
        let a = ocw_render::hud::attribution_suffix(rv);
        assert_eq!(a, " | Weather: Open-Meteo, CC BY 4.0");
        // Ride a day: Enter on its row queues the lines.
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::Enter);
        frames(&mut app, 2);
        let log = app.world().resource::<ConsoleState>().log().join("\n");
        assert!(log.contains("ride a day: Storm Lothar"), "{log}");
        // Off: the weather stays, fixed.
        tap(&mut app, KeyCode::ArrowUp);
        tap(&mut app, KeyCode::ArrowUp);
        tap(&mut app, KeyCode::Enter);
        frames(&mut app, 6);
        assert_eq!(view(&app).items[0], "Real weather:  < off >");
        assert_eq!(
            app.world()
                .resource::<ClientState>()
                .0
                .weather()
                .info()
                .unwrap()
                .mode,
            ocw_weather::Mode::Fixed
        );
        assert_eq!(exits(&app), 0);
    }

    /// The same with the gamepad alone: Start, the D-pad, A and B.
    #[test]
    fn the_weather_machine_with_the_gamepad() {
        use bevy::input::gamepad::{Gamepad, GamepadButton};
        let mut app = weather_app();
        frames(&mut app, 5);
        let pad = app.world_mut().spawn(Gamepad::default()).id();
        let press = |app: &mut App, b: GamepadButton| {
            app.world_mut()
                .get_mut::<Gamepad>(pad)
                .unwrap()
                .digital_mut()
                .press(b);
            app.update();
            let mut g = app.world_mut().get_mut::<Gamepad>(pad).unwrap();
            g.digital_mut().release(b);
            g.digital_mut().clear();
            app.update();
        };
        press(&mut app, GamepadButton::Start);
        press(&mut app, GamepadButton::DPadDown);
        press(&mut app, GamepadButton::DPadDown);
        press(&mut app, GamepadButton::South);
        for _ in 0..3 {
            press(&mut app, GamepadButton::DPadDown);
        }
        press(&mut app, GamepadButton::South);
        assert_eq!(view(&app).title, "Weather machine");
        // Random weather: the seed up, then A applies it.
        for _ in 0..5 {
            press(&mut app, GamepadButton::DPadDown);
        }
        press(&mut app, GamepadButton::DPadRight);
        frames(&mut app, 2);
        assert_eq!(machine(&app).seed, 2);
        press(&mut app, GamepadButton::South);
        frames(&mut app, 6);
        let w = server_weather(&app);
        assert_eq!(
            w,
            ocw_weather::machine::random(2)
                .1
                .with_temperature(w.temperature_c)
        );
        // Presets with the D-pad: ← from the first cell wraps to Back.
        press(&mut app, GamepadButton::DPadUp);
        press(&mut app, GamepadButton::DPadUp);
        press(&mut app, GamepadButton::DPadUp);
        press(&mut app, GamepadButton::South);
        assert_eq!(view(&app).title, "Weather presets");
        press(&mut app, GamepadButton::DPadLeft);
        assert_eq!(view(&app).focused, 18);
        press(&mut app, GamepadButton::DPadLeft);
        press(&mut app, GamepadButton::DPadUp);
        assert_eq!(view(&app).focused, 12);
        // B: back.
        press(&mut app, GamepadButton::East);
        assert_eq!(view(&app).title, "Weather machine");
        // The mode: A switches to the simulation with the seed.
        press(&mut app, GamepadButton::DPadUp);
        press(&mut app, GamepadButton::DPadUp);
        press(&mut app, GamepadButton::South);
        frames(&mut app, 6);
        let c = &app.world().resource::<ClientState>().0;
        let info = c.weather().info().unwrap();
        assert_eq!(
            (info.mode, info.sim_seed),
            (ocw_weather::Mode::Simulated, 2)
        );
    }

    /// With the mouse alone (hover moves the focus, clicks select, the
    /// value rows' arrows step) and with touch alone (taps on the items
    /// and the arrows, the grid's Back cell instead of Esc).
    #[test]
    fn the_weather_machine_with_the_mouse_and_with_touch() {
        for touch in [false, true] {
            let mut app = weather_app();
            frames(&mut app, 5);
            let push = |app: &mut App, e| {
                app.world_mut().resource_mut::<MenuPointer>().0.push(e);
                app.update();
            };
            app.world_mut()
                .resource_mut::<ConsoleState>()
                .queue("menu open");
            frames(&mut app, 2);
            if !touch {
                app.insert_resource(AccumulatedMouseMotion {
                    delta: Vec2::new(4.0, 2.0),
                });
                push(&mut app, MenuPointerEvent::Hover(2));
                assert_eq!(view(&app).focused, 2);
            }
            push(&mut app, MenuPointerEvent::Click(2));
            push(&mut app, MenuPointerEvent::Click(3));
            assert_eq!(view(&app).title, "Weather machine");
            // Presets: tap / click a cell.
            push(&mut app, MenuPointerEvent::Click(2));
            assert!(view(&app).grid.is_some());
            push(&mut app, MenuPointerEvent::Click(5));
            frames(&mut app, 6);
            let fog = server_weather(&app);
            assert_eq!(
                fog,
                ocw_weather::presets::preset("fog")
                    .unwrap()
                    .with_temperature(fog.temperature_c)
            );
            // Back: the grid's Back cell (touch has no Esc), or a right click.
            if touch {
                push(&mut app, MenuPointerEvent::Click(18));
            } else {
                push(&mut app, MenuPointerEvent::Back);
            }
            assert_eq!(view(&app).title, "Weather machine");
            // Custom → Wind and temperature: the › arrow of the wind.
            push(&mut app, MenuPointerEvent::Click(3));
            push(&mut app, MenuPointerEvent::Click(5));
            assert_eq!(view(&app).title, "Custom: wind, temperature");
            let wind = server_weather(&app).wind_mps;
            push(&mut app, MenuPointerEvent::Step(0, 1));
            frames(&mut app, 6);
            // The fog's 0.5 m/s: up to the next whole metre per second.
            assert_eq!(wind, 0.5);
            assert_eq!(server_weather(&app).wind_mps, 1.0, "touch {touch}");
            // The ‹ arrow of the temperature.
            let temp = server_weather(&app).temperature_c;
            push(&mut app, MenuPointerEvent::Step(3, -1));
            frames(&mut app, 6);
            // Down to the next whole degree (the place's air need not be one).
            assert_eq!(
                server_weather(&app).temperature_c,
                (temp - 1e-3).ceil() - 1.0
            );
            // Back with the Back item (after the weather physics row, S6).
            push(&mut app, MenuPointerEvent::Click(5));
            assert_eq!(view(&app).title, "Custom weather: sky");
        }
    }

    /// An event's weather (spec §14 Phase 9, S5): set by the organiser
    /// with `event … --weather`, shown, and the machine dimmed until the
    /// event is over.
    #[test]
    fn an_events_weather_dims_the_machine_until_it_is_over() {
        let mut app = weather_app();
        frames(&mut app, 5);
        let run = |app: &mut App, line: &str| {
            app.world_mut().resource_mut::<ConsoleState>().queue(line);
            frames(app, 8);
        };
        run(
            &mut app,
            "event race --km 1 --bots 0 --weather heavy-snow temp=-8",
        );
        let mut want = ocw_weather::presets::preset("heavy-snow").unwrap();
        want.temperature_c = -8.0;
        assert_eq!(server_weather(&app), want);
        let st = app
            .world()
            .resource::<crate::weather::WeatherMenu>()
            .clone();
        assert!(!st.may_change);
        assert_eq!(
            st.event.as_deref(),
            Some("heavy snow, changed: heavy snow -8 °C")
        );
        // The menu shows it dimmed.
        run(&mut app, "menu open");
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::Enter);
        for _ in 0..3 {
            tap(&mut app, KeyCode::ArrowDown);
        }
        tap(&mut app, KeyCode::Enter);
        let v = view(&app);
        assert_eq!(v.title, "Weather machine");
        assert!(v.dimmed[0] && v.dimmed[5], "{:?}", v.dimmed);
        assert!(
            v.status.ends_with("set by the event's organizer"),
            "{}",
            v.status
        );
        // The console is refused too; the weather stays.
        run(&mut app, "weather clear");
        assert_eq!(server_weather(&app), want);
        // The event is cancelled: the rider's again.
        run(&mut app, "event cancel");
        assert!(
            app.world()
                .resource::<crate::weather::WeatherMenu>()
                .may_change
        );
        run(&mut app, "weather clear");
        let w = server_weather(&app);
        assert_eq!(
            w,
            ocw_weather::presets::preset("clear")
                .unwrap()
                .with_temperature(w.temperature_c)
        );
    }

    /// The start choice (spec 3.2.4 Q3, Q5): the page opens with the last
    /// choice focused, Enter takes it and it is kept in `ocw.toml`.
    #[test]
    fn the_start_choice_preselects_the_last_choice_and_enter_takes_it() {
        use crate::config::{ConfigFiles, load_start_choice, save_start_choice};
        use crate::start::{StartMode, StartPlugin};
        use ocw_client::menu::start::Choice;
        let dir = std::env::temp_dir().join(format!("ocw-start-choice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let files = ConfigFiles::in_dir(&dir);
        let start = |files: &ConfigFiles| {
            let f = files.clone();
            let mut app = app_with(move |a| {
                a.insert_resource(f).add_plugins(StartPlugin {
                    mode: Some(StartMode::Ask),
                });
            });
            app.update();
            app
        };
        // Last time: locally.
        save_start_choice(&files, Choice::Local).unwrap();
        let mut app = start(&files);
        let v = view(&app);
        assert_eq!(v.title, "Open Cycling World");
        // The public server first (spec 11.5; the deploy server, 11.6 Q1).
        assert_eq!(v.items[0], "Ride on the public server (ocw.newk.it)");
        assert_eq!(v.items[1], "Connect to a server");
        assert!(v.items[2].starts_with("Ride locally as"), "{:?}", v.items);
        assert!(v.items[2].ends_with("last choice"), "{:?}", v.items);
        assert_eq!(v.focused, 2, "the last choice is preselected");
        tap(&mut app, KeyCode::Enter);
        assert!(!app.world().resource::<MenuState>().menu.is_open());
        let log = app.world().resource::<ConsoleState>().log().join("\n");
        assert!(log.contains("riding locally as"), "{log}");
        assert!(log.contains("Training mode"), "{log}");
        assert_eq!(load_start_choice(&files), Some(Choice::Local));
        // Last time: a server – Enter opens Connect to a server (Ride →
        // Join: the address field and the recent servers).
        save_start_choice(&files, Choice::Server).unwrap();
        let mut app = start(&files);
        assert_eq!(view(&app).focused, 1);
        tap(&mut app, KeyCode::Enter);
        assert_eq!(view(&app).title, "Join a ride");
        assert_eq!(load_start_choice(&files), Some(Choice::Server));
        // Down + Enter: the other one, kept for the next start.
        let mut app = start(&files);
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::Enter);
        assert!(!app.world().resource::<MenuState>().menu.is_open());
        assert_eq!(load_start_choice(&files), Some(Choice::Local));
        // `net.public_server off`: no public row (the last public choice
        // falls back to Connect to a server). Nothing here is fetched.
        save_start_choice(&files, Choice::Public).unwrap();
        let mut app = start(&files);
        assert_eq!(view(&app).focused, 0);
        let mut us = ocw_ui::settings::UserSettings::default();
        us.settings.set_temp("net.public_server", "off").unwrap();
        app.insert_resource(us);
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("start.ask");
        app.update();
        app.update();
        let v = view(&app);
        assert!(
            v.items[0].starts_with("Connect to a server"),
            "{:?}",
            v.items
        );
        assert!(v.items[0].ends_with("last choice"), "{:?}", v.items);
        assert_eq!(v.focused, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Kiosks, screenshots, captures and scripted runs never stop at the
    /// question: the app the tests build (a capture run) has no page open.
    #[test]
    fn a_deciding_option_skips_the_start_choice() {
        let mut app = app_with(|a| {
            a.add_plugins(crate::start::StartPlugin::default());
        });
        app.update();
        assert!(!app.world().resource::<MenuState>().menu.is_open());
    }

    /// `--vr` (or `vr.enabled`) rides locally at once: no start question
    /// in the headset (spec 14 Phase 11, 11K; the first WiVRn run on
    /// leela, 2026-12-16). The same start without `--vr` asks.
    #[test]
    fn a_vr_start_rides_locally_without_the_start_choice() {
        for (vr, asks) in [(true, false), (false, true)] {
            let mut argv = vec!["ocw-desktop", "--bots", "0", "--virtual"];
            if vr {
                argv.push("--vr");
            }
            let args = Args::parse_from(argv);
            let mut app = app_with(move |a| {
                a.insert_resource(args)
                    .add_plugins(crate::start::StartPlugin::default());
            });
            app.update();
            let open = app.world().resource::<MenuState>().menu.is_open();
            assert_eq!(open, asks, "--vr {vr}: the start choice open {open}");
        }
    }

    /// The OCW folder's app (spec 3.2.4a): the desktop's menu with the
    /// folder of `home` (never the real home folder).
    fn home_app(home: crate::home::Home) -> App {
        let mut app = app_with(move |a| {
            a.add_plugins(crate::home::HomePlugin { home: Some(home) });
        });
        frames(&mut app, 2);
        app
    }

    fn open_sub(app: &mut App, page: settings_pages::Page) {
        app.world_mut()
            .resource_mut::<MenuState>()
            .queue(ocw_client::menu::model::Action::OpenSub(page));
        frames(app, 2);
    }

    /// Runs frames until the move's thread is done (the page's status).
    fn until_moved(app: &mut App) -> String {
        for _ in 0..500 {
            app.update();
            if !app.world().contains_resource::<crate::home::Job>() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        app.world()
            .resource::<crate::home::Home>()
            .status
            .clone()
            .unwrap_or_default()
    }

    /// Regression of the removed row (spec 3.2.4a): Settings → Account →
    /// Folders shows the OCW folder, not *Activities folder*, and the old
    /// setting and command are gone. Choosing another folder asks
    /// "Move your existing data …?"; Enter on *Move* moves it, points the
    /// app there and starts it again.
    #[test]
    fn the_ocw_folder_row_moves_the_data_through_the_menu() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path().to_path_buf();
        let home = crate::home::Home::under(&h);
        let ride = home.dirs.activities.join("2026-12-09_10-05_Loop");
        std::fs::create_dir_all(ride.join("media")).unwrap();
        std::fs::write(ride.join("2026-12-09_10-05_Loop.fit"), b"FIT").unwrap();
        std::fs::create_dir_all(&home.dirs.config).unwrap();
        std::fs::write(home.dirs.config.join("ocw.toml"), "[start]\n").unwrap();
        let mut app = home_app(home);
        open_sub(&mut app, settings_pages::Page::Folders);
        let v = view(&app);
        assert_eq!(v.title, "Folders");
        assert_eq!(v.items[0], "OCW folder: change:  ~/OCW (default)");
        assert!(
            v.items.iter().all(|i| !i.contains("Activities folder")),
            "{:?}",
            v.items
        );
        let log = |app: &App| app.world().resource::<ConsoleState>().log().join("\n");
        // The old command is gone.
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("activities.folder");
        frames(&mut app, 2);
        assert!(log(&app).contains("activities.folder"), "{}", log(&app));
        assert!(
            !log(&app).contains("everything goes to"),
            "the old command answered"
        );
        // Another folder (as the picker's `set files.home "…"` applies it).
        let to = h.join("Rides OCW");
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue(format!("files.home \"{}\"", to.display()));
        frames(&mut app, 3);
        let v = view(&app);
        assert_eq!(v.title, "Move your data?");
        assert_eq!(
            v.items[..3],
            ["Move it to ~/Rides OCW", "Keep it where it is", "Cancel"]
        );
        assert!(
            v.text.iter().any(|t| t.contains("Move your existing data")),
            "{:?}",
            v.text
        );
        assert!(
            v.text.iter().any(|t| t == "From ~/OCW to ~/Rides OCW."),
            "{:?}",
            v.text
        );
        tap(&mut app, KeyCode::Enter);
        let status = until_moved(&mut app);
        assert!(status.starts_with("Moved 2 files"), "{status}");
        assert!(
            to.join("Activities/2026-12-09_10-05_Loop/2026-12-09_10-05_Loop.fit")
                .is_file()
        );
        assert!(!h.join("OCW").exists());
        let pointer = std::fs::read_to_string(h.join(".config/ocw/location")).unwrap();
        assert_eq!(pointer.trim(), to.to_string_lossy());
        assert!(
            app.world()
                .contains_resource::<crate::home::RestartPending>()
        );
    }

    /// Cancel changes nothing; a move that fails part way keeps both and
    /// the page says so; the app stays where it was.
    #[test]
    fn a_folder_change_cancelled_or_failed_changes_nothing() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path().to_path_buf();
        let home = crate::home::Home::under(&h);
        std::fs::create_dir_all(&home.dirs.config).unwrap();
        std::fs::write(home.dirs.config.join("ocw.toml"), "a").unwrap();
        let mut app = home_app(home.clone());
        let to = h.join("Elsewhere");
        let ask = |app: &mut App| {
            app.world_mut()
                .resource_mut::<ConsoleState>()
                .queue(format!("files.home \"{}\"", to.display()));
            frames(app, 3);
        };
        ask(&mut app);
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::Enter);
        frames(&mut app, 2);
        assert_eq!(app.world().resource::<crate::home::Home>().question, None);
        assert!(!to.exists() && !h.join(".config/ocw/location").exists());
        // The setting is written back to the folder in use.
        let log = app.world().resource::<ConsoleState>().log().join("\n");
        assert!(log.contains("set files.home \"default\""), "{log}");
        // A different file there already: the move stops, both stay.
        std::fs::create_dir_all(to.join("config")).unwrap();
        std::fs::write(to.join("config/ocw.toml"), "b").unwrap();
        ask(&mut app);
        tap(&mut app, KeyCode::Enter);
        let status = until_moved(&mut app);
        assert!(status.starts_with("Moving stopped"), "{status}");
        assert_eq!(
            std::fs::read_to_string(home.dirs.config.join("ocw.toml")).unwrap(),
            "a"
        );
        assert_eq!(
            std::fs::read_to_string(to.join("config/ocw.toml")).unwrap(),
            "b"
        );
        assert!(!h.join(".config/ocw/location").exists());
        assert!(
            !app.world()
                .contains_resource::<crate::home::RestartPending>()
        );
        // The Folders page shows what happened.
        open_sub(&mut app, settings_pages::Page::Folders);
        assert!(
            view(&app)
                .text
                .iter()
                .any(|t| t.starts_with("Moving stopped")),
            "{:?}",
            view(&app).text
        );
    }

    /// The first start's question (spec 3.2.4a): with data in the old
    /// places, *Move* moves everything into ~/OCW; *Never* is remembered
    /// in the old `ocw.toml` and the question is not due any more.
    #[test]
    fn the_first_start_question_through_the_menu() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path().to_path_buf();
        crate::home::tests::old_home(&h);
        let home = crate::home::Home::under(&h);
        let old_config = home.dirs.config.clone();
        let mut app = home_app(home.clone());
        app.insert_resource(crate::config::ConfigFiles::in_dir(&old_config));
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("files.migrate ask");
        frames(&mut app, 3);
        let v = view(&app);
        assert_eq!(v.title, "One folder for your data");
        assert_eq!(
            v.items[..3],
            [
                "Move it to ~/OCW",
                "Not now (ask at the next start)",
                "Never (keep the old places)"
            ]
        );
        assert!(
            v.text
                .iter()
                .any(|t| t.contains("~/.config/ocw") && t.contains("~/Activities/OCW")),
            "{:?}",
            v.text
        );
        // Never: remembered, the menu closes.
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::ArrowDown);
        tap(&mut app, KeyCode::Enter);
        frames(&mut app, 2);
        assert!(!app.world().resource::<MenuState>().menu.is_open());
        assert!(home.sys.move_declined());
        assert!(!crate::home::Home::under(&h).dirs.move_pending(&home.sys));
        assert!(h.join(".config/ocw/ocw.toml").is_file(), "nothing moved");
        // Asked again (by hand): Move.
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("files.migrate ask");
        frames(&mut app, 3);
        tap(&mut app, KeyCode::Enter);
        let status = until_moved(&mut app);
        assert!(status.starts_with("Moved"), "{status}");
        assert!(
            h.join("OCW/Activities/2026-11-18_10-05_Puerto-de-la-Cruz/media")
                .is_dir()
        );
        assert!(h.join("OCW/config/ocw.toml").is_file());
        assert_eq!(
            crate::home::Home::under(&h).dirs.source,
            ocw_worldstore::home::Source::Default
        );
    }
}
