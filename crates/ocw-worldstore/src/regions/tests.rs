//! The region download engine (spec 4.7.4 R-2 tests: download, pause /
//! resume, cancel, update, delete, the disk check, shared chunks once).

use super::*;
use crate::stream::load::tests::package;

const WORLD: &str = "fx/world";

fn bytes(version_bump: bool) -> Vec<u8> {
    let mut p = package();
    if version_bump {
        // A rebuild that changed one tile.
        let t = p.tiles.get_mut(&ocw_world::TileKey { x: 1, z: 1 }).unwrap();
        t.heights[0] += 7.0;
    }
    p.to_bytes()
}

fn source(version: u64) -> MemorySource {
    let mut s = MemorySource::default();
    s.add(WORLD, "test/mini", version, bytes(version > 3));
    s
}

fn request(id: &str, tiles: &[(i32, i32)]) -> RegionRequest {
    RegionRequest {
        id: id.into(),
        name: format!("Kreis {id}"),
        worlds: [(WORLD.to_string(), tiles.to_vec())].into(),
        estimate: 5_000,
        far_points: Vec::new(),
        far_km: None,
    }
}

fn engine(free: Option<u64>) -> Engine<MemorySource, MemoryRegionStore> {
    Engine::open(
        source(3),
        MemoryRegionStore {
            free,
            ..Default::default()
        },
    )
}

fn run(e: &mut Engine<MemorySource, MemoryRegionStore>) {
    for _ in 0..1000 {
        if e.step(u64::MAX).is_none() {
            return;
        }
    }
    panic!("the engine never finished");
}

fn state(e: &Engine<MemorySource, MemoryRegionStore>, id: &str) -> Option<State> {
    e.status().region(id).and_then(|r| r.state.clone())
}

#[test]
fn a_region_takes_the_base_and_its_tiles_verified() {
    let mut e = engine(None);
    e.handle(Command::Download(request("a", &[(0, 0), (1, 0)])));
    assert_eq!(state(&e, "a"), Some(State::Queued));
    // Before the plan the index's estimate shows.
    assert_eq!(e.status().region("a").unwrap().total, 5_000);
    run(&mut e);
    let s = e.status();
    let r = s.region("a").unwrap();
    assert_eq!(r.state, Some(State::Done));
    assert_eq!(r.done, r.total);
    // The header, the section count, the time zone section, two tiles.
    let names: Vec<&str> = e.record().regions[0].plan[0]
        .chunks
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(names.iter().filter(|n| n.starts_with("tile ")).count(), 2);
    assert!(names.contains(&"header") && names.contains(&"sections"));
    // Every stored chunk is its hash's bytes.
    for (k, b) in &e.store.chunks {
        assert_eq!(&sha256(b).to_string(), k);
    }
    assert_eq!(s.stored, r.total);
}

#[test]
fn a_second_region_fetches_only_what_the_first_does_not_hold() {
    let mut e = engine(None);
    e.handle(Command::Download(request("a", &[(0, 0), (1, 0)])));
    run(&mut e);
    let first = e.source.served;
    e.handle(Command::Download(request("b", &[(1, 0), (2, 0)])));
    run(&mut e);
    // Only the one new tile: base and (1, 0) are shared.
    assert_eq!(e.source.served - first, 1);
    let s = e.status();
    let tile = |x: i32| {
        e.record().regions[1].plan[0]
            .chunks
            .iter()
            .find(|c| c.name == format!("tile {x},0"))
            .unwrap()
            .size
    };
    // Counted once in what is stored.
    assert_eq!(s.stored, s.region("a").unwrap().total + tile(2));
    // Deleting the first keeps what the second holds.
    e.handle(Command::Delete("a".into()));
    let s = e.status();
    assert_eq!(s.regions.len(), 1);
    assert_eq!(s.stored, s.region("b").unwrap().total);
    assert!(
        e.record().regions[0].plan[0]
            .chunks
            .iter()
            .all(|c| e.store.has(&c.key))
    );
}

