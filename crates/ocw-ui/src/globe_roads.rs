//! The roads of every built world on Change world's globe in both apps
//! (spec 3.2.1 *Start point on the globe*, decision of 2026-12-18: the
//! globe showed street names floating with no streets over the worlds not
//! ridden now):
//!
//! - **(a) The name index's roads:** the named roads of the name files the
//!   globe has read (`crate::globe_names`) become lines for every built
//!   world, by zoom – the major roads first as the camera comes down, the
//!   streets closer in (`ocw_client::globe::roads`).
//! - **(c) The graph blocks under the view:** below
//!   [`BLOCKS_BELOW_KM`] the blocks under the view are fetched through the
//!   stream cache (`ocw_worldstore::globe_blocks`: the blocks a ride would
//!   use, kept in its store) and all their roads are drawn, in place of
//!   the index's lines in their squares; a few at once, cancelled when
//!   the view moves away or rises, never blocking the frame – while they
//!   load, the index's lines stay.
//!
//! The world ridden now keeps its loaded roads (`crate::start_pick`): no
//! index lines for it where those are drawn, none of its blocks fetched.
//! The app gives the fetcher ([`GlobeBlockFetch`]: threads on the desktop,
//! futures in the browser); without one only (a) is drawn. Console:
//! `globe.roads`.

use bevy::prelude::*;
use clap::Command;
use ocw_client::globe::roads::index_lines;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
pub use ocw_worldstore::globe_blocks::BLOCKS_BELOW_KM;
use ocw_worldstore::globe_blocks::{BlockAsk, BlockJobs, GlobeBlocks};
use ocw_worldstore::names::NameView;
use ocw_worldstore::world_list::ListedWorld;

use crate::globe::{GlobeMarks, GlobePurpose, GlobeView};
use crate::globe_names::GlobeNames;
use crate::start_pick::ROADS_BELOW_KM;
use crate::world_list::StreamedWorldsMenu;

/// How the app fetches a graph block's roads: [`BlockJobs::wanted`]
/// before it starts (a cancelled block is skipped), [`BlockJobs::put`]
/// with the answer.
pub trait BlockFetch: Send + Sync + 'static {
    fn request(&self, ask: BlockAsk, jobs: BlockJobs);

    /// Where a route of a listed world runs (spec 3.2.8 stage 6), into
    /// `to`. An app that shows no routes has no answer.
    fn route(&self, _ask: RouteAsk, to: RouteInbox) {
        if let Ok(mut g) = to.lock() {
            *g = Some(Err("this app draws no routes".into()));
        }
    }
}

/// A route of a listed world: its world, name, and the graph block it
/// starts in.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteAsk {
    pub spec: String,
    pub name: String,
    pub block: String,
}

/// Where the line of a route comes to.
pub type RouteInbox = std::sync::Arc<std::sync::Mutex<Option<Result<RouteLine, String>>>>;
pub use ocw_worldstore::stream::grid::route_line::RouteLine;

/// The app's block fetcher.
#[derive(Resource)]
pub struct GlobeBlockFetch(pub Box<dyn BlockFetch>);

/// The blocks asked for and read, what is drawn.
#[derive(Resource, Default)]
pub struct GlobeRoads {
    pub blocks: GlobeBlocks,
    jobs: BlockJobs,
    /// Blocks refused (for `globe.roads`; the last few).
    pub errors: Vec<String>,
    /// What is drawn: index lines, block lines, blocks shown.
    pub drawn: (usize, usize, usize),
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<GlobeRoads>()
        .add_systems(
            Update,
            (plan_blocks, draw)
                .chain()
                .after(crate::globe_names::NamesSet),
        )
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("globe.roads").about(
                "The Change world globe's roads of the worlds not ridden now (spec 3.2.1): the name index's lines, the graph blocks under the view asked, read and drawn",
            ),
            |world, _| Ok(status(world)),
        ));
}

fn showing(world: &World) -> bool {
    world
        .get_resource::<GlobeView>()
        .is_some_and(|v| v.shown && v.purpose == GlobePurpose::StartPoint)
}

