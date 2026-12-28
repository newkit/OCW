//! World → Regions in both apps (spec 4.7.4 R-2): the page's rows and
//! text (`ocw_client::menu::regions`), the downloads, the globe beside the
//! page (R-3, `crate::globe`), and the console's `region list | show ID |
//! select ID | download [ID] | pause ID | resume ID | cancel ID | delete
//! ID | update ID | check | pick LAT LON [LEVEL]`.
//!
//! The page and the globe share one selection,
//! [`ocw_client::region_selection::RegionSelection`] in
//! [`RegionSelect`]: the dropdowns write with `choose` (the globe flies to
//! frame the choice), the globe with `pick`; the page reads the current id
//! back as a [`Selection`]. The download list fills in the cached state
//! of each region there, which the globe draws.
//!
//! On the pages with the globe ([`with_globe`]) the menu's panel is docked
//! at the right edge and the globe fills the window left of it
//! (`GlobeView::rect`); Tab or the pad's Y gives the globe the keys and
//! the pad (`GlobeView::keys`: the arrows turn, + / − zoom, Enter / A
//! pick) and takes them back, as does Esc / B.
//!
//! The app supplies the downloader ([`RegionDownloads::downloader`]): the
//! desktop the engine on its thread over the packages on this computer
//! (`ocw_worldstore::regions::files`); the browser none yet – its *Keep
//! for offline* of a region is R-4 (with 4.7.1 Q8), so its page lists and
//! sizes the regions and says why it does not download.

use std::sync::Arc;

use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use clap::{Arg, Command};
use ocw_client::menu::model::Page as MenuPage;
use ocw_client::menu::pages::Page;
use ocw_client::menu::regions::{self as model, Downloader, RegionsInfo, Selection, pick_at};
use ocw_client::region_selection::{CachedState, bundled_index};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_world::area_index::{AreaIndex, format_size};
use ocw_worldstore::regions::{Command as Dl, RegionDownloader, State, Status};

use crate::globe::GlobeView;
use crate::region_select::{RegionIndex, RegionSelect};

/// The app's downloader and its last status.
#[derive(Resource, Default)]
pub struct RegionDownloads {
    /// `None`: this app does not download regions (the browser, R-4).
    pub downloader: Option<Box<dyn RegionDownloader>>,
    /// Read every frame from the downloader.
    pub status: Status,
    /// The selection ids whose cached state the list set (cleared when
    /// they leave the list).
    cached: Vec<String>,
}

impl RegionDownloads {
    pub fn with(downloader: Box<dyn RegionDownloader>) -> Self {
        let status = downloader.status();
        Self {
            downloader: Some(downloader),
            status,
            cached: Vec::new(),
        }
    }

    pub(crate) fn send(&self, c: Dl) -> Result<(), String> {
        match &self.downloader {
            Some(d) => {
                d.send(c);
                Ok(())
            }
            None => Err(model::BROWSER_LATER.into()),
        }
    }
}

/// The pages that show the globe beside them (the panel docked right):
/// the Regions pages, and World → Change world, whose globe picks a
/// ride's start point (spec 3.2.1 *Start point on the globe*).
pub fn with_globe(page: Page) -> bool {
    matches!(
        page,
        Page::Regions | Page::RegionLevel(_) | Page::RegionReady | Page::OfflineArea
    ) || ocw_client::menu::where_to_ride::is_page(page)
}

/// What the globe beside `page` picks.
pub fn globe_purpose(page: Page) -> crate::globe::GlobePurpose {
    match page {
        p if ocw_client::menu::where_to_ride::is_page(p) => crate::globe::GlobePurpose::StartPoint,
        Page::OfflineArea => crate::globe::GlobePurpose::Area,
        _ => crate::globe::GlobePurpose::Regions,
    }
}

/// `world.cache_gb` (4.7.4 Q5).
fn cache_gb(world: &World) -> i64 {
    world
        .get_resource::<crate::settings::UserSettings>()
        .and_then(|s| s.settings.get("world.cache_gb").ok())
        .and_then(|v| match v {
            ocw_client::settings::Value::Int(i) => Some(i),
            _ => None,
        })
        .unwrap_or(5)
}

