//! Where to ride → *Download for offline* in both apps (spec 4.7.5 O1 (b),
//! O4 (a), stage E6 part 2): the glue of [`ocw_client::menu::offline_area`].
//! The globe beside the page (`GlobePurpose::Area`) hands over each
//! dragged rectangle and each click or tap; they become the selected 8 km
//! blocks, which the globe draws ([`GlobeMarks::blocks`]); the page shows
//! their count and size and downloads them through the app's region
//! downloader (`crate::regions::RegionDownloads`, the same engine and
//! download list as the named regions).
//!
//! Console: `area show | rect LAT LON LAT LON | toggle LAT LON | clear |
//! drag draw|turn | download`.

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::menu::offline_area::{
    self as model, AreaBlocks, AreaInfo, AreaPlan, COMMAND, DragMode, Toggled,
};
use ocw_client::menu::pages::Row;
use ocw_client::menu::streamed::lat_lon_label;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_world::area_index::format_size;
use ocw_worldstore::regions::Command as Dl;

use crate::globe::{GlobeMarks, GlobePurpose, GlobeView};
use crate::regions::RegionDownloads;

/// The selection, its plan and how a drag acts.
#[derive(Resource, Debug, Clone, Default)]
pub struct OfflineArea {
    pub area: AreaBlocks,
    pub plan: AreaPlan,
    pub drag: DragMode,
    pub notice: Option<String>,
    /// Bumped on every change (the globe's marks follow).
    pub revision: u64,
    /// The globe flies to frame the area (set by `area rect` from the
    /// console and when the page opens with an area).
    pub frame: bool,
}