/// The blocks under the view asked for, the answers taken in.
fn plan_blocks(world: &mut World) {
    if !showing(world) {
        let gone = world.resource_mut::<GlobeRoads>().blocks.cancel_all();
        if !gone.is_empty() {
            world.resource::<GlobeRoads>().jobs.clear();
        }
        return;
    }
    let view = crate::globe_names::name_view(world);
    world.resource_scope::<GlobeRoads, _>(|world, mut roads| {
        // The answers.
        for (key, r) in roads.jobs.take() {
            match roads.blocks.feed(&key, r) {
                Ok(true) => debug!("globe roads: block {} read", key.block.name()),
                Ok(false) => {}
                Err(e) => {
                    warn!("globe roads: {e}");
                    roads.errors.push(e);
                    let n = roads.errors.len();
                    if n > 8 {
                        roads.errors.drain(..n - 8);
                    }
                }
            }
        }
        let Some(fetch) = world.get_resource::<GlobeBlockFetch>() else {
            return;
        };
        let menu = &world.resource::<StreamedWorldsMenu>().0;
        let step = roads
            .blocks
            .plan(menu.globe_worlds(), &view, &|w| menu.is_riding(w));
        if step.fetch.is_empty() && step.cancel.is_empty() {
            return;
        }
        roads.jobs.apply(&step);
        for k in &step.cancel {
            debug!("globe roads: block {} no longer under the view", k.block.name());
        }
        for a in step.fetch {
            info!(block = %a.key.block.name(), world = %a.key.spec, "globe roads: fetching a graph block under the view");
            fetch.0.request(a, roads.jobs.clone());
        }
    });
}

/// What [`draw`] made the lines for: the camera's altitude band and
/// point, the names' and blocks' revisions, the worlds.
type Drawn = Option<(i32, (i64, i64), u64, u64, u64, Option<String>)>;

/// The view's lines into [`GlobeMarks::far_roads`].
fn draw(world: &mut World, mut last: Local<Drawn>) {
    if !showing(world) {
        if last.take().is_some() {
            let mut m = world.resource_mut::<GlobeMarks>();
            if !m.far_roads.is_empty() {
                m.far_roads.clear();
                m.revision += 1;
            }
            world.resource_mut::<GlobeRoads>().drawn = (0, 0, 0);
        }
        return;
    }
    let view = crate::globe_names::name_view(world);
    let names_rev = world
        .get_resource::<GlobeNames>()
        .map_or(0, |n| n.store.revision());
    let blocks_rev = world.resource::<GlobeRoads>().blocks.revision();
    let (listed, ridden) = {
        let m = &world.resource::<StreamedWorldsMenu>().0;
        (m.revision, m.riding.clone())
    };
    // The lines are made again when the camera moved a quarter of the
    // view, changed its altitude by a quarter, or something came.
    let band = (view.altitude_km.max(0.01).ln() / 1.25f64.ln()).floor() as i32;
    let cell = (view.radius_km.max(0.2) / 4.0) / 111.0;
    let at = (
        (view.lat / cell).round() as i64,
        (view.lon / cell).round() as i64,
    );
    let key = Some((band, at, names_rev, blocks_rev, listed, ridden));
    if *last == key {
        return;
    }
    *last = key;
    let (lines, drawn) = lines_for(world, &view);
    let mut m = world.resource_mut::<GlobeMarks>();
    if !(lines.is_empty() && m.far_roads.is_empty()) {
        m.far_roads = lines;
        m.revision += 1;
    }
    world.resource_mut::<GlobeRoads>().drawn = drawn;
}

/// The lines of `view`: the read blocks' roads, the index's roads around
/// them (not of the world ridden now below [`ROADS_BELOW_KM`], where its
/// own roads are drawn).
/// Globe lines: (lat, lon, height m) points.
type Lines = Vec<Vec<[f64; 3]>>;

fn lines_for(world: &World, view: &NameView) -> (Lines, (usize, usize, usize)) {
    let menu = &world.resource::<StreamedWorldsMenu>().0;
    let worlds = menu.globe_worlds();
    let skip = |w: &ListedWorld| menu.is_riding(w);
    let shown = world
        .resource::<GlobeRoads>()
        .blocks
        .shown(worlds, view, &skip);
    let others: Vec<ListedWorld> = if view.altitude_km <= ROADS_BELOW_KM {
        worlds.iter().filter(|w| !skip(w)).cloned().collect()
    } else {
        worlds.to_vec()
    };
    let files = world
        .get_resource::<GlobeNames>()
        .map(|n| n.store.shown(&others, view))
        .unwrap_or_default();
    let refs: Vec<&ocw_world::grid::names::NameIndex> = files.iter().map(|f| f.as_ref()).collect();
    let replaced = |lat: f64, lon: f64| shown.iter().any(|b| b.covers(lat, lon));
    let mut lines = index_lines(
        &refs,
        (view.lat, view.lon),
        view.radius_km * 1.5 + 2.0,
        view.altitude_km,
        &replaced,
    );
    let index_n = lines.len();
    for b in &shown {
        lines.extend(b.lines.iter().cloned());
    }
    let block_n = lines.len() - index_n;
    (lines, (index_n, block_n, shown.len()))
}