/// The area index: the resource's (a fetched one) or the shipped one.
pub(crate) fn index(world: &World) -> Option<Arc<AreaIndex>> {
    world
        .get_resource::<RegionIndex>()
        .and_then(|i| i.0.clone())
        .or_else(|| bundled_index().ok())
}

/// The page's reading of the shared selection.
fn selection(world: &World, index: &AreaIndex) -> Selection {
    world
        .get_resource::<RegionSelect>()
        .map_or(Selection::All, |s| Selection::current(index, s))
}

/// Runs `f` with what the Regions pages show.
pub fn with_info<T>(world: &World, f: impl FnOnce(&RegionsInfo) -> T) -> T {
    let index = index(world);
    let sel = index
        .as_deref()
        .map_or(Selection::All, |i| selection(world, i));
    let empty = Status::default();
    let dl = world.get_resource::<RegionDownloads>();
    let status = dl.map_or(&empty, |d| &d.status);
    let downloader = match dl.and_then(|d| d.downloader.as_ref()) {
        Some(_) => Downloader::Available,
        None => Downloader::Missing(model::BROWSER_LATER),
    };
    f(&RegionsInfo {
        index: index.as_deref(),
        selection: &sel,
        downloads: status,
        downloader,
        cache_gb: cache_gb(world),
    })
}

/// The rows of a Regions page (and of Download for offline, 4.7.5 O1).
pub fn rows(world: &World, page: Page) -> Vec<ocw_client::menu::pages::Row> {
    if page == Page::OfflineArea {
        return crate::offline_area::rows(world);
    }
    with_info(world, |i| model::rows(page, i))
}

/// The text over a Regions page's rows.
pub fn text(world: &World, page: Page) -> Vec<String> {
    if page == Page::OfflineArea {
        return crate::offline_area::text(world);
    }
    with_info(world, |i| model::text(page, i))
}

/// The Regions pages' status strip.
pub fn status(world: &World) -> String {
    with_info(world, model::status)
}

/// The delete / cancel question's text for its pending line.
pub fn confirm_text(world: &World, line: &str) -> Vec<String> {
    with_info(world, |i| model::confirm_text(line, i))
}

/// What the globe draws for a region of the list.
fn cached_state(r: &ocw_worldstore::regions::RegionStatus) -> CachedState {
    match &r.state {
        Some(State::Done) => CachedState::Downloaded {
            update: r.update.is_some(),
        },
        _ => CachedState::Downloading {
            share: if r.total == 0 {
                0.0
            } else {
                (r.done as f64 / r.total as f64).clamp(0.0, 1.0) as f32
            },
        },
    }
}

/// Reads the downloader's status and gives the globe each region's cached
/// state (by the selection's id: an area, a ready-made region).
fn poll(mut dl: ResMut<RegionDownloads>, sel: Option<ResMut<RegionSelect>>) {
    let Some(d) = &dl.downloader else { return };
    let s = d.status();
    if dl.status == s {
        return;
    }
    let ids: Vec<(String, CachedState)> = s
        .regions
        .iter()
        // A drawn area (4.7.5 O1) is no selection of the Regions page.
        .filter(|r| !r.id.starts_with(ocw_client::menu::offline_area::ID_PREFIX))
        .filter_map(|r| {
            Selection::from_region_id(&r.id)
                .id()
                .map(|id| (id.to_owned(), cached_state(r)))
        })
        .collect();
    if let Some(mut sel) = sel {
        for gone in dl
            .cached
            .iter()
            .filter(|g| !ids.iter().any(|(i, _)| i == *g))
        {
            sel.set_cached(gone, CachedState::NotCached);
        }
        for (id, state) in &ids {
            if sel.cached(id) != *state {
                sel.set_cached(id, *state);
            }
        }
    }
    dl.cached = ids.into_iter().map(|(i, _)| i).collect();
    dl.status = s;
}

