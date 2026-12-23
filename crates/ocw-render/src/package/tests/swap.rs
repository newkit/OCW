//! A tile built again while it is on screen (spec 4.6.1 *A replaced tile
//! stays until the new one is drawn*): through the app's systems, frame by
//! frame, what the camera sees of its plants, ground detail and close
//! trees is drawn exactly once – never missing, never twice.

use std::collections::HashMap;

use super::*;
use crate::ground_detail::{GroundDetailMode, GroundDetailSettings, LazyGround};
use crate::ground_plants::{
    GroundPlantMaterial, GroundPlantMaterials, GroundPlants, RealPlants, RealPlantsBuild, within,
};
use crate::quality::{QualityLevel, QualityPreset, RenderQuality, TileTrees};
use crate::vegetation::{LazyBuild, LazyPlants};

/// Noon of a day of 2026 in Liechtenstein.
fn day(month: u32, day: u32) -> crate::sky::SkyView {
    let zone = ocw_sky::Zone::get("Europe/Vaduz").unwrap();
    let (ms, _) = zone.instant((2026, month, day), (12, 0, 0)).unwrap();
    let sky = ocw_sky::Sky::at(ms, &zone, ocw_sky::zone::DEFAULT_PLACE, 0.1);
    crate::sky::SkyView {
        hud: sky.hud_clock(),
        sky,
    }
}

fn set_day(app: &mut App, month: u32, d: u32) {
    app.world_mut().resource_mut::<RideView>().sky = Some(day(month, d));
}

/// A ride through three forest tiles in January, with Bevy's transforms
/// and visibility as in the app.
fn ride(quality: QualityPreset) -> App {
    let mut app = stream_app(forest_row(3));
    app.init_asset::<bevy::mesh::skinning::SkinnedMeshInverseBindposes>();
    app.add_plugins((TransformPlugin, bevy::camera::visibility::VisibilityPlugin))
        .insert_resource(RenderQuality(quality))
        .insert_resource(crate::season::SeasonCache::new());
    // The real plants of the ground detail (without the renderer's plugin).
    app.init_asset::<GroundPlantMaterial>();
    let (simple, real) = {
        let m = app
            .world_mut()
            .resource_mut::<Assets<GroundPlantMaterial>>();
        (m.reserve_handle(), m.reserve_handle())
    };
    app.insert_resource(GroundPlantMaterials { simple, real });
    app.world_mut().resource_mut::<GroundDetailSettings>().mode = GroundDetailMode::Full;
    let w = app.world_mut();
    let mut cams = w.query_filtered::<&mut Transform, With<Camera3d>>();
    for mut t in cams.iter_mut(w) {
        *t = Transform::from_xyz(50.0, 7.0, 50.0);
    }
    set_day(&mut app, 1, 20);
    until(&mut app, "the tiles", |app| tiles(app).1 == 3);
    settle(&mut app);
    app
}

/// Whether no tile, plant or ground chunk is being built or swapped.
fn idle(app: &mut App) -> bool {
    if count::<LazyBuild>(app)
        + count::<crate::ground_detail::GroundBuild>(app)
        + count::<RealPlantsBuild>(app)
        > 0
    {
        return false;
    }
    let (drawn, known) = tiles(app);
    let s = app.world().resource::<TileStreamer>();
    drawn == known && s.building.is_empty() && s.ready.is_empty() && s.stale.is_empty()
}

/// Until nothing has been built for some frames (new chunks are skipped in
/// their first).
fn settle(app: &mut App) {
    let mut quiet = 0;
    until(app, "the ride settles", |app| {
        quiet = if idle(app) { quiet + 1 } else { 0 };
        quiet > QUIET_FRAMES
    });
}

