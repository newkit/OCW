//! World → Regions in both apps (spec 4.7.4 R-2): the page's rows and
//! text (`ocw_client::menu::regions`), the downloads, and the console's
//! `region list | show ID | select ID | download [ID] | pause ID | resume
//! ID | cancel ID | delete ID | update ID | check | pick LAT LON [LEVEL]`.
//!
//! The app supplies the downloader ([`RegionDownloads::downloader`]): the
//! desktop the engine on its thread over the packages on this computer
//! (`ocw_worldstore::regions::files`); the browser none yet – its *Keep
//! for offline* of a region is R-4 (with 4.7.1 Q8), so its page lists and
//! sizes the regions and says why it does not download.

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::menu::pages::Page;
use ocw_client::menu::regions::{self as model, Downloader, RegionsInfo};
use ocw_client::region_select::Selection;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_world::area_index::format_size;
use ocw_worldstore::regions::{Command as Dl, RegionDownloader, Status};

use crate::region_select::{RegionIndex, RegionSelect, RegionSelectPlugin};

/// The app's downloader and its last status.
#[derive(Resource, Default)]
pub struct RegionDownloads {
    /// `None`: this app does not download regions (the browser, R-4).
    pub downloader: Option<Box<dyn RegionDownloader>>,
    /// Read every frame from the downloader.
    pub status: Status,
}

impl RegionDownloads {
    pub fn with(downloader: Box<dyn RegionDownloader>) -> Self {
        let status = downloader.status();
        Self {
            downloader: Some(downloader),
            status,
        }
    }

    fn send(&self, c: Dl) -> Result<(), String> {
        match &self.downloader {
            Some(d) => {
                d.send(c);
                Ok(())
            }
            None => Err(model::BROWSER_LATER.into()),
        }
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

/// Runs `f` with what the Regions pages show.
pub fn with_info<T>(world: &World, f: impl FnOnce(&RegionsInfo) -> T) -> T {
    let index = world
        .get_resource::<RegionIndex>()
        .and_then(|i| i.0.clone());
    let default_sel = RegionSelect::default();
    let sel = world.get_resource::<RegionSelect>().unwrap_or(&default_sel);
    let empty = Status::default();
    let dl = world.get_resource::<RegionDownloads>();
    let status = dl.map_or(&empty, |d| &d.status);
    let downloader = match dl.and_then(|d| d.downloader.as_ref()) {
        Some(_) => Downloader::Available,
        None => Downloader::Missing(model::BROWSER_LATER),
    };
    f(&RegionsInfo {
        index: index.as_deref(),
        selection: sel.get(),
        downloads: status,
        downloader,
        cache_gb: cache_gb(world),
        note: sel.note.as_deref(),
    })
}

/// The rows of a Regions page.
pub fn rows(world: &World, page: Page) -> Vec<ocw_client::menu::pages::Row> {
    with_info(world, |i| model::rows(page, i))
}

/// The text over a Regions page's rows.
pub fn text(world: &World, page: Page) -> Vec<String> {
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

fn poll(mut dl: ResMut<RegionDownloads>) {
    let Some(d) = &dl.downloader else { return };
    let s = d.status();
    if dl.status != s {
        dl.status = s;
    }
}

const VERBS: [&str; 11] = [
    "list", "show", "select", "download", "pause", "resume", "cancel", "delete", "update", "check",
    "pick",
];

fn run(world: &mut World, verb: &str, args: &[String]) -> Result<String, String> {
    let index = world
        .get_resource::<RegionIndex>()
        .and_then(|i| i.0.clone())
        .ok_or("no area index in this build")?;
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
                None => world.resource::<RegionSelect>().get().clone(),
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
            world.resource_mut::<RegionSelect>().choose(sel);
            Ok(format!("selected {name}"))
        }
        "download" => {
            let sel = match arg(0) {
                Some(id) => sel_of(id)?,
                None => world.resource::<RegionSelect>().get().clone(),
            };
            let req = model::request(&index, &sel).ok_or("nothing to download")?;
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
            let mut s = world.resource_mut::<RegionSelect>();
            let pick = s.selection.pick_at(&index, lat, lon, level);
            let msg = pick.message(&index);
            s.note = matches!(pick, ocw_client::region_select::Pick::NotBuilt).then(|| msg.clone());
            Ok(msg)
        }
        other => Err(format!("unknown: {other}")),
    }
}

/// World → Regions: the selection, the downloads, `region …`.
pub struct RegionsPlugin;

impl Plugin for RegionsPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<RegionSelectPlugin>() {
            app.add_plugins(RegionSelectPlugin);
        }
        app.init_resource::<RegionDownloads>()
            .add_systems(Update, poll)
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
    use ocw_render::console::{ConsoleCorePlugin, ConsoleState};
    use ocw_worldstore::regions::{Engine, MemoryRegionStore, MemorySource, State};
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

    /// `region select` / `pick` move the dropdowns; a download from the
    /// menu's line reaches the downloader (packages not on this computer:
    /// the region stops and says so).
    #[test]
    fn the_region_command_drives_the_page() {
        let engine = Engine::open(MemorySource::default(), MemoryRegionStore::default());
        let mut app = app(Some(Box::new(Inline(Mutex::new(engine)))));
        run_line(&mut app, "region select osm-r62587");
        assert_eq!(
            app.world().resource::<RegionSelect>().get(),
            &Selection::Area("osm-r62587".into())
        );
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
        // The action row offers Resume now.
        let rows = super::rows(app.world(), Page::Regions);
        assert_eq!(rows[4].label, "Resume");
        // A pick in the Atlantic: not built, the selection stays.
        run_line(&mut app, "region pick 40 -30");
        let sel = app.world().resource::<RegionSelect>();
        assert_eq!(sel.note.as_deref(), Some("Not built yet"));
        assert_eq!(sel.get(), &Selection::Area("osm-r62587".into()));
        // The globe's message does the same as the console's pick.
        app.world_mut()
            .write_message(crate::region_select::RegionPick {
                lat: 47.829,
                lon: 7.944,
                max_level: 2,
            });
        app.update();
        assert_eq!(
            app.world().resource::<RegionSelect>().get(),
            &Selection::Area("osm-r2106112".into())
        );
    }

    /// The browser has no downloader: Download is dimmed and says why;
    /// the command refuses.
    #[test]
    fn without_a_downloader_the_page_says_why() {
        let mut app = app(None);
        run_line(&mut app, "region select ready:andorra");
        let text = text(app.world(), Page::Regions);
        assert!(text.contains(&model::BROWSER_LATER.to_string()), "{text:?}");
        let out = run_line(&mut app, "region download");
        assert!(
            out.iter().any(|l| l.contains("Keep for offline")),
            "{out:?}"
        );
    }
}