/// The globe on the Regions pages: shown left of the docked panel while
/// such a page is open; hidden (and its keys taken back) when it closes.
/// Leaves the globe alone otherwise (`globe show` from the console).
fn place_globe(
    menu: Res<crate::menu::MenuState>,
    view: Option<ResMut<GlobeView>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut ours: Local<bool>,
    text: Option<Res<crate::text_entry::TextEntry>>,
    place: Option<Res<crate::room::Whereabouts>>,
) {
    let Some(mut view) = view else { return };
    // The on-screen arrows over the place search (a touch without a
    // keyboard) take the whole panel: no globe meanwhile (spec 3.2.1 *Text
    // fields*).
    let grid = text.is_some_and(|t| t.touch_arrows);
    let page = match menu.menu.page() {
        Some(MenuPage::Sub(p)) if menu.menu.is_open() && with_globe(p) && !grid => Some(p),
        _ => None,
    };
    let Some(page) = page else {
        if *ours {
            *ours = false;
            view.shown = false;
            view.keys = false;
            view.rect = None;
            view.purpose = crate::globe::GlobePurpose::Regions;
            view.bar = None;
        }
        return;
    };
    let purpose = globe_purpose(page);
    if view.purpose != purpose {
        view.purpose = purpose;
        view.bar = None;
    }
    let (w, h) = windows
        .iter()
        .next()
        .map_or((1280.0, 720.0), |w| (w.width(), w.height()));
    let room = place.is_some_and(|p| *p == crate::room::Whereabouts::Room)
        && ocw_client::menu::where_to_ride::is_page(page);
    // A phone in portrait: the panel takes the width, no globe.
    let (shown, rect) = if room {
        // Right of the panels, as a picture on the room's wall.
        let taken = ocw_render::menu::room_panels_px(w, h);
        let edge = (h * 0.04).round();
        let free = w - taken - 2.0 * edge;
        let shown = free >= (h * 0.35).max(w * 0.25);
        (
            shown,
            shown.then_some([(taken + edge).round(), edge, free.floor(), h - 2.0 * edge]),
        )
    } else {
        let free = w - ocw_render::menu::docked_panel_px(w, h);
        let shown = free >= w * 0.25;
        (shown, shown.then_some([0.0, 0.0, free.floor(), h]))
    };
    if view.shown != shown || view.rect != rect {
        view.shown = shown;
        view.rect = rect;
    }
    if !shown && view.keys {
        view.keys = false;
    }
    *ours = true;
}

/// Whether the globe shows beside the page (not on a phone in portrait).
pub fn globe_shown(world: &World) -> bool {
    world.get_resource::<GlobeView>().is_some_and(|v| v.shown)
}

/// A status line with the boundaries' attribution after it, for a
/// Regions page without the globe (whose bar says it otherwise).
pub fn with_attribution(status: String) -> String {
    let a = ocw_client::menu::regions::ATTRIBUTION;
    if status.is_empty() {
        a.to_string()
    } else {
        format!("{status} · {a}")
    }
}

/// Tab or the pad's Y gives the globe the keys on a Regions page (and
/// takes them back, as Esc and B do); while it has them the menu does not
/// read this frame's input (`menu_input`).
pub fn capture(world: &mut World) -> bool {
    let shown = world.get_resource::<GlobeView>().is_some_and(|v| v.shown);
    let on_page = {
        let m = &world.resource::<crate::menu::MenuState>().menu;
        m.is_open() && matches!(m.page(), Some(MenuPage::Sub(p)) if with_globe(p))
    };
    if !shown || !on_page {
        return false;
    }
    // In VR the controllers drive the globe and the list at once (the
    // right stick, the triggers and A the globe; spec 14I): no focus to
    // hand over, the menu reads its input.
    if world.get_resource::<GlobeView>().is_some_and(|v| v.stick) {
        return false;
    }
    let keys = world.get_resource::<ButtonInput<KeyCode>>();
    let key = |k: KeyCode| keys.is_some_and(|i| i.just_pressed(k));
    let (tab, esc) = (key(KeyCode::Tab), key(KeyCode::Escape));
    let mut q = world.query::<&Gamepad>();
    let (y, b) = q.iter(world).fold((false, false), |(y, b), p| {
        (
            y || p.just_pressed(GamepadButton::North),
            b || p.just_pressed(GamepadButton::East),
        )
    });
    let mut view = world.resource_mut::<GlobeView>();
    if tab || y {
        view.keys = !view.keys;
        return true;
    }
    if view.keys && (esc || b) {
        view.keys = false;
        return true;
    }
    view.keys
}