impl OfflineArea {
    fn set(&mut self, world_index: Option<&ocw_world::area_index::AreaIndex>, area: AreaBlocks) {
        self.plan = world_index.map_or_else(AreaPlan::default, |ix| model::plan(ix, &area));
        self.area = area;
        self.revision += 1;
    }
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<OfflineArea>()
        .init_resource::<GlobeView>()
        .init_resource::<GlobeMarks>()
        .add_systems(Update, (take_globe, sync_marks, frame_area).chain())
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new(COMMAND)
                .about("Where to ride -> Download for offline (spec 4.7.5 O1): show the area; rect LAT LON LAT LON as a drag on the globe (snapped to 8 km blocks); toggle LAT LON as a tap (a block at the edge); clear; drag draw|turn; download")
                .arg(
                    Arg::new("what")
                        .value_parser(["show", "rect", "toggle", "clear", "drag", "download"])
                        .default_value("show"),
                )
                .arg(
                    Arg::new("args")
                        .num_args(0..=4)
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

/// What the page shows.
pub fn info(world: &World) -> AreaInfo {
    let a = world
        .get_resource::<OfflineArea>()
        .cloned()
        .unwrap_or_default();
    let dl = world.get_resource::<RegionDownloads>();
    AreaInfo {
        area: a.area,
        plan: a.plan,
        drag: a.drag,
        no_downloader: match dl.and_then(|d| d.downloader.as_ref()) {
            Some(_) => None,
            None => Some("not in the browser yet"),
        },
        downloads: dl.map(|d| d.status.clone()).unwrap_or_default(),
        notice: a.notice,
    }
}

pub fn rows(world: &World) -> Vec<Row> {
    model::rows(&info(world))
}

pub fn text(world: &World) -> Vec<String> {
    model::text(&info(world))
}

/// The area's name in the download list: the nearest named place of the
/// streamed map, else its middle's coordinates.
fn area_name(world: &World, a: &AreaBlocks) -> String {
    let Some((lat, lon)) = a.centre() else {
        return "Area".into();
    };
    let files = world
        .get_resource::<crate::world_list::StreamedWorldsMenu>()
        .zip(world.get_resource::<crate::globe_names::GlobeNames>())
        .map(|(m, n)| n.store.place_files(m.0.globe_worlds()))
        .unwrap_or_default();
    let n = a.len();
    let blocks = format!("{n} block{}", if n == 1 { "" } else { "s" });
    match ocw_client::menu::places::place_at(&files, lat, lon) {
        Some((p, _)) => format!("Area around {}, {blocks}", p.name),
        None => format!("Area at {}, {blocks}", lat_lon_label(lat, lon)),
    }
}

fn num(args: &[String], i: usize, what: &str) -> Result<f64, String> {
    args.get(i)
        .ok_or_else(|| format!("{what} missing"))?
        .parse::<f64>()
        .map_err(|_| format!("{what}: not a number"))
}

fn apply_rect(world: &mut World, a: (f64, f64), b: (f64, f64)) -> Result<String, String> {
    let index = crate::regions::index(world);
    let area = AreaBlocks::rect(a, b);
    let mut s = world.resource_mut::<OfflineArea>();
    match area {
        Ok(area) => {
            s.set(index.as_deref(), area);
            s.notice = None;
            Ok(model::summary(&s.plan))
        }
        Err(e) => {
            s.notice = Some(format!("Not taken: {e}."));
            s.revision += 1;
            Err(e)
        }
    }
}

fn apply_toggle(world: &mut World, lat: f64, lon: f64) -> Result<String, String> {
    let index = crate::regions::index(world);
    let mut s = world.resource_mut::<OfflineArea>();
    let mut area = s.area.clone();
    let t = area.toggle(lat, lon);
    match t {
        Toggled::Added(_) | Toggled::Removed(_) => {
            s.set(index.as_deref(), area);
            s.notice = None;
            Ok(format!(
                "{} - {}",
                if matches!(t, Toggled::Added(_)) {
                    "added"
                } else {
                    "removed"
                },
                model::summary(&s.plan)
            ))
        }
        Toggled::Refused(why) => {
            s.notice = Some(format!("That block: {why}."));
            s.revision += 1;
            Err(why.into())
        }
    }
}

fn run(world: &mut World, verb: &str, args: &[String]) -> Result<String, String> {
    match verb {
        "show" => {
            let i = info(world);
            if i.area.is_empty() {
                return Ok(
                    "no area: drag a rectangle on the globe (area rect LAT LON LAT LON)".into(),
                );
            }
            let z = i.area.zone.expect("a zone with blocks");
            let names: Vec<String> = i.area.blocks.iter().map(|b| b.name(z)).collect();
            Ok(format!(
                "{} [{}], {} tiles: {}",
                model::summary(&i.plan),
                i.area.id(),
                i.plan.tile_count(),
                names.join(" ")
            ))
        }
        "rect" => {
            let out = apply_rect(
                world,
                (num(args, 0, "lat1")?, num(args, 1, "lon1")?),
                (num(args, 2, "lat2")?, num(args, 3, "lon2")?),
            )?;
            // Typed, not dragged: the globe shows it.
            world.resource_mut::<OfflineArea>().frame = true;
            Ok(out)
        }
        "toggle" => apply_toggle(world, num(args, 0, "lat")?, num(args, 1, "lon")?),
        "clear" => {
            let mut s = world.resource_mut::<OfflineArea>();
            s.set(None, AreaBlocks::default());
            s.notice = None;
            Ok("area cleared".into())
        }
        "drag" => {
            let mode = match args.first().map(String::as_str) {
                Some("draw") => DragMode::Draws,
                Some("turn") => DragMode::Turns,
                _ => return Err("area drag draw|turn".into()),
            };
            world.resource_mut::<OfflineArea>().drag = mode;
            Ok(format!("a drag on the globe {}", mode.label()))
        }
        "download" => {
            let a = world.resource::<OfflineArea>().clone();
            if a.area.is_empty() {
                return Err("no area: drag a rectangle on the globe".into());
            }
            let name = area_name(world, &a.area);
            let mut req =
                model::request(&a.area, &a.plan, &name).ok_or("nothing built in the area")?;
            // The far view kept out to the render distance's upper limit,
            // as for a named region (4.7.4 Q12).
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
        other => Err(format!("unknown: {other}")),
    }
}

/// The globe's rectangles and taps on this page become the selection; the
/// page's drag mode goes to the globe.
fn take_globe(world: &mut World) {
    let draws = world.resource::<OfflineArea>().drag == DragMode::Draws;
    let (rects, taps) = {
        let mut v = world.resource_mut::<GlobeView>();
        if v.purpose != GlobePurpose::Area {
            return;
        }
        if v.area_draws != draws {
            v.area_draws = draws;
        }
        if v.area_rects.is_empty() && v.picks.is_empty() {
            return;
        }
        (
            std::mem::take(&mut v.area_rects),
            std::mem::take(&mut v.picks),
        )
    };
    for (a, b) in rects {
        let _ = apply_rect(world, a, b);
    }
    for (lat, lon) in taps {
        let _ = apply_toggle(world, lat, lon);
    }
}

/// The globe flies to frame the area when asked, and when the page opens
/// with one.
fn frame_area(world: &mut World, mut was: Local<bool>) {
    let showing = world
        .get_resource::<GlobeView>()
        .is_some_and(|v| v.shown && v.purpose == GlobePurpose::Area);
    let opened = showing && !*was;
    *was = showing;
    if !showing {
        return;
    }
    let a = world.resource::<OfflineArea>();
    if !(a.frame || opened) || a.area.is_empty() {
        return;
    }
    let pts: Vec<(f64, f64)> = a
        .area
        .rings()
        .iter()
        .flatten()
        .map(|p| (p[0], p[1]))
        .collect();
    let mut q = world.query_filtered::<&Window, With<bevy::window::PrimaryWindow>>();
    let (w, h) = q
        .iter(world)
        .next()
        .map_or((1280.0, 720.0), |w| (w.width(), w.height()));
    let r = world
        .resource::<GlobeView>()
        .rect
        .unwrap_or([0.0, 0.0, (w * 2.0 / 3.0).round(), h]);
    let vp = ocw_client::globe::Viewport::new(f64::from(r[2]), f64::from(r[3]));
    world.resource_mut::<OfflineArea>().frame = false;
    if let Some(to) = ocw_client::globe::GlobeCamera::frame(vp, &pts) {
        world.resource_mut::<GlobeView>().globe.fly_to(to);
    }
}

/// The globe draws the selected blocks and the rectangle being dragged.
fn sync_marks(world: &mut World, mut made: Local<Option<(u64, Option<[u64; 4]>)>>) {
    let v = world.resource::<GlobeView>();
    if v.purpose != GlobePurpose::Area {
        *made = None;
        return;
    }
    let drag = v.area_drag;
    let area = world.resource::<OfflineArea>();
    let key = (
        area.revision,
        drag.map(|(a, b)| [a.0, a.1, b.0, b.1].map(f64::to_bits)),
    );
    if *made == Some(key) {
        return;
    }
    let rings = area.area.rings();
    let drag_ring = drag.map(|(a, b)| {
        let (s, n) = (a.0.min(b.0), a.0.max(b.0));
        let (w, e) = (a.1.min(b.1), a.1.max(b.1));
        vec![[s, w], [s, e], [n, e], [n, w]]
    });
    *made = Some(key);
    let mut m = world.resource_mut::<GlobeMarks>();
    m.blocks = rings;
    m.drag = drag_ring;
    m.revision += 1;
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_client::menu::pages::{Activate, Page};
    use ocw_render::console::{ConsoleCorePlugin, ConsoleState};
    use ocw_worldstore::regions::{
        Engine, MemoryRegionStore, MemorySource, RegionDownloader, Status,
    };
    use std::sync::Mutex;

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

    fn app(downloader: bool) -> App {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            ConsoleCorePlugin,
            crate::regions::RegionsPlugin,
        ));
        if downloader {
            let engine = Engine::open(MemorySource::default(), MemoryRegionStore::default());
            app.insert_resource(RegionDownloads::with(Box::new(Inline(Mutex::new(engine)))));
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

    /// Spec 4.7.5 O1 (b) at the app layer: a rectangle dragged on the
    /// globe (as the globe hands it over) becomes 8 km blocks, drawn on
    /// the globe; the page shows the count and size; a tap at the edge
    /// adds a block; Download reaches the downloader with the blocks'
    /// tiles (no margin, O4 (a)) and the download list shows it.
    #[test]
    fn a_rectangle_dragged_on_the_globe_is_downloaded() {
        let mut app = app(true);
        {
            let mut v = app.world_mut().resource_mut::<GlobeView>();
            v.purpose = GlobePurpose::Area;
            v.area_rects.push(((48.74, 8.20), (48.79, 8.27)));
        }
        app.update();
        app.update();
        let a = app.world().resource::<OfflineArea>().clone();
        assert!(!a.area.is_empty());
        assert!(app.world().resource::<GlobeView>().area_draws);
        let marks = app.world().resource::<GlobeMarks>().clone();
        assert_eq!(marks.blocks.len(), a.area.len());
        let rows = crate::regions::rows(app.world(), Page::OfflineArea);
        let v0 = rows[0].value.clone().unwrap();
        assert!(
            v0.contains(&format!("{} blocks, about", a.area.len())),
            "{v0}"
        );
        assert_eq!(
            rows[2].confirm,
            Some(Activate::Command("area download".into()))
        );
        // A tap east of the area adds a block there.
        let z = a.area.zone.unwrap();
        let east = a.area.blocks.iter().map(|b| b.e_km).max().unwrap() + 8;
        let n_km = a.area.blocks.iter().next().unwrap().n_km;
        let (la, lo) = model::Block { e_km: east, n_km }.centre(z);
        app.world_mut()
            .resource_mut::<GlobeView>()
            .picks
            .push((la, lo));
        app.update();
        app.update();
        assert_eq!(
            app.world().resource::<OfflineArea>().area.len(),
            a.area.len() + 1
        );
        assert_eq!(
            app.world().resource::<GlobeMarks>().blocks.len(),
            a.area.len() + 1
        );
        // Download: the engine gets the area (no packages here: it stops
        // and says so) and the download list holds it.
        let out = run_line(&mut app, "area download");
        assert!(
            out.iter().any(|l| l.contains("downloading Area")),
            "{out:?}"
        );
        let s = app.world().resource::<RegionDownloads>().status.clone();
        assert_eq!(s.regions.len(), 1);
        assert!(s.regions[0].id.starts_with("area:32N:"));
        let rows = crate::regions::rows(app.world(), Page::OfflineArea);
        assert_eq!(rows[2].confirm, Some(Activate::Disabled));
        assert_eq!(rows.last().unwrap().value.as_deref(), Some("1"));
        // Its page in the list has no "Show on the Regions page".
        let r = crate::regions::rows(app.world(), Page::RegionDownload(0));
        assert!(r.iter().all(|r| r.label != "Show on the Regions page"));
    }

    /// The drag row switches the globe's drag between drawing and
    /// turning; a refused tap says why; the browser (no downloader) dims
    /// Download and says why; `area clear` empties it.
    #[test]
    fn drag_mode_refusals_and_the_browser() {
        let mut app = app(false);
        app.world_mut().resource_mut::<GlobeView>().purpose = GlobePurpose::Area;
        run_line(&mut app, "area drag turn");
        app.update();
        assert!(!app.world().resource::<GlobeView>().area_draws);
        run_line(&mut app, "area rect 48.74 8.20 48.79 8.27");
        let out = run_line(&mut app, "area toggle 47.14 9.52");
        assert!(
            out.iter().any(|l| l.contains("not next to the area")),
            "{out:?}"
        );
        let t = crate::regions::text(app.world(), Page::OfflineArea);
        assert!(t[1].starts_with("That block:"), "{t:?}");
        let rows = crate::regions::rows(app.world(), Page::OfflineArea);
        assert_eq!(rows[1].value.as_deref(), Some("turns the globe"));
        assert_eq!(rows[2].confirm, Some(Activate::Disabled));
        assert_eq!(rows[2].value.as_deref(), Some("not in the browser yet"));
        let out = run_line(&mut app, "area download");
        assert!(
            out.iter().any(|l| l.contains("Keep for offline")),
            "{out:?}"
        );
        run_line(&mut app, "area clear");
        assert!(app.world().resource::<OfflineArea>().area.is_empty());
        app.update();
        assert!(app.world().resource::<GlobeMarks>().blocks.is_empty());
    }
}