#[test]
fn pause_resume_and_cancel_between_chunks() {
    let mut e = engine(None);
    e.handle(Command::Download(request("a", &[(0, 0), (1, 0), (2, 0)])));
    e.step(1); // the plan
    e.step(1); // one chunk
    let done = e.status().region("a").unwrap().done;
    assert!(done > 0);
    e.handle(Command::Pause("a".into()));
    assert_eq!(state(&e, "a"), Some(State::Paused));
    assert_eq!(e.step(u64::MAX), None, "nothing runs while paused");
    // The record survives a quit: open again, still paused, resume.
    let store = e.store.clone();
    let mut e = Engine::open(source(3), store);
    assert_eq!(state(&e, "a"), Some(State::Paused));
    assert_eq!(e.status().region("a").unwrap().done, done);
    e.handle(Command::Resume("a".into()));
    e.step(1);
    assert_eq!(state(&e, "a"), Some(State::Downloading));
    // Cancel removes everything it fetched.
    e.handle(Command::Cancel("a".into()));
    assert!(e.status().regions.is_empty());
    assert!(e.store.chunks.is_empty());
    assert_eq!(e.status().stored, 0);
}

#[test]
fn a_cut_download_goes_on_after_a_restart() {
    let mut e = engine(None);
    e.handle(Command::Download(request("a", &[(0, 0), (1, 0), (2, 0)])));
    e.step(1);
    e.step(1);
    let store = e.store.clone();
    let mut e = Engine::open(source(3), store);
    assert_eq!(state(&e, "a"), Some(State::Downloading));
    run(&mut e);
    assert_eq!(state(&e, "a"), Some(State::Done));
}

#[test]
fn a_damaged_chunk_is_never_stored() {
    let mut e = engine(None);
    e.source.damage = true;
    e.handle(Command::Download(request("a", &[(0, 0)])));
    e.step(u64::MAX);
    e.step(u64::MAX);
    assert!(matches!(state(&e, "a"), Some(State::Failed(m)) if m.contains("damaged")));
    assert!(e.store.chunks.is_empty());
    // Resume fetches it again, now whole.
    e.source.damage = false;
    e.handle(Command::Resume("a".into()));
    run(&mut e);
    assert_eq!(state(&e, "a"), Some(State::Done));
}

#[test]
fn the_disk_check_refuses_what_does_not_fit() {
    // 4.7.1: size + 10 % + 200 MB.
    assert_eq!(disk_needed(1_000_000_000), 1_300_000_000);
    let mut e = engine(Some(150_000_000));
    e.handle(Command::Download(request("a", &[(0, 0)])));
    let s = e.status();
    assert!(
        matches!(&s.region("a").unwrap().state, Some(State::Failed(m)) if m.contains("not enough space")),
        "{s:?}"
    );
    assert!(s.message.unwrap().contains("not enough space"));
    assert_eq!(e.step(u64::MAX), None);
    // With room it goes.
    e.store.free = Some(1_000_000_000);
    e.handle(Command::Resume("a".into()));
    run(&mut e);
    assert_eq!(state(&e, "a"), Some(State::Done));
    assert!(e.status().free.unwrap() < 1_000_000_000);
}

#[test]
fn an_update_fetches_the_changed_chunks_and_switches_when_complete() {
    let mut e = engine(None);
    e.handle(Command::Download(request("a", &[(0, 0), (1, 1)])));
    run(&mut e);
    let old_tile = e.record().regions[0].plan[0]
        .chunks
        .iter()
        .find(|c| c.name == "tile 1,1")
        .unwrap()
        .clone();
    // Nothing newer: no update.
    e.handle(Command::CheckUpdates);
    assert_eq!(e.status().region("a").unwrap().update, None);
    // Version 4 changed one tile.
    e.source = source(4);
    e.handle(Command::CheckUpdates);
    let changed = e.status().region("a").unwrap().update.unwrap();
    assert!(changed > 0);
    let new_plan = e.record().regions[0].update.clone().unwrap();
    let new_tile = new_plan[0]
        .chunks
        .iter()
        .find(|c| c.name == "tile 1,1")
        .unwrap();
    assert_ne!(new_tile.key, old_tile.key);
    // The changed bytes: the new tile (the header may change too).
    assert!(changed >= new_tile.size);
    let served = e.source.served;
    e.handle(Command::Update("a".into()));
    assert_eq!(state(&e, "a"), Some(State::Updating));
    // Until complete the old version stays.
    assert_eq!(e.record().regions[0].plan[0].version, 3);
    run(&mut e);
    assert_eq!(state(&e, "a"), Some(State::Done));
    assert_eq!(e.record().regions[0].plan[0].version, 4);
    // Only the changed chunks came, the old tile is gone.
    let fetched = e.source.served - served;
    assert!(fetched < new_plan[0].chunks.len(), "{fetched}");
    assert!(!e.store.has(&old_tile.key));
    assert!(e.store.has(&new_tile.key));
    assert_eq!(e.status().region("a").unwrap().update, None);
}