/// What a chunk is and where it stands (cm).
type Chunk = (&'static str, [i32; 3]);

fn at(kind: &'static str, p: Vec3) -> Chunk {
    (kind, (p * 100.0).round().as_ivec3().to_array())
}

/// How many times each chunk of the tiles near the camera is drawn in this
/// frame: with a mesh and visible (0: its tile is there, it is not drawn).
/// The near plants and the ground detail within their ranges, the far
/// plants of every tile, and the close trees one by one.
fn drawn(app: &mut App) -> HashMap<Chunk, usize> {
    let eye = Vec3::new(50.0, 7.0, 50.0);
    let mut out: HashMap<Chunk, usize> = HashMap::new();
    let w = app.world_mut();
    let mut add = |c: Chunk, n: usize| *out.entry(c).or_default() += n;
    let mut q = w.query::<(
        &GlobalTransform,
        &LazyPlants,
        Has<Mesh3d>,
        &InheritedVisibility,
    )>();
    for (g, l, mesh, v) in q.iter(w) {
        if g.transform_point(l.centre).distance(eye) <= l.show_m {
            let kind = if l.far { "far plants" } else { "near plants" };
            add(at(kind, g.translation()), usize::from(mesh && v.get()));
        }
    }
    let mut q = w.query_filtered::<
        (&GlobalTransform, Has<Mesh3d>, &InheritedVisibility),
        (With<TileTrees>, Without<LazyPlants>),
    >();
    for (g, mesh, v) in q.iter(w) {
        add(
            at("far plants", g.translation()),
            usize::from(mesh && v.get()),
        );
    }
    let mut q = w.query::<(&GlobalTransform, &LazyGround, Option<&InheritedVisibility>)>();
    for (g, l, v) in q.iter(w) {
        if g.translation().distance(eye) <= crate::ground_detail::FULL_LEVEL.1 {
            let on = l.built.is_some() && v.is_some_and(|v| v.get());
            add(at("ground detail", g.translation()), usize::from(on));
        }
    }
    let range = w
        .resource::<GroundPlants>()
        .range(&w.resource::<RenderQuality>().0);
    let mut q = w.query::<(
        &GlobalTransform,
        &LazyGround,
        Option<&RealPlants>,
        Has<bevy::mesh::MeshTag>,
        Has<MeshMaterial3d<GroundPlantMaterial>>,
        Option<&InheritedVisibility>,
    )>();
    for (g, l, real, room, solid, v) in q.iter(w) {
        // The simple bits never make room for plants that are not there.
        let there = real
            .and_then(|r| r.child)
            .is_some_and(|c| w.get::<Mesh3d>(c).is_some());
        assert!(!room || there, "a chunk without its plants");
        // (A chunk without a solid mesh has no plants in this season.)
        if within(g.translation().distance(eye), range) {
            let on = l.built.is_some() && (real.is_some() || !solid) && v.is_some_and(|v| v.get());
            add(at("real plants", g.translation()), usize::from(on));
        }
    }
    let state = w.resource::<crate::close_plants::ClosePlants>().clone();
    let mut q = w.query::<(
        &GlobalTransform,
        &LazyPlants,
        &InheritedVisibility,
        Option<&crate::close_plants::CloseChild>,
    )>();
    let meshed = |c: &crate::close_plants::CloseChild| {
        w.get::<Mesh3d>(c.0)
            .and(w.get::<crate::close_plants::CloseMesh>(c.0))
    };
    for (g, l, v, child) in q.iter(w) {
        if l.far {
            continue;
        }
        for (i, p) in l.plants.plants.iter().enumerate() {
            let foot = g.transform_point(p.at.base);
            let d = Vec2::new(foot.x - eye.x, foot.z - eye.z).length();
            if crate::close_plants::has_close(p.sp) && d < state.r_m {
                let has = child
                    .and_then(meshed)
                    .is_some_and(|m| m.members.contains(&(i as u32)));
                add(at("close tree", foot), usize::from(has && v.get()));
            }
        }
    }
    out
}

/// Runs frames until every tile was built again and all is quiet, and
/// returns what went wrong in which frame; the plant meshes that came in
/// one frame at most.
fn watch(app: &mut App, kinds: &[&str]) -> (Vec<String>, usize) {
    let before = drawn(app);
    for k in kinds {
        let n = before.iter().filter(|((kind, _), _)| kind == k).count();
        assert!(n > 0, "the scene has no {k}");
    }
    let wrong: Vec<_> = before.iter().filter(|(_, n)| **n != 1).collect();
    assert!(wrong.is_empty(), "all drawn once before: {wrong:?}");
    let old: Vec<(TileId, Entity)> = {
        let s = app.world().resource::<TileStreamer>();
        s.loaded.iter().map(|(id, e)| (*id, *e)).collect()
    };
    let meshes = |app: &mut App| {
        let w = app.world_mut();
        w.query_filtered::<(), (With<LazyPlants>, With<Mesh3d>)>()
            .iter(w)
            .count()
    };
    let (mut frame, mut wrong, mut most, mut had) = (0, Vec::new(), 0, meshes(app));
    let mut quiet = 0;
    until(app, "every tile built again", |app| {
        // (Called after each update; the first call sees the old frame.)
        let now = drawn(app);
        for kind in [
            "near plants",
            "far plants",
            "ground detail",
            "real plants",
            "close tree",
        ] {
            let bad = |f: &dyn Fn(usize) -> bool| {
                before
                    .keys()
                    .filter(|c| c.0 == kind && f(now.get(*c).copied().unwrap_or(0)))
                    .count()
            };
            let (none, twice) = (bad(&|n| n == 0), bad(&|n| n > 1));
            if none + twice > 0 {
                wrong.push(format!(
                    "frame {frame}: {kind}: {none} not drawn, {twice} drawn twice"
                ));
            }
        }
        let n = meshes(app);
        most = most.max(n.saturating_sub(had));
        had = n;
        frame += 1;
        let swapped = {
            let s = app.world().resource::<TileStreamer>();
            old.iter()
                .all(|(id, e)| s.loaded.get(id).is_some_and(|n| n != e))
        };
        quiet = if swapped && idle(app) { quiet + 1 } else { 0 };
        quiet > QUIET_FRAMES
    });
    (wrong, most)
}

fn assert_no_gap(wrong: &[String]) {
    assert!(
        wrong.is_empty(),
        "{} bad frame(s), the first: {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(8)]
    );
}

/// The bug of 2026-12-22: the date changed during a ride, and each tile
/// built again for the new season stood without its trees for a frame and
/// without its ground detail for many (High, the close trees on: a tree
/// near the camera is a close model, which was missing with them).
#[test]
fn a_season_change_never_leaves_a_frame_without_plants() {
    let mut app = ride(QualityPreset::of(QualityLevel::High));
    set_day(&mut app, 6, 21);
    let mut kinds = vec!["near plants", "far plants", "ground detail", "real plants"];
    if !cfg!(target_arch = "wasm32") {
        kinds.push("close tree");
    }
    let (wrong, most) = watch(&mut app, &kinds);
    assert_no_gap(&wrong);
    // Spread over frames: never a whole tile's meshes in one.
    assert!(
        most <= crate::vegetation::MAX_LAZY_TASKS,
        "{most} plant meshes in one frame"
    );
}

/// The same with a limited tree range (Low and Medium): there the far
/// plants, too, are built near the camera only, on the task pool.
#[test]
fn a_season_change_keeps_the_far_plants_of_a_limited_range() {
    let mut app = ride(QualityPreset {
        tree_view_m: Some(400.0),
        ..QualityPreset::of(QualityLevel::High)
    });
    assert!(far_plants(&mut app).0 > 0, "far plants from the recipes");
    set_day(&mut app, 10, 25);
    let (wrong, _) = watch(&mut app, &["near plants", "far plants"]);
    assert_no_gap(&wrong);
}

/// Any other rebuild of a tile on screen: the seasons switched off
/// (`season.fx`), and tiles marked stale (a new ride line through the
/// fields does that).
#[test]
fn any_rebuild_of_a_tile_on_screen_never_leaves_a_frame_without_plants() {
    let mut app = ride(QualityPreset::of(QualityLevel::High));
    app.world_mut()
        .resource_mut::<crate::season::SeasonCache>()
        .enabled = false;
    let (wrong, _) = watch(&mut app, &["near plants", "ground detail"]);
    assert_no_gap(&wrong);
    let mut s = app.world_mut().resource_mut::<TileStreamer>();
    let all: Vec<TileId> = s.loaded.keys().copied().collect();
    s.stale.extend(all);
    let (wrong, _) = watch(&mut app, &["near plants", "ground detail"]);
    assert_no_gap(&wrong);
}

/// Until a rebuilt tile stands hidden beside its old one.
fn until_swapping(app: &mut App) {
    until(app, "a tile being handed over", |app| {
        !app.world().resource::<TileStreamer>().swaps.is_empty()
    });
}

/// The date changes again while tiles are handed over: the old ones stay
/// drawn all the same, and in the end every tile is there once.
#[test]
fn a_second_date_change_during_the_handover_leaves_no_gap() {
    let mut app = ride(QualityPreset::of(QualityLevel::High));
    set_day(&mut app, 6, 21);
    until_swapping(&mut app);
    set_day(&mut app, 10, 25);
    let before: Vec<Chunk> = drawn(&mut app).into_keys().collect();
    let mut quiet = 0;
    until(&mut app, "the last date's tiles", |app| {
        let now = drawn(app);
        for c in &before {
            assert_eq!(now.get(c), Some(&1), "{c:?}");
        }
        quiet = if idle(app) { quiet + 1 } else { 0 };
        quiet > QUIET_FRAMES
    });
    assert_eq!(tiles(&mut app), (3, 3));
    assert_eq!(count::<crate::tile_swap::IncomingTile>(&mut app), 0);
}

/// Tiles dropped (a teleport) or the world switched during a handover:
/// the old and the new one both go.
#[test]
fn a_tile_dropped_during_the_handover_goes_with_its_old_one() {
    let mut app = ride(QualityPreset::of(QualityLevel::High));
    set_day(&mut app, 6, 21);
    until_swapping(&mut app);
    // The lamps are lit once: of the tiles that are drawn.
    let w = app.world_mut();
    let lit = w
        .query_filtered::<(), (
            With<crate::street_lamps::LampSpots>,
            Without<crate::tile_swap::IncomingTile>,
        )>()
        .iter(w)
        .count();
    assert_eq!(lit, 3);
    crate::rebuild_scene(app.world_mut());
    assert_eq!(tiles(&mut app), (0, 0));
    let mut app = ride(QualityPreset::of(QualityLevel::High));
    set_day(&mut app, 6, 21);
    until_swapping(&mut app);
    app.world_mut().resource_mut::<RideView>().riders[0]
        .state
        .distance = 950.0;
    until(&mut app, "the tiles far behind dropped", |app| {
        tiles(app) == (0, 0)
    });
    let s = app.world().resource::<TileStreamer>();
    assert!(s.swaps.is_empty());
}

/// A phone (its [`crate::vegetation::PlantCap`]): the hidden tile's
/// chunks never take the capped meshes from the ones that are drawn; near
/// its memory budget a tile is replaced at once, never held twice.
#[test]
fn a_phone_keeps_its_capped_plants_and_never_holds_two_tiles_without_room() {
    let visible = |app: &mut App| {
        let w = app.world_mut();
        w.query_filtered::<&InheritedVisibility, (With<LazyPlants>, With<Mesh3d>)>()
            .iter(w)
            .filter(|v| v.get())
            .count()
    };
    let mut app = ride(QualityPreset::of(QualityLevel::Low));
    app.insert_resource(crate::vegetation::PlantCap {
        far: Some(6),
        near: Some(4),
    })
    .insert_resource(TileBuildPace::PHONE);
    settle(&mut app);
    let before = visible(&mut app);
    assert!((1..=10).contains(&before), "{before}");
    set_day(&mut app, 6, 21);
    let mut swapped = 0;
    let mut quiet = 0;
    until(&mut app, "the capped tiles swapped", |app| {
        assert_eq!(visible(app), before);
        let n = app.world().resource::<TileStreamer>().swaps.len();
        assert!(n <= 1, "a phone hands over one tile at a time");
        swapped += n;
        quiet = if idle(app) { quiet + 1 } else { 0 };
        swapped > 0 && quiet > 12
    });
    // Without room.
    app.insert_resource(MemoryHeadroom(Some(0)));
    let own = (0, TileKey { x: 0, z: 0 });
    let tile = |app: &App| app.world().resource::<TileStreamer>().loaded[&own];
    let old = tile(&app);
    set_day(&mut app, 10, 25);
    until(&mut app, "the rider's tile replaced", |app| {
        assert_eq!(count::<crate::tile_swap::IncomingTile>(app), 0);
        tile(app) != old
    });
}

/// The guard's room for a tile held twice.
#[test]
fn two_tiles_are_held_only_with_room() {
    use crate::tile_swap::room_for_both;
    let mb = 1 << 20;
    assert!(room_for_both(None, 500 * mb), "the desktop");
    assert!(room_for_both(Some(30 * mb), 20 * mb));
    assert!(!room_for_both(Some(10 * mb), 20 * mb));
    assert!(!room_for_both(Some(mb), 0), "the guard's own margin");
}

/// The real plants come only near the camera, the simple bits make room for
/// them only once they are there, and `ground_plants off` gives the old
/// ground detail back: one material, one mesh a chunk, no mark.
#[test]
fn real_ground_plants_come_near_the_camera_and_go() {
    let mut app = ride(QualityPreset::of(QualityLevel::High));
    let count_chunks = |app: &mut App| {
        let w = app.world_mut();
        let mut q = w.query::<(
            &GlobalTransform,
            &LazyGround,
            Has<MeshMaterial3d<GroundPlantMaterial>>,
            Has<MeshMaterial3d<crate::see_through::SeeThroughMaterial>>,
            Option<&RealPlants>,
        )>();
        let (mut plants, mut trees, mut real) = (0, 0, 0);
        for (g, _, p, t, r) in q.iter(w) {
            assert!(!(p && t), "one material a chunk");
            plants += usize::from(p);
            trees += usize::from(t);
            if let Some(r) = r {
                real += usize::from(r.child.is_some());
                let d = g.translation().distance(Vec3::new(50.0, 7.0, 50.0));
                assert!(d < 15.0 + 18.5 + 25.0, "{d} m away");
            }
        }
        (plants, trees, real)
    };
    let (plants, trees, real) = count_chunks(&mut app);
    assert!(plants > real && real > 0, "{plants} chunks, {real} near");
    assert_eq!(trees, 0);
    app.world_mut().resource_mut::<GroundPlants>().forced = Some(false);
    app.update();
    settle(&mut app);
    let (plants, trees, real) = count_chunks(&mut app);
    assert_eq!((plants, real), (0, 0));
    assert!(trees > 0);
    let w = app.world_mut();
    assert_eq!(
        w.query::<&bevy::mesh::MeshTag>().iter(w).count(),
        0,
        "no chunk makes room any more"
    );
}