/// The hint while the globe has the keys.
pub fn globe_hint(world: &World) -> Option<String> {
    let v = world.get_resource::<GlobeView>()?;
    if v.shown && v.stick {
        return Some(crate::globe::vr_hint(v.purpose).to_string());
    }
    (v.shown && v.keys).then(|| match v.purpose {
        crate::globe::GlobePurpose::StartPoint => {
            "Globe: arrows turn  +/- zoom  Enter/A pick a start  Tab/Y list".to_string()
        }
        crate::globe::GlobePurpose::Regions => {
            "Globe: arrows turn  +/- zoom  Enter/A pick  Tab/Y list".to_string()
        }
        crate::globe::GlobePurpose::Area => {
            "Globe: drag draws  arrows turn  +/- zoom  Enter/A block  Tab/Y list".to_string()
        }
    })
}

const VERBS: [&str; 11] = [
    "list", "show", "select", "download", "pause", "resume", "cancel", "delete", "update", "check",
    "pick",
];

fn run(world: &mut World, verb: &str, args: &[String]) -> Result<String, String> {
    let index = index(world).ok_or("no area index in this build")?;
    let arg = |i: usize| args.get(i).map(String::as_str);
    let sel_of = |id: &str| -> Result<Selection, String> {
        let s = Selection::from_region_id(id);
        if s.valid(&index) {
            Ok(s)
        } else {
            Err(format!("no area or ready-made region {id}"))
        }
    };
    match verb {
        "list" => {
            let mut out: Vec<String> = Vec::new();
            for r in &index.ready_made {
                out.push(format!(
                    "ready:{} – {} (ready-made), {}",
                    r.id,
                    r.display_name(),
                    format_size(r.bytes)
                ));
            }
            for a in &index.areas {
                if let Some(l) = model::listed(&index, a, model::PARTLY_BUILT) {
                    out.push(format!(
                        "{}{} – {}",
                        "  ".repeat(usize::from(a.level)),
                        a.id,
                        l.label()
                    ));
                }
            }
            let s = &world.resource::<RegionDownloads>().status;
            for r in &s.regions {
                out.push(format!("kept: {} – {}", r.id, model::progress(r)));
            }
            Ok(out.join("\n"))
        }
        "show" => {
            let sel = match arg(0) {
                Some(id) => sel_of(id)?,
                None => selection(world, &index),
            };
            let set = model::download_set(&index, &sel).unwrap_or_default();
            Ok(format!(
                "{} [{}]: {}, {} tiles in {} world(s)",
                model::name(&index, &sel),
                sel.region_id(),
                format_size(set.bytes),
                set.tile_count(),
                set.tiles.len()
            ))
        }
        "select" => {
            let sel = sel_of(arg(0).ok_or("region select ID (all, ready:ID, an area id)")?)?;
            let name = model::name(&index, &sel);
            let mut s = world.resource_mut::<RegionSelect>();
            s.clear_notice();
            s.choose(sel.id());
            Ok(format!("selected {name}"))
        }
        "download" => {
            let sel = match arg(0) {
                Some(id) => sel_of(id)?,
                None => selection(world, &index),
            };
            let mut req = model::request(&index, &sel).ok_or("nothing to download")?;
            // The far view kept out to the render distance's upper limit
            // (spec 4.7.4 Q12; unlimited: 400 km).
            req.far_km = Some(
                crate::view_distance::upper_limit(world).map_or(ocw_world::lod::L3_RANGE_M, |m| {
                    m.min(ocw_world::lod::L3_RANGE_M)
                }) / 1000.0,
            );
            let msg = format!("downloading {} ({})", req.name, format_size(req.estimate));
            world
                .resource::<RegionDownloads>()
                .send(Dl::Download(req))?;
            Ok(msg)
        }
        "pause" | "resume" | "cancel" | "delete" | "update" => {
            let id = arg(0)
                .ok_or_else(|| format!("region {verb} ID"))?
                .to_owned();
            let dl = world.resource::<RegionDownloads>();
            if dl.downloader.is_some() && dl.status.region(&id).is_none() {
                return Err(format!("{id} is not in the download list"));
            }
            dl.send(match verb {
                "pause" => Dl::Pause(id.clone()),
                "resume" => Dl::Resume(id.clone()),
                "cancel" => Dl::Cancel(id.clone()),
                "delete" => Dl::Delete(id.clone()),
                _ => Dl::Update(id.clone()),
            })?;
            Ok(format!("{verb} {id}"))
        }
        "check" => {
            world.resource::<RegionDownloads>().send(Dl::CheckUpdates)?;
            Ok("looking for newer versions of the kept regions".into())
        }
        // A click on the globe at a place, as the globe's own pick does
        // on what it draws (`globe pick`).
        "pick" => {
            let num = |i: usize, what: &str| -> Result<f64, String> {
                arg(i)
                    .ok_or_else(|| format!("region pick LAT LON [LEVEL]: {what} missing"))?
                    .parse::<f64>()
                    .map_err(|e| format!("{what}: {e}"))
            };
            let (lat, lon) = (num(0, "latitude")?, num(1, "longitude")?);
            let level = arg(2)
                .map_or(Ok(3), str::parse::<u8>)
                .map_err(|e| e.to_string())?;
            let id = pick_at(&index, lat, lon, level);
            let mut s = world.resource_mut::<RegionSelect>();
            s.pick(id.as_deref());
            Ok(match id {
                Some(id) => index.area(&id).map_or(id, |a| a.display_name()),
                None => s.notice().unwrap_or("Not built yet").to_owned(),
            })
        }
        other => Err(format!("unknown: {other}")),
    }
}

