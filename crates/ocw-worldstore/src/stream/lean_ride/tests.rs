//! Spec 4.7.5 E2 part 2: the desktop's lean grid ride – the blocks come
//! ahead and go behind off the frame, the network keeps every index a
//! path holds, the blocks' places and tunnels leave and come back with
//! them.

use super::*;
use crate::stream::file::{GridSpec, OpenParams, grid_spec, open_grid_lean_at};
use crate::stream::grid::LeanAt;
use crate::stream::made_up;
use ocw_world::grid::feed::KEEP_REACH_M;

struct Opened {
    base: StreamedPackage,
    net: Arc<RoadNetwork>,
    ride: LeanRide,
    dir: std::path::PathBuf,
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ocw-lean-ride-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The made-up strip (seven 8 km blocks, one road along z = 1000 m)
/// opened lean around x = `at_x`, with at most `max_blocks`.
fn open(name: &str, at_x: f64, max_blocks: usize) -> Opened {
    let dir = scratch(name);
    let (index, _) = made_up::write_grid(&dir, "2026.12.18", 2000.0, 300);
    let g: GridSpec = grid_spec(&format!("{}#32N", index.display())).unwrap();
    let opts = crate::LoadOptions::new(
        Default::default(),
        crate::WorldCache::new(dir.join("cache")),
    );
    let lean = open_grid_lean_at(
        &g,
        &opts,
        OpenParams::default(),
        LeanAt::Local([at_x, made_up::ROAD_Z]),
        KEEP_REACH_M,
        &mut |_| {},
    )
    .unwrap();
    let base = lean.opened.base.package;
    let graph = base.base().graph.clone().unwrap();
    let numbering = Arc::new(lean.part.numbering().clone());
    let ride = LeanRide::new(
        &lean.blocks.zone.clone(),
        lean.part,
        source_of(lean.blocks),
        max_blocks,
    )
    .unwrap();
    let feed: Arc<dyn TileFeed> = ride.feed();
    let net = Arc::new(
        RoadNetwork::new(graph)
            .with_package_junctions(base.base())
            .with_wire_numbering(Some(numbering))
            .with_tile_feed(Some(feed)),
    );
    Opened {
        base,
        net,
        ride,
        dir,
    }
}

/// Looks at the rider at `x` and takes the answer (the test waits; the
/// frame never does): the new network if it changed, and the frame's time.
fn look(o: &mut Opened, now_s: f64, x: f64) -> (Option<Arc<RoadNetwork>>, f64) {
    let p = [x, made_up::ROAD_Z];
    let in_use: BTreeSet<usize> = o.net.nearest_open(p).map(|(e, _)| e).into_iter().collect();
    o.ride.step(now_s, &[p], &in_use);
    let mut slowest = 0.0f64;
    let started = std::time::Instant::now();
    loop {
        let t = std::time::Instant::now();
        let next = o.ride.apply(&mut o.base, &o.net);
        slowest = slowest.max(t.elapsed().as_secs_f64());
        if let Some(n) = next {
            return (Some(n), slowest);
        }
        if !o.ride.busy() {
            return (None, slowest);
        }
        assert!(
            started.elapsed().as_secs() < 20,
            "the worker never answered"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn idle_polls_and_unchanged_replies_leave_the_renderer_alone() {
    let mut o = open("stationary", 500.0, 3);
    let p = [500.0, made_up::ROAD_Z];
    if let Some(n) = look(&mut o, 0.0, p[0]).0 {
        o.net = n;
    }
    let before = o.ride.stats().changes;
    for now in [CHECK_S, 2.0 * CHECK_S] {
        assert!(o.ride.look_due(now));
        o.ride.step(now, &[p], &BTreeSet::new());
        assert!(o.ride.busy());
        assert!(!o.ride.look_due(now));
        let start = std::time::Instant::now();
        while o.ride.busy() {
            o.ride.apply_with(|| panic!("no blocks changed"), &o.net);
            assert!(start.elapsed().as_secs() < 20);
            std::thread::yield_now();
        }
        assert!(!o.ride.look_due(now));
        for _ in 0..120 {
            assert!(
                o.ride
                    .apply_with(|| panic!("no outstanding look"), &o.net)
                    .is_none()
            );
        }
    }
    assert_eq!(o.ride.stats().changes, before);
    let _ = std::fs::remove_dir_all(&o.dir);
}

/// A 49 km ride east across the seven blocks with at most 3 held: the
/// blocks ahead come before the rider reaches their line (a live road
/// 3 km ahead at every step), the blocks behind go, the road under the
/// rider keeps its index and id through every change, the frame's part
/// of a change is short.
#[test]
fn a_long_ride_holds_at_most_three_blocks_and_keeps_its_road() {
    let mut o = open("long", 500.0, 3);
    o.ride.check_s = 0.0;
    o.ride.set_rules(0.0, 3);
    let start_blocks = o.ride.stats().part.blocks;
    assert!(start_blocks <= 2, "only the start's blocks: {start_blocks}");
    let mut x = 500.0;
    let mut now = 0.0;
    let mut changes = 0;
    let mut slowest = 0.0f64;
    while x < 49_500.0 {
        let here = [x, made_up::ROAD_Z];
        let before = o.net.nearest_open(here).map(|(e, _)| e);
        let (next, frame_s) = look(&mut o, now, x);
        slowest = slowest.max(frame_s);
        if let Some(n) = next {
            changes += 1;
            let e = before.expect("a road under the rider");
            assert!(n.keeps_edges(&o.net, [e]), "the rider's road at {x}");
            assert_eq!(n.nearest_open(here).map(|(e, _)| e), Some(e), "at {x}");
            o.net = n;
        }
        let st = o.ride.stats();
        assert!(st.part.blocks <= 3, "{} blocks at {x}", st.part.blocks);
        // The road ahead is there before the rider comes near its end.
        let ahead = [(x + 3000.0).min(49_800.0), made_up::ROAD_Z];
        let (e, along) = o.net.nearest_open(ahead).expect("a road ahead");
        let p = o.net.geometry(e).point_at(along);
        assert!(
            (p[0] - ahead[0]).abs() < 30.0,
            "no road 3 km ahead of {x}: nearest at {p:?}; {}",
            o.ride.blocks_line()
        );
        x += 250.0;
        now += 1.0;
    }
    let st = o.ride.stats();
    assert!(changes >= 10, "{changes} changes");
    assert!(st.part.dropped >= 4, "{st:?}");
    assert!(st.peak_blocks <= 3, "{st:?}");
    assert_eq!(st.failed, 0);
    assert!(slowest < 0.25, "slowest frame part {slowest:.3} s");
    assert!(
        o.ride.blocks_line().starts_with("road blocks "),
        "{}",
        o.ride.blocks_line()
    );
    let _ = std::fs::remove_dir_all(&o.dir);
}

/// The made-up village Madeupberg (x 48.5 km, the last block) leaves the
/// ride's base with its block and comes back with it (spec 4.7.5 E2 part
/// 2: the base's per-block places dropped with their block).
#[test]
fn a_dropped_blocks_places_leave_the_base_and_come_back() {
    let has = |b: &StreamedPackage| {
        b.base()
            .places
            .as_ref()
            .is_some_and(|p| p.places.iter().any(|q| q.name == "Madeupberg"))
    };
    let mut o = open("places", 48_000.0, 2);
    o.ride.check_s = 0.0;
    o.ride.set_rules(0.0, 2);
    assert!(has(&o.base), "opened near the village");
    // Far west: the village's block goes.
    let mut now = 0.0;
    let mut x = 48_000.0;
    while x > 30_000.0 {
        if let (Some(n), _) = look(&mut o, now, x) {
            o.net = n;
        }
        x -= 1000.0;
        now += 1.0;
    }
    assert!(!has(&o.base), "dropped with its block");
    // Back east: it comes back, once.
    while x < 48_500.0 {
        if let (Some(n), _) = look(&mut o, now, x) {
            o.net = n;
        }
        x += 1000.0;
        now += 1.0;
    }
    let n = o.base.base().places.as_ref().map_or(0, |p| {
        p.places.iter().filter(|q| q.name == "Madeupberg").count()
    });
    assert_eq!(n, 1, "back once");
    let _ = std::fs::remove_dir_all(&o.dir);
}

/// The app's own game server takes each network from the feed (its
/// `regrow`, called every tick) exactly once, and its riders' places and
/// roads reach the ride's next look.
#[test]
fn the_apps_own_server_takes_each_network_once() {
    let mut o = open("server", 500.0, 6);
    o.ride.check_s = 0.0;
    let feed = o.ride.feed();
    let none = BTreeSet::new();
    assert!(
        feed.regrow(0.0, &[], &none, &o.net).is_none(),
        "nothing new"
    );
    // A bot of the server 20 km east: its blocks are asked for too.
    let bot = [20_500.0, made_up::ROAD_Z];
    assert!(feed.regrow(0.0, &[bot], &none, &o.net).is_none());
    let (next, _) = look(&mut o, 0.0, 500.0);
    let next = next.expect("the bot's blocks came");
    assert!(next.nearest_open(bot).is_some_and(|(e, a)| {
        let p = next.geometry(e).point_at(a);
        (p[0] - bot[0]).abs() < 30.0
    }));
    let got = feed
        .regrow(0.1, &[bot], &none, &o.net)
        .expect("the server's");
    assert_eq!(got.graph().edges.len(), next.graph().edges.len());
    assert!(feed.regrow(0.2, &[bot], &none, &o.net).is_none(), "once");
    assert_eq!(o.ride.stats().server_took, 1);
    let _ = std::fs::remove_dir_all(&o.dir);
}

#[test]
fn a_bound_set_at_the_riders_place_tells_how_far_beyond() {
    let o = open("bound", 500.0, 6);
    let feed = o.ride.feed();
    let none = BTreeSet::new();
    assert_eq!(feed.beyond_bound_m([90_000.0, 0.0]), 0.0, "no bound alone");
    assert!(o.ride.bound_here(1000.0).is_none(), "no place yet");
    let here = [2000.0, made_up::ROAD_Z];
    let _ = feed.regrow(0.0, &[here], &none, &o.net);
    assert_eq!(o.ride.bound_here(1000.0), Some(here));
    assert_eq!(feed.beyond_bound_m([2500.0, made_up::ROAD_Z]), 0.0);
    let past = feed.beyond_bound_m([4500.0, made_up::ROAD_Z]);
    assert!((past - 1500.0).abs() < 1e-6, "{past}");
    let _ = std::fs::remove_dir_all(&o.dir);
}