/// `globe.roads`.
fn status(world: &World) -> String {
    let Some(r) = world.get_resource::<GlobeRoads>() else {
        return "no globe roads".into();
    };
    let (index_n, block_n, shown) = r.drawn;
    let mut s = format!(
        "drawn: {index_n} index lines, {block_n} block lines from {shown} block(s); blocks: {} read, {} asked{}",
        r.blocks.loaded(),
        r.blocks.in_flight(),
        if world.contains_resource::<GlobeBlockFetch>() {
            ""
        } else {
            " (this app fetches no blocks)"
        }
    );
    for e in &r.errors {
        s.push_str("\nerror: ");
        s.push_str(e);
    }
    s
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::globe_names::memory_fetch;
    use ocw_client::client::ClientCore;
    use ocw_client::globe::GlobeCamera;
    use ocw_render::console::{ConsoleCorePlugin, ConsoleState};
    use ocw_world::grid::files::{GridIndex, INDEX_FORMAT, grid_files};
    use ocw_world::grid::{names, root};
    use ocw_world::manifest::{TrustStore, UnsignedPolicy};
    use ocw_worldstore::globe_blocks::BlockSource;
    use ocw_worldstore::stream::grid::IndexParams;
    use ocw_worldstore::stream::{MemoryFetch, MemoryStore, made_up};

    const SITE: &str = "https://files.invalid/worlds/grid/";

    /// The server's site: the made-up strip as a grid version (blocks,
    /// tiles, root and block manifests, name files) and its `latest`.
    fn site() -> Vec<(String, Vec<u8>)> {
        let pkg = made_up::package(400.0, 1);
        let (zone, files) = grid_files(&pkg).unwrap();
        let index = GridIndex {
            format: INDEX_FORMAT,
            version: "v1".into(),
            source: pkg.name.clone(),
            zones: vec![zone],
        };
        let mut built = root::build(Some(&index), None, "v1", 1).unwrap();
        let named = names::build(&made_up::frame(), pkg.graph.as_deref(), pkg.places.as_ref());
        built.add_names(&named);
        let base = format!("{SITE}v1/");
        let mut out: Vec<(String, Vec<u8>)> = files
            .into_iter()
            .chain(built.files.clone())
            .map(|(p, b)| (format!("{base}{p}"), b))
            .collect();
        out.push((format!("{SITE}latest"), b"v1".to_vec()));
        out.push((
            format!("{base}root.json"),
            root::to_unsigned_json(&built.root).into_bytes(),
        ));
        out
    }

    type Asked = Arc<Mutex<Vec<String>>>;
    type Held = Arc<Mutex<Vec<(BlockAsk, BlockJobs)>>>;

    /// Blocks answered from the site in memory: at once, or held back
    /// until the test lets them go (`hold`).
    struct MemBlocks {
        fetch: Arc<MemoryFetch>,
        source: Arc<BlockSource>,
        store: Arc<MemoryStore>,
        hold: bool,
        held: Arc<Mutex<Vec<(BlockAsk, BlockJobs)>>>,
        asked: Arc<Mutex<Vec<String>>>,
    }

    fn params() -> IndexParams {
        IndexParams {
            trust: TrustStore::default(),
            now_unix_s: 1,
            policy: UnsignedPolicy::Warn,
        }
    }

    fn run_one(m: &MemBlocks, ask: BlockAsk, jobs: BlockJobs) {
        if !jobs.wanted(&ask.key) {
            return;
        }
        let got = bevy::tasks::block_on(m.source.lines(
            m.fetch.as_ref(),
            &ask,
            &params(),
            Some(m.store.as_ref()),
        ));
        jobs.put(ask.key, got);
    }

    impl BlockFetch for MemBlocks {
        fn request(&self, ask: BlockAsk, jobs: BlockJobs) {
            self.asked.lock().unwrap().push(ask.key.block.name());
            if self.hold {
                self.held.lock().unwrap().push((ask, jobs));
            } else {
                run_one(self, ask, jobs);
            }
        }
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

    /// The app on the Change world page's globe, riding another world
    /// (Liechtenstein's grid on another site), the server's list and its
    /// files from memory.
    fn app(hold: bool) -> (App, Asked, Held) {
        let files = site();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let held = Arc::new(Mutex::new(Vec::new()));
        let blocks = MemBlocks {
            fetch: Arc::new(MemoryFetch::with(files.clone())),
            source: Arc::new(BlockSource::default()),
            store: Arc::new(MemoryStore::default()),
            hold,
            held: held.clone(),
            asked: asked.clone(),
        };
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .insert_resource(crate::RideAccess {
                client: no_client,
                client_mut: no_client_mut,
                send: |_, _| {},
            })
            .insert_resource(crate::world_list::memory_source(
                "https://files.invalid/worlds/catalogue.json",
                files.clone(),
                opened,
            ))
            .insert_resource(memory_fetch(files))
            .insert_resource(GlobeBlockFetch(Box::new(blocks)))
            .add_plugins(crate::world_list::WorldListPlugin);
        app.update();
        crate::world_list::refresh(app.world_mut()).unwrap();
        app.update();
        app.world_mut()
            .resource_mut::<StreamedWorldsMenu>()
            .0
            .riding = Some("https://files.invalid/other/grid/v3/root.json#32T".into());
        {
            let mut v = app.world_mut().resource_mut::<GlobeView>();
            v.shown = true;
            v.purpose = GlobePurpose::StartPoint;
        }
        (app, asked, held)
    }

    fn look(app: &mut App, x: f64, altitude_km: f64) {
        let (lat, lon) = made_up::frame().unproject([x, made_up::ROAD_Z]);
        app.world_mut()
            .resource_mut::<GlobeView>()
            .globe
            .jump_to(GlobeCamera::new(lat, lon, altitude_km));
        for _ in 0..4 {
            app.update();
        }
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

    /// Spec 3.2.1 (2026-12-18) at the app layer: on the Change world page
    /// riding one world, the globe over another built world draws its
    /// roads from the name index; close in it fetches the graph blocks
    /// under the view and draws all their roads in place of the index's.
    #[test]
    fn zooming_over_another_world_draws_its_roads_and_fetches_its_blocks() {
        let (mut app, asked, _) = app(false);
        let world_spec = app
            .world()
            .resource::<StreamedWorldsMenu>()
            .0
            .globe_worlds()[0]
            .spec
            .clone();
        // 200 km up: the secondary road is not drawn yet.
        look(&mut app, 20_000.0, 200.0);
        assert!(app.world().resource::<GlobeMarks>().far_roads.is_empty());
        // 20 km up: its line from the name index, without heights.
        look(&mut app, 20_000.0, 20.0);
        let m = app.world().resource::<GlobeMarks>().clone();
        assert!(!m.far_roads.is_empty(), "the index's road is drawn");
        assert!(m.far_roads.iter().flatten().all(|p| p[2].is_nan()));
        assert!(asked.lock().unwrap().is_empty(), "no block from 20 km");
        let said = run(&mut app, "globe.roads");
        assert!(said.contains("0 block lines"), "{said}");
        // 3 km up: the blocks under the view are fetched (two at a time)
        // and their roads drawn, with the roads' heights.
        look(&mut app, 20_000.0, 3.0);
        assert!(!asked.lock().unwrap().is_empty());
        let r = app.world().resource::<GlobeRoads>();
        assert!(r.blocks.loaded() >= 1, "{:?}", r.errors);
        assert!(r.drawn.1 > 0 && r.drawn.2 >= 1, "{:?}", r.drawn);
        let m = app.world().resource::<GlobeMarks>().clone();
        assert!(m.far_roads.iter().flatten().any(|p| p[2].is_finite()));
        let said = run(&mut app, "globe.roads");
        assert!(said.contains("read"), "{said}");
        // Riding that world: its own roads are drawn, none of its blocks
        // is fetched, no index lines below 30 km.
        app.world_mut()
            .resource_mut::<StreamedWorldsMenu>()
            .0
            .riding = Some(world_spec);
        let before = asked.lock().unwrap().len();
        look(&mut app, 30_000.0, 3.0);
        assert_eq!(asked.lock().unwrap().len(), before);
        assert!(app.world().resource::<GlobeMarks>().far_roads.is_empty());
    }

    /// Zooming out before the blocks came cancels them: the fetch skips
    /// them and nothing extra is drawn; the index's lines stay.
    #[test]
    fn zooming_out_cancels_the_block_fetches() {
        let (mut app, asked, held) = app(true);
        look(&mut app, 20_000.0, 3.0);
        assert!(!asked.lock().unwrap().is_empty());
        assert!(app.world().resource::<GlobeRoads>().blocks.in_flight() >= 1);
        look(&mut app, 20_000.0, 20.0);
        assert_eq!(app.world().resource::<GlobeRoads>().blocks.in_flight(), 0);
        let jobs: Vec<(BlockAsk, BlockJobs)> = held.lock().unwrap().drain(..).collect();
        assert!(jobs.iter().all(|(a, j)| !j.wanted(&a.key)), "skipped");
        for _ in 0..3 {
            app.update();
        }
        let r = app.world().resource::<GlobeRoads>();
        assert_eq!(r.blocks.loaded(), 0);
        assert_eq!(r.drawn.1, 0);
        assert!(!app.world().resource::<GlobeMarks>().far_roads.is_empty());
    }
}