/// World → Regions: the selection, the downloads, the globe's place,
/// `region …`.
pub struct RegionsPlugin;

impl Plugin for RegionsPlugin {
    fn build(&self, app: &mut App) {
        crate::region_select::init(app);
        crate::offline_area::build(app);
        app.init_resource::<RegionDownloads>()
            .add_systems(
                Update,
                (
                    poll,
                    // With its page, in the frame that opens it.
                    place_globe
                        .run_if(resource_exists::<crate::menu::MenuState>)
                        .after(crate::menu::menu_input)
                        .before(crate::menu::write_view),
                ),
            )
            .console_command(ConsoleCommand::new(
                Permission::User,
                Command::new("region")
                    .about("World → Regions (spec 4.7.4): list the areas and ready-made regions, show / select one (an area id, ready:ID or all), download it for offline rides, pause, resume, cancel, delete, update, check for updates; pick LAT LON [LEVEL] as a click on the globe")
                    .arg(Arg::new("what").value_parser(VERBS).default_value("list"))
                    .arg(
                        Arg::new("args")
                            .num_args(0..=3)
                            .allow_negative_numbers(true),
                    ),
                |world, m| {
                    let verb = m.get_one::<String>("what").cloned().unwrap_or_default();
                    let args: Vec<String> = m
                        .get_many::<String>("args")
                        .map(|v| v.cloned().collect())
                        .unwrap_or_default();
                    run(world, &verb, &args)
                },
            ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_client::region_selection::Source;
    use ocw_render::console::{ConsoleCorePlugin, ConsoleState};
    use ocw_worldstore::regions::{Engine, MemoryRegionStore, MemorySource};
    use std::sync::Mutex;

    /// A downloader that runs the engine on the calling thread.
    struct Inline(Mutex<Engine<MemorySource, MemoryRegionStore>>);

    impl RegionDownloader for Inline {
        fn send(&self, c: Dl) {
            let mut e = self.0.lock().unwrap();
            e.handle(c);
            while e.step(u64::MAX).is_some() {}
        }
        fn status(&self) -> Status {
            self.0.lock().unwrap().status()
        }
    }

    fn app(downloader: Option<Box<dyn RegionDownloader>>) -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin, RegionsPlugin));
        if let Some(d) = downloader {
            app.insert_resource(RegionDownloads::with(d));
        }
        app.update();
        app
    }

