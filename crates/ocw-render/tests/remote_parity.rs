//! Remote parity in the renderer (spec 11.4.3 T1 (b), L3): one `RideView`
//! with the own rider and a remote rider at night; the riders', sky and
//! lamp systems run headless (`MinimalPlugins`). The remote rider's build
//! (parts, look) arrives frames later – as a `RiderBuild` does after the
//! first snapshots – so its avatar is rebuilt; afterwards both avatars
//! must have the same render parts: a front and a rear lamp, lit, the
//! same lenses and the same meshes for the same bike.
//!
//! Regression of the 2026-11-30 bug "another rider's bike lights were
//! never shown" (only the own bike's lamps lit up at night).

use bevy::prelude::*;
use ocw_core::{Character, KitPattern, ProfileId, Rgb, RiderId, RiderLook};
use ocw_render::RideView;
use ocw_render::riders::{Avatar, BikeLens, LampAnchors, RidersPlugin};
use ocw_render::sky::{BikeLamp, LampKind, SkyPlugin, SkyView};

const OWN: RiderId = RiderId(1);
const REMOTE: RiderId = RiderId(2);

/// The sky in Vaduz at 23:50 on midsummer: night, the lamps on.
fn night() -> SkyView {
    let zone = ocw_sky::Zone::get("Europe/Vaduz").unwrap();
    let (ms, _) = zone.instant((2026, 6, 21), (23, 50, 0)).unwrap();
    let sky = ocw_sky::Sky::at(ms, &zone, ocw_sky::zone::DEFAULT_PLACE, 0.1);
    SkyView {
        hud: sky.hud_clock(),
        sky,
    }
}

fn rider(
    id: RiderId,
    local: bool,
    parts: &[&str],
    look: Option<RiderLook>,
) -> ocw_render::RiderView {
    ocw_render::RiderView {
        id,
        name: if local { "Ada Rider" } else { "Bea Climber" }.into(),
        state: ocw_sim::RiderState {
            distance: 20.0 + f64::from(id.0) * 4.0,
            speed: 8.0,
            ..Default::default()
        },
        power_w: 200.0,
        cadence_rpm: None,
        heart_rate_bpm: None,
        is_local: local,
        bike: ProfileId::Road,
        look,
        parts: parts.iter().map(|p| p.to_string()).collect(),
        crash: None,
        wobble: 0.0,
        damage: None,
        cue: Default::default(),
        signs: Default::default(),
    }
}

fn app(view: RideView) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Mesh>()
        .init_asset::<StandardMaterial>()
        .init_asset::<ocw_render::gear::GearMaterial>()
        .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_millis(20),
        ))
        .insert_resource(view)
        .insert_resource(GlobalAmbientLight::default())
        .insert_resource(ClearColor::default())
        .add_plugins(ocw_render::console::ConsoleCorePlugin)
        .add_plugins((RidersPlugin, SkyPlugin));
    app
}

/// What an avatar carries for the parity: its lamps (kind, lit), the
/// number of lenses and of meshes below it.
#[derive(Debug, PartialEq)]
struct RenderParts {
    lamps: Vec<(LampKind, bool)>,
    lenses: usize,
    meshes: usize,
}

fn avatar_of(app: &mut App, id: RiderId) -> Entity {
    let w = app.world_mut();
    let found: Vec<Entity> = w
        .query::<(Entity, &Avatar)>()
        .iter(w)
        .filter(|(_, a)| a.id == id)
        .map(|(e, _)| e)
        .collect();
    assert_eq!(found.len(), 1, "one avatar for {id:?}: {found:?}");
    found[0]
}

/// Whether `e` lies below `root` (or is it).
fn below(w: &World, mut e: Entity, root: Entity) -> bool {
    loop {
        if e == root {
            return true;
        }
        match w.get::<ChildOf>(e) {
            Some(c) => e = c.parent(),
            None => return false,
        }
    }
}

fn render_parts(app: &mut App, id: RiderId) -> RenderParts {
    let root = avatar_of(app, id);
    let w = app.world_mut();
    let lamps_raw: Vec<(Entity, BikeLamp, Visibility)> = w
        .query::<(Entity, &BikeLamp, &Visibility)>()
        .iter(w)
        .filter(|(_, l, _)| l.avatar == root)
        .map(|(e, l, v)| (e, *l, *v))
        .collect();
    let mut lamps: Vec<(LampKind, bool)> = lamps_raw
        .iter()
        // The glows every bike shows; the lights that light the road
        // (the beam) follow other rules than the parity (only the own, or
        // a light budget by distance; spec 14 Phase 9, 9I-S2).
        .filter(|(_, l, _)| matches!(l.kind, LampKind::FrontGlow | LampKind::RearGlow))
        .map(|(e, l, v)| {
            assert!(
                below(w, *e, root),
                "{id:?}: the {:?} lamp hangs below its avatar",
                l.kind
            );
            (l.kind, *v != Visibility::Hidden)
        })
        .collect();
    lamps.sort_by_key(|(k, _)| format!("{k:?}"));
    let lenses = w
        .query::<&BikeLens>()
        .iter(w)
        .filter(|l| l.avatar == root)
        .count();
    let meshes = w
        .query::<(Entity, &Mesh3d)>()
        .iter(w)
        .filter(|(e, _)| below(w, *e, root))
        .count();
    RenderParts {
        lamps,
        lenses,
        meshes,
    }
}

fn lit_pair() -> Vec<(LampKind, bool)> {
    let mut v = vec![(LampKind::FrontGlow, true), (LampKind::RearGlow, true)];
    v.sort_by_key(|(k, _)| format!("{k:?}"));
    v
}

fn run(app: &mut App, frames: usize) {
    for _ in 0..frames {
        app.update();
    }
}