#[test]
fn a_world_the_source_lacks_stops_the_region() {
    let mut e = engine(None);
    let mut req = request("a", &[(0, 0)]);
    req.worlds.insert("fx/other".into(), vec![(0, 0)]);
    e.handle(Command::Download(req));
    e.step(u64::MAX);
    assert!(
        matches!(state(&e, "a"), Some(State::Failed(m)) if m.contains("fx/other")),
        "{:?}",
        e.status()
    );
}

/// A region keeps the far view around its area too (spec 4.7.4 S-3b):
/// the pyramid's L1 tiles within 30 km and its L2 tiles within 120 km,
/// verified and stored content-addressed; a damaged file is refused.
#[test]
fn a_region_keeps_the_far_view_around_its_area() {
    use ocw_world::geo::UtmZone;
    use ocw_world::lod::index::{LodEntry, LodIndex};
    use ocw_world::lod::{Level, LodTile, tiles_within};
    let zone = UtmZone::new(32, false).unwrap();
    let (e0, n0) = zone.forward(47.15, 9.55);
    let mut files = BTreeMap::new();
    let mut tiles = Vec::new();
    for (level, r) in [(Level::L1, 60_000.0), (Level::L2, 200_000.0)] {
        for name in tiles_within(level, zone, e0, n0, r) {
            let b = LodTile::empty(name).encode();
            tiles.push(LodEntry {
                name: name.name(),
                path: name.path(),
                size: b.len() as u64,
                sha256: sha256(&b),
                from: "dem".into(),
                sea: false,
            });
            files.insert(name.path(), b);
        }
    }
    let ix = LodIndex {
        version: "1".into(),
        tiles,
        ..LodIndex::default()
    };
    let mut src = source(3);
    src.far.insert(WORLD.into(), (ix.clone(), files.clone()));
    let mut e = Engine::open(src, MemoryRegionStore::default());
    let mut req = request("li", &[(0, 0)]);
    req.far_points = vec![(47.05, 9.5), (47.25, 9.6)];
    e.handle(Command::Download(req));
    run(&mut e);
    assert_eq!(state(&e, "li"), Some(State::Done));
    let far = ix.for_region(&[(47.05, 9.5), (47.25, 9.6)], [30_000.0, 120_000.0, 0.0]);
    assert!(
        far.iter().any(|t| t.name.starts_with("L1/"))
            && far.iter().any(|t| t.name.starts_with("L2/"))
    );
    for t in &far {
        assert_eq!(
            e.store.chunks.get(&t.sha256.to_string()),
            files.get(&t.path),
            "{}",
            t.name
        );
    }
    // Not the whole pyramid: only what lies around the area.
    assert!(far.len() < ix.tiles.len());
    let plan = &e.record().regions[0].plan;
    assert!(
        plan.iter()
            .any(|p| p.id == "far-view/1" && p.chunks.len() == far.len())
    );
    // A damaged far file stops the download, nothing is stored.
    let mut src = source(3);
    let mut bad = files.clone();
    for b in bad.values_mut() {
        b[9] ^= 1;
    }
    src.far.insert(WORLD.into(), (ix.clone(), bad));
    let mut e = Engine::open(src, MemoryRegionStore::default());
    let mut req = request("li", &[(0, 0)]);
    req.far_points = vec![(47.15, 9.55)];
    e.handle(Command::Download(req));
    run(&mut e);
    assert!(matches!(state(&e, "li"), Some(State::Failed(_))));
    assert!(
        !e.store
            .chunks
            .keys()
            .any(|k| far.iter().any(|t| t.sha256.to_string() == *k))
    );
}

/// A region keeps the far view as far as the render distance's upper
/// limit reaches (spec 4.7.4 Q12); a request from before keeps L1 30 km
/// and L2 120 km.
#[test]
fn a_region_keeps_the_far_view_as_far_as_the_render_distance() {
    let mut req = request("li", &[(0, 0)]);
    assert_eq!(req.far_radii(), [30_000.0, 120_000.0, 0.0]);
    let json = serde_json::to_string(&req).unwrap();
    assert!(!json.contains("far_km"), "{json}");
    req.far_km = Some(400.0);
    assert_eq!(req.far_radii(), [30_000.0, 120_000.0, 400_000.0]);
    req.far_km = Some(20.0);
    let r = req.far_radii();
    assert!(r[0] < 30_000.0 && r[1] == 20_000.0 && r[2] == 0.0, "{r:?}");
}