    fn run_line(app: &mut App, line: &str) -> Vec<String> {
        let n = app.world().resource::<ConsoleState>().log().len();
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue(line.to_string());
        app.update();
        app.update();
        app.world().resource::<ConsoleState>().log()[n..].to_vec()
    }

    fn current(app: &App) -> Option<String> {
        app.world()
            .resource::<RegionSelect>()
            .current()
            .map(str::to_owned)
    }

    /// `region select` / `pick` move the dropdowns through the selection
    /// the globe shares; a download from the menu's line reaches the
    /// downloader (packages not on this computer: the region stops and
    /// says so) and its state reaches the globe.
    #[test]
    fn the_region_command_drives_the_page() {
        let engine = Engine::open(MemorySource::default(), MemoryRegionStore::default());
        let mut app = app(Some(Box::new(Inline(Mutex::new(engine)))));
        run_line(&mut app, "region select osm-r62587");
        assert_eq!(current(&app).as_deref(), Some("osm-r62587"));
        let sel = app.world().resource::<RegionSelect>();
        assert_eq!(sel.source(), Source::Dropdowns);
        let rows = rows(app.world(), Page::Regions);
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[3].value.as_deref(), Some("Lörrach"));
        run_line(&mut app, "region download");
        let s = app.world().resource::<RegionDownloads>().status.clone();
        let r = s.region("osm-r62587").unwrap();
        assert!(
            matches!(&r.state, Some(State::Failed(m)) if m.contains("no package")),
            "{r:?}"
        );
        // The globe sees it in the list.
        assert!(matches!(
            app.world().resource::<RegionSelect>().cached("osm-r62587"),
            CachedState::Downloading { .. }
        ));
        // The action row offers Resume now.
        let rows = super::rows(app.world(), Page::Regions);
        assert_eq!(rows[4].label, "Resume");
        // Cancel: gone from the list and from the globe.
        run_line(&mut app, "region cancel osm-r62587");
        app.update();
        assert_eq!(
            app.world().resource::<RegionSelect>().cached("osm-r62587"),
            CachedState::NotCached
        );
        // A pick in the Atlantic: not built, the selection stays.
        let out = run_line(&mut app, "region pick 40 -30");
        assert!(out.iter().any(|l| l.contains("Not built yet")), "{out:?}");
        assert_eq!(
            app.world().resource::<RegionSelect>().notice(),
            Some("Not built yet")
        );
        assert_eq!(current(&app).as_deref(), Some("osm-r62587"));
        // The globe's pick (as R-3 writes it) moves the dropdowns.
        app.world_mut()
            .resource_mut::<RegionSelect>()
            .pick(Some("osm-r2106112"));
        let rows = super::rows(app.world(), Page::Regions);
        assert_eq!(rows[2].value.as_deref(), Some("Freiburg"));
        assert_eq!(rows[3].value.as_deref(), Some("All"));
        run_line(&mut app, "region pick 47.829 7.944 3");
        assert_eq!(current(&app).as_deref(), Some("osm-r62587"));
    }

    /// The browser has no downloader: Download is dimmed and says why;
    /// the command refuses.
    #[test]
    fn without_a_downloader_the_page_says_why() {
        let mut app = app(None);
        run_line(&mut app, "region select ready:andorra");
        assert_eq!(current(&app).as_deref(), Some("andorra"));
        let text = text(app.world(), Page::Regions);
        assert!(text.contains(&model::BROWSER_LATER.to_string()), "{text:?}");
        let out = run_line(&mut app, "region download");
        assert!(
            out.iter().any(|l| l.contains("Keep for offline")),
            "{out:?}"
        );
    }
}