/// The avatar's lamps follow its lamp anchors (spec 11.4.3 T1 (b); the
/// 2026-11-30 bug's cause as its fix found it): anchors that arrive late
/// or change on the same avatar entity build its lamps (again), one set
/// at the new anchors.
#[test]
#[ignore = "bike-light fix pending: add_bike_lamps builds the lamps once per avatar (the BikeLamps marker), never again when its anchors arrive late or change"]
fn lamps_follow_late_or_changed_anchors_on_the_same_avatar() {
    let mut view = RideView::new(ocw_world::Route::test_loop());
    view.sky = Some(night());
    view.riders.push(rider(OWN, true, &[], None));
    view.riders.push(rider(REMOTE, false, &[], None));
    let mut app = app(view);
    run(&mut app, 4);
    let remote = avatar_of(&mut app, REMOTE);
    let anchors = *app
        .world()
        .get::<LampAnchors>(remote)
        .expect("the stock bike has lamp anchors");
    // The anchors go (a model without lenses for a moment) and come back.
    app.world_mut().entity_mut(remote).remove::<LampAnchors>();
    run(&mut app, 2);
    app.world_mut().entity_mut(remote).insert(anchors);
    run(&mut app, 2);
    assert_eq!(
        render_parts(&mut app, REMOTE).lamps,
        lit_pair(),
        "late anchors"
    );
    // Changed anchors: one set, at the new place.
    let moved = LampAnchors {
        front: anchors.front.map(|(n, at)| (n, at + Vec3::Y * 0.05)),
        rear: anchors.rear,
    };
    app.world_mut().entity_mut(remote).insert(moved);
    run(&mut app, 2);
    assert_eq!(
        render_parts(&mut app, REMOTE).lamps,
        lit_pair(),
        "changed anchors"
    );
    let w = app.world_mut();
    let front = w
        .query::<(&BikeLamp, &Transform)>()
        .iter(w)
        .find(|(l, _)| l.avatar == remote && l.kind == LampKind::FrontGlow)
        .map(|(_, t)| t.translation);
    assert_eq!(front, moved.front.map(|(_, at)| at), "at the new anchor");
}

/// T1 (b): the remote avatar gets the same lamps (lit at night), lenses
/// and meshes as the own one – at once, after its build arrives late
/// (the avatar rebuilt) and after a second rebuild (a new look).
#[test]
fn a_remote_avatar_gets_the_same_lamps_and_parts_as_the_own_one() {
    let look = RiderLook {
        jersey: Rgb(0x1E88E5),
        pattern: KitPattern::Stripes,
        character: Character {
            height_cm: 184,
            hair: 2,
            ..Default::default()
        },
        ..Default::default()
    };
    let parts = ["lights.set", "tyres.road.race"];
    let mut view = RideView::new(ocw_world::Route::test_loop());
    view.sky = Some(night());
    view.riders.push(rider(OWN, true, &parts, Some(look)));
    // The first snapshots: the remote rider on the stock bike, no look.
    view.riders.push(rider(REMOTE, false, &[], None));
    let mut app = app(view);
    run(&mut app, 4);
    let first = avatar_of(&mut app, REMOTE);
    let stock = render_parts(&mut app, REMOTE);
    assert_eq!(stock.lamps, lit_pair(), "the stock bike's lamps, lit");
    // The RiderBuild arrives: the remote avatar is rebuilt with the
    // same parts and look as the own one.
    {
        let mut v = app.world_mut().resource_mut::<RideView>();
        let r = v.riders.iter_mut().find(|r| r.id == REMOTE).unwrap();
        r.parts = parts.iter().map(|p| p.to_string()).collect();
        r.look = Some(look);
    }
    run(&mut app, 4);
    assert_ne!(avatar_of(&mut app, REMOTE), first, "rebuilt");
    let own = render_parts(&mut app, OWN);
    let remote = render_parts(&mut app, REMOTE);
    assert_eq!(own.lamps, lit_pair(), "the own lamps");
    assert_eq!(remote, own, "the remote avatar after its rebuild");
    // A second rebuild (another look): the lamps again.
    let second = avatar_of(&mut app, REMOTE);
    {
        let mut v = app.world_mut().resource_mut::<RideView>();
        let r = v.riders.iter_mut().find(|r| r.id == REMOTE).unwrap();
        r.look = Some(RiderLook {
            jersey: Rgb(0xFDD835),
            ..look
        });
    }
    run(&mut app, 4);
    assert_ne!(avatar_of(&mut app, REMOTE), second, "rebuilt again");
    assert_eq!(render_parts(&mut app, REMOTE), own);
    // No lamp is left over from the old avatars.
    let w = app.world_mut();
    let avatars: Vec<Entity> = w.query_filtered::<Entity, With<Avatar>>().iter(w).collect();
    let orphans = w
        .query::<&BikeLamp>()
        .iter(w)
        .filter(|l| !avatars.contains(&l.avatar))
        .count();
    assert_eq!(orphans, 0, "lamps of despawned avatars");
}

/// The own avatar rebuilt (a bike change in the workshop) keeps its lamps
/// too – the same path as the remote one.
#[test]
fn the_own_avatar_rebuilt_keeps_its_lamps() {
    let mut view = RideView::new(ocw_world::Route::test_loop());
    view.sky = Some(night());
    view.riders.push(rider(OWN, true, &[], None));
    let mut app = app(view);
    run(&mut app, 4);
    let first = avatar_of(&mut app, OWN);
    app.world_mut().resource_mut::<RideView>().riders[0].bike = ProfileId::Gravel;
    run(&mut app, 4);
    assert_ne!(avatar_of(&mut app, OWN), first, "rebuilt");
    assert_eq!(render_parts(&mut app, OWN).lamps, lit_pair());
}
